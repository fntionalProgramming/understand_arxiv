//! Canvas mode: the paper as one frame on a canvas, as tall as all of its rows. Only the rows
//! near the view are drawn.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::Duration,
};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, DispatchPhase, Div, Entity, Focusable,
    Hitbox, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Role, ScrollEvent,
    Task, Window, canvas, div, prelude::*, px, size,
};
use project::{Arrow, Camera, End, Index, Item, Mode, Object, Point, Rect, Rows, Size, Target};
use web_time::Instant;

use crate::{
    canvas_arrows::arrow_presses,
    canvas_images::Gallery,
    canvas_items::{Editor, Tool},
    canvas_notes::Drawn,
    composer::TextEnd,
    jump::left,
    paper_view::{COLUMN_WIDTH, FitAll, FitSelection, PaperView},
    theme::Theme,
};

/// How long the rows are measured in one frame. The last row can take longer than that.
const SLICE: Duration = Duration::from_millis(4);
/// How far the frame's edges are from the paper's text.
pub const MARGIN: f32 = 32.;
const MARGIN_AROUND: Size = Size {
    width: MARGIN,
    height: MARGIN,
};
/// Below this scale, text is drawn as grey bars.
pub const BARS_BELOW: f32 = 0.3;

/// How long the canvas has to rest past its edge before it goes back there, and how long that
/// takes.
const REST: Duration = Duration::from_millis(100);
const RETURN: Duration = Duration::from_millis(200);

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
    /// Everything else on the canvas. It's made again, with the notes' places and the
    /// arrows' paths, after `moved`.
    index: Option<Index>,
    notes: HashMap<u64, Rect>,
    /// Where the arrows go, except those with an end that's nowhere.
    pub paths: HashMap<u64, Vec<Point>>,
    pub moved: bool,
    pub drawn: Drawn,
    camera: Camera,
    /// Where the camera has to go before anything is shown.
    start: Option<Start>,
    /// The camera goes back to the edge from here, since then.
    returning: Option<(Camera, Instant)>,
    /// Waits until the wheel rests.
    rest: Option<Task<()>>,
    /// Space is held: dragging pans.
    pub space: bool,
    pub gesture: Option<Gesture>,
    /// What the next click places.
    pub tool: Option<Tool>,
    /// The selected item or arrow.
    pub selected: Option<Object>,
    pub editor: Option<Editor>,
    pub gallery: Gallery,
    /// Where each jump to a reference started, the latest one last.
    pub places: Vec<Camera>,
    /// The area and the view that the camera was last kept in.
    kept_in: Option<(Rect, Size)>,
    /// Where the canvas (or the reading view) was last drawn.
    pub view: Rc<Cell<Bounds<Pixels>>>,
}

/// What the held mouse button does.
pub enum Gesture {
    /// The pointer was here last.
    Pan(gpui::Point<Pixels>),
    /// `bounds` is where the item is now. It's saved when the button is released. `grabbed` is
    /// how far the pointer is from its top left corner, or from its bottom right one to resize.
    Move {
        id: u64,
        bounds: Rect,
        grabbed: Point,
    },
    Resize {
        id: u64,
        bounds: Rect,
        grabbed: Point,
    },
    Arrow(Drag),
}

/// An arrow that's drawn, or whose end is moved. It's saved when the button is released.
pub struct Drag {
    pub new: bool,
    pub arrow: Arrow,
    /// Whether it's the end with the arrowhead.
    pub head: bool,
    /// Where the pointer is on the canvas.
    pub at: Point,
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
            index: None,
            notes: HashMap::new(),
            paths: HashMap::new(),
            moved: true,
            drawn: Drawn::default(),
            camera: Camera {
                offset: Point { x: 0., y: 0. },
                scale: 1.,
            },
            start: None,
            returning: None,
            rest: None,
            space: false,
            gesture: None,
            tool: None,
            selected: None,
            editor: None,
            gallery: Gallery::default(),
            places: Vec::new(),
            kept_in: None,
            view: Rc::default(),
        }
    }
}

impl Board {
    /// Whether the canvas is open.
    pub fn is_open(&self) -> bool {
        self.mode == Mode::Canvas
    }

    pub fn is_settled(&self) -> bool {
        self.settled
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

    pub fn camera_now(&self) -> Camera {
        self.camera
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

    /// Whether the canvas is open and shown.
    pub fn is_ready(&self) -> bool {
        self.is_open() && self.rows.is_some() && self.start.is_none() && self.kept_in.is_some()
    }

    pub fn is_panning(&self) -> bool {
        matches!(self.gesture, Some(Gesture::Pan(_)))
    }

    /// How far the camera can go.
    fn area(&self) -> Option<Rect> {
        let others = self.index.as_ref().and_then(Index::bounds);
        Some(project::area(self.paper()?, others, self.view_size()))
    }

    /// Where an item is now, also while it's dragged.
    pub fn bounds(&self, item: &Item) -> Rect {
        match self.gesture {
            Some(Gesture::Move { id, bounds, .. } | Gesture::Resize { id, bounds, .. })
                if id == item.id =>
            {
                bounds
            }
            _ => item.bounds,
        }
    }

    /// The arrow that's drawn or changed by dragging, and where the pointer is.
    pub fn dragged_arrow(&self) -> Option<(&Arrow, Point)> {
        match &self.gesture {
            Some(Gesture::Arrow(drag)) => Some((&drag.arrow, drag.at)),
            _ => None,
        }
    }

    /// What the dragged end of an arrow is bound to, if it's let go here.
    pub fn snapped_to(&self) -> Option<&Target> {
        let Some(Gesture::Arrow(Drag { arrow, head, .. })) = &self.gesture else {
            return None;
        };
        match if *head { &arrow.to } else { &arrow.from } {
            End::Bound(target) => Some(target),
            End::Free(_) => None,
        }
    }

    /// The newest item that's in this box, at least partly.
    pub fn item_in(&self, rect: Rect) -> Option<u64> {
        let found = self.index.as_ref()?.query(rect);
        found.into_iter().rev().find_map(|object| match object {
            Object::Item(id) => Some(id),
            _ => None,
        })
    }

    /// Where a point in the window is on the canvas.
    pub fn to_doc(&self, point: gpui::Point<Pixels>) -> Point {
        self.camera.to_doc(self.in_view(point))
    }

    /// What's in the middle of the view.
    pub fn center(&self) -> Point {
        self.camera.to_doc(self.middle())
    }

    /// An element that's as wide as this box and in the same place.
    pub fn place(&self, Rect { x, y, width, .. }: Rect) -> Div {
        // Each one is placed on its own, so that rounding doesn't add up.
        let Point { x, y } = self.camera.to_screen(Point { x, y });
        let width = px(width * self.camera.scale);
        div().absolute().left(px(x)).top(px(y)).w(width)
    }

    /// The same box, inside the canvas's limits.
    pub fn kept(&self, rect: Rect) -> Rect {
        match self.paper() {
            Some(paper) => rect.kept_in(project::limits(paper)),
            None => rect,
        }
    }

    /// The same point, or the nearest one inside the canvas's limits.
    pub fn kept_point(&self, point: Point) -> Point {
        match self.paper() {
            Some(paper) => point.kept_in(project::limits(paper)),
            None => point,
        }
    }

    pub fn row_top(&self, row: usize) -> Option<f32> {
        self.rows.as_ref()?.y(row, 0.)
    }

    /// Where a point in the window is in the view.
    fn in_view(&self, point: gpui::Point<Pixels>) -> Point {
        let point = point - self.view.get().origin;
        Point {
            x: point.x.into(),
            y: point.y.into(),
        }
    }

    /// Zooms and moves the camera, and keeps it in the area.
    pub fn look(&mut self, camera: Camera) {
        if let Some(area) = self.area().filter(|_| self.is_ready()) {
            let view = self.view_size();
            self.returning = None;
            self.camera = camera.zoomed(camera.scale, self.middle(), area, view);
        }
    }

    fn zoom(&mut self, scale: f32, at: Option<gpui::Point<Pixels>>) {
        if let Some(area) = self.area().filter(|_| self.is_ready()) {
            let at = at.map_or(self.middle(), |at| self.in_view(at));
            self.returning = None;
            self.camera = self.camera.zoomed(scale, at, area, self.view_size());
        }
    }

    /// Moves the canvas this far on the screen. It can go a little past its edge.
    fn pan(&mut self, by: gpui::Point<Pixels>) {
        if let Some(area) = self.area().filter(|_| self.is_ready()) {
            let mut camera = self.camera;
            camera.offset.x -= f32::from(by.x) / camera.scale;
            camera.offset.y -= f32::from(by.y) / camera.scale;
            self.returning = None;
            self.camera = camera.banded(area, self.view_size());
        }
    }

    /// Lets go of the canvas, so it goes back if it's past its edge.
    fn release(&mut self, still: bool, now: Instant) {
        let Some(area) = self.area() else { return };
        let rest = self.camera.clamped(area, self.view_size());
        if still {
            self.camera = rest;
        } else if self.camera != rest {
            self.returning = Some((self.camera, now));
        }
    }

    /// Whether the camera is still on its way back after this step.
    fn step(&mut self, now: Instant) -> bool {
        let (Some((from, started)), Some(area)) = (self.returning, self.area()) else {
            return false;
        };
        let (to, left) = (
            from.clamped(area, self.view_size()),
            left(now - started, RETURN),
        );
        self.camera.offset = Point {
            x: to.offset.x + (from.offset.x - to.offset.x) * left,
            y: to.offset.y + (from.offset.y - to.offset.y) * left,
        };
        if left == 0. {
            self.returning = None;
        }
        left > 0.
    }

    /// The list item at the top of the view, if the canvas is shown.
    pub fn top_item(&self) -> Option<usize> {
        let rows = self.rows.as_ref().filter(|_| self.is_open())?;
        Some(rows.place(self.camera.offset.y).0)
    }

    /// Puts the camera where it has to be. Does nothing until the canvas can be shown.
    fn place_camera(&mut self) {
        let Some(rows) = &self.rows else { return };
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
        let Some(area) = self.area() else { return };
        // The area can get smaller while an item is dragged, but the view stays still until then.
        if self.gesture.is_some() && self.kept_in.is_some() {
            return;
        }
        if let Some((_, old)) = self.kept_in {
            // What's in the middle stays there.
            self.camera.offset.x += (old.width - view.width) / 2. / self.camera.scale;
            self.camera.offset.y += (old.height - view.height) / 2. / self.camera.scale;
        }
        if self.kept_in != Some((area, view)) {
            self.kept_in = Some((area, view));
            self.returning = None;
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
        self.board.tool = None;
        self.board.gesture = None;
        match mode {
            Mode::Canvas => self.open_canvas(cx),
            // `restore` puts the reading view back where it was.
            Mode::Focus => self.board.mode = Mode::Focus,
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
        let (row, part) = held.map_or(place, |held| (held.item, held.above));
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

    pub fn zoom_canvas(
        &mut self,
        scale: f32,
        at: Option<gpui::Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        self.text_moved(cx);
        self.board.zoom(scale, at);
        cx.notify();
    }

    /// Two-finger scrolling or the wheel.
    pub fn pan_with_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        self.text_moved(cx);
        self.board.pan(event.delta.pixel_delta(px(20.)));
        // Not every device says when the fingers are lifted.
        self.board.rest = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            this.update(cx, |this, cx| this.release_canvas(cx)).ok();
        }));
        cx.notify();
    }

    fn release_canvas(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        self.board.release(cx.reduce_motion(), now);
        cx.notify();
    }

    /// Puts list item `item` a third of the way down the canvas's view.
    pub fn show_row(&mut self, item: usize, cx: &mut Context<Self>) {
        if let Some(y) = self.board.row_top(item) {
            let (view, scale) = (self.board.view_size(), self.board.camera.scale);
            let at = Point {
                x: COLUMN_WIDTH / 2.,
                y: y + view.height / scale / 6.,
            };
            self.board.look(Camera::centred(at, scale, view));
            cx.notify();
        }
    }

    /// ⇧1
    pub fn fit_all(&mut self, _: &FitAll, _: &mut Window, cx: &mut Context<Self>) {
        let others = self.board.index.as_ref().and_then(Index::bounds);
        let all = (self.board.paper()).map(|paper| others.map_or(paper, |o| paper.union(o)));
        self.fit(all, cx);
    }

    /// ⇧2: the selected item, arrow or text, or the selected mark with its note.
    pub fn fit_selection(&mut self, _: &FitSelection, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selection_bounds(cx);
        self.fit(selected, cx);
    }

    fn fit(&mut self, rect: Option<Rect>, cx: &mut Context<Self>) {
        if let Some(rect) = rect {
            self.text_moved(cx);
            let rect = rect.grown(MARGIN_AROUND);
            self.board
                .look(Camera::fitting(rect, self.board.view_size()));
            cx.notify();
        }
    }

    /// Where what's selected is. For text, that's its blocks.
    fn selection_bounds(&self, cx: &App) -> Option<Rect> {
        let doc = self.doc.read(cx);
        let object = match self.board.selected {
            Some(Object::Item(id)) => doc.item(id).map(|item| item.bounds),
            Some(Object::Arrow(id)) => {
                let path = self.board.paths.get(&id);
                doc.arrow(id)
                    .zip(path)
                    .and_then(|(a, p)| self.arrow_rect(a, p))
            }
            _ => None,
        };
        if object.is_some() {
            return object;
        }
        let mark = self
            .selected
            .and_then(|id| self.doc.read(cx).annotation(id));
        let mark = mark.and_then(|a| Some((self.position(&a.from)?, self.position(&a.to)?)));
        let (from, to) = self.selection.or(mark)?;
        let rows = self.board.rows.as_ref()?;
        // The title is the first row, before the blocks.
        let top = rows.y(from.0.min(to.0) + 1, 0.)?;
        let bottom = rows.y(from.0.max(to.0) + 1, 1.)?;
        let text = Rect {
            y: top,
            height: bottom - top,
            ..self.board.paper()?
        };
        let note = self.selected.filter(|_| self.selection.is_none());
        let note = note.and_then(|id| self.board.notes.get(&id));
        Some(note.map_or(text, |note| text.union(*note)))
    }

    /// Places everything again, if something moved.
    fn place_objects(&mut self, cx: &App) {
        if self.board.rows.is_some() && std::mem::take(&mut self.board.moved) {
            self.board.notes = self.note_rects(cx);
            let notes = self.board.notes.iter();
            let notes = notes.map(|(id, rect)| (Object::Annotation(*id), *rect));
            let items = self.doc.read(cx).items().iter();
            let items = items.map(|item| (Object::Item(item.id), self.board.bounds(item)));
            let arrows = self.doc.read(cx).arrows().iter();
            let arrows = arrows.filter_map(|arrow| {
                let path = self.arrow_path(arrow, cx)?;
                Some((arrow.id, self.arrow_rect(arrow, &path)?, path))
            });
            let arrows: Vec<_> = arrows.collect();
            let rects = arrows
                .iter()
                .map(|(id, rect, _)| (Object::Arrow(*id), *rect));
            self.board.index = Some(Index::new(notes.chain(items).chain(rects)));
            let paths = arrows.into_iter().map(|(id, _, path)| (id, path));
            self.board.paths = paths.collect();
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
        self.place_objects(cx);
        self.board.place_camera();
        // The release isn't heard once the keyboard is somewhere else.
        let here = self.focus_handle(cx).is_focused(window) && window.is_window_active();
        self.board.space &= here;
        if self.board.step(cx.background_executor().now()) {
            window.request_animation_frame();
        }
        let board = div().id("canvas").absolute().inset_0().overflow_hidden();
        let board = board.bg(theme.surface);
        let (camera, view) = (self.board.camera, self.board.view_size());
        let shown = camera.render_rect(view);
        let objects = self.board.index.as_ref().map(|index| index.query(shown));
        let objects = objects.unwrap_or_default();
        self.load_images(&objects, cx);
        let paper = self.board.rows.as_ref().zip(self.board.paper());
        let Some((rows, paper)) = paper.filter(|_| view.width > 0.) else {
            return loading(theme).into_any_element();
        };
        let z = |length: f32| px(length * camera.scale);
        let place = |rect: Rect| self.board.place(rect);
        let frame = paper.grown(MARGIN_AROUND);
        let frame = place(frame)
            .debug_selector(|| "paper-frame".into())
            .h(z(frame.height))
            .border_1()
            .border_color(theme.divider)
            .bg(theme.background);
        let between = rows.between(shown.y, shown.bottom());
        let mut painter = self.row_painter(window, cx);
        let spots = self.spots_to_note(&between, cx).into_iter();
        let spots: Vec<_> = spots.map(|at| (at, TextEnd::default())).collect();
        painter.ends.extend(spots.clone());
        let rows = between.map(|row| {
            let y = rows.y(row, 0.).unwrap_or(0.);
            let place = place(Rect { y, ..paper });
            if camera.scale >= BARS_BELOW {
                return place.child(painter.draw(row, true, window, cx));
            }
            let height = rows.y(row, 1.).unwrap_or(y) - y;
            place.child(painter.draw_bars(row, z(height), window, cx))
        });
        let rows: Vec<_> = rows.collect();
        let dragged = self.board.dragged_arrow().map(|(arrow, _)| arrow.clone());
        let dragged_id = dragged.as_ref().map(|arrow| Object::Arrow(arrow.id));
        let objects = objects.into_iter().filter(|o| Some(*o) != dragged_id);
        let objects = objects.filter_map(|object| match object {
            Object::Annotation(id) => {
                let rect = *self.board.notes.get(&id)?;
                self.draw_note(id, place(rect), rect.height, window, cx)
            }
            Object::Item(id) => self.draw_item(id, window, cx),
            Object::Arrow(id) => {
                let arrow = self.doc.read(cx).arrow(id)?.clone();
                self.draw_arrow(&arrow, self.board.paths.get(&id)?, window, cx)
            }
        });
        let mut objects: Vec<_> = objects.collect();
        if let Some(arrow) = dragged
            && let Some(path) = self.arrow_path(&arrow, cx)
        {
            objects.extend(self.draw_arrow(&arrow, &path, window, cx));
        }
        board
            .child(frame)
            .children(rows)
            .child(self.note_spots(spots, camera, cx))
            .children(objects)
            .child(arrow_presses(cx.entity()))
            .into_any_element()
    }
}

/// Panning, placing and dragging items. Like zooming, this listens before everything else on the canvas.
pub fn gestures(view: &Entity<PaperView>, area: Hitbox, window: &mut Window) {
    let (this, paper) = (view.clone(), area.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture && paper.should_handle_scroll(window) {
            let covered = !paper.is_hovered(window);
            this.update(cx, |this, cx| {
                this.press_canvas(event, covered, window, cx);
            });
        }
    });
    let this = view.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture {
            let covered = !area.is_hovered(window);
            this.update(cx, |this, cx| {
                this.drag_on_canvas(event, covered, window, cx);
            });
        }
    });
    let this = view.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture {
            this.update(cx, |this, cx| this.end_gesture(cx));
        }
    });
}

impl PaperView {
    /// Starts panning with the middle button, or while Space is held, or else uses the tool.
    /// `covered` is whether something is over the paper and the canvas here. If nothing is, an
    /// arrow starts in `press`, because only then does the text say what's under the pointer.
    fn press_canvas(
        &mut self,
        event: &MouseDownEvent,
        covered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pan = match event.button {
            MouseButton::Middle => true,
            MouseButton::Left => self.board.space,
            _ => false,
        };
        if event.button == MouseButton::Left {
            self.board.gallery.error = None;
        }
        if pan && self.board.is_ready() {
            self.text_moved(cx);
            self.board.gesture = Some(Gesture::Pan(event.position));
            window.focus(&self.focus_handle(cx), cx);
            cx.stop_propagation();
            cx.notify();
        } else if event.button == MouseButton::Left
            && self.board.is_ready()
            && let Some(tool) = self.board.tool
        {
            match tool {
                Tool::Arrow if !covered => return,
                Tool::Arrow => self.start_arrow(event.position, None, window, cx),
                Tool::Text | Tool::Sticky => {
                    self.place_item(tool, self.board.to_doc(event.position), window, cx);
                }
            }
            cx.stop_propagation();
        }
    }

    /// Space is pressed or released while the paper has the keyboard.
    pub fn hold_space(&mut self, held: bool, cx: &mut Context<Self>) {
        let held = held && self.board.is_open();
        if std::mem::replace(&mut self.board.space, held) != held {
            cx.notify();
        }
    }

    fn drag_on_canvas(
        &mut self,
        event: &MouseMoveEvent,
        covered: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.board.gesture.is_none() {
            return;
        }
        if event.pressed_button.is_none() {
            // The button was let go somewhere this view didn't hear it.
            return self.end_gesture(cx);
        }
        match &mut self.board.gesture {
            Some(Gesture::Pan(last)) => {
                let by = event.position - std::mem::replace(last, event.position);
                self.board.pan(by);
            }
            &mut Some(Gesture::Move {
                id,
                bounds,
                grabbed,
            }) => {
                let Point { x, y } = self.board.to_doc(event.position);
                let (x, y) = (x - grabbed.x, y - grabbed.y);
                let bounds = self.board.kept(Rect { x, y, ..bounds });
                self.board.gesture = Some(Gesture::Move {
                    id,
                    bounds,
                    grabbed,
                });
                self.board.moved = true;
            }
            &mut Some(Gesture::Resize {
                id,
                bounds,
                grabbed,
            }) => {
                let Point { x, y } = self.board.to_doc(event.position);
                let (x, y) = (x - grabbed.x, y - grabbed.y);
                let bounds = self.resized(id, bounds, Point { x, y }, window, cx);
                self.board.gesture = Some(Gesture::Resize {
                    id,
                    bounds,
                    grabbed,
                });
                self.board.moved = true;
            }
            // `drag` moves it, because only then does the text say what's under the pointer.
            Some(Gesture::Arrow(_)) if !covered => return,
            Some(Gesture::Arrow(_)) => _ = self.drag_arrow(event.position, None, cx),
            None => {}
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn end_gesture(&mut self, cx: &mut Context<Self>) {
        match self.board.gesture.take() {
            Some(Gesture::Pan(_)) => self.release_canvas(cx),
            Some(Gesture::Move { id, bounds, .. } | Gesture::Resize { id, bounds, .. }) => {
                self.board.moved = true;
                self.set_bounds(id, bounds, cx);
            }
            Some(Gesture::Arrow(drag)) => self.save_arrow(drag, cx),
            None => return,
        }
        cx.stop_propagation();
        cx.notify();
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
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};
    use project::{ViewState, viewport::Zoom};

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
        cx.update(|window, cx| {
            window.activate_window();
            window.focus(&paper_view.focus_handle(cx), cx);
        });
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

    /// DDPM's canvas.
    pub fn open_canvas(cx: &mut TestAppContext) -> (Entity<PaperView>, &mut VisualTestContext) {
        let (view, cx) = open(None, cx);
        measure(&view, cx);
        cx.simulate_keystrokes("tab");
        frame(cx);
        (view, cx)
    }

    fn camera(view: &Entity<PaperView>, cx: &mut VisualTestContext) -> Camera {
        view.read_with(cx, |v, _| v.board.camera)
    }

    #[gpui::test]
    fn the_camera_pans_zooms_and_goes_back_to_the_edge(cx: &mut TestAppContext) {
        let (view, cx) = open_canvas(cx);
        let saved = view.read_with(cx, |v, _| v.view_state());
        let at = view.read_with(cx, |v, _| v.board.view.get().center());
        let moved = |from: Camera, to: Camera| {
            let (from, to) = (from.offset, to.offset);
            ((to.x - from.x).round(), (to.y - from.y).round())
        };
        let start = camera(&view, cx);
        let wheel = |x: f32, y: f32, cx: &mut VisualTestContext| {
            cx.simulate_event(ScrollEvent {
                position: at,
                delta: gpui::ScrollDelta::Pixels(point(px(x), px(y))),
                ..Default::default()
            });
        };
        wheel(-30., 40., cx);
        assert_eq!(moved(start, camera(&view, cx)), (30., -40.));
        // Space and middle-button drags move what's under the pointer along.
        for button in [MouseButton::Left, MouseButton::Middle] {
            let start = camera(&view, cx);
            if button == MouseButton::Left {
                cx.simulate_keystrokes("space");
            }
            cx.simulate_mouse_down(at, button, Modifiers::none());
            cx.simulate_mouse_move(at + point(px(20.), px(50.)), button, Modifiers::none());
            cx.simulate_mouse_up(at, button, Modifiers::none());
            let space = gpui::Keystroke::parse("space").unwrap();
            cx.simulate_event(gpui::KeyUpEvent { keystroke: space });
            assert_eq!(moved(start, camera(&view, cx)), (-20., -50.));
        }
        assert!(!view.read_with(cx, |v, _| v.board.space || v.selection.is_some()));

        // The keys go past 25 %, and a pinch keeps its point.
        view.update(cx, |v, cx| v.zoom_step(Zoom::In, cx));
        assert_eq!(camera(&view, cx).scale, 1.1);
        let place = |view: &Entity<PaperView>, cx: &mut VisualTestContext| {
            view.read_with(cx, |v, _| v.board.camera.to_doc(v.board.in_view(at)))
        };
        let before = place(&view, cx);
        cx.simulate_event(gpui::PinchEvent {
            position: at,
            delta: 0.5,
            ..Default::default()
        });
        let after = place(&view, cx);
        assert!((after.x - before.x).hypot(after.y - before.y) < 0.1);
        for _ in 0..20 {
            view.update(cx, |v, cx| v.zoom_step(Zoom::Out, cx));
        }
        // Now the whole area fits.
        let (area, size) =
            view.read_with(cx, |v, _| (v.board.area().unwrap(), v.board.view_size()));
        let least = camera(&view, cx).scale;
        assert!(least < 0.25 && (least * area.height - size.height).abs() < 0.1);

        // Far up, past the edge: a short band, which then goes back.
        view.update(cx, |v, cx| v.zoom_canvas(1., None, cx));
        wheel(0., 99_999., cx);
        let past = area.y - camera(&view, cx).offset.y;
        assert!(past > 50. && past <= 60., "{past}");
        for _ in 0..4 {
            cx.executor().advance_clock(Duration::from_millis(100));
            frame(cx);
        }
        assert_eq!(camera(&view, cx).offset.y, area.y);
        let now = view.read_with(cx, |v, _| v.view_state());
        let camera = now.camera;
        assert_eq!(now, ViewState { camera, ..saved });
    }

    #[gpui::test]
    fn the_shortcut_sheet_closes_in_both_modes(cx: &mut TestAppContext) {
        let (_, cx) = open_canvas(cx);
        let toggle = cx.debug_bounds("tool-shortcuts").unwrap().center();
        for mode in ["canvas", "paper"] {
            for close in ["escape", "cmd-/", "click"] {
                cx.simulate_click(toggle, Modifiers::none());
                frame(cx);
                assert!(cx.debug_bounds("shortcuts").is_some(), "{mode}");
                match close {
                    "click" => cx.simulate_click(toggle, Modifiers::none()),
                    keys => cx.simulate_keystrokes(keys),
                }
                frame(cx);
                assert!(cx.debug_bounds("shortcuts").is_none(), "{mode}, {close}");
            }
            cx.simulate_keystrokes("tab");
            frame(cx);
        }
    }

    #[gpui::test]
    fn the_fit_keys_show_everything_or_the_selection(cx: &mut TestAppContext) {
        let (view, cx) = open_canvas(cx);
        // Only the rows near the view are laid out.
        assert!(cx.debug_bounds("text-0-0").is_none());
        let shown = |cx: &mut VisualTestContext| {
            let view = view.read_with(cx, |v, _| v.board.view.get());
            let frame = cx.debug_bounds("paper-frame").unwrap();
            (view, frame)
        };
        // Both platforms send what ⇧1 types, without Shift.
        cx.simulate_keystrokes("!");
        frame(cx);
        let (area, paper) = shown(cx);
        let around = area.dilate(px(1.));
        assert!(around.contains(&paper.origin) && around.contains(&paper.bottom_right()));
        assert!(area.size.height - paper.size.height < px(2.));
        // That's far below 30 %, so no text is laid out.
        let text = |block: usize| -> &'static str { format!("text-{block}-0").leak() };
        assert!((0..219).all(|block| cx.debug_bounds(text(block)).is_none()));

        view.update(cx, |v, cx| {
            v.selection = Some(((29, 4), (29, 0)));
            cx.notify();
        });
        cx.simulate_keystrokes("@");
        frame(cx);
        assert!(camera(&view, cx).scale > 1.);
        let (area, _) = shown(cx);
        let row = cx
            .debug_bounds(text(29))
            .expect("the selected block is there");
        assert!(area.contains(&row.origin));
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

        // Reading on there doesn't change where it goes back to.
        view.update(cx, |v, cx| v.show_row(60, cx));
        frame(cx);
        assert!(cx.debug_bounds(text).is_none());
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
