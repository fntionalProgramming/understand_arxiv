//! The arrows on the canvas.

use document::{Anchor, Position};
use gpui::{
    AnyElement, App, Context, DispatchPhase, Div, Entity, Focusable, HitboxBehavior, MouseButton,
    MouseDownEvent, Pixels, Role, SharedString, TextStyle, Window, canvas, div, prelude::*, px,
    relative,
};
use project::{Arrow, End, Object, Point, Rect, Shape, Side, Size, Target, hits, midpoint};

use crate::{
    canvas_items::Tool,
    canvas_view::{BARS_BELOW, Drag, Gesture},
    paper_view::PaperView,
    scaled_text::ScaledText,
    theme::Theme,
};

/// Lengths at 100 %.
const LINE: f32 = 2.;
const HEAD: f32 = 12.;
const TEXT: f32 = 13.;
const PADDING: f32 = 4.;
/// Labels break their lines at this width.
const LABEL_WIDTH: f32 = 200.;
/// How big a label counts as until it's drawn.
const LABEL: Size = Size {
    width: LABEL_WIDTH,
    height: 26.,
};
/// How near to an item an arrow's end snaps to it, in px.
const SNAP: f32 = 8.;
/// How big the dots at a selected arrow's ends are.
const HANDLE: Pixels = px(12.);
/// How far an arrow to a passage ends above the bottom of the line. That's just under the
/// letters, but still in the line.
const UNDER: f32 = 2.;

impl Drag {
    /// The end that's dragged.
    fn end(&mut self) -> &mut End {
        match self.head {
            true => &mut self.arrow.to,
            false => &mut self.arrow.from,
        }
    }
}

/// Goes over the rows and all objects, so a press on an arrow doesn't reach what's under it.
/// Everything that's over the canvas still gets its presses first.
pub fn arrow_presses(view: Entity<PaperView>) -> impl IntoElement {
    canvas(
        |area, window, _| window.insert_hitbox(area, HitboxBehavior::Normal),
        move |_, area, window, _| {
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                let left = event.button == MouseButton::Left;
                if left && phase == DispatchPhase::Bubble && area.is_hovered(window) {
                    view.update(cx, |this, cx| this.press_arrow(event, window, cx));
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

impl PaperView {
    /// Starts dragging the selected arrow's end under the pointer, or else selects the arrow
    /// there. The second press of a double-click edits its label.
    fn press_arrow(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.board.tool == Some(Tool::Arrow) {
            return; // This press starts a new one.
        }
        let at = self.board.to_doc(event.position);
        if let Some((arrow, head)) = self.end_under(at, cx) {
            cx.stop_propagation();
            window.focus(&self.focus_handle(cx), cx);
            let new = false;
            return self.start_drag(
                Drag {
                    new,
                    arrow,
                    head,
                    at,
                },
                cx,
            );
        }
        let Some(id) = self.arrow_at(at, cx) else {
            return;
        };
        cx.stop_propagation();
        window.focus(&self.focus_handle(cx), cx);
        self.select_object(Object::Arrow(id), cx);
        if event.click_count == 2 {
            self.edit_text(Object::Arrow(id), window, cx);
        }
    }

    /// The selected arrow, if one of its ends is here, and whether that's its head.
    fn end_under(&self, at: Point, cx: &App) -> Option<(Arrow, bool)> {
        let Some(Object::Arrow(id)) = self.board.selected else {
            return None;
        };
        let path = self.board.paths.get(&id)?;
        let is_here = |end: &Point| hits(&[*end, *end], at, self.board.scale());
        let head = path.last().is_some_and(is_here);
        let here = head || path.first().is_some_and(is_here);
        let arrow = self.doc.read(cx).arrow(id).filter(|_| here);
        arrow.map(|arrow| (arrow.clone(), head))
    }

    /// Starts a new arrow at a point in the window. `text` is what's there in the paper's text.
    pub fn start_arrow(
        &mut self,
        at: gpui::Point<Pixels>,
        text: Option<Position>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle(cx), cx);
        self.selection = None;
        self.selected = None;
        self.board.selected = None;
        let from = self.end_for(at, text, cx);
        let arrow = Arrow {
            id: 0, // `add_arrow` sets it.
            to: from.clone(),
            from,
            shape: Shape::default(),
            label: None,
        };
        let (new, head, at) = (true, true, self.board.to_doc(at));
        self.start_drag(
            Drag {
                new,
                arrow,
                head,
                at,
            },
            cx,
        );
    }

    fn start_drag(&mut self, drag: Drag, cx: &mut Context<Self>) {
        self.cites.text_moved(cx);
        self.cites.discard_hit();
        self.board.gesture = Some(Gesture::Arrow(drag));
        cx.notify();
    }

    /// Moves the dragged end of an arrow, if there is one, to a point in the window.
    pub fn drag_arrow(
        &mut self,
        at: gpui::Point<Pixels>,
        text: Option<Position>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.board.dragged_arrow().is_none() {
            return false;
        }
        let end = self.end_for(at, text, cx);
        let at = self.board.to_doc(at);
        if let Some(Gesture::Arrow(drag)) = &mut self.board.gesture {
            drag.at = at;
            *drag.end() = end;
        }
        self.cites.discard_hit();
        cx.notify();
        true
    }

    /// What an end at a point in the window is bound to: the nearest side of an item, or else
    /// the sentence there.
    fn end_for(&self, at: gpui::Point<Pixels>, text: Option<Position>, cx: &App) -> End {
        let at = self.board.to_doc(at);
        let near = SNAP / self.board.scale();
        let (width, height) = (near, near);
        let near = Rect::around(&[at]).map(|point| point.grown(Size { width, height }));
        let item = near.and_then(|near| self.board.item_in(near));
        let item = item.and_then(|id| self.doc.read(cx).item(id));
        let target = match item {
            Some(item) => Some(Target::Side {
                item: item.id,
                side: Side::nearest(item.bounds, at),
            }),
            None => {
                let sentence = text.and_then(|text| self.sentence_at(text));
                sentence.map(|(from, to)| Target::Text { from, to })
            }
        };
        target.map_or_else(|| End::Free(self.board.kept_point(at)), End::Bound)
    }

    /// The end of a drag: one command. An arrow can't start and end in the same place, so then
    /// there's no new one, or the old one stays as it was.
    pub fn save_arrow(&mut self, drag: Drag, cx: &mut Context<Self>) {
        let Drag {
            new, arrow, head, ..
        } = drag;
        let path = self.arrow_path(&arrow, cx).unwrap_or_default();
        let is_long = path.first().zip(path.last()).is_some_and(|(from, to)| {
            arrow.from != arrow.to && !hits(&[*from, *from], *to, self.board.scale())
        });
        if !is_long {
            return;
        }
        if new {
            self.board.tool = None;
            let id = self.edit(cx, |doc| doc.add_arrow(arrow));
            return self.select_object(Object::Arrow(id), cx);
        }
        self.edit(cx, |doc| {
            doc.edit_arrow(arrow.id, |old| match head {
                true => old.to = arrow.to,
                false => old.from = arrow.from,
            });
        });
    }

    /// The newest arrow whose line or label is here.
    fn arrow_at(&self, at: Point, cx: &App) -> Option<u64> {
        let mut arrows = self.doc.read(cx).arrows().iter().rev();
        let here = arrows.find(|arrow| {
            self.board.paths.get(&arrow.id).is_some_and(|path| {
                let label = self.label_size(arrow);
                let label = label.and_then(|size| label_rect(path, size));
                hits(path, at, self.board.scale()) || label.is_some_and(|rect| rect.contains(at))
            })
        });
        here.map(|arrow| arrow.id)
    }

    /// How big the arrow's label is, if it has one.
    fn label_size(&self, arrow: &Arrow) -> Option<Size> {
        arrow.label.as_ref()?;
        let drawn = self.board.drawn.labels.borrow().get(&arrow.id).copied();
        Some(drawn.unwrap_or(LABEL))
    }

    /// The arrow's points, unless one of its ends is nowhere. Until the passage it's bound to was
    /// drawn, it ends at the top of its row, or at the pointer while it's dragged there.
    pub fn arrow_path(&self, arrow: &Arrow, cx: &App) -> Option<Vec<Point>> {
        let doc = self.doc.read(cx);
        let item = |id| doc.item(id).map(|item| self.board.bounds(item));
        arrow.path(item, |from, to| {
            let dragged = || match self.board.snapped_to()? {
                Target::Text { from: f, to: t } if (f, t) == (from, to) => {
                    Some(self.board.dragged_arrow()?.1)
                }
                _ => None,
            };
            let point = self.passage_point(from, to).or_else(dragged);
            point.or_else(|| self.spot(self.position(to)?))
        })
    }

    /// The first and last char of each passage that the arrow is bound to.
    pub fn passage_ends(&self, arrow: &Arrow) -> impl Iterator<Item = Position> {
        let ends = [&arrow.from, &arrow.to].into_iter();
        let ends = ends.filter_map(|end| match end {
            End::Bound(Target::Text { from, to }) => self.first_and_last(from, to),
            _ => None,
        });
        ends.flatten()
    }

    fn first_and_last(&self, from: &Anchor, to: &Anchor) -> Option<[Position; 2]> {
        let (block, end) = self.position(to)?;
        Some([self.position(from)?, (block, end.saturating_sub(1))])
    }

    /// Under the middle of a passage on one line, or else under its last char. The first char of
    /// a line is noted as the end of the line before it, so where a passage starts can be on
    /// another line, but not where it ends.
    fn passage_point(&self, from: &Anchor, to: &Anchor) -> Option<Point> {
        let [first, last] = self.first_and_last(from, to)?.map(|at| self.noted(at));
        let (first, Point { x, y }) = (first?, last?);
        let one_line = (first.y - y).abs() < UNDER;
        Some(Point {
            x: if one_line { (first.x + x) / 2. } else { x },
            y: y - UNDER,
        })
    }

    /// The box around an arrow with this path, its head and its label.
    pub fn arrow_rect(&self, arrow: &Arrow, path: &[Point]) -> Option<Rect> {
        let (width, height) = (HEAD, HEAD);
        let line = Rect::around(path)?.grown(Size { width, height });
        let label = self.label_size(arrow);
        let label = label.and_then(|size| label_rect(path, size));
        Some(label.map_or(line, |label| line.union(label)))
    }

    /// Draws an arrow that goes along this path.
    pub fn draw_arrow(
        &self,
        arrow: &Arrow,
        path: &[Point],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (id, zoom) = (arrow.id, self.board.scale());
        let theme = Theme::for_window(window);
        let rect = Rect::around(path)?;
        let dragged = self.board.dragged_arrow();
        let selected = self.board.selected == Some(Object::Arrow(id))
            || dragged.is_some_and(|(dragged, _)| dragged.id == id);
        let color = if selected { theme.accent } else { theme.text };
        let ends = path.first().zip(path.last()).filter(|_| selected);
        let ends = ends.map(|(from, to)| {
            [
                ("arrow-start", "Move arrow start", *from),
                ("arrow-end", "Move arrow end", *to),
            ]
        });
        let ends = ends.into_iter().flatten();
        let ends = ends.map(|(name, label, Point { x, y })| {
            let (width, height) = (0., 0.);
            let handle = div()
                .id(name)
                .debug_selector(|| name.into())
                .role(Role::Button)
                .aria_label(label)
                .absolute()
                .left(-HANDLE / 2.)
                .top(-HANDLE / 2.)
                .size(HANDLE)
                .rounded_full()
                .border_2()
                .border_color(theme.accent)
                .bg(theme.background);
            let place = self.board.place(Rect {
                x,
                y,
                width,
                height,
            });
            place.child(handle)
        });
        let name = arrow.label.clone().unwrap_or_else(|| "Arrow".into());
        let points = path.iter().map(|point| {
            let (x, y) = (point.x - rect.x, point.y - rect.y);
            gpui::point(px(x * zoom), px(y * zoom))
        });
        let points: Vec<_> = points.collect();
        let line = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let points: Vec<_> = points.iter().map(|point| bounds.origin + *point).collect();
                paint(&points, zoom, color, window);
            },
        );
        let line = self
            .board
            .place(rect)
            .h(px(rect.height * zoom))
            .id(("arrow", id as usize))
            .debug_selector(|| format!("arrow-{id}"))
            .role(Role::Image)
            .aria_label(name)
            .child(line.absolute().inset_0());
        let label = self.draw_label(arrow, path, theme, window, cx);
        let arrow = div().absolute().inset_0().child(line).children(ends);
        let arrow = arrow.children(label);
        Some(arrow.into_any_element())
    }

    /// Below 30 %, its text is a bar.
    fn draw_label(
        &self,
        arrow: &Arrow,
        path: &[Point],
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (id, zoom) = (arrow.id, self.board.scale());
        let text = SharedString::from(arrow.label.as_ref()?);
        let labels = &self.board.drawn.labels;
        let (size, text) = if zoom < BARS_BELOW {
            let bar = div().size_full().bg(theme.divider).into_any_element();
            (self.label_size(arrow)?, bar)
        } else {
            let style = label_style(theme, window);
            let width = Some(LABEL_WIDTH - 2. * PADDING);
            let text = ScaledText::new(&text, &[], &style, width, zoom, window);
            let (width, height) = text.size();
            let size = Size {
                width: width + 2. * PADDING,
                height: height + 2. * PADDING,
            };
            if labels.borrow_mut().insert(id, size) != Some(size) {
                let view = cx.entity();
                window.on_next_frame(move |_, cx| view.update(cx, Self::place_again));
            }
            (size, text.draw().into_any_element())
        };
        let rect = label_rect(path, size)?;
        let label = self
            .board
            .place(rect)
            .h(px(rect.height * zoom))
            .debug_selector(|| format!("label-{id}"))
            .p(px(PADDING * zoom))
            .rounded(px(4. * zoom))
            .overflow_hidden()
            .bg(theme.surface)
            .child(text);
        Some(label.into_any_element())
    }
}

impl PaperView {
    /// The box for writing an arrow's label, which covers the drawn one: how it looks, where it
    /// is, its padding and its text's style.
    pub fn label_editor(
        &self,
        id: u64,
        theme: Theme,
        window: &Window,
        cx: &App,
    ) -> Option<(Div, Rect, f32, TextStyle)> {
        let size = self.label_size(self.doc.read(cx).arrow(id)?);
        let size = Size {
            width: LABEL_WIDTH,
            ..size.unwrap_or(LABEL)
        };
        let rect = label_rect(self.board.paths.get(&id)?, size)?;
        let place = self.board.place(rect).border_1().border_color(theme.accent);
        let place = place.rounded(px(4. * self.board.scale())).bg(theme.surface);
        Some((place, rect, PADDING, label_style(theme, window)))
    }
}

fn label_style(theme: Theme, window: &Window) -> TextStyle {
    TextStyle {
        font_size: px(TEXT).into(),
        line_height: relative(1.4),
        color: theme.text,
        ..window.text_style()
    }
}

/// Where a label of this size is: in the middle of its arrow.
fn label_rect(path: &[Point], size: Size) -> Option<Rect> {
    let Point { x, y } = midpoint(path)?;
    let Size { width, height } = size;
    Some(Rect {
        x: x - width / 2.,
        y: y - height / 2.,
        width,
        height,
    })
}

/// The line, up to the arrowhead, and the arrowhead at its end.
fn paint(points: &[gpui::Point<Pixels>], zoom: f32, color: gpui::Hsla, window: &mut Window) {
    let Some((&tip, rest)) = points.split_last() else {
        return;
    };
    // The last line can be empty.
    let Some((at, &before)) = rest.iter().enumerate().rfind(|(_, point)| **point != tip) else {
        return;
    };
    let (way, length) = (tip - before, (tip - before).magnitude() as f32);
    let way = way * (px(HEAD * zoom).as_f32().min(length) / length);
    let (back, across) = (tip - way, gpui::point(-way.y, way.x) * 0.5);
    let mut line = gpui::PathBuilder::stroke(px((LINE * zoom).max(1.)));
    line.move_to(points[0]);
    for point in &points[1..=at] {
        line.line_to(*point);
    }
    line.line_to(back);
    let mut head = gpui::PathBuilder::fill();
    head.add_polygon(&[tip, back + across, back - across], true);
    for path in [line, head]
        .into_iter()
        .filter_map(|path| path.build().ok())
    {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, Modifiers, TestAppContext, VisualTestContext, point};
    use project::Content;

    use super::*;
    use crate::canvas_view::tests::{frame, open_canvas};

    type Place = gpui::Point<Pixels>;

    fn drawn(name: String, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
        cx.debug_bounds(name.leak())
    }

    /// Adds a text block and an arrow from its left side to 2 chars in the paper.
    fn add(
        view: &Entity<PaperView>,
        x: f32,
        (block, offset): (usize, usize),
        cx: &mut VisualTestContext,
    ) -> (u64, u64) {
        let ids = view.update(cx, |v, cx| {
            let y = v.board.row_top(block + 2).unwrap();
            let (width, height) = (100., 60.);
            let bounds = Rect {
                x,
                y,
                width,
                height,
            };
            let item = v.add_item(Content::Text("x".into()), bounds, cx);
            let anchor = |offset| v.anchor((block, offset)).unwrap();
            let (from, to) = (anchor(offset), anchor(offset + 2));
            let arrow = Arrow {
                id: 0,
                from: End::Bound(Target::Side {
                    item,
                    side: Side::Left,
                }),
                to: End::Bound(Target::Text { from, to }),
                shape: Shape::Straight,
                label: None,
            };
            (item, v.edit(cx, |doc| doc.add_arrow(arrow)))
        });
        frame(cx);
        frame(cx);
        ids
    }

    #[gpui::test]
    fn arrows_in_view_are_drawn_to_their_passage_with_their_label(cx: &mut TestAppContext) {
        let (view, cx) = open_canvas(cx);
        let (item, arrow) = add(&view, 730., (29, 818), cx);
        let (_, far) = add(&view, 9000., (200, 0), cx);
        let (_, across) = add(&view, 9000., (29, 818), cx);

        view.update(cx, |v, cx| {
            for id in [arrow, far] {
                let label = Some("# Why ".repeat(20));
                v.edit(cx, |doc| doc.edit_arrow(id, |arrow| arrow.label = label));
            }
        });
        frame(cx);

        let text = drawn("text-29-818".into(), cx).expect("the passage");
        let line = drawn(format!("arrow-{arrow}"), cx).unwrap();
        let from = drawn(format!("item-{item}"), cx).unwrap();
        assert!((line.right() - from.left()).abs() < px(1.5));
        assert!(text.contains(&line.bottom_left()) || text.contains(&line.origin));
        // The label is around its middle, and its lines break.
        let label = drawn(format!("label-{arrow}"), cx).unwrap();
        assert!((label.center() - line.center()).magnitude() < 3.);
        assert!(label.size.width <= px(LABEL_WIDTH) && label.size.height > px(50.));
        let labels = |v: &PaperView, _: &App| v.board.drawn.labels.borrow().clone();
        let labels = view.read_with(cx, labels);
        assert_eq!(labels[&arrow].height, label.size.height.as_f32());
        // Only what comes into view is drawn.
        assert!(drawn(format!("arrow-{across}"), cx).is_some());
        assert!(drawn(format!("arrow-{far}"), cx).is_none() && !labels.contains_key(&far));
    }
    #[gpui::test]
    fn arrows_are_selected_reshaped_labelled_saved_and_deleted(cx: &mut TestAppContext) {
        let (view, cx) = open_canvas(cx);
        let (_, id) = add(&view, 730., (29, 818), cx);
        let arrow = |cx: &mut VisualTestContext| {
            view.read_with(cx, |v, cx| v.doc.read(cx).arrow(id).cloned())
        };
        let straight = arrow(cx).unwrap();
        let click = |at, click_count, cx: &mut VisualTestContext| {
            let (button, modifiers) = (MouseButton::Left, Modifiers::none());
            cx.simulate_event(MouseDownEvent {
                position: at,
                button,
                modifiers,
                click_count,
                first_mouse: false,
            });
            cx.simulate_mouse_up(at, button, modifiers);
            frame(cx);
        };
        let press = |name: &'static str, cx: &mut VisualTestContext| {
            let at = cx.debug_bounds(name).expect(name).center();
            click(at, 1, cx);
        };
        let middle = drawn(format!("arrow-{id}"), cx).unwrap().center();
        click(middle + point(px(0.), px(20.)), 1, cx);
        assert!(cx.debug_bounds("Elbow").is_none());
        click(middle + point(px(0.), px(4.)), 1, cx);
        press("Elbow", cx);
        // A double-click edits the label. These are all keys of the paper too.
        click(middle, 2, cx);
        cx.simulate_input("huanc!");
        cx.simulate_keystrokes("enter tab");
        cx.simulate_input("# b");
        frame(cx);
        let (editor, label) = (
            cx.debug_bounds("item-editor").unwrap(),
            format!("label-{id}"),
        );
        let label = drawn(label, cx).unwrap();
        assert!(editor.contains(&label.origin) && editor.contains(&label.bottom_right()));
        cx.simulate_keystrokes("escape");
        let edited = Arrow {
            shape: Shape::Elbow,
            label: Some("huanc!\n\t# b".into()),
            ..straight.clone()
        };
        assert_eq!(arrow(cx), Some(edited.clone()));

        let (store, project) = crate::saving::tests::new_project("arrows");
        let work = view.read_with(cx, |v, cx| v.doc.read(cx).work().clone());
        let saved = crate::tokio_bridge::block_on(async {
            store.write_work(&project.id, &work).await.unwrap();
            store.read_work(&project.id).await.unwrap().0
        });
        assert_eq!(saved.arrows, std::slice::from_ref(&edited));
        let _ = std::fs::remove_dir_all(store.cache().root());

        // Each change is one command.
        frame(cx);
        press("Edit label", cx);
        cx.simulate_keystrokes("cmd-a backspace escape");
        assert_eq!(arrow(cx).and_then(|arrow| arrow.label), None);
        cx.simulate_keystrokes("cmd-z backspace");
        assert_eq!(arrow(cx), None);
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(arrow(cx), Some(edited));
        cx.simulate_keystrokes("cmd-z cmd-z");
        assert_eq!(arrow(cx), Some(straight));
    }
    /// Drags without letting go.
    fn drag(from: Place, to: Place, cx: &mut VisualTestContext) {
        let (left, none) = (MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_down(from, left, none);
        for part in [0.5, 1.] {
            cx.simulate_mouse_move(from + (to - from) * part, left, none);
            frame(cx);
        }
        frame(cx);
    }

    fn release(at: Place, cx: &mut VisualTestContext) {
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        frame(cx);
    }

    #[gpui::test]
    fn an_arrow_stays_on_its_sentence_and_follows_its_note(cx: &mut TestAppContext) {
        let (view, cx) = open_canvas(cx);
        let none = Modifiers::none();
        // Room for a note, right of the paper.
        let area = view.read_with(cx, |v, _| v.board.view.get());
        let delta = gpui::ScrollDelta::Pixels(point(px(-300.), px(0.)));
        let position = area.center();
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta,
            ..Default::default()
        });
        frame(cx);
        let text = cx.debug_bounds("text-29-818").unwrap().center();
        let add = cx.debug_bounds("Sticky note").unwrap().center();
        cx.simulate_click(add, none);
        cx.simulate_click(point(px(500.), text.y - px(100.)), none);
        cx.simulate_keystrokes("escape a");
        frame(cx);
        let work =
            |cx: &mut VisualTestContext| view.read_with(cx, |v, cx| v.doc.read(cx).work().clone());
        let note = work(cx).items[0].clone();
        let note_now = |cx: &mut VisualTestContext| drawn(format!("item-{}", note.id), cx).unwrap();

        // From the note to a sentence, which is highlighted until the button is released.
        drag(note_now(cx).center() - point(px(60.), px(0.)), text, cx);
        let snapped = view.read_with(cx, |v, _| v.board.snapped_to().cloned());
        let snapped = snapped.expect("it's a target");
        release(text, cx);
        let before = work(cx);
        let (side, id) = (Side::Left, before.arrows[0].id);
        let from = End::Bound(Target::Side {
            item: note.id,
            side,
        });
        assert_eq!(before.arrows[0].from, from);
        assert_eq!(before.arrows[0].to, End::Bound(snapped.clone()));
        let Target::Text { from, to } = snapped else {
            panic!("{snapped:?} isn't text")
        };
        let sentence = view.read_with(cx, |v, _| v.sentence_at((29, 818)));
        assert_eq!(sentence, Some((from.clone(), to.clone())));
        assert!(from.offset <= 818 && 818 < to.offset);

        // The path goes from the note's side to the sentence's text.
        let end = cx
            .debug_bounds("arrow-end")
            .expect("it's selected")
            .center();
        let mut pieces =
            (from.offset..to.offset).filter_map(|at| drawn(format!("text-29-{at}"), cx));
        assert!(pieces.any(|text| text.contains(&end)), "{end:?}");
        let check = |cx: &mut VisualTestContext| {
            let (note, line) = (note_now(cx), drawn(format!("arrow-{id}"), cx).unwrap());
            let start = point(note.left(), note.center().y);
            for corner in [start, end] {
                let top = (corner - point(corner.x, line.top())).magnitude();
                let bottom = (corner - point(corner.x, line.bottom())).magnitude();
                assert!(
                    top.min(bottom) < 1.5,
                    "{corner:?} isn't at an end of {line:?}"
                );
            }
            assert!((line.right() - start.x).abs() < px(1.5));
            assert!((line.left() - end.x).abs() < px(1.5));
        };
        check(cx);

        // While the note is dragged, after that, and at another zoom level.
        let (from, by) = (note_now(cx).center(), point(px(40.), px(150.)));
        drag(from, from + by, cx);
        check(cx);
        release(from + by, cx);
        check(cx);
        let moved = work(cx);
        assert_eq!(
            (&moved.arrows, moved.items == before.items),
            (&before.arrows, false)
        );
        view.update(cx, |v, cx| v.zoom_canvas(0.5, Some(end), cx));
        frame(cx);
        check(cx);

        // Deleting the note frees that end where it is, and one undo restores both.
        cx.simulate_keystrokes("backspace");
        frame(cx);
        let line = drawn(format!("arrow-{id}"), cx).unwrap();
        assert!((line.left() - end.x).abs() < px(1.5) && line.size.width > px(20.));
        let freed = work(cx);
        let bounds = moved.items[0].bounds;
        let free = Arrow {
            from: End::Free(side.middle(bounds)),
            ..before.arrows[0].clone()
        };
        assert_eq!((freed.items.len(), freed.arrows), (0, vec![free]));
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(work(cx), moved);
    }

    #[gpui::test]
    fn ends_are_dragged_to_other_targets_and_kept_in_the_limits(cx: &mut TestAppContext) {
        let (view, cx) = open_canvas(cx);
        let (item, _) = add(&view, 730., (29, 818), cx);
        let item_now = drawn(format!("item-{item}"), cx).unwrap();
        let area = view.read_with(cx, |v, _| v.board.view.get());
        let state = |cx: &mut VisualTestContext| {
            view.read_with(cx, |v, cx| {
                let doc = v.doc.read(cx);
                (doc.version(), doc.arrows().last().cloned().unwrap())
            })
        };
        let before = state(cx).0;
        let (from, to) = (
            area.origin + point(px(20.), px(100.)),
            point(px(30.), px(200.)),
        );
        // A click doesn't make an arrow. The tool is still on after it.
        cx.simulate_keystrokes("a");
        frame(cx);
        cx.simulate_click(from, Modifiers::none());
        drag(from, from + to, cx);
        assert_eq!(state(cx).0, before);
        release(from + to, cx);
        let (version, arrow) = state(cx);
        assert_eq!(version, before + 1);
        assert!(matches!(
            (&arrow.from, &arrow.to),
            (End::Free(_), End::Free(_))
        ));

        // Near the item, its end snaps to the nearest side.
        let near = point(item_now.left() - px(5.), item_now.center().y);
        let end = cx.debug_bounds("arrow-end").unwrap().center();
        drag(end, near, cx);
        release(near, cx);
        let (version, rebound) = state(cx);
        let (side, to) = (Side::Left, rebound.to.clone());
        assert_eq!(
            (version, to),
            (before + 2, End::Bound(Target::Side { item, side }))
        );
        assert_eq!(rebound.from, arrow.from);

        // Its other end can't go to the same place, or outside the limits.
        let start = cx.debug_bounds("arrow-start").unwrap().center();
        drag(start, near, cx);
        release(near, cx);
        assert_eq!(state(cx), (before + 2, rebound));
        let far = start - point(px(90_000.), px(0.));
        drag(start, far, cx);
        release(far, cx);
        let End::Free(point) = state(cx).1.from else {
            panic!("it isn't on anything")
        };
        let kept = view.read_with(cx, |v, _| v.board.kept_point(Point { x: -1e6, ..point }));
        assert_eq!(point, kept);

        // The other end can be at a passage that was never drawn.
        let version = state(cx).0;
        view.update(cx, |v, cx| {
            let anchor = |offset| v.anchor((200, offset)).unwrap();
            let (from, to) = (anchor(0), anchor(2));
            let arrow = Arrow {
                from: End::Bound(Target::Text { from, to }),
                to: End::Free(v.board.center()),
                ..arrow
            };
            let id = v.edit(cx, |doc| doc.add_arrow(arrow));
            v.select_object(Object::Arrow(id), cx);
        });
        frame(cx);
        let end = cx.debug_bounds("arrow-end").unwrap().center();
        let to = gpui::point(area.left() + px(20.), end.y); // Nothing is there.
        drag(end, to, cx);
        release(to, cx);
        assert_eq!(state(cx).0, version + 2);
    }

    #[gpui::test]
    fn a_adds_a_note_or_starts_the_arrow_tool(cx: &mut TestAppContext) {
        let (view, cx) = open_canvas(cx);
        let state = |view: &gpui::Entity<PaperView>, cx: &mut VisualTestContext| {
            let select = |v: &mut PaperView, cx: &mut Context<PaperView>| {
                v.selection = Some(((29, 0), (29, 4)));
                cx.notify();
            };
            view.update(cx, select);
            cx.simulate_keystrokes("a");
            let marks = |v: &PaperView, cx: &App| v.doc.read(cx).annotations().len();
            view.read_with(cx, |v, cx| (v.board.tool, marks(v, cx)))
        };
        assert_eq!(state(&view, cx), (Some(Tool::Arrow), 0));
        cx.simulate_keystrokes("tab");
        assert_eq!(state(&view, cx), (None, 1));
    }
}
