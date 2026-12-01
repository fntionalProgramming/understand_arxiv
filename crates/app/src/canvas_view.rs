//! Canvas mode: the paper as one frame on a canvas, as tall as all of its rows. Only the rows
//! near the view are drawn.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gpui::{
    AnyElement, AvailableSpace, Bounds, Context, Pixels, Role, Window, canvas, div, prelude::*, px,
    size,
};
use project::{Camera, Mode, Point, Rect, Rows, Size};
use web_time::Instant;

use crate::{
    jump::{Above, Held},
    paper_view::{COLUMN_WIDTH, PaperView},
    theme::Theme,
};

/// How long the rows are measured in one frame. The last row can take longer than that.
const SLICE: Duration = Duration::from_millis(4);
/// How far the frame's edges are from the paper's text.
const MARGIN: f32 = 32.;

pub const LOADING: &str = "Preparing the canvas…";

/// The canvas of the open paper.
pub struct Board {
    pub mode: Mode,
    /// Every formula was rendered, or can't be. Until then, the rows' heights can change.
    settled: bool,
    /// The heights of the rows measured so far, at 100 %.
    heights: Rc<RefCell<Vec<f32>>>,
    /// Where the rows are. `None` until all of them are measured.
    rows: Option<Rows>,
    camera: Camera,
    /// Where the camera has to go before anything is shown.
    start: Option<Start>,
    /// The area and the view that the camera was last kept in.
    kept_in: Option<(Rect, Size)>,
    opened: Instant,
    /// Where the canvas (or the reading view) was last drawn.
    pub view: Rc<Cell<Bounds<Pixels>>>,
}

/// A place to put in the middle of the view.
struct Start {
    row: usize,
    /// How much of the row is above it, from 0 to 1.
    part: f32,
    /// How tall the row was in the reading view, at 100 %, if it has cards under its block. The
    /// canvas's rows don't.
    with_cards: Option<f32>,
    x: f32,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            mode: Mode::Focus,
            settled: false,
            heights: Rc::default(),
            rows: None,
            camera: Camera {
                offset: Point { x: 0., y: 0. },
                scale: 1.,
            },
            start: None,
            kept_in: None,
            opened: Instant::now(),
            view: Rc::default(),
        }
    }
}

impl Board {
    /// Whether the canvas is open.
    pub fn is_open(&self) -> bool {
        self.mode == Mode::Canvas
    }

    /// Opens the canvas of a reopened project, where it was left or else at this place.
    pub fn reopen(&mut self, camera: Option<Camera>, (row, part): (usize, f32), scale: f32) {
        self.mode = Mode::Canvas;
        self.camera.scale = scale;
        match camera {
            Some(camera) => self.camera = camera,
            None => {
                self.start = Some(Start {
                    row,
                    part,
                    with_cards: None,
                    x: COLUMN_WIDTH / 2.,
                });
            }
        }
    }

    pub fn scale(&self) -> f32 {
        self.camera.scale
    }

    /// What `view.json` keeps.
    pub fn camera(&self) -> Option<Camera> {
        (self.is_open() && self.start.is_none()).then_some(self.camera)
    }

    fn view_size(&self) -> Size {
        let view = self.view.get().size;
        Size {
            width: view.width.into(),
            height: view.height.into(),
        }
    }

    /// The view's middle, in screen space.
    fn middle(&self) -> Point {
        let Size { width, height } = self.view_size();
        Point {
            x: width / 2.,
            y: height / 2.,
        }
    }

    fn paper(&self) -> Option<Rect> {
        Some(Rect {
            x: 0.,
            y: 0.,
            width: COLUMN_WIDTH,
            height: self.rows.as_ref()?.height(),
        })
    }

    /// The list item at the top of the view, if the canvas is shown.
    pub fn top_item(&self) -> Option<usize> {
        let rows = self.rows.as_ref().filter(|_| self.is_open())?;
        Some(rows.place(self.camera.offset.y).0)
    }

    /// Puts the camera where it has to be. Does nothing until the canvas can be shown.
    fn place_camera(&mut self) {
        let (Some(rows), Some(paper)) = (&self.rows, self.paper()) else {
            return;
        };
        let view = self.view_size();
        if view.width == 0. {
            return;
        }
        if let Some(start) = self.start.take() {
            let block = rows.y(start.row, 1.).zip(rows.y(start.row, 0.));
            let block = block.map_or(0., |(bottom, top)| bottom - top);
            let part = match start.with_cards {
                Some(height) if block > 0. => (start.part * height / block).min(1.),
                _ => start.part,
            };
            let y = rows.y(start.row, part).unwrap_or(0.);
            let at = Point { x: start.x, y };
            self.camera = Camera::centred(at, self.camera.scale, view);
            self.kept_in = None;
        }
        let area = project::area(paper, None, view);
        if self.kept_in != Some((area, view)) {
            self.kept_in = Some((area, view));
            let Camera { scale, .. } = self.camera;
            self.camera = self.camera.zoomed(scale, self.middle(), area, view);
        }
    }
}

impl PaperView {
    pub fn mode(&self) -> Mode {
        self.board.mode
    }

    /// Switches between the reading view and the canvas, which shows the same passage.
    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if mode == self.board.mode {
            return;
        }
        self.cites.text_moved(cx);
        match mode {
            Mode::Canvas => self.open_canvas(cx),
            Mode::Focus => self.close_canvas(),
        }
        cx.notify();
    }

    pub fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        self.set_mode(
            match self.board.mode {
                Mode::Focus => Mode::Canvas,
                Mode::Canvas => Mode::Focus,
            },
            cx,
        );
    }

    fn open_canvas(&mut self, cx: &mut Context<Self>) {
        let held = self.hold(self.list.viewport_bounds().center().y);
        let place = self.place();
        self.text_moved(cx);
        // The list isn't drawn while the canvas is open, so this is what `view.json` gets.
        self.restore = Some(place);
        let (row, part) = match held {
            Some(Held {
                item,
                above: Above::Part(part),
                ..
            }) => (item, part),
            _ => place,
        };
        let height = self.list.bounds_for_item(row).map(|row| row.size.height);
        let height = height.filter(|_| self.asks.cards.has(row));
        self.board.camera.scale = self.across.scale;
        self.board.start = Some(Start {
            row,
            part,
            with_cards: height.map(|height| f32::from(height) / self.across.scale),
            x: COLUMN_WIDTH / 2. + self.across.offset,
        });
        self.board.mode = Mode::Canvas;
    }

    fn close_canvas(&mut self) {
        self.board.mode = Mode::Focus;
        // If it wasn't ready, the reading view is still where it was.
        if self.board.start.take().is_none()
            && let Some(rows) = &self.board.rows
        {
            let middle = self.board.middle();
            let (item, part) = rows.place(self.board.camera.to_doc(middle).y);
            let y = rows.y(item, part).zip(rows.y(item, 0.));
            let above = Above::Length(y.map_or(0., |(y, top)| y - top));
            let down = px(middle.y);
            self.restore = None;
            self.jumps.held = Some(Held { item, above, down });
        }
    }

    /// All formulas were rendered, or can't be, so the rows can be measured.
    pub fn formulas_settled(&mut self, cx: &mut Context<Self>) {
        self.board.settled = true;
        cx.notify();
    }

    /// Measures the rows for the canvas, a few in each frame, without drawing them. They're laid
    /// out just like the list's rows, at 100 %, so their lines break in the same places.
    pub fn measure_rows(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.board.settled || self.board.rows.is_some() {
            return None;
        }
        let heights = self.board.heights.clone();
        let count = self.list.item_count();
        if heights.borrow().len() == count {
            self.board.rows = Some(Rows::new(heights.take()));
            eprintln!(
                "the canvas was ready after {:?}",
                self.board.opened.elapsed()
            );
            return None;
        }
        let (rows, view) = (self.rows_to_measure(cx), cx.entity());
        let measure = canvas(
            move |_, window, cx| {
                let started = Instant::now();
                let mut heights = heights.borrow_mut();
                while heights.len() < count && started.elapsed() < SLICE {
                    let row = rows.draw(heights.len(), false, window, cx);
                    let row = div().flex_none().w(px(COLUMN_WIDTH)).child(row);
                    let space = size(px(COLUMN_WIDTH).into(), AvailableSpace::MinContent);
                    let row = row.into_any_element().layout_as_root(space, window, cx);
                    heights.push(row.height.into());
                }
                window.on_next_frame(move |_, cx| view.update(cx, |_, cx| cx.notify()));
            },
            |_, _, _, _| {},
        );
        // Apart from the paper, because the tables in both have the same ids.
        let measure = div().id("measure").absolute().size_0().child(measure);
        Some(measure.into_any_element())
    }

    /// The canvas, or its loading state.
    pub fn board(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::for_window(window);
        self.board.place_camera();
        let board = div().id("canvas").absolute().inset_0().overflow_hidden();
        let board = board.bg(theme.surface);
        let (camera, view) = (self.board.camera, self.board.view_size());
        let paper = self.board.rows.as_ref().zip(self.board.paper());
        let Some((rows, paper)) = paper.filter(|_| view.width > 0.) else {
            return loading(theme).into_any_element();
        };
        let z = |length: f32| px(length * camera.scale);
        let place = |rect: Rect| {
            let Point { x, y } = camera.to_screen(Point {
                x: rect.x,
                y: rect.y,
            });
            div().absolute().left(px(x)).top(px(y)).w(z(rect.width))
        };
        let frame = paper.grown(Size {
            width: MARGIN,
            height: MARGIN,
        });
        let frame = place(frame)
            .debug_selector(|| "paper-frame".into())
            .h(z(frame.height))
            .border_1()
            .border_color(theme.divider)
            .bg(theme.background);
        let shown = camera.render_rect(view);
        let painter = self.row_painter(window, cx);
        let rows = rows.between(shown.y, shown.bottom()).map(|row| {
            let y = rows.y(row, 0.).unwrap_or(0.);
            place(Rect { y, ..paper }).child(painter.draw(row, true, window, cx))
        });
        let rows: Vec<_> = rows.collect();
        board.child(frame).children(rows).into_any_element()
    }
}

/// `page.loading`, where the canvas will be.
fn loading(theme: Theme) -> impl IntoElement {
    div()
        .id("canvas-loading")
        .debug_selector(|| "canvas-loading".into())
        .role(Role::Status)
        .aria_label(LOADING)
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.surface)
        .text_color(theme.muted)
        .child(LOADING)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use document::{Anchor, Annotation, Color, Length, Mark, Question};
    use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
    use project::ViewState;

    use super::*;
    use crate::paper_view::{Images, block_texts, prepare};

    /// DDPM at its 30th row, with the keyboard, and `view` as in `view.json`.
    fn open<'a>(
        view: Option<&ViewState>,
        cx: &'a mut TestAppContext,
    ) -> (Entity<PaperView>, &'a mut VisualTestContext) {
        cx.update(crate::bind_keys);
        let mut paper = crate::contents::tests::paper(0);
        let html = include_str!("../../document/tests/fixtures/2006.11239v2.html");
        paper.doc = document::parse_html(html).unwrap();
        let (paper_view, cx) = cx.add_window_view(|_, cx| {
            let paper_view = PaperView::new(Arc::new(prepare(&paper)), Images::new(), cx)
                .with_texts(block_texts(&paper));
            match view {
                Some(view) => paper_view.with_view(view),
                None => paper_view,
            }
        });
        cx.simulate_resize(size(px(800.), px(700.)));
        cx.update(|window, cx| window.focus(&paper_view.focus_handle(cx), cx));
        if view.is_none() {
            paper_view.update(cx, |v, cx| v.go_to(30, cx));
        }
        frame(cx);
        (paper_view, cx)
    }

    pub fn frame(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }

    /// Draws frames until all rows are measured.
    pub fn measure(view: &Entity<PaperView>, cx: &mut VisualTestContext) {
        view.update(cx, |v, cx| v.formulas_settled(cx));
        for _ in 0..10_000 {
            if view.read_with(cx, |v, _| v.board.rows.is_some()) {
                return frame(cx);
            }
            frame(cx);
        }
        panic!("the rows weren't measured");
    }

    /// The drawn text that's nearest to the middle of the view, and how far down it is.
    fn middle_text(view: &Entity<PaperView>, cx: &mut VisualTestContext) -> (&'static str, Pixels) {
        let area = view.read_with(cx, |v, _| v.board.view.get());
        let middle = area.center().y;
        let mut found = Vec::new();
        for block in 25..45 {
            for start in 0..1500 {
                let name: &'static str = format!("text-{block}-{start}").leak();
                if let Some(text) = cx.debug_bounds(name).filter(|text| text.top() <= middle) {
                    found.push((name, text.top()));
                }
            }
        }
        let last = found.into_iter().max_by_key(|text| text.1);
        last.expect("there's text above the middle")
    }

    #[gpui::test]
    fn tab_keeps_the_passage_both_ways(cx: &mut TestAppContext) {
        let (view, cx) = open(None, cx);
        // A card in the reading view above the middle, which isn't in the canvas's rows.
        let question = Question {
            text: "Why?".into(),
            length: Length::Short,
            answer: Some("Because.".into()),
        };
        view.update(cx, |v, cx| {
            let at = v.anchor((30, 5)).unwrap();
            let question = Annotation {
                id: 0,
                from: Anchor {
                    offset: 0,
                    ..at.clone()
                },
                to: at,
                mark: Mark::Highlight,
                color: Color::Yellow,
                note: None,
                question: Some(question),
            };
            v.edit(cx, |doc| doc.add(question));
            v.zoom_to(1.25, None, cx);
        });
        frame(cx);
        frame(cx);
        let (text, down) = middle_text(&view, cx);
        let saved = view.read_with(cx, |v, _| v.view_state());

        // The canvas isn't ready: the formulas aren't rendered yet.
        cx.simulate_keystrokes("tab");
        assert!(cx.debug_bounds("canvas-loading").is_some());
        assert!(cx.debug_bounds("paper-frame").is_none());
        measure(&view, cx);
        assert!(cx.debug_bounds("canvas-loading").is_none());
        let line = px(15. * 1.55 * 1.25);
        let on_canvas = cx.debug_bounds(text).expect("the passage is there").top();
        assert!(
            (on_canvas - down).abs() < line,
            "{on_canvas:?}, not {down:?}"
        );
        // Only the mode and the camera are different, and the reading view's place isn't.
        let now = view.read_with(cx, |v, _| v.view_state());
        assert!(now.camera.is_some());
        let expected = ViewState {
            mode: Mode::Canvas,
            camera: now.camera,
            ..saved.clone()
        };
        assert_eq!(now, expected);

        cx.simulate_keystrokes("tab");
        frame(cx);
        assert!(cx.debug_bounds("paper-frame").is_none());
        let back = cx.debug_bounds(text).expect("the passage is there").top();
        assert!((back - down).abs() < px(1.), "{back:?}, not {down:?}");
        let now = view.read_with(cx, |v, _| v.view_state());
        assert_eq!((now.mode, now.block), (Mode::Focus, saved.block));

        // A project that was closed on the canvas opens there, in the same place.
        cx.simulate_keystrokes("tab");
        frame(cx);
        let left = view.read_with(cx, |v, _| v.view_state());
        let (view, cx) = open(Some(&left), &mut cx.cx);
        measure(&view, cx);
        assert_eq!(view.read_with(cx, |v, _| v.view_state()), left);
        let reopened = cx.debug_bounds(text).expect("the passage is there").top();
        assert!((reopened - down).abs() < line);
        cx.simulate_keystrokes("tab");
        frame(cx);
        let back = cx.debug_bounds(text).expect("the passage is there").top();
        assert!((back - down).abs() < line, "{back:?}, not {down:?}");
    }
}
