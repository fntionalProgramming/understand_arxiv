//! Parser tests on saved arXiv HTML (no network).

use std::collections::HashSet;

use document::{Block, BlockKind, Document, Span, parse_html};

const FIXTURES: &[&str] = &[
    "1706.03762v7",
    "2006.11239v2",
    "2307.09288v2",
    "2402.08954v1",
];

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}.html", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn parse(name: &str) -> Document {
    parse_html(&fixture(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn block<'a>(doc: &'a Document, id: &str) -> &'a Block {
    doc.blocks
        .iter()
        .find(|b| b.id == id)
        .unwrap_or_else(|| panic!("no block {id}"))
}

#[test]
fn every_fixture_parses_with_unique_ids() {
    for name in FIXTURES {
        let doc = parse(name);
        assert!(
            doc.blocks.len() > 20,
            "{name}: only {} blocks",
            doc.blocks.len()
        );
        let mut seen = HashSet::new();
        for b in &doc.blocks {
            assert!(seen.insert(&b.id), "{name}: duplicate id {}", b.id);
        }
    }
}

#[test]
fn parsing_twice_gives_identical_documents() {
    for name in FIXTURES {
        assert_eq!(parse(name), parse(name), "{name}");
    }
}

#[test]
fn headings_carry_level_number_and_section_id() {
    let doc = parse("1706.03762v7");
    let BlockKind::Heading {
        level,
        number,
        spans,
    } = &block(&doc, "S3").kind
    else {
        panic!("S3 is not a heading");
    };
    assert_eq!((*level, number.as_deref()), (1, Some("3")));
    assert_eq!(spans, &[Span::Text("Model Architecture".into())]);

    let BlockKind::Heading { level, number, .. } = &block(&doc, "S3.SS1").kind else {
        panic!("S3.SS1 is not a heading");
    };
    assert_eq!((*level, number.as_deref()), (2, Some("3.1")));
}

#[test]
fn paragraphs_have_citations_math_and_refs() {
    let doc = parse("1706.03762v7");
    let b = block(&doc, "S3.p1.1");
    let BlockKind::Paragraph(spans) = &b.kind else {
        panic!("not a paragraph");
    };
    assert!(b.plain_text().starts_with(
        "Most competitive neural sequence transduction models have an encoder-decoder structure [5, 2, 35]."
    ));
    assert!(spans.contains(&Span::Cite {
        target: "bib.bib5".into(),
        text: "5".into()
    }));
    assert!(spans.contains(&Span::Math("(x_{1},...,x_{n})".into())));
    let BlockKind::Paragraph(next) = &block(&doc, "S3.p2.1").kind else {
        panic!("not a paragraph");
    };
    assert!(next.contains(&Span::Ref {
        target: "S3.F1".into(),
        text: "1".into()
    }));
}

#[test]
fn front_matter_and_navigation_are_skipped() {
    let doc = parse("1706.03762v7");
    let all: String = doc.blocks.iter().map(Block::plain_text).collect();
    assert!(
        !all.contains("Ashish Vaswani"),
        "author list leaked into the body"
    );
    assert!(
        !doc.blocks
            .iter()
            .any(|b| b.plain_text() == "Attention Is All You Need")
    );
}

fn display_math<'a>(doc: &'a Document, id: &str) -> (&'a str, Option<&'a str>) {
    match &block(doc, id).kind {
        BlockKind::DisplayMath { latex, number } => (latex, number.as_deref()),
        other => panic!("{id} is not display math: {other:?}"),
    }
}

#[test]
fn single_equation_keeps_latex_and_number() {
    let doc = parse("1706.03762v7");
    let (latex, number) = display_math(&doc, "S3.E1");
    assert_eq!(
        latex,
        r"\mathrm{Attention}(Q,K,V)=\mathrm{softmax}(\frac{QK^{T}}{\sqrt{d_{k}}})V"
    );
    assert_eq!(number, Some("(1)"));
}

#[test]
fn aligned_group_gives_one_block_per_equation() {
    let doc = parse("2006.11239v2");
    let (latex, number) = display_math(&doc, "S2.E1");
    assert!(
        latex.starts_with(r"\displaystyle p_{\theta}(\mathbf{x}_{0:T}) \displaystyle\coloneqq")
    );
    assert_eq!(number, Some("(1)"));
    let count = doc
        .blocks
        .iter()
        .filter(|b| matches!(b.kind, BlockKind::DisplayMath { .. }))
        .count();
    assert_eq!(count, 26, "DDPM numbers its equations (1)–(26)");
}

#[test]
fn figures_have_absolute_images_and_caption() {
    let doc = parse("1706.03762v7");
    let BlockKind::Figure { images, caption } = &block(&doc, "S3.F1").kind else {
        panic!("S3.F1 is not a figure");
    };
    assert_eq!(images.len(), 1);
    assert_eq!(
        images[0].src,
        "https://arxiv.org/html/1706.03762v7/Figures/ModalNet-21.png"
    );
    assert_eq!((images[0].width, images[0].height), (Some(912), Some(1344)));
    assert_eq!(
        caption,
        &[Span::Text(
            "Figure 1: The Transformer - model architecture.".into()
        )]
    );

    // Subfigures stay inside their figure instead of leaking out as paragraphs.
    let BlockKind::Figure { images, .. } = &block(&doc, "S3.F2").kind else {
        panic!("S3.F2 is not a figure");
    };
    assert_eq!(images.len(), 2);
    assert!(!doc.blocks.iter().any(|b| b.id.starts_with("S3.F2.")));
}

#[test]
fn simple_tables_are_grids_and_merged_cells_are_placeholders() {
    let doc = parse("1706.03762v7");
    let BlockKind::Table { caption, rows } = &block(&doc, "S6.T3").kind else {
        panic!("S6.T3 is not a table");
    };
    assert!(rows.is_none(), "Table 3 has rowspans");
    assert!(matches!(&caption[0], Span::Text(t) if t.starts_with("Table 3: Variations")));

    let doc = parse("2307.09288v2");
    let tables: Vec<_> = doc
        .blocks
        .iter()
        .filter_map(|b| match &b.kind {
            BlockKind::Table { rows, .. } => Some(rows),
            _ => None,
        })
        .collect();
    assert!(tables.len() >= 40, "only {} tables", tables.len());
    let grid = tables
        .iter()
        .find_map(|r| r.as_ref())
        .expect("a simple table");
    assert!(grid.len() > 1 && grid.iter().all(|row| !row.is_empty()));
}
