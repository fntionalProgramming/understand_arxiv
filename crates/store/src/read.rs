//! Markdown → Paper: the inverse of [`crate::to_markdown`]. Reads only the format this crate
//! writes, so every rule here mirrors one in `markdown.rs`.

use std::collections::HashMap;

use arxiv::{Metadata, parse_id};
use document::{Align, Block, BlockKind, Cell, Document, Grid, Image, Rule, Span};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{
    Paper,
    markdown::{FORMAT_VERSION, NOTES_HEADING, item_prefix},
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FormatError {
    #[error("it was saved by a newer version of aRxiv (file format {0})")]
    Newer(u64),
    #[error("{0}")]
    Corrupt(String),
    /// An older format the app can rebuild from the paper's saved HTML; carries its metadata.
    #[error("it was saved in an older file format")]
    Outdated(Box<Metadata>),
}

fn corrupt(reason: impl Into<String>) -> FormatError {
    FormatError::Corrupt(reason.into())
}

pub fn from_markdown(md: &str) -> Result<Paper, FormatError> {
    let rest = md
        .strip_prefix("---\n")
        .ok_or_else(|| corrupt("missing front matter"))?;
    let (front, body) = rest
        .split_once("\n---\n")
        .ok_or_else(|| corrupt("unterminated front matter"))?;
    let meta = front_matter(front)?;

    // Everything after the last `## Notes` heading is notes, which Phase 1 doesn't read.
    let end = body
        .rfind(&format!("\n{NOTES_HEADING}\n"))
        .ok_or_else(|| corrupt("missing ## Notes section"))?;
    let body = &body[..end];
    let body = body.strip_suffix('\n').unwrap_or(body);
    let blocks = body
        .split("\n\n<!-- block: ")
        .skip(1) // the `# Title` line
        .map(block)
        .collect::<Result<_, _>>()?;
    Ok(Paper {
        meta,
        doc: Document { blocks },
    })
}

fn front_matter(front: &str) -> Result<Metadata, FormatError> {
    let mut fields = HashMap::new();
    for line in front.lines() {
        let (key, value) = line
            .split_once(": ")
            .ok_or_else(|| corrupt(format!("bad front matter line {line:?}")))?;
        let value: Value =
            serde_json::from_str(value).map_err(|e| corrupt(format!("front matter {key}: {e}")))?;
        fields.insert(key, value);
    }
    fn field<T: DeserializeOwned>(
        fields: &HashMap<&str, Value>,
        key: &str,
    ) -> Result<T, FormatError> {
        let value = fields
            .get(key)
            .ok_or_else(|| corrupt(format!("front matter is missing {key}")))?;
        serde_json::from_value(value.clone())
            .map_err(|e| corrupt(format!("front matter {key}: {e}")))
    }

    let format: u64 = field(&fields, "format_version")?;
    if format > u64::from(FORMAT_VERSION) {
        return Err(FormatError::Newer(format));
    }
    if format == 0 || format > u64::from(FORMAT_VERSION) {
        return Err(corrupt(format!("unknown format_version {format}")));
    }
    let id: String = field(&fields, "id")?;
    let raw = match field::<Option<u32>>(&fields, "version")? {
        Some(v) => format!("{id}v{v}"),
        None => id,
    };
    let meta = Metadata {
        id: parse_id(&raw).map_err(|e| corrupt(e.to_string()))?,
        title: field(&fields, "title")?,
        authors: field(&fields, "authors")?,
        abstract_text: field(&fields, "abstract")?,
        categories: field(&fields, "categories")?,
        published: field(&fields, "published")?,
        updated: field(&fields, "updated")?,
    };
    // The front matter is the same in every version; only the body changed.
    if format < u64::from(FORMAT_VERSION) {
        return Err(FormatError::Outdated(Box::new(meta)));
    }
    Ok(meta)
}

/// One `<id> <kind>[ <json>] -->\n<markdown>` part.
fn block(part: &str) -> Result<Block, FormatError> {
    let (header, content) = part
        .split_once(" -->\n")
        .ok_or_else(|| corrupt("bad block marker"))?;
    let (id, rest) = header
        .split_once(' ')
        .ok_or_else(|| corrupt(format!("block marker without kind: {header:?}")))?;
    let bad = |what: &str| corrupt(format!("block {id}: {what}"));
    let (kind, attrs) = match rest.split_once(' ') {
        Some((kind, json)) => (
            kind,
            serde_json::from_str(json).map_err(|_| bad("bad attributes"))?,
        ),
        None => (rest, Value::Null),
    };
    let text_attr = |key: &str| attrs.get(key).and_then(Value::as_str).map(str::to_string);
    let required = |key: &str| text_attr(key).ok_or_else(|| bad(&format!("missing {key}")));
    let spans = |md: &str| inline(md).map_err(|e| bad(&e));
    let after = |prefix: &str| {
        content
            .strip_prefix(prefix)
            .ok_or_else(|| bad("unexpected content"))
    };

    let kind = match kind {
        "heading" => {
            let hashes = content.bytes().take_while(|&b| b == b'#').count();
            let level = u8::try_from(hashes)
                .ok()
                .and_then(|h| h.checked_sub(1))
                .filter(|&l| l >= 1)
                .ok_or_else(|| bad("heading level"))?;
            let mut rest = content[hashes..]
                .strip_prefix(' ')
                .ok_or_else(|| bad("heading"))?;
            let number = text_attr("number");
            if let Some(n) = &number {
                rest = rest
                    .strip_prefix(n.as_str())
                    .and_then(|r| r.strip_prefix(' '))
                    .ok_or_else(|| bad("heading number"))?;
            }
            BlockKind::Heading {
                level,
                number,
                spans: spans(rest)?,
            }
        }
        "paragraph" => BlockKind::Paragraph(spans(content)?),
        "item" => {
            let depth = attrs
                .get("depth")
                .and_then(Value::as_u64)
                .and_then(|d| u8::try_from(d).ok())
                .ok_or_else(|| bad("missing depth"))?;
            let marker = required("marker")?;
            let rest = after(&format!("{} ", item_prefix(depth, &marker)))?;
            BlockKind::ListItem {
                depth,
                marker,
                spans: spans(rest)?,
            }
        }
        "figure" => {
            let sizes: Vec<(Option<u32>, Option<u32>)> =
                serde_json::from_value(attrs.get("sizes").cloned().unwrap_or_default())
                    .map_err(|_| bad("bad sizes"))?;
            let mut lines = content.split('\n');
            let mut images = Vec::new();
            for (width, height) in sizes {
                let src = lines
                    .next()
                    .and_then(|l| l.strip_prefix("![figure]("))
                    .and_then(|l| l.strip_suffix(')'))
                    .ok_or_else(|| bad("bad image line"))?;
                let src = src
                    .strip_prefix('<')
                    .and_then(|s| s.strip_suffix('>'))
                    .unwrap_or(src);
                images.push(Image {
                    src: src.to_string(),
                    width,
                    height,
                });
            }
            let caption = spans(&lines.collect::<Vec<_>>().join("\n"))?;
            BlockKind::Figure { images, caption }
        }
        "table" => {
            let mut lines = content.split('\n');
            let caption = spans(lines.next().unwrap_or_default())?;
            let meta: Vec<Vec<Vec<Value>>> =
                serde_json::from_value(attrs.get("grids").cloned().unwrap_or_default())
                    .map_err(|_| bad("bad table attributes"))?;
            let rest: Vec<&str> = lines.collect();
            let chunks: Vec<&[&str]> = rest
                .split(|l| l.is_empty())
                .filter(|c| !c.is_empty())
                .collect();
            if chunks.len() != meta.len() {
                return Err(bad("table grids don't match their attributes"));
            }
            let mut grids = Vec::new();
            for (chunk, grid_meta) in chunks.into_iter().zip(meta) {
                // Line 1 of a grid is the `|---|` separator under the first row.
                let row_lines: Vec<&str> = chunk
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != 1)
                    .map(|(_, l)| *l)
                    .collect();
                if row_lines.len() != grid_meta.len() {
                    return Err(bad("table rows don't match their attributes"));
                }
                let mut rows = Vec::new();
                for (line, row_meta) in row_lines.into_iter().zip(grid_meta) {
                    let mut pipe_cells = row(line).map_err(|e| bad(&e))?.into_iter();
                    let mut cells = Vec::new();
                    for cell_meta in row_meta {
                        let mut cell =
                            cell_from_meta(&cell_meta).ok_or_else(|| bad("bad cell attributes"))?;
                        cell.spans = pipe_cells.next().ok_or_else(|| bad("missing table cell"))?;
                        // Skip the empty cells that pad a merged cell across its columns.
                        for _ in 1..cell.colspan {
                            pipe_cells.next();
                        }
                        cells.push(cell);
                    }
                    rows.push(cells);
                }
                grids.push(Grid { rows });
            }
            BlockKind::Table { caption, grids }
        }
        "math" => BlockKind::DisplayMath {
            latex: content
                .strip_prefix("$$\n")
                .and_then(|c| c.strip_suffix("\n$$"))
                .ok_or_else(|| bad("bad display math"))?
                .to_string(),
            number: text_attr("number"),
        },
        "footnote" => {
            let mark = required("mark")?;
            let rest = after(&format!("[^{mark}]: "))?;
            BlockKind::Footnote {
                mark,
                spans: spans(rest)?,
            }
        }
        "reference" => {
            let label = required("label")?;
            let rest = after(&format!("{label} "))?;
            BlockKind::Reference {
                label,
                spans: spans(rest)?,
            }
        }
        other => return Err(bad(&format!("unknown kind {other:?}"))),
    };
    Ok(Block {
        id: id.to_string(),
        kind,
    })
}

fn cell_from_meta(meta: &Value) -> Option<Cell> {
    let number = |key: &str, default: u64| meta.get(key).map_or(Some(default), Value::as_u64);
    let rule = |key: &str| match number(key, 0)? {
        0 => Some(Rule::None),
        1 => Some(Rule::Thin),
        2 => Some(Rule::Thick),
        _ => None,
    };
    Some(Cell {
        spans: Vec::new(),
        colspan: u16::try_from(number("cs", 1)?).ok()?,
        rowspan: u16::try_from(number("rs", 1)?).ok()?,
        header: meta.get("h").and_then(Value::as_bool).unwrap_or(false),
        align: match meta.get("a").and_then(Value::as_str) {
            None => Align::Left,
            Some("c") => Align::Center,
            Some("r") => Align::Right,
            Some(_) => return None,
        },
        rule_above: rule("t")?,
        rule_below: rule("b")?,
    })
}

fn inline(md: &str) -> Result<Vec<Span>, String> {
    let mut p = Inline { s: md, pos: 0 };
    p.spans(None, false)
}

/// `| a | b |` → cells. The writer puts exactly one space on each side of every cell.
fn row(line: &str) -> Result<Vec<Vec<Span>>, String> {
    let mut p = Inline { s: line, pos: 0 };
    p.expect("|")?;
    let mut cells = Vec::new();
    while p.pos < p.s.len() {
        p.expect(" ")?;
        let mut cell = p.spans(None, true)?;
        p.expect("|")?;
        match cell.last_mut() {
            Some(Span::Text(t)) if t.ends_with(' ') => {
                t.pop();
                if t.is_empty() {
                    cell.pop();
                }
            }
            _ => return Err("table cell without trailing space".into()),
        }
        cells.push(cell);
    }
    Ok(cells)
}

/// Recursive-descent reader for the inline syntax `write_spans` produces.
struct Inline<'a> {
    s: &'a str,
    pos: usize,
}

impl Inline<'_> {
    fn rest(&self) -> &str {
        &self.s[self.pos..]
    }

    fn expect(&mut self, token: &str) -> Result<(), String> {
        if self.rest().starts_with(token) {
            self.pos += token.len();
            Ok(())
        } else {
            Err(format!("expected {token:?} at {:?}", self.rest()))
        }
    }

    /// Spans up to `close` (consumed), or the end; in a table cell, up to an unescaped `|`.
    fn spans(&mut self, close: Option<&str>, cell: bool) -> Result<Vec<Span>, String> {
        let mut out = Vec::new();
        let mut text = String::new();
        let flush = |text: &mut String, out: &mut Vec<Span>| {
            if !text.is_empty() {
                out.push(Span::Text(std::mem::take(text)));
            }
        };
        loop {
            let rest = self.rest();
            let Some(c) = rest.chars().next() else {
                if let Some(close) = close {
                    return Err(format!("unclosed {close:?}"));
                }
                break;
            };
            if close.is_some_and(|close| rest.starts_with(close)) {
                self.pos += close.map_or(0, str::len);
                break;
            }
            if cell && c == '|' {
                break;
            }
            self.pos += c.len_utf8();
            match c {
                '\\' => {
                    let escaped = self.rest().chars().next().ok_or("dangling backslash")?;
                    self.pos += escaped.len_utf8();
                    text.push(escaped);
                }
                '*' if self.rest().starts_with('*') => {
                    self.pos += 1;
                    flush(&mut text, &mut out);
                    out.push(Span::Strong(self.spans(Some("**"), cell)?));
                }
                '_' => {
                    flush(&mut text, &mut out);
                    out.push(Span::Emph(self.spans(Some("_"), cell)?));
                }
                '$' => {
                    flush(&mut text, &mut out);
                    out.push(Span::Math(self.math()?));
                }
                '[' => {
                    flush(&mut text, &mut out);
                    out.push(self.link()?);
                }
                c => text.push(c),
            }
        }
        flush(&mut text, &mut out);
        Ok(out)
    }

    /// LaTeX up to the closing `$`: one not escaped by an odd run of backslashes.
    fn math(&mut self) -> Result<String, String> {
        let start = self.pos;
        let bytes = self.s.as_bytes();
        for i in start..bytes.len() {
            if bytes[i] == b'$' {
                let backslashes = bytes[start..i]
                    .iter()
                    .rev()
                    .take_while(|&&b| b == b'\\')
                    .count();
                if backslashes % 2 == 0 {
                    self.pos = i + 1;
                    return Ok(self.s[start..i].to_string());
                }
            }
        }
        Err("unclosed $".into())
    }

    /// `[text](target)`; `cite:` and `ref:` targets are citations and cross-references.
    fn link(&mut self) -> Result<Span, String> {
        let mut text = String::new();
        loop {
            let c = self.rest().chars().next().ok_or("unclosed [")?;
            self.pos += c.len_utf8();
            match c {
                '\\' => {
                    let escaped = self.rest().chars().next().ok_or("dangling backslash")?;
                    self.pos += escaped.len_utf8();
                    text.push(escaped);
                }
                ']' => break,
                c => text.push(c),
            }
        }
        self.expect("(")?;
        let (end, skip) = if self.rest().starts_with('<') {
            self.pos += 1;
            (">)", 2)
        } else {
            (")", 1)
        };
        let len = self.rest().find(end).ok_or("unclosed link target")?;
        let target = self.rest()[..len].to_string();
        self.pos += len + skip;
        Ok(if let Some(t) = target.strip_prefix("cite:") {
            Span::Cite {
                target: t.to_string(),
                text,
            }
        } else if let Some(t) = target.strip_prefix("ref:") {
            Span::Ref {
                target: t.to_string(),
                text,
            }
        } else {
            Span::Url { href: target, text }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HAND_WRITTEN: &str = r#"---
format_version: 2
id: "math/0601001"
version: 2
title: "Codepth \"Two\""
authors: ["A. Author"]
abstract: "Short."
categories: ["math.AC"]
published: "2006-01-01T00:00:00Z"
updated: "2006-02-01T00:00:00Z"
url: "https://arxiv.org/abs/math/0601001v2"
---

# Codepth "Two"

<!-- block: S1 heading {"number":"1"} -->
## 1 Intro

<!-- block: S1.p1.1 paragraph -->
Let $x\$y$ be _very **big**_, see [1](ref:S1.E1) and [2](cite:bib.bib2) or [x](<https://a.b/(c)>).

<!-- block: S1.E1 math {"number":"(1)"} -->
$$
a \\
b
$$

<!-- block: S1.T1 table {"grids":[[[{"h":true},{"h":true,"a":"c"}],[{"cs":2,"t":1}]]]} -->
Table 1: \| pipes

| _h_ | $|x|$ |
|---|---|
| merged |  |

## Notes
- my note
"#;

    #[test]
    fn reads_a_hand_written_file() {
        let paper = from_markdown(HAND_WRITTEN).unwrap();
        assert_eq!(paper.meta.id.to_string(), "math/0601001v2");
        assert_eq!(paper.meta.title, "Codepth \"Two\"");
        let kinds: Vec<_> = paper.doc.blocks.iter().map(|b| &b.kind).collect();
        assert!(
            matches!(kinds[0], BlockKind::Heading { level: 1, number: Some(n), .. } if n == "1")
        );
        let BlockKind::Paragraph(spans) = kinds[1] else {
            panic!()
        };
        assert_eq!(spans[1], Span::Math(r"x\$y".into()));
        assert_eq!(
            spans[3],
            Span::Emph(vec![
                Span::Text("very ".into()),
                Span::Strong(vec![Span::Text("big".into())])
            ])
        );
        assert!(spans.contains(&Span::Url {
            href: "https://a.b/(c)".into(),
            text: "x".into()
        }));
        assert!(matches!(kinds[2], BlockKind::DisplayMath { latex, .. } if latex == "a \\\\\nb"));
        let BlockKind::Table { caption, grids } = kinds[3] else {
            panic!()
        };
        assert_eq!(caption, &[Span::Text("Table 1: | pipes".into())]);
        let rows = &grids[0].rows;
        assert_eq!(rows[0][1].spans, [Span::Math("|x|".into())]);
        assert!(rows[0][1].header && rows[0][1].align == Align::Center);
        // The merged cell's padding isn't a cell of its own.
        assert_eq!(rows[1].len(), 1);
        assert_eq!((rows[1][0].colspan, rows[1][0].rule_above), (2, Rule::Thin));
    }

    #[test]
    fn newer_format_is_reported() {
        let md = HAND_WRITTEN.replace("format_version: 2", "format_version: 7");
        assert_eq!(from_markdown(&md).unwrap_err(), FormatError::Newer(7));
    }

    #[test]
    fn older_format_is_reported_with_its_metadata() {
        let md = HAND_WRITTEN.replace("format_version: 2", "format_version: 1");
        let Err(FormatError::Outdated(meta)) = from_markdown(&md) else {
            panic!("a version 1 file should be reported as outdated");
        };
        assert_eq!(meta.id.to_string(), "math/0601001v2");
    }

    #[test]
    fn damage_is_reported_not_panicked() {
        for md in [
            "",
            "---\nid: \"x\"\n",
            &HAND_WRITTEN.replace("## Notes", "## Not"),
            &HAND_WRITTEN.replace("$$\na", "$\na"),
            &HAND_WRITTEN.replace("heading {", "heading{"),
            &HAND_WRITTEN.replace("**big**_", "**big_"),
        ] {
            assert!(
                matches!(from_markdown(md), Err(FormatError::Corrupt(_))),
                "{md:?}"
            );
        }
    }
}
