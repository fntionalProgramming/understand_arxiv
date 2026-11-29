//! The paper's table of contents as a panel left of the reading column, like arXiv's HTML
//! sidebar. [`sections`] runs off the UI thread when the paper opens; [`panel`] only draws.

use document::{Document, table_of_contents};
use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px, transparent_black};

use crate::{paper_view::PaperView, reader::ToggleContents, theme::Theme};

/// With the reading column (680 px plus padding) it still fits the default 980 px window.
const WIDTH: f32 = 220.;

/// One contents entry, with the paper's list item that shows its heading.
pub struct Section {
    /// Index in the paper's list: the heading's block index + 1, since item 0 is the title.
    item: usize,
    level: u8,
    number: Option<SharedString>,
    title: SharedString,
}

/// The contents of `doc`, ready to draw.
pub fn sections(doc: &Document) -> Vec<Section> {
    // Entries come in block order, so one forward scan finds every heading.
    let mut blocks = doc.blocks.iter().enumerate();
    table_of_contents(doc)
        .into_iter()
        .filter_map(|entry| {
            let (ix, _) = blocks.find(|(_, block)| block.id == entry.id)?;
            Some(Section {
                item: ix + 1,
                level: entry.level,
                number: entry.number.map(Into::into),
                title: entry.title.into(),
            })
        })
        .collect()
}

/// The section being read: the last heading at or above the item at the top of the view.
fn current(sections: &[Section], top_item: usize) -> Option<usize> {
    sections
        .partition_point(|s| s.item <= top_item)
        .checked_sub(1)
}

/// The panel, or (when hidden) just the button that shows it. Clicking an entry puts its heading
/// at the top of the view; the section in view is marked by weight and an accent bar.
pub fn panel(
    sections: &[Section],
    open: bool,
    top_item: usize,
    theme: Theme,
    cx: &mut Context<PaperView>,
) -> AnyElement {
    if sections.is_empty() {
        return div().into_any_element();
    }
    let toggle = div()
        .id("toggle-contents")
        .debug_selector(|| "toggle-contents".into())
        .m_2()
        .px_2()
        .py(px(2.))
        .rounded_sm()
        .text_xs()
        .text_color(theme.accent)
        .cursor_pointer()
        .hover(|style| style.bg(theme.divider))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleContents), cx))
        .child(if open {
            "Hide contents"
        } else {
            "Show contents"
        });
    if !open {
        return div().flex_none().child(toggle).into_any_element();
    }
    let here = current(sections, top_item);
    let entries = sections.iter().enumerate().map(|(ix, section)| {
        let item = section.item;
        div()
            .id(("contents-entry", ix))
            .debug_selector(|| format!("contents-entry-{ix}"))
            .flex()
            .gap_2()
            .pl(px(10. + f32::from(section.level.saturating_sub(1)) * 14.))
            .pr_3()
            .py(px(3.))
            .border_l_2()
            .border_color(transparent_black())
            .cursor_pointer()
            .hover(|style| style.bg(theme.divider))
            .when(here == Some(ix), |entry| {
                entry
                    .border_color(theme.accent)
                    .bg(theme.surface)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .children(
                section
                    .number
                    .clone()
                    .map(|n| div().flex_none().text_color(theme.muted).child(n)),
            )
            .child(div().flex_1().min_w_0().child(section.title.clone()))
            .on_click(cx.listener(move |view, _, _, cx| view.go_to(item, cx)))
    });
    div()
        .flex_none()
        .w(px(WIDTH))
        .h_full()
        .flex()
        .flex_col()
        .border_r_1()
        .border_color(theme.divider)
        .text_sm()
        .line_height(gpui::relative(1.35))
        .child(toggle)
        .child(
            div()
                .id("contents")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb_4()
                .children(entries),
        )
        .into_any_element()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::paper_view::{Images, prepare};
    use document::{Block, BlockKind, Span};
    use gpui::{Modifiers, TestAppContext};
    use store::Paper;

    /// A paper of `sections` sections, each a heading and 30 paragraphs.
    pub(crate) fn paper(sections: usize) -> Paper {
        let mut blocks = Vec::new();
        for s in 1..=sections {
            blocks.push(Block {
                id: format!("S{s}"),
                kind: BlockKind::Heading {
                    level: 1,
                    number: Some(s.to_string()),
                    spans: vec![Span::Text(format!("Section {s}"))],
                },
            });
            blocks.extend((1..=30).map(|p| Block {
                id: format!("S{s}.p{p}"),
                kind: BlockKind::Paragraph(vec![Span::Text("Some text.".into())]),
            }));
        }
        Paper {
            meta: arxiv::Metadata {
                id: arxiv::parse_id("1706.03762v7").unwrap(),
                title: "A paper".into(),
                authors: vec![],
                abstract_text: String::new(),
                categories: vec![],
                published: String::new(),
                updated: String::new(),
            },
            doc: Document { blocks },
        }
    }

    #[test]
    fn sections_point_at_their_heading_items() {
        let items: Vec<_> = sections(&paper(3).doc).iter().map(|s| s.item).collect();
        // Item 0 is the title; each section is 31 blocks long.
        assert_eq!(items, [1, 32, 63]);
    }

    #[test]
    fn every_entry_of_a_real_paper_points_at_its_heading_item() {
        // `item` assumes `prepare` makes one item per block; DDPM has math in its headings.
        for html in [
            include_str!("../../document/tests/fixtures/1706.03762v7.html"),
            include_str!("../../document/tests/fixtures/2006.11239v2.html"),
        ] {
            let mut paper = paper(0);
            paper.doc = document::parse_html(html).unwrap();
            let items = prepare(&paper);
            let sections = sections(&paper.doc);
            assert!(sections.len() > 10);
            for section in &sections {
                assert!(
                    matches!(items[section.item], crate::paper_view::Item::Heading { .. }),
                    "{}",
                    section.title
                );
            }
        }
    }

    #[test]
    fn the_current_section_is_the_last_heading_at_or_above_the_top() {
        let sections = sections(&paper(3).doc);
        assert_eq!(
            current(&sections, 0),
            None,
            "the title is above every heading"
        );
        assert_eq!(current(&sections, 1), Some(0));
        assert_eq!(current(&sections, 31), Some(0));
        assert_eq!(current(&sections, 32), Some(1));
        assert_eq!(current(&sections, 500), Some(2));
    }

    #[gpui::test]
    fn clicking_an_entry_scrolls_its_heading_to_the_top(cx: &mut TestAppContext) {
        let paper = paper(3);
        let items = Arc::new(prepare(&paper));
        let sections = sections(&paper.doc);
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(items, Images::new(), cx).with_contents(sections, true)
        });
        cx.run_until_parked();

        let entry = cx
            .debug_bounds("contents-entry-2")
            .expect("the third entry is drawn");
        cx.simulate_click(entry.center(), Modifiers::none());
        cx.run_until_parked();
        view.read_with(cx, |view, _| assert_eq!(view.top_item(), 63));

        // Hidden, the entries are gone and the paper keeps its place.
        view.update(cx, |view, cx| view.show_contents(false, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("contents-entry-2").is_none());
        view.read_with(cx, |view, _| assert_eq!(view.top_item(), 63));
    }
}
