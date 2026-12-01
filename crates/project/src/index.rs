//! Which of the things on the canvas are in a part of it, without going through all of them.

use rstar::{
    AABB, RTree,
    primitives::{GeomWithData, Rectangle},
};

use crate::{Object, Rect};

/// The bounds of everything on the canvas, apart from the paper. Build a new one when any of
/// them change.
pub struct Index(RTree<GeomWithData<Rectangle<[f32; 2]>, Object>>);

impl Index {
    pub fn new(objects: impl IntoIterator<Item = (Object, Rect)>) -> Self {
        let objects = objects.into_iter().map(|(object, bounds)| {
            let (from, to) = ([bounds.x, bounds.y], [bounds.right(), bounds.bottom()]);
            GeomWithData::new(Rectangle::from_corners(from, to), object)
        });
        Self(RTree::bulk_load(objects.collect()))
    }

    /// The box around everything, for [`area`](crate::area), unless there's nothing.
    pub fn bounds(&self) -> Option<Rect> {
        let all = self.0.root().envelope();
        let ([left, top], [right, bottom]) = (all.lower(), all.upper());
        (self.0.size() > 0).then(|| Rect::from_edges(left, top, right, bottom))
    }

    /// What's at least partly in `rect` (see [`Camera::render_rect`](crate::Camera::render_rect)),
    /// in the order it's drawn.
    pub fn query(&self, rect: Rect) -> Vec<Object> {
        let (from, to) = ([rect.x, rect.y], [rect.right(), rect.bottom()]);
        let found = self
            .0
            .locate_in_envelope_intersecting(AABB::from_corners(from, to));
        let mut found: Vec<_> = found.map(|object| object.data).collect();
        found.sort_unstable();
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, Point, Size};

    #[test]
    fn only_what_is_in_the_render_rect_is_found() {
        // 50 rows of 40 notes. Each is 80 × 50, and they're 100 apart.
        let note = |id: u64| {
            let (x, y) = ((id % 40) as f32 * 100., (id / 40) as f32 * 100.);
            Rect::from_edges(x, y, x + 80., y + 50.)
        };
        let notes = (0..2000).rev().map(|id| (Object::Item(id), note(id)));
        let arrow = (Object::Arrow(1), Rect::from_edges(-50., 900., 2000., 900.));
        let index = Index::new(notes.chain([arrow]));
        let all = Rect::from_edges(-50., 0., 3980., 4950.);
        assert_eq!(index.bounds(), Some(all));

        // It shows 400 × 200 from (1000, 1000), so 960 to 1440 and 980 to 1220 are drawn.
        let (width, height) = (800., 400.);
        let camera = Camera {
            offset: Point { x: 1000., y: 1000. },
            scale: 2.,
        };
        let rect = camera.render_rect(Size { width, height });
        assert_eq!(rect, Rect::from_edges(960., 980., 1440., 1220.));
        let rows = [10, 11, 12].map(|row| (9..=14).map(move |x| Object::Item(row * 40 + x)));
        let expected: Vec<_> = rows.into_iter().flatten().collect();
        assert_eq!(index.query(rect), expected);

        let found = index.query(Rect { y: 890., ..rect });
        assert_eq!(found.last(), Some(&Object::Arrow(1)), "drawn on top");

        let empty = Index::new([]);
        assert_eq!((empty.bounds(), empty.query(rect)), (None, Vec::new()));
    }
}
