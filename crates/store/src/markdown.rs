//! The paper file format: Paper ⇄ Markdown, lossless for everything the IR holds.
//!
//! ```markdown
//! ---
//! format_version: 2
//! id: "2402.08954"
//! title: "…"                         (every value is JSON, which is also valid YAML)
//! ---
//!
//! # Title
//!
//! <!-- block: S1 heading {"number":"1"} -->
//! ## 1 Introduction
//!
//! <!-- block: S1.p1.1 paragraph -->
//! Text with _emphasis_, **strong**, $x^2$, [5](cite:bib.bib5), [1](ref:S1.F1), [site](https://…).
//!
//! ## Notes
//! ```
//!
//! Each block is a marker comment (id, kind, and JSON for anything the Markdown alone can't say
//! unambiguously) followed by its Markdown. Text escapes `\ * _ $ [ ] | <` with a backslash.

use document::{Align, Block, BlockKind, Cell, Rule, Span};
use serde_json::{Value, json};

use crate::Paper;

/// 2: tables keep merged cells, headers, alignment and rules (1 had a "complex" placeholder).
pub const FORMAT_VERSION: u32 = 2;

pub(crate) const NOTES_HEADING: &str = "## Notes";

pub fn to_markdown(paper: &Paper) -> String {
    let m = &paper.meta;
    let mut out = String::from("---\n");
    let fields = [
        ("format_version", json!(FORMAT_VERSION)),
        ("id", json!(m.id.id())),
        ("version", json!(m.id.version())),
        ("title", json!(m.title)),
        ("authors", json!(m.authors)),
        ("abstract", json!(m.abstract_text)),
        ("categories", json!(m.categories)),
        ("published", json!(m.published)),
        ("updated", json!(m.updated)),
        ("url", json!(format!("https://arxiv.org/abs/{}", m.id))),
    ];
    for (key, value) in fields {
        out.push_str(&format!("{key}: {value}\n"));
    }
    // Display only (the reader takes the title from the front matter); one line, always.
    let title = m.title.split_whitespace().collect::<Vec<_>>().join(" ");
    out.push_str(&format!("---\n\n# {title}\n\n"));

    for block in &paper.doc.blocks {
        let (kind, attrs, content) = block_parts(block);
        out.push_str(&format!("<!-- block: {} {kind}", block.id));
        if let Some(attrs) = attrs {
            out.push_str(&format!(" {attrs}"));
        }
        out.push_str(&format!(" -->\n{content}\n\n"));
    }
    out.push_str(NOTES_HEADING);
    out.push('\n');
    out
}

/// The marker's kind word, its JSON attributes, and the block's Markdown.
fn block_parts(block: &Block) -> (&'static str, Option<Value>, String) {
    match &block.kind {
        BlockKind::Heading {
            level,
            number,
            spans,
        } => {
            let mut md = "#".repeat(usize::from(*level) + 1) + " ";
            if let Some(n) = number {
                md.push_str(n);
                md.push(' ');
            }
            md.push_str(&inline(spans));
            let attrs = number.as_ref().map(|n| json!({ "number": n }));
            ("heading", attrs, md)
        }
        BlockKind::Paragraph(spans) => ("paragraph", None, inline(spans)),
        BlockKind::ListItem {
            depth,
            marker,
            spans,
        } => {
            let md = format!("{} {}", item_prefix(*depth, marker), inline(spans));
            (
                "item",
                Some(json!({ "depth": depth, "marker": marker })),
                md,
            )
        }
        BlockKind::Figure { images, caption } => {
            let sizes: Vec<_> = images.iter().map(|i| json!([i.width, i.height])).collect();
            let mut lines: Vec<_> = images
                .iter()
                .map(|i| format!("![figure]({})", link_target(&i.src)))
                .collect();
            if !caption.is_empty() {
                lines.push(inline(caption));
            }
            ("figure", Some(json!({ "sizes": sizes })), lines.join("\n"))
        }
        BlockKind::Table { caption, grids } => {
            // The caption, then each grid after a blank line as a pipe table. A merged cell is
            // padded with empty cells across its columns so editors still line the table up;
            // spans, headers, alignment and rules go in the attributes.
            let mut lines = vec![inline(caption)];
            let mut meta = Vec::new();
            for grid in grids {
                lines.push(String::new());
                let mut grid_meta = Vec::new();
                for (i, row) in grid.rows.iter().enumerate() {
                    let mut cells = Vec::new();
                    for cell in row {
                        cells.push(inline(&cell.spans));
                        cells.extend((1..cell.colspan).map(|_| String::new()));
                    }
                    lines.push(format!("| {} |", cells.join(" | ")));
                    if i == 0 {
                        lines.push(format!("|{}", "---|".repeat(cells.len())));
                    }
                    grid_meta.push(row.iter().map(cell_meta).collect::<Vec<_>>());
                }
                meta.push(grid_meta);
            }
            ("table", Some(json!({ "grids": meta })), lines.join("\n"))
        }
        BlockKind::DisplayMath { latex, number } => {
            let attrs = number.as_ref().map(|n| json!({ "number": n }));
            ("math", attrs, format!("$$\n{latex}\n$$"))
        }
        BlockKind::Footnote { mark, spans } => {
            let md = format!("[^{mark}]: {}", inline(spans));
            ("footnote", Some(json!({ "mark": mark })), md)
        }
        BlockKind::Reference { label, spans } => {
            let md = format!("{label} {}", inline(spans));
            ("reference", Some(json!({ "label": label })), md)
        }
    }
}

/// A cell's layout, leaving out defaults (one column, one row, data cell, left, no rules).
fn cell_meta(cell: &Cell) -> Value {
    let mut meta = serde_json::Map::new();
    if cell.colspan != 1 {
        meta.insert("cs".into(), json!(cell.colspan));
    }
    if cell.rowspan != 1 {
        meta.insert("rs".into(), json!(cell.rowspan));
    }
    if cell.header {
        meta.insert("h".into(), json!(true));
    }
    match cell.align {
        Align::Left => {}
        Align::Center => _ = meta.insert("a".into(), json!("c")),
        Align::Right => _ = meta.insert("a".into(), json!("r")),
    }
    for (key, rule) in [("t", cell.rule_above), ("b", cell.rule_below)] {
        match rule {
            Rule::None => {}
            Rule::Thin => _ = meta.insert(key.into(), json!(1)),
            Rule::Thick => _ = meta.insert(key.into(), json!(2)),
        }
    }
    Value::Object(meta)
}

/// `- ` for bullets, the printed marker otherwise, indented two spaces per level.
pub(crate) fn item_prefix(depth: u8, marker: &str) -> String {
    let marker = if marker == "•" { "-" } else { marker };
    format!("{}{marker}", "  ".repeat(usize::from(depth)))
}

fn inline(spans: &[Span]) -> String {
    let mut out = String::new();
    write_spans(spans, &mut out);
    out
}

fn write_spans(spans: &[Span], out: &mut String) {
    for span in spans {
        match span {
            Span::Text(t) => escape(t, out),
            Span::Emph(inner) => {
                out.push('_');
                write_spans(inner, out);
                out.push('_');
            }
            Span::Strong(inner) => {
                out.push_str("**");
                write_spans(inner, out);
                out.push_str("**");
            }
            Span::Math(latex) => {
                out.push('$');
                out.push_str(latex);
                out.push('$');
            }
            Span::Cite { target, text } => link(text, &format!("cite:{target}"), out),
            Span::Ref { target, text } => link(text, &format!("ref:{target}"), out),
            Span::Url { href, text } => link(text, href, out),
        }
    }
}

fn link(text: &str, target: &str, out: &mut String) {
    out.push('[');
    escape(text, out);
    out.push_str("](");
    out.push_str(&link_target(target));
    out.push(')');
}

/// CommonMark's `<…>` form lets a target contain `)` or spaces.
pub(crate) fn link_target(target: &str) -> String {
    if target.contains([')', ' ', '\t']) {
        format!("<{target}>")
    } else {
        target.to_string()
    }
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        if matches!(c, '\\' | '*' | '_' | '$' | '[' | ']' | '|' | '<') {
            out.push('\\');
        }
        out.push(c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arxiv::{Metadata, parse_id};
    use document::Document;

    fn paper(blocks: Vec<Block>) -> Paper {
        Paper {
            meta: Metadata {
                id: parse_id("2402.08954v1").unwrap(),
                title: "Say \"hi\": a título\nsplit".into(),
                authors: vec!["A. Author".into(), "B. Ñandú".into()],
                abstract_text: "An abstract.".into(),
                categories: vec!["cs.DL".into()],
                published: "2024-02-14T05:49:29Z".into(),
                updated: "2024-02-14T05:49:29Z".into(),
            },
            doc: Document { blocks },
        }
    }

    #[test]
    fn front_matter_values_are_json_lines() {
        let md = to_markdown(&paper(vec![]));
        assert!(md.starts_with("---\nformat_version: 2\nid: \"2402.08954\"\nversion: 1\n"));
        assert!(md.contains("\ntitle: \"Say \\\"hi\\\": a título\\nsplit\"\n"));
        assert!(md.contains("\nauthors: [\"A. Author\",\"B. Ñandú\"]\n"));
        assert!(md.contains("\nurl: \"https://arxiv.org/abs/2402.08954v1\"\n---\n"));
        assert!(md.ends_with("\n## Notes\n"));
    }

    #[test]
    fn blocks_get_markers_and_markdown() {
        let md = to_markdown(&paper(vec![
            Block {
                id: "S1".into(),
                kind: BlockKind::Heading {
                    level: 1,
                    number: Some("1".into()),
                    spans: vec![Span::Text("Intro".into())],
                },
            },
            Block {
                id: "S1.E1".into(),
                kind: BlockKind::DisplayMath {
                    latex: "E=mc^2".into(),
                    number: None,
                },
            },
        ]));
        assert!(md.contains(
            "<!-- block: S1 heading {\"number\":\"1\"} -->\n## 1 Intro\n\n<!-- block: S1.E1 math -->\n$$\nE=mc^2\n$$\n\n## Notes\n"
        ));
    }

    #[test]
    fn inline_escapes_and_links() {
        let spans = [
            Span::Text("a*b_c$d[e]|f\\g<h".into()),
            Span::Emph(vec![Span::Strong(vec![Span::Text("x".into())])]),
            Span::Math(r"\frac{1}{2}".into()),
            Span::Url {
                href: "https://en.wikipedia.org/wiki/Set_(mathematics)".into(),
                text: "sets [wiki]".into(),
            },
        ];
        assert_eq!(
            inline(&spans),
            r"a\*b\_c\$d\[e\]\|f\\g\<h_**x**_$\frac{1}{2}$[sets \[wiki\]](<https://en.wikipedia.org/wiki/Set_(mathematics)>)"
        );
    }
}
