//! The composer for a question about the selected text, and the menu that opens it.

use std::{cell::Cell, rc::Rc};

use document::{Annotation, Length, Mark, Position, Question};
use gpui::{
    AnyElement, App, AvailableSpace, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Pixels,
    Point, Role, Subscription, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};

use crate::{
    ask::AskEvent,
    paper_view::{AskClaude, PaperView},
    scaled_text::ScaledText,
    text_field::{FieldEvent, TextField, boxed},
    theme::Theme,
};

/// Where a passage ends in the window, set by [`text_end`] in each frame that draws it.
pub type TextEnd = Rc<Cell<Option<Point<Pixels>>>>;

pub struct Composer {
    from: Position,
    to: Position,
    /// Around the field and the buttons.
    focus: FocusHandle,
    field: Entity<TextField>,
    _events: Subscription,
    length: Length,
    /// Whether all of the passage is shown.
    expanded: bool,
    end: TextEnd,
}

/// Goes over a text, and notes where the char at byte `at` is.
pub fn text_end(layout: ScaledText, at: usize, end: TextEnd) -> impl IntoElement {
    let note = move |_, _: &mut Window, _: &mut App| {
        if let Some(place) = layout.position_for_index(at) {
            end.set(Some(place + point(px(0.), layout.line_height())));
        }
    };
    canvas(note, |_, _, _, _| {}).absolute().size_full()
}

impl Composer {
    /// Where its text ends, and what to tell.
    pub fn end(&self) -> (Position, TextEnd) {
        (self.to, self.end.clone())
    }
}

impl PaperView {
    /// What C asks about: the selected text, or else the selected highlight, if it's shown.
    /// That can be a question's, because a click picks the newest mark.
    pub fn passage_to_ask(&self, cx: &App) -> Option<(Position, Position)> {
        self.selection.or_else(|| {
            let mut marks = self.marks_shown(cx).iter();
            let mark = marks.find(|a| self.selected == Some(a.id))?;
            let ask = mark.mark == Mark::Highlight;
            ask.then_some((self.position(&mark.from)?, self.position(&mark.to)?))
        })
    }

    /// C, or "Ask Claude" in the menu.
    pub fn open_composer(&mut self, _: &AskClaude, window: &mut Window, cx: &mut Context<Self>) {
        self.asks.menu = None;
        cx.notify();
        let Some((a, b)) = self.passage_to_ask(cx) else {
            return;
        };
        if cfg!(target_family = "wasm") {
            return cx.emit(AskEvent::Terminal(None)); // It says that this needs the Mac app.
        }
        let field = cx.new(|cx| TextField::new("Your question", cx));
        let _events = cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
            FieldEvent::Changed => {}
            FieldEvent::Submitted => this.send_question(window, cx),
            FieldEvent::Cancelled => this.close_composer(window, cx),
        });
        window.focus(&field.focus_handle(cx), cx);
        self.asks.composer = Some(Composer {
            from: a.min(b),
            to: a.max(b),
            focus: cx.focus_handle(),
            field,
            _events,
            length: Length::default(),
            expanded: false,
            end: TextEnd::default(),
        });
    }

    fn close_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asks.composer = None;
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    /// Highlights the passage with the question, unless it's empty, and sends it.
    fn send_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(composer) = &self.asks.composer else {
            return;
        };
        let text = composer.field.read(cx).text().trim().to_string();
        let (from, to) = (self.anchor(composer.from), self.anchor(composer.to));
        let (false, Some(from), Some(to)) = (text.is_empty(), from, to) else {
            return;
        };
        let question = Question {
            text,
            length: composer.length,
            answer: None,
        };
        let mark = Annotation {
            id: 0, // `add` sets it.
            from,
            to,
            mark: Mark::Highlight,
            color: self.color,
            note: None,
            question: Some(question),
        };
        self.selection = None;
        self.show_marks = true; // To see the answer.
        self.close_composer(window, cx);
        let id = self.edit(cx, |doc| doc.add(mark));
        self.ask(id, cx);
    }

    /// Whether the composer has the keyboard.
    pub fn is_composing(&self, window: &Window, cx: &App) -> bool {
        let composer = self.asks.composer.as_ref();
        composer.is_some_and(|composer| composer.focus.contains_focused(window, cx))
    }

    fn composer_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_composer(window, cx),
            "tab" if event.keystroke.modifiers.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The composer, under its text and inside the window. It must not be in the paper's key
    /// context, or the paper would get its keys.
    pub fn composer(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let composer = self.asks.composer.as_ref()?;
        let theme = Theme::for_window(window);
        let button = |label: &'static str, on: bool| {
            div()
                .id(label)
                .debug_selector(|| label.into())
                .role(Role::Button)
                .aria_label(label)
                .focusable()
                .tab_stop(true)
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(theme.divider)
                .when(on, |button| button.bg(theme.accent.opacity(0.15)))
                .focus(|style| style.border_color(theme.accent))
                .cursor_pointer()
        };
        let length = |label, length| {
            let on = composer.length == length;
            let choose = cx.listener(move |this, _, window, cx| {
                if let Some(composer) = &mut this.asks.composer {
                    composer.length = length;
                    // Return sends.
                    window.focus(&composer.field.focus_handle(cx), cx);
                    cx.notify();
                }
            });
            button(label, on).aria_selected(on).on_click(choose)
        };
        let (short, long) = (
            length("Short", Length::Short).child("Short"),
            length("Long", Length::Long).child("Long"),
        );
        let more = match composer.expanded {
            true => "Show less",
            false => "Show all",
        };
        let expand = button(more, false).child(more);
        let expand = expand.on_click(cx.listener(|this, _, window, cx| {
            if let Some(composer) = &mut this.asks.composer {
                composer.expanded = !composer.expanded;
                window.focus(&composer.field.focus_handle(cx), cx);
                cx.notify();
            }
        }));
        let passage = self.covered_text(composer.from, composer.to).join(" ");
        let passage = div()
            .id("passage")
            .debug_selector(|| "passage".into())
            .text_color(theme.muted)
            .map(|quote| match composer.expanded {
                true => quote.max_h(px(200.)).overflow_y_scroll(),
                false => quote.line_clamp(2),
            })
            .child(passage);
        let buttons = div().flex().items_center().gap_2().text_xs();
        let buttons = buttons.child("Answer").child(short).child(long);
        let hint = div()
            .text_color(theme.muted)
            .child("Return to send · Esc to close");
        let card = div()
            .id("composer")
            .debug_selector(|| "composer".into())
            .key_context("Composer")
            .track_focus(&composer.focus)
            .on_key_down(cx.listener(Self::composer_key))
            .role(Role::Dialog)
            .aria_label("Ask Claude")
            .occlude()
            .w(px(360.))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .shadow_md()
            .text_sm()
            .child(passage)
            .child(div().flex().text_xs().child(expand))
            .child(boxed(&composer.field, false, window, cx))
            .child(buttons.child(hint));
        let end = composer.end.clone();
        let place = move |_, window: &mut Window, cx: &mut App| {
            // The text of this frame has already noted where it ends.
            let mut card = anchored()
                .position(end.get().unwrap_or_default())
                .offset(point(px(0.), px(4.)))
                .snap_to_window_with_margin(px(8.))
                .child(card)
                .into_any_element();
            card.prepaint_as_root(Point::default(), AvailableSpace::min_size(), window, cx);
            card
        };
        let overlay = canvas(place, |_, mut card, window, cx| card.paint(window, cx));
        let overlay = deferred(overlay.absolute().size_0()).priority(1);
        Some(overlay.into_any_element())
    }

    /// The paper's menu, where the right click was, if there was something to ask about.
    pub fn menu(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let item = div()
            .id("Ask Claude")
            .debug_selector(|| "Ask Claude".into())
            .role(Role::MenuItem)
            .aria_label("Ask Claude")
            .px_3()
            .py_1()
            .cursor_pointer()
            .hover(|style| style.bg(theme.divider))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_composer(&AskClaude, window, cx);
            }))
            .child("Ask Claude");
        let menu = div()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.asks.menu = None;
                cx.notify();
            }))
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .shadow_md()
            .text_sm()
            .child(item);
        let place = anchored().position(self.asks.menu?);
        let place = place.snap_to_window_with_margin(px(8.)).child(menu);
        Some(deferred(place).priority(1).into_any_element())
    }
}
