//! Every formula in the parser fixtures, rendered: how many render, and how long it takes.

use std::time::Instant;

use document::{BlockKind, Span, parse_html};
use math::{Style, render};

const FIXTURES: &[&str] = &[
    "1706.03762v7",
    "2006.11239v2",
    "2307.09288v2",
    "2402.08954v1",
];

fn inline_math(spans: &[Span], out: &mut Vec<String>) {
    for span in spans {
        match span {
            Span::Math(latex) => out.push(latex.clone()),
            Span::Emph(inner) | Span::Strong(inner) => inline_math(inner, out),
            _ => {}
        }
    }
}

#[test]
fn at_least_95_percent_of_fixture_formulas_render() {
    let (mut total, mut failed) = (0, Vec::new());
    let started = Instant::now();
    for name in FIXTURES {
        let path = format!(
            "{}/../document/tests/fixtures/{name}.html",
            env!("CARGO_MANIFEST_DIR")
        );
        let doc = parse_html(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut formulas = Vec::new();
        for block in &doc.blocks {
            match &block.kind {
                BlockKind::DisplayMath { latex, .. } => formulas.push((latex.clone(), true)),
                BlockKind::Table { caption, grids } => {
                    let mut inline = Vec::new();
                    inline_math(caption, &mut inline);
                    for cell in grids.iter().flat_map(|g| g.rows.iter().flatten()) {
                        inline_math(&cell.spans, &mut inline);
                    }
                    formulas.extend(inline.into_iter().map(|l| (l, false)));
                }
                BlockKind::Heading { spans, .. }
                | BlockKind::Paragraph(spans)
                | BlockKind::ListItem { spans, .. }
                | BlockKind::Footnote { spans, .. }
                | BlockKind::Reference { spans, .. }
                | BlockKind::Figure { caption: spans, .. } => {
                    let mut inline = Vec::new();
                    inline_math(spans, &mut inline);
                    formulas.extend(inline.into_iter().map(|l| (l, false)));
                }
            }
        }
        for (latex, display) in formulas {
            total += 1;
            let style = Style {
                display,
                size: 15.,
                color: 0x1d1d1f,
            };
            if let Err(e) = render(&latex, &style) {
                failed.push(format!("{name}: {latex}  →  {e}"));
            }
        }
    }
    let elapsed = started.elapsed();
    let rate = 100. * (total - failed.len()) as f64 / total as f64;
    println!(
        "{total} formulas, {} fell back ({rate:.1}% rendered) in {elapsed:?}",
        failed.len()
    );
    for f in failed.iter().take(40) {
        println!("  {f}");
    }
    assert!(rate >= 95., "only {rate:.1}% rendered");
}
