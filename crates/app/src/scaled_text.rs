//! Text that looks the same at every zoom level, only bigger or smaller.
//!
//! The Mac's system font has other proportions at other sizes, so a new size would move the line
//! breaks. Instead, text is always laid out for 100 %, and then all its lengths are multiplied
//! by the zoom. The letters themselves are drawn at their real size, so they stay sharp.

use std::{cell::Cell, ops::Range, rc::Rc, sync::Arc};

use gpui::{
    Bounds, HighlightStyle, LineLayout, Pixels, Point, SharedString, Size, TextAlign, TextStyle,
    Window, WrappedLine, WrappedLineLayout, canvas, prelude::*, px,
};

/// Styles for byte ranges, sorted and without overlaps.
pub type Styles = Vec<(Range<usize>, HighlightStyle)>;

/// A laid out text. Where its chars are is known once it's drawn.
#[derive(Clone)]
pub struct ScaledText(Rc<Placed>);

struct Placed {
    /// One for each line of the source text, with the zoom.
    lines: Vec<WrappedLine>,
    /// With the zoom.
    line_height: Pixels,
    /// At 100 %.
    size: Size<Pixels>,
    zoom: f32,
    bounds: Cell<Bounds<Pixels>>,
}

impl ScaledText {
    /// `style` is for 100 %, and so is `wrap`, the width to break lines at. Without it, they
    /// don't break.
    pub fn new(
        text: &SharedString,
        styles: &[(Range<usize>, HighlightStyle)],
        style: &TextStyle,
        wrap: Option<f32>,
        zoom: f32,
        window: &Window,
    ) -> Self {
        let mut runs = Vec::new();
        let mut at = 0;
        for (range, highlight) in styles {
            runs.push(style.to_run(range.start - at));
            let mut run = style.clone().highlight(*highlight).to_run(range.len());
            if let Some(underline) = &mut run.underline {
                underline.thickness *= zoom;
            }
            runs.push(run);
            at = range.end;
        }
        runs.push(style.to_run(text.len() - at));
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style.line_height;
        let line_height = line_height.to_pixels(font_size.into(), window.rem_size());
        let line_height = window.pixel_snap(line_height);
        let text_system = window.text_system();
        let lines = text_system.shape_text(text.clone(), font_size, &runs, wrap.map(px), None);
        // Like in gpui's own text, what can't be laid out or drawn is left out.
        let mut lines = lines.unwrap_or_default().into_vec();
        let mut size = Size::default();
        for line in &mut lines {
            let line_size = line.size(line_height);
            size.width = line_size.width.ceil().max(size.width);
            size.height += line_size.height;
            scale(line, zoom);
        }
        Self(Rc::new(Placed {
            lines,
            line_height: line_height * zoom,
            size,
            zoom,
            bounds: Cell::default(),
        }))
    }

    /// Its width and height at 100 %.
    pub fn size(&self) -> (f32, f32) {
        (self.0.size.width.as_f32(), self.0.size.height.as_f32())
    }

    pub fn draw(&self) -> impl IntoElement + use<> {
        let (place, text) = (self.clone(), self.clone());
        let size = self.0.size.map(|length| length * self.0.zoom);
        canvas(
            move |bounds, _, _| place.0.bounds.set(bounds),
            move |bounds, _, window, cx| {
                let (mut origin, height) = (bounds.origin, text.line_height());
                for line in &text.0.lines {
                    let align = TextAlign::Left;
                    let _ = line.paint_background(origin, height, align, None, window, cx);
                    let _ = line.paint(origin, height, align, None, window, cx);
                    origin.y += line.size(height).height;
                }
            },
        )
        .flex_none()
        .w(size.width)
        .h(size.height)
    }

    /// The byte at a position, or else the nearest one on its line.
    pub fn index_for_position(&self, position: Point<Pixels>) -> Result<usize, usize> {
        let mut position = position - self.bounds().origin;
        let lines = self.lines();
        let Some((line, start, top)) = lines.take_while(|line| position.y >= line.2).last() else {
            return Err(0);
        };
        position.y -= top;
        let index = line.index_for_position(position, self.line_height());
        index.map(|ix| start + ix).map_err(|ix| start + ix)
    }

    pub fn position_for_index(&self, index: usize) -> Option<Point<Pixels>> {
        let mut lines = self.lines();
        let (line, start, top) = lines.find(|(line, start, _)| index <= start + line.len())?;
        let mut position =
            line.position_for_index(index.checked_sub(start)?, self.line_height())?;
        position.y += top;
        Some(self.bounds().origin + position)
    }

    /// Each line of the source text, with its first byte and how far down it is.
    fn lines(&self) -> impl Iterator<Item = (&WrappedLine, usize, Pixels)> {
        let (mut start, mut top) = (0, px(0.));
        self.0.lines.iter().map(move |line| {
            let found = (line, start, top);
            start += line.len() + 1;
            top += line.size(self.line_height()).height;
            found
        })
    }

    pub fn bounds(&self) -> Bounds<Pixels> {
        self.0.bounds.get()
    }

    pub fn line_height(&self) -> Pixels {
        self.0.line_height
    }
}

/// Multiplies every length in a line by the zoom.
fn scale(line: &mut WrappedLine, zoom: f32) {
    let old = &line.unwrapped_layout;
    let mut runs = old.runs.clone();
    for glyph in runs.iter_mut().flat_map(|run| &mut run.glyphs) {
        glyph.position *= zoom;
    }
    let unwrapped_layout = Arc::new(LineLayout {
        font_size: old.font_size * zoom,
        width: old.width * zoom,
        ascent: old.ascent * zoom,
        descent: old.descent * zoom,
        runs,
        len: old.len,
    });
    **line = Arc::new(WrappedLineLayout {
        unwrapped_layout,
        wrap_boundaries: line.wrap_boundaries.clone(),
        wrap_width: line.wrap_width.map(|width| width * zoom),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn zoomed_text_has_the_same_lines(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, _| {
            let words = "some words that need a few lines ".repeat(9).into();
            let style = window.text_style();
            let text = |zoom| ScaledText::new(&words, &[], &style, Some(300.), zoom, window);
            let normal = text(1.);
            assert!(normal.size().1 > 2. * normal.line_height().as_f32());
            for zoom in [0.25, 0.67, 4.] {
                let zoomed = text(zoom);
                assert_eq!(zoomed.size(), normal.size());
                let (new, old) = (&zoomed.0.lines[0], &normal.0.lines[0]);
                assert_eq!(new.wrap_boundaries(), old.wrap_boundaries());
                assert_eq!(new.font_size(), old.font_size() * zoom);
                let place = |text: &ScaledText| text.position_for_index(200).expect("in the text");
                let off = place(&zoomed) - place(&normal) * zoom;
                assert!(off.x.abs() < px(0.01) && off.y.abs() < px(0.01), "{off:?}");
            }
        });
    }
}
