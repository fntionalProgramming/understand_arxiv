//! Citation markers as links: which text is a citation and what it points to.
//! [`resolve`] runs off the UI thread when the paper opens; drawing only reads its result.

use std::{cell::Cell, collections::HashMap, ops::Range, rc::Rc, time::Duration};

use document::{BlockKind, Document, LinkKind, resolve_links};
use gpui::{
    Anchor, AnyElement, Context, MouseButton, Pixels, Point, SharedString, Task, Window, anchored,
    deferred, div, prelude::*, px,
};

use crate::{paper_view::PaperView, theme::Theme};

/// The reference a citation marker points to.
pub struct Citation {
    /// The reference's label as the paper prints it, e.g. `[22]`; empty if the target isn't a
    /// reference.
    pub label: SharedString,
    pub text: SharedString,
}

/// Where a citation marker sits in a text, in chars of the block's plain text (or of a table
/// cell's own text).
pub struct Spot {
    pub range: Range<usize>,
    /// Index into [`Citations::list`]; `None` when the reference isn't in the paper, so the marker
    /// is drawn as plain text.
    pub cite: Option<usize>,
}

/// The citation markers of one paper.
#[derive(Default)]
pub struct Citations {
    pub list: Vec<Citation>,
    /// Hrefs that lead nowhere in the paper, for the log.
    pub unresolved: Vec<String>,
    /// By block index and table cell (see `document::Link::cell`).
    spots: HashMap<(usize, Option<usize>), Vec<Spot>>,
}

impl Citations {
    pub fn spots(&self, block: usize, cell: Option<usize>) -> &[Spot] {
        self.spots.get(&(block, cell)).map_or(&[], Vec::as_slice)
    }
}

pub fn resolve(doc: &Document) -> Citations {
    let (links, unresolved) = resolve_links(doc);
    let mut out = Citations::default();
    for link in links.iter().filter(|l| l.kind == LinkKind::Citation) {
        let Some(target) = doc.blocks.get(link.target) else {
            continue;
        };
        let label = match &target.kind {
            BlockKind::Reference { label, .. } => label.clone(),
            _ => String::new(),
        };
        out.spots
            .entry((link.block, link.cell))
            .or_default()
            .push(Spot {
                range: link.range.clone(),
                cite: Some(out.list.len()),
            });
        out.list.push(Citation {
            label: label.into(),
            text: target.plain_text().into(),
        });
    }
    for loose in unresolved {
        out.unresolved.push(loose.href);
        if loose.citation {
            out.spots
                .entry((loose.block, loose.cell))
                .or_default()
                .push(Spot {
                    range: loose.range,
                    cite: None,
                });
        }
    }
    out
}

/// A citation marker in one laid-out text, as bytes of that text.
pub struct Marker {
    pub bytes: Range<usize>,
    pub cite: usize,
}

/// The citation under the pointer, reported by the text it's over on each mouse move and taken
/// by the paper's handler for that same event (so it's empty over margins).
pub type Hit = Rc<Cell<Option<usize>>>;

/// What the paper knows about citations while it's open.
#[derive(Default)]
pub struct Cites {
    list: Vec<Citation>,
    pub hit: Hit,
    /// The resolved citation under the pointer.
    hover: Option<usize>,
    pointer: Point<Pixels>,
    /// Waits out [`DELAY`] over `hover`; dropping it cancels the wait.
    wait: Option<Task<()>>,
    /// The citation whose preview is open, and where the pointer was when it opened.
    open: Option<(usize, Point<Pixels>)>,
}

/// How long the pointer rests on a citation before its preview opens.
const DELAY: Duration = Duration::from_millis(400);

impl Cites {
    pub fn set_list(&mut self, list: Vec<Citation>) {
        self.list = list;
    }

    /// True over a citation that leads to a reference.
    pub fn pointing(&self) -> bool {
        self.hover.is_some()
    }

    /// The pointer moved over the paper: reads what the texts under it reported.
    pub fn moved(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<PaperView>,
    ) {
        self.pointer = pointer;
        let hover = self.hit.take().filter(|i| *i < self.list.len());
        if hover == self.hover {
            return;
        }
        self.hover = hover;
        // A new citation restarts the wait; moving within one, or a redraw, doesn't.
        self.wait = hover
            .filter(|i| self.open.map(|(open, _)| open) != Some(*i))
            .map(|cite| {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(DELAY).await;
                    this.update(cx, |view, cx| view.cites.show(cite, cx)).ok();
                })
            });
        cx.notify();
    }

    fn show(&mut self, cite: usize, cx: &mut Context<PaperView>) {
        self.wait = None;
        self.open = Some((cite, self.pointer));
        cx.notify();
    }

    /// The preview of the citation the pointer rested on, near where it rested.
    pub fn preview(&self, theme: Theme) -> Option<AnyElement> {
        let (cite, at) = self.open?;
        let citation = self.list.get(cite)?;
        let label = (!citation.label.is_empty())
            .then(|| div().text_color(theme.muted).child(citation.label.clone()));
        let card = div()
            .id("citation-preview")
            .debug_selector(|| "citation-preview".into())
            .max_w(px(360.))
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .shadow_md()
            .text_sm()
            .text_color(theme.text)
            // Nothing under it reacts to the pointer, and a press on it isn't a press on the paper.
            .block_mouse_except_scroll()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(label)
            .child(div().line_clamp(8).child(citation.text.clone()));
        // Below the pointer, so the citation itself stays readable.
        Some(
            deferred(
                anchored()
                    .position(at + gpui::point(px(-8.), px(16.)))
                    .anchor(Anchor::TopLeft)
                    .snap_to_window_with_margin(px(8.))
                    .child(card),
            )
            .priority(1)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use document::{Block, BlockKind, Cell, Grid, Span};
    use gpui::{Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, point, px};

    use super::*;
    use crate::paper_view::{Body, Images, Item, PaperView, Piece, block_texts, prepare};

    fn cite(target: &str, text: &str) -> Span {
        Span::Cite {
            target: target.into(),
            text: text.into(),
        }
    }

    fn text(t: &str) -> Span {
        Span::Text(t.into())
    }

    fn reference(id: &str, label: &str, body: &str) -> Block {
        Block {
            id: id.into(),
            kind: BlockKind::Reference {
                label: label.into(),
                spans: vec![text(body)],
            },
        }
    }

    fn cell(spans: Vec<Span>) -> Cell {
        Cell {
            spans,
            ..Default::default()
        }
    }

    /// Every place a citation can sit: plain text with non-ASCII letters (two resolved markers, the
    /// last at the line's end, and one without a reference), a flow with math and a marker over three words, and a table
    /// with a caption and two grids.
    fn paper() -> store::Paper {
        let mut paper = crate::contents::tests::paper(0);
        paper.doc = Document {
            blocks: vec![
                Block {
                    id: "S1.p1".into(),
                    kind: BlockKind::Paragraph(vec![
                        text("Größe ♥ "),
                        cite("bib.b1", "22"),
                        text(" and "),
                        cite("bib.gone", "7"),
                        text(" "),
                        cite("bib.b2", "3"),
                    ]),
                },
                Block {
                    id: "S1.p2".into(),
                    kind: BlockKind::Paragraph(vec![
                        text("See "),
                        Span::Math("x".into()),
                        text(" in "),
                        cite("bib.b2", "Smith et al."),
                    ]),
                },
                Block {
                    id: "T1".into(),
                    kind: BlockKind::Table {
                        caption: vec![text("Caption "), cite("bib.b1", "22")],
                        grids: vec![
                            Grid {
                                rows: vec![vec![cell(vec![text("a")])]],
                            },
                            Grid {
                                rows: vec![vec![
                                    cell(vec![text("b")]),
                                    cell(vec![text("Cell "), cite("bib.b2", "Smith")]),
                                ]],
                            },
                        ],
                    },
                },
                Block {
                    id: "S1.p3".into(),
                    // Long enough to wrap: the marker runs over the end of the first line.
                    kind: BlockKind::Paragraph(vec![cite("bib.b2", &"word ".repeat(60))]),
                },
                reference("bib.b1", "[22]", "Vaswani. Attention."),
                reference("bib.b2", "[Smith]", "Smith. Things."),
            ],
        };
        paper
    }

    #[test]
    fn resolved_markers_get_an_index_and_loose_ones_stay_plain() {
        let cites = resolve(&paper().doc);
        assert_eq!(cites.list.len(), 6);
        assert_eq!(cites.list[0].label, "[22]");
        assert_eq!(cites.list[0].text, "Vaswani. Attention.");
        assert_eq!(cites.list[1].label, "[Smith]");
        let spots: Vec<_> = cites
            .spots(0, None)
            .iter()
            .map(|s| (s.range.clone(), s.cite))
            .collect();
        // Chars, not bytes: the text before the first marker has non-ASCII letters. Markers with
        // a reference come first.
        assert_eq!(spots, [(8..10, Some(0)), (17..18, Some(1)), (15..16, None)]);
        assert_eq!(cites.unresolved, ["#bib.gone"]);
        // The second grid's second cell is the third cell of the table.
        assert_eq!(cites.spots(2, Some(2))[0].range, 5..10);
        assert!(cites.spots(4, None).is_empty());
    }

    #[test]
    fn markers_attach_in_bytes_and_unresolved_ones_lose_their_underline() {
        let items = prepare(&paper());
        let Item::Paragraph(Body::Text(rich)) = &items[1] else {
            panic!("a paragraph without math is one text");
        };
        // "Größe ♥ " is 8 chars but 12 bytes.
        let bytes: Vec<_> = rich.cites.iter().map(|m| m.bytes.clone()).collect();
        assert_eq!(bytes, [12..14, 21..22]);
        let underlined = |at: usize| {
            rich.styles
                .iter()
                .find(|(r, _)| r.contains(&at))
                .is_some_and(|(_, s)| s.underline.is_some())
        };
        assert!(underlined(12), "a citation with a reference is a link");
        assert!(!underlined(19), "one without is plain text");
    }

    #[test]
    fn a_marker_over_several_words_is_one_link_in_a_flow() {
        let items = prepare(&paper());
        let Item::Paragraph(Body::Flow { pieces, .. }) = &items[2] else {
            panic!("math makes a flow");
        };
        let linked: Vec<_> = pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Word(rich) if !rich.cites.is_empty() => Some(&rich.cites),
                _ => None,
            })
            .collect();
        assert_eq!(linked.len(), 3, "Smith, et, al.");
        assert!(linked.iter().all(|m| m.len() == 1 && m[0].cite == 2));
    }

    #[test]
    fn cells_count_across_grids_and_captions_have_their_own_markers() {
        let items = prepare(&paper());
        let Item::Table { caption, grids } = &items[3] else {
            panic!("a table");
        };
        let Body::Text(caption) = caption else {
            panic!("a caption without math is one text");
        };
        assert_eq!(caption.cites.len(), 1);
        let marked: Vec<_> = grids
            .iter()
            .flat_map(|g| &g.cells)
            .map(|c| matches!(&c.body, Body::Text(r) if !r.cites.is_empty()))
            .collect();
        assert_eq!(marked, [false, false, true]);
    }

    fn open(cx: &mut TestAppContext) -> (Entity<PaperView>, &mut VisualTestContext) {
        let paper = paper();
        let cites = resolve(&paper.doc);
        let items = Arc::new(crate::paper_view::prepare_with(&paper, &cites));
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(items, Images::new(), cx)
                .with_texts(block_texts(&paper))
                .with_links(cites.list)
        });
        cx.run_until_parked();
        (view, cx)
    }

    /// Moves along the first line of `area` and says what the pointer is over at each step.
    fn sweep(
        cx: &mut VisualTestContext,
        view: &Entity<PaperView>,
        area: Bounds<Pixels>,
        until: Pixels,
    ) -> Vec<Option<usize>> {
        let y = area.top() + px(6.);
        let mut x = area.left() + px(1.);
        let mut seen = Vec::new();
        while x < area.left() + until {
            cx.simulate_mouse_move(point(x, y), None, Modifiers::none());
            seen.push(view.read_with(cx, |v, _| v.cites.hover));
            x += px(2.);
        }
        seen
    }

    /// The runs of equal values in a sweep.
    fn runs(seen: &[Option<usize>]) -> Vec<Option<usize>> {
        let mut runs = seen.to_vec();
        runs.dedup();
        runs
    }

    #[gpui::test]
    fn only_the_glyphs_of_a_citation_are_a_hit(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let area = cx.debug_bounds("text-0-0").expect("S1.p1 is drawn");
        let seen = sweep(cx, &view, area, px(200.));
        // Plain text, the citation, plain text again: the unresolved marker never hits.
        assert_eq!(runs(&seen), [None, Some(0), None, Some(1), None]);
        // Past the end of the line is inside the text's box but not over a glyph.
        let past = point(area.left() + px(600.), area.top() + px(6.));
        cx.simulate_mouse_move(past, None, Modifiers::none());
        assert_eq!(view.read_with(cx, |v, _| v.cites.hover), None);
    }

    #[gpui::test]
    fn the_slack_at_the_end_of_a_wrapped_line_is_not_a_hit(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let area = cx.debug_bounds("text-3-0").expect("S1.p3 is drawn");
        let seen = sweep(cx, &view, area, area.size.width);
        // The line's end is the first char of the next line, also in the marker: not a hit.
        assert_eq!(runs(&seen), [Some(5), None]);
    }

    #[gpui::test]
    fn a_marker_over_several_words_is_one_hit_in_a_flow(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let area = cx.debug_bounds("text-1-0").expect("S1.p2 is drawn");
        let seen = sweep(cx, &view, area, px(300.));
        assert_eq!(runs(&seen), [None, Some(2), None]);
    }

    #[gpui::test]
    fn citations_in_captions_and_table_cells_hit_too(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let caption = cx.debug_bounds("text-2-0").expect("the caption is drawn");
        assert_eq!(
            runs(&sweep(cx, &view, caption, px(200.))),
            [None, Some(3), None]
        );
        // The cell is the third of the table, over two grids.
        let cell = cx.debug_bounds("cited-4").expect("the cell is drawn");
        assert_eq!(
            runs(&sweep(cx, &view, cell, px(200.))),
            [None, Some(4), None]
        );
    }

    #[gpui::test]
    fn the_hand_shows_over_a_citation_and_a_margin_clears_it(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let area = cx.debug_bounds("text-0-0").expect("S1.p1 is drawn");
        let seen = sweep(cx, &view, area, px(200.));
        let on = area.left() + px(1. + 2. * seen.iter().position(Option::is_some).unwrap() as f32);
        let y = area.top() + px(6.);
        cx.simulate_mouse_move(point(on + px(2.), y), None, Modifiers::none());
        cx.run_until_parked();
        let hand = |cx: &mut VisualTestContext| {
            cx.cx
                .update(|cx| cx.debug_state().to_string().contains("PointingHand"))
        };
        assert!(hand(cx));
        cx.simulate_mouse_move(point(px(2.), y), None, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.cites.hover), None);
        assert!(!hand(cx));
    }

    /// Rests the pointer on citation `cite`, found by moving along the first line of `area`.
    fn rest_on(
        cx: &mut VisualTestContext,
        view: &Entity<PaperView>,
        area: Bounds<Pixels>,
        cite: usize,
    ) -> gpui::Point<Pixels> {
        let y = area.top() + px(6.);
        let mut x = area.left() + px(1.);
        loop {
            cx.simulate_mouse_move(point(x, y), None, Modifiers::none());
            if view.read_with(cx, |v, _| v.cites.hover) == Some(cite) {
                return point(x, y);
            }
            x += px(2.);
            assert!(x < area.right(), "citation {cite} is on the line");
        }
    }

    fn wait(cx: &mut VisualTestContext, ms: u64) {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
    }

    fn open_preview(cx: &mut VisualTestContext, view: &Entity<PaperView>) -> Option<usize> {
        view.read_with(cx, |v, _| v.cites.open.map(|(cite, _)| cite))
    }

    #[gpui::test]
    fn the_preview_opens_after_400_ms_and_not_before(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let area = cx.debug_bounds("text-0-0").unwrap();
        rest_on(cx, &view, area, 0);
        wait(cx, 399);
        assert_eq!(open_preview(cx, &view), None);
        assert!(cx.debug_bounds("citation-preview").is_none());
        wait(cx, 1);
        assert_eq!(open_preview(cx, &view), Some(0));
        let card = cx.debug_bounds("citation-preview").expect("it is drawn");
        assert!(card.size.width <= px(360.));
        let window = cx.update(|window, _| window.bounds());
        assert!(window.contains(&card.origin) && window.contains(&card.bottom_right()));
    }

    #[gpui::test]
    fn another_citation_restarts_the_wait_but_a_redraw_and_small_moves_do_not(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = open(cx);
        let area = cx.debug_bounds("text-0-0").unwrap();
        let first = rest_on(cx, &view, area, 0);
        wait(cx, 300);
        // A redraw, and a move inside the same citation, leave the wait alone.
        view.update(cx, |_, cx| cx.notify());
        cx.simulate_mouse_move(first + point(px(1.), px(1.)), None, Modifiers::none());
        wait(cx, 100);
        assert_eq!(open_preview(cx, &view), Some(0));
        // Resting on the second citation starts its own 400 ms.
        view.update(cx, |v, cx| {
            v.cites.open = None;
            cx.notify();
        });
        rest_on(cx, &view, area, 1);
        wait(cx, 300);
        rest_on(cx, &view, area, 0);
        wait(cx, 300);
        assert_eq!(open_preview(cx, &view), None);
        wait(cx, 100);
        assert_eq!(open_preview(cx, &view), Some(0));
    }
}
