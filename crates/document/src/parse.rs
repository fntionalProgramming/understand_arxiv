//! LaTeXML HTML (arXiv's `/html/` pages) → [`Document`].
//!
//! Walks the `.ltx_document` element in order. Block-level LaTeXML elements become blocks; anything
//! else is descended into, so unknown wrappers never hide their content.

use std::collections::HashMap;

use scraper::{ElementRef, Html, Node, Selector, node::Element};

use crate::{Align, Block, BlockKind, Cell, Document, Grid, Image, Rule, Span};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("The page isn't a LaTeXML paper (it has no ltx_document element).")]
    NotLatexml,
}

/// Parses an arXiv HTML page. Pure: no network or disk access.
pub fn parse_html(html: &str) -> Result<Document, ParseError> {
    let page = Html::parse_document(html);
    let selector = Selector::parse(".ltx_document").expect("static selector is valid");
    let root = page
        .select(&selector)
        .next()
        .ok_or(ParseError::NotLatexml)?;
    let mut parser = Parser::default();
    parser.children(root);
    Ok(Document {
        blocks: parser.blocks,
    })
}

/// Front matter the metadata already covers, and navigation.
const SKIPPED_CLASSES: &[&str] = &[
    "ltx_title_document",
    "ltx_authors",
    "ltx_dates",
    "ltx_TOC",
    "ltx_pagination",
];

#[derive(Default)]
struct Parser {
    blocks: Vec<Block>,
    /// Per-parent counters for blocks without their own id.
    derived: HashMap<String, usize>,
    /// Footnotes found inline, emitted right after the block that marks them.
    footnotes: Vec<Block>,
    /// Nesting depth of the list being walked.
    list_depth: u8,
    /// The list item (id, marker) whose first paragraph becomes its text.
    open_item: Option<(String, String)>,
}

impl Parser {
    fn children(&mut self, el: ElementRef) {
        for child in el.children().filter_map(ElementRef::wrap) {
            self.block(child);
        }
    }

    fn block(&mut self, el: ElementRef) {
        let e = el.value();
        if matches!(e.name(), "script" | "style" | "nav")
            || SKIPPED_CLASSES.iter().any(|c| class(e, c))
        {
            return;
        }
        match e.name() {
            "h2" | "h3" | "h4" | "h5" | "h6" if class(e, "ltx_title") => self.heading(el),
            "p" if class(e, "ltx_p") => {
                let spans = finish(self.inline(el));
                if let Some((id, marker)) = self.open_item.take() {
                    let depth = self.list_depth.saturating_sub(1);
                    self.push(
                        id,
                        BlockKind::ListItem {
                            depth,
                            marker,
                            spans,
                        },
                    );
                } else if !spans.is_empty() {
                    let id = self.id_of(el);
                    self.push(id, BlockKind::Paragraph(spans));
                }
            }
            "ul" | "ol" => {
                self.list_depth += 1;
                for item in el.children().filter_map(ElementRef::wrap) {
                    if class(item.value(), "ltx_item") {
                        self.list_item(item);
                    } else {
                        self.block(item);
                    }
                }
                self.list_depth -= 1;
            }
            "li" if class(e, "ltx_bibitem") => self.reference(el),
            "table" if class(e, "ltx_equationgroup") => {
                for body in el.children().filter_map(ElementRef::wrap) {
                    self.display_math(body);
                }
            }
            "table" if class(e, "ltx_equation") => self.display_math(el),
            "figure" => self.figure(el),
            "table" if class(e, "ltx_tabular") => {
                let grid = grid(el, |cell| finish(self.inline(cell)));
                // Layout-only tabulars (rules, spacing) have no content worth a block.
                if !grid.rows.is_empty() {
                    let id = self.id_of(el);
                    let caption = Vec::new();
                    let grids = vec![grid];
                    self.push(id, BlockKind::Table { caption, grids });
                }
            }
            _ => self.children(el),
        }
    }

    /// One equation (a table, or one `tbody` of an aligned group). Each row's cells hold pieces
    /// of the LaTeX (`lhs`, `= rhs`); rows are joined with `\\` as in the source environment.
    fn display_math(&mut self, el: ElementRef) {
        let mut rows = Vec::new();
        let mut number = None;
        for row in descendants(el, "tr") {
            let cells: Vec<_> = descendants(row, "math")
                .filter_map(|m| m.value().attr("alttext"))
                .collect();
            if !cells.is_empty() {
                rows.push(cells.join(" "));
            }
            let tag = descendants(row, "span").find(|s| class(s.value(), "ltx_tag_equation"));
            number = number.or_else(|| tag.map(|t| squash(&t.text().collect::<String>())));
        }
        if !rows.is_empty() {
            let id = self.id_of(el);
            let latex = rows.join(" \\\\\n");
            self.push(id, BlockKind::DisplayMath { latex, number });
        }
    }

    fn list_item(&mut self, item: ElementRef) {
        let marker = item
            .children()
            .filter_map(ElementRef::wrap)
            .find(|c| class(c.value(), "ltx_tag"))
            .map(|tag| squash(&tag.text().collect::<String>()))
            .unwrap_or_else(|| "•".to_string());
        let id = self.id_of(item);
        let outer = self.open_item.replace((id, marker));
        self.children(item);
        // An item without any paragraph (e.g. only a nested list) still gets its block.
        if let Some((id, marker)) = self.open_item.take() {
            let depth = self.list_depth - 1;
            let spans = Vec::new();
            self.push(
                id,
                BlockKind::ListItem {
                    depth,
                    marker,
                    spans,
                },
            );
        }
        self.open_item = outer;
    }

    /// A bibliography entry: its printed label, then its blocks (authors, title, venue).
    fn reference(&mut self, el: ElementRef) {
        let mut label = String::new();
        let mut spans = Vec::new();
        for child in el.children().filter_map(ElementRef::wrap) {
            if class(child.value(), "ltx_tag") {
                label = squash(&child.text().collect::<String>());
            } else if class(child.value(), "ltx_bibblock") {
                spans.push(Span::Text(" ".into()));
                spans.extend(self.inline(child));
            }
        }
        let id = self.id_of(el);
        let spans = finish(spans);
        self.push(id, BlockKind::Reference { label, spans });
    }

    /// Leaves a `Ref` mark inline and queues the footnote's own block.
    fn footnote(&mut self, el: ElementRef, out: &mut Vec<Span>) {
        let mark = descendants(el, "sup")
            .find(|s| class(s.value(), "ltx_note_mark"))
            .map(|s| squash(&s.text().collect::<String>()))
            .unwrap_or_default();
        let mut spans = Vec::new();
        if let Some(content) =
            descendants(el, "span").find(|s| class(s.value(), "ltx_note_content"))
        {
            for node in content.children() {
                match ElementRef::wrap(node) {
                    Some(c)
                        if ["ltx_note_mark", "ltx_tag", "ltx_note_type"]
                            .iter()
                            .any(|name| class(c.value(), name)) => {}
                    Some(c) => self.inline_element(c, &mut spans),
                    None => push_node_text(node.value(), &mut spans),
                }
            }
        }
        let id = self.id_of(el);
        out.push(Span::Ref {
            target: id.clone(),
            text: mark.clone(),
        });
        let spans = finish(spans);
        self.footnotes.push(Block {
            id,
            kind: BlockKind::Footnote { mark, spans },
        });
    }

    /// A float: a table if it holds a tabular, a figure if it holds images, else walked into.
    fn figure(&mut self, el: ElementRef) {
        let caption = el
            .children()
            .filter_map(ElementRef::wrap)
            .find(|c| c.value().name() == "figcaption")
            .map(|c| finish(self.inline(c)))
            .unwrap_or_default();
        // Top-level tabulars only: a tabular inside a cell is part of that cell's text.
        let tabulars: Vec<_> = descendants(el, "table")
            .filter(|t| {
                class(t.value(), "ltx_tabular") && enclosing_table(*t).is_none_or(|o| o == el)
            })
            .collect();
        let kind = if !tabulars.is_empty() {
            let grids = tabulars
                .into_iter()
                .map(|t| grid(t, |cell| finish(self.inline(cell))))
                .filter(|g| !g.rows.is_empty())
                .collect();
            BlockKind::Table { caption, grids }
        } else {
            let images: Vec<_> = descendants(el, "img").filter_map(image).collect();
            if images.is_empty() {
                return self.children(el);
            }
            BlockKind::Figure { images, caption }
        };
        let id = self.id_of(el);
        self.push(id, kind);
    }

    fn heading(&mut self, el: ElementRef) {
        // `h2` is a section (level 1); the section element around the heading owns the id.
        let level = el.value().name()[1..].parse::<u8>().unwrap_or(2) - 1;
        let mut number = None;
        let mut spans = Vec::new();
        for node in el.children() {
            match ElementRef::wrap(node) {
                Some(child) if class(child.value(), "ltx_tag") => {
                    number =
                        Some(squash(&child.text().collect::<String>())).filter(|n| !n.is_empty());
                }
                Some(child) => self.inline_element(child, &mut spans),
                None => push_node_text(node.value(), &mut spans),
            }
        }
        let id = el
            .parent()
            .and_then(ElementRef::wrap)
            .and_then(|parent| parent.value().id().map(str::to_string))
            .unwrap_or_else(|| self.derived_id(el));
        let spans = finish(spans);
        self.push(
            id,
            BlockKind::Heading {
                level,
                number,
                spans,
            },
        );
    }

    fn inline(&mut self, el: ElementRef) -> Vec<Span> {
        let mut spans = Vec::new();
        for node in el.children() {
            match ElementRef::wrap(node) {
                Some(child) => self.inline_element(child, &mut spans),
                None => push_node_text(node.value(), &mut spans),
            }
        }
        spans
    }

    fn inline_element(&mut self, el: ElementRef, out: &mut Vec<Span>) {
        let e = el.value();
        let bold = matches!(e.name(), "b" | "strong") || class(e, "ltx_font_bold");
        let italic =
            matches!(e.name(), "em" | "i") || class(e, "ltx_emph") || class(e, "ltx_font_italic");
        match e.name() {
            // A newline in math is just a space to TeX; keeping inline math on one line keeps
            // table rows and captions one line each in the Markdown file.
            "math" => out.push(Span::Math(
                e.attr("alttext")
                    .unwrap_or_default()
                    .replace(['\n', '\r'], " "),
            )),
            "a" => out.push(link(el)),
            "br" => out.push(Span::Text(" ".into())),
            _ if class(e, "ltx_role_footnote") => self.footnote(el, out),
            // Other notes (footnote marks repeated in the author list) carry nothing new.
            _ if class(e, "ltx_note") => {}
            _ if bold && italic => out.push(Span::Strong(vec![Span::Emph(self.inline(el))])),
            _ if bold => out.push(Span::Strong(self.inline(el))),
            _ if italic => out.push(Span::Emph(self.inline(el))),
            _ => out.extend(self.inline(el)),
        }
    }

    fn push(&mut self, id: String, kind: BlockKind) {
        self.blocks.push(Block { id, kind });
        self.blocks.append(&mut self.footnotes);
    }

    fn id_of(&mut self, el: ElementRef) -> String {
        match el.value().id() {
            Some(id) => id.to_string(),
            None => self.derived_id(el),
        }
    }

    /// `<nearest ancestor id>.b<n>`: depends only on document order, so re-parsing is stable.
    fn derived_id(&mut self, el: ElementRef) -> String {
        let parent = el
            .ancestors()
            .filter_map(ElementRef::wrap)
            .find_map(|a| a.value().id())
            .unwrap_or("doc")
            .to_string();
        let n = self.derived.entry(parent.clone()).or_default();
        *n += 1;
        format!("{parent}.b{n}")
    }
}

/// Relative figure paths in arXiv pages resolve against `/html/`.
const FIGURE_BASE: &str = "https://arxiv.org/html/";

fn image(img: ElementRef) -> Option<Image> {
    let e = img.value();
    let src = e.attr("src")?;
    let dimension = |name| e.attr(name).and_then(|v: &str| v.parse().ok());
    Some(Image {
        src: if src.starts_with("https://") {
            src.to_string()
        } else {
            format!("{FIGURE_BASE}{}", src.trim_start_matches('/'))
        },
        width: dimension("width"),
        height: dimension("height"),
    })
}

/// The nearest enclosing `table` element (or the float, for a top-level tabular), so rows and
/// nested tabulars are attributed to the right table.
fn enclosing_table(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    el.ancestors()
        .filter_map(ElementRef::wrap)
        .find(|a| matches!(a.value().name(), "table" | "figure"))
}

/// A tabular's own rows (not those of a tabular nested in a cell) and their cells, with spans,
/// header flags, alignment and horizontal rules as LaTeXML marks them.
fn grid(table: ElementRef, mut cell_spans: impl FnMut(ElementRef) -> Vec<Span>) -> Grid {
    let mut rows = Vec::new();
    for tr in descendants(table, "tr").filter(|tr| enclosing_table(*tr) == Some(table)) {
        let in_head = tr
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|a| a.value().name() == "thead");
        let row: Vec<Cell> = tr
            .children()
            .filter_map(ElementRef::wrap)
            .filter(|c| matches!(c.value().name(), "td" | "th"))
            .map(|c| {
                let e = c.value();
                let span = |name| {
                    e.attr(name)
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1u16)
                        .max(1)
                };
                let rule = |thin, thick| {
                    if class(e, thick) {
                        Rule::Thick
                    } else if class(e, thin) {
                        Rule::Thin
                    } else {
                        Rule::None
                    }
                };
                Cell {
                    spans: cell_spans(c),
                    colspan: span("colspan"),
                    rowspan: span("rowspan"),
                    header: in_head || e.name() == "th" || class(e, "ltx_th"),
                    align: if class(e, "ltx_align_center") {
                        Align::Center
                    } else if class(e, "ltx_align_right") {
                        Align::Right
                    } else {
                        Align::Left
                    },
                    rule_above: rule("ltx_border_t", "ltx_border_tt"),
                    rule_below: rule("ltx_border_b", "ltx_border_bb"),
                }
            })
            .collect();
        // Rows that only draw rules or spacing carry no cells worth showing.
        if row.iter().any(|cell| !cell.spans.is_empty()) {
            rows.push(row);
        }
    }
    Grid { rows }
}

fn descendants<'a>(el: ElementRef<'a>, name: &'a str) -> impl Iterator<Item = ElementRef<'a>> {
    el.descendants()
        .filter_map(ElementRef::wrap)
        .filter(move |d| d.value().name() == name)
}

fn class(e: &Element, name: &str) -> bool {
    e.classes().any(|c| c == name)
}

fn push_node_text(node: &Node, out: &mut Vec<Span>) {
    if let Node::Text(text) = node {
        out.push(Span::Text(text.to_string()));
    }
}

/// `#bib.…` → citation, other `#…` → cross-reference, anything else → URL.
fn link(el: ElementRef) -> Span {
    let href = el.value().attr("href").unwrap_or_default();
    let text = squash(&el.text().collect::<String>());
    match href.strip_prefix('#') {
        Some(target) if target.starts_with("bib.") => Span::Cite {
            target: target.to_string(),
            text,
        },
        Some(target) => Span::Ref {
            target: target.to_string(),
            text,
        },
        None => Span::Url {
            href: href.to_string(),
            text,
        },
    }
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Canonical top-level spans: [`normalize`], then trim the ends.
fn finish(spans: Vec<Span>) -> Vec<Span> {
    let mut spans = normalize(spans);
    if let Some(Span::Text(t)) = spans.first_mut() {
        *t = t.trim_start().to_string();
    }
    if let Some(Span::Text(t)) = spans.last_mut() {
        *t = t.trim_end().to_string();
    }
    spans.retain(|s| !matches!(s, Span::Text(t) if t.is_empty()));
    spans
}

/// Collapses whitespace like HTML does, merges adjacent text, drops empty emphasis, and moves
/// spaces at the edges of emphasis outside it, so the Markdown writer never has to escape them.
fn normalize(spans: Vec<Span>) -> Vec<Span> {
    let mut out = Vec::new();
    for span in spans {
        let (wrap, inner): (fn(Vec<Span>) -> Span, _) = match span {
            Span::Text(t) => {
                push_text(&mut out, &t);
                continue;
            }
            Span::Emph(inner) => (Span::Emph, inner),
            Span::Strong(inner) => (Span::Strong, inner),
            other => {
                out.push(other);
                continue;
            }
        };
        // Emphasis directly inside the same emphasis adds nothing (and `__x__` would be
        // ambiguous in Markdown), so splice its children into the parent.
        let is_emph = matches!(wrap(Vec::new()), Span::Emph(_));
        let inner: Vec<_> = normalize(inner)
            .into_iter()
            .flat_map(|s| match s {
                Span::Emph(c) if is_emph => c,
                Span::Strong(c) if !is_emph => c,
                other => vec![other],
            })
            .collect();
        let mut inner = normalize(inner);
        let lead = take_edge_space(&mut inner, true);
        let trail = take_edge_space(&mut inner, false);
        if lead {
            push_text(&mut out, " ");
        }
        if !inner.is_empty() {
            out.push(wrap(inner));
        }
        if trail {
            push_text(&mut out, " ");
        }
    }
    out
}

fn push_text(out: &mut Vec<Span>, text: &str) {
    let mut collapsed = String::with_capacity(text.len());
    for c in text.chars() {
        let c = if c.is_whitespace() { ' ' } else { c };
        if !(c == ' ' && collapsed.ends_with(' ')) {
            collapsed.push(c);
        }
    }
    match out.last_mut() {
        Some(Span::Text(prev)) => {
            let rest = if prev.ends_with(' ') {
                collapsed.trim_start_matches(' ')
            } else {
                &collapsed
            };
            prev.push_str(rest);
        }
        _ if !collapsed.is_empty() => out.push(Span::Text(collapsed)),
        _ => {}
    }
}

/// Removes one leading (or trailing) space from the edge `Text` span; true if there was one.
fn take_edge_space(spans: &mut Vec<Span>, leading: bool) -> bool {
    let index = if leading {
        0
    } else {
        spans.len().wrapping_sub(1)
    };
    let Some(Span::Text(t)) = spans.get_mut(index) else {
        return false;
    };
    let had = if leading {
        t.starts_with(' ')
    } else {
        t.ends_with(' ')
    };
    if had {
        if leading {
            t.remove(0);
        } else {
            t.pop();
        }
        if t.is_empty() {
            spans.remove(index);
        }
    }
    had
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Span {
        Span::Text(s.into())
    }

    #[test]
    fn normalize_merges_and_hoists_spaces() {
        let spans = finish(vec![
            text("  a\n  b "),
            Span::Emph(vec![text(" c ")]),
            text(" d"),
            Span::Strong(vec![text(" ")]),
            text("e"),
        ]);
        assert_eq!(
            spans,
            [text("a b "), Span::Emph(vec![text("c")]), text(" d e")]
        );
    }

    #[test]
    fn nested_same_emphasis_is_flattened() {
        let spans = finish(vec![Span::Emph(vec![
            text("a "),
            Span::Emph(vec![text("b")]),
            Span::Strong(vec![Span::Strong(vec![text("c")])]),
        ])]);
        assert_eq!(
            spans,
            [Span::Emph(vec![text("a b"), Span::Strong(vec![text("c")])])]
        );
    }

    #[test]
    fn rejects_non_latexml_pages() {
        assert_eq!(
            parse_html("<html><body>hi</body></html>"),
            Err(ParseError::NotLatexml)
        );
    }

    #[test]
    fn derives_ids_for_blocks_without_one() {
        let html = r#"<article class="ltx_document"><section id="S1">
            <h2 class="ltx_title">Intro</h2><p class="ltx_p">one</p><p class="ltx_p">two</p>
            </section></article>"#;
        let ids: Vec<_> = parse_html(html)
            .unwrap()
            .blocks
            .into_iter()
            .map(|b| b.id)
            .collect();
        assert_eq!(ids, ["S1", "S1.b1", "S1.b2"]);
    }
}
