//! The paper as a centered, scrolling reading column. Depends only on the IR.
//!
//! [`prepare`] turns the paper into display items once per open, off the UI thread; rendering
//! only lays out the blocks near the viewport (gpui's virtualized `list`).

use std::{collections::HashSet, ops::Range, path::Path, sync::Arc};

use document::{BlockKind, Span};
use gpui::{
    AnyElement, Context, FontStyle, FontWeight, HighlightStyle, ImageSource, ListAlignment,
    ListOffset, ListState, SharedString, StyledImage, StyledText, UnderlineStyle, Window, div, img,
    list, prelude::*, px, relative,
};
use store::{Paper, Store};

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

/// One image of a figure: where it lives on arXiv and where its local copy goes.
pub struct Figure {
    pub src: String,
    pub path: Arc<Path>,
    width: Option<u32>,
    height: Option<u32>,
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
    Paragraph(Rich),
    Bullet {
        depth: u8,
        marker: SharedString,
        rich: Rich,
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
pub fn prepare(paper: &Paper, store: &Store) -> Vec<Item> {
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
            BlockKind::Paragraph(spans) => Item::Paragraph(rich(spans)),
            BlockKind::ListItem {
                depth,
                marker,
                spans,
            } => Item::Bullet {
                depth: *depth,
                marker: marker.clone().into(),
                rich: rich(spans),
            },
            BlockKind::Figure { images, caption } => Item::Figure {
                images: images
                    .iter()
                    .map(|image| Figure {
                        src: image.src.clone(),
                        path: figure_file(store, &paper.meta.id, &image.src).into(),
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
    let link = HighlightStyle {
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            ..Default::default()
        }),
        ..style
    };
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

#[cfg(not(target_family = "wasm"))]
fn figure_file(store: &Store, id: &arxiv::ArxivId, src: &str) -> std::path::PathBuf {
    store.figure_path(id, src)
}

/// The browser loads figures by URL, so there's no file.
#[cfg(target_family = "wasm")]
fn figure_file(_: &Store, _: &arxiv::ArxivId, _: &str) -> std::path::PathBuf {
    std::path::PathBuf::new()
}

/// The figures whose files are already on disk. Does file I/O: call it off the UI thread.
pub fn saved_figures(items: &[Item]) -> HashSet<Arc<Path>> {
    figures(items)
        .filter(|f| f.path.is_file())
        .map(|f| f.path.clone())
        .collect()
}

pub fn figures(items: &[Item]) -> impl Iterator<Item = &Figure> {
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
    /// Figures with a local file; the rest show placeholders until downloaded.
    saved: Arc<HashSet<Arc<Path>>>,
    list: ListState,
}

impl PaperView {
    pub fn new(items: Arc<Vec<Item>>, saved: HashSet<Arc<Path>>) -> Self {
        let list = ListState::new(items.len(), ListAlignment::Top, px(1000.));
        Self {
            items,
            zoom: 1.0,
            saved: Arc::new(saved),
            list,
        }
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

    pub fn figure_saved(&mut self, path: Arc<Path>, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.saved).insert(path);
        cx.notify();
    }
}

impl Render for PaperView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.items.clone();
        let saved = self.saved.clone();
        let zoom = self.zoom;
        list(self.list.clone(), move |ix, window, _cx| {
            let theme = Theme::for_window(window);
            div()
                .w_full()
                .flex()
                .justify_center()
                .px_8()
                .child(
                    div()
                        .w(px(COLUMN_WIDTH))
                        .max_w_full()
                        .child(render_item(&items[ix], &saved, theme, zoom)),
                )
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

fn render_item(item: &Item, saved: &HashSet<Arc<Path>>, theme: Theme, zoom: f32) -> AnyElement {
    let block = div()
        .pb(px(14.))
        .text_size(px(15. * zoom))
        .line_height(relative(1.55));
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
        Item::Paragraph(rich) => block.child(styled(rich)).into_any_element(),
        Item::Bullet {
            depth,
            marker,
            rich,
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
            .child(div().flex_1().min_w_0().child(styled(rich)))
            .into_any_element(),
        Item::Figure { images, caption } => block
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .children(
                images
                    .iter()
                    .map(|figure| figure_image(figure, saved, theme)),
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
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(theme.surface)
                    .font_family(MONO_FONT)
                    .text_size(px(13. * zoom))
                    .child(latex.clone()),
            )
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

/// The figure from its local file (decoded off the UI thread by gpui), or a box of its aspect
/// ratio while it downloads.
fn figure_image(figure: &Figure, saved: &HashSet<Arc<Path>>, theme: Theme) -> AnyElement {
    let (width, height) = display_size(figure.width, figure.height);
    let placeholder = move || {
        div()
            .w(px(width))
            .h(px(height))
            .rounded_md()
            .bg(theme.surface)
            .into_any_element()
    };
    // In the browser figures load straight from arXiv (its images allow CORS); natively they
    // load from the cache once downloaded.
    #[cfg(target_family = "wasm")]
    let source = {
        let _ = saved;
        ImageSource::from(figure.src.clone())
    };
    #[cfg(not(target_family = "wasm"))]
    let source = {
        if !saved.contains(&figure.path) {
            return placeholder();
        }
        ImageSource::from(figure.path.clone())
    };
    img(source)
        .w(px(width))
        .h(px(height))
        .with_loading(placeholder)
        .with_fallback(placeholder)
        .into_any_element()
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
    fn saved_figures_are_the_ones_on_disk() {
        use arxiv::{Metadata, parse_id};
        use document::{Block, Document, Image};
        let image = |name: &str| Image {
            src: format!("https://arxiv.org/html/2402.08954v1/{name}"),
            width: None,
            height: None,
        };
        let meta = Metadata {
            id: parse_id("2402.08954v1").unwrap(),
            title: String::new(),
            authors: vec![],
            abstract_text: String::new(),
            categories: vec![],
            published: String::new(),
            updated: String::new(),
        };
        let figure = Block {
            id: "S1.F1".into(),
            kind: BlockKind::Figure {
                images: vec![image("a.png"), image("b.png")],
                caption: vec![],
            },
        };
        let paper = Paper {
            meta,
            doc: Document {
                blocks: vec![figure],
            },
        };
        let dir = std::env::temp_dir().join(format!("arxiv-figs-{}", std::process::id()));
        let store = Store::at(&dir);
        crate::tokio_bridge::block_on(store.write_figure(
            &paper.meta.id,
            &image("a.png").src,
            b"png",
        ))
        .unwrap();

        let items = prepare(&paper, &store);
        let saved = saved_figures(&items);
        let all: Vec<_> = figures(&items).map(|f| f.path.clone()).collect();
        assert_eq!(all.len(), 2);
        assert!(saved.contains(&all[0]) && !saved.contains(&all[1]));
        std::fs::remove_dir_all(dir).unwrap();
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
}
