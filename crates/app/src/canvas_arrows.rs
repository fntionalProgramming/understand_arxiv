//! The arrows on the canvas.

use document::Anchor;
use gpui::{
    AnyElement, App, Context, DispatchPhase, Div, Entity, Focusable, HitboxBehavior, MouseButton,
    MouseDownEvent, Pixels, Role, SharedString, TextStyle, Window, canvas, div, prelude::*, px,
    relative,
};
use project::{Arrow, End, Object, Point, Rect, Size, Target, hits, midpoint};

use crate::{
    canvas_view::BARS_BELOW, paper_view::PaperView, scaled_text::ScaledText, theme::Theme,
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
/// How far an arrow to a passage ends above the bottom of the line. That's just under the
/// letters, but still in the line.
const UNDER: f32 = 2.;

/// The passages that an arrow is bound to.
pub fn passages(arrow: &Arrow) -> impl Iterator<Item = (&Anchor, &Anchor)> {
    [&arrow.from, &arrow.to]
        .into_iter()
        .filter_map(|end| match end {
            End::Bound(Target::Text { from, to }) => Some((from, to)),
            _ => None,
        })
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
    /// Selects the arrow under the pointer. The second press of a double-click edits its label.
    fn press_arrow(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.board.to_doc(event.position);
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

    /// The arrow's points, unless one of its ends is nowhere.
    pub fn arrow_path(&self, arrow: &Arrow, cx: &App) -> Option<Vec<Point>> {
        let doc = self.doc.read(cx);
        let item = |id| doc.item(id).map(|item| self.board.bounds(item));
        arrow.path(item, |from, to| self.passage_point(from, to))
    }

    /// Under the middle of a passage on one line, or else under its end. The start of a line is
    /// noted as the end of the one before it, so where a passage starts can be on another line.
    fn passage_point(&self, from: &Anchor, to: &Anchor) -> Option<Point> {
        let from = self.spot(self.position(from)?)?;
        let to = self.spot(self.position(to)?)?;
        let one_line = (from.y - to.y).abs() < UNDER;
        Some(Point {
            x: if one_line { (from.x + to.x) / 2. } else { to.x },
            y: to.y - UNDER,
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
        let color = match self.board.selected == Some(Object::Arrow(id)) {
            true => theme.accent,
            false => theme.text,
        };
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
        let arrow = div().absolute().inset_0().child(line).children(label);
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
    use project::{Content, Shape, Side};

    use super::*;
    use crate::canvas_view::tests::{frame, open_canvas};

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
}
