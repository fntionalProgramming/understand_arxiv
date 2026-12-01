//! A program running in a terminal: its process, and the emulator that turns its output into a
//! grid. There are no gpui types here; `terminal.rs` draws the grid.

use std::{
    io::{self, Read},
    sync::mpsc::Sender,
};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::Dimensions,
    sync::FairMutex,
    term::{Config, Osc52},
    vte::ansi::Processor,
};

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

/// What the emulator asks for. It gets no access to the clipboard.
pub struct Replies(Sender<Vec<u8>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(reply) = event {
            self.0.send(reply.into_bytes()).ok();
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
    use std::sync::mpsc;

    use super::*;

    pub const SIZE: Size = Size {
        columns: 80,
        lines: 24,
    };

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
}
