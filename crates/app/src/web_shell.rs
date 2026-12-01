//! The browser's HTML shell ↔ the app: the one place they meet.
//!
//! In the browser the top bar (back, title, link field, Open paper, status) is plain HTML
//! (`index.html`, `web/shell.js`) and gpui draws only the paper. The page calls [`open_paper`],
//! [`go_back`], [`save`] and [`choose`]; the app reports back through `window.arxivStatus(state,
//! message, title)`, `arxivSave(state)`, `arxivAsk(message, reason, choices)` and
//! `arxivDownload(name, text)`.

use wasm_bindgen::prelude::*;

use crate::{reader::Choice, saving};

pub enum Command {
    Open(String),
    Back,
    Save,
    Choose(Choice),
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

/// Called by the page for ⌘S.
#[wasm_bindgen]
pub fn save() {
    send(Command::Save);
}

/// Called by the page's buttons about a project that isn't saved, with the name of a [`Choice`].
#[wasm_bindgen]
pub fn choose(choice: &str) {
    let all = [
        Choice::Retry,
        Choice::Export,
        Choice::CloseWithoutSaving,
        Choice::KeepMine,
        Choice::LoadFromDisk,
    ];
    if let Some(choice) = all.into_iter().find(|c| format!("{c:?}") == choice) {
        send(Command::Choose(choice));
    }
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
    #[wasm_bindgen(catch, js_namespace = window, js_name = arxivSave)]
    fn arxiv_save(state: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_namespace = window, js_name = arxivAsk)]
    fn arxiv_ask(message: &str, reason: &str, choices: Vec<String>) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_namespace = window, js_name = arxivDownload)]
    fn arxiv_download(name: &str, text: &str) -> Result<(), JsValue>;
}

fn told(result: Result<(), JsValue>) {
    if let Err(e) = result {
        web_sys::console::warn_1(&format!("the page couldn't show this: {e:?}").into());
    }
}

/// Tells the page whether the project is saved, so it can also warn before the page is left.
pub fn save_status(status: saving::Status) {
    told(arxiv_save(&format!("{status:?}")));
}

/// Opens the page's dialog. Its buttons call [`choose`]; they're sent as name, label, name, …
pub fn ask(message: &str, reason: &str, choices: &[(Choice, &str)]) {
    let choices = choices
        .iter()
        .flat_map(|(choice, label)| [format!("{choice:?}"), label.to_string()]);
    told(arxiv_ask(message, reason, choices.collect()));
}

/// Downloads a text file.
pub fn download(name: &str, text: &str) {
    told(arxiv_download(name, text));
}

/// Tells the page what the app is showing; the page updates its bar and status line.
pub fn status(status: Status, message: &str, title: &str) {
    let state = match status {
        Status::Empty => "empty",
        Status::Loading => "loading",
        Status::Ready => "ready",
        Status::Error => "error",
    };
    told(arxiv_status(state, message, title));
}
