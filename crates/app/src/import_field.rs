//! The field for the arXiv link or ID of a paper to import. It checks what was entered, and its
//! owner fetches the paper and reports back.

use arxiv::{ArxivId, parse_id};
use gpui::{
    Context, Entity, EventEmitter, Focusable, SharedString, Subscription, Window, prelude::*,
};

use crate::text_field::{self, FieldEvent, TextField};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Idle,
    /// `field.invalid`
    Invalid,
    /// `dialog.busy`
    Fetching,
    /// `dialog.error`, with the reason.
    Error(SharedString),
    Done,
}

/// What the field shows while it's [`State::Invalid`].
pub const INVALID: &str = "Enter an arXiv link or ID, for example 2401.12345";

/// The paper to fetch. The owner answers with [`ArxivImportField::failed`] or
/// [`done`](ArxivImportField::done).
pub struct Submitted(pub ArxivId);

pub struct ArxivImportField {
    field: Entity<TextField>,
    state: State,
    _events: [Subscription; 2],
}

impl EventEmitter<Submitted> for ArxivImportField {}

impl ArxivImportField {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field =
            cx.new(|cx| TextField::new("Paste an arXiv link or ID", cx).named("arXiv link or ID"));
        let focus = field.focus_handle(cx);
        Self {
            _events: [
                cx.subscribe(&field, |this, _, event, cx| match event {
                    FieldEvent::Changed => this.changed(cx),
                    FieldEvent::Submitted => this.submit(cx),
                    FieldEvent::Cancelled => {}
                }),
                cx.on_blur(&focus, window, |this, _, cx| this.blurred(cx)),
            ],
            field,
            state: State::Idle,
        }
    }

    pub fn field(&self) -> &Entity<TextField> {
        &self.field
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Editing starts again after a problem, but not during a fetch.
    fn changed(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, State::Invalid | State::Error(_)) {
            self.set(State::Idle, cx);
        }
    }

    /// Checks what was entered so far; nothing entered isn't wrong yet.
    pub fn blurred(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text().trim();
        if self.state == State::Idle && !text.is_empty() && parse_id(text).is_err() {
            self.set(State::Invalid, cx);
        }
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if self.state == State::Fetching {
            return;
        }
        match parse_id(self.field.read(cx).text()) {
            Ok(id) => {
                self.set(State::Fetching, cx);
                cx.emit(Submitted(id));
            }
            Err(_) => self.set(State::Invalid, cx),
        }
    }

    pub fn failed(&mut self, reason: String, cx: &mut Context<Self>) {
        self.set(State::Error(reason.into()), cx);
    }

    pub fn done(&mut self, cx: &mut Context<Self>) {
        self.set(State::Done, cx);
    }

    fn set(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        cx.notify();
    }
}

impl Render for ArxivImportField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = (self.state == State::Invalid).then_some(INVALID);
        text_field::labelled(&self.field, error, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn the_field_checks_a_link_when_left_and_submits_one_id(cx: &mut TestAppContext) {
        cx.update(text_field::bind_keys);
        let (import, cx) = cx.add_window_view(ArxivImportField::new);
        let submitted = Rc::new(RefCell::new(Vec::new()));
        let seen = submitted.clone();
        cx.update(|window, cx| {
            let on_submit = cx.subscribe(&import, move |_, Submitted(id), _| {
                seen.borrow_mut().push(id.to_string());
            });
            on_submit.detach();
            window.activate_window();
            window.focus(&import.read(cx).field.focus_handle(cx), cx);
        });
        let state = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            import.read_with(cx, |import, _| import.state.clone())
        };
        cx.simulate_input("not a link");
        assert_eq!(state(cx), State::Idle, "it isn't checked while typing");
        cx.update(|window, cx| window.blur(cx));
        assert_eq!(state(cx), State::Invalid);

        cx.update(|window, cx| window.focus(&import.read(cx).field.focus_handle(cx), cx));
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("arxiv.org/nothing");
        assert_eq!(state(cx), State::Idle);
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input(" https://arxiv.org/pdf/hep-th/9901001v2 ");
        cx.simulate_keystrokes("enter enter");
        assert_eq!(state(cx), State::Fetching);
        assert_eq!(*submitted.borrow(), ["hep-th/9901001v2"]);

        import.update(cx, |import, cx| import.failed("No network".into(), cx));
        assert_eq!(state(cx), State::Error("No network".into()));
        cx.simulate_keystrokes("enter");
        import.update(cx, ArxivImportField::done);
        assert_eq!((state(cx), submitted.borrow().len()), (State::Done, 2));
    }
}
