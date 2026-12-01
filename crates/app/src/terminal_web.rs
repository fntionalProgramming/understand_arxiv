//! Stands in for `terminal.rs` in the browser, which can't run Claude Code.

use std::sync::Arc;

use gpui::{App, Context, FocusHandle, Focusable, Role, Window, div, prelude::*};
use store::Store;

use crate::saving::Texts;

const MESSAGE: &str = "Claude Code needs the Mac app";

pub struct Terminal {
    focus: FocusHandle,
}

impl Terminal {
    pub fn new(_: Arc<Store>, _: String, _: bool, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        Self { focus }
    }

    pub fn with_texts(self, _: Texts) -> Self {
        self
    }

    pub fn open(&mut self, _: Option<String>, _: &Window, _: &mut Context<Self>) {}

    pub fn stop(&mut self) {}
}

impl Focusable for Terminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Terminal {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let message = div()
            .id("terminal-status")
            .role(Role::Status)
            .aria_label(MESSAGE)
            .child(MESSAGE);
        div()
            .track_focus(&self.focus)
            .size_full()
            .px_2()
            .text_sm()
            .child(message)
    }
}
