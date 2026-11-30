//! Links inside the paper: which text leads to which block, and where a reference can be read.

use std::collections::HashMap;
use std::ops::Range;

use crate::{Block, BlockKind, Document, Span};

/// A link in a block's text that leads to another block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Index into [`Document::blocks`] of the block holding the link text.
    pub block: usize,
    /// For a link in a table cell: the cell's index in reading order across the block's grids.
    /// `None` everywhere else, including table captions.
    pub cell: Option<usize>,
    /// Char range of the link text, in the block's `plain_text()` (or the cell's own text).
    pub range: Range<usize>,
    /// Index into [`Document::blocks`] of the block the link leads to.
    pub target: usize,
    pub kind: LinkKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LinkKind {
    Citation,
    Figure,
    Table,
    Equation,
    Section,
    Other,
}

/// A link whose target isn't a block; `href` is as written, e.g. `#alg1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    pub block: usize,
    pub cell: Option<usize>,
    pub range: Range<usize>,
    pub href: String,
    pub citation: bool,
}

pub fn resolve_links(doc: &Document) -> (Vec<Link>, Vec<Unresolved>) {
    let mut ids: HashMap<&str, usize> = HashMap::new();
    for (i, block) in doc.blocks.iter().enumerate() {
        ids.entry(block.id.as_str()).or_insert(i);
    }
    let mut links = Vec::new();
    let mut unresolved = Vec::new();
    for (block, b) in doc.blocks.iter().enumerate() {
        let mut found = |cell: Option<usize>, spans: &[Span]| {
            walk(spans, &mut 0, &mut |range, span| {
                let (target, citation) = match span {
                    Span::Cite { target, .. } => (target, true),
                    Span::Ref { target, .. } => (target, false),
                    _ => return,
                };
                match ids.get(target.as_str()) {
                    Some(&t) => links.push(Link {
                        block,
                        cell,
                        range,
                        target: t,
                        kind: if citation {
                            LinkKind::Citation
                        } else {
                            kind_of(&doc.blocks[t].kind)
                        },
                    }),
                    None => unresolved.push(Unresolved {
                        block,
                        cell,
                        range,
                        href: format!("#{target}"),
                        citation,
                    }),
                }
            });
        };
        match &b.kind {
            BlockKind::Heading { spans, .. }
            | BlockKind::Paragraph(spans)
            | BlockKind::ListItem { spans, .. }
            | BlockKind::Footnote { spans, .. }
            | BlockKind::Reference { spans, .. }
            | BlockKind::Figure { caption: spans, .. } => found(None, spans),
            BlockKind::Table { caption, grids } => {
                found(None, caption);
                let cells = grids.iter().flat_map(|g| g.rows.iter().flatten());
                for (i, cell) in cells.enumerate() {
                    found(Some(i), &cell.spans);
                }
            }
            BlockKind::DisplayMath { .. } => {}
        }
    }
    (links, unresolved)
}

fn kind_of(kind: &BlockKind) -> LinkKind {
    match kind {
        BlockKind::Figure { .. } => LinkKind::Figure,
        BlockKind::Table { .. } => LinkKind::Table,
        BlockKind::DisplayMath { .. } => LinkKind::Equation,
        BlockKind::Heading { .. } => LinkKind::Section,
        _ => LinkKind::Other,
    }
}

/// Visits every cite and ref in the order of `plain_text`, with its char range.
fn walk(spans: &[Span], at: &mut usize, f: &mut impl FnMut(Range<usize>, &Span)) {
    for span in spans {
        match span {
            Span::Text(t) | Span::Math(t) => *at += t.chars().count(),
            Span::Emph(inner) | Span::Strong(inner) => walk(inner, at, f),
            Span::Cite { text, .. } | Span::Ref { text, .. } => {
                let end = *at + text.chars().count();
                f(*at..end, span);
                *at = end;
            }
            Span::Url { text, .. } => *at += text.chars().count(),
        }
    }
}

/// Where a reference can be read: its first http(s) link, else an arXiv ID, else a DOI in its text.
pub fn source_url(block: &Block) -> Option<String> {
    let BlockKind::Reference { spans, .. } = &block.kind else {
        return None;
    };
    first_http(spans).or_else(|| {
        let text = block.plain_text();
        arxiv_id(&text)
            .map(|id| format!("https://arxiv.org/abs/{id}"))
            .or_else(|| doi(&text).map(|d| format!("https://doi.org/{d}")))
    })
}

fn first_http(spans: &[Span]) -> Option<String> {
    spans.iter().find_map(|span| match span {
        Span::Url { href, .. } => {
            let href = href.trim();
            let scheme_ok = ["http://", "https://"].iter().any(|p| {
                href.get(..p.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(p))
                    && href.len() > p.len()
            });
            (scheme_ok && !href.chars().any(|c| c.is_whitespace() || c.is_control()))
                .then(|| href.to_string())
        }
        Span::Emph(inner) | Span::Strong(inner) => first_http(inner),
        _ => None,
    })
}

/// The first arXiv ID after an `arXiv:` or `abs/` marker, version kept.
fn arxiv_id(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase(); // same byte offsets as `text`
    ["arxiv:", "abs/"].iter().find_map(|marker| {
        lower.match_indices(marker).find_map(|(i, _)| {
            let rest = text[i + marker.len()..].trim_start();
            let len = id_len(rest)?;
            Some(&rest[..len])
        })
    })
}

/// Byte length of the arXiv ID at the start of `s`: new style `1706.03762v7` or old style `hep-th/9901001`.
fn id_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let digits = |from: usize| {
        b[from.min(b.len())..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    let mut end = if digits(0) == 4 && b.get(4) == Some(&b'.') {
        let n = digits(5);
        if !(4..=5).contains(&n) {
            return None;
        }
        5 + n
    } else {
        let name = b
            .iter()
            .take_while(|c| c.is_ascii_alphabetic() || matches!(c, b'-' | b'.'))
            .count();
        if name == 0 || b.get(name) != Some(&b'/') || digits(name + 1) != 7 {
            return None;
        }
        name + 8
    };
    if b.get(end) == Some(&b'v') && digits(end + 1) > 0 {
        end += 1 + digits(end + 1);
    }
    Some(end)
}

/// The first DOI (`10.NNNN/…`), ended at whitespace, trailing punctuation dropped, path-encoded.
fn doi(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let start = text.match_indices("10.").find_map(|(i, _)| {
        let boundary = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        let n = b[i + 3..].iter().take_while(|c| c.is_ascii_digit()).count();
        (boundary && (4..=9).contains(&n) && b.get(i + 3 + n) == Some(&b'/')).then_some(i)
    })?;
    let token = text[start..].split_whitespace().next()?;
    let doi = token.trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '"', '\'', '’', '”']);
    let mut out = String::new();
    for c in doi.chars() {
        if c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/".contains(c) {
            out.push(c);
        } else {
            let mut buf = [0; 4];
            for byte in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cell, Grid};

    fn text(s: &str) -> Span {
        Span::Text(s.into())
    }
    fn cite(target: &str, t: &str) -> Span {
        Span::Cite {
            target: target.into(),
            text: t.into(),
        }
    }
    fn rf(target: &str, t: &str) -> Span {
        Span::Ref {
            target: target.into(),
            text: t.into(),
        }
    }
    fn block(id: &str, kind: BlockKind) -> Block {
        Block {
            id: id.into(),
            kind,
        }
    }
    fn para(id: &str, spans: Vec<Span>) -> Block {
        block(id, BlockKind::Paragraph(spans))
    }
    fn reference(id: &str, spans: Vec<Span>) -> Block {
        block(
            id,
            BlockKind::Reference {
                label: "[1]".into(),
                spans,
            },
        )
    }
    fn cell(spans: Vec<Span>) -> Cell {
        Cell {
            spans,
            ..Cell::default()
        }
    }

    #[test]
    fn nested_links_and_non_ascii_text_count_chars() {
        let doc = Document {
            blocks: vec![
                para(
                    "p",
                    vec![
                        text("é∑ "),
                        Span::Emph(vec![text("see "), Span::Strong(vec![rf("fig1", "Fig. 1")])]),
                        Span::Math("x".into()),
                        cite("bib.b1", "1"),
                    ],
                ),
                block(
                    "fig1",
                    BlockKind::Figure {
                        images: vec![],
                        caption: vec![],
                    },
                ),
                reference("bib.b1", vec![text("R")]),
            ],
        };
        let (links, unresolved) = resolve_links(&doc);
        assert!(unresolved.is_empty());
        assert_eq!(links.len(), 2);
        assert_eq!(
            (links[0].range.clone(), links[0].target, links[0].kind),
            (7..13, 1, LinkKind::Figure)
        );
        assert_eq!(
            (links[1].range.clone(), links[1].target, links[1].kind),
            (14..15, 2, LinkKind::Citation)
        );
        let chars: Vec<char> = doc.blocks[0].plain_text().chars().collect();
        assert_eq!(chars[7..13].iter().collect::<String>(), "Fig. 1");
    }

    #[test]
    fn missing_target_is_unresolved_with_its_href() {
        let doc = Document {
            blocks: vec![para(
                "p",
                vec![text("a "), rf("alg1", "Alg"), cite("bib.x", "9")],
            )],
        };
        let (links, unresolved) = resolve_links(&doc);
        assert!(links.is_empty());
        assert_eq!(unresolved.len(), 2);
        assert_eq!(
            (
                unresolved[0].href.as_str(),
                unresolved[0].range.clone(),
                unresolved[0].citation
            ),
            ("#alg1", 2..5, false)
        );
        assert_eq!(
            (
                unresolved[1].href.as_str(),
                unresolved[1].range.clone(),
                unresolved[1].citation
            ),
            ("#bib.x", 5..6, true)
        );
    }

    #[test]
    fn first_block_with_a_duplicate_id_wins() {
        let doc = Document {
            blocks: vec![
                para("a", vec![rf("dup", "x")]),
                para("dup", vec![]),
                block(
                    "dup",
                    BlockKind::DisplayMath {
                        latex: "y".into(),
                        number: None,
                    },
                ),
            ],
        };
        let (links, _) = resolve_links(&doc);
        assert_eq!((links[0].target, links[0].kind), (1, LinkKind::Other));
    }

    #[test]
    fn kind_comes_from_the_target_block() {
        let heading = BlockKind::Heading {
            level: 1,
            number: None,
            spans: vec![],
        };
        let table = BlockKind::Table {
            caption: vec![],
            grids: vec![],
        };
        let eq = BlockKind::DisplayMath {
            latex: "x".into(),
            number: None,
        };
        let doc = Document {
            blocks: vec![
                para("p", vec![rf("s", "s"), rf("t", "t"), rf("e", "e")]),
                block("s", heading),
                block("t", table),
                block("e", eq),
            ],
        };
        let kinds: Vec<_> = resolve_links(&doc).0.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            [LinkKind::Section, LinkKind::Table, LinkKind::Equation]
        );
    }

    #[test]
    fn caption_and_cells_of_two_grids() {
        let grid = |rows: Vec<Vec<Cell>>| Grid { rows };
        let doc = Document {
            blocks: vec![
                block(
                    "t",
                    BlockKind::Table {
                        caption: vec![text("ü "), cite("bib.a", "1")],
                        grids: vec![
                            grid(vec![
                                vec![
                                    cell(vec![text("no")]),
                                    cell(vec![text("é"), cite("bib.a", "2")]),
                                ],
                                vec![cell(vec![rf("t", "T")])],
                            ]),
                            grid(vec![vec![cell(vec![cite("bib.zz", "3")])]]),
                        ],
                    },
                ),
                reference("bib.a", vec![]),
            ],
        };
        let (links, unresolved) = resolve_links(&doc);
        let got: Vec<_> = links
            .iter()
            .map(|l| (l.cell, l.range.clone(), l.target))
            .collect();
        assert_eq!(
            got,
            [(None, 2..3, 1), (Some(1), 1..2, 1), (Some(2), 0..1, 0)]
        );
        assert_eq!(
            (
                unresolved[0].cell,
                unresolved[0].range.clone(),
                unresolved[0].citation
            ),
            (Some(3), 0..1, true)
        );
    }

    fn refblock(s: &str) -> Block {
        reference("bib.x", vec![text(s)])
    }
    fn src(s: &str) -> Option<String> {
        source_url(&refblock(s))
    }

    #[test]
    fn http_link_wins_and_other_schemes_are_refused() {
        let b = reference(
            "r",
            vec![
                Span::Url {
                    href: "javascript:alert(1)".into(),
                    text: "a".into(),
                },
                Span::Emph(vec![Span::Url {
                    href: "FILE:///etc/passwd".into(),
                    text: "b".into(),
                }]),
                text(" arXiv:1706.03762"),
                Span::Url {
                    href: "HTTPS://example.org/x".into(),
                    text: "c".into(),
                },
            ],
        );
        assert_eq!(source_url(&b).as_deref(), Some("HTTPS://example.org/x"));
        let b = reference(
            "r",
            vec![
                Span::Url {
                    href: "javascript:alert(1)".into(),
                    text: "a".into(),
                },
                text(" arXiv:1706.03762v5."),
            ],
        );
        assert_eq!(
            source_url(&b).as_deref(),
            Some("https://arxiv.org/abs/1706.03762v5")
        );
    }

    #[test]
    fn arxiv_ids_new_and_old_style() {
        assert_eq!(
            src("CoRR, abs/1409.0473, 2014").as_deref(),
            Some("https://arxiv.org/abs/1409.0473")
        );
        assert_eq!(
            src("arXiv preprint arXiv:2307.09288 [cs.CL]").as_deref(),
            Some("https://arxiv.org/abs/2307.09288")
        );
        assert_eq!(
            src("arXiv:hep-th/9901001v2.").as_deref(),
            Some("https://arxiv.org/abs/hep-th/9901001v2")
        );
        assert_eq!(
            src("arXiv:math.GT/0601001").as_deref(),
            Some("https://arxiv.org/abs/math.GT/0601001")
        );
    }

    #[test]
    fn doi_stops_at_whitespace_and_loses_trailing_punctuation() {
        assert_eq!(
            src("Nature, doi:10.1038/nature14539.").as_deref(),
            Some("https://doi.org/10.1038/nature14539")
        );
        assert_eq!(
            src("(https://doi.org/10.1000/a(b)c), more").as_deref(),
            Some("https://doi.org/10.1000/a(b)c")
        );
        assert_eq!(
            src("doi 10.1000/a<b>\"é x").as_deref(),
            Some("https://doi.org/10.1000/a%3Cb%3E%22%C3%A9")
        );
    }

    #[test]
    fn page_ranges_years_and_paragraphs_give_none() {
        assert_eq!(src("Journal, pages 1234–5678, 2017."), None);
        assert_eq!(src("vol. 10.1234 and 2017.12345"), None);
        assert_eq!(src("x 110.1234/abc"), None);
        assert_eq!(source_url(&para("p", vec![text("arXiv:1706.03762")])), None);
    }
}
