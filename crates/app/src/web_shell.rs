//! The browser's HTML shell ↔ the app: the one place they meet.
//!
//! In the browser the top bar (back, title, link field, Open paper, status) is plain HTML
//! (`index.html`, `web/shell.js`) and gpui draws only the paper. The page calls [`open_paper`] and
//! [`go_back`]; the app reports back through `window.arxivStatus(state, message, title)`.

use wasm_bindgen::prelude::*;

pub enum Command {
    Open(String),
    Back,
    /// Esc, heard by the page while its link field has the keyboard: close an open citation card.
    CloseCard,
}

thread_local! {
    /// Commands wait here until the app's listener (started with the window) picks them up, so a
    /// link submitted while the module is still starting isn't lost.
    static CHANNEL: (async_channel::Sender<Command>, async_channel::Receiver<Command>) =
        async_channel::unbounded();
}

fn send(command: Command) {
    CHANNEL.with(|(tx, _)| {
        // Only fails if the receiver is gone, i.e. the app has shut down.
        let _ = tx.try_send(command);
    });
}

pub fn commands() -> async_channel::Receiver<Command> {
    CHANNEL.with(|(_, rx)| rx.clone())
}

/// Called by the page when the user submits a link.
#[wasm_bindgen]
pub fn open_paper(link: String) {
    send(Command::Open(link));
}

/// Called by the page's Back button.
#[wasm_bindgen]
pub fn go_back() {
    send(Command::Back);
}

/// Called by the page on Esc (see `web/escape.js` for which keys count).
#[wasm_bindgen]
pub fn close_card() {
    send(Command::CloseCard);
}

#[derive(Debug, Clone, Copy)]
pub enum Status {
    Empty,
    Loading,
    Ready,
    Error,
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_namespace = window, js_name = arxivStatus)]
    fn arxiv_status(state: &str, message: &str, title: &str) -> Result<(), JsValue>;
}

/// Tells the page what the app is showing; the page updates its bar and status line.
pub fn status(status: Status, message: &str, title: &str) {
    let state = match status {
        Status::Empty => "empty",
        Status::Loading => "loading",
        Status::Ready => "ready",
        Status::Error => "error",
    };
    if let Err(e) = arxiv_status(state, message, title) {
        web_sys::console::warn_1(&format!("the page has no arxivStatus: {e:?}").into());
    }
}
