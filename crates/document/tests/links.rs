//! Link tests on saved arXiv HTML (no network).
//!
//! The counts were checked by hand against each page's anchors (see agents_changes.md): a
//! footnote mark is a link here but no anchor in the HTML, and a figure the parser drops (an
//! SVG picture, an algorithm) takes its caption's links with it.

use document::{BlockKind, Document, LinkKind, Span, parse_html, resolve_links, source_url};

const FIXTURES: &[&str] = &[
    "1706.03762v7",
    "2006.11239v2",
    "2307.09288v2",
    "2402.08954v1",
];

fn doc(name: &str) -> Document {
    let path = format!("{}/tests/fixtures/{name}.html", env!("CARGO_MANIFEST_DIR"));
    let html = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    parse_html(&html).unwrap()
}

fn flat(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|s| match s {
            Span::Text(t) | Span::Math(t) => t.clone(),
            Span::Emph(i) | Span::Strong(i) => flat(i),
            Span::Cite { text, .. } | Span::Ref { text, .. } | Span::Url { text, .. } => {
                text.clone()
            }
        })
        .collect()
}

/// The text of every cite and ref in `spans`, in order.
fn link_texts(spans: &[Span], out: &mut Vec<String>) {
    for s in spans {
        match s {
            Span::Emph(i) | Span::Strong(i) => link_texts(i, out),
            Span::Cite { text, .. } | Span::Ref { text, .. } => out.push(text.clone()),
            _ => {}
        }
    }
}

/// The text each link range points into: the block's `plain_text`, or the cell's own text.
fn text_of(doc: &Document, block: usize, cell: Option<usize>) -> String {
    match (&doc.blocks[block].kind, cell) {
        (BlockKind::Table { grids, .. }, Some(i)) => {
            let cell = grids.iter().flat_map(|g| g.rows.iter().flatten()).nth(i);
            flat(&cell.expect("cell index in range").spans)
        }
        (_, None) => doc.blocks[block].plain_text(),
        _ => panic!("cell link outside a table"),
    }
}

#[test]
fn every_range_slices_to_its_links_text() {
    for name in FIXTURES {
        let d = doc(name);
        let (links, unresolved) = resolve_links(&d);
        // Both lists come in document order; merge them back into one.
        let mut all: Vec<_> = links
            .iter()
            .map(|l| (l.block, l.cell, l.range.clone()))
            .chain(
                unresolved
                    .iter()
                    .map(|u| (u.block, u.cell, u.range.clone())),
            )
            .collect();
        all.sort_by_key(|(b, c, r)| (*b, c.is_some(), *c, r.start));
        let got: Vec<String> = all
            .iter()
            .map(|(b, c, r)| {
                let text = text_of(&d, *b, *c);
                text.chars().skip(r.start).take(r.len()).collect()
            })
            .collect();

        let mut want = Vec::new();
        for b in &d.blocks {
            match &b.kind {
                BlockKind::Heading { spans, .. }
                | BlockKind::Paragraph(spans)
                | BlockKind::ListItem { spans, .. }
                | BlockKind::Footnote { spans, .. }
                | BlockKind::Reference { spans, .. }
                | BlockKind::Figure { caption: spans, .. } => link_texts(spans, &mut want),
                BlockKind::Table { caption, grids } => {
                    link_texts(caption, &mut want);
                    for cell in grids.iter().flat_map(|g| g.rows.iter().flatten()) {
                        link_texts(&cell.spans, &mut want);
                    }
                }
                BlockKind::DisplayMath { .. } => {}
            }
        }
        assert_eq!(got, want, "{name}");
        assert!(!unresolved.iter().any(|u| u.citation), "{name}");
    }
}

/// (citations, resolved cross-references, unresolved cross-references, citations in table cells,
/// references with a source) per fixture.
#[test]
fn link_and_source_counts_are_pinned() {
    let want = [
        ("1706.03762v7", (76, 19, 0, 18, 22)),
        ("2006.11239v2", (116, 67, 13, 17, 15)),
        ("2307.09288v2", (194, 164, 22, 1, 74)),
        ("2402.08954v1", (5, 2, 0, 0, 6)),
    ];
    for (name, expected) in want {
        let d = doc(name);
        let (links, unresolved) = resolve_links(&d);
        let citations = links.iter().filter(|l| l.kind == LinkKind::Citation);
        let got = (
            citations.clone().count(),
            links.len() - citations.clone().count(),
            unresolved.len(),
            citations.filter(|l| l.cell.is_some()).count(),
            d.blocks.iter().filter(|b| source_url(b).is_some()).count(),
        );
        assert_eq!(got, expected, "{name}");
    }
}

#[test]
fn algorithms_the_parser_drops_stay_unresolved() {
    let (_, unresolved) = resolve_links(&doc("2006.11239v2"));
    let u = unresolved.iter().find(|u| u.href == "#alg2").unwrap();
    assert!(!u.citation);
}

#[test]
fn sources_are_http_urls_only() {
    for name in FIXTURES {
        for b in &doc(name).blocks {
            if let Some(url) = source_url(b) {
                assert!(
                    url.starts_with("http://") || url.starts_with("https://"),
                    "{url}"
                );
            }
        }
    }
}
