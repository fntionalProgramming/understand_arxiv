//! Asking Claude about selected text: sending a question, and the card under its passage.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use document::{Length, Question};
use gpui::{
    AnyElement, App, AvailableSpace, Context, Entity, EventEmitter, Pixels, Point, Role,
    SharedString, Task, TextStyle, Window, canvas, div, point, prelude::*, px,
};

#[cfg(not(target_family = "wasm"))]
use crate::claude;
use crate::{
    composer::{Composer, TextEnd},
    paper_view::{COLUMN_WIDTH, PaperView, ROW_GAP},
    scaled_text::ScaledText,
    system,
    theme::Theme,
};

pub const NOT_INSTALLED: &str = "Claude Code isn't installed";
pub const INSTALL_STEPS: &str = "https://code.claude.com/docs/en/setup";

/// Lengths of a card at 100 %.
const CARD_TEXT: f32 = 13.;
const CARD_PADDING: f32 = 8.;
const CARD_BORDER: f32 = 1.;

/// What the paper needs from the window.
pub enum AskEvent {
    /// A question is sent once it's saved, so save it now.
    Save,
    /// Show the terminal, and ask this question there.
    Terminal(Option<String>),
}

impl EventEmitter<AskEvent> for PaperView {}

/// A question since it was last sent. Dropping it stops Claude Code.
struct Sent {
    question: Question,
    state: State,
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
enum State {
    /// It waits until this version of the project is saved.
    Saving(u64),
    Asking {
        _task: Task<()>,
    },
    Failed(SharedString),
    NotInstalled,
}

/// What a card says about its question.
#[derive(Debug, Clone, PartialEq)]
enum Reply {
    Asking,
    Answer(SharedString),
    Failed(SharedString),
    NotInstalled,
}

#[derive(Clone, PartialEq)]
pub struct Card {
    id: u64,
    question: SharedString,
    reply: Reply,
    open: bool,
}

/// The cards under each list item that has any.
#[derive(Clone, Default)]
pub struct Cards(Rc<HashMap<usize, Vec<Card>>>);

#[derive(Default)]
pub struct Asks {
    #[cfg(not(target_family = "wasm"))]
    pub asker: Option<claude::Asker>,
    sent: HashMap<u64, Sent>,
    closed: HashSet<u64>,
    pub cards: Cards,
    pub composer: Option<Composer>,
    /// Where the menu is.
    pub menu: Option<Point<Pixels>>,
}

impl PaperView {
    /// How questions about this project are asked.
    #[cfg(not(target_family = "wasm"))]
    pub fn with_asker(mut self, asker: claude::Asker) -> Self {
        self.asks.asker = Some(asker);
        self
    }

    /// Stops Claude Code, because the project closes.
    pub fn stop_asking(&mut self) {
        self.asks.sent.clear();
    }

    /// Sends a question that is already in the project, as soon as it's saved.
    pub fn ask(&mut self, id: u64, cx: &mut Context<Self>) {
        let doc = self.doc.read(cx);
        let Some(question) = doc.annotation(id).and_then(|a| a.question.clone()) else {
            return;
        };
        let state = State::Saving(doc.version());
        self.asks.sent.insert(id, Sent { question, state });
        cx.emit(AskEvent::Save);
        self.update_asks(cx);
    }

    /// Brings everything here in line with the project, after any change to it.
    pub fn update_asks(&mut self, cx: &mut Context<Self>) {
        let doc = self.doc.read(cx);
        // A question that is gone or answered needs nothing more.
        self.asks.sent.retain(|id, sent| {
            let mark = doc.annotation(*id);
            mark.is_some_and(|a| a.question.as_ref() == Some(&sent.question))
        });
        let saved = |sent: &Sent| matches!(sent.state, State::Saving(v) if doc.is_saved(v));
        let sent = self.asks.sent.iter().filter(|(_, sent)| saved(sent));
        let ready: Vec<u64> = sent.map(|(id, _)| *id).collect();
        for id in ready {
            self.start_asking(id, cx);
        }
        self.update_cards(cx);
    }

    #[cfg(not(target_family = "wasm"))]
    fn start_asking(&mut self, id: u64, cx: &mut Context<Self>) {
        let mark = self.doc.read(cx).annotation(id);
        let Some((mark, sent)) = mark.zip(self.asks.sent.get(&id)) else {
            return;
        };
        let passage = self.quote(mark).unwrap_or_default();
        let question = claude::question(&passage, &sent.question.text);
        if sent.question.length == Length::Long {
            self.asks.sent.remove(&id);
            return cx.emit(AskEvent::Terminal(Some(question)));
        }
        let Some(asker) = &self.asks.asker else {
            return;
        };
        let reply = cx.background_spawn(asker.clone().ask(question));
        let _task = cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| this.replied(id, reply, cx)).ok();
        });
        if let Some(sent) = self.asks.sent.get_mut(&id) {
            sent.state = State::Asking { _task };
        }
    }

    /// The panel says that this needs the Mac app.
    #[cfg(target_family = "wasm")]
    fn start_asking(&mut self, id: u64, cx: &mut Context<Self>) {
        self.asks.sent.remove(&id);
        cx.emit(AskEvent::Terminal(None));
    }

    #[cfg(not(target_family = "wasm"))]
    fn replied(&mut self, id: u64, reply: Option<Result<String, String>>, cx: &mut Context<Self>) {
        let state = match reply {
            Some(Ok(answer)) => return self.edit(cx, |doc| doc.answer(id, answer)),
            Some(Err(reason)) => State::Failed(reason.into()),
            None => State::NotInstalled,
        };
        if let Some(sent) = self.asks.sent.get_mut(&id) {
            sent.state = state;
        }
        self.update_cards(cx);
    }

    /// Makes the cards again, and has the list measure the rows where they changed. The text at
    /// the top of the view stays where it is.
    pub fn update_cards(&mut self, cx: &mut Context<Self>) {
        let mut cards: HashMap<usize, Vec<Card>> = HashMap::new();
        for mark in self.marks_shown(cx) {
            let (Some(question), Some((block, _))) = (&mark.question, self.position(&mark.to))
            else {
                continue;
            };
            if question.length == Length::Long {
                continue;
            }
            let reply = match (&question.answer, self.asks.sent.get(&mark.id)) {
                (Some(answer), _) => Reply::Answer(answer.clone().into()),
                (None, None) => Reply::Failed("Claude hasn't answered".into()),
                (None, Some(sent)) => match &sent.state {
                    State::Saving(_) | State::Asking { .. } => Reply::Asking,
                    State::Failed(reason) => Reply::Failed(reason.clone()),
                    State::NotInstalled => Reply::NotInstalled,
                },
            };
            let card = Card {
                id: mark.id,
                question: question.text.clone().into(),
                reply,
                open: !self.asks.closed.contains(&mark.id),
            };
            // The title is the first item, before the blocks.
            cards.entry(block + 1).or_default().push(card);
        }
        self.board.moved = true;
        let old = std::mem::replace(&mut self.asks.cards.0, Rc::new(cards));
        let new = &self.asks.cards.0;
        for &row in old.keys().chain(new.keys()) {
            if old.get(&row) != new.get(&row) && row < self.list.item_count() {
                self.list.remeasure_items(row..row + 1);
            }
        }
        cx.notify();
    }
}

impl Cards {
    pub fn card(&self, id: u64) -> Option<&Card> {
        self.0.values().flatten().find(|card| card.id == id)
    }

    /// Whether list item `item` has any.
    pub fn has(&self, item: usize) -> bool {
        self.0.contains_key(&item)
    }

    /// The cards under list item `item`. `names` is whether screen readers get them, because
    /// that must be only once per frame.
    pub fn under(
        &self,
        item: usize,
        view: &Entity<PaperView>,
        zoom: f32,
        names: bool,
        theme: Theme,
        window: &Window,
    ) -> Option<impl IntoElement + use<>> {
        let cards = self.0.get(&item)?.iter();
        let cards = cards.map(|card| card.draw(COLUMN_WIDTH, view, zoom, names, theme, window));
        let column = div().flex().flex_col().gap(px(8. * zoom));
        let column = column.pb(px(ROW_GAP * zoom));
        Some(column.text_size(px(CARD_TEXT * zoom)).children(cards))
    }
}

impl Card {
    /// Draws it. `width` is at 100 %.
    pub fn draw(
        &self,
        width: f32,
        view: &Entity<PaperView>,
        zoom: f32,
        names: bool,
        theme: Theme,
        window: &Window,
    ) -> AnyElement {
        let id = self.id;
        let z = |length: f32| px(length * zoom);
        let button = |label: &'static str, click: fn(&mut PaperView, u64, &mut Context<_>)| {
            let view = view.clone();
            div()
                .id((label, id as usize))
                .debug_selector(|| label.into())
                .when(names, |button| button.role(Role::Button).aria_label(label))
                .text_color(theme.accent)
                .cursor_pointer()
                .on_click(move |_, _, cx: &mut App| view.update(cx, |view, cx| click(view, id, cx)))
                .child(label)
        };
        let toggle = if self.open {
            "Hide answer"
        } else {
            "Show answer"
        };
        let title = div().flex().gap(z(8.)).child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(self.question.clone()),
        );
        let title = title.child(button(toggle, |view, id, cx| {
            if !view.asks.closed.remove(&id) {
                view.asks.closed.insert(id);
            }
            view.update_cards(cx);
        }));
        let retry = || button("Retry", |view, id, cx| view.ask(id, cx));
        let (text, color, actions): (SharedString, _, _) = match &self.reply {
            Reply::Asking => ("Asking Claude…".into(), theme.muted, vec![]),
            Reply::Answer(answer) => (answer.clone(), theme.text, vec![]),
            Reply::Failed(reason) => (reason.clone(), theme.error, vec![retry()]),
            Reply::NotInstalled => {
                let install = button("Open the install steps", |_, _, cx| {
                    system::open_url(INSTALL_STEPS, cx);
                });
                (NOT_INSTALLED.into(), theme.error, vec![install, retry()])
            }
        };
        let status = div().id(("reply", id as usize));
        let status = status.when(names, |status| {
            status.role(Role::Status).aria_label(text.clone())
        });
        div()
            .debug_selector(|| format!("card-{id}"))
            .block_mouse_except_scroll()
            .p(z(CARD_PADDING))
            .flex()
            .flex_col()
            .gap(z(4.))
            .rounded(z(6.))
            .border(z(CARD_BORDER))
            .border_color(theme.divider)
            .bg(theme.surface)
            .text_color(theme.muted)
            .child(title)
            .when(self.open, |card| {
                let style = TextStyle {
                    font_size: px(CARD_TEXT).into(),
                    color,
                    ..window.text_style()
                };
                let width = width - 2. * (CARD_PADDING + CARD_BORDER);
                let text = ScaledText::new(&text, &[], &style, Some(width), zoom, window);
                let actions = div().flex().gap(z(12.)).children(actions);
                card.child(status.child(text.draw())).child(actions)
            })
            .into_any_element()
    }
}

/// The small marker where a passage with a long question ends. A click shows the terminal.
pub fn marker(
    id: u64,
    end: TextEnd,
    view: &Entity<PaperView>,
    zoom: f32,
    names: bool,
    theme: Theme,
) -> impl IntoElement + use<> {
    let label = "Open Claude Code";
    let view = view.clone();
    let marker = div()
        .id(("marker", id as usize))
        .debug_selector(|| format!("marker-{id}"))
        .when(names, |marker| marker.role(Role::Button).aria_label(label))
        .block_mouse_except_scroll()
        .px(px(4. * zoom))
        .rounded(px(4. * zoom))
        .bg(theme.accent)
        .text_color(theme.background)
        .text_size(px(9. * zoom))
        .line_height(px(12. * zoom))
        .cursor_pointer()
        .on_click(move |_, _, cx| view.update(cx, |_, cx| cx.emit(AskEvent::Terminal(None))))
        .child(">_");
    let place = move |_, window: &mut Window, cx: &mut App| {
        // The text, which comes first, has noted where it ends. The marker hangs below it.
        let at = end.get()? - point(px(0.), px(4. * zoom));
        let mut marker = marker.into_any_element();
        marker.prepaint_as_root(at, AvailableSpace::min_size(), window, cx);
        Some(marker)
    };
    let paint = |_, marker: Option<AnyElement>, window: &mut Window, cx: &mut App| {
        if let Some(mut marker) = marker {
            marker.paint(window, cx);
        }
    };
    canvas(place, paint).absolute().size_0()
}

#[cfg(test)]
pub mod tests {
    use std::{fs, path::Path, sync::Arc};

    use document::{Anchor, Annotation, Color, Mark};
    use gpui::{ListOffset, Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        paper_view::{Images, block_texts, prepare},
        session::tests::{fake, is_running},
    };

    /// Runs the `claude` in this folder instead of Claude Code.
    pub fn fake_asker(folder: &Path) -> claude::Asker {
        claude::Asker {
            folders: vec![folder.into(), "/bin".into(), "/usr/bin".into()],
            project: folder.into(),
            paper: "papers/1.md".into(),
        }
    }

    /// Lets the program and the threads run until `done`.
    pub fn wait_until(cx: &mut VisualTestContext, mut done: impl FnMut(&mut App) -> bool) {
        for _ in 0..500 {
            cx.run_until_parked();
            if cx.update(|_, cx| done(cx)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("it took too long");
    }

    /// The list item of the marked paragraph.
    const ROW: usize = 3;

    /// A paper with a short question about a paragraph, which isn't saved yet.
    fn asking<'a>(
        folder: &Path,
        cx: &'a mut TestAppContext,
    ) -> (Entity<PaperView>, u64, &'a mut VisualTestContext) {
        cx.executor().allow_parking();
        let paper = crate::contents::tests::paper(3);
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(Arc::new(prepare(&paper)), Images::new(), cx)
                .with_texts(block_texts(&paper))
                .with_asker(fake_asker(folder))
        });
        let at = |offset| Anchor {
            block: "S1.p2".into(),
            offset,
        };
        let question = Some(Question {
            text: "Why?".into(),
            length: Length::Short,
            answer: None,
        });
        let mark = Annotation {
            id: 0,
            from: at(0),
            to: at(4),
            mark: Mark::Highlight,
            color: Color::Yellow,
            note: None,
            question,
        };
        let id = view.update(cx, |view, cx| view.edit(cx, |doc| doc.add(mark)));
        cx.run_until_parked();
        (view, id, cx)
    }

    /// The project was saved as it is now.
    fn save(view: &Entity<PaperView>, cx: &mut VisualTestContext) {
        view.update(cx, |view, cx| view.edit(cx, |doc| doc.saved(doc.version())));
    }

    fn reply(view: &PaperView) -> Option<Reply> {
        let card = view.asks.cards.0.values().flatten().next()?;
        Some(card.reply.clone())
    }

    fn click(button: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(button).expect(button).center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_question_is_sent_once_saved_and_again_after_a_failure(cx: &mut TestAppContext) {
        let script = "echo run >> runs; [ $(grep -c run runs) = 2 ] || { echo no >&2; exit 1; }
            echo '{\"is_error\":false,\"result\":\"Because.\"}'";
        let folder = fake("card", script);
        let (view, id, cx) = asking(&folder, cx);
        // As in a project that is opened again.
        let failed = |reason: &str| Some(Reply::Failed(reason.to_string().into()));
        let unanswered = failed("Claude hasn't answered");
        assert_eq!(view.read_with(cx, |view, _| reply(view)), unanswered);
        // The card's row is at the top, and partly above the view.
        let place = ListOffset {
            item_ix: ROW,
            offset_in_item: px(5.),
        };
        view.update(cx, |view, _| view.list.scroll_to(place));
        let top = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| {
                assert_eq!(view.list.logical_scroll_top(), place);
                view.list.bounds_for_item(ROW + 1).unwrap().top()
            })
        };

        view.update(cx, |view, cx| view.ask(id, cx));
        let asking = top(cx);
        assert!(!folder.join("runs").exists(), "it isn't saved yet");
        assert_eq!(
            view.read_with(cx, |view, _| reply(view)),
            Some(Reply::Asking)
        );
        save(&view, cx);
        wait_until(cx, |cx| reply(view.read(cx)) == failed("no"));
        assert!(top(cx) > asking, "Retry needs a line");
        view.read_with(cx, |view, cx| {
            let mark = view.doc.read(cx).annotation(id).unwrap();
            assert_eq!(mark.question.as_ref().unwrap().text, "Why?");
        });

        click("Retry", cx);
        let answer = Some(Reply::Answer("Because.".into()));
        wait_until(cx, |cx| reply(view.read(cx)) == answer);
        let open = top(cx);
        click("Hide answer", cx);
        let closed = top(cx);
        assert!(closed < open);
        // A citation's jump draws the rows twice in a frame.
        view.update(cx, |view, cx| view.jump(ROW, cx));
        cx.run_until_parked();
        view.update(cx, |view, cx| view.back_to_text(cx));
        assert_eq!(top(cx), closed);
        view.update(cx, |view, cx| view.edit(cx, |doc| doc.undo()));
        assert!(top(cx) < closed, "the card is gone");
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn undoing_a_question_or_closing_the_project_stops_claude(cx: &mut TestAppContext) {
        let folder = fake(
            "undo",
            "echo $$ > group.tmp; mv group.tmp group; exec sleep 100",
        );
        let (view, id, cx) = asking(&folder, cx);
        let start = |cx: &mut VisualTestContext| -> i32 {
            view.update(cx, |view, cx| view.ask(id, cx));
            save(&view, cx);
            let file = folder.join("group");
            wait_until(cx, |_| file.exists());
            let group = fs::read_to_string(&file).unwrap();
            fs::remove_file(file).unwrap();
            group.trim().parse().unwrap()
        };
        let group = start(cx);
        assert!(is_running(group));
        view.update(cx, |view, _| view.stop_asking());
        wait_until(cx, |_| !is_running(group));
        let group = start(cx);
        view.update(cx, |view, cx| view.edit(cx, |doc| doc.undo()));
        wait_until(cx, |_| !is_running(group));
        assert!(view.read_with(cx, |view, _| reply(view)).is_none());
        fs::remove_dir_all(folder).unwrap();
    }
}
