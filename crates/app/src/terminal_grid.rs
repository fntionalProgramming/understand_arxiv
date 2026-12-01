//! Draws a terminal's grid.

use alacritty_terminal::{
    Term,
    grid::Dimensions,
    index::{Column, Line, Point as GridPoint, Side},
    term::cell::Flags,
    vte::ansi::{Color, CursorShape, Rgb},
};
use gpui::{
    App, BorderStyle, Bounds, FontStyle, FontWeight, Hsla, Pixels, Point, SharedString,
    StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, fill, outline, point, px, size,
};

use crate::{
    paper_view::MONO_FONT,
    session::{Palette, Replies},
    theme::Theme,
};

const FONT_SIZE: Pixels = px(13.);
const LINE_HEIGHT: Pixels = px(18.);

/// Cells next to each other that look the same.
#[derive(Debug, PartialEq)]
struct Run {
    line: usize,
    column: usize,
    cells: usize,
    text: String,
    style: Style,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Style {
    color: Rgb,
    background: Rgb,
    flags: Flags,
    selected: bool,
}

/// The grid, as far as it's scrolled into view. A wide character is always a run of its own, so
/// everything else can be drawn one character per cell.
fn runs(term: &Term<Replies>, palette: Palette) -> Vec<Run> {
    let content = term.renderable_content();
    let rgb = |color| match color {
        Color::Spec(rgb) => rgb,
        Color::Named(name) => content.colors[name].unwrap_or_else(|| palette.color(name as usize)),
        Color::Indexed(index) => {
            let index = usize::from(index);
            content.colors[index].unwrap_or_else(|| palette.color(index))
        }
    };
    let mut runs: Vec<Run> = Vec::new();
    for cell in content.display_iter {
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let (mut color, mut background) = (rgb(cell.fg), rgb(cell.bg));
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut color, &mut background);
        }
        let style = Style {
            color,
            background,
            flags: cell.flags - Flags::WRAPLINE,
            selected: (content.selection).is_some_and(|range| range.contains(cell.point)),
        };
        // Lines above the newest screenful are negative.
        let line = cell.point.line.0 + content.display_offset as i32;
        let line = usize::try_from(line).unwrap_or_default();
        // A tab is in the grid as it is.
        let hidden = cell.c.is_control() || cell.flags.contains(Flags::HIDDEN);
        let text = [if hidden { ' ' } else { cell.c }];
        let text = text.iter().chain(cell.zerowidth().unwrap_or_default());
        let wide = cell.flags.contains(Flags::WIDE_CHAR);
        match runs.last_mut() {
            Some(run) if !wide && run.line == line && run.style == style => {
                run.cells += 1;
                run.text.extend(text);
            }
            _ => runs.push(Run {
                line,
                column: cell.point.column.0,
                cells: if wide { 2 } else { 1 },
                text: text.collect(),
                style,
            }),
        }
    }
    runs
}

/// How big one cell is.
pub fn cell(window: &Window) -> gpui::Size<Pixels> {
    let font = window.text_system().resolve_font(&gpui::font(MONO_FONT));
    let width = window.text_system().ch_advance(font, FONT_SIZE);
    // Only fails for a font without digits.
    size(width.unwrap_or(FONT_SIZE * 0.6), LINE_HEIGHT)
}

/// Where the cursor is. That's below the grid if the user has scrolled back far enough.
pub fn cursor(term: &Term<Replies>, origin: Point<Pixels>, window: &Window) -> Bounds<Pixels> {
    let (content, cell) = (term.renderable_content(), cell(window));
    let at = content.cursor.point;
    let line = at.line.0 as f32 + content.display_offset as f32;
    let at = point(cell.width * at.column.0 as f32, cell.height * line);
    Bounds::new(origin + at, cell)
}

/// The cell at this place in the grid, or else the closest one, and which half of it is there.
pub fn at(term: &Term<Replies>, place: Point<Pixels>, window: &Window) -> (GridPoint, Side) {
    let cell = cell(window);
    let column = (place.x / cell.width).max(0.);
    let line = (place.y / cell.height).max(0.) as usize;
    let line = line.min(term.screen_lines() - 1) as i32 - term.grid().display_offset() as i32;
    let side = match column.fract() {
        ..0.5 => Side::Left,
        _ => Side::Right,
    };
    let column = Column(column as usize).min(term.last_column());
    (GridPoint::new(Line(line), column), side)
}

/// `composing` is what an input method hasn't finished yet.
pub fn paint(
    term: &Term<Replies>,
    palette: Palette,
    composing: &str,
    focused: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let (theme, cell) = (Theme::for_window(window), cell(window));
    for run in runs(term, palette) {
        let at = point(
            cell.width * run.column as f32,
            cell.height * run.line as f32,
        );
        let at = bounds.origin + at;
        let area = Bounds::new(at, size(cell.width * run.cells as f32, cell.height));
        if run.style.background != palette.background {
            window.paint_quad(fill(area, hsla(run.style.background)));
        }
        if run.style.selected {
            window.paint_quad(fill(area, theme.accent.opacity(0.25)));
        }
        let wide = run.style.flags.contains(Flags::WIDE_CHAR);
        let width = (!wide).then_some(cell.width);
        paint_text(run.text, run.style, at, width, window, cx);
    }
    let cursor_area = cursor(term, bounds.origin, window);
    let shape = term.renderable_content().cursor.shape;
    if !composing.is_empty() {
        let style = Style {
            color: palette.text,
            background: palette.background,
            flags: Flags::UNDERLINE,
            selected: false,
        };
        window.paint_quad(fill(cursor_area, theme.surface));
        paint_text(
            composing.into(),
            style,
            cursor_area.origin,
            None,
            window,
            cx,
        );
    } else if shape != CursorShape::Hidden && bounds.intersects(&cursor_area) {
        window.paint_quad(if focused {
            fill(cursor_area, theme.text.opacity(0.4))
        } else {
            outline(cursor_area, theme.muted, BorderStyle::Solid)
        });
    }
}

/// `width` is how wide each character has to be.
fn paint_text(
    text: String,
    style: Style,
    at: Point<Pixels>,
    width: Option<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let flags = style.flags;
    let lines = Flags::ALL_UNDERLINES | Flags::STRIKEOUT;
    if text.trim().is_empty() && !flags.intersects(lines) {
        return;
    }
    let mut font = gpui::font(MONO_FONT);
    if flags.contains(Flags::BOLD) {
        font.weight = FontWeight::BOLD;
    }
    if flags.contains(Flags::ITALIC) {
        font.style = FontStyle::Italic;
    }
    let dim = if flags.contains(Flags::DIM) { 0.6 } else { 1. };
    let thickness = px(1.);
    let run = TextRun {
        len: text.len(),
        font,
        color: hsla(style.color).opacity(dim),
        background_color: None,
        underline: (flags.intersects(Flags::ALL_UNDERLINES)).then(|| UnderlineStyle {
            thickness,
            ..Default::default()
        }),
        strikethrough: (flags.contains(Flags::STRIKEOUT)).then(|| StrikethroughStyle {
            thickness,
            ..Default::default()
        }),
    };
    let text = SharedString::from(text);
    let line = (window.text_system()).shape_line(text, FONT_SIZE, &[run], width);
    // What can't be drawn is left out, like anywhere else in the app.
    line.paint(at, LINE_HEIGHT, TextAlign::Left, None, window, cx)
        .ok();
}

fn hsla(Rgb { r, g, b }: Rgb) -> Hsla {
    gpui::rgb(u32::from_be_bytes([0, r, g, b])).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::{PALETTE, after};

    #[test]
    fn colours_and_wide_characters_split_the_text() {
        let (term, _) = after(b"a\x1b[31mred\x1b[7m!\x1b[0m\xe4\xb8\xadb");
        let runs = runs(&term.lock(), PALETTE);
        let shown = |run: &Run| (run.text.clone(), run.column, run.cells);
        let red = PALETTE.color(1);
        assert_eq!(shown(&runs[0]), ("a".into(), 0, 1));
        assert_eq!(shown(&runs[1]), ("red".into(), 1, 3));
        assert_eq!(runs[1].style.color, red);
        assert_eq!(shown(&runs[2]), ("!".into(), 4, 1));
        assert_eq!(runs[2].style.background, red);
        assert_eq!(shown(&runs[3]), ("中".into(), 5, 2));
        assert!(runs[4].text.starts_with("b "));
        assert_eq!((runs[4].column, runs[4].cells), (7, 73));
    }
}
