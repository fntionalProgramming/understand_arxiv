//! The paper as a centered, scrolling reading column. Depends only on the IR.
//!
//! [`prepare`] turns the paper into display items once per open, off the UI thread; rendering
//! only lays out the blocks near the viewport (gpui's virtualized `list`).

use std::{ops::Range, sync::Arc};

use document::{BlockKind, Image, Span};
use gpui::{
    AnyElement, Context, FontStyle, FontWeight, HighlightStyle, ListAlignment, ListState,
    SharedString, StyledText, UnderlineStyle, Window, div, list, prelude::*, px, relative,
};
use store::Paper;

use crate::theme::Theme;

const COLUMN_WIDTH: f32 = 680.;
const MONO_FONT: &str = "Menlo";

/// Text with its inline styling, ready for a `StyledText`.
pub struct Rich {
    text: SharedString,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    /// Ranges shown in the monospace font (math, as raw LaTeX in Phase 1).
    mono: Vec<Range<usize>>,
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
        images: Vec<Image>,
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

/// One display item per block, plus the title. Pure; call it off the UI thread.
pub fn prepare(paper: &Paper) -> Vec<Item> {
    let mut items = vec![Item::Title {
        title: paper.meta.title.clone().into(),
        authors: paper.meta.authors.join(", ").into(),
    }];
    items.extend(paper.doc.blocks.iter().map(|block| match &block.kind {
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
            images: images.clone(),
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

pub struct PaperView {
    items: Arc<Vec<Item>>,
    list: ListState,
}

impl PaperView {
    pub fn new(items: Vec<Item>) -> Self {
        let list = ListState::new(items.len(), ListAlignment::Top, px(1000.));
        Self {
            items: Arc::new(items),
            list,
        }
    }
}

impl Render for PaperView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.items.clone();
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
                        .child(render_item(&items[ix], theme)),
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

fn render_item(item: &Item, theme: Theme) -> AnyElement {
    let block = div()
        .pb(px(14.))
        .text_size(px(15.))
        .line_height(relative(1.55));
    match item {
        Item::Title { title, authors } => block
            .pt(px(40.))
            .pb(px(28.))
            .child(
                div()
                    .text_size(px(26.))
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
                .text_size(px(size))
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
            .children(images.iter().map(|image| figure_placeholder(image, theme)))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme.muted)
                    .child(styled(caption)),
            )
            .into_any_element(),
        Item::Table { caption, rows } => {
            let grid = match rows {
                None => div()
                    .p_3()
                    .text_size(px(13.))
                    .text_color(theme.muted)
                    .bg(theme.surface)
                    .rounded_md()
                    .child("This table is too complex to show here. See the paper on arXiv.")
                    .into_any_element(),
                Some(rows) => div()
                    .flex()
                    .flex_col()
                    .text_size(px(13.))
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
                        .text_size(px(13.))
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
                    .text_size(px(13.))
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
            .text_size(px(13.))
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

/// A box of the image's aspect ratio, shown until the figure file is on disk.
fn figure_placeholder(image: &Image, theme: Theme) -> AnyElement {
    let (width, height) = display_size(image);
    div()
        .w(px(width))
        .h(px(height))
        .rounded_md()
        .bg(theme.surface)
        .into_any_element()
}

/// Fit the image into the column, keeping its aspect ratio (4:3 when the page didn't say).
fn display_size(image: &Image) -> (f32, f32) {
    let (w, h) = match (image.width, image.height) {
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
    fn figures_fit_the_column() {
        let image = |w, h| Image {
            src: String::new(),
            width: w,
            height: h,
        };
        assert_eq!(
            display_size(&image(Some(912), Some(1344))),
            (680., 680. * 1344. / 912.)
        );
        assert_eq!(display_size(&image(Some(300), Some(100))), (300., 100.));
        assert_eq!(display_size(&image(None, None)), (680., 510.));
    }
}
