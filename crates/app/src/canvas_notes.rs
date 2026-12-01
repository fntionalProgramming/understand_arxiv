//! Notes and questions on the canvas, beside their passages. They're the paper's annotations,
//! which the Notes panel shows too, and not copies of them.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use document::{Annotation, Length, Position};
use gpui::{
    AnyElement, App, Context, Div, Focusable, MouseButton, MouseDownEvent, Role, SharedString,
    TextStyle, Window, canvas, div, prelude::*, px,
};
use project::{Camera, Point, Rect, Size};

use crate::{
    canvas_view::{BARS_BELOW, MARGIN},
    composer::TextEnd,
    paper_view::{COLUMN_WIDTH, PaperView},
    scaled_text::ScaledText,
    theme::Theme,
};

/// Lengths at 100 %.
const WIDTH: f32 = 260.;
const GAP: f32 = 8.;
const TEXT: f32 = 13.;
const PADDING: f32 = 8.;
/// How tall a note counts as until it's drawn.
const HEIGHT: f32 = 80.;
/// How tall a line of the paper's text is.
const LINE: f32 = 23.25;

/// What's known only once it was drawn, at 100 %. After a change, everything is placed again.
#[derive(Clone, Default)]
pub struct Drawn {
    /// The bottom of the line at each place in the text.
    spots: Rc<RefCell<HashMap<Position, Point>>>,
    heights: Rc<RefCell<HashMap<u64, f32>>>,
    /// How big the arrows' labels are.
    pub labels: Rc<RefCell<HashMap<u64, Size>>>,
}

fn is_note(annotation: &Annotation) -> bool {
    annotation.note.is_some() || annotation.question.is_some()
}

impl PaperView {
    /// The bottom of the line at a place in the text, once it was drawn.
    pub fn noted(&self, at: Position) -> Option<Point> {
        self.board.drawn.spots.borrow().get(&at).copied()
    }

    /// The same, but until it was drawn, the top of its row.
    pub fn spot(&self, at: Position) -> Option<Point> {
        // The title is the first row, before the blocks.
        let top = || {
            Some(Point {
                x: 0.,
                y: self.board.row_top(at.0 + 1)?,
            })
        };
        self.noted(at).or_else(top)
    }

    /// Where the notes and questions are: next to their passage, or else below the one above.
    pub fn note_rects(&self, cx: &App) -> HashMap<u64, Rect> {
        let notes = self.marks_shown(cx).iter().filter(|a| is_note(a));
        let notes = notes.filter_map(|a| Some((a.id, self.spot(self.position(&a.from)?)?.y)));
        let mut notes: Vec<_> = notes.collect();
        notes.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let heights = self.board.drawn.heights.borrow();
        let mut free = 0_f32;
        let rects = notes.into_iter().map(|(id, spot)| {
            let y = (spot - LINE).max(free);
            let height = heights.get(&id).copied().unwrap_or(HEIGHT);
            free = y + height + GAP;
            let x = COLUMN_WIDTH + MARGIN + GAP;
            let width = WIDTH;
            (
                id,
                self.board.kept(Rect {
                    x,
                    y,
                    width,
                    height,
                }),
            )
        });
        rects.collect()
    }

    /// The places in these blocks that have to be noted when they're drawn.
    pub fn spots_to_note(&self, rows: &std::ops::Range<usize>, cx: &App) -> Vec<Position> {
        let known = self.board.drawn.spots.borrow();
        let notes = self.marks_shown(cx).iter().filter(|a| is_note(a));
        let dragged = self.board.dragged_arrow().map(|(arrow, _)| arrow);
        let arrows = self.doc.read(cx).arrows().iter().chain(dragged);
        let ends = arrows.flat_map(|arrow| self.passage_ends(arrow));
        let spots = notes.filter_map(|a| self.position(&a.from)).chain(ends);
        let new = |at: &Position| rows.contains(&(at.0 + 1)) && !known.contains_key(at);
        spots.filter(new).collect()
    }

    /// Goes after the rows, and notes where these places are now.
    pub fn note_spots(
        &self,
        ends: Vec<(Position, TextEnd)>,
        camera: Camera,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (spots, view) = (self.board.drawn.spots.clone(), cx.entity());
        let area = self.board.view.clone();
        let note = move |_, window: &mut Window, _: &mut App| {
            let mut changed = false;
            for (position, end) in ends {
                if let Some(end) = end.get() {
                    let end = end - area.get().origin;
                    let (x, y) = (end.x.into(), end.y.into());
                    let spot = camera.to_doc(Point { x, y });
                    changed |= spots.borrow_mut().insert(position, spot).is_none();
                }
            }
            if changed {
                window.on_next_frame(move |_, cx| view.update(cx, Self::place_again));
            }
        };
        canvas(note, |_, _, _, _| {}).absolute().size_0()
    }

    /// Something on the canvas moved or changed its size.
    pub fn place_again(&mut self, cx: &mut Context<Self>) {
        self.board.moved = true;
        cx.notify();
    }

    /// Draws one note or question where `place` is, if it's still there. Below 30 %, it's as tall
    /// as `height` and its text is a bar.
    pub fn draw_note(
        &self,
        id: u64,
        place: Div,
        height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let annotation = self.doc.read(cx).annotation(id)?;
        let (theme, zoom) = (Theme::for_window(window), self.board.scale());
        let z = |length: f32| px(length * zoom);
        let selected = self.selected == Some(id);
        let bordered = |element: Div| {
            let color = if selected {
                theme.accent
            } else {
                theme.divider
            };
            let element = element.rounded(z(6.)).border_1().border_color(color);
            element.bg(theme.background)
        };
        if zoom < BARS_BELOW {
            let bar = div().size_full().bg(theme.divider);
            let note = bordered(place).h(z(height)).p(z(PADDING)).child(bar);
            return Some(note.into_any_element());
        }
        let text = |text: &String, color| {
            let style = TextStyle {
                font_size: px(TEXT).into(),
                color,
                ..window.text_style()
            };
            let width = Some(WIDTH - 2. * PADDING);
            let text = SharedString::from(text);
            ScaledText::new(&text, &[], &style, width, zoom, window).draw()
        };
        // Short questions have a card with their answer, like in the reading view.
        let question = annotation.question.as_ref();
        let card = self.asks.cards.card(id);
        let card = card.map(|card| card.draw(WIDTH, &cx.entity(), zoom, true, theme, window));
        let long = question.filter(|question| question.length == Length::Long);
        let long = long.map(|question| text(&question.text, theme.muted));
        let note = annotation.note.as_ref();
        let name = note.or(question.map(|question| &question.text));
        let name = name.cloned().unwrap_or_default();
        let texts = long
            .into_iter()
            .chain(note.map(|note| text(note, theme.text)));
        let texts: Vec<_> = texts.collect();
        let texts = (!texts.is_empty()).then(|| {
            let note = div().w_full().flex().flex_col().gap(z(4.)).p(z(PADDING));
            bordered(note).children(texts)
        });
        let (heights, view) = (self.board.drawn.heights.clone(), cx.entity());
        let measure = canvas(
            move |bounds, window, _| {
                let height = f32::from(bounds.size.height) / zoom;
                let mut heights = heights.borrow_mut();
                // Less than that is just how it's rounded to whole pixels at this zoom level.
                if heights
                    .get(&id)
                    .is_none_or(|old| (old - height).abs() * zoom > 2.)
                {
                    heights.insert(id, height);
                    window.on_next_frame(move |_, cx| view.update(cx, Self::place_again));
                }
            },
            |_, _, _, _| {},
        );
        let press = cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            this.press_note(id, event, window, cx);
        });
        let note = place
            .id(("canvas-note", id as usize))
            .debug_selector(|| format!("canvas-note-{id}"))
            .role(Role::Note)
            .aria_label(name)
            .block_mouse_except_scroll()
            .on_mouse_down(MouseButton::Left, press)
            .flex()
            .flex_col()
            .gap(z(4.))
            .text_size(z(TEXT))
            .children(card)
            .children(texts)
            .child(measure.absolute().inset_0());
        Some(note.into_any_element())
    }

    /// Selects it. The second press of a double-click edits the note, in the Notes panel.
    fn press_note(
        &mut self,
        id: u64,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle(cx), cx);
        self.selection = None;
        self.selected = Some(id);
        self.board.selected = None;
        if event.click_count == 2 {
            self.edit_note(id, window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use document::{Color, Mark, Question};
    use gpui::{Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext};
    use project::ProjectDoc;

    use super::*;
    use crate::canvas_view::tests::{frame, open_canvas};

    fn note(id: u64, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
        cx.debug_bounds(format!("canvas-note-{id}").leak())
    }

    #[gpui::test]
    fn notes_and_questions_are_beside_their_passages(cx: &mut TestAppContext) {
        let (view, cx) = open_canvas(cx);
        let mut add = |from: Position, note: Option<&str>, question: Option<Question>| {
            let id = view.update(cx, |v, cx| {
                let annotation = Annotation {
                    id: 0,
                    from: v.anchor(from).unwrap(),
                    to: v.anchor((from.0, from.1 + 3)).unwrap(),
                    mark: Mark::Highlight,
                    color: Color::Yellow,
                    note: note.map(Into::into),
                    question,
                };
                v.edit(cx, |doc| doc.add(annotation))
            });
            frame(cx);
            frame(cx);
            id
        };
        let question = Question {
            text: "Why?".into(),
            length: Length::Short,
            answer: Some("Because.".into()),
        };
        // In the middle of a word.
        let first = add((29, 820), Some("A note"), None);
        let second = add((29, 820), None, Some(question));
        let far = add((200, 0), Some("Far away"), None);
        let plain = add((29, 0), None, None);
        let height = view.read_with(cx, |v, _| v.board.row_top(31));

        let (a, b) = (note(first, cx).unwrap(), note(second, cx).unwrap());
        let text = cx.debug_bounds("text-29-818").expect("the passage");
        assert!((a.top() - text.top()).abs() < px(LINE), "{a:?} {text:?}");
        assert!(a.left() > text.right());
        assert!(b.top() >= a.bottom() && b.top() - a.bottom() < px(2. * GAP));
        assert!(note(plain, cx).is_none(), "it has nothing to show");
        // It isn't near the view, so it isn't laid out.
        assert!(note(far, cx).is_none());
        assert!(!view.read_with(cx, |v, _| v.board.drawn.heights.borrow().contains_key(&far)));

        // It's the same note: a click selects it, and it can be edited in the panel.
        let at = a.origin + gpui::point(px(5.), px(5.));
        cx.simulate_click(at, Modifiers::none());
        assert_eq!(view.read_with(cx, |v, _| v.selected), Some(first));
        view.update(cx, |v, cx| {
            v.edit(cx, |doc| doc.type_note(first, Some("New ".repeat(99))))
        });
        frame(cx);
        frame(cx);
        assert!(note(first, cx).unwrap().size.height > a.size.height);
        assert!(
            note(second, cx).unwrap().top() > b.top(),
            "there's less room"
        );
        // Undo reaches it here too, and the rows haven't moved.
        cx.simulate_keystrokes("cmd-z");
        frame(cx);
        frame(cx);
        assert_eq!(note(second, cx), Some(b));
        view.update(cx, |v, cx| v.edit(cx, ProjectDoc::note_done));
        assert_eq!(view.read_with(cx, |v, _| v.board.row_top(31)), height);
    }
}
