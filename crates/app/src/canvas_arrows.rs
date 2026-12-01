//! The arrows on the canvas.

use document::Anchor;
use gpui::{
    AnyElement, App, Context, Pixels, Role, SharedString, TextStyle, Window, canvas, div,
    prelude::*, px,
};
use project::{Arrow, End, Point, Rect, Size, Target, midpoint};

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

impl PaperView {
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
        let label = arrow.label.as_ref().and_then(|_| {
            let size = self.board.drawn.labels.borrow().get(&arrow.id).copied();
            label_rect(path, size.unwrap_or(LABEL))
        });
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
                paint(&points, zoom, theme.text, window);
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
            let size = labels.borrow().get(&id).copied();
            (size.unwrap_or(LABEL), bar)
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

fn label_style(theme: Theme, window: &Window) -> TextStyle {
    TextStyle {
        font_size: px(TEXT).into(),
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
    use gpui::{Bounds, Entity, TestAppContext, VisualTestContext};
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
                shape: Shape::Elbow,
                label: Some("# Why ".repeat(20)),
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
}
