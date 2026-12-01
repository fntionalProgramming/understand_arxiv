//! Asking Claude about selected text: sending a question, and the card under its passage.

use std::collections::HashMap;

use document::Question;
#[cfg(not(target_family = "wasm"))]
use gpui::AppContext as _;
use gpui::{Context, EventEmitter, SharedString, Task};

#[cfg(not(target_family = "wasm"))]
use crate::claude;
use crate::paper_view::PaperView;

pub const NOT_INSTALLED: &str = "Claude Code isn't installed";
pub const INSTALL_STEPS: &str = "https://code.claude.com/docs/en/setup";

/// What the paper needs from the window.
pub enum AskEvent {
    /// A question is sent once it's saved, so save it now.
    Save,
    #[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
    /// Show the terminal.
    Terminal,
}

impl EventEmitter<AskEvent> for PaperView {}

/// A question since it was last sent. Dropping it stops Claude Code.
struct Sent {
    question: Question,
    state: State,
}

#[allow(dead_code)]
enum State {
    /// It waits until this version of the project is saved.
    Saving(u64),
    Asking {
        _task: Task<()>,
    },
    Failed(SharedString),
    NotInstalled,
}

#[derive(Default)]
pub struct Asks {
    #[cfg(not(target_family = "wasm"))]
    pub asker: Option<claude::Asker>,
    sent: HashMap<u64, Sent>,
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
        cx.notify();
    }

    #[cfg(not(target_family = "wasm"))]
    fn start_asking(&mut self, id: u64, cx: &mut Context<Self>) {
        let (Some(asker), Some(mark)) = (&self.asks.asker, self.doc.read(cx).annotation(id)) else {
            return;
        };
        let Some(sent) = self.asks.sent.get(&id) else {
            return;
        };
        let passage = self.quote(mark).unwrap_or_default();
        let question = claude::question(&passage, &sent.question.text);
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
        cx.emit(AskEvent::Terminal);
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
        cx.notify();
    }
}

#[cfg(test)]
pub mod tests {
    use std::{fs, path::Path, sync::Arc};

    use document::{Anchor, Annotation, Color, Length, Mark};
    use gpui::{App, Entity, TestAppContext, VisualTestContext};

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
        fs::remove_dir_all(folder).unwrap();
    }
}
