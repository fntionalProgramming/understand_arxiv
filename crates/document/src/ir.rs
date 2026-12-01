//! The document IR: the app's core data model.
//!
//! Highlights, notes and AI context will point into it through [`Anchor`]s, so block IDs must stay
//! the same every time the same paper version is parsed, and must survive the Markdown round trip.

/// A parsed paper body: blocks in reading order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Document {
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// Stable ID: the LaTeXML element id (e.g. `S2.p3.1`), or derived from document order.
    pub id: String,
    pub kind: BlockKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    /// `level` 1 is a section, 2 a subsection, and so on. `number` is the printed tag, e.g. `3.1`.
    Heading {
        level: u8,
        number: Option<String>,
        spans: Vec<Span>,
    },
    Paragraph(Vec<Span>),
    /// One list item; nesting is `depth` (0 = top level). `marker` is as printed: `•`, `1.`, `(a)`.
    ListItem {
        depth: u8,
        marker: String,
        spans: Vec<Span>,
    },
    /// One or more images (subfigures) sharing a caption.
    Figure {
        images: Vec<Image>,
        caption: Vec<Span>,
    },
    /// One or more tabulars (side by side in the source) sharing a caption.
    Table {
        caption: Vec<Span>,
        grids: Vec<Grid>,
    },
    /// LaTeX source of a display equation; `number` is the printed tag, e.g. `(1)`.
    DisplayMath {
        latex: String,
        number: Option<String>,
    },
    Footnote {
        mark: String,
        spans: Vec<Span>,
    },
    /// A bibliography entry; `label` is as printed, e.g. `[12]`.
    Reference {
        label: String,
        spans: Vec<Span>,
    },
}

/// One tabular: rows of cells as written in the source (a merged cell appears once, with its spans).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grid {
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub spans: Vec<Span>,
    pub colspan: u16,
    pub rowspan: u16,
    /// A header cell (`th`, or LaTeXML's `ltx_th`).
    pub header: bool,
    pub align: Align,
    /// Horizontal rules drawn on the cell's edges (`\hline`, booktabs).
    pub rule_above: Rule,
    pub rule_below: Rule,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            spans: Vec::new(),
            colspan: 1,
            rowspan: 1,
            header: false,
            align: Align::Left,
            rule_above: Rule::None,
            rule_below: Rule::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rule {
    #[default]
    None,
    Thin,
    /// booktabs' `\toprule` / `\bottomrule`.
    Thick,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Absolute URL on arxiv.org.
    pub src: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Inline content. Spans are kept canonical (see the parser): no empty or adjacent `Text`s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    Text(String),
    Emph(Vec<Span>),
    Strong(Vec<Span>),
    /// Inline LaTeX source.
    Math(String),
    /// A citation of a bibliography entry, e.g. target `bib.bib12`, text `12`.
    Cite {
        target: String,
        text: String,
    },
    /// A link to another block (figure, equation, section, footnote).
    Ref {
        target: String,
        text: String,
    },
    Url {
        href: String,
        text: String,
    },
}

/// A text position: `offset` counts chars into the block's [`Block::plain_text`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    pub block: String,
    pub offset: usize,
}

impl Block {
    /// The text that anchors address. Math counts as its LaTeX source.
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        match &self.kind {
            BlockKind::Heading { spans, .. }
            | BlockKind::Paragraph(spans)
            | BlockKind::ListItem { spans, .. }
            | BlockKind::Footnote { spans, .. }
            | BlockKind::Reference { spans, .. }
            | BlockKind::Figure { caption: spans, .. }
            // shortcut: table cells aren't addressable yet; add them when highlights reach tables.
            | BlockKind::Table { caption: spans, .. } => push_text(spans, &mut out),
            BlockKind::DisplayMath { latex, .. } => out.push_str(latex),
        }
        out
    }
}

fn push_text(spans: &[Span], out: &mut String) {
    for span in spans {
        match span {
            Span::Text(t) | Span::Math(t) => out.push_str(t),
            Span::Emph(inner) | Span::Strong(inner) => push_text(inner, out),
            Span::Cite { text, .. } | Span::Ref { text, .. } | Span::Url { text, .. } => {
                out.push_str(text)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Span {
        Span::Text(s.into())
    }

    #[test]
    fn plain_text_flattens_nested_spans() {
        let block = Block {
            id: "S1.p1.1".into(),
            kind: BlockKind::Paragraph(vec![
                text("See "),
                Span::Emph(vec![text("very "), Span::Strong(vec![text("bold")])]),
                text(" "),
                Span::Math("x^2".into()),
                text(" in "),
                Span::Ref {
                    target: "S1.F1".into(),
                    text: "Fig. 1".into(),
                },
                Span::Cite {
                    target: "bib.bib3".into(),
                    text: "3".into(),
                },
            ]),
        };
        let plain = block.plain_text();
        assert_eq!(plain, "See very bold x^2 in Fig. 13");
        // Offsets count chars, so an anchor lands on the same character in any encoding.
        let anchor = Anchor {
            block: block.id.clone(),
            offset: 9,
        };
        assert_eq!(plain.chars().nth(anchor.offset), Some('b'));
    }

    #[test]
    fn display_math_text_is_its_latex() {
        let block = Block {
            id: "S3.E1".into(),
            kind: BlockKind::DisplayMath {
                latex: "E=mc^2".into(),
                number: Some("(1)".into()),
            },
        };
        assert_eq!(block.plain_text(), "E=mc^2");
    }
}
