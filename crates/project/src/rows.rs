//! Where the paper's rows (its title, then its blocks) are on the canvas.

use std::ops::Range;

/// The paper's rows, placed by adding up their heights at 100 %. Every height has to be known, so
/// that nothing placed next to the paper moves away from its passage later.
pub struct Rows {
    /// Each row's top, then the last row's bottom.
    edges: Vec<f32>,
}

impl Rows {
    pub fn new(heights: impl IntoIterator<Item = f32>) -> Self {
        let mut edges = vec![0.];
        let mut bottom = 0.;
        edges.extend(heights.into_iter().map(|height| {
            bottom += height;
            bottom
        }));
        Self { edges }
    }

    /// The whole paper's height.
    pub fn height(&self) -> f32 {
        self.edges.last().copied().unwrap_or(0.)
    }

    /// Where a place in the paper is, as a row and the part of that row (0 to 1) that's above it.
    /// Like in `view.json`, so a place stays the same when rows above it change. There may be no
    /// such row.
    pub fn y(&self, row: usize, part: f32) -> Option<f32> {
        let (top, bottom) = (self.edges.get(row)?, self.edges.get(row + 1)?);
        Some(top + (bottom - top) * part)
    }

    /// The place at `y`, or the nearest one, as [`y`](Self::y) takes it.
    pub fn place(&self, y: f32) -> (usize, f32) {
        let rows = self.edges.len() - 1;
        let row = self.first_below(y).min(rows.saturating_sub(1));
        let (top, height) = match self.edges[row..] {
            [top, bottom, ..] => (top, bottom - top),
            _ => (0., 0.),
        };
        let part = if height > 0. { (y - top) / height } else { 0. };
        (row, part.clamp(0., 1.))
    }

    /// The rows that are at least partly between two heights: the only ones to lay out.
    pub fn between(&self, top: f32, bottom: f32) -> Range<usize> {
        let end = self.edges.partition_point(|edge| *edge < bottom);
        let end = end.min(self.edges.len() - 1);
        self.first_below(top).min(end)..end
    }

    /// The first row whose bottom is below `y`, or else the number of rows.
    fn first_below(&self, y: f32) -> usize {
        let above = self.edges.partition_point(|edge| *edge <= y);
        above.saturating_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rows_in_view_are_laid_out_and_places_survive_new_heights() {
        let rows = Rows::new([100., 50., 200.]);
        assert_eq!(rows.height(), 350.);
        assert_eq!(rows.between(-50., 0.), 0..0);
        assert_eq!(rows.between(-50., 100.), 0..1);
        assert_eq!(rows.between(100., 151.), 1..3);
        assert_eq!(rows.between(350., 900.), 3..3);

        assert_eq!(rows.place(200.), (2, 0.25));
        assert_eq!(rows.y(2, 0.25), Some(200.));
        assert_eq!((rows.place(-9.), rows.place(999.)), ((0, 0.), (2, 1.)));
        // A formula above it arrived, so the same place is lower.
        assert_eq!(Rows::new([130., 50., 200.]).y(2, 0.25), Some(230.));
        assert_eq!(rows.y(3, 0.), None);
        assert_eq!(Rows::new([]).place(5.), (0, 0.));
    }
}
