//! The paper as a centered, scrolling reading column. Depends only on the IR.
//!
//! [`prepare`] turns the paper into display items once per open, off the UI thread; rendering
//! only lays out the blocks near the viewport (gpui's virtualized `list`).

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

use document::{Anchor, Annotation, BlockKind, Color, Length, Mark, Position, Span};
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, DispatchPhase, Div, Entity, FocusHandle,
    Focusable, FontStyle, FontWeight, HighlightStyle, Hitbox, HitboxBehavior, Hsla, Image,
    ImageFormat, ImageSource, KeyBinding, KeyDownEvent, KeyUpEvent, ListAlignment, ListOffset,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PinchEvent,
    Pixels, Point, RenderImage, ScrollEvent, SharedString, StyledImage, Subscription, TextStyle,
    UnderlineStyle, Window, actions, canvas, deferred, div, img, list, prelude::*, px, relative,
};
use project::{
    Mode, Object, ProjectDoc, Target, ViewState, Work,
    viewport::{self, Axis, Zoom, clamp_scale},
};
use store::Paper;
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    ask::{self, Asks},
    canvas_items::Tool,
    canvas_view::{self, Board},
    citations::{Citation, Citations, Cites, Hit, Marker, Seen, Spot, link_node},
    composer::{Composer, TextEnd, text_end},
    contents::{self, Section},
    jump::{Jumps, Step, flash_overlay},
    scaled_text::{ScaledText, Styles},
    text_field::{FieldEvent, TextField},
    theme::Theme,
};

pub const COLUMN_WIDTH: f32 = 680.;
/// The space under each block.
pub const ROW_GAP: f32 = 14.;
#[cfg(not(target_family = "wasm"))]
pub const MONO_FONT: &str = "Menlo";
/// The browser has no system fonts; the web build bundles Lilex (see `main.rs`).
#[cfg(target_family = "wasm")]
const MONO_FONT: &str = "Lilex";

/// Text with its inline styling, ready for a `StyledText`.
pub struct Rich {
    text: SharedString,
    pub(crate) styles: Styles,
    /// Where this text starts in its block's plain text (chars), so a point in it maps to an
    /// anchor; `None` for text that can't be selected (table cells).
    start: Option<usize>,
    /// The citation markers in this text.
    pub(crate) cites: Vec<Marker>,
}

impl Rich {
    /// Finds the citation markers inside this text, which starts at char `at` of the text the
    /// spots are counted in. A marker with no reference in the paper loses its underline.
    fn attach(&mut self, at: usize, spots: &[Spot]) {
        let len = self.text.chars().count();
        let byte = |chars: usize| {
            self.text
                .char_indices()
                .nth(chars)
                .map_or(self.text.len(), |(b, _)| b)
        };
        let mut found = Vec::new();
        for spot in spots {
            let (from, to) = (spot.range.start.max(at), spot.range.end.min(at + len));
            if from < to {
                found.push((byte(from - at)..byte(to - at), spot));
            }
        }
        for (bytes, spot) in found {
            match spot.cite {
                Some(cite) => self.cites.push(Marker {
                    bytes,
                    cite,
                    first: spot.range.start >= at,
                    open_end: spot.range.end > at + len,
                    name: spot.name.clone(),
                }),
                None => {
                    for (range, style) in &mut self.styles {
                        if range.start < bytes.end && bytes.start < range.end {
                            style.underline = None;
                        }
                    }
                }
            }
        }
    }
}

/// One image of a figure, known by its arXiv URL (also its cache key).
pub struct Figure {
    pub src: String,
    width: Option<u32>,
    height: Option<u32>,
}

/// Figure images by URL. gpui decodes them off the UI thread when first drawn.
pub type Images = HashMap<String, Arc<Image>>;

/// A rendered formula and its size in px (1 Typst point = 1 px at zoom 1).
#[derive(Clone)]
pub struct Formula {
    pub image: Arc<Image>,
    pub width: f32,
    pub height: f32,
    /// From the top to the baseline.
    pub baseline: f32,
    /// The text size it was rendered for; drawing scales from it to the current size.
    pub size: f32,
}

/// Rendered formulas by [`formula_key`]. Formulas not in here show as LaTeX text.
pub type Formulas = HashMap<String, Formula>;

/// Each formula's picture that was drawn last. A new one isn't drawn until it's decoded.
type Pictures = Rc<RefCell<HashMap<String, Arc<RenderImage>>>>;

/// `size` is the unzoomed text size the formula sits in: each size gets its own sharp picture.
fn formula_key(latex: &str, display: bool, size: f32) -> String {
    let kind = if display { "display" } else { "inline" };
    format!("{kind}:{size}:{latex}")
}

/// A formula to render: its LaTeX, whether it's a display equation, and the unzoomed text size
/// it sits in.
#[derive(Debug, Clone, PartialEq)]
pub struct FormulaRef {
    pub latex: String,
    pub display: bool,
    pub size: f32,
}

impl FormulaRef {
    pub fn key(&self) -> String {
        formula_key(&self.latex, self.display, self.size)
    }
}

/// Every formula once: display equations first, then inline ones (in headings, paragraphs,
/// lists, captions, table cells and notes) in reading order.
pub fn formulas(items: &[Item]) -> Vec<FormulaRef> {
    let display = items.iter().filter_map(|item| match item {
        Item::Math { latex, .. } => Some(FormulaRef {
            latex: latex.to_string(),
            display: true,
            size: BODY.size,
        }),
        _ => None,
    });
    let inline = items.iter().flat_map(bodies).flat_map(|body| match body {
        Body::Text { .. } => Vec::new(),
        Body::Flow { ty, pieces } => pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Math { latex, .. } => Some(FormulaRef {
                    latex: latex.to_string(),
                    display: false,
                    size: ty.size,
                }),
                Piece::Word(_) => None,
            })
            .collect(),
    });
    let mut out: Vec<FormulaRef> = Vec::new();
    for formula in display.chain(inline) {
        if !out.contains(&formula) {
            out.push(formula);
        }
    }
    out
}

/// The texts of an item that can hold inline math.
fn bodies(item: &Item) -> Vec<&Body> {
    match item {
        Item::Heading { body, .. }
        | Item::Paragraph(body)
        | Item::Bullet { body, .. }
        | Item::Note { body, .. } => vec![body],
        Item::Figure { caption, .. } => vec![caption],
        Item::Table { caption, grids } => std::iter::once(caption)
            .chain(grids.iter().flat_map(|g| g.cells.iter().map(|c| &c.body)))
            .collect(),
        Item::Title { .. } | Item::Math { .. } => Vec::new(),
    }
}

/// A text size and its line height (relative), before zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Type {
    size: f32,
    line_height: f32,
}

/// Paragraphs and lists.
const BODY: Type = Type {
    size: 15.,
    line_height: 1.55,
};
/// Captions, table cells and notes.
const SMALL: Type = Type { size: 13., ..BODY };

fn heading_type(level: u8) -> Type {
    let size = match level {
        1 => 21.,
        2 => 18.,
        _ => 16.,
    };
    Type {
        size,
        line_height: 1.3,
    }
}

/// A text that can hold inline math: a heading, paragraph, list item, caption, table cell or note.
pub enum Body {
    /// No math: one styled text, laid out by gpui's text system.
    Text { ty: Type, rich: Rich },
    /// Has inline math: words and formulas as pieces that wrap like a line of text (gpui text
    /// can't hold images).
    Flow { ty: Type, pieces: Vec<Piece> },
}

pub enum Piece {
    /// One word with its trailing space, styled.
    Word(Rich),
    /// An inline formula's LaTeX (and where it starts in the block's plain text); drawn rendered
    /// once ready, else as LaTeX text.
    Math {
        latex: SharedString,
        start: Option<usize>,
    },
}

/// [`body`] with the citation markers found in it.
fn linked(spans: &[Span], ty: Type, spots: &[Spot]) -> Body {
    let mut body = body(spans, ty);
    match &mut body {
        Body::Text { rich, .. } => rich.attach(0, spots),
        Body::Flow { pieces, .. } => {
            for piece in pieces {
                if let Piece::Word(rich) = piece {
                    rich.attach(rich.start.unwrap_or(0), spots);
                }
            }
        }
    }
    body
}

fn body(spans: &[Span], ty: Type) -> Body {
    if !has_math(spans) {
        let rich = rich(spans);
        return Body::Text { ty, rich };
    }
    let mut pieces = Vec::new();
    collect_pieces(spans, HighlightStyle::default(), &mut 0, &mut pieces);
    Body::Flow { ty, pieces }
}

/// Text that isn't part of its block's plain text (table cells), so it can't be selected.
fn unselectable(mut body: Body) -> Body {
    match &mut body {
        Body::Text { rich, .. } => rich.start = None,
        Body::Flow { pieces, .. } => {
            for piece in pieces {
                match piece {
                    Piece::Word(rich) => rich.start = None,
                    Piece::Math { start, .. } => *start = None,
                }
            }
        }
    }
    body
}

fn has_math(spans: &[Span]) -> bool {
    spans.iter().any(|span| match span {
        Span::Math(_) => true,
        Span::Emph(inner) | Span::Strong(inner) => has_math(inner),
        _ => false,
    })
}

fn collect_pieces(spans: &[Span], style: HighlightStyle, at: &mut usize, out: &mut Vec<Piece>) {
    let words = |text: &str, style: HighlightStyle, at: &mut usize, out: &mut Vec<Piece>| {
        // `split_inclusive` keeps each word's trailing space with it; a leading space becomes
        // its own piece, so spacing around formulas survives.
        for word in text.split_inclusive(' ') {
            let styles = if style == HighlightStyle::default() {
                Vec::new()
            } else {
                vec![(0..word.len(), style)]
            };
            out.push(Piece::Word(Rich {
                text: word.to_string().into(),
                styles,
                start: Some(*at),
                cites: Vec::new(),
            }));
            *at += word.chars().count();
        }
    };
    for span in spans {
        match span {
            Span::Text(t) => words(t, style, at, out),
            Span::Math(latex) => {
                out.push(Piece::Math {
                    latex: latex.clone().into(),
                    start: Some(*at),
                });
                *at += latex.chars().count();
            }
            Span::Cite { text, .. } | Span::Ref { text, .. } | Span::Url { text, .. } => {
                words(text, link_style(style), at, out)
            }
            Span::Emph(inner) => {
                let italic = HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..style
                };
                collect_pieces(inner, italic, at, out)
            }
            Span::Strong(inner) => {
                let bold = HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..style
                };
                collect_pieces(inner, bold, at, out)
            }
        }
    }
}

fn link_style(style: HighlightStyle) -> HighlightStyle {
    HighlightStyle {
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            ..Default::default()
        }),
        ..style
    }
}

/// One tabular laid out for gpui's grid: every cell with its row, column and spans.
pub struct TableGrid {
    /// Unique per table on the page, for the grid's sideways scroll state.
    key: SharedString,
    columns: u16,
    pub(crate) cells: Vec<TableCell>,
}

pub struct TableCell {
    pub(crate) body: Body,
    row: u16,
    col: u16,
    colspan: u16,
    rowspan: u16,
    header: bool,
    align: document::Align,
    rule_above: document::Rule,
    rule_below: document::Rule,
}

/// Where each cell goes, in reading order: the first free slot in its row after the cells to its
/// left, skipping slots taken by merged cells from rows above. Also returns the column count.
fn place(rows: &[Vec<document::Cell>]) -> (u16, Vec<(u16, u16)>) {
    let mut taken: Vec<Vec<bool>> = Vec::new();
    let mut slots = Vec::new();
    let mut columns = 0;
    for (r, row) in rows.iter().enumerate() {
        let mut c = 0;
        for cell in row {
            while taken
                .get(r)
                .and_then(|t| t.get(c))
                .copied()
                .unwrap_or(false)
            {
                c += 1;
            }
            slots.push((r as u16, c as u16));
            for rr in r..r + usize::from(cell.rowspan) {
                if taken.len() <= rr {
                    taken.resize(rr + 1, Vec::new());
                }
                let cols = &mut taken[rr];
                if cols.len() < c + usize::from(cell.colspan) {
                    cols.resize(c + usize::from(cell.colspan), false);
                }
                cols[c..c + usize::from(cell.colspan)].fill(true);
            }
            c += usize::from(cell.colspan);
            columns = columns.max(c);
        }
    }
    (columns as u16, slots)
}

/// `spots` gives the citation markers of the cell at an index in this grid.
fn table_grid<'a>(
    key: String,
    grid: &document::Grid,
    spots: impl Fn(usize) -> &'a [Spot],
) -> TableGrid {
    let (columns, slots) = place(&grid.rows);
    let cells = grid
        .rows
        .iter()
        .flatten()
        .zip(slots)
        .enumerate()
        .map(|(i, (cell, (row, col)))| TableCell {
            body: unselectable(linked(&cell.spans, SMALL, spots(i))),
            row,
            col,
            colspan: cell.colspan,
            rowspan: cell.rowspan,
            header: cell.header,
            align: cell.align,
            rule_above: cell.rule_above,
            rule_below: cell.rule_below,
        })
        .collect();
    TableGrid {
        key: key.into(),
        columns,
        cells,
    }
}

pub enum Item {
    Title {
        title: SharedString,
        authors: SharedString,
    },
    Heading {
        level: u8,
        number: Option<SharedString>,
        body: Body,
    },
    Paragraph(Body),
    Bullet {
        depth: u8,
        marker: SharedString,
        body: Body,
    },
    Figure {
        images: Vec<Figure>,
        caption: Body,
    },
    Table {
        caption: Body,
        grids: Vec<TableGrid>,
    },
    Math {
        latex: SharedString,
        number: Option<SharedString>,
    },
    Note {
        label: SharedString,
        body: Body,
    },
}

#[cfg(test)]
pub fn prepare(paper: &Paper) -> Vec<Item> {
    prepare_with(paper, &crate::citations::resolve(&paper.doc))
}

/// One display item per block, plus the title. Call it off the UI thread.
pub fn prepare_with(paper: &Paper, cites: &Citations) -> Vec<Item> {
    let mut items = vec![Item::Title {
        title: paper.meta.title.clone().into(),
        authors: paper.meta.authors.join(", ").into(),
    }];
    items.extend(paper.doc.blocks.iter().enumerate().map(|(b, block)| {
        let spots = cites.spots(b, None);
        match &block.kind {
            BlockKind::Heading {
                level,
                number,
                spans,
            } => {
                // The number is drawn apart from the text, so the text is exactly the block's
                // plain text and selections in it map to anchors directly.
                Item::Heading {
                    level: *level,
                    number: number.clone().map(Into::into),
                    body: linked(spans, heading_type(*level), spots),
                }
            }
            BlockKind::Paragraph(spans) => Item::Paragraph(linked(spans, BODY, spots)),
            BlockKind::ListItem {
                depth,
                marker,
                spans,
            } => Item::Bullet {
                depth: *depth,
                marker: marker.clone().into(),
                body: linked(spans, BODY, spots),
            },
            BlockKind::Figure { images, caption } => Item::Figure {
                images: images
                    .iter()
                    .map(|image| Figure {
                        src: image.src.clone(),
                        width: image.width,
                        height: image.height,
                    })
                    .collect(),
                caption: linked(caption, SMALL, spots),
            },
            BlockKind::Table { caption, grids } => {
                // A cell's link index counts across all of the table's grids.
                let mut first = 0;
                let grids = grids
                    .iter()
                    .enumerate()
                    .map(|(i, g)| {
                        let before = first;
                        first += g.rows.iter().map(Vec::len).sum::<usize>();
                        table_grid(format!("{}#{i}", block.id), g, |c| {
                            cites.spots(b, Some(before + c))
                        })
                    })
                    .collect();
                Item::Table {
                    caption: linked(caption, SMALL, spots),
                    grids,
                }
            }
            BlockKind::DisplayMath { latex, number } => Item::Math {
                latex: latex.clone().into(),
                number: number.clone().map(Into::into),
            },
            BlockKind::Footnote { mark, spans } => Item::Note {
                label: mark.clone().into(),
                body: linked(spans, SMALL, spots),
            },
            BlockKind::Reference { label, spans } => Item::Note {
                label: label.clone().into(),
                body: linked(spans, SMALL, spots),
            },
        }
    }));
    items
}

fn rich(spans: &[Span]) -> Rich {
    let mut out = Rich {
        text: SharedString::default(),
        styles: Vec::new(),
        start: Some(0),
        cites: Vec::new(),
    };
    let mut text = String::new();
    flatten(spans, HighlightStyle::default(), &mut text, &mut out);
    out.text = text.into();
    out
}

/// Appends each leaf's text with the style of its enclosing spans: non-overlapping ranges.
fn flatten(spans: &[Span], style: HighlightStyle, text: &mut String, out: &mut Rich) {
    let link = link_style(style);
    for span in spans {
        let (leaf, leaf_style) = match span {
            Span::Text(t) | Span::Math(t) => (t.as_str(), style),
            Span::Cite { text: t, .. } | Span::Ref { text: t, .. } | Span::Url { text: t, .. } => {
                (t.as_str(), link)
            }
            Span::Emph(inner) => {
                let italic = HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..style
                };
                flatten(inner, italic, text, out);
                continue;
            }
            Span::Strong(inner) => {
                let bold = HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..style
                };
                flatten(inner, bold, text, out);
                continue;
            }
        };
        let range = text.len()..text.len() + leaf.len();
        text.push_str(leaf);
        if leaf_style != HighlightStyle::default() {
            out.styles.push((range, leaf_style));
        }
    }
}

/// Wraps cached figure bytes for gpui, telling the format from the bytes themselves (falling
/// back to the URL's extension). `None` for a format gpui can't draw.
pub fn figure_image(src: &str, bytes: Vec<u8>) -> Option<Arc<Image>> {
    let start = bytes.trim_ascii_start();
    let format = if bytes.starts_with(b"\x89PNG") {
        ImageFormat::Png
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        ImageFormat::Jpeg
    } else if bytes.starts_with(b"GIF8") {
        ImageFormat::Gif
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(&b"WEBP"[..]) {
        ImageFormat::Webp
    } else if start.starts_with(b"<svg") || start.starts_with(b"<?xml") {
        ImageFormat::Svg
    } else {
        match src.rsplit('.').next()?.to_ascii_lowercase().as_str() {
            "png" => ImageFormat::Png,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "gif" => ImageFormat::Gif,
            "webp" => ImageFormat::Webp,
            "svg" => ImageFormat::Svg,
            _ => return None,
        }
    };
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

/// Each figure URL once, in reading order.
pub fn figure_srcs(items: &[Item]) -> Vec<String> {
    let mut srcs: Vec<String> = Vec::new();
    for figure in figures(items) {
        if !srcs.contains(&figure.src) {
            srcs.push(figure.src.clone());
        }
    }
    srcs
}

fn figures(items: &[Item]) -> impl Iterator<Item = &Figure> {
    items.iter().flat_map(|item| match item {
        Item::Figure { images, .. } => images.as_slice(),
        _ => &[],
    })
}

/// Keyboard scrolling, in the units the keys mean.
#[derive(Debug, Clone, Copy)]
pub enum Scroll {
    Line(f32),
    Page(f32),
    Top,
    Bottom,
}

actions!(
    paper,
    [
        CopySelection,
        ClearSelection,
        Highlight,
        Underline,
        HighlighterTool,
        UnderlinerTool,
        Color1,
        Color2,
        Color3,
        Color4,
        Color5,
        DeleteAnnotation,
        Undo,
        Redo,
        ToggleMarks,
        AddNote,
        ArrowTool,
        AskClaude,
        ToggleNotes,
        ToggleShortcuts,
        ToggleMode,
        FitAll,
        FitSelection
    ]
);

/// The shortcut sheet (⌘/), in the order a reader meets them.
const SHORTCUTS: &[(&str, &str)] = &[
    (
        "Drag, double-click, triple-click",
        "Select text, a word, a paragraph",
    ),
    ("⌘C", "Copy the selection"),
    ("⌃⌘H or H", "Highlight the selection"),
    ("⌃⌘U or U", "Underline the selection"),
    ("Middle-button drag", "Highlight straight away"),
    ("⌥1 / ⌥2", "Highlighter / underliner on or off"),
    ("⌃⌘1 … ⌃⌘5", "Yellow, green, blue, pink, purple"),
    (
        "⌃⌘N, N, or A (but not on the canvas)",
        "Write a note on the selection or mark",
    ),
    ("C", "Ask Claude about the selection or highlight"),
    ("Return or ⌘↩ / Esc", "Finish the note / undo its changes"),
    ("⌫", "Unhighlight the selected text or mark"),
    ("⌘Z / ⇧⌘Z", "Undo / redo"),
    ("Tab", "Switch between the paper and the canvas"),
    ("⇧⌘N", "Show or hide notes"),
    ("⌃⇧H", "Show or hide all marks"),
    ("⌘\\", "Show or hide contents"),
    ("⌘[", "Back to the text, then Home"),
    ("Space / ⇧Space", "Page down / up"),
    ("Space-drag or middle-button drag", "Move the canvas"),
    (
        "Double-click, then Esc",
        "Edit a text on the canvas, then stop",
    ),
    ("A on the canvas", "Draw an arrow"),
    ("⇧1 / ⇧2", "Show all of the canvas / what's selected on it"),
    ("Esc", "Stop the tool, then clear the selection"),
];

/// The paper's own keys; they apply while the paper has focus ("PaperView" context), so they
/// never fight the link field. Chosen from the readers people already use: Preview (⌃⌘H, ⌃⌘U),
/// Hypothesis (single keys on a selection, ⌃⇧H), Zotero (⌥1/⌥2 tools).
pub fn bind_keys(cx: &mut App) {
    let (paper, canvas) = (Some("PaperView"), Some("Canvas"));
    // The text of an item on the canvas.
    let item = Some("CanvasText");
    let switch = Some("(Reader || PaperView) && !TextField && !Composer && !Terminal");
    cx.bind_keys([
        KeyBinding::new("cmd-c", CopySelection, paper),
        KeyBinding::new("escape", ClearSelection, paper),
        KeyBinding::new("ctrl-cmd-h", Highlight, paper),
        KeyBinding::new("h", Highlight, paper),
        KeyBinding::new("ctrl-cmd-u", Underline, paper),
        KeyBinding::new("u", Underline, paper),
        KeyBinding::new("alt-1", HighlighterTool, paper),
        KeyBinding::new("alt-2", UnderlinerTool, paper),
        KeyBinding::new("ctrl-cmd-1", Color1, paper),
        KeyBinding::new("ctrl-cmd-2", Color2, paper),
        KeyBinding::new("ctrl-cmd-3", Color3, paper),
        KeyBinding::new("ctrl-cmd-4", Color4, paper),
        KeyBinding::new("ctrl-cmd-5", Color5, paper),
        KeyBinding::new("backspace", DeleteAnnotation, paper),
        KeyBinding::new("delete", DeleteAnnotation, paper),
        KeyBinding::new("cmd-z", Undo, paper),
        KeyBinding::new("shift-cmd-z", Redo, paper),
        KeyBinding::new("cmd-z", Undo, item),
        KeyBinding::new("shift-cmd-z", Redo, item),
        KeyBinding::new("ctrl-shift-h", ToggleMarks, paper),
        KeyBinding::new("ctrl-cmd-n", AddNote, paper),
        KeyBinding::new("n", AddNote, paper),
        KeyBinding::new("a", AddNote, paper),
        KeyBinding::new("c", AskClaude, paper),
        KeyBinding::new("shift-cmd-n", ToggleNotes, paper),
        KeyBinding::new("cmd-/", ToggleShortcuts, paper),
        // Wherever the keyboard is in a project, except where Tab has its normal meaning.
        KeyBinding::new("tab", ToggleMode, switch),
        // The Mac and the browser send ⇧1 and ⇧2 as what they type, which depends on the layout.
        KeyBinding::new("!", FitAll, canvas),
        // Later bindings win, so here it doesn't add a note.
        KeyBinding::new("a", ArrowTool, canvas),
        KeyBinding::new("shift-1", FitAll, canvas),
        KeyBinding::new("@", FitSelection, canvas),
        KeyBinding::new("\"", FitSelection, canvas),
        KeyBinding::new("shift-2", FitSelection, canvas),
    ]);
}

/// A mark colour: semi-transparent, so text reads through it in light and dark mode.
pub(crate) fn color_hsla(color: Color) -> gpui::Hsla {
    let rgb = match color {
        Color::Yellow => 0xffd60a,
        Color::Green => 0x34c759,
        Color::Blue => 0x0a84ff,
        Color::Pink => 0xff375f,
        Color::Purple => 0xbf5af2,
    };
    gpui::rgb(rgb).into()
}

fn mark_style(annotation: &Annotation, selected: bool) -> HighlightStyle {
    let color = color_hsla(annotation.color);
    match annotation.mark {
        Mark::Highlight => HighlightStyle {
            background_color: Some(color.opacity(if selected { 0.6 } else { 0.35 })),
            ..Default::default()
        },
        Mark::Underline => HighlightStyle {
            underline: Some(UnderlineStyle {
                thickness: px(if selected { 3. } else { 2. }),
                color: Some(color),
                wavy: false,
            }),
            background_color: selected.then(|| color.opacity(0.2)),
            ..Default::default()
        },
    }
}

/// Each block's id and plain text (index = block = list item - 1): what selections, copies and
/// annotations address.
pub fn block_texts(paper: &Paper) -> Vec<(String, String)> {
    paper
        .doc
        .blocks
        .iter()
        .map(|b| (b.id.clone(), b.plain_text()))
        .collect()
}

/// The word (letters and digits) around a char offset, like a double-click in any text.
fn word_bounds(text: &str, at: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let is_word = |i: usize| chars.get(i).is_some_and(|c| c.is_alphanumeric());
    if !is_word(at) {
        return None;
    }
    let start = (0..at)
        .rev()
        .take_while(|&i| is_word(i))
        .last()
        .unwrap_or(at);
    let end = (at..chars.len()).take_while(|&i| is_word(i)).last()? + 1;
    Some((start, end))
}

/// The sentence around a char offset, or the last one if it's at the end, without the space
/// around it. Some abbreviations before a capital letter (as in "et al. Deep") end one too early.
fn sentence_bounds(text: &str, at: usize) -> Option<(usize, usize)> {
    let mut end = 0;
    let sentences = text.split_sentence_bounds().map(|sentence| {
        let start = end;
        end += sentence.chars().count();
        (start, end, sentence)
    });
    let (start, end, sentence) = sentences.take_while(|s| s.0 <= at).last()?;
    let spaces =
        |chars: &mut dyn Iterator<Item = char>| chars.take_while(|c| c.is_whitespace()).count();
    let start = start + spaces(&mut sentence.chars());
    let end = end - spaces(&mut sentence.chars().rev());
    (start < end).then_some((start, end))
}

const NOTES_WIDTH: f32 = 280.;

pub struct PaperView {
    focus: FocusHandle,
    /// Block plain texts, for word/paragraph selection and copying.
    texts: Arc<Vec<String>>,
    /// Updated by text on hover; read on press, drag and release.
    pointer: Pointer,
    /// Where the current drag started, while a mouse button is held over the paper.
    drag_from: Option<Position>,
    /// The selected text, as two positions in either order.
    pub(crate) selection: Option<(Position, Position)>,
    /// Which mouse button started the current drag (a middle-button drag highlights).
    drag_button: Option<MouseButton>,
    /// Block ids in reading order, to anchor annotations; and back.
    ids: Arc<Vec<String>>,
    index: HashMap<String, usize>,
    /// The project's highlights and underlines, changed only through its commands.
    pub(crate) doc: Entity<ProjectDoc>,
    _doc_changed: Subscription,
    /// The annotation clicked last (recoloured by ⌃⌘1–5, deleted by ⌫).
    pub(crate) selected: Option<u64>,
    /// The colour for the next mark; the last one used is kept.
    pub(crate) color: Color,
    /// While a tool is on, every selection is marked straight away (⌥1, ⌥2).
    tool: Option<Mark>,
    /// ⌃⇧H hides every mark to read the plain paper.
    pub(crate) show_marks: bool,
    /// The Notes panel (⇧⌘N): every mark in reading order, with its note.
    notes_open: bool,
    /// The mark whose note is being written, in the panel's note field.
    editing: Option<u64>,
    /// That note as it was, for Esc.
    note_before: Option<String>,
    note_field: Option<(Entity<TextField>, Subscription)>,
    /// The shortcut sheet over the paper (⌘/).
    shortcuts_open: bool,
    items: Arc<Vec<Item>>,
    /// The zoom, and where the view is across the column. Both spaces start in the middle.
    pub(crate) across: Axis,
    /// Figures loaded from the cache; the rest show placeholders until downloaded.
    images: Arc<Images>,
    pub(crate) formulas: Arc<Formulas>,
    pictures: Pictures,
    pub(crate) list: ListState,
    /// The item that the reading view was left at, and how much of it was above the view: while
    /// the canvas is open, and until the list has measured that item.
    pub(crate) restore: Option<(usize, f32)>,
    contents: Vec<Section>,
    contents_open: bool,
    pub(crate) cites: Cites,
    pub(crate) jumps: Jumps,
    pub(crate) asks: Asks,
    pub(crate) board: Board,
}

impl PaperView {
    pub fn new(items: Arc<Vec<Item>>, images: Images, cx: &mut Context<Self>) -> Self {
        let list = ListState::new(items.len(), ListAlignment::Top, px(1000.));
        let doc = cx.new(|_| ProjectDoc::new(Work::default()));
        Self {
            _doc_changed: cx.observe(&doc, |this, _, cx| this.update_asks(cx)),
            doc,
            focus: cx.focus_handle(),
            texts: Arc::default(),
            pointer: Pointer::default(),
            drag_from: None,
            selection: None,
            drag_button: None,
            ids: Arc::default(),
            index: HashMap::new(),
            selected: None,
            color: Color::default(),
            tool: None,
            show_marks: true,
            notes_open: false,
            editing: None,
            note_before: None,
            note_field: None,
            shortcuts_open: false,
            items,
            across: Axis {
                offset: 0.,
                scale: 1.,
            },
            images: Arc::new(images),
            formulas: Arc::default(),
            pictures: Pictures::default(),
            list,
            restore: None,
            contents: Vec::new(),
            contents_open: false,
            cites: Cites::default(),
            jumps: Jumps::default(),
            asks: Asks::default(),
            board: Board::default(),
        }
    }

    /// The project whose marks are shown and changed. Goes after
    /// [`with_texts`](Self::with_texts).
    pub fn with_doc(mut self, doc: Entity<ProjectDoc>, cx: &mut Context<Self>) -> Self {
        self._doc_changed = cx.observe(&doc, |this, _, cx| this.update_asks(cx));
        self.doc = doc;
        self.update_asks(cx);
        self
    }

    /// Shows the paper as it was left. Goes after [`with_texts`](Self::with_texts).
    pub fn with_view(mut self, view: &ViewState) -> Self {
        self.across = Axis {
            offset: view.across,
            scale: clamp_scale(view.zoom),
        };
        self.contents_open = view.contents_open;
        self.notes_open = view.notes_open;
        let block = view.block.as_ref().and_then(|id| self.index.get(id));
        // The title is the first item, before the blocks.
        let item = block.map_or(0, |block| block + 1);
        self.list.scroll_to(ListOffset {
            item_ix: item,
            offset_in_item: px(0.),
        });
        let place = (item, view.offset.clamp(0., 1.));
        self.restore = Some(place);
        if view.mode == Mode::Canvas {
            self.board.reopen(view.camera, place, self.across.scale);
        }
        self
    }

    /// The item at the top of the reading view, and how much of it is above the view.
    pub(crate) fn place(&self) -> (usize, f32) {
        self.restore.unwrap_or_else(|| {
            let top = self.list.logical_scroll_top();
            let row = self.list.bounds_for_item(top.item_ix);
            let height = row.map_or(px(0.), |row| row.size.height);
            let offset = if height > px(0.) {
                (top.offset_in_item / height).clamp(0., 1.)
            } else {
                0.
            };
            (top.item_ix, offset)
        })
    }

    /// How the paper looks now, for `view.json`. The caller knows about the bottom panel.
    pub fn view_state(&self) -> ViewState {
        let (item, offset) = self.place();
        ViewState {
            zoom: self.across.scale,
            across: self.across.offset,
            block: item.checked_sub(1).and_then(|b| self.ids.get(b).cloned()),
            offset,
            contents_open: self.contents_open,
            notes_open: self.notes_open,
            mode: self.board.mode,
            camera: self.board.camera(),
            ..ViewState::default()
        }
    }

    /// Finishes [`with_view`](Self::with_view) once a frame has measured the block it scrolled to.
    fn restore_scroll(&mut self, window: &Window) {
        let Some((item, offset)) = self.restore else {
            return;
        };
        if let Some(row) = self.list.bounds_for_item(item) {
            self.list.scroll_to(ListOffset {
                item_ix: item,
                offset_in_item: row.size.height * offset,
            });
            self.restore = None;
        } else if item < self.items.len() {
            window.request_animation_frame();
        }
    }

    /// Changes the project's marks.
    pub(crate) fn edit<R>(&self, cx: &mut App, edit: impl FnOnce(&mut ProjectDoc) -> R) -> R {
        self.doc.update(cx, |doc, cx| {
            cx.notify();
            edit(doc)
        })
    }

    /// What the paper's citation markers lead to, from [`crate::citations::resolve`].
    pub fn with_links(mut self, list: Vec<Citation>) -> Self {
        self.cites.set_list(list);
        self
    }

    /// Each block's id and plain text, in reading order.
    pub fn with_texts(mut self, blocks: Vec<(String, String)>) -> Self {
        self.index = blocks
            .iter()
            .enumerate()
            .map(|(i, (id, _))| (id.clone(), i))
            .collect();
        let (ids, texts) = blocks.into_iter().unzip();
        self.ids = Arc::new(ids);
        self.texts = Arc::new(texts);
        self
    }

    pub(crate) fn position(&self, anchor: &Anchor) -> Option<Position> {
        Some((*self.index.get(&anchor.block)?, anchor.offset))
    }

    pub(crate) fn anchor(&self, (block, offset): Position) -> Option<Anchor> {
        Some(Anchor {
            block: self.ids.get(block)?.clone(),
            offset,
        })
    }

    /// Marks the selection (or changes the selected annotation to this kind).
    fn mark(&mut self, mark: Mark, cx: &mut Context<Self>) {
        if let Some((a, b)) = self.selection.take() {
            let (from, to) = if a <= b { (a, b) } else { (b, a) };
            if let (Some(from), Some(to)) = (self.anchor(from), self.anchor(to)) {
                let annotation = Annotation {
                    id: 0, // `add` sets it.
                    from,
                    to,
                    mark,
                    color: self.color,
                    note: None,
                    question: None,
                };
                let id = self.edit(cx, |doc| doc.add(annotation));
                self.select_mark(Some(id));
            }
        } else if let Some(id) = self.selected {
            self.edit(cx, |doc| doc.edit(id, |a| a.mark = mark));
        }
        cx.notify();
    }

    /// The annotation over a position (the latest one, if they overlap).
    fn annotation_at(&self, at: Position, cx: &App) -> Option<u64> {
        self.doc.read(cx).annotations().iter().rev().find_map(|a| {
            let (from, to) = (self.position(&a.from)?, self.position(&a.to)?);
            (from <= at && at < to).then_some(a.id)
        })
    }

    /// ⌃⌘N / n / a: a note on the selection (highlighting it first) or on the selected mark.
    fn add_note(&mut self, _: &AddNote, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_some() {
            self.mark(Mark::Highlight, cx);
        }
        if let Some(id) = self.selected {
            self.edit_note(id, window, cx);
        }
    }

    pub(crate) fn edit_note(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.doc.read(cx).annotation(id).map(|a| a.note.clone());
        let existing = note.flatten();
        self.note_before = existing.clone();
        let existing = existing.unwrap_or_default();
        self.edit(cx, ProjectDoc::note_done);
        let field = self.note_field(window, cx);
        field.update(cx, |field, cx| field.set_text(existing, cx));
        window.focus(&field.focus_handle(cx), cx);
        self.select_mark(Some(id));
        self.editing = Some(id);
        self.notes_open = true;
        cx.notify();
    }

    /// The note field, made the first time a note is written. Every key changes the note, so
    /// autosave keeps it. Return or ⌘↩ is done, Esc brings back the old note; either way the
    /// keyboard goes back to the paper.
    fn note_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextField> {
        if let Some((field, _)) = &self.note_field {
            return field.clone();
        }
        let field = cx.new(|cx| TextField::new("Write a note", cx));
        let events = cx.subscribe_in(&field, window, |this, field, event, window, cx| {
            let Some(id) = this.editing else { return };
            match event {
                FieldEvent::Changed => {
                    let text = field.read(cx).text().trim().to_string();
                    let note = (!text.is_empty()).then_some(text);
                    return this.edit(cx, |doc| doc.type_note(id, note));
                }
                FieldEvent::Submitted => this.edit(cx, ProjectDoc::note_done),
                FieldEvent::Cancelled => {
                    let note = this.note_before.take();
                    this.edit(cx, |doc| doc.edit(id, |a| a.note = note));
                }
            }
            this.editing = None;
            window.focus(&this.focus, cx);
            cx.notify();
        });
        self.note_field = Some((field.clone(), events));
        field
    }

    /// Another program changed the project, so what's being written or dragged is out of date,
    /// and so is what's selected on the canvas. Saving it would overwrite that change.
    pub fn reloaded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.note_field.as_ref();
        if field.is_some_and(|(field, _)| field.focus_handle(cx).is_focused(window))
            || self.is_editing_text(window, cx)
        {
            window.focus(&self.focus, cx);
        }
        self.editing = None;
        self.board.editor = None;
        self.board.selected = None;
        if !self.board.is_panning() {
            self.board.gesture = None;
        }
        cx.notify();
    }

    /// Whether the note field or the composer has the keyboard (so Space doesn't page).
    pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
        let field = self.note_field.as_ref();
        field.is_some_and(|(field, _)| field.focus_handle(cx).is_focused(window))
            || self.is_composing(window, cx)
            || self.is_editing_text(window, cx)
    }

    /// Selects a mark (or none), and nothing on the canvas. Otherwise, deleting the mark would
    /// delete an item or arrow instead.
    pub(crate) fn select_mark(&mut self, id: Option<u64>) {
        self.selected = id;
        self.board.selected = None;
    }

    /// Selects a mark and scrolls its text into view.
    fn jump_to(&mut self, id: u64, cx: &mut Context<Self>) {
        self.select_mark(Some(id));
        let mark = self.doc.read(cx).annotation(id);
        if let Some(block) = mark.and_then(|a| self.position(&a.from)) {
            self.go_to(block.0 + 1, cx);
        }
        cx.notify();
    }

    pub(crate) fn covered_text(&self, from: Position, to: Position) -> Vec<String> {
        document::covered_text(from, to, |block| Some(self.texts.get(block)?.as_str()))
    }

    /// The text a mark covers, for the Notes panel.
    pub(crate) fn quote(&self, annotation: &Annotation) -> Option<String> {
        let (from, to) = (
            self.position(&annotation.from)?,
            self.position(&annotation.to)?,
        );
        Some(self.covered_text(from, to).join(" "))
    }

    /// The right-hand panel: each mark in reading order, with its colour, quoted text and note.
    fn notes_panel(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut marks = self.doc.read(cx).annotations().to_vec();
        marks.sort_by_key(|a| self.position(&a.from));
        let count = marks.len();
        let cards = marks.iter().map(|a| {
            let id = a.id;
            let quote: String = self.quote(a).unwrap_or_default();
            let quote = if quote.chars().count() > 160 {
                quote.chars().take(160).collect::<String>() + "…"
            } else {
                quote
            };
            let kind = match a.mark {
                Mark::Highlight => "Highlight",
                Mark::Underline => "Underline",
            };
            let question = a.question.as_ref();
            let long = question.is_some_and(|question| question.length == Length::Long);
            let delete = match question {
                Some(_) => "Delete question",
                None => "Delete mark",
            };
            let note: AnyElement = match (&self.note_field, self.editing == Some(id)) {
                (Some((field, _)), true) => div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.accent)
                    .bg(theme.background)
                    .child(field.clone())
                    .into_any_element(),
                _ => match &a.note {
                    Some(note) => div()
                        .text_color(theme.text)
                        .child(note.clone())
                        .into_any_element(),
                    None => div()
                        .text_color(theme.muted)
                        .child("No note")
                        .into_any_element(),
                },
            };
            let button = |label: &'static str, key: &'static str| {
                div()
                    .id((key, id as usize))
                    .debug_selector(move || format!("{key}-{id}"))
                    .px_2()
                    .rounded_sm()
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.divider))
                    .child(label)
            };
            div()
                .id(("note", id as usize))
                .debug_selector(move || format!("note-{id}"))
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(if self.selected == Some(id) {
                    theme.accent
                } else {
                    theme.divider
                })
                .bg(theme.background)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.jump_to(id, cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_color(theme.muted)
                        .child(div().size_3().rounded_sm().bg(color_hsla(a.color)))
                        .child(kind),
                )
                .child(div().italic().text_color(theme.muted).child(quote))
                .children(question.map(|question| question.text.clone()))
                .child(note)
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(button("Edit note", "edit-note").on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.edit_note(id, window, cx);
                            },
                        )))
                        .children(long.then(|| {
                            // Claude Code may have ignored the paste.
                            button("Send again", "send-again").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.ask(id, cx);
                                },
                            ))
                        }))
                        .child(button(delete, "delete-mark").on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.edit(cx, |doc| doc.delete(id));
                                if this.selected == Some(id) {
                                    this.selected = None;
                                }
                                cx.notify();
                            },
                        ))),
                )
        });
        let empty = count == 0;
        div()
            .w(px(NOTES_WIDTH))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .text_size(px(13.))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .justify_between()
                    .text_color(theme.text)
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("Notes ({count})"))
                    .child(div().text_color(theme.muted).font_weight(FontWeight::NORMAL).child("⇧⌘N")),
            )
            .child(
                div()
                    .id("notes-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_3()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(empty, |list| {
                        list.child(div().text_color(theme.muted).child(
                            "Nothing marked yet. Select text, then press H to highlight or N to add a note.",
                        ))
                    })
                    .children(cards),
            )
            .into_any_element()
    }

    fn set_color(&mut self, color: Color, cx: &mut Context<Self>) {
        self.color = color;
        if let Some(id) = self.selected {
            self.edit(cx, |doc| doc.edit(id, |a| a.color = color));
        }
        cx.notify();
    }

    fn toggle_tool(&mut self, tool: Mark, cx: &mut Context<Self>) {
        self.tool = (self.tool != Some(tool)).then_some(tool);
        cx.notify();
    }

    /// The text position under a mouse press, if the press is on selectable text.
    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.board.is_ready() && self.board.tool == Some(Tool::Arrow) {
            let at = self.pointer.take();
            return self.start_arrow(event.position, at, window, cx);
        }
        window.focus(&self.focus, cx);
        self.board.selected = None;
        let jump = self
            .cites
            .pressed(event.button, event.click_count, event.position, cx);
        self.drag_button = Some(event.button);
        let at = self.pointer.take();
        if let Some(item) = jump {
            // The second press of a double-click on a citation goes to its reference instead of
            // selecting the word, and nothing is left to drag.
            self.selection = None;
            self.drag_from = None;
            return self.jump(item, cx);
        }
        self.selection = match (at, event.click_count) {
            (Some(at), 2) => self.word_at(at),
            (Some((block, _)), 3..) => self
                .texts
                .get(block)
                .map(|t| ((block, 0), (block, t.chars().count()))),
            _ => None,
        };
        self.drag_from = at.filter(|_| event.click_count == 1);
        cx.notify();
    }

    fn drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let over = self.pointer.take();
        if self.drag_arrow(event.position, over, cx) {
            return;
        }
        // A button held that went down elsewhere (a toolbar, a panel) is a drag too.
        let dragging = self.drag_button.is_some() || event.pressed_button.is_some();
        self.cites.moved(event.position, dragging, window, cx);
        // The button was let go somewhere this view didn't hear it: the drag is over.
        if self.drag_button.is_some() && event.pressed_button.is_none() {
            let button = self.drag_button.unwrap_or(MouseButton::Left);
            return self.release(
                &MouseUpEvent {
                    button,
                    position: event.position,
                    ..Default::default()
                },
                window,
                cx,
            );
        }
        // Over a margin the selection keeps the last char reached.
        let (Some(from), Some(to)) = (self.drag_from, over) else {
            return;
        };
        let selection = (from != to).then_some((from, to));
        if selection != self.selection {
            self.selection = selection;
            cx.notify();
        }
    }

    fn release(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Only a press on the paper starts something to finish (releases elsewhere arrive too).
        let Some(button) = self.drag_button.take() else {
            self.cites.discard_hit();
            return;
        };
        let started = self.drag_from.take();
        // Any selected text makes this a drag, not a click, as text selection itself decides.
        let selected = self.selection.is_some();
        let cited = self.cites.released(button, selected, window, cx);
        let button = Some(button);
        if selected {
            // A middle-button drag highlights directly (the spec's gesture); a tool marks too.
            match (button, self.tool) {
                (Some(MouseButton::Middle), _) => self.mark(Mark::Highlight, cx),
                (_, Some(tool)) => self.mark(tool, cx),
                _ => {}
            }
        } else if let Some(at) = started.filter(|_| event.button == MouseButton::Left && !cited) {
            // A plain click selects the mark under it, or deselects; a mark with a note shows it.
            self.select_mark(self.annotation_at(at, cx));
            let mark = self
                .selected
                .and_then(|id| self.doc.read(cx).annotation(id));
            if mark.is_some_and(|a| a.note.is_some()) {
                self.notes_open = true;
            }
            cx.notify();
        }
    }

    fn word_at(&self, (block, at): Position) -> Option<(Position, Position)> {
        let (start, end) = word_bounds(self.texts.get(block)?, at)?;
        Some(((block, start), (block, end)))
    }

    /// The sentence around a position, as two anchors.
    pub(crate) fn sentence_at(&self, (block, at): Position) -> Option<(Anchor, Anchor)> {
        let (start, end) = sentence_bounds(self.texts.get(block)?, at)?;
        Some((self.anchor((block, start))?, self.anchor((block, end))?))
    }

    /// The selected text, blocks separated by blank lines.
    pub fn selected_text(&self) -> Option<String> {
        let (from, to) = self.selection?;
        let parts = self.covered_text(from, to);
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    fn copy_selection(&mut self, _: &CopySelection, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Esc closes the menu, the composer or the shortcut sheet or turns a tool off first, then clears the
    /// selection and the selected mark.
    fn clear_selection(&mut self, _: &ClearSelection, _: &mut Window, cx: &mut Context<Self>) {
        if self.asks.menu.take().is_none()
            && self.asks.composer.take().is_none()
            && !std::mem::take(&mut self.shortcuts_open)
            && self.tool.take().is_none()
            && self.board.tool.take().is_none()
        {
            self.selection = None;
            self.selected = None;
            self.board.selected = None;
        }
        cx.notify();
    }

    /// The marks that ⌫ and its button remove, if they're shown: those the selected text
    /// touches, or else the selected one. A question and its answer go only if they're selected.
    fn marks_to_delete<'a>(&self, cx: &'a App) -> Vec<&'a Annotation> {
        let selection = self.selection.map(|(a, b)| (a.min(b), a.max(b)));
        let removed = |a: &&Annotation| match selection {
            Some((from, to)) => match (self.position(&a.from), self.position(&a.to)) {
                (Some(start), Some(end)) => a.question.is_none() && start < to && from < end,
                _ => false,
            },
            None => self.selected == Some(a.id),
        };
        self.marks_shown(cx).iter().filter(removed).collect()
    }

    fn delete_annotation(&mut self, _: &DeleteAnnotation, _: &mut Window, cx: &mut Context<Self>) {
        if self.board.is_open() && self.delete_object(cx) {
            return;
        }
        // Deleting a mark is routine and can be undone, so no confirmation.
        let ids: Vec<u64> = self.marks_to_delete(cx).iter().map(|a| a.id).collect();
        for &id in &ids {
            self.edit(cx, |doc| doc.delete(id));
        }
        if !ids.is_empty() {
            self.selected = None;
            cx.notify();
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, ProjectDoc::undo);
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, ProjectDoc::redo);
    }

    /// What the toolbar says to do next, for where the reader is.
    fn hint(&self) -> &'static str {
        match self.board.tool.filter(|_| self.board.is_open()) {
            Some(Tool::Arrow) => return "Drag from the start to what it points at · Esc to stop",
            Some(_) => return "Click where it goes · Esc to stop",
            None => {}
        }
        match self.board.selected.filter(|_| self.board.is_open()) {
            Some(Object::Arrow(_)) => return "Drag an end to move it · Double-click for a label",
            Some(_) => return "Drag to move · Double-click text to edit it",
            None => {}
        }
        match (self.tool, self.selection.is_some(), self.selected.is_some()) {
            (Some(Mark::Highlight), ..) => "Highlighter on · Esc to stop",
            (Some(Mark::Underline), ..) => "Underliner on · Esc to stop",
            (None, true, _) => "Mark the selection",
            (None, false, true) => "Recolour, note or delete",
            (None, false, false) => "Select text to mark it",
        }
    }

    /// The annotation tools, always on screen above the paper. Highlight and Underline mark the
    /// selection, or with nothing selected turn that tool on or off; colours apply to the
    /// selected mark and the next one. Outside the paper's own press area, so a click here
    /// keeps the selection.
    fn toolbar(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let to_delete = self.marks_to_delete(cx);
        let delete = if to_delete.iter().any(|a| a.question.is_some()) {
            Some("Delete question")
        } else if to_delete.iter().any(|a| a.mark == Mark::Highlight) {
            Some("Unhighlight")
        } else {
            (!to_delete.is_empty()).then_some("Remove underline")
        };
        let button = move |id: &'static str, label: &'static str, keys: &'static str, on: bool| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py(px(3.))
                .rounded_md()
                .border_1()
                .border_color(if on { theme.accent } else { theme.divider })
                .when(on, |b| b.bg(theme.accent.opacity(0.15)))
                .text_color(theme.text)
                .cursor_pointer()
                .hover(|b| b.bg(theme.divider))
                .child(label)
                .when(!keys.is_empty(), |b| {
                    b.child(div().text_color(theme.muted).child(keys))
                })
        };
        let mark_or_tool = |mark: Mark| {
            move |this: &mut Self, cx: &mut Context<Self>| {
                if this.selection.is_some() {
                    this.mark(mark, cx);
                } else {
                    this.toggle_tool(mark, cx);
                }
            }
        };
        let (highlight, underline) = (mark_or_tool(Mark::Highlight), mark_or_tool(Mark::Underline));
        let swatches = Color::ALL.iter().enumerate().map(|(i, &color)| {
            div()
                .id(("color", i))
                .debug_selector(move || format!("color-{i}"))
                .size(px(18.))
                .rounded_full()
                .border_2()
                .border_color(if self.color == color {
                    theme.text
                } else {
                    gpui::transparent_black()
                })
                .bg(color_hsla(color))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_color(color, cx);
                    window.focus(&this.focus, cx);
                }))
        });
        div()
            .flex_none()
            .flex()
            // With both side panels open there isn't room for one row.
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .text_xs()
            .child(
                button(
                    "tool-highlight",
                    "Highlight",
                    "H",
                    self.tool == Some(Mark::Highlight),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    highlight(this, cx);
                    window.focus(&this.focus, cx);
                })),
            )
            .child(
                button(
                    "tool-underline",
                    "Underline",
                    "U",
                    self.tool == Some(Mark::Underline),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    underline(this, cx);
                    window.focus(&this.focus, cx);
                })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .children(swatches),
            )
            .child(
                button("tool-note", "Add note", "N", false).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.add_note(&AddNote, window, cx);
                        if this.editing.is_none() {
                            // Nothing to attach a note to: say so where the reader is looking.
                            this.notes_open = true;
                            window.focus(&this.focus, cx);
                        }
                        cx.notify();
                    },
                )),
            )
            .when_some(delete, |bar, label| {
                bar.child(
                    button("tool-delete", label, "⌫", false).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.delete_annotation(&DeleteAnnotation, window, cx);
                            window.focus(&this.focus, cx);
                        },
                    )),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.muted)
                    .child(self.hint()),
            )
            .child(
                button("tool-notes", "Notes", "⇧⌘N", self.notes_open).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.notes_open = !this.notes_open;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    },
                )),
            )
            .child(
                button("tool-shortcuts", "Shortcuts", "⌘/", self.shortcuts_open).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.shortcuts_open = !this.shortcuts_open;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }),
                ),
            )
            .into_any_element()
    }

    /// The project's marks, unless they're hidden.
    pub(crate) fn marks_shown<'a>(&self, cx: &'a App) -> &'a [Annotation] {
        let marks = self.doc.read(cx).annotations();
        if self.show_marks { marks } else { &[] }
    }

    /// Every mark to draw this frame, as positions and a style. The selection and the passage
    /// that an arrow is dragged to are last, on top.
    fn spans(&self, theme: Theme, cx: &App) -> Vec<(Position, Position, HighlightStyle)> {
        let marks = self.marks_shown(cx).iter().filter_map(|a| {
            let style = mark_style(a, self.selected == Some(a.id));
            Some((self.position(&a.from)?, self.position(&a.to)?, style))
        });
        let mut spans: Vec<_> = marks.collect();
        let chosen = HighlightStyle {
            background_color: Some(theme.accent.opacity(0.3)),
            ..Default::default()
        };
        if let Some((from, to)) = self.selection {
            spans.push((from, to, chosen));
        }
        if let Some(Target::Text { from, to }) = self.board.snapped_to()
            && let Some((from, to)) = self.position(from).zip(self.position(to))
        {
            spans.push((from, to, chosen));
        }
        spans
    }

    /// The reading view.
    fn reading_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.restore_scroll(window);
        self.clamp_across();
        let zoom = self.across.scale;
        let left = px(self.across.to_screen(0.));
        let (cards, view) = (self.asks.cards.clone(), cx.entity());
        let step = self.jump_step(window, cx);
        let rows = self.row_painter(window, cx);
        list(self.list.clone(), move |ix, window, cx| {
            let theme = Theme::for_window(window);
            // A step lays the rows out twice, and gpui accepts each accessibility node only once
            // per frame (a debug build panics), so the next frame draws them.
            let names = step.is_none();
            let column = div()
                .flex_none()
                .w(px(COLUMN_WIDTH * zoom))
                .relative()
                .left(left)
                .child(rows.draw(ix, names, window, cx))
                .children(cards.under(ix, &view, zoom, names, theme, window))
                .children(step.filter(|step| step.item == ix).map(Step::place_row));
            let row = div().w_full().flex().flex_col().items_center();
            row.child(column).into_any_element()
        })
        .size_full()
        .into_any_element()
    }

    /// How to draw the paper's rows in this frame.
    pub(crate) fn row_painter(&self, window: &Window, cx: &mut Context<Self>) -> RowPainter {
        // Blocks where a noted mark starts get a dot in the margin.
        let noted = self.doc.read(cx).annotations().iter();
        let noted = noted.filter(|a| a.note.is_some());
        let noted = noted.filter_map(|a| self.position(&a.from).map(|p| p.0));
        let asked = self.marks_shown(cx).iter().filter(|a| {
            let question = a.question.as_ref();
            question.is_some_and(|question| question.length == Length::Long)
        });
        let asked = asked.filter_map(|a| Some((a.id, self.position(&a.to)?)));
        RowPainter {
            items: self.items.clone(),
            images: self.images.clone(),
            formulas: self.formulas.clone(),
            pictures: Some(self.pictures.clone()),
            texts: self.texts.clone(),
            spans: self.spans(Theme::for_window(window), cx),
            noted: noted.collect(),
            asked: asked.collect(),
            ends: (self.asks.composer.as_ref())
                .map(Composer::end)
                .into_iter()
                .collect(),
            pointer: self.pointer.clone(),
            hit: self.cites.hit.clone(),
            flash: self.jump_flash(window, cx),
            zoom: self.zoom_level(),
            view: cx.entity(),
        }
    }

    /// Draws rows just to measure them at 100 %.
    pub(crate) fn rows_to_measure(&self, cx: &mut Context<Self>) -> RowPainter {
        RowPainter {
            items: self.items.clone(),
            // A figure's box has the same size without its picture.
            images: Arc::default(),
            formulas: self.formulas.clone(),
            pictures: None,
            texts: Arc::default(),
            spans: Vec::new(),
            noted: HashSet::new(),
            asked: Vec::new(),
            ends: Vec::new(),
            pointer: Pointer::default(),
            hit: Hit::default(),
            flash: None,
            zoom: 1.,
            view: cx.entity(),
        }
    }

    pub fn with_contents(mut self, contents: Vec<Section>, open: bool) -> Self {
        self.contents = contents;
        self.contents_open = open;
        self
    }

    pub fn show_contents(&mut self, open: bool, cx: &mut Context<Self>) {
        self.contents_open = open;
        self.text_moved(cx);
        cx.notify();
    }

    /// The text is moving (the wheel, keys, zoom, a click that goes somewhere): this ends a jump
    /// on its way, the citation preview, and a click waiting to open.
    pub(crate) fn text_moved(&mut self, cx: &mut Context<Self>) {
        if !self.board.is_open() {
            self.restore = None;
        }
        self.jumps.stop();
        self.cites.text_moved(cx);
    }

    /// Puts list item `item` at the top of the view (a contents entry was clicked).
    pub fn go_to(&mut self, item: usize, cx: &mut Context<Self>) {
        self.text_moved(cx);
        if self.board.is_open() {
            return self.show_row(item, cx);
        }
        self.list.scroll_to(ListOffset {
            item_ix: item,
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    /// The list item at the top of the view.
    pub fn top_item(&self) -> usize {
        self.list.logical_scroll_top().item_ix
    }

    pub fn zoom_level(&self) -> f32 {
        match self.board.mode {
            Mode::Focus => self.across.scale,
            Mode::Canvas => self.board.scale(),
        }
    }

    /// The zoom level that formulas are drawn at. The canvas doesn't draw any below 30 %.
    pub fn formula_zoom(&self) -> Option<f32> {
        let zoom = self.zoom_level();
        (!self.board.is_open() || zoom >= canvas_view::BARS_BELOW).then_some(zoom)
    }

    /// Zooms. What's at a point in the window (or else in the middle of the view) stays there.
    pub fn zoom_to(&mut self, scale: f32, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.board.is_open() {
            return self.zoom_canvas(scale, at, cx);
        }
        let scale = clamp_scale(scale);
        let old = self.across.scale;
        if scale == old {
            return;
        }
        let area = self.list.viewport_bounds();
        let at = at.unwrap_or(area.center());
        let held = self.hold(at.y);
        self.text_moved(cx);
        self.jumps.zoomed(held, scale / old);
        self.across = (self.across).zoomed(scale, f32::from(at.x - area.center().x));
        self.clamp_across();
        // Every block's height changes with the text size.
        self.list.remeasure();
        cx.notify();
    }

    /// Zooms with a key or the navbar. The middle of the view stays put.
    pub fn zoom_step(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        let scale = match self.board.mode {
            Mode::Focus => viewport::zoom(self.zoom_level(), zoom),
            Mode::Canvas => project::canvas_zoom(self.zoom_level(), zoom),
        };
        self.zoom_to(scale, None, cx);
    }

    /// Keeps the column in the view. Returns how wide the view was when it was last drawn.
    pub(crate) fn clamp_across(&mut self) -> Pixels {
        let width = self.list.viewport_bounds().size.width;
        self.across = self.across.clamped(COLUMN_WIDTH, width.into());
        width
    }

    /// The list scrolls up and down by itself, after this. This scrolls sideways, if an edge of
    /// the column is out of view. Zooming can do that even to a column that fits.
    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.board.is_open() {
            return self.pan_with_wheel(event, cx);
        }
        // Just after a zoom, the list doesn't know its heights, so it can't scroll yet.
        let held = self.jumps.held;
        self.text_moved(cx);
        self.jumps.held = held;
        let old = self.across;
        let width = f32::from(self.clamp_across());
        if old.to_screen(0.).abs() + COLUMN_WIDTH * old.scale / 2. > width / 2. {
            let distance = event.delta.pixel_delta(px(20.)).x;
            self.across.offset = old.to_doc(-f32::from(distance));
            self.clamp_across();
        }
        if self.across != old {
            cx.notify();
        }
    }

    pub fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        if self.board.is_open() {
            return;
        }
        self.text_moved(cx);
        let line = px(48.);
        match scroll {
            Scroll::Line(lines) => self.list.scroll_by(line * lines),
            Scroll::Page(pages) => {
                let page = self.list.viewport_bounds().size.height - line;
                self.list.scroll_by(page * pages);
            }
            Scroll::Top => self.list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            }),
            Scroll::Bottom => self.list.scroll_to_end(),
        }
        cx.notify();
    }

    /// Scrolls by `distance`; true once the end of the paper is in view.
    pub fn scroll_step(&mut self, distance: gpui::Pixels, cx: &mut Context<Self>) -> bool {
        self.text_moved(cx);
        self.list.scroll_by(distance);
        cx.notify();
        self.list.is_scrolled_to_end() == Some(true)
    }

    pub fn formula_ready(&mut self, key: String, formula: Formula, cx: &mut Context<Self>) {
        let old = Arc::make_mut(&mut self.formulas).insert(key, formula);
        if let Some(old) = old {
            // The picture on screen is in `pictures`.
            old.image.remove_asset(cx);
        }
        cx.notify();
    }

    pub fn figure_ready(&mut self, src: String, image: Arc<Image>, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.images).insert(src, image);
        cx.notify();
    }
}

impl Focusable for PaperView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PaperView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measure = self.measure_rows(cx);
        let paper = match self.board.mode {
            Mode::Focus => self.reading_list(window, cx),
            Mode::Canvas => self.board(window, cx),
        };
        let (view, zooming) = (cx.entity(), cx.entity());
        let (drawn, open) = (self.board.view.clone(), self.board.is_open());
        let area = canvas(
            move |area, window, _| {
                // A new size can change how far the paper or the canvas scrolls.
                if drawn.replace(area).size != area.size {
                    window.on_next_frame(move |_, cx| view.update(cx, |_, cx| cx.notify()));
                }
                window.insert_hitbox(area, HitboxBehavior::Normal)
            },
            move |_, paper, window, _| {
                if open {
                    canvas_view::gestures(&zooming, paper.clone(), window);
                }
                zoom_gestures(zooming, paper, window);
            },
        );
        let area = area.absolute().inset_0();
        let theme = Theme::for_window(window);
        let top = self.board.top_item().unwrap_or_else(|| self.top_item());
        let contents = contents::panel(&self.contents, self.contents_open, top, theme, cx);
        let area = div()
            .id("paper-area")
            .when(self.cites.pointing(), |area| area.cursor_pointer())
            .on_hover(cx.listener(|view, over: &bool, _, cx| {
                if !*over {
                    view.cites.reset(cx);
                }
            }))
            .on_scroll(cx.listener(Self::wheel))
            .key_context(match open {
                true => "PaperView Canvas",
                false => "PaperView",
            })
            .when(open && self.board.space, |area| area.cursor_grab())
            .when(self.board.tool.is_some(), |area| area.cursor_crosshair())
            .when(self.board.is_panning(), |area| area.cursor_grabbing())
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                view.hold_space(event.keystroke.key == "space", cx);
            }))
            .on_key_up(cx.listener(|view, event: &KeyUpEvent, _, cx| {
                if event.keystroke.key == "space" {
                    view.hold_space(false, cx);
                }
            }))
            .on_action(cx.listener(Self::fit_all))
            .on_action(cx.listener(Self::fit_selection))
            .on_action(cx.listener(|view, _: &ArrowTool, _, cx| {
                if view.board.is_ready() {
                    view.toggle_canvas_tool(Tool::Arrow, cx);
                }
            }))
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::copy_selection))
            .on_action(cx.listener(Self::clear_selection))
            .on_action(cx.listener(Self::delete_annotation))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(|v, _: &Highlight, _, cx| v.mark(Mark::Highlight, cx)))
            .on_action(cx.listener(|v, _: &Underline, _, cx| v.mark(Mark::Underline, cx)))
            .on_action(
                cx.listener(|v, _: &HighlighterTool, _, cx| v.toggle_tool(Mark::Highlight, cx)),
            )
            .on_action(
                cx.listener(|v, _: &UnderlinerTool, _, cx| v.toggle_tool(Mark::Underline, cx)),
            )
            .on_action(cx.listener(|v, _: &Color1, _, cx| v.set_color(Color::ALL[0], cx)))
            .on_action(cx.listener(|v, _: &Color2, _, cx| v.set_color(Color::ALL[1], cx)))
            .on_action(cx.listener(|v, _: &Color3, _, cx| v.set_color(Color::ALL[2], cx)))
            .on_action(cx.listener(|v, _: &Color4, _, cx| v.set_color(Color::ALL[3], cx)))
            .on_action(cx.listener(|v, _: &Color5, _, cx| v.set_color(Color::ALL[4], cx)))
            .on_action(cx.listener(Self::add_note))
            .on_action(cx.listener(Self::open_composer))
            .on_action(cx.listener(|v, _: &ToggleShortcuts, _, cx| {
                v.shortcuts_open = !v.shortcuts_open;
                cx.notify();
            }))
            .on_action(cx.listener(|v, _: &ToggleMode, _, cx| v.toggle_mode(cx)))
            .on_action(cx.listener(|v, _: &ToggleNotes, _, cx| {
                v.notes_open = !v.notes_open;
                cx.notify();
            }))
            .on_action(cx.listener(|v, _: &ToggleMarks, _, cx| {
                v.show_marks = !v.show_marks;
                v.update_cards(cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::press))
            // A right press ends a preview and a pending open, and opens the
            // menu for selected text or a selected highlight.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    view.cites
                        .pressed(event.button, event.click_count, event.position, cx);
                    if view.passage_to_ask(cx).is_some() {
                        window.focus(&view.focus, cx);
                        view.asks.menu = Some(event.position);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(Self::drag))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::release))
            .relative()
            .when(self.shortcuts_open, |area| {
                // Over the paper or the canvas, which come after it.
                area.child(deferred(shortcut_sheet(theme)))
            })
            .children(self.cites.preview(theme))
            .size_full()
            .child(area)
            .children(measure)
            .child(paper)
            .children(self.back_pill(theme, cx));
        let ready = self.board.is_ready();
        let area = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(area)
            .children(self.text_editor(window, cx))
            .children(ready.then(|| Self::drop_area(cx)))
            .children(ready.then(|| self.canvas_tools(theme, cx)));
        let column = div().flex_1().min_w_0().h_full().flex().flex_col();
        let column = column.child(self.toolbar(theme, cx)).child(area);
        div()
            .size_full()
            .flex()
            // The paper gets the keyboard, unless something that was clicked has it now. Without
            // this, it would go to the app's root, where the paper's keys don't work.
            .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                if !window.default_prevented() {
                    window.focus(&this.focus, cx);
                    window.prevent_default();
                }
            }))
            .child(contents)
            .child(column)
            .when(self.notes_open, |row| {
                row.child(self.notes_panel(theme, cx))
            })
            .children(self.composer(window, cx))
            .children(self.menu(theme, cx))
    }
}

/// What it takes to draw the paper's rows (its title, then its blocks) in one frame.
pub(crate) struct RowPainter {
    items: Arc<Vec<Item>>,
    images: Arc<Images>,
    formulas: Arc<Formulas>,
    /// Without it, formulas are only as big as their pictures, which aren't decoded.
    pictures: Option<Pictures>,
    texts: Arc<Vec<String>>,
    spans: Vec<(Position, Position, HighlightStyle)>,
    /// The blocks with a dot in the margin.
    noted: HashSet<usize>,
    /// Each long question, and where its passage ends.
    asked: Vec<(u64, Position)>,
    /// The places to note once they're laid out.
    pub ends: Vec<(Position, TextEnd)>,
    pointer: Pointer,
    hit: Hit,
    flash: Option<(usize, f32)>,
    zoom: f32,
    view: Entity<PaperView>,
}

impl RowPainter {
    /// Draws one row, without the cards under it. `names` is whether screen readers get its
    /// citations and buttons, because that must be only once per frame.
    pub fn draw(&self, ix: usize, names: bool, window: &mut Window, cx: &mut App) -> Div {
        let (theme, zoom) = (Theme::for_window(window), self.zoom);
        let metrics = Metrics::new(zoom, theme.text, window);
        let mut paint = self.paint_for(ix);
        paint.links = names;
        let here = self
            .asked
            .iter()
            .filter(|(_, to)| Some(to.0) == paint.block);
        let mut markers = Vec::new();
        for &(id, to) in here {
            let end = TextEnd::default();
            paint.ends.push((to, end.clone()));
            markers.push(ask::marker(id, end, &self.view, zoom, names, theme));
        }
        let dot = div()
            .absolute()
            .left(px(-16. * zoom))
            .top(px(9. * zoom))
            .size(px(8. * zoom))
            .rounded_full()
            .bg(theme.accent);
        let noted = paint.block.is_some_and(|block| self.noted.contains(&block));
        div()
            .relative()
            .children(noted.then_some(dot))
            .child(render_item(
                &self.items[ix],
                &self.images,
                (&self.formulas, self.pictures.as_ref()),
                theme,
                metrics,
                &paint,
                window,
                cx,
            ))
            .children(markers)
            .children(
                self.flash
                    .filter(|(item, _)| *item == ix)
                    .map(|(_, opacity)| flash_overlay(opacity, zoom, theme)),
            )
    }

    /// Draws one row of this height without shaping its text: a grey bar, and any pictures.
    pub fn draw_bars(&self, ix: usize, height: Pixels, window: &mut Window, cx: &mut App) -> Div {
        let (theme, zoom) = (Theme::for_window(window), self.zoom);
        let figures = match &self.items[ix] {
            Item::Figure { images, .. } => images.as_slice(),
            _ => &[],
        };
        let mut row = div().h(height).pb(px(ROW_GAP * zoom));
        row = row.flex().flex_col().items_center().gap(px(8. * zoom));
        for figure in figures {
            row = row.child(figure_box(figure, &self.images, zoom, theme, window, cx));
        }
        row.child(div().flex_1().w_full().bg(theme.divider))
    }

    /// What to draw over one row's text.
    fn paint_for(&self, ix: usize) -> Paint {
        let block = ix.checked_sub(1).filter(|b| *b < self.texts.len());
        let mut marks = Vec::new();
        if let Some(block) = block {
            let len = self.texts[block].chars().count();
            for (from, to, style) in &self.spans {
                if let Some(range) = document::covered(*from, *to, block, len) {
                    marks.push((range, *style));
                }
            }
        }
        Paint {
            block,
            marks,
            pointer: self.pointer.clone(),
            hit: self.hit.clone(),
            links: true,
            ends: self.ends.clone(),
        }
    }
}

/// Pinching and Ctrl + scroll zoom, if the pointer is over the paper with nothing in between. Each
/// listens before everything else, because the list would scroll, and a div ignores a pinch
/// after a key press.
fn zoom_gestures(view: Entity<PaperView>, paper: Hitbox, window: &mut Window) {
    let zoom = move |ratio: f32, at, phase, window: &Window, cx: &mut App| {
        if phase == DispatchPhase::Capture && paper.should_handle_scroll(window) {
            view.update(cx, |v, cx| v.zoom_to(v.zoom_level() * ratio, at, cx));
            cx.stop_propagation();
        }
    };
    let zoom_by_scrolling = zoom.clone();
    window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
        zoom(1. + event.delta, Some(event.position), phase, window, cx);
    });
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if event.modifiers.control {
            // A browser's pinch is a lot of short scrolls. One click of a wheel is a long one.
            let distance = f32::from(event.delta.pixel_delta(px(20.)).y);
            let ratio = (distance / 100.).clamp(-0.25, 0.25).exp();
            zoom_by_scrolling(ratio, Some(event.position), phase, window, cx);
        }
    });
}

/// The text position under the pointer, reported by the text it's over on each mouse event and
/// taken by the paper's handler for that same event (so it's empty over margins).
pub type Pointer = Rc<Cell<Option<Position>>>;

/// Every shortcut, over the paper, until ⌘/ or Esc.
fn shortcut_sheet(theme: Theme) -> AnyElement {
    let rows = SHORTCUTS.iter().map(|(keys, what)| {
        div()
            .flex()
            .gap_4()
            .child(
                div()
                    .w(px(220.))
                    .flex_none()
                    .text_color(theme.muted)
                    .child(*keys),
            )
            .child(div().text_color(theme.text).child(*what))
    });
    div()
        .absolute()
        .top_8()
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .debug_selector(|| "shortcuts".into())
                .flex()
                .flex_col()
                .gap_1()
                .p_4()
                .rounded_lg()
                .bg(theme.surface)
                .border_1()
                .border_color(theme.divider)
                .shadow_lg()
                .text_sm()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .pb_2()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child("Keyboard shortcuts")
                        .child(
                            div()
                                .text_color(theme.muted)
                                .font_weight(FontWeight::NORMAL)
                                .child("⌘/ or Esc to close"),
                        ),
                )
                .children(rows),
        )
        .into_any_element()
}

/// What is drawn over one block's text (selection, highlights, underlines), as char ranges in the
/// block's plain text, plus where text reports the pointer.
pub struct Paint {
    block: Option<usize>,
    marks: Vec<(Range<usize>, HighlightStyle)>,
    pointer: Pointer,
    hit: Hit,
    /// Whether citations get their link nodes (see [`link_node`]).
    links: bool,
    /// Where the passages that need something at their end do end.
    ends: Vec<(Position, TextEnd)>,
}

/// A text, with the block's marks drawn over it. `style`, `width` (where its lines break) and the
/// size it returns are for 100 %.
/// Selectable text reports the char under the
/// pointer, so the view can select by dragging; text with citations reports the citation under it.
fn styled(
    rich: &Rich,
    style: &TextStyle,
    width: Option<f32>,
    zoom: f32,
    paint: &Paint,
    window: &Window,
) -> (AnyElement, (f32, f32)) {
    let text = rich.text.clone();
    let selectable = rich.start.zip(paint.block);
    if selectable.is_none() && rich.cites.is_empty() {
        let text = ScaledText::new(&text, &rich.styles, style, width, zoom, window);
        return (text.draw().into_any_element(), text.size());
    }
    let len = text.chars().count();
    let byte = |chars: usize| {
        text.char_indices()
            .nth(chars)
            .map_or(text.len(), |(b, _)| b)
    };
    let local: Vec<_> = match selectable {
        Some((start, _)) => paint
            .marks
            .iter()
            .filter_map(|(range, style)| {
                let (from, to) = (range.start.max(start), range.end.min(start + len));
                (from < to).then(|| (byte(from - start)..byte(to - start), *style))
            })
            .collect(),
        None => Vec::new(),
    };
    let styles = overlay(&rich.styles, &local);
    let layout = ScaledText::new(&text, &styles, style, width, zoom, window);
    // The last text that starts before a passage ends is the one it ends in, or the one before
    // the formula it ends with.
    let ends = paint.ends.iter().filter_map(|((in_block, at), end)| {
        let (start, block) = selectable?;
        let found = block == *in_block && start <= *at;
        found.then(|| text_end(layout.clone(), byte(at - start), end.clone()))
    });
    let ends: Vec<_> = ends.collect();
    let mut wrapper = div();
    // The text under the pointer reports which char it's over on every move and press; the
    // paper reads it in its own handlers, which run after these (children first).
    if let Some((start, block)) = selectable {
        let layout = layout.clone();
        let report = move |pointer: &Pointer, position: Point<Pixels>| {
            // Past a line's end counts as its nearest char, as in any text.
            let ix = layout.index_for_position(position).unwrap_or_else(|ix| ix);
            let chars = text.get(..ix).map_or(len, |t| t.chars().count());
            pointer.set(Some((block, start + chars)));
        };
        let (on_move, on_press) = (paint.pointer.clone(), paint.pointer.clone());
        let report_move = report.clone();
        wrapper = wrapper
            .debug_selector(|| format!("text-{block}-{start}"))
            .on_mouse_move(move |event, _, _| report_move(&on_move, event.position))
            .on_any_mouse_down(move |event, _, _| report(&on_press, event.position));
    } else if let Some(marker) = rich.cites.first() {
        // Table cells aren't selectable; tests find them by their first citation.
        let cite = marker.cite;
        wrapper = wrapper.debug_selector(|| format!("cited-{cite}"));
    }
    if !rich.cites.is_empty() {
        // A citation counts only over its glyphs: `Err` is the empty space past a line's end.
        let markers: Vec<_> = rich
            .cites
            .iter()
            .map(|m| (m.bytes.clone(), m.cite, m.open_end))
            .collect();
        let layout = layout.clone();
        let found = move |position: Point<Pixels>| {
            // Words are boxes rounded up to whole pixels, so inside a marker the space after a
            // word's glyphs still counts, as long as the marker goes on in the next word.
            let inside = layout.bounds().contains(&position);
            let found = markers.iter().find_map(|(bytes, cite, open_end)| {
                let over = match layout.index_for_position(position) {
                    Ok(ix) => bytes.contains(&ix),
                    Err(ix) => *open_end && inside && ix >= bytes.start,
                };
                over.then_some(*cite)
            });
            // The line box under the pointer, for the preview to hang from.
            let (area, height) = (layout.bounds(), layout.line_height());
            let row = ((position.y - area.top()) / height).floor();
            let line = Bounds::new(
                gpui::point(area.left(), area.top() + height * row),
                gpui::size(area.size.width, height),
            );
            found.map(|cite| Seen { cite, line })
        };
        // On a move, and on a press, which reports its own exact hit in the same event.
        let (hit, found) = (paint.hit.clone(), Rc::new(found));
        let (on_move, on_press) = (found.clone(), found);
        let (press_hit, release_hit) = (hit.clone(), hit.clone());
        let on_release = on_press.clone();
        wrapper = wrapper
            .on_mouse_move(move |event, _, _| hit.set(on_move(event.position)))
            .on_any_mouse_down(move |event, _, _| press_hit.set(on_press(event.position)))
            .on_mouse_up(MouseButton::Left, move |event, _, _| {
                release_hit.set(on_release(event.position))
            });
    }
    let size = layout.size();
    let element = wrapper
        .relative()
        .child(layout.draw())
        .children(ends)
        .children(
            rich.cites
                .iter()
                .filter(|marker| paint.links && marker.first)
                .map(|marker| link_node(layout.clone(), &rich.text, marker)),
        );
    (element.into_any_element(), size)
}

/// Merges extra styled ranges (marks) into a text's own styles. gpui wants sorted,
/// non-overlapping ranges, so the text is cut at every boundary and each piece gets every style
/// that covers it, later ones on top.
fn overlay(
    base: &[(Range<usize>, HighlightStyle)],
    extra: &[(Range<usize>, HighlightStyle)],
) -> Styles {
    if extra.is_empty() {
        return base.to_vec();
    }
    let mut cuts: Vec<usize> = base
        .iter()
        .chain(extra)
        .flat_map(|(r, _)| [r.start, r.end])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .filter_map(|w| {
            let piece = w[0]..w[1];
            base.iter()
                .chain(extra)
                .filter(|(r, _)| r.start <= piece.start && piece.end <= r.end)
                .map(|(_, style)| *style)
                .reduce(|below, above| below.highlight(above))
                .map(|style| (piece, style))
        })
        .collect()
}

/// How text is drawn: its look, and the font's vertical metrics, so inline formulas can sit on
/// the baseline of any text size.
#[derive(Clone, Copy)]
struct Metrics {
    zoom: f32,
    weight: FontWeight,
    color: Hsla,
    /// Ascent and descent at 1 px; gpui scales them linearly with the size.
    ascent: f32,
    descent: f32,
}

impl Metrics {
    fn new(zoom: f32, color: Hsla, window: &Window) -> Self {
        let text_system = window.text_system();
        let font = text_system.resolve_font(&window.text_style().font());
        Self {
            zoom,
            weight: FontWeight::default(),
            color,
            ascent: text_system.ascent(font, px(1.)).as_f32(),
            descent: text_system.descent(font, px(1.)).as_f32(),
        }
    }

    fn semibold(self) -> Self {
        Self {
            weight: FontWeight::SEMIBOLD,
            ..self
        }
    }

    /// The style of a text that isn't drawn yet, at 100 %.
    fn style(&self, ty: Type, window: &Window) -> TextStyle {
        TextStyle {
            font_size: px(ty.size).into(),
            line_height: relative(ty.line_height),
            font_weight: self.weight,
            color: self.color,
            ..window.text_style()
        }
    }

    fn mono(&self, ty: Type, window: &Window) -> TextStyle {
        TextStyle {
            font_family: MONO_FONT.into(),
            ..self.style(ty, window)
        }
    }

    /// A text in one style.
    fn text(
        &self,
        text: &SharedString,
        ty: Type,
        width: Option<f32>,
        window: &Window,
    ) -> ScaledText {
        ScaledText::new(text, &[], &self.style(ty, window), width, self.zoom, window)
    }
}

#[allow(clippy::too_many_arguments)]
fn render_item(
    item: &Item,
    images: &Images,
    (formulas, pictures): (&Formulas, Option<&Pictures>),
    theme: Theme,
    metrics: Metrics,
    paint: &Paint,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let zoom = metrics.zoom;
    // Lengths are for 100 %.
    let z = |length: f32| px(length * zoom);
    let text = Text {
        width: Some(COLUMN_WIDTH),
        metrics,
        formulas,
        pictures,
        paint,
    };
    let muted = Metrics {
        color: theme.muted,
        ..metrics
    };
    let caption = Text {
        metrics: muted,
        ..text
    };
    let block = div().pb(z(ROW_GAP));
    match item {
        Item::Title { title, authors } => {
            let ty = Type {
                size: 26.,
                line_height: 1.25,
            };
            let title = metrics.semibold().text(title, ty, text.width, window);
            let authors = muted.text(authors, BODY, text.width, window);
            block
                .pt(z(40.))
                .pb(z(28.))
                .child(title.draw())
                .child(div().pt(z(8.)).child(authors.draw()))
                .into_any_element()
        }
        Item::Heading {
            level,
            number,
            body,
        } => {
            let ty = heading_type(*level);
            let metrics = metrics.semibold();
            let number = number.as_ref().map(|n| metrics.text(n, ty, None, window));
            let top = if *level == 1 { 18. } else { 8. };
            let text = Text { metrics, ..text };
            let block = block.pt(z(top));
            text.beside(block, number, 0., ty.size * 0.6, body, window, cx)
        }
        Item::Paragraph(body) => block.child(text.draw(body, window, cx)).into_any_element(),
        Item::Bullet {
            depth,
            marker,
            body,
        } => {
            let indent = f32::from(*depth) * 22.;
            let marker = muted.text(marker, BODY, None, window);
            let width = Some(COLUMN_WIDTH - indent);
            let text = Text { width, ..text };
            text.beside(block.pl(z(indent)), Some(marker), 18., 8., body, window, cx)
        }
        Item::Figure {
            images: parts,
            caption: body,
        } => block
            .flex()
            .flex_col()
            .items_center()
            .gap(z(8.))
            .children(
                parts
                    .iter()
                    .map(|figure| figure_box(figure, images, zoom, theme, window, cx)),
            )
            .child(caption.draw(body, window, cx))
            .into_any_element(),
        Item::Table {
            caption: body,
            grids,
        } => block
            .flex()
            .flex_col()
            .gap(z(8.))
            .child(caption.draw(body, window, cx))
            .children(
                grids
                    .iter()
                    .map(|grid| render_table(grid, text, theme, window, cx)),
            )
            .into_any_element(),
        Item::Math { latex, number } => {
            let (gap, pad) = (12., 12.);
            let number = number.as_ref().map(|n| muted.text(n, BODY, None, window));
            let used = number.as_ref().map_or(0., |n| n.size().0 + gap);
            let key = formula_key(latex, true, BODY.size);
            let formula = match formulas.get(&key) {
                Some(formula) => {
                    let room = COLUMN_WIDTH - 48.;
                    let scale = (BODY.size / formula.size).min(room / formula.width.max(1.));
                    let size = (z(formula.width * scale), z(formula.height * scale));
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .justify_center()
                        .child(picture(key, formula, size, pictures, window, cx))
                        .into_any_element()
                }
                None => {
                    let style = metrics.mono(SMALL, window);
                    let width = Some(COLUMN_WIDTH - used - 2. * pad);
                    let latex = ScaledText::new(latex, &[], &style, width, zoom, window);
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(z(pad))
                        .py(z(8.))
                        .rounded(z(6.))
                        .bg(theme.surface)
                        .child(latex.draw())
                        .into_any_element()
                }
            };
            block
                .flex()
                .items_center()
                .gap(z(gap))
                .child(formula)
                .children(number.map(|number| number.draw()))
                .into_any_element()
        }
        Item::Note { label, body } => {
            let label = muted.text(label, SMALL, None, window);
            text.beside(block, Some(label), 0., 8., body, window, cx)
        }
    }
}

/// How to draw a text that can have inline math.
#[derive(Clone, Copy)]
struct Text<'a> {
    /// How wide it can be at 100 %, before its lines break. `None` never breaks them.
    width: Option<f32>,
    metrics: Metrics,
    formulas: &'a Formulas,
    pictures: Option<&'a Pictures>,
    paint: &'a Paint,
}

impl Text<'_> {
    fn draw(self, body: &Body, window: &mut Window, cx: &mut App) -> AnyElement {
        match body {
            Body::Text { ty, rich } => {
                let style = self.metrics.style(*ty, window);
                let zoom = self.metrics.zoom;
                styled(rich, &style, self.width, zoom, self.paint, window).0
            }
            Body::Flow { ty, pieces } => self.flow(pieces, *ty, window, cx),
        }
    }

    /// Adds a label (with at least some width at 100 %), and the text in the space next to it.
    #[allow(clippy::too_many_arguments)]
    fn beside(
        self,
        block: Div,
        label: Option<ScaledText>,
        min_width: f32,
        gap: f32,
        body: &Body,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let z = |length: f32| px(length * self.metrics.zoom);
        let label_width = label.as_ref().map(|label| label.size().0.max(min_width));
        let used = label_width.map_or(0., |width| width + gap);
        let width = self.width.map(|width| width - used);
        let text = Text { width, ..self };
        let label = label.zip(label_width);
        block
            .flex()
            .gap(z(gap))
            .children(label.map(|(label, w)| div().flex_none().w(z(w)).child(label.draw())))
            .child(div().flex_1().min_w_0().child(text.draw(body, window, cx)))
            .into_any_element()
    }

    /// Words and inline formulas, wrapped like a line of text. Each one is placed for 100 %, and
    /// then its place is multiplied by the zoom. All of them share their line's baseline, and the
    /// space under it fits the deepest one.
    fn flow(self, pieces: &[Piece], ty: Type, window: &mut Window, cx: &mut App) -> AnyElement {
        let Metrics {
            zoom,
            ascent,
            descent,
            ..
        } = self.metrics;
        let z = |length: f32| px(length * zoom);
        let style = self.metrics.style(ty, window);
        let line_height = window.pixel_snap(px(ty.size * ty.line_height)).as_f32();
        // As gpui's line painter does: padding split evenly above and below the glyphs.
        let text_depth = (line_height + (descent - ascent) * ty.size) / 2.;
        let mut deepest = text_depth;
        let mut x = 0.;
        let mut widest = 0_f32;
        // Each line's height above its baseline.
        let mut lines = vec![0_f32];
        let mut placed = Vec::new();
        for piece in pieces {
            let (part, (width, height), depth) = match piece {
                Piece::Word(rich) => {
                    let (word, size) = styled(rich, &style, self.width, zoom, self.paint, window);
                    (word, size, text_depth)
                }
                Piece::Math { latex, start } => {
                    let key = formula_key(latex, false, ty.size);
                    match self.formulas.get(&key) {
                        Some(formula) => {
                            let scale = ty.size / formula.size;
                            let size = (formula.width * scale, formula.height * scale);
                            let depth = (formula.height - formula.baseline) * scale;
                            let picture = picture(
                                key,
                                formula,
                                (z(size.0), z(size.1)),
                                self.pictures,
                                window,
                                cx,
                            );
                            (self.marked(picture, latex, *start), size, depth)
                        }
                        None => {
                            let text = format!("{latex} ").into();
                            let style = self.metrics.mono(ty, window);
                            let text =
                                ScaledText::new(&text, &[], &style, self.width, zoom, window);
                            (text.draw().into_any_element(), text.size(), text_depth)
                        }
                    }
                }
            };
            let above = height - depth;
            if x > 0. && self.width.is_some_and(|most| x + width > most) {
                x = 0.;
                lines.push(0.);
            }
            let line = lines.len() - 1;
            lines[line] = lines[line].max(above);
            deepest = deepest.max(depth);
            placed.push((part, x, line, above));
            x += width;
            widest = widest.max(x);
        }
        let mut height = 0.;
        for line in &mut lines {
            *line += height; // Now it's where its baseline is.
            height = *line + deepest;
        }
        let placed = placed.into_iter().map(|(part, x, line, above)| {
            let part = div().absolute().left(z(x)).child(part);
            part.top(z(lines[line] - above))
        });
        div()
            .relative()
            .flex_none()
            .w(z(widest))
            .h(z(height))
            .children(placed)
            .into_any_element()
    }

    /// An inline formula's picture. Inside a mark, it gets the mark's tint or underline. The
    /// topmost (last) mark wins, as for text.
    fn marked(self, picture: AnyElement, latex: &str, start: Option<usize>) -> AnyElement {
        let mark = start.and_then(|start| {
            let end = start + latex.chars().count();
            let mut marks = self.paint.marks.iter().rev();
            let mark = marks.find(|(r, _)| r.start < end && start < r.end);
            mark.map(|(_, style)| *style)
        });
        let mut wrapper = div();
        if let Some(style) = mark {
            if let Some(bg) = style.background_color {
                wrapper = wrapper.bg(bg);
            }
            if let Some(line) = style.underline {
                wrapper = wrapper
                    .border_b(px(2. * self.metrics.zoom))
                    .border_color(line.color.unwrap_or_default());
            }
        }
        wrapper.child(picture).into_any_element()
    }
}

/// A tabular as a gpui grid: columns fit their content and share spare width, merged cells
/// span their rows and columns, and the source's rules (`\hline`, booktabs) become borders.
/// Cells are one line, and a table wider than the column scrolls sideways in its own box.
fn render_table(
    grid: &TableGrid,
    text: Text,
    theme: Theme,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    use document::{Align, Rule};
    let text = Text {
        width: None,
        ..text
    };
    let z = |length: f32| px(length * text.metrics.zoom);
    let cells = grid.cells.iter().map(|cell| {
        let mut slot = div()
            .col_start(cell.col as i16 + 1)
            .col_span(cell.colspan)
            .row_start(cell.row as i16 + 1)
            .row_span(cell.rowspan)
            .px(z(8.))
            .py(z(3.))
            .flex()
            .items_center()
            .border_color(theme.muted);
        slot = match cell.align {
            Align::Left => slot,
            Align::Center => slot.justify_center(),
            Align::Right => slot.justify_end(),
        };
        let rule = |rule| match rule {
            Rule::None => z(0.),
            Rule::Thin => z(1.),
            Rule::Thick => z(2.),
        };
        slot = slot
            .border_t(rule(cell.rule_above))
            .border_b(rule(cell.rule_below));
        let mut text = text;
        if cell.header {
            text.metrics = text.metrics.semibold();
        }
        slot.child(text.draw(&cell.body, window, cx))
    });
    div()
        .id(gpui::ElementId::Name(grid.key.clone()))
        .w_full()
        .overflow_x_scroll()
        .child(
            div()
                .grid()
                .grid_cols_min_content(grid.columns.max(1))
                .children(cells),
        )
        .into_any_element()
}

/// A formula's newest picture, or its old one until gpui has decoded the new one.
fn picture(
    key: String,
    formula: &Formula,
    (width, height): (Pixels, Pixels),
    pictures: Option<&Pictures>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(pictures) = pictures else {
        return div().w(width).h(height).into_any_element();
    };
    let decoded = formula.image.clone().use_render_image(window, cx);
    let mut pictures = pictures.borrow_mut();
    if let Some(new) = &decoded
        && let Some(old) = pictures.insert(key.clone(), new.clone())
        && old.id != new.id
    {
        cx.drop_image(old, Some(window));
    }
    let Some(picture) = decoded.or_else(|| pictures.get(&key).cloned()) else {
        return div().w(width).h(height).into_any_element();
    };
    img(ImageSource::Render(picture))
        .w(width)
        .h(height)
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

/// Margin of the white card around a figure image.
const FIGURE_PAD: f32 = 4.;

/// The figure on a white card fitted inside a box of the page's aspect ratio, or that box in the
/// theme's colour while the figure downloads or decodes. The box keeps the list height steady.
fn figure_box(
    figure: &Figure,
    images: &Images,
    zoom: f32,
    theme: Theme,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let z = |length: f32| px(length * zoom);
    let (width, height) = display_size(figure.width, figure.height);
    let frame = div().w(z(width)).h(z(height));
    // Decoded once by gpui's asset cache, which redraws this view when it's ready.
    let decoded = images
        .get(&figure.src)
        .and_then(|image| image.clone().use_render_image(window, cx));
    let fitted = decoded.as_ref().and_then(|image| {
        let size = image.size(0);
        fit((width, height), (size.width.0 as f32, size.height.0 as f32))
    });
    let (Some(image), Some((w, h))) = (decoded, fitted) else {
        return frame.rounded(z(6.)).bg(theme.surface).into_any_element();
    };
    frame
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .debug_selector(|| "figure-card".into())
                .p(z(FIGURE_PAD))
                .rounded(z(FIGURE_PAD))
                .bg(theme.figure_paper)
                .child(img(ImageSource::Render(image)).w(z(w)).h(z(h))),
        )
        .into_any_element()
}

/// The image's size scaled to fit the box less the card's margin, keeping its aspect ratio;
/// `None` for an empty image.
fn fit((box_w, box_h): (f32, f32), (w, h): (f32, f32)) -> Option<(f32, f32)> {
    if w <= 0. || h <= 0. {
        return None;
    }
    let room = (
        (box_w - 2. * FIGURE_PAD).max(1.),
        (box_h - 2. * FIGURE_PAD).max(1.),
    );
    let scale = (room.0 / w).min(room.1 / h);
    Some((w * scale, h * scale))
}

/// Fit the image into the column, keeping its aspect ratio (4:3 when the page didn't say).
fn display_size(width: Option<u32>, height: Option<u32>) -> (f32, f32) {
    let (w, h) = match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => (w as f32, h as f32),
        _ => (COLUMN_WIDTH, COLUMN_WIDTH * 0.75),
    };
    let width = w.min(COLUMN_WIDTH);
    (width, width * h / w)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn marks(view: &PaperView, cx: &App) -> Vec<Annotation> {
        view.doc.read(cx).annotations().to_vec()
    }
    use gpui::Modifiers;

    #[test]
    fn rich_text_styles_do_not_overlap() {
        let r = rich(&[
            Span::Text("a ".into()),
            Span::Emph(vec![
                Span::Text("b ".into()),
                Span::Strong(vec![Span::Text("c".into())]),
            ]),
            Span::Math("x^2".into()),
            Span::Cite {
                target: "bib.bib1".into(),
                text: "1".into(),
            },
        ]);
        assert_eq!(r.text.as_ref(), "a b cx^21");
        let ranges: Vec<_> = r.styles.iter().map(|(range, _)| range.clone()).collect();
        assert_eq!(ranges, [2..4, 4..5, 8..9]);
        assert_eq!(r.styles[1].1.font_weight, Some(FontWeight::BOLD));
        assert_eq!(r.styles[1].1.font_style, Some(FontStyle::Italic));
    }

    #[test]
    fn paragraphs_with_math_become_word_and_formula_pieces() {
        let text = |s: &str| Span::Text(s.into());
        assert!(matches!(
            body(&[text("no math here")], BODY),
            Body::Text { .. }
        ));

        let Body::Flow { pieces, .. } = body(
            &[
                text("Let "),
                Span::Math("x^2".into()),
                text(" be "),
                Span::Emph(vec![text("very big")]),
            ],
            BODY,
        ) else {
            panic!("math should make a flow");
        };
        let shown: Vec<String> = pieces
            .iter()
            .map(|p| match p {
                Piece::Word(r) => r.text.to_string(),
                Piece::Math { latex, .. } => format!("${latex}$"),
            })
            .collect();
        assert_eq!(shown, ["Let ", "$x^2$", " ", "be ", "very ", "big"]);
        // Emphasis carries over to each of its words.
        let Piece::Word(very) = &pieces[4] else {
            panic!()
        };
        assert_eq!(very.styles[0].1.font_style, Some(FontStyle::Italic));
    }

    #[test]
    fn formulas_come_from_every_text_at_its_own_size() {
        let math = |latex: &str| vec![Span::Math(latex.into())];
        let items = [
            Item::Heading {
                level: 2,
                number: None,
                body: body(&math("L_T"), heading_type(2)),
            },
            Item::Paragraph(body(&math("x"), BODY)),
            Item::Note {
                label: "1".into(),
                body: body(&math("x"), SMALL),
            },
            Item::Figure {
                images: Vec::new(),
                caption: body(&math("y"), SMALL),
            },
            Item::Table {
                caption: body(&math("z"), SMALL),
                grids: vec![table_grid(
                    "T#0".into(),
                    &document::Grid {
                        rows: vec![vec![
                            document::Cell {
                                spans: math("x"),
                                ..Default::default()
                            },
                            document::Cell {
                                spans: math("w"),
                                ..Default::default()
                            },
                        ]],
                    },
                    |_| &[],
                )],
            },
            Item::Math {
                latex: "E".into(),
                number: None,
            },
        ];
        let found: Vec<(String, bool, f32)> = formulas(&items)
            .into_iter()
            .map(|f| (f.latex, f.display, f.size))
            .collect();
        let row = |latex: &str, display, size| (latex.to_string(), display, size);
        assert_eq!(
            found,
            [
                row("E", true, 15.),
                row("L_T", false, 18.),
                row("x", false, 15.),
                // The same formula in smaller text gets its own picture, once.
                row("x", false, 13.),
                row("y", false, 13.),
                row("z", false, 13.),
                row("w", false, 13.),
            ]
        );
    }

    #[test]
    fn math_in_the_transformer_footnote_is_rendered() {
        // Footnote 4, just above section 3.2.2: its q, k and q·k = Σ qᵢkᵢ showed as raw LaTeX.
        let html = include_str!("../../document/tests/fixtures/1706.03762v7.html");
        let paper = Paper {
            meta: arxiv::Metadata {
                id: arxiv::parse_id("1706.03762v7").unwrap(),
                title: String::new(),
                authors: Vec::new(),
                abstract_text: String::new(),
                categories: Vec::new(),
                published: String::new(),
                updated: String::new(),
            },
            doc: document::parse_html(html).unwrap(),
        };
        let wanted = formulas(&prepare(&paper));
        assert!(wanted.contains(&FormulaRef {
            latex: r"q\cdot k=\sum_{i=1}^{d_{k}}q_{i}k_{i}".into(),
            display: false,
            size: SMALL.size,
        }));
        // Table 1's cells.
        assert!(wanted.iter().any(|f| f.latex == r"O(n^{2}\cdot d)"));
    }

    #[test]
    fn overlay_merges_marks_into_text_styles() {
        let italic = HighlightStyle {
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        };
        let mark = HighlightStyle {
            background_color: Some(gpui::red()),
            ..Default::default()
        };
        // Italic on 2..6, a mark on 4..9: cut at 2, 4, 6, 9; 4..6 gets both.
        let out = overlay(&[(2..6, italic)], &[(4..9, mark)]);
        let ranges: Vec<_> = out.iter().map(|(r, _)| r.clone()).collect();
        assert_eq!(ranges, [2..4, 4..6, 6..9]);
        assert_eq!(out[1].1.font_style, Some(FontStyle::Italic));
        assert_eq!(out[1].1.background_color, Some(gpui::red()));
        assert_eq!(out[2].1.font_style, None);
        assert_eq!(overlay(&[(2..6, italic)], &[]), [(2..6, italic)]);
    }

    #[test]
    fn a_sentence_has_no_space_around_it() {
        let text = " Ünlike it, 0.5 (Fig. 3) is shown. Two?  Three";
        let found = |at| {
            let (start, end) = sentence_bounds(text, at).unwrap();
            text.chars()
                .skip(start)
                .take(end - start)
                .collect::<String>()
        };
        assert_eq!(found(20), "Ünlike it, 0.5 (Fig. 3) is shown.");
        assert_eq!(
            [found(36), found(42), found(99)],
            ["Two?", "Three", "Three"]
        );
        assert_eq!(sentence_bounds("", 0), None);
        assert_eq!(sentence_bounds("  ", 1), None);
    }

    #[test]
    fn double_click_picks_the_word() {
        let text = "the encoder-decoder (x_1) model";
        assert_eq!(word_bounds(text, 5), Some((4, 11)), "encoder");
        assert_eq!(word_bounds(text, 4), Some((4, 11)), "from its first letter");
        assert_eq!(word_bounds(text, 10), Some((4, 11)), "from its last letter");
        assert_eq!(word_bounds(text, 3), None, "a space is no word");
        assert_eq!(word_bounds(text, 30), Some((26, 31)), "the last word");
    }

    #[gpui::test]
    fn dragging_selects_and_copies_across_blocks(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(Arc::new(Vec::new()), Images::new(), cx).with_texts(vec![
                ("b1".into(), "First block text".into()),
                ("b2".into(), "Second one".into()),
            ])
        });
        let at = |x: f32| gpui::point(px(x), px(10.));
        let down = |x: f32, clicks: usize| MouseDownEvent {
            button: MouseButton::Left,
            position: at(x),
            modifiers: Default::default(),
            click_count: clicks,
            first_mouse: false,
        };
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                // Text reports the pointer on hover; here it's set directly.
                v.pointer.set(Some((0, 6)));
                v.press(&down(100., 1), window, cx);
                v.pointer.set(Some((1, 6)));
                v.drag(
                    &MouseMoveEvent {
                        position: at(300.),
                        pressed_button: Some(MouseButton::Left),
                        ..Default::default()
                    },
                    window,
                    cx,
                );
                v.release(
                    &MouseUpEvent {
                        position: at(300.),
                        ..Default::default()
                    },
                    window,
                    cx,
                );
                assert_eq!(v.selected_text().as_deref(), Some("block text\n\nSecond"));

                // A double-click selects the word under the pointer.
                v.pointer.set(Some((1, 2)));
                v.press(&down(50., 2), window, cx);
                assert_eq!(v.selected_text().as_deref(), Some("Second"));

                // A press away from any text clears the selection instead of using a stale position.
                v.press(&down(400., 1), window, cx);
                assert_eq!(v.selection, None);
            })
        });
    }

    #[test]
    fn selectable_text_sits_where_it_claims_in_its_block() {
        // Every selectable piece's text must be its block's plain text at the piece's offset, or
        // selections, copies and marks land on the wrong words.
        for html in [
            include_str!("../../document/tests/fixtures/1706.03762v7.html"),
            include_str!("../../document/tests/fixtures/2006.11239v2.html"),
            include_str!("../../document/tests/fixtures/2307.09288v2.html"),
            include_str!("../../document/tests/fixtures/2402.08954v1.html"),
        ] {
            let mut paper = crate::contents::tests::paper(0);
            paper.doc = document::parse_html(html).unwrap();
            let items = prepare(&paper);
            let texts = block_texts(&paper);
            assert_eq!(
                items.len(),
                texts.len() + 1,
                "one item per block, after the title"
            );
            for (ix, item) in items.iter().enumerate().skip(1) {
                let (id, plain) = &texts[ix - 1];
                let mut pieces: Vec<(usize, String)> = Vec::new();
                for body in bodies(item) {
                    match body {
                        Body::Text { rich, .. } => {
                            pieces.extend(rich.start.map(|s| (s, rich.text.to_string())))
                        }
                        Body::Flow { pieces: flow, .. } => {
                            for piece in flow {
                                match piece {
                                    Piece::Word(rich) => pieces
                                        .extend(rich.start.map(|s| (s, rich.text.to_string()))),
                                    Piece::Math { latex, start } => {
                                        pieces.extend(start.map(|s| (s, latex.to_string())))
                                    }
                                }
                            }
                        }
                    }
                }
                let mut starts: Vec<usize> = pieces.iter().map(|(s, _)| *s).collect();
                starts.dedup();
                assert_eq!(
                    starts.len(),
                    pieces.len(),
                    "{id}: two pieces claim one offset"
                );
                for (start, text) in pieces {
                    let there: String = plain
                        .chars()
                        .skip(start)
                        .take(text.chars().count())
                        .collect();
                    assert_eq!(there, text, "{id} at {start}");
                }
            }
        }
    }

    #[gpui::test]
    fn real_mouse_events_select_laid_out_text(cx: &mut gpui::TestAppContext) {
        cx.update(bind_keys);
        // Real events over real text layout: nothing here sets the pointer by hand.
        let paper = crate::contents::tests::paper(1);
        let items = Arc::new(prepare(&paper));
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(items, Images::new(), cx).with_texts(block_texts(&paper))
        });
        cx.run_until_parked();
        let first = cx.debug_bounds("text-1-0").expect("S1.p1 is drawn");
        let second = cx.debug_bounds("text-2-0").expect("S1.p2 is drawn");
        let none = Modifiers::none();
        let start = gpui::point(first.left() + px(1.), first.center().y);
        let end = gpui::point(second.right() - px(1.), second.center().y);

        cx.simulate_mouse_move(start, None, none);
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        cx.simulate_mouse_move(end, MouseButton::Left, none);
        cx.simulate_mouse_up(end, MouseButton::Left, none);
        view.read_with(cx, |v, _| {
            assert_eq!(
                v.selected_text().as_deref(),
                Some("Some text.\n\nSome text.")
            );
        });

        // The toolbar's Highlight button marks the selection (the click doesn't clear it first).
        let button = |cx: &mut gpui::VisualTestContext, id: &'static str| {
            cx.debug_bounds(id)
                .unwrap_or_else(|| panic!("{id} is on screen"))
                .center()
        };
        let green = button(cx, "color-1");
        cx.simulate_click(green, none);
        let highlight = button(cx, "tool-highlight");
        cx.simulate_click(highlight, none);
        view.read_with(cx, |v, cx| {
            assert_eq!(marks(v, cx).len(), 1);
            assert_eq!(
                (marks(v, cx)[0].mark, marks(v, cx)[0].color),
                (Mark::Highlight, Color::Green)
            );
        });
        // With nothing selected it turns the highlighter on, and again off.
        cx.simulate_click(highlight, none);
        view.read_with(cx, |v, _| assert_eq!(v.tool, Some(Mark::Highlight)));
        cx.simulate_click(highlight, none);
        view.read_with(cx, |v, _| assert_eq!(v.tool, None));
        // The selected mark gets an Unhighlight button.
        let delete = button(cx, "tool-delete");
        cx.simulate_click(delete, none);
        view.read_with(cx, |v, cx| assert!(marks(v, cx).is_empty()));
        cx.simulate_keystrokes("cmd-z");
        view.read_with(cx, |v, cx| assert_eq!(marks(v, cx).len(), 1));
        cx.simulate_keystrokes("shift-cmd-z");
        view.read_with(cx, |v, cx| assert!(marks(v, cx).is_empty()));
        // Re-select for the steps below.
        cx.simulate_mouse_move(start, None, none);
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        cx.simulate_mouse_move(end, MouseButton::Left, none);
        cx.simulate_mouse_up(end, MouseButton::Left, none);

        // Moving on without a button doesn't drag; a click in the margin clears.
        cx.simulate_mouse_move(start, None, none);
        let margin = gpui::point(px(2.), first.center().y);
        cx.simulate_mouse_move(margin, None, none);
        cx.simulate_click(margin, none);
        view.read_with(cx, |v, _| assert_eq!(v.selection, None));

        // A middle-button drag highlights at once.
        cx.simulate_mouse_move(start, None, none);
        cx.simulate_mouse_down(start, MouseButton::Middle, none);
        cx.simulate_mouse_move(end, MouseButton::Middle, none);
        cx.simulate_mouse_up(end, MouseButton::Middle, none);
        view.read_with(cx, |v, cx| {
            let a = &marks(v, cx)[0];
            assert_eq!(
                (a.from.block.as_str(), a.to.block.as_str()),
                ("S1.p1", "S1.p2")
            );
            assert_eq!(a.mark, Mark::Highlight);
        });
    }

    #[gpui::test]
    fn the_toolbar_fits_beside_both_panels(cx: &mut gpui::TestAppContext) {
        let paper = crate::contents::tests::paper(1);
        let (items, sections) = (Arc::new(prepare(&paper)), contents::sections(&paper.doc));
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(items, Images::new(), cx)
                .with_contents(sections, true)
                .with_texts(block_texts(&paper))
        });
        cx.simulate_resize(gpui::size(px(980.), px(760.)));
        view.update(cx, |v, cx| {
            v.selection = Some(((1, 0), (1, 4)));
            v.mark(Mark::Highlight, cx);
            v.notes_open = true;
        });
        cx.run_until_parked();
        for id in [
            "tool-highlight",
            "tool-underline",
            "color-4",
            "tool-note",
            "tool-delete",
            "tool-notes",
            "tool-shortcuts",
        ] {
            let right = cx.debug_bounds(id).expect(id).right();
            assert!(right <= px(980. - NOTES_WIDTH), "{id} ends at {right}");
        }
    }

    #[gpui::test]
    fn marking_tools_colours_and_deleting(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(Arc::new(Vec::new()), Images::new(), cx).with_texts(vec![
                ("S1.p1".into(), "Attention is all you need".into()),
                ("S1.p2".into(), "The dominant models".into()),
            ])
        });
        let at = |x: f32| gpui::point(px(x), px(10.));
        let down = |x: f32, button| MouseDownEvent {
            button,
            position: at(x),
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        };
        let up = |x: f32, button| MouseUpEvent {
            button,
            position: at(x),
            ..Default::default()
        };
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                let drag = |v: &mut PaperView,
                            from: Position,
                            to: Position,
                            button,
                            window: &mut Window,
                            cx: &mut Context<PaperView>| {
                    v.pointer.set(Some(from));
                    v.press(&down(10., button), window, cx);
                    v.pointer.set(Some(to));
                    v.drag(
                        &MouseMoveEvent {
                            position: at(200.),
                            pressed_button: Some(button),
                            ..Default::default()
                        },
                        window,
                        cx,
                    );
                    v.release(&up(200., button), window, cx);
                };

                // Select "Attention", then highlight it (⌃⌘H / h): anchored to the block id.
                drag(v, (0, 0), (0, 9), MouseButton::Left, window, cx);
                v.mark(Mark::Highlight, cx);
                let a = &marks(v, cx)[0];
                assert_eq!(
                    (a.from.block.as_str(), a.from.offset, a.to.offset),
                    ("S1.p1", 0, 9)
                );
                assert_eq!((a.mark, a.color), (Mark::Highlight, Color::Yellow));
                assert_eq!(v.selection, None, "marking uses up the selection");

                // ⌃⌘3 recolours the selected mark and becomes the colour for the next one.
                v.set_color(Color::Blue, cx);
                assert_eq!(marks(v, cx)[0].color, Color::Blue);

                // With the underliner on (⌥2), a selection is marked as soon as the drag ends.
                v.toggle_tool(Mark::Underline, cx);
                drag(v, (1, 4), (1, 12), MouseButton::Left, window, cx);
                assert_eq!(marks(v, cx).len(), 2);
                assert_eq!(
                    (marks(v, cx)[1].mark, marks(v, cx)[1].color),
                    (Mark::Underline, Color::Blue)
                );

                // Esc turns the tool off first; the next Esc clears the selected mark.
                v.clear_selection(&ClearSelection, window, cx);
                assert_eq!((v.tool, v.selected.is_some()), (None, true));
                v.clear_selection(&ClearSelection, window, cx);
                assert_eq!(v.selected, None);

                // A middle-button drag highlights directly, across blocks.
                drag(v, (0, 13), (1, 3), MouseButton::Middle, window, cx);
                assert_eq!(marks(v, cx)[2].mark, Mark::Highlight);
                assert_eq!(marks(v, cx)[2].to.block, "S1.p2");

                // Clicking inside the first mark selects it; ⌫ deletes it.
                v.pointer.set(Some((0, 4)));
                v.press(&down(50., MouseButton::Left), window, cx);
                v.release(&up(50., MouseButton::Left), window, cx);
                assert_eq!(v.selected, Some(marks(v, cx)[0].id));
                v.delete_annotation(&DeleteAnnotation, window, cx);
                assert_eq!(marks(v, cx).len(), 2);

                // Selecting any of a highlight's text, in either direction, also unhighlights
                // it. Marks that the selection doesn't touch stay.
                v.selection = Some(((0, 20), (0, 15)));
                v.delete_annotation(&DeleteAnnotation, window, cx);
                assert_eq!(marks(v, cx).len(), 1);
                assert_eq!(marks(v, cx)[0].mark, Mark::Underline);
                v.selection = Some(((0, 0), (0, 4)));
                v.delete_annotation(&DeleteAnnotation, window, cx);
                assert_eq!(marks(v, cx).len(), 1);

                // Of a highlight and a question, a selection removes only the highlight.
                let mut question = marks(v, cx)[0].clone();
                question.question = Some(document::Question {
                    text: "Why?".into(),
                    length: Length::Short,
                    answer: Some("Because.".into()),
                });
                let question = v.edit(cx, |doc| doc.add(question));
                let start = v.position(&marks(v, cx)[0].from).unwrap();
                v.selection = Some((start, (start.0, start.1 + 1)));
                v.delete_annotation(&DeleteAnnotation, window, cx);
                let left: Vec<u64> = marks(v, cx).iter().map(|a| a.id).collect();
                assert_eq!(left, [question]);
                // A click and ⌫ delete it, unless it's hidden.
                v.selection = None;
                v.selected = Some(question);
                v.show_marks = false;
                v.delete_annotation(&DeleteAnnotation, window, cx);
                assert_eq!(marks(v, cx).len(), 1);
                v.show_marks = true;
                v.delete_annotation(&DeleteAnnotation, window, cx);
                assert!(marks(v, cx).is_empty());
                v.undo(&Undo, window, cx);
                v.undo(&Undo, window, cx);
                v.selection = Some(((0, 0), (0, 4)));

                // With the shortcut sheet open, Esc only closes the sheet.
                v.shortcuts_open = true;
                v.clear_selection(&ClearSelection, window, cx);
                assert!(!v.shortcuts_open && v.selection.is_some());
                assert!(
                    marks(v, cx)
                        .iter()
                        .all(|a| a.from.offset != 0 || a.from.block != "S1.p1")
                );
            })
        });
    }

    #[gpui::test]
    fn the_place_in_the_paper_survives_a_new_zoom(cx: &mut gpui::TestAppContext) {
        let paper = crate::contents::tests::paper(40);
        let left = ViewState {
            zoom: 4.,
            block: Some("S20.p1".into()),
            offset: 0.5,
            across: 60.,
            contents_open: false,
            notes_open: true,
            ..ViewState::default()
        };
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(Arc::new(prepare(&paper)), Images::new(), cx)
                .with_texts(block_texts(&paper))
                .with_view(&left)
        });
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        view.read_with(cx, |v, _| {
            assert!(v.restore.is_none(), "the block was measured");
            let now = v.view_state();
            assert!((now.offset - 0.5).abs() < 0.01, "{}", now.offset);
            assert_eq!(ViewState { offset: 0.5, ..now }, left);
        });
    }

    /// A paper with a lot of math in an 800 px wide view, scrolled down.
    fn long_paper(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<PaperView>, &mut gpui::VisualTestContext) {
        let mut paper = crate::contents::tests::paper(0);
        let html = include_str!("../../document/tests/fixtures/2006.11239v2.html");
        paper.doc = document::parse_html(html).unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(Arc::new(prepare(&paper)), Images::new(), cx)
                .with_texts(block_texts(&paper))
        });
        cx.simulate_resize(gpui::size(px(800.), px(700.)));
        cx.run_until_parked();
        view.update(cx, |v, cx| v.go_to(30, cx));
        cx.run_until_parked();
        (view, cx)
    }

    #[gpui::test]
    fn the_word_under_the_pointer_stays_put(cx: &mut gpui::TestAppContext) {
        let (view, cx) = long_paper(cx);
        cx.simulate_resize(gpui::size(px(1400.), px(700.)));
        cx.run_until_parked();
        let items = view.read_with(cx, |v, _| v.items.clone());
        let words = items.iter().enumerate().skip(1).flat_map(|(item, body)| {
            let pieces = match body {
                Item::Paragraph(Body::Flow { pieces, .. }) => pieces.as_slice(),
                _ => &[],
            };
            pieces.iter().filter_map(move |piece| match piece {
                Piece::Word(word) => Some(format!("text-{}-{}", item - 1, word.start?)),
                Piece::Math { .. } => None,
            })
        });
        // A word near the right edge of the column, which goes from 360 to 1040 px.
        let at = gpui::point(px(980.), px(400.));
        let found = words.filter_map(|word| {
            let word: &'static str = word.leak();
            Some((word, cx.debug_bounds(word)?.center()))
        });
        let far = |place: Point<Pixels>| (place - at).magnitude();
        let found: Vec<_> = found.collect();
        let nearest = found.iter().min_by(|a, b| far(a.1).total_cmp(&far(b.1)));
        let &(word, at) = nearest.expect("a word is in view");
        assert!(at.x > px(900.), "{at:?}");

        // The column fits up to 205 %. In the first one, 110 % isn't drawn before 150 % comes.
        for scales in [&[1.1, 1.5][..], &[4.], &[3.], &[1.25], &[0.67], &[1.]] {
            for &scale in scales {
                view.update(cx, |v, cx| v.zoom_to(scale, Some(at), cx));
            }
            cx.run_until_parked();
            let now = cx.debug_bounds(word).expect("still in view").center();
            let off = now - at;
            assert!(off.y.abs() < px(2.), "{off:?} at {scales:?}");
            // Below 100 %, the column is centred.
            if scales != [0.67] {
                assert!(off.x.abs() < px(2.), "{off:?} at {scales:?}");
            }
        }
    }

    #[gpui::test]
    fn scrolling_sideways_reaches_the_columns_edges(cx: &mut gpui::TestAppContext) {
        let (view, cx) = long_paper(cx);
        let scroll = |distance: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_event(ScrollEvent {
                position: gpui::point(px(400.), px(400.)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(distance), px(0.))),
                ..Default::default()
            });
            view.read_with(cx, |v, _| v.across.to_screen(0.))
        };
        // The view is 800 px wide, so the whole column fits.
        assert_eq!(scroll(-90., cx), 0.);
        // At 110 %, it still fits. It stays where zooming put it, and doesn't scroll.
        view.update(cx, |v, cx| {
            v.zoom_to(1.1, Some(gpui::point(px(600.), px(400.))), cx)
        });
        cx.run_until_parked();
        let zoomed = scroll(0., cx);
        assert!((zoomed + 20.).abs() < 0.01, "{zoomed}");
        assert_eq!(scroll(-90., cx), zoomed);
        view.update(cx, |v, cx| v.zoom_to(1., None, cx));
        cx.run_until_parked();
        // At 115 %, it's 782 px wide and still fits, but zooming around a point 250 px left of the
        // middle moves it 37.5 px, which hides 28.5 px on the right. That can be scrolled back,
        // and then scrolling stops again.
        let at = Some(gpui::point(px(150.), px(400.)));
        view.update(cx, |v, cx| v.zoom_to(1.15, at, cx));
        cx.run_until_parked();
        for expected in [17.5, -2.5, -2.5] {
            let now = scroll(-20., cx);
            assert!((now - expected).abs() < 0.01, "{now}, not {expected}");
        }
        view.update(cx, |v, cx| v.zoom_to(1., None, cx));
        cx.run_until_parked();
        // At 200 %, the column is 1360 px wide, so each side has 280 px more, and then the same
        // 60 px gap as at 100 %.
        view.update(cx, |v, cx| v.zoom_to(2., None, cx));
        cx.run_until_parked();
        assert_eq!(scroll(-90., cx), -90.);
        assert_eq!(scroll(-900., cx), -340.);
        assert_eq!(scroll(900., cx), 340.);
        // The Notes panel makes the view 280 px narrower, so there's more to scroll, but no gap.
        view.update(cx, |v, cx| {
            v.notes_open = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(scroll(900., cx), 420.);
        view.update(cx, |v, cx| {
            v.notes_open = false;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.across.to_screen(0.)), 340.);
    }

    #[gpui::test]
    fn notes_are_written_saved_and_cancelled(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(Arc::new(Vec::new()), Images::new(), cx)
                .with_texts(vec![("S1.p1".into(), "Attention is all you need".into())])
        });
        // ⌃⌘N on a selection highlights it and opens its note in the Notes panel.
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.selection = Some(((0, 0), (0, 9)));
                v.add_note(&AddNote, window, cx);
                assert_eq!(marks(v, cx).len(), 1);
                assert!(v.notes_open && v.editing.is_some());
                assert!(v.is_typing(window, cx), "the note field has the keyboard");
            })
        });
        let field = view.read_with(cx, |v, _| v.note_field.as_ref().unwrap().0.clone());
        let send = |cx: &mut gpui::VisualTestContext, text: &str, event: FieldEvent| {
            cx.update(|_, cx| {
                field.update(cx, |f, cx| {
                    f.set_text(text.to_string(), cx);
                    cx.emit(event);
                });
            });
        };
        // Return saves the note and gives the keyboard back to the paper.
        send(cx, "  the key idea  ", FieldEvent::Submitted);
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                assert_eq!(marks(v, cx)[0].note.as_deref(), Some("the key idea"));
                assert!(v.editing.is_none() && !v.is_typing(window, cx));
                // Editing again starts from the saved note; Esc keeps it unchanged.
                let id = marks(v, cx)[0].id;
                v.edit_note(id, window, cx);
                assert_eq!(field.read(cx).text(), "the key idea");
            })
        });
        send(cx, "discarded", FieldEvent::Cancelled);
        view.read_with(cx, |v, cx| {
            assert_eq!(marks(v, cx)[0].note.as_deref(), Some("the key idea"));
            assert!(v.editing.is_none());
        });
    }

    #[test]
    fn merged_cells_take_their_slots() {
        let cell = |colspan, rowspan| document::Cell {
            colspan,
            rowspan,
            ..Default::default()
        };
        // | A (2 rows) | B | C     |      row 0
        // |            | D (2 cols) |     row 1: D starts after A's slot
        // | E | F | G |                   row 2
        let rows = vec![
            vec![cell(1, 2), cell(1, 1), cell(1, 1)],
            vec![cell(2, 1)],
            vec![cell(1, 1), cell(1, 1), cell(1, 1)],
        ];
        let (columns, slots) = place(&rows);
        assert_eq!(columns, 3);
        assert_eq!(
            slots,
            [(0, 0), (0, 1), (0, 2), (1, 1), (2, 0), (2, 1), (2, 2)]
        );
    }

    #[test]
    fn figure_format_comes_from_the_bytes() {
        let format = |src: &str, bytes: &[u8]| figure_image(src, bytes.to_vec()).map(|i| i.format);
        assert_eq!(format("x.bin", b"\x89PNG\r\n"), Some(ImageFormat::Png));
        assert_eq!(
            format("x.png", &[0xff, 0xd8, 0xff, 0xe0]),
            Some(ImageFormat::Jpeg)
        );
        assert_eq!(format("x", b"RIFF\0\0\0\0WEBPVP8"), Some(ImageFormat::Webp));
        assert_eq!(format("x", b"  <svg xmlns=..."), Some(ImageFormat::Svg));
        assert_eq!(format("figure.JPG", b"????"), Some(ImageFormat::Jpeg));
        assert_eq!(format("figure.eps", b"%!PS"), None);
    }

    #[test]
    fn figure_srcs_are_unique_in_reading_order() {
        let figure = |srcs: &[&str]| Item::Figure {
            images: srcs
                .iter()
                .map(|s| Figure {
                    src: s.to_string(),
                    width: None,
                    height: None,
                })
                .collect(),
            caption: body(&[], SMALL),
        };
        let items = [
            figure(&["b", "a"]),
            Item::Paragraph(body(&[], BODY)),
            figure(&["a", "c"]),
        ];
        assert_eq!(figure_srcs(&items), ["b", "a", "c"]);
    }

    #[test]
    fn figures_fit_the_column() {
        assert_eq!(
            display_size(Some(912), Some(1344)),
            (680., 680. * 1344. / 912.)
        );
        assert_eq!(display_size(Some(300), Some(100)), (300., 100.));
        assert_eq!(display_size(None, None), (680., 510.));
    }

    #[test]
    fn figures_fit_their_box_without_empty_bands() {
        let pad = 2. * FIGURE_PAD;
        // Same aspect: fills the box less the margin.
        assert_eq!(fit((308., 208.), (600., 400.)), Some((300., 200.)));
        // A square image in a tall box (declared 188×402): square, not 402 tall.
        assert_eq!(
            fit((188., 402.), (678., 678.)),
            Some((188. - pad, 188. - pad))
        );
        // A wide image in a square box.
        assert_eq!(fit((408., 408.), (800., 200.)), Some((400., 100.)));
        assert_eq!(fit((300., 200.), (0., 0.)), None);
    }

    /// A 4×4 transparent PNG.
    pub const SQUARE_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x04, 0x08, 0x06, 0x00, 0x00, 0x00, 0xa9,
        0xf1, 0x9e, 0x7e, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60,
        0xa0, 0x1c, 0x00, 0x00, 0x00, 0x44, 0x00, 0x01, 0xd7, 0xe3, 0x48, 0xfd, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    struct OneFigure {
        figure: Figure,
        images: Images,
    }

    impl Render for OneFigure {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = Theme::for_window(window);
            div().child(figure_box(
                &self.figure,
                &self.images,
                1.,
                theme,
                window,
                cx,
            ))
        }
    }

    #[gpui::test]
    fn a_decoded_figure_sits_on_a_card_of_its_own_size(cx: &mut gpui::TestAppContext) {
        let src = "https://arxiv.org/html/x/square.png".to_string();
        let image = figure_image(&src, SQUARE_PNG.to_vec()).unwrap();
        let figure = Figure {
            src: src.clone(),
            width: Some(188),
            height: Some(402),
        };
        let images = Images::from([(src, image)]);
        let (_, cx) = cx.add_window_view(|_, _| OneFigure { figure, images });
        cx.run_until_parked();
        let card = cx
            .debug_bounds("figure-card")
            .expect("decoded figure shows a card");
        // The square image's card, centred in the declared 188×402 box: no white bands.
        assert_eq!(card.size, gpui::size(px(188.), px(188.)));
        assert_eq!(card.origin.y, px((402. - 188.) / 2.));
    }
}
