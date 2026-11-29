//! The paper as a centered, scrolling reading column. Depends only on the IR.
//!
//! [`prepare`] turns the paper into display items once per open, off the UI thread; rendering
//! only lays out the blocks near the viewport (gpui's virtualized `list`).

use std::{collections::HashMap, ops::Range, sync::Arc};

use document::{BlockKind, Span};
use gpui::{
    AnyElement, App, Context, FontStyle, FontWeight, HighlightStyle, Image, ImageFormat,
    ImageSource, ListAlignment, ListOffset, ListState, ObjectFit, SharedString, StyledImage,
    StyledText, UnderlineStyle, Window, div, img, list, prelude::*, px, relative,
};
use store::Paper;

use crate::theme::Theme;

const COLUMN_WIDTH: f32 = 680.;
#[cfg(not(target_family = "wasm"))]
const MONO_FONT: &str = "Menlo";
/// The browser has no system fonts; the web build bundles Lilex (see `main.rs`).
#[cfg(target_family = "wasm")]
const MONO_FONT: &str = "Lilex";

/// Text with its inline styling, ready for a `StyledText`.
pub struct Rich {
    text: SharedString,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    /// Ranges shown in the monospace font (math, as raw LaTeX in Phase 1).
    mono: Vec<Range<usize>>,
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

pub fn formula_key(latex: &str, display: bool) -> String {
    format!("{}:{latex}", if display { "display" } else { "inline" })
}

/// Each display equation's LaTeX once, in reading order.
pub fn display_formulas(items: &[Item]) -> Vec<String> {
    let mut latexes: Vec<String> = Vec::new();
    for item in items {
        if let Item::Math { latex, .. } = item
            && !latexes.iter().any(|l| l == latex.as_ref())
        {
            latexes.push(latex.to_string());
        }
    }
    latexes
}

/// The text of a paragraph or list item.
pub enum Body {
    /// No math: one styled text, laid out by gpui's text system.
    Text(Rich),
    /// Has inline math: words and formulas as pieces that wrap like a line of text (gpui text
    /// can't hold images).
    Flow(Vec<Piece>),
}

pub enum Piece {
    /// One word with its trailing space, styled.
    Word(Rich),
    /// An inline formula's LaTeX; drawn rendered once ready, else as LaTeX text.
    Math(SharedString),
}

fn body(spans: &[Span]) -> Body {
    if !has_math(spans) {
        return Body::Text(rich(spans));
    }
    let mut pieces = Vec::new();
    collect_pieces(spans, HighlightStyle::default(), &mut pieces);
    Body::Flow(pieces)
}

fn has_math(spans: &[Span]) -> bool {
    spans.iter().any(|span| match span {
        Span::Math(_) => true,
        Span::Emph(inner) | Span::Strong(inner) => has_math(inner),
        _ => false,
    })
}

fn collect_pieces(spans: &[Span], style: HighlightStyle, out: &mut Vec<Piece>) {
    let words = |text: &str, style: HighlightStyle, out: &mut Vec<Piece>| {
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
                mono: Vec::new(),
            }));
        }
    };
    for span in spans {
        match span {
            Span::Text(t) => words(t, style, out),
            Span::Math(latex) => out.push(Piece::Math(latex.clone().into())),
            Span::Cite { text, .. } | Span::Ref { text, .. } | Span::Url { text, .. } => {
                words(text, link_style(style), out)
            }
            Span::Emph(inner) => {
                let italic = HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..style
                };
                collect_pieces(inner, italic, out)
            }
            Span::Strong(inner) => {
                let bold = HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..style
                };
                collect_pieces(inner, bold, out)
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

/// Each inline formula's LaTeX once, in reading order.
pub fn inline_formulas(items: &[Item]) -> Vec<String> {
    let mut latexes: Vec<String> = Vec::new();
    for item in items {
        if let Item::Paragraph(Body::Flow(pieces))
        | Item::Bullet {
            body: Body::Flow(pieces),
            ..
        } = item
        {
            for piece in pieces {
                if let Piece::Math(latex) = piece
                    && !latexes.iter().any(|l| l == latex.as_ref())
                {
                    latexes.push(latex.to_string());
                }
            }
        }
    }
    latexes
}

pub enum Item {
    Title {
        title: SharedString,
        authors: SharedString,
    },
    Heading {
        level: u8,
        rich: Rich,
    },
    Paragraph(Body),
    Bullet {
        depth: u8,
        marker: SharedString,
        body: Body,
    },
    Figure {
        images: Vec<Figure>,
        caption: Rich,
    },
    Table {
        caption: Rich,
        rows: Option<Vec<Vec<Rich>>>,
    },
    Math {
        latex: SharedString,
        number: Option<SharedString>,
    },
    Note {
        label: SharedString,
        rich: Rich,
    },
}

/// One display item per block, plus the title. Call it off the UI thread.
pub fn prepare(paper: &Paper) -> Vec<Item> {
    let mut items = vec![Item::Title {
        title: paper.meta.title.clone().into(),
        authors: paper.meta.authors.join(", ").into(),
    }];
    items.extend(paper.doc.blocks.iter().map(|block| {
        match &block.kind {
            BlockKind::Heading {
                level,
                number,
                spans,
            } => {
                let mut all = number
                    .iter()
                    .map(|n| Span::Text(format!("{n}  ")))
                    .collect::<Vec<_>>();
                all.extend(spans.iter().cloned());
                Item::Heading {
                    level: *level,
                    rich: rich(&all),
                }
            }
            BlockKind::Paragraph(spans) => Item::Paragraph(body(spans)),
            BlockKind::ListItem {
                depth,
                marker,
                spans,
            } => Item::Bullet {
                depth: *depth,
                marker: marker.clone().into(),
                body: body(spans),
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
                caption: rich(caption),
            },
            BlockKind::Table { caption, rows } => Item::Table {
                caption: rich(caption),
                rows: rows.as_ref().map(|rows| {
                    rows.iter()
                        .map(|r| r.iter().map(|c| rich(c)).collect())
                        .collect()
                }),
            },
            BlockKind::DisplayMath { latex, number } => Item::Math {
                latex: latex.clone().into(),
                number: number.clone().map(Into::into),
            },
            BlockKind::Footnote { mark, spans } => Item::Note {
                label: mark.clone().into(),
                rich: rich(spans),
            },
            BlockKind::Reference { label, spans } => Item::Note {
                label: label.clone().into(),
                rich: rich(spans),
            },
        }
    }));
    items
}

fn rich(spans: &[Span]) -> Rich {
    let mut out = Rich {
        text: SharedString::default(),
        styles: Vec::new(),
        mono: Vec::new(),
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
        let (leaf, leaf_style, mono) = match span {
            Span::Text(t) => (t.as_str(), style, false),
            Span::Math(latex) => (latex.as_str(), style, true),
            Span::Cite { text: t, .. } | Span::Ref { text: t, .. } | Span::Url { text: t, .. } => {
                (t.as_str(), link, false)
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
            out.styles.push((range.clone(), leaf_style));
        }
        if mono {
            out.mono.push(range);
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

pub struct PaperView {
    items: Arc<Vec<Item>>,
    /// Text zoom, 1.0 = default size.
    zoom: f32,
    /// Figures loaded from the cache; the rest show placeholders until downloaded.
    images: Arc<Images>,
    formulas: Arc<Formulas>,
    list: ListState,
}

impl PaperView {
    pub fn new(items: Arc<Vec<Item>>, images: Images) -> Self {
        let list = ListState::new(items.len(), ListAlignment::Top, px(1000.));
        Self {
            items,
            zoom: 1.0,
            images: Arc::new(images),
            formulas: Arc::default(),
            list,
        }
    }

    pub fn zoom_level(&self) -> f32 {
        self.zoom
    }

    /// `None` resets to the default size.
    pub fn zoom(&mut self, step: Option<f32>, cx: &mut Context<Self>) {
        let zoom = step.map_or(1.0, |step| (self.zoom + step).clamp(0.6, 2.0));
        if zoom != self.zoom {
            self.zoom = zoom;
            // Every block's height changes with the text size.
            self.list.remeasure();
            cx.notify();
        }
    }

    pub fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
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
        self.list.scroll_by(distance);
        cx.notify();
        self.list.is_scrolled_to_end() == Some(true)
    }

    pub fn formula_ready(&mut self, key: String, formula: Formula, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.formulas).insert(key, formula);
        cx.notify();
    }

    pub fn figure_ready(&mut self, src: String, image: Arc<Image>, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.images).insert(src, image);
        cx.notify();
    }
}

impl Render for PaperView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.items.clone();
        let images = self.images.clone();
        let formulas = self.formulas.clone();
        let zoom = self.zoom;
        list(self.list.clone(), move |ix, window, cx| {
            let theme = Theme::for_window(window);
            let metrics = Metrics::for_window(window, zoom);
            div()
                .w_full()
                .flex()
                .justify_center()
                .px_8()
                .child(div().w(px(COLUMN_WIDTH)).max_w_full().child(render_item(
                    &items[ix], &images, &formulas, theme, metrics, window, cx,
                )))
                .into_any_element()
        })
        .size_full()
    }
}

fn styled(rich: &Rich) -> StyledText {
    StyledText::new(rich.text.clone())
        .with_highlights(rich.styles.iter().cloned())
        .with_font_family_overrides(rich.mono.iter().map(|r| (r.clone(), MONO_FONT.into())))
}

/// Body text geometry: where gpui puts the baseline in a line box, so inline formulas can sit on it.
#[derive(Clone, Copy)]
struct Metrics {
    zoom: f32,
    line_height: f32,
    /// From the top of a text line box to its baseline.
    baseline: f32,
}

impl Metrics {
    fn for_window(window: &Window, zoom: f32) -> Self {
        let size = px(BODY_SIZE * zoom);
        let line_height = BODY_SIZE * zoom * LINE_HEIGHT;
        let text_system = window.text_system();
        let font = text_system.resolve_font(&window.text_style().font());
        let ascent = text_system.ascent(font, size).as_f32();
        let descent = text_system.descent(font, size).as_f32();
        // As gpui's line painter does: padding split evenly above and below the glyphs.
        let baseline = (line_height - ascent - descent) / 2. + ascent;
        Self {
            zoom,
            line_height,
            baseline,
        }
    }
}

pub const BODY_SIZE: f32 = 15.;
const LINE_HEIGHT: f32 = 1.55;

fn render_item(
    item: &Item,
    images: &Images,
    formulas: &Formulas,
    theme: Theme,
    metrics: Metrics,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let zoom = metrics.zoom;
    let block = div()
        .pb(px(14.))
        .text_size(px(BODY_SIZE * zoom))
        .line_height(relative(LINE_HEIGHT));
    match item {
        Item::Title { title, authors } => block
            .pt(px(40.))
            .pb(px(28.))
            .child(
                div()
                    .text_size(px(26. * zoom))
                    .line_height(relative(1.25))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.clone()),
            )
            .child(div().pt_2().text_color(theme.muted).child(authors.clone()))
            .into_any_element(),
        Item::Heading { level, rich } => {
            let size = match level {
                1 => 21.,
                2 => 18.,
                _ => 16.,
            };
            block
                .pt(px(if *level == 1 { 18. } else { 8. }))
                .text_size(px(size * zoom))
                .line_height(relative(1.3))
                .font_weight(FontWeight::SEMIBOLD)
                .child(styled(rich))
                .into_any_element()
        }
        Item::Paragraph(body) => block
            .child(render_body(body, formulas, metrics))
            .into_any_element(),
        Item::Bullet {
            depth,
            marker,
            body,
        } => block
            .pl(px(f32::from(*depth) * 22.))
            .flex()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .min_w(px(18.))
                    .text_color(theme.muted)
                    .child(marker.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(render_body(body, formulas, metrics)),
            )
            .into_any_element(),
        Item::Figure {
            images: parts,
            caption,
        } => block
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .children(
                parts
                    .iter()
                    .map(|figure| figure_box(figure, images, theme, window, cx)),
            )
            .child(
                div()
                    .text_size(px(13. * zoom))
                    .text_color(theme.muted)
                    .child(styled(caption)),
            )
            .into_any_element(),
        Item::Table { caption, rows } => {
            let grid = match rows {
                None => div()
                    .p_3()
                    .text_size(px(13. * zoom))
                    .text_color(theme.muted)
                    .bg(theme.surface)
                    .rounded_md()
                    .child("This table is too complex to show here. See the paper on arXiv.")
                    .into_any_element(),
                Some(rows) => div()
                    .flex()
                    .flex_col()
                    .text_size(px(13. * zoom))
                    .children(rows.iter().map(|row| {
                        div()
                            .flex()
                            .border_b_1()
                            .border_color(theme.divider)
                            .children(row.iter().map(|cell| {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px_1()
                                    .py(px(3.))
                                    .child(styled(cell))
                            }))
                    }))
                    .into_any_element(),
            };
            block
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(13. * zoom))
                        .text_color(theme.muted)
                        .child(styled(caption)),
                )
                .child(grid)
                .into_any_element()
        }
        Item::Math { latex, number } => block
            .flex()
            .items_center()
            .gap_3()
            .child(match formulas.get(&formula_key(latex, true)) {
                Some(formula) => display_formula(formula, zoom),
                None => div()
                    .flex_1()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(theme.surface)
                    .font_family(MONO_FONT)
                    .text_size(px(13. * zoom))
                    .child(latex.clone())
                    .into_any_element(),
            })
            .children(
                number
                    .clone()
                    .map(|n| div().text_color(theme.muted).child(n)),
            )
            .into_any_element(),
        Item::Note { label, rich } => block
            .flex()
            .gap_2()
            .text_size(px(13. * zoom))
            .child(
                div()
                    .flex_none()
                    .text_color(theme.muted)
                    .child(label.clone()),
            )
            .child(div().flex_1().min_w_0().child(styled(rich)))
            .into_any_element(),
    }
}

fn render_body(body: &Body, formulas: &Formulas, metrics: Metrics) -> AnyElement {
    match body {
        Body::Text(rich) => styled(rich).into_any_element(),
        Body::Flow(pieces) => flow(pieces, formulas, metrics),
    }
}

/// Words and inline formulas wrapped like a line of text. Every piece hangs its baseline on the
/// bottom of its flex line (a negative bottom margin of its depth below the baseline), so text
/// and formulas share one baseline; the gap between lines then makes room for the deepest part.
fn flow(pieces: &[Piece], formulas: &Formulas, metrics: Metrics) -> AnyElement {
    let text_depth = metrics.line_height - metrics.baseline;
    let mut deepest = text_depth;
    let children: Vec<AnyElement> = pieces
        .iter()
        .map(|piece| match piece {
            Piece::Word(rich) => div()
                .mb(px(-text_depth))
                .child(styled(rich))
                .into_any_element(),
            Piece::Math(latex) => match formulas.get(&formula_key(latex, false)) {
                Some(formula) => {
                    let scale = BODY_SIZE * metrics.zoom / formula.size;
                    let (width, height) = (formula.width * scale, formula.height * scale);
                    let depth = (formula.height - formula.baseline) * scale;
                    deepest = deepest.max(depth);
                    img(ImageSource::Image(formula.image.clone()))
                        .w(px(width))
                        .h(px(height))
                        .mb(px(-depth))
                        .into_any_element()
                }
                None => div()
                    .mb(px(-text_depth))
                    .font_family(MONO_FONT)
                    .child(format!("{latex} "))
                    .into_any_element(),
            },
        })
        .collect();
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap_y(px(deepest))
        .pb(px(deepest))
        .children(children)
        .into_any_element()
}

/// A display equation, centred; scaled down to fit the column if it's wider (numbers stay visible).
fn display_formula(formula: &Formula, zoom: f32) -> AnyElement {
    let room = COLUMN_WIDTH - 48.;
    let scale = (BODY_SIZE * zoom / formula.size).min(room / formula.width.max(1.));
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .justify_center()
        .child(
            img(ImageSource::Image(formula.image.clone()))
                .w(px(formula.width * scale))
                .h(px(formula.height * scale))
                .object_fit(ObjectFit::Contain),
        )
        .into_any_element()
}

/// Margin of the white card around a figure image.
const FIGURE_PAD: f32 = 4.;

/// The figure on a white card fitted inside a box of the page's aspect ratio, or that box in the
/// theme's colour while the figure downloads or decodes. The box keeps the list height steady.
fn figure_box(
    figure: &Figure,
    images: &Images,
    theme: Theme,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (width, height) = display_size(figure.width, figure.height);
    let frame = div().w(px(width)).h(px(height));
    // Decoded once by gpui's asset cache, which redraws this view when it's ready.
    let decoded = images
        .get(&figure.src)
        .and_then(|image| image.clone().use_render_image(window, cx));
    let fitted = decoded.as_ref().and_then(|image| {
        let size = image.size(0);
        fit((width, height), (size.width.0 as f32, size.height.0 as f32))
    });
    let (Some(image), Some((w, h))) = (decoded, fitted) else {
        return frame.rounded_md().bg(theme.surface).into_any_element();
    };
    frame
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .debug_selector(|| "figure-card".into())
                .p(px(FIGURE_PAD))
                .rounded(px(FIGURE_PAD))
                .bg(theme.figure_paper)
                .child(img(ImageSource::Render(image)).w(px(w)).h(px(h))),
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
mod tests {
    use super::*;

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
        assert_eq!(r.mono, vec![5..8_usize]);
    }

    #[test]
    fn paragraphs_with_math_become_word_and_formula_pieces() {
        let text = |s: &str| Span::Text(s.into());
        assert!(matches!(body(&[text("no math here")]), Body::Text(_)));

        let Body::Flow(pieces) = body(&[
            text("Let "),
            Span::Math("x^2".into()),
            text(" be "),
            Span::Emph(vec![text("very big")]),
        ]) else {
            panic!("math should make a flow");
        };
        let shown: Vec<String> = pieces
            .iter()
            .map(|p| match p {
                Piece::Word(r) => r.text.to_string(),
                Piece::Math(l) => format!("${l}$"),
            })
            .collect();
        assert_eq!(shown, ["Let ", "$x^2$", " ", "be ", "very ", "big"]);
        // Emphasis carries over to each of its words.
        let Piece::Word(very) = &pieces[4] else {
            panic!()
        };
        assert_eq!(very.styles[0].1.font_style, Some(FontStyle::Italic));
        assert_eq!(
            inline_formulas(&[Item::Paragraph(body(&[Span::Math("x^2".into())]))]),
            ["x^2"]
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
            caption: rich(&[]),
        };
        let items = [
            figure(&["b", "a"]),
            Item::Paragraph(body(&[])),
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
    const SQUARE_PNG: &[u8] = &[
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
            div().child(figure_box(&self.figure, &self.images, theme, window, cx))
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
