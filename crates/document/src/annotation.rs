//! Annotations on the IR: highlights and underlines, with an optional note, anchored to text
//! positions so they survive re-parsing the same paper version.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::Anchor;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Annotation {
    pub id: u64,
    /// Where the marked text starts and ends (`to` is exclusive); `from` comes first in reading order.
    pub from: Anchor,
    pub to: Anchor,
    pub mark: Mark,
    pub color: Color,
    pub note: Option<String>,
    /// What the user asked Claude about the marked text. Files from before this have none, and
    /// files without one can be opened by older versions of the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<Question>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub text: String,
    pub length: Length,
    /// Only a short answer is kept. A long one is in the terminal.
    pub answer: Option<String>,
}

/// How long the answer should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Length {
    #[default]
    Short,
    Long,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mark {
    Highlight,
    Underline,
}

/// The highlighter colours, in shortcut order (⌃⌘1 … ⌃⌘5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Color {
    #[default]
    Yellow,
    Green,
    Blue,
    Pink,
    Purple,
}

impl Color {
    pub const ALL: [Color; 5] = [
        Color::Yellow,
        Color::Green,
        Color::Blue,
        Color::Pink,
        Color::Purple,
    ];
}

/// A text position as (block index in reading order, char offset in the block's plain text).
pub type Position = (usize, usize);

/// The chars of block `block` (of length `len`) covered by the span `from..to` (exclusive end),
/// or `None` if the span doesn't touch it. The span may run across several blocks: a block in
/// the middle is covered whole.
pub fn covered(from: Position, to: Position, block: usize, len: usize) -> Option<Range<usize>> {
    let (from, to) = if from <= to { (from, to) } else { (to, from) };
    if block < from.0 || block > to.0 {
        return None;
    }
    let start = if block == from.0 { from.1.min(len) } else { 0 };
    let end = if block == to.0 { to.1.min(len) } else { len };
    (start < end).then_some(start..end)
}

/// The text that the span `from..to` covers in each block. `text` is a block's plain text.
pub fn covered_text<'a>(
    from: Position,
    to: Position,
    text: impl Fn(usize) -> Option<&'a str>,
) -> Vec<String> {
    let (from, to) = (from.min(to), from.max(to));
    let parts = (from.0..=to.0).filter_map(|block| {
        let text = text(block)?;
        let range = covered(from, to, block, text.chars().count())?;
        Some(text.chars().skip(range.start).take(range.len()).collect())
    });
    parts.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_inside_one_block() {
        assert_eq!(covered((3, 2), (3, 7), 3, 20), Some(2..7));
        assert_eq!(covered((3, 2), (3, 7), 4, 20), None);
        // Dragging backwards selects the same text.
        assert_eq!(covered((3, 7), (3, 2), 3, 20), Some(2..7));
    }

    #[test]
    fn a_span_across_blocks_covers_the_middle_ones_whole() {
        let (from, to) = ((2, 15), (5, 4));
        assert_eq!(covered(from, to, 2, 20), Some(15..20));
        assert_eq!(covered(from, to, 3, 9), Some(0..9));
        assert_eq!(covered(from, to, 5, 30), Some(0..4));
        assert_eq!(covered(from, to, 1, 9), None);
        assert_eq!(covered(from, to, 6, 9), None);
    }

    #[test]
    fn empty_and_clamped_spans() {
        assert_eq!(
            covered((2, 5), (2, 5), 2, 20),
            None,
            "a click is not a selection"
        );
        assert_eq!(
            covered((2, 18), (2, 40), 2, 20),
            Some(18..20),
            "clamped to the block"
        );
        assert_eq!(
            covered((2, 20), (3, 0), 2, 20),
            None,
            "nothing of block 2 is covered"
        );
    }
}
