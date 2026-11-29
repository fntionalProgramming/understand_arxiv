//! The table of contents: a pipeline stage over the IR, like the sidebar of arXiv's HTML papers.

use crate::{BlockKind, Document};

/// One heading of the paper, in reading order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocEntry {
    /// The heading block's ID, which is also its [`crate::Anchor`] block.
    pub id: String,
    /// Nesting depth in the contents: 1 is top level, 2 is inside the entry above it, and so on.
    pub level: u8,
    /// The printed number, e.g. `3.2.2`; `None` for the abstract, references and the like.
    pub number: Option<String>,
    /// The heading's plain text (inline math as its LaTeX source).
    pub title: String,
}

/// Every heading of `doc` in reading order, nested as on arXiv.
///
/// The nesting follows the paper's structure rather than the raw heading level: LaTeXML gives
/// the abstract an `h6` and run-in paragraph titles an `h4` or `h5`, so an entry sits one level
/// below the nearest earlier heading of a lower level, and the abstract stays top level.
pub fn table_of_contents(doc: &Document) -> Vec<TocEntry> {
    // The heading levels of the entries enclosing the current one.
    let mut open: Vec<u8> = Vec::new();
    let mut entries = Vec::new();
    for block in &doc.blocks {
        let BlockKind::Heading { level, number, .. } = &block.kind else {
            continue;
        };
        while open.last().is_some_and(|&outer| outer >= *level) {
            open.pop();
        }
        open.push(*level);
        entries.push(TocEntry {
            id: block.id.clone(),
            // At most 6 headings deep (h1 to h6), so it fits.
            level: open.len() as u8,
            number: number.clone(),
            title: block.plain_text().trim().to_string(),
        });
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Block, Span};

    fn heading(id: &str, level: u8) -> Block {
        Block {
            id: id.into(),
            kind: BlockKind::Heading {
                level,
                number: None,
                spans: vec![Span::Text(format!(" {id} "))],
            },
        }
    }

    #[test]
    fn entries_nest_under_the_nearest_lower_level() {
        let doc = Document {
            blocks: vec![
                heading("abstract", 5),
                heading("S1", 1),
                heading("S1.SS1", 2),
                heading("S1.SS1.Px1", 4),
                heading("S1.SS2", 2),
                heading("S2", 1),
                heading("S2.Px1", 4),
            ],
        };
        let toc = table_of_contents(&doc);
        let levels: Vec<_> = toc.iter().map(|e| (e.id.as_str(), e.level)).collect();
        assert_eq!(
            levels,
            [
                ("abstract", 1),
                ("S1", 1),
                ("S1.SS1", 2),
                ("S1.SS1.Px1", 3),
                ("S1.SS2", 2),
                ("S2", 1),
                ("S2.Px1", 2),
            ]
        );
        assert_eq!(toc[0].title, "abstract");
    }
}
