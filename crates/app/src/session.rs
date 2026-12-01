//! A program running in a terminal: its process, and the emulator that turns its output into a
//! grid. There are no gpui types here; `terminal.rs` draws the grid.
//!
//! Three threads belong to a session, and all end with it. One reads the output. One writes the
//! input, because writing waits while the program doesn't read. One waits for the end and is the
//! only one that signals the process group: the group's number can't belong to anything else
//! until that thread has collected the process.

use std::{
    io::{self, Read, Write},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::Dimensions,
    sync::FairMutex,
    term::{Config, Osc52, TermMode},
    vte::ansi::{Processor, Rgb, StdSyncHandler},
};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// How long a program may take to end after the hangup, before it's killed.
const GRACE: Duration = Duration::from_millis(500);
const HANGUP: i32 = 1;
const KILL: i32 = 9;

unsafe extern "C" {
    /// From the system's C library, which every program links. It takes two numbers and touches
    /// no memory.
    safe fn killpg(group: i32, signal: i32) -> i32;
}

/// What tells each session that hasn't ended yet to end, and the thread that sees to it.
static SESSIONS: Mutex<Vec<(Sender<()>, JoinHandle<()>)>> = Mutex::new(Vec::new());

/// Stops every session, and waits until they have ended. For quitting.
pub fn stop_all() {
    let mut sessions = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    let sessions = std::mem::take(&mut *sessions);
    for (end, _) in &sessions {
        end.send(()).ok(); // It fails if the session has just ended.
    }
    for (_, ended) in sessions {
        ended.join().ok();
    }
}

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

/// The colours of text and background that the program doesn't colour itself.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub text: Rgb,
    pub background: Rgb,
}

/// Black, red, green, yellow, blue, magenta, cyan and white, and then the bright ones. All but
/// black and white can be read on a light and on a dark background.
const NAMED: [u32; 16] = [
    0x1d1d1f, 0xc93c37, 0x2e8b40, 0xa66f00, 0x2f76d2, 0xa347ba, 0x158592, 0xc7c7cc, //
    0x7c7c82, 0xe5534b, 0x3fa653, 0xc08a1e, 0x4c8fe6, 0xb966cf, 0x2a9fad, 0xf2f2f7,
];

impl Palette {
    /// The colour with this number, as xterm numbers them.
    pub fn color(&self, index: usize) -> Rgb {
        let level = |n: usize| if n == 0 { 0 } else { (55 + 40 * n) as u8 };
        let (r, g, b) = match index {
            0..=15 => {
                let [_, r, g, b] = NAMED[index].to_be_bytes();
                (r, g, b)
            }
            16..=231 => {
                let n = index - 16;
                (level(n / 36), level(n / 6 % 6), level(n % 6))
            }
            232..=255 => {
                let grey = (8 + 10 * (index - 232)) as u8;
                (grey, grey, grey)
            }
            257 => return self.background,
            _ => return self.text,
        };
        Rgb { r, g, b }
    }
}

/// What the emulator asks for. It gets no access to the clipboard.
pub struct Replies {
    input: Sender<Vec<u8>>,
    palette: Palette,
}

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        let reply = match event {
            Event::PtyWrite(reply) => reply,
            // Programs choose colours for a light or a dark background with this.
            Event::ColorRequest(index, reply) => reply(self.palette.color(index)),
            _ => return,
        };
        self.input.send(reply.into_bytes()).ok();
    }
}

/// What a session tells the window.
pub struct Events {
    /// Gets a message when the grid has changed, and closes after the last output.
    pub changed: async_channel::Receiver<()>,
    /// The exit code, after that.
    pub exited: async_channel::Receiver<u32>,
}

/// Dropping it stops the program, without waiting for that.
pub struct Session {
    pub term: Arc<FairMutex<Term<Replies>>>,
    input: Sender<Vec<u8>>,
    size: Size,
    master: Box<dyn MasterPty + Send>,
    end: Sender<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.end.send(()).ok(); // It fails if the program has already ended.
    }
}

impl Session {
    /// Starts a program. This can take a moment, so call it off the UI thread.
    pub fn start(
        command: CommandBuilder,
        size: Size,
        palette: Palette,
    ) -> Result<(Self, Events), String> {
        let text = |e: &dyn std::fmt::Display| e.to_string();
        let pty = native_pty_system().openpty(size.into());
        let pty = pty.map_err(|e| text(&e))?;
        let mut reader = pty.master.try_clone_reader().map_err(|e| text(&e))?;
        let mut writer = pty.master.take_writer().map_err(|e| text(&e))?;
        let child = pty.slave.spawn_command(command).map_err(|e| text(&e))?;

        let (input, typed) = mpsc::channel::<Vec<u8>>();
        let replies = Replies {
            input: input.clone(),
            palette,
        };
        let term = Arc::new(FairMutex::new(emulator(size, replies)));
        let (end, ended) = mpsc::channel();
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
        let (grid, at_end) = (term.clone(), end.clone());
        thread::spawn(move || {
            read(&mut reader, &grid, &change);
            at_end.send(()).ok();
        });
        let stop = thread::spawn(move || {
            exit.try_send(wait(child, &ended)).ok();
        });
        let mut sessions = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.retain(|(_, ended)| !ended.is_finished());
        sessions.push((end.clone(), stop));
        drop(sessions);

        let session = Self {
            term,
            input,
            size,
            master: pty.master,
            end,
        };
        Ok((session, Events { changed, exited }))
    }

    /// Sends bytes to the program, as they are.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        self.input.send(bytes.into()).ok(); // It fails once the program has ended.
    }

    /// Pastes text. The program gets it as one paste if it has asked for that, and nothing in the
    /// text can end the paste early.
    pub fn paste(&self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.write(paste(text, bracketed));
    }

    pub fn resize(&mut self, size: Size) {
        if size != self.size {
            self.size = size;
            self.term.lock().resize(size);
            self.master.resize(size.into()).ok(); // It fails once the program has ended.
        }
    }
}

/// Removes every control character except newline and tab.
pub fn plain(text: &str) -> String {
    let allowed = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    text.chars().filter(allowed).collect()
}

fn paste(text: &str, bracketed: bool) -> String {
    let text = plain(text);
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~")
    } else {
        text
    }
}

fn emulator(size: Size, replies: Replies) -> Term<Replies> {
    let config = Config {
        osc52: Osc52::Disabled,
        ..Config::default()
    };
    Term::new(config, &size, replies)
}

/// Feeds the output to the emulator until the program has closed the terminal.
fn read(
    reader: &mut dyn Read,
    term: &FairMutex<Term<Replies>>,
    changed: &async_channel::Sender<()>,
) {
    let mut parser = Processor::<StdSyncHandler>::new();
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

/// Waits until the program or the app ends the session, stops whatever is left of the program's
/// process group, and returns the exit code.
fn wait(mut child: Box<dyn Child + Send + Sync>, ended: &Receiver<()>) -> u32 {
    ended.recv().ok();
    // The program starts its own session, so its process ID is also its group's number.
    if let Some(group) = child.process_id().and_then(|id| i32::try_from(id).ok()) {
        killpg(group, HANGUP);
        let hung_up = Instant::now();
        // Signal 0 only checks. It fails once the group is empty but for the program itself,
        // which has ended and is collected below.
        while killpg(group, 0) == 0 && hung_up.elapsed() < GRACE {
            thread::sleep(Duration::from_millis(5));
        }
        killpg(group, KILL);
    }
    child.wait().map_or(1, |status| status.exit_code())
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

    pub const PALETTE: Palette = Palette {
        text: Rgb { r: 9, g: 9, b: 9 },
        background: Rgb { r: 1, g: 2, b: 3 },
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

    pub fn is_running(group: i32) -> bool {
        killpg(group, 0) == 0
    }

    fn start(folder: &Path) -> (Session, Events) {
        let mut command = CommandBuilder::new(folder.join("claude"));
        command.cwd(folder);
        Session::start(command, SIZE, PALETTE).unwrap()
    }

    /// Waits until the grid shows `wanted`.
    fn shows(wanted: &str, session: &Session, events: &Events) {
        while !text(&session.term).contains(wanted) {
            block_on(events.changed.recv()).expect("the program ended");
        }
    }

    /// An emulator after this output, and what it replied.
    pub fn after(mut output: &[u8]) -> (FairMutex<Term<Replies>>, mpsc::Receiver<Vec<u8>>) {
        let (input, sent) = mpsc::channel();
        let replies = Replies {
            input,
            palette: PALETTE,
        };
        let term = FairMutex::new(emulator(SIZE, replies));
        let (change, _changed) = async_channel::bounded(1);
        read(&mut output, &term, &change);
        (term, sent)
    }

    #[test]
    fn the_programs_questions_are_answered_but_not_about_the_clipboard() {
        // Reads the clipboard, writes to it, and asks for the background and the cursor.
        let output = b"hi\x1b]52;c;?\x07\x1b]52;c;aGk=\x07\x1b]11;?\x07\x1b[6n";
        let (term, sent) = after(output);
        drop(term);
        let sent = sent.iter().collect::<Vec<_>>().concat();
        let expected = "\x1b]11;rgb:0101/0202/0303\x07\x1b[1;3R";
        assert_eq!(String::from_utf8(sent).unwrap(), expected);
    }

    #[test]
    fn a_paste_cant_end_early() {
        let text = "a\tb\r\nc\x1b[201~\u{9b}201~\u{80}\u{9f}\x7f\x03é";
        let pasted = "a\tb\nc[201~201~é";
        assert_eq!(paste(text, false), pasted);
        assert_eq!(paste(text, true), format!("\x1b[200~{pasted}\x1b[201~"));
    }

    #[test]
    fn output_is_in_the_grid_and_then_comes_the_exit_code() {
        // Something it started still has the terminal open.
        let dir = fake("grid", "sleep 100 & printf hello; exit 3");
        let (session, events) = start(&dir);
        while block_on(events.changed.recv()).is_ok() {}
        assert!(text(&session.term).starts_with("hello "));
        assert_eq!(block_on(events.exited.recv()), Ok(3));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ending_a_session_stops_the_whole_process_group() {
        // Neither process ends by itself when the terminal hangs up, and neither reads its input.
        let script = "trap '' HUP; sleep 100 & printf \"group $$ \"; wait";
        let dir = fake("group", script);
        let (session, events) = start(&dir);
        shows("group", &session, &events);
        let shown = text(&session.term);
        let group = shown.split_whitespace().nth(1).unwrap().parse().unwrap();
        session.write(vec![b'x'; 100_000]);
        assert!(is_running(group));

        drop(session);
        while block_on(events.changed.recv()).is_ok() {}
        assert!(block_on(events.exited.recv()).is_ok(), "it was collected");
        assert!(!is_running(group));
        fs::remove_dir_all(dir).unwrap();
    }
}
