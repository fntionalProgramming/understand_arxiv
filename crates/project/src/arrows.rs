//! Where arrows go, and whether the pointer is on one.

use document::Anchor;

use crate::{Arrow, End, Point, Rect, Shape, Side, Target};

/// How close to an arrow the pointer has to be, in px.
const TOLERANCE: f32 = 6.;

impl End {
    /// Where this end is, unless its item or passage doesn't exist. `item` gives an item's
    /// bounds. `text` gives the point for an arrow to a text range in the paper.
    pub fn point(
        &self,
        item: impl Fn(u64) -> Option<Rect>,
        text: impl Fn(&Anchor, &Anchor) -> Option<Point>,
    ) -> Option<Point> {
        match self {
            Self::Free(point) => Some(*point),
            Self::Bound(Target::Side { item: id, side }) => Some(side.middle(item(*id)?)),
            Self::Bound(Target::Text { from, to }) => text(from, to),
        }
    }

    /// Whether an elbow arrow is horizontal at this end. Without a side, that's up to the way
    /// between the two ends.
    fn is_horizontal(&self, between: bool) -> bool {
        match self {
            Self::Bound(Target::Side { side, .. }) => matches!(side, Side::Left | Side::Right),
            _ => between,
        }
    }
}

impl Arrow {
    /// The points that this arrow's lines join, from its start to its head, unless one of its
    /// ends is nowhere. Both functions are the ones [`End::point`] needs. Because it's always
    /// worked out again, a bound end follows its item or passage.
    pub fn path(
        &self,
        item: impl Fn(u64) -> Option<Rect>,
        text: impl Fn(&Anchor, &Anchor) -> Option<Point>,
    ) -> Option<Vec<Point>> {
        let from = self.from.point(&item, &text)?;
        let to = self.to.point(&item, &text)?;
        let between = (to.x - from.x).abs() >= (to.y - from.y).abs();
        let corner = |x, y| Point { x, y };
        let middle = from.toward(to, 0.5);
        let ends = [&self.from, &self.to].map(|end| end.is_horizontal(between));
        Some(match (self.shape, ends) {
            (Shape::Straight, _) => vec![from, to],
            (Shape::Elbow, [true, true]) => {
                let (first, second) = (corner(middle.x, from.y), corner(middle.x, to.y));
                vec![from, first, second, to]
            }
            (Shape::Elbow, [false, false]) => {
                let (first, second) = (corner(from.x, middle.y), corner(to.x, middle.y));
                vec![from, first, second, to]
            }
            (Shape::Elbow, [true, false]) => vec![from, corner(to.x, from.y), to],
            (Shape::Elbow, [false, true]) => vec![from, corner(from.x, to.y), to],
        })
    }
}

/// The middle of a path, for the arrow's label, unless it has no points.
pub fn midpoint(path: &[Point]) -> Option<Point> {
    let lines = path.windows(2).map(|line| line[0].distance(line[1]));
    let mut left = lines.sum::<f32>() / 2.;
    for line in path.windows(2) {
        let length = line[0].distance(line[1]);
        if length > 0. && left <= length {
            return Some(line[0].toward(line[1], left / length));
        }
        left -= length;
    }
    path.last().copied()
}

/// Whether a point is close enough to a path to click it. Both are in document space, and `scale`
/// is the camera's, because the distance is on the screen.
pub fn hits(path: &[Point], at: Point, scale: f32) -> bool {
    let mut lines = path.windows(2);
    lines.any(|line| distance(line[0], line[1], at) * scale <= TOLERANCE)
}

/// From a point to the nearest point on a line.
fn distance(from: Point, to: Point, at: Point) -> f32 {
    let (x, y) = (to.x - from.x, to.y - from.y);
    let along = (at.x - from.x) * x + (at.y - from.y) * y;
    let length = x * x + y * y;
    let part = if length > 0. { along / length } else { 0. };
    at.distance(from.toward(to, part.clamp(0., 1.)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: Rect = Rect {
        x: 700.,
        y: 100.,
        width: 200.,
        height: 80.,
    };

    fn at(x: f32, y: f32) -> Point {
        Point { x, y }
    }

    /// From a side of item 1 to a passage.
    fn arrow(side: Side, shape: Shape) -> Arrow {
        let text = |offset| Anchor {
            block: "S1.p1".into(),
            offset,
        };
        let (from, to) = (text(2), text(9));
        Arrow {
            id: 2,
            from: End::Bound(Target::Side { item: 1, side }),
            to: End::Bound(Target::Text { from, to }),
            shape,
            label: None,
        }
    }

    fn path(arrow: &Arrow, note: Rect) -> Option<Vec<Point>> {
        let item = |id| (id == 1).then_some(note);
        let text = |from: &Anchor, to: &Anchor| {
            (from.block == "S1.p1" && (from.offset, to.offset) == (2, 9)).then_some(at(300., 400.))
        };
        arrow.path(item, text)
    }

    #[test]
    fn a_bound_end_follows_its_item_and_the_other_stays_at_its_passage() {
        let mut arrow = arrow(Side::Left, Shape::Straight);
        let passage = at(300., 400.);
        assert_eq!(path(&arrow, NOTE), Some(vec![at(700., 140.), passage]));
        let moved = Rect { x: 900., ..NOTE };
        assert_eq!(path(&arrow, moved), Some(vec![at(900., 140.), passage]));

        arrow.from = End::Bound(Target::Side {
            item: 5,
            side: Side::Top,
        });
        assert_eq!(path(&arrow, NOTE), None, "there's no such item");
    }

    #[test]
    fn the_nearest_side_is_the_one_with_the_nearest_middle() {
        let points = [at(790., 110.), at(950., 140.), at(800., 200.), at(0., 0.)];
        let sides = points.map(|point| Side::nearest(NOTE, point));
        assert_eq!(sides, [Side::Top, Side::Right, Side::Bottom, Side::Left]);
        assert!(NOTE.contains(points[0]) && !NOTE.contains(points[1]));
    }

    #[test]
    fn elbow_arrows_are_square_and_labels_go_in_the_middle() {
        // To the passage, the way is farther down or farther across.
        let elbow = |side, note| path(&arrow(side, Shape::Elbow), note).unwrap();
        let far = Rect { x: 1700., ..NOTE };
        let across = vec![
            at(1700., 140.),
            at(1000., 140.),
            at(1000., 400.),
            at(300., 400.),
        ];
        assert_eq!(elbow(Side::Left, far), across);
        assert_eq!(midpoint(&across), Some(at(1000., 270.)));
        let corner = vec![at(1800., 180.), at(1800., 400.), at(300., 400.)];
        assert_eq!(elbow(Side::Bottom, far), corner);
        let near = Rect { x: 300., ..NOTE };
        let down = [
            at(400., 180.),
            at(400., 290.),
            at(300., 290.),
            at(300., 400.),
        ];
        assert_eq!(elbow(Side::Bottom, near), down);
        let corner = [at(500., 140.), at(300., 140.), at(300., 400.)];
        assert_eq!(elbow(Side::Right, near), corner);

        assert_eq!(midpoint(&[at(1., 2.), at(1., 2.)]), Some(at(1., 2.)));
        assert_eq!(midpoint(&[]), None);
    }

    #[test]
    fn a_click_within_6_px_on_the_screen_hits() {
        let path = [at(0., 0.), at(100., 0.), at(100., 100.)];
        for scale in [0.1, 1., 4.] {
            let hit = |px: f32| {
                let off = px / scale;
                let points = [at(50., -off), at(100. + off, 50.), at(100., 100. + off)];
                points.map(|point| hits(&path, point, scale))
            };
            assert_eq!((hit(5.), hit(7.)), ([true; 3], [false; 3]));
        }
        assert!(hits(&[at(5., 5.), at(5., 5.)], at(5., 6.), 1.));
    }
}
