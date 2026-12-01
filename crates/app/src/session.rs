//! A program running in a terminal: its process, and the emulator that turns its output into a
//! grid. There are no gpui types here; `terminal.rs` draws the grid.

use std::{
    io::{self, Read, Write},
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    thread,
};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::Dimensions,
    sync::FairMutex,
    term::{Config, Osc52},
    vte::ansi::Processor,
};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub columns: usize,
    pub lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

impl From<Size> for PtySize {
    fn from(size: Size) -> Self {
        Self {
            rows: size.lines as u16,
            cols: size.columns as u16,
            ..Self::default()
        }
    }
}

/// What the emulator asks for. It gets no access to the clipboard.
pub struct Replies(Sender<Vec<u8>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(reply) = event {
            self.0.send(reply.into_bytes()).ok();
        }
    }
}

/// What a session tells the window.
pub struct Events {
    /// Gets a message when the grid has changed, and closes after the last output.
    pub changed: async_channel::Receiver<()>,
    /// The exit code, after that.
    pub exited: async_channel::Receiver<u32>,
}

pub struct Session {
    pub term: Arc<FairMutex<Term<Replies>>>,
    input: Sender<Vec<u8>>,
    size: Size,
    master: Box<dyn MasterPty + Send>,
}

impl Session {
    /// Starts a program. This can take a moment, so call it off the UI thread.
    pub fn start(command: CommandBuilder, size: Size) -> Result<(Self, Events), String> {
        let text = |e: &dyn std::fmt::Display| e.to_string();
        let pty = native_pty_system().openpty(size.into());
        let pty = pty.map_err(|e| text(&e))?;
        let mut reader = pty.master.try_clone_reader().map_err(|e| text(&e))?;
        let mut writer = pty.master.take_writer().map_err(|e| text(&e))?;
        let mut child = pty.slave.spawn_command(command).map_err(|e| text(&e))?;

        let (input, typed) = mpsc::channel::<Vec<u8>>();
        let term = Arc::new(FairMutex::new(emulator(size, input.clone())));
        // One message is enough for any number of changes.
        let (change, changed) = async_channel::bounded(1);
        let (exit, exited) = async_channel::bounded(1);

        // Dropping the writer types a newline and ⌃D, which could answer a question. The emulator
        // holds a sender until the reader is done, so by then the program can't read them.
        thread::spawn(move || {
            for bytes in typed {
                writer.write_all(&bytes).ok(); // It fails once the program has ended.
            }
        });
        let grid = term.clone();
        thread::spawn(move || {
            read(&mut reader, &grid, &change);
            drop(change);
            exit.try_send(child.wait().map_or(1, |status| status.exit_code()))
                .ok();
        });
        let session = Self {
            term,
            input,
            size,
            master: pty.master,
        };
        Ok((session, Events { changed, exited }))
    }

    /// Sends bytes to the program, as they are.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        self.input.send(bytes.into()).ok(); // It fails once the program has ended.
    }

    pub fn resize(&mut self, size: Size) {
        if size != self.size {
            self.size = size;
            self.term.lock().resize(size);
            self.master.resize(size.into()).ok(); // It fails once the program has ended.
        }
    }
}

fn emulator(size: Size, replies: Sender<Vec<u8>>) -> Term<Replies> {
    let config = Config {
        osc52: Osc52::Disabled,
        ..Config::default()
    };
    Term::new(config, &size, Replies(replies))
}

/// Feeds the output to the emulator until the program has closed the terminal.
fn read(
    reader: &mut dyn Read,
    term: &FairMutex<Term<Replies>>,
    changed: &async_channel::Sender<()>,
) {
    let mut parser = Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
    let mut buffer = [0; 0x1_0000];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => parser.advance(&mut *term.lock(), &buffer[..read]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
        changed.try_send(()).ok(); // It fails if there's already a message.
    }
    // shortcut: an update the program never finished is shown only now, not after a timeout.
    // Change this if a program ever leaves the grid behind.
    parser.stop_sync(&mut *term.lock());
    changed.try_send(()).ok();
}

#[cfg(test)]
pub mod tests {
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
    };

    use super::*;
    use crate::tokio_bridge::block_on;

    pub const SIZE: Size = Size {
        columns: 80,
        lines: 24,
    };

    /// A temporary folder holding a program named `claude` that runs this shell script.
    pub fn fake(name: &str, script: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("arxiv-session-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let program = dir.join("claude");
        fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    pub fn text(term: &FairMutex<Term<Replies>>) -> String {
        let term = term.lock();
        let cells = term.renderable_content().display_iter;
        cells.map(|cell| cell.c).collect()
    }

    fn start(folder: &Path) -> (Session, Events) {
        let mut command = CommandBuilder::new(folder.join("claude"));
        command.cwd(folder);
        Session::start(command, SIZE).unwrap()
    }

    #[test]
    fn the_programs_questions_are_answered_but_not_about_the_clipboard() {
        let (input, replies) = mpsc::channel();
        let term = FairMutex::new(emulator(SIZE, input));
        let (change, _changed) = async_channel::bounded(1);
        // Reads the clipboard, writes to it, and asks where the cursor is.
        let mut output = &b"hi\x1b]52;c;?\x07\x1b]52;c;aGk=\x07\x1b[6n"[..];
        read(&mut output, &term, &change);
        drop(term);
        assert_eq!(replies.iter().collect::<Vec<_>>(), [b"\x1b[1;3R"]);
    }

    #[test]
    fn output_is_in_the_grid_and_then_comes_the_exit_code() {
        let dir = fake("grid", "printf hello; exit 3");
        let (session, events) = start(&dir);
        while block_on(events.changed.recv()).is_ok() {}
        assert!(text(&session.term).starts_with("hello "));
        assert_eq!(block_on(events.exited.recv()), Ok(3));
        fs::remove_dir_all(dir).unwrap();
    }
}
