//! Parser tests on saved arXiv HTML (no network).

use std::collections::HashSet;

use document::{Align, Block, BlockKind, Cell, Document, Grid, Rule, Span, parse_html};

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
fn tables_keep_merged_cells_headers_and_rules() {
    let doc = parse("1706.03762v7");
    let BlockKind::Table { caption, grids } = &block(&doc, "S6.T3").kind else {
        panic!("S6.T3 is not a table");
    };
    assert!(matches!(&caption[0], Span::Text(t) if t.starts_with("Table 3: Variations")));
    assert_eq!(grids.len(), 1);
    let cells: Vec<&Cell> = grids[0].rows.iter().flatten().collect();
    assert!(
        cells.iter().any(|c| c.rowspan == 2),
        "Table 3 merges cells across rows"
    );
    assert!(
        cells
            .iter()
            .any(|c| c.rule_above != Rule::None || c.rule_below != Rule::None)
    );
    assert!(cells.iter().any(|c| c.align == Align::Center));

    // Every Llama 2 table keeps its content: no placeholders, merged cells included.
    let doc = parse("2307.09288v2");
    let grids: Vec<&Grid> = doc
        .blocks
        .iter()
        .flat_map(|b| match &b.kind {
            BlockKind::Table { grids, .. } => grids.iter().collect(),
            _ => Vec::new(),
        })
        .collect();
    // 54 top-level tabulars in the source, one of them empty (24 more are nested in cells).
    assert_eq!(grids.len(), 53);
    assert!(grids.iter().all(|g| !g.rows.is_empty()));
    let merged = grids
        .iter()
        .filter(|g| {
            g.rows
                .iter()
                .flatten()
                .any(|c| c.colspan > 1 || c.rowspan > 1)
        })
        .count();
    assert!(merged >= 20, "only {merged} grids with merged cells");
}

#[test]
fn nested_tabulars_stay_inside_their_cell() {
    let html = r#"<article class="ltx_document"><figure id="T1" class="ltx_table">
        <table class="ltx_tabular"><tr>
          <td class="ltx_td ltx_th">a</td>
          <td class="ltx_td"><table class="ltx_tabular"><tr><td>b1</td></tr><tr><td>b2</td></tr></table></td>
        </tr></table></figure></article>"#;
    let doc = parse_html(html).unwrap();
    let BlockKind::Table { grids, .. } = &doc.blocks[0].kind else {
        panic!("not a table");
    };
    assert_eq!(grids.len(), 1, "the inner tabular isn't a grid of its own");
    assert_eq!(
        grids[0].rows.len(),
        1,
        "the inner rows don't become outer rows"
    );
    let row = &grids[0].rows[0];
    assert!(row[0].header);
    assert_eq!(
        Block {
            id: String::new(),
            kind: BlockKind::Paragraph(row[1].spans.clone())
        }
        .plain_text(),
        "b1b2"
    );
}

#[test]
fn list_items_are_blocks_with_marker_and_depth() {
    let doc = parse("1706.03762v7");
    let b = block(&doc, "S3.I1.i1");
    let BlockKind::ListItem { depth, marker, .. } = &b.kind else {
        panic!("S3.I1.i1 is not a list item");
    };
    assert_eq!((*depth, marker.as_str()), (0, "•"));
    assert!(
        b.plain_text()
            .starts_with("In \"encoder-decoder attention\" layers")
    );
}

#[test]
fn footnotes_follow_the_block_that_marks_them() {
    let doc = parse("1706.03762v7");
    let at = doc.blocks.iter().position(|b| b.id == "footnote1").unwrap();
    let BlockKind::Footnote { mark, .. } = &doc.blocks[at].kind else {
        panic!("footnote1 is not a footnote");
    };
    assert!(
        doc.blocks[at]
            .plain_text()
            .starts_with("To illustrate why the dot products get large")
    );
    let BlockKind::Paragraph(spans) = &doc.blocks[at - 1].kind else {
        panic!("block before footnote1 is not a paragraph");
    };
    assert!(spans.contains(&Span::Ref {
        target: "footnote1".into(),
        text: mark.clone()
    }));
}

#[test]
fn references_have_label_and_text() {
    let doc = parse("1706.03762v7");
    let b = block(&doc, "bib.bib1");
    let BlockKind::Reference { label, .. } = &b.kind else {
        panic!("bib.bib1 is not a reference");
    };
    assert_eq!(label, "[1]");
    assert_eq!(
        b.plain_text(),
        "Jimmy Lei Ba, Jamie Ryan Kiros, and Geoffrey E Hinton. Layer normalization. arXiv preprint arXiv:1607.06450, 2016."
    );
}

#[test]
fn citations_and_footnote_marks_resolve_to_blocks() {
    fn targets<'a>(spans: &'a [Span], out: &mut Vec<&'a str>) {
        for span in spans {
            match span {
                Span::Cite { target, .. } => out.push(target),
                Span::Ref { target, .. } if target.starts_with("footnote") => out.push(target),
                Span::Emph(inner) | Span::Strong(inner) => targets(inner, out),
                _ => {}
            }
        }
    }
    for name in FIXTURES {
        let doc = parse(name);
        let ids: HashSet<_> = doc.blocks.iter().map(|b| b.id.as_str()).collect();
        let mut found = Vec::new();
        for b in &doc.blocks {
            if let BlockKind::Paragraph(spans) | BlockKind::ListItem { spans, .. } = &b.kind {
                targets(spans, &mut found);
            }
        }
        assert!(!found.is_empty(), "{name}: no citations found");
        for target in found {
            assert!(ids.contains(target), "{name}: dangling target {target}");
        }
    }
}

#[test]
fn inline_content_never_spans_lines() {
    fn check(spans: &[Span], name: &str) {
        for span in spans {
            match span {
                Span::Text(t) | Span::Math(t) => assert!(!t.contains('\n'), "{name}: {t:?}"),
                Span::Emph(inner) | Span::Strong(inner) => check(inner, name),
                Span::Cite { text, .. } | Span::Ref { text, .. } | Span::Url { text, .. } => {
                    assert!(!text.contains('\n'), "{name}: {text:?}")
                }
            }
        }
    }
    for name in FIXTURES {
        for b in &parse(name).blocks {
            match &b.kind {
                BlockKind::Table { caption, grids } => {
                    check(caption, name);
                    for cell in grids.iter().flat_map(|g| g.rows.iter().flatten()) {
                        check(&cell.spans, name);
                    }
                }
                BlockKind::Heading { spans, .. }
                | BlockKind::Paragraph(spans)
                | BlockKind::ListItem { spans, .. }
                | BlockKind::Footnote { spans, .. }
                | BlockKind::Reference { spans, .. }
                | BlockKind::Figure { caption: spans, .. } => check(spans, name),
                BlockKind::DisplayMath { .. } => {}
            }
        }
    }
}

#[test]
fn front_matter_comes_from_the_page() {
    let front = document::parse_front(&fixture("1706.03762v7")).unwrap();
    assert_eq!(front.title, "Attention Is All You Need");
    assert_eq!(
        front.authors[..3],
        ["Ashish Vaswani", "Noam Shazeer", "Niki Parmar"]
    );
    assert!(
        front
            .abstract_text
            .starts_with("The dominant sequence transduction models")
    );

    let front = document::parse_front(&fixture("2307.09288v2")).unwrap();
    assert!(front.title.starts_with("Llama 2"), "{}", front.title);
    assert!(
        front
            .abstract_text
            .starts_with("In this work, we develop and release Llama 2")
    );
}
