//! Draws a terminal's grid.

use crate::session::{Palette, Replies};
use alacritty_terminal::{
    Term,
    term::cell::Flags,
    vte::ansi::{Color, Rgb},
};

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
