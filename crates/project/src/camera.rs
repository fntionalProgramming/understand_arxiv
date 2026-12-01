//! Where the canvas can go, and what part of it is on the screen. Sizes of the view are always
//! in px: they're also its size in document space at 100 %.

use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    Point, Rect, Size,
    geometry::checked,
    viewport::{Axis, MOST_SCALE, STEPS, Zoom, zoom},
};

/// How wide and high the canvas can be, so f32 stays exact enough.
const CAP: f32 = 50_000.;

/// Far below what fits any area, but big enough to divide by.
const LEAST_SCALE: f32 = 1e-4;

/// How far a pan can pull the canvas past its edge, in px.
const BAND: f32 = 60.;

/// Everything on the canvas stays inside this: 50,000 units in each direction, around the middle
/// of the paper. In a direction where the paper is longer, it's exactly as long as the paper.
pub fn limits(paper: Rect) -> Rect {
    let (width, height) = (paper.width.max(CAP), paper.height.max(CAP));
    let Point { x, y } = paper.center();
    Rect {
        x: x - width / 2.,
        y: y - height / 2.,
        width,
        height,
    }
}

/// Where the camera can go: around the paper and everything else (`others` is the box around
/// that), with a view at 100 % on each side, inside the limits.
pub fn area(paper: Rect, others: Option<Rect>, view: Size) -> Rect {
    let all = others.map_or(paper, |others| paper.union(others));
    let (all, limits) = (all.grown(view), limits(paper));
    Rect::from_edges(
        all.x.max(limits.x),
        all.y.max(limits.y),
        all.right().min(limits.right()),
        all.bottom().min(limits.bottom()),
    )
}

/// The new scale after a zoom key on the canvas. Below the lowest of the paper's steps, each
/// step is half the one before it. [`Camera::zoomed`] stops it when everything fits.
pub fn canvas_zoom(scale: f32, direction: Zoom) -> f32 {
    match direction {
        Zoom::In if scale * 2. < STEPS[0] => scale * 2.,
        Zoom::Out if zoom(scale, Zoom::Out) == scale => scale / 2.,
        _ => zoom(scale, direction),
    }
}

/// The canvas's viewport transform. The screen starts at the view's top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    /// What's at the view's top left corner, in document space.
    pub offset: Point,
    #[serde(deserialize_with = "scale")]
    pub scale: f32,
}

impl Camera {
    /// Shows all of `rect` in the middle of the view, as big as it can be up to 400 %.
    pub fn fitting(rect: Rect, view: Size) -> Self {
        let scale = fit(rect, view);
        Self::centred(rect.center(), scale, view)
    }

    pub fn centred(on: Point, scale: f32, view: Size) -> Self {
        let offset = Point {
            x: on.x - view.width / scale / 2.,
            y: on.y - view.height / scale / 2.,
        };
        Self { offset, scale }
    }

    fn axes(self) -> (Axis, Axis) {
        let axis = |offset| Axis {
            offset,
            scale: self.scale,
        };
        (axis(self.offset.x), axis(self.offset.y))
    }

    pub fn to_screen(self, doc: Point) -> Point {
        let (x, y) = self.axes();
        Point {
            x: x.to_screen(doc.x),
            y: y.to_screen(doc.y),
        }
    }

    pub fn to_doc(self, screen: Point) -> Point {
        let (x, y) = self.axes();
        Point {
            x: x.to_doc(screen.x),
            y: y.to_doc(screen.y),
        }
    }

    /// Changes the scale, but no further than 400 %, or than it takes to see the whole area.
    /// What's at `at` (on the screen) stays there, as far as the area's edges allow.
    pub fn zoomed(self, scale: f32, at: Point, area: Rect, view: Size) -> Self {
        let scale = scale.clamp(fit(area, view), MOST_SCALE);
        let (x, y) = self.axes();
        let offset = Point {
            x: x.zoomed(scale, at.x).offset,
            y: y.zoomed(scale, at.y).offset,
        };
        Self { offset, scale }.clamped(area, view)
    }

    /// Keeps the view inside the area. In a direction where all of the area fits, it's centred.
    pub fn clamped(self, area: Rect, view: Size) -> Self {
        let clamp = |offset: f32, start: f32, length: f32, view: f32| {
            let room = length - view / self.scale;
            if room > 0. {
                offset.clamp(start, start + room)
            } else {
                start + room / 2.
            }
        };
        let offset = Point {
            x: clamp(self.offset.x, area.x, area.width, view.width),
            y: clamp(self.offset.y, area.y, area.height, view.height),
        };
        Self { offset, ..self }
    }

    /// Like [`clamped`](Self::clamped), but for while a pan goes on: the farther the view is past
    /// the edge, the less it follows, and it never gets farther than the rubber band's length.
    pub fn banded(self, area: Rect, view: Size) -> Self {
        let rest = self.clamped(area, view).offset;
        let pull = |offset: f32, rest: f32| {
            let past = (offset - rest) * self.scale;
            rest + past * BAND / (BAND + past.abs()) / self.scale
        };
        let offset = Point {
            x: pull(self.offset.x, rest.x),
            y: pull(self.offset.y, rest.y),
        };
        Self { offset, ..self }
    }

    /// What is drawn: the view, made 1.2 times as wide and high.
    pub fn render_rect(self, view: Size) -> Rect {
        let seen = Size {
            width: view.width / self.scale,
            height: view.height / self.scale,
        };
        Rect {
            x: self.offset.x,
            y: self.offset.y,
            width: seen.width,
            height: seen.height,
        }
        .grown(Size {
            width: seen.width * 0.1,
            height: seen.height * 0.1,
        })
    }
}

/// The highest scale, up to 400 %, at which all of `rect` fits in the view. It's never 0, even
/// in an empty view.
fn fit(rect: Rect, view: Size) -> f32 {
    let (width, height) = (view.width.max(1.), view.height.max(1.));
    let scale = (width / rect.width).min(height / rect.height);
    scale.clamp(LEAST_SCALE, MOST_SCALE)
}

fn scale<'de, D: Deserializer<'de>>(from: D) -> Result<f32, D::Error> {
    checked(from, |scale| (LEAST_SCALE..=MOST_SCALE).contains(&scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Size = Size {
        width: 1000.,
        height: 800.,
    };

    fn paper(height: f32) -> Rect {
        Rect::from_edges(0., 0., 680., height)
    }

    fn at(x: f32, y: f32) -> Point {
        Point { x, y }
    }

    #[test]
    fn the_area_is_a_view_around_everything_up_to_the_cap() {
        let note = Rect::from_edges(1500., -50., 1700., 100.);
        assert_eq!(
            area(paper(20_000.), Some(note), VIEW),
            Rect::from_edges(-1000., -850., 2700., 20_800.)
        );
        let far = Rect::from_edges(-90_000., 0., 90_000., 1.);
        let capped = area(paper(49_000.), Some(far), VIEW);
        assert_eq!((capped.width, capped.height), (50_000., 50_000.));
        assert_eq!(capped, limits(paper(49_000.)));
        // As tall as Llama 2: all of it can be reached, but nothing above or below it.
        let tall = area(paper(82_996.5), Some(far), VIEW);
        assert_eq!((tall.y, tall.height), (0., 82_996.5));
        let below = Rect::from_edges(700., 90_000., 900., 90_100.);
        let limits = limits(paper(82_996.5));
        let placed = Rect::from_edges(700., 82_896.5, 900., 82_996.5);
        assert_eq!(below.kept_in(limits), placed);
        assert_eq!(at(-30_000., 5.).kept_in(limits), at(-24_660., 5.));
    }

    #[test]
    fn a_pan_stops_at_the_edges_after_a_short_rubber_band() {
        let area = area(paper(82_996.5), None, VIEW);
        let camera = Camera {
            offset: at(-5000., 90_000.),
            scale: 2.,
        };
        let stopped = camera.clamped(area, VIEW);
        assert_eq!(stopped.offset, at(-1000., 82_996.5 - 400.));
        assert_eq!(stopped.banded(area, VIEW), stopped);
        let pull = |by: f32| {
            let offset = at(stopped.offset.x - by / 2., stopped.offset.y);
            let banded = Camera { offset, scale: 2. }.banded(area, VIEW);
            banded.to_screen(stopped.offset).x
        };
        assert!(pull(10.) > 8. && pull(10.) < 10.);
        assert!(pull(100.) > pull(10.) && pull(9000.) < BAND);
    }

    #[test]
    fn zooming_keeps_the_point_and_stops_when_everything_fits() {
        let area = area(paper(20_000.), None, VIEW);
        let camera = Camera::centred(at(300., 9000.), 1., VIEW);
        let doc = camera.to_doc(at(200., 600.));
        let zoomed = camera.zoomed(1.5, at(200., 600.), area, VIEW);
        let place = zoomed.to_screen(doc);
        assert!(place.distance(at(200., 600.)) < 0.01, "{place:?}");
        assert_eq!(camera.zoomed(9., at(0., 0.), area, VIEW).scale, 4.);

        // Under 25 %: 800 / (20,000 + 2 × 800).
        let out = camera.zoomed(0., at(0., 0.), area, VIEW);
        assert_eq!(out.scale, 800. / 21_600.);
        let all = Camera::fitting(area, VIEW);
        assert_eq!(out.scale, all.scale);
        assert!(out.offset.distance(all.offset) < 0.1, "{out:?} {all:?}");

        let steps = |from, to| canvas_zoom(from, to);
        assert_eq!(
            (steps(0.5, Zoom::Out), steps(0.25, Zoom::Out)),
            (0.25, 0.125)
        );
        assert_eq!((steps(0.125, Zoom::In), steps(0.3, Zoom::In)), (0.25, 0.5));
        assert_eq!((steps(0.5, Zoom::In), steps(4., Zoom::In)), (0.67, 4.));
    }
}
