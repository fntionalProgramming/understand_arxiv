//! The browser's page ↔ the app: the one place they meet.
//!
//! In the browser, everything but the paper is plain HTML (`index.html`, `web/`). The app holds
//! the state and sends each part of it that changed with `window.arxivShell(part, fields)`. The
//! page sends what the user does with [`shell`].

use std::{cell::RefCell, collections::HashMap};

use gpui::{App, Context, Pixels, Point, point, px};
use project::{Mode, viewport::Zoom};
use wasm_bindgen::prelude::*;

use crate::{
    home::{Command, HELP, Home, Item, Kind, List, NEW, Step},
    import_field::{ArxivImportField, INVALID, State},
    reader::Choice,
};

/// What the user does on the page.
pub enum Action {
    /// The "Home" button.
    Home,
    Save,
    /// The panel's button, or ⌃`.
    Panel,
    Answer(Choice),
    /// The zoom button or a zoom key.
    Zoom(Zoom),
    Mode(Mode),
    /// Safari's pinch: where in the app, and the change, like a `PinchEvent`'s.
    Pinch(Point<Pixels>, f32),
    /// An image file that was chosen or dropped, and where in the app it was dropped.
    Image(Vec<u8>, Option<Point<Pixels>>),
    OnHome(Command),
    /// Typing in the field with this name.
    Type(String, String),
    /// The keyboard left the link field.
    Blur,
}

thread_local! {
    /// Actions wait here until the app's listener (started with the window) picks them up.
    static CHANNEL: (async_channel::Sender<Action>, async_channel::Receiver<Action>) =
        async_channel::unbounded();
    /// What the page shows, by part.
    static SHOWN: RefCell<HashMap<&'static str, Vec<String>>> = RefCell::default();
}

pub fn actions() -> async_channel::Receiver<Action> {
    CHANNEL.with(|(_, rx)| rx.clone())
}

/// Called by the page for everything the user does.
#[wasm_bindgen]
pub fn shell(action: &str, values: Vec<String>) {
    match parse(action, values) {
        // Only fails if the receiver is gone, i.e. the app has shut down.
        Some(action) => CHANNEL.with(|(tx, _)| drop(tx.try_send(action))),
        None => web_sys::console::warn_1(&format!("the page sent a wrong {action}").into()),
    }
}

/// Called by the page with an image file's bytes. `at` is empty, or where it was dropped.
#[wasm_bindgen]
pub fn add_image(bytes: Vec<u8>, at: Vec<f32>) {
    let at = match at[..] {
        [x, y] if x.is_finite() && y.is_finite() => Some(point(px(x), px(y))),
        _ => None,
    };
    CHANNEL.with(|(tx, _)| drop(tx.try_send(Action::Image(bytes, at))));
}

/// Lets the user choose an image file. Browsers only do that during a click.
pub fn choose_image() {
    tell("choose", Vec::new());
}

fn parse(action: &str, values: Vec<String>) -> Option<Action> {
    let mut values = values.into_iter();
    let mut value = || values.next();
    let command = match action {
        "home" => return Some(Action::Home),
        "save" => return Some(Action::Save),
        "panel" => return Some(Action::Panel),
        "answer" => return Some(Action::Answer(choice(&value()?)?)),
        "zoom" => {
            let name = value()?;
            let all = [Zoom::In, Zoom::Out, Zoom::Reset];
            let zoom = all.into_iter().find(|zoom| format!("{zoom:?}") == name);
            return zoom.map(Action::Zoom);
        }
        "mode" => {
            let name = value()?;
            let mut all = [Mode::Focus, Mode::Canvas].into_iter();
            return all.find(|m| format!("{m:?}") == name).map(Action::Mode);
        }
        "pinch" => {
            let mut number = || value()?.parse().ok().filter(|n: &f32| n.is_finite());
            let position = point(px(number()?), px(number()?));
            return Some(Action::Pinch(position, number()?));
        }
        "type" => return Some(Action::Type(value()?, value()?)),
        "blur" => return Some(Action::Blur),
        "focus" => Command::Focus(value()?),
        "step" => Command::Step(step(&value()?)?, value()?.parse().ok()?),
        "open" => Command::Open(value()?),
        "menu" => {
            let id = value()?;
            let mut length = || Some(px(value()?.parse().ok()?));
            Command::Menu(id, Some(point(length()?, length()?)))
        }
        "choose" => {
            let name = value()?;
            Command::Choose(
                Item::ALL
                    .into_iter()
                    .find(|item| format!("{item:?}") == name)?,
            )
        }
        "undo" => Command::Undo,
        "submit" => Command::Submit,
        "cancel" => Command::Cancel,
        _ => return None,
    };
    Some(Action::OnHome(command))
}

fn choice(name: &str) -> Option<Choice> {
    let all = [
        Choice::Retry,
        Choice::Export,
        Choice::CloseWithoutSaving,
        Choice::KeepMine,
        Choice::LoadFromDisk,
    ];
    all.into_iter().find(|c| format!("{c:?}") == name)
}

fn step(key: &str) -> Option<Step> {
    match key {
        "ArrowLeft" => Some(Step::Left),
        "ArrowRight" => Some(Step::Right),
        "ArrowUp" => Some(Step::Up),
        "ArrowDown" => Some(Step::Down),
        _ => None,
    }
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_namespace = window, js_name = arxivShell)]
    fn arxiv_shell(part: &str, fields: Vec<String>) -> Result<(), JsValue>;
}

fn tell(part: &str, fields: Vec<String>) {
    if let Err(e) = arxiv_shell(part, fields) {
        web_sys::console::warn_1(&format!("the page couldn't show this: {e:?}").into());
    }
}

/// Shows a part of the state, unless the page shows it already.
pub fn show(part: &'static str, fields: Vec<String>) {
    let old = SHOWN.with_borrow_mut(|shown| shown.insert(part, fields.clone()));
    if old.as_ref() != Some(&fields) {
        tell(part, fields);
    }
}

/// Opens the dialog about a project that isn't saved.
pub fn ask(message: &str, reason: &str, choices: &[(Choice, &str)]) {
    let mut fields = vec![message.to_string(), reason.to_string()];
    for (choice, label) in choices {
        fields.extend([format!("{choice:?}"), label.to_string()]);
    }
    tell("ask", fields);
}

/// Downloads a text file.
pub fn download(name: &str, text: &str) {
    tell("download", vec![name.to_string(), text.to_string()]);
}

pub fn show_home(home: &Home, cx: &App) {
    let (state, message) = match home.list() {
        List::Loading => ("Loading", ""),
        List::Failed(reason) => ("Failed", reason.as_str()),
        List::Ready(projects) if projects.is_empty() => ("Ready", HELP),
        List::Ready(_) => ("Ready", ""),
    };
    // Before the cards: the name being edited is drawn with them.
    show("form", form(home, cx));
    let mut cards = vec![state.to_string(), message.to_string()];
    for card in home.cards() {
        let broken = if card.broken { "broken" } else { "" };
        cards.extend([card.id, broken.into(), card.name, card.lines.join("\n")]);
    }
    show("cards", cards);
    show("current", vec![home.current().to_string()]);

    let mut menu = Vec::new();
    if let Some(open) = home.menu() {
        let at = open.at.unwrap_or_default();
        menu.extend([at.x, at.y].map(|length| f32::from(length).to_string()));
        menu.push(open.current.to_string());
        for item in &open.items {
            menu.extend([format!("{item:?}"), item.label().to_string()]);
        }
    }
    show("menu", menu);

    let failed = home.failed().filter(|_| !home.has_dialog());
    let failed = failed.map(|reason| reason.to_string());
    let trashed = home.trashed().map(str::to_string);
    show(
        "notice",
        vec![failed.unwrap_or_default(), trashed.unwrap_or_default()],
    );
}

/// The form's kind, project, state, message, name and description.
fn form(home: &Home, cx: &App) -> Vec<String> {
    let Some(form) = home.form() else {
        return Vec::new();
    };
    let failed = home.failed().map(|reason| reason.as_str());
    let edited = if failed.is_some() { "Error" } else { "Idle" };
    let (kind, id, state, message) = match &form.kind {
        Kind::Create(link) => {
            let (state, message) = match link.read(cx).state() {
                State::Idle => ("Idle", ""),
                State::Invalid => ("Invalid", INVALID),
                State::Fetching => ("Fetching", "Fetching paper…"),
                State::Error(reason) => ("Error", reason.as_str()),
                State::Done => ("Done", ""),
            };
            ("Create", NEW, state, message)
        }
        Kind::Details(id) => ("Details", id.as_str(), edited, failed.unwrap_or_default()),
        Kind::Rename(id) => ("Rename", id.as_str(), "Idle", ""),
    };
    let texts = [&form.name, &form.description].map(|field| field.read(cx).text());
    [kind, id, state, message, texts[0], texts[1]]
        .map(str::to_string)
        .into()
}

/// Puts what was typed on the page into the app's field.
pub fn typed(home: &Home, name: &str, text: String, cx: &mut Context<Home>) {
    let Some(form) = home.form() else { return };
    let field = match (name, &form.kind) {
        ("link", Kind::Create(link)) => link.read(cx).field().clone(),
        ("name", _) => form.name.clone(),
        ("description", _) => form.description.clone(),
        _ => return,
    };
    field.update(cx, |field, cx| field.set_text(text, cx));
}

pub fn blurred(home: &Home, cx: &mut Context<Home>) {
    if let Some(Kind::Create(link)) = home.form().map(|form| &form.kind) {
        link.update(cx, ArxivImportField::blurred);
    }
}
