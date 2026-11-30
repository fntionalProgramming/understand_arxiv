//! Citation markers as links: which text is a citation and what it points to.
//! [`resolve`] runs off the UI thread when the paper opens; drawing only reads its result.

use std::{cell::Cell, collections::HashMap, ops::Range, rc::Rc, time::Duration};

use document::{BlockKind, Document, LinkKind, resolve_links, source_url};
use gpui::{
    Anchor, AnyElement, AvailableSpace, Bounds, Context, MouseButton, Pixels, Point, Role,
    SharedString, Task, TextLayout, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};

use crate::{paper_view::PaperView, system, theme::Theme};

/// The reference a citation marker points to.
pub struct Citation {
    /// The reference's label as the paper prints it, e.g. `[22]`; empty if the target isn't a
    /// reference.
    pub label: SharedString,
    pub text: SharedString,
    /// Where the reference can be read (`document::source_url`); a click opens it.
    pub source: Option<SharedString>,
    /// The index of the reference block in the document: a double-click jumps there. Taken from
    /// the resolved link, never looked up by label (two references can print the same label).
    pub target: usize,
}

/// Where a citation marker sits in a text, in chars of the block's plain text (or of a table
/// cell's own text).
pub struct Spot {
    pub range: Range<usize>,
    /// Index into [`Citations::list`]; `None` when the reference isn't in the paper, so the marker
    /// is drawn as plain text.
    pub cite: Option<usize>,
    /// What a screen reader calls the marker; empty without a reference.
    pub name: SharedString,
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
                name: aria_name(&label),
            });
        out.list.push(Citation {
            label: label.into(),
            text: target.plain_text().into(),
            source: source_url(target).map(Into::into),
            target: link.target,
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
                    name: SharedString::default(),
                });
        }
    }
    out
}

/// "Reference 22" for the label `[22]`, which says nothing alone to someone who can't see the page.
fn aria_name(label: &str) -> SharedString {
    match label.trim().trim_matches(['[', ']']).trim() {
        "" => "Reference".into(),
        label => format!("Reference {label}").into(),
    }
}

/// A citation marker in one laid-out text, as bytes of that text.
pub struct Marker {
    pub bytes: Range<usize>,
    pub cite: usize,
    /// The marker starts in this text (a marker over several words has one first word).
    pub first: bool,
    /// The marker goes on in the next word, so this word's whole box is part of it.
    pub open_end: bool,
    pub name: SharedString,
}

/// The marker as a link for assistive technology: a real node with the marker's own bounds, which
/// are only known once the text is laid out, so a canvas after the text places it. It has no
/// mouse handlers, so it changes neither layout nor selection. A marker split over lines is
/// exposed by its first part only.
pub fn link_node(layout: TextLayout, marker: &Marker) -> AnyElement {
    let (bytes, cite, name) = (marker.bytes.clone(), marker.cite, marker.name.clone());
    canvas(
        move |_, window, cx| {
            let mut start = layout.position_for_index(bytes.start)?;
            let end = layout.position_for_index(bytes.end)?;
            let line = layout.line_height();
            // At a soft wrap the index is also the end of the line before, past its last glyph;
            // the marker really starts at the left edge of the next line.
            let inside = point(start.x + px(1.), start.y + line / 2.);
            if layout.index_for_position(inside).is_err() {
                let first = layout.text()[bytes.start..]
                    .chars()
                    .next()
                    .map_or(1, char::len_utf8);
                let next = layout.position_for_index(bytes.start + first)?;
                start = point(layout.bounds().left(), next.y);
            }
            let right = if (end.y - start.y).abs() < line / 2. {
                end.x
            } else {
                layout.bounds().right()
            };
            let size = gpui::size((right - start.x).max(px(1.)), line);
            let mut node = div()
                .id(("citation", cite))
                .debug_selector(|| format!("citation-link-{cite}"))
                .role(Role::Link)
                .aria_label(name)
                .w(size.width)
                .h(size.height)
                .into_any_element();
            node.prepaint_as_root(start, size.map(AvailableSpace::Definite), window, cx);
            Some(node)
        },
        |_, node, window, cx| {
            if let Some(mut node) = node {
                node.paint(window, cx);
            }
        },
    )
    .absolute()
    .size_full()
    .into_any_element()
}

/// The citation under the pointer and the line box there, reported by the text it's over on each
/// mouse move, press and release, and taken by the paper's handler for that same event (so it's
/// empty over margins and never an older event's).
#[derive(Clone, Copy)]
pub struct Seen {
    pub cite: usize,
    pub line: Bounds<Pixels>,
}

pub type Hit = Rc<Cell<Option<Seen>>>;

/// How long the pointer rests on a citation before its preview opens.
const DELAY: Duration = Duration::from_millis(400);
const MAX_LINES: usize = 8;

/// What the paper knows about citations while it's open: the hover, the preview and the click.
#[derive(Default)]
pub struct Cites {
    list: Vec<Citation>,
    pub hit: Hit,
    /// The citation under the pointer.
    hover: Option<usize>,
    /// The citation whose preview is open, and the spot it hangs from.
    card: Option<(usize, Bounds<Pixels>)>,
    /// The line of text the pointer is on, and where the pointer is.
    line: Bounds<Pixels>,
    pointer: Point<Pixels>,
    /// Waits out [`DELAY`]; dropping it cancels the wait.
    wait: Option<Task<()>>,
    /// A left press (first click) is down on this citation, at this point.
    down: Option<(usize, Point<Pixels>)>,
    /// Waits out the double-click time after a click, then opens the source. Dropping it cancels
    /// the open; it holds the view only weakly.
    open: Option<Task<()>>,
}

impl Cites {
    pub fn set_list(&mut self, list: Vec<Citation>) {
        self.list = list;
    }

    /// True over a citation that leads to a reference.
    pub fn pointing(&self) -> bool {
        self.hover.is_some()
    }

    #[cfg(test)]
    pub(crate) fn hovered(&self) -> Option<usize> {
        self.hover
    }

    #[cfg(test)]
    pub(crate) fn open_card(&self) -> Option<usize> {
        self.card.map(|(cite, _)| cite)
    }

    /// What the text under the pointer reported for the event being handled, once.
    fn take_hit(&mut self) -> Option<Seen> {
        self.hit.take().filter(|seen| seen.cite < self.list.len())
    }

    /// A release the paper didn't take as its own: whatever the text reported is no one's.
    pub fn discard_hit(&self) {
        self.hit.take();
    }

    /// The pointer moved over the paper. While a button is held (a drag) nothing is hovered, so a
    /// preview never opens under a drag.
    pub fn moved(
        &mut self,
        pointer: Point<Pixels>,
        dragging: bool,
        window: &mut Window,
        cx: &mut Context<PaperView>,
    ) {
        // Text that can't be selected (a table cell) has no selection to tell a drag from a
        // click, so moving a few pixels with the button held ends the click.
        if let Some((_, from)) = self.down.filter(|_| dragging) {
            let (dx, dy) = ((pointer.x - from.x).abs(), (pointer.y - from.y).abs());
            if dx.max(dy) > px(4.) {
                self.down = None;
            }
        }
        let seen = self.take_hit().filter(|_| !dragging);
        if let Some(seen) = seen {
            (self.line, self.pointer) = (seen.line, pointer);
        }
        let now = seen.map(|seen| seen.cite);
        if now == self.hover {
            return;
        }
        self.hover = now;
        self.card = None;
        self.wait = now.map(|cite| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(DELAY).await;
                this.update(cx, |view, cx| view.cites.show(cite, cx)).ok();
            })
        });
        cx.notify();
    }

    /// The wait ended: the preview hangs from a spot on the line under the pointer, so it never
    /// covers the glyphs there.
    fn show(&mut self, cite: usize, cx: &mut Context<PaperView>) {
        if self.hover == Some(cite) {
            let at = self.pointer;
            let spot = Bounds::new(
                point(at.x - px(8.), self.line.top()),
                gpui::size(px(16.), self.line.size.height),
            );
            self.card = Some((cite, spot));
            self.wait = None;
            cx.notify();
        }
    }

    /// Closes the preview and cancels the wait for one.
    fn close(&mut self, cx: &mut Context<PaperView>) {
        self.wait = None;
        if self.card.take().is_some() {
            cx.notify();
        }
    }

    /// The pointer left the paper, or the text under it moved: forget what was hovered.
    pub fn reset(&mut self, cx: &mut Context<PaperView>) {
        self.close(cx);
        if self.hover.take().is_some() {
            cx.notify();
        }
    }

    /// The text moved or was replaced (the wheel, keys, zoom, a jump): no click is waiting to open
    /// any more, and what was under the pointer is unknown.
    pub fn text_moved(&mut self, cx: &mut Context<PaperView>) {
        self.open = None;
        self.down = None;
        self.reset(cx);
    }

    /// A press on the paper: ends a wait and a preview, and any click still waiting to open. A
    /// left press on a citation starts a click; the second press of a double-click on one says
    /// which list item to jump to (list item = block index + 1: the title is the first item).
    pub fn pressed(
        &mut self,
        button: MouseButton,
        count: usize,
        pointer: Point<Pixels>,
        cx: &mut Context<PaperView>,
    ) -> Option<usize> {
        (self.open, self.down) = (None, None);
        let on = self.take_hit().map(|seen| seen.cite);
        self.close(cx);
        match (button, count, on) {
            (MouseButton::Left, 1, Some(cite)) => self.down = Some((cite, pointer)),
            (MouseButton::Left, 2, Some(cite)) => return Some(self.list.get(cite)?.target + 1),
            _ => {}
        }
        None
    }

    /// The release that ends a press on the paper. A click (nothing selected, still on the same
    /// citation) opens its source once the double-click time has passed with no second click.
    pub fn released(
        &mut self,
        button: MouseButton,
        selected: bool,
        window: &mut Window,
        cx: &mut Context<PaperView>,
    ) {
        let on = self.take_hit().map(|seen| seen.cite);
        let Some(cite) = self
            .down
            .take()
            .map(|(cite, _)| cite)
            .filter(|&cite| button == MouseButton::Left && !selected && on == Some(cite))
        else {
            return;
        };
        self.open = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(system::double_click_interval())
                .await;
            this.update(cx, |view, cx| view.cites.open_source(cite, cx))
                .ok();
        }));
    }

    fn open_source(&mut self, cite: usize, cx: &mut Context<PaperView>) {
        self.open = None;
        if let Some(url) = self.list.get(cite).and_then(|c| c.source.as_deref()) {
            system::open_url(url, cx);
        }
    }

    /// The preview of the citation the pointer rested on, under its line. It only shows text:
    /// it takes no mouse input, so nothing under it is blocked.
    pub fn preview(&self, theme: Theme) -> Option<AnyElement> {
        let (cite, spot) = self.card?;
        let citation = self.list.get(cite)?;
        let label = (!citation.label.is_empty()).then(|| {
            div()
                .truncate()
                .text_color(theme.muted)
                .child(citation.label.clone())
        });
        let card = div()
            .debug_selector(|| "citation-preview".into())
            .max_w(px(360.))
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .shadow_md()
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(theme.text)
            .children(label)
            .child(div().line_clamp(MAX_LINES).child(citation.text.clone()));
        Some(
            deferred(
                anchored()
                    .attach(spot, Anchor::BottomLeft)
                    .offset(point(px(0.), px(4.)))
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
pub(crate) mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use document::{Block, BlockKind, Cell, Grid, Span};
    use gpui::{
        Bounds, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point,
        TestAppContext, VisualTestContext, point, px,
    };

    use super::*;
    use crate::paper_view::{Body, Images, Item, PaperView, Piece, block_texts, prepare};
    use crate::system::tests::{INTERVAL, OPENED};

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
    pub(crate) fn paper() -> store::Paper {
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
            seen.push(view.read_with(cx, |v, _| v.cites.hovered()));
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

    /// Moves right from `from` until the pointer is on citation `cite`; returns where.
    pub(crate) fn rest_on(
        cx: &mut VisualTestContext,
        view: &Entity<PaperView>,
        from: gpui::Point<Pixels>,
        cite: usize,
    ) -> gpui::Point<Pixels> {
        let mut at = from;
        for _ in 0..400 {
            cx.simulate_mouse_move(at, None, Modifiers::none());
            if view.read_with(cx, |v, _| v.cites.hovered()) == Some(cite) {
                return at;
            }
            at.x += px(2.);
        }
        panic!("citation {cite} is not on the line");
    }

    /// The start of the first line of the text with this debug selector.
    pub(crate) fn line_start(
        cx: &mut VisualTestContext,
        selector: &'static str,
    ) -> gpui::Point<Pixels> {
        let area = cx.debug_bounds(selector).expect("the text is drawn");
        point(area.left() + px(1.), area.top() + px(6.))
    }

    pub(crate) fn wait(cx: &mut VisualTestContext, ms: u64) {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
    }

    pub(crate) fn open_preview(
        cx: &mut VisualTestContext,
        view: &Entity<PaperView>,
    ) -> Option<usize> {
        view.read_with(cx, |v, _| v.cites.open_card())
    }

    /// Where the pointer first lands on citation `cite` in the text `selector`, scanning each
    /// line from its left edge.
    pub(crate) fn first_hit(
        cx: &mut VisualTestContext,
        view: &Entity<PaperView>,
        selector: &'static str,
        cite: usize,
    ) -> gpui::Point<Pixels> {
        let area = cx.debug_bounds(selector).expect("the text is drawn");
        let mut y = area.top() + px(6.);
        while y < area.bottom() {
            let mut x = area.left() + px(0.5);
            while x < area.right() {
                cx.simulate_mouse_move(point(x, y), None, Modifiers::none());
                if view.read_with(cx, |v, _| v.cites.hovered()) == Some(cite) {
                    return point(x, y);
                }
                x += px(1.);
            }
            y += px(15. * 1.55);
        }
        panic!("citation {cite} has no glyphs in {selector}");
    }

    pub(crate) fn open(cx: &mut TestAppContext) -> (Entity<PaperView>, &mut VisualTestContext) {
        open_paper(cx, paper(), |_| {})
    }

    /// `paper` open in a window, with `edit` applied to what its citations lead to.
    pub(crate) fn open_paper(
        cx: &mut TestAppContext,
        paper: store::Paper,
        edit: impl FnOnce(&mut Vec<Citation>),
    ) -> (Entity<PaperView>, &mut VisualTestContext) {
        let mut cites = resolve(&paper.doc);
        edit(&mut cites.list);
        let items = Arc::new(crate::paper_view::prepare_with(&paper, &cites));
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(items, Images::new(), cx)
                .with_texts(block_texts(&paper))
                .with_links(cites.list)
        });
        cx.run_until_parked();
        (view, cx)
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
    fn a_citation_knows_where_its_reference_can_be_read() {
        let mut doc = paper().doc;
        doc.blocks[4] = Block {
            id: "bib.b1".into(),
            kind: BlockKind::Reference {
                label: "[22]".into(),
                spans: vec![
                    text("Vaswani. "),
                    Span::Url {
                        href: "https://example.org/paper".into(),
                        text: "link".into(),
                    },
                ],
            },
        };
        let cites = resolve(&doc);
        assert_eq!(
            cites.list[0].source.as_deref(),
            Some("https://example.org/paper")
        );
        // "Smith. Things." has no link, ID or DOI.
        assert_eq!(cites.list[1].source, None);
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
        assert_eq!(view.read_with(cx, |v, _| v.cites.hovered()), None);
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
        assert_eq!(view.read_with(cx, |v, _| v.cites.hovered()), None);
        assert!(!hand(cx));
    }

    #[gpui::test]
    fn the_preview_opens_after_400_ms_and_not_before(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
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
    fn selecting_text_over_a_citation_works_as_before(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let start = line_start(cx, "text-0-0");
        let on = rest_on(cx, &view, start, 0);
        let end = point(start.x + px(400.), start.y);
        cx.simulate_mouse_down(on, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        let selected = view.read_with(cx, |v, _| v.selected_text()).unwrap();
        assert!(selected.starts_with("22 and 7 3"), "{selected}");
    }

    #[test]
    fn a_marker_is_named_by_its_reference_without_brackets() {
        assert_eq!(aria_name("[22]"), "Reference 22");
        assert_eq!(aria_name("[Smith]"), "Reference Smith");
        assert_eq!(aria_name(" [ 3 ] "), "Reference 3");
        assert_eq!(aria_name(""), "Reference");
        let items = prepare(&paper());
        let Item::Paragraph(Body::Flow { pieces, .. }) = &items[2] else {
            panic!("math makes a flow");
        };
        let words: Vec<_> = pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Word(rich) => rich.cites.first(),
                _ => None,
            })
            .map(|m| (m.first, m.name.to_string()))
            .collect();
        // Only the first of a marker's words becomes the node.
        let smith = |first| (first, "Reference Smith".to_string());
        assert_eq!(words, [smith(true), smith(false), smith(false)]);
    }

    #[gpui::test]
    fn the_link_node_has_the_markers_own_bounds_and_changes_no_layout(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let area = cx.debug_bounds("text-0-0").unwrap();
        // One line of text, as without the node.
        assert!((area.size.height - px(15. * 1.55)).abs() < px(0.5));
        let start = line_start(cx, "text-0-0");
        let from = rest_on(cx, &view, start, 0);
        let mut to = from;
        while view.read_with(cx, |v, _| v.cites.hovered()) == Some(0) {
            to.x += px(2.);
            cx.simulate_mouse_move(to, None, Modifiers::none());
        }
        let node = cx.debug_bounds("citation-link-0").expect("a node for it");
        assert!((node.left() - from.x).abs() <= px(3.), "{node:?} {from:?}");
        assert!((node.right() - to.x).abs() <= px(3.), "{node:?} {to:?}");
        assert!(node.size.height <= area.size.height);
        // No node for the marker without a reference.
        assert!(cx.debug_bounds("citation-link-9").is_none());
    }

    #[gpui::test]
    fn a_marker_split_over_lines_is_one_node_on_its_first_part(cx: &mut TestAppContext) {
        let (_view, cx) = open(cx);
        let area = cx.debug_bounds("text-3-0").unwrap();
        let node = cx.debug_bounds("citation-link-5").expect("a node for it");
        assert_eq!(node.top(), area.top());
        assert!(node.size.height < area.size.height, "one line of several");
        assert!(node.right() <= area.right());
    }

    // Clicks and the preview, with real events.

    const B1: &str = "https://example.org/b1";

    /// The test paper with a link in its first reference (citations 0 and 3 lead to it), and text
    /// after the references so a jump can put one at the top.
    pub(crate) fn linked() -> store::Paper {
        let mut paper = paper();
        let BlockKind::Reference { spans, .. } = &mut paper.doc.blocks[4].kind else {
            panic!("block 4 is a reference");
        };
        spans.push(Span::Url {
            href: B1.into(),
            text: "link".into(),
        });
        paper.doc.blocks.extend((0..80).map(|i| Block {
            id: format!("F{i}"),
            kind: BlockKind::Paragraph(vec![text(&"Filler text. ".repeat(20))]),
        }));
        paper
    }

    fn press(cx: &mut VisualTestContext, at: Point<Pixels>, count: usize) {
        cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: count,
            first_mouse: false,
        });
    }

    fn release(cx: &mut VisualTestContext, at: Point<Pixels>, count: usize) {
        cx.simulate_event(MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: count,
        });
    }

    pub(crate) fn click(cx: &mut VisualTestContext, at: Point<Pixels>) {
        press(cx, at, 1);
        release(cx, at, 1);
    }

    /// Waits out everything a click could still do, then says what was opened (and forgets it).
    /// gpui's test platform keeps only the last link, so opens are counted by `system`.
    pub(crate) fn opens(cx: &mut VisualTestContext) -> Vec<String> {
        wait(cx, 5000);
        OPENED.with(|log| std::mem::take(&mut *log.borrow_mut()))
    }

    fn on_first_citation(
        cx: &mut TestAppContext,
    ) -> (Entity<PaperView>, &mut VisualTestContext, Point<Pixels>) {
        let (view, cx) = open_paper(cx, linked(), |_| {});
        let start = line_start(cx, "text-0-0");
        let on = rest_on(cx, &view, start, 0);
        (view, cx, on)
    }

    #[gpui::test]
    fn a_click_opens_the_source_once_when_the_interval_ends(cx: &mut TestAppContext) {
        INTERVAL.set(Duration::from_millis(300));
        let (_view, cx, on) = on_first_citation(cx);
        click(cx, on);
        wait(cx, 299);
        assert!(OPENED.with(|log| log.borrow().is_empty()));
        wait(cx, 1);
        assert_eq!(opens(cx), [B1]);
    }

    #[gpui::test]
    fn a_double_click_jumps_to_the_reference_and_opens_nothing(cx: &mut TestAppContext) {
        let (view, cx, on) = on_first_citation(cx);
        click(cx, on);
        press(cx, on, 2);
        // Citation 0 leads to block 4, which is list item 5; no word is selected.
        assert_eq!(view.read_with(cx, |v, _| v.top_item()), 5);
        assert_eq!(view.read_with(cx, |v, _| v.selected_text()), None);
        release(cx, on, 2);
        assert!(opens(cx).is_empty());
    }

    #[gpui::test]
    fn a_drag_another_press_a_scroll_and_a_missing_source_open_nothing(cx: &mut TestAppContext) {
        let (view, cx, on) = on_first_citation(cx);
        // A drag selects text.
        press(cx, on, 1);
        let end = on + point(px(120.), px(0.));
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        release(cx, end, 1);
        assert!(opens(cx).is_empty(), "drag");
        // Another press on the paper, before the interval ends.
        click(cx, on);
        wait(cx, 100);
        press(cx, point(px(2.), on.y), 1);
        assert!(opens(cx).is_empty(), "another press");
        // A scroll.
        click(cx, on);
        wait(cx, 100);
        view.update(cx, |v, cx| {
            v.scroll(crate::paper_view::Scroll::Line(1.), cx)
        });
        assert!(opens(cx).is_empty(), "scroll");
        // Citation 1 leads to a reference with no source.
        view.update(cx, |v, cx| v.scroll(crate::paper_view::Scroll::Top, cx));
        cx.run_until_parked();
        let start = line_start(cx, "text-0-0");
        let two = rest_on(cx, &view, start, 1);
        click(cx, two);
        assert!(opens(cx).is_empty(), "no source");
    }

    #[gpui::test]
    fn the_jump_goes_to_the_citations_own_reference_when_labels_repeat(cx: &mut TestAppContext) {
        let mut paper = linked();
        let same = |id: &str| reference(id, "[1]", "Same label.");
        let cited = para("P", vec![cite("bib.two", "1")]);
        paper
            .doc
            .blocks
            .splice(0..6, [cited, same("bib.one"), same("bib.two")]);
        let (view, cx) = open_paper(cx, paper, |_| {});
        let start = line_start(cx, "text-0-0");
        let on = rest_on(cx, &view, start, 0);
        press(cx, on, 2);
        assert_eq!(view.read_with(cx, |v, _| v.top_item()), 3, "block 2, not 1");
    }

    fn para(id: &str, spans: Vec<Span>) -> Block {
        Block {
            id: id.into(),
            kind: BlockKind::Paragraph(spans),
        }
    }

    #[gpui::test]
    fn a_citation_far_down_the_llama_2_paper_jumps_there(cx: &mut TestAppContext) {
        let mut paper = paper();
        paper.doc = document::parse_html(include_str!(
            "../../document/tests/fixtures/2307.09288v2.html"
        ))
        .unwrap();
        let cites = resolve(&paper.doc);
        let (block, cite) = paper
            .doc
            .blocks
            .iter()
            .enumerate()
            .find_map(|(block, b)| {
                let BlockKind::Paragraph(spans) = &b.kind else {
                    return None;
                };
                let plain = spans
                    .iter()
                    .all(|s| matches!(s, Span::Text(_) | Span::Cite { .. }));
                let cite = cites.spots(block, None).iter().find_map(|spot| spot.cite)?;
                (plain && cites.list[cite].target > block + 300).then_some((block, cite))
            })
            .expect("a paragraph cites a reference far below it");
        let target = cites.list[cite].target;
        let (view, cx) = open_paper(cx, paper, |_| {});
        view.update(cx, |v, cx| v.go_to(block + 1, cx));
        cx.run_until_parked();
        // The selector must outlive the call: a few bytes, once.
        let selector: &'static str = Box::leak(format!("text-{block}-0").into_boxed_str());
        let at = first_hit(cx, &view, selector, cite);
        press(cx, at, 2);
        assert_eq!(view.read_with(cx, |v, _| v.top_item()), target + 1);
    }

    #[gpui::test]
    fn a_double_click_on_a_citation_without_a_reference_selects_its_word(cx: &mut TestAppContext) {
        let (view, cx) = open_paper(cx, linked(), |_| {});
        let area = cx.debug_bounds("text-0-0").unwrap();
        let y = area.top() + px(6.);
        let mut x = area.left() + px(60.);
        let mut found = false;
        // The seven has no reference, so it is no hit: look for it between the two citations.
        while x < area.left() + px(160.) && !found {
            let at = point(x, y);
            cx.simulate_mouse_move(at, None, Modifiers::none());
            if view.read_with(cx, |v, _| v.cites.hovered()).is_none() {
                press(cx, at, 2);
                release(cx, at, 2);
                found = view.read_with(cx, |v, _| v.selected_text()).as_deref() == Some("7");
            }
            x += px(2.);
        }
        assert!(found);
        assert!(opens(cx).is_empty());
    }

    #[gpui::test]
    fn only_web_links_open_whatever_the_paper_says(cx: &mut TestAppContext) {
        for bad in ["JavaScript:alert(1)", "file:///etc/passwd", ""] {
            let (view, cx) = open_paper(cx, linked(), |list| list[0].source = Some(bad.into()));
            let start = line_start(cx, "text-0-0");
            let on = rest_on(cx, &view, start, 0);
            click(cx, on);
            assert!(opens(cx).is_empty(), "{bad:?}");
        }
    }

    #[gpui::test]
    fn the_preview_closes_on_leaving_and_on_scrolling_and_is_no_obstacle(cx: &mut TestAppContext) {
        let (view, cx, on) = on_first_citation(cx);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
        cx.simulate_mouse_move(point(px(2.), on.y), None, Modifiers::none());
        assert_eq!(open_preview(cx, &view), None, "leaving");
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
        cx.simulate_event(gpui::ScrollEvent {
            position: on,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-20.))),
            ..Default::default()
        });
        assert_eq!(open_preview(cx, &view), None, "scrolling");
    }

    #[gpui::test]
    fn a_drag_over_a_citation_opens_no_preview_and_keeps_selecting(cx: &mut TestAppContext) {
        let (view, cx, on) = on_first_citation(cx);
        // The drag starts on plain text at the line's start and runs over the citation.
        let from = line_start(cx, "text-0-0");
        press(cx, from, 1);
        cx.simulate_mouse_move(on, MouseButton::Left, Modifiers::none());
        wait(cx, 1000);
        assert_eq!(open_preview(cx, &view), None);
        release(cx, on, 1);
        assert!(view.read_with(cx, |v, _| v.selected_text().is_some()));
    }

    #[gpui::test]
    fn a_drag_inside_a_table_cell_citation_opens_nothing(cx: &mut TestAppContext) {
        // Table text can't be selected, so only the distance tells a drag from a click.
        let (view, cx) = open_paper(cx, linked(), |list| list[4].source = Some(B1.into()));
        let at = first_hit(cx, &view, "cited-4", 4);
        press(cx, at, 1);
        let end = at + point(px(12.), px(0.));
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        release(cx, end, 1);
        assert!(opens(cx).is_empty());
        // A pixel of movement is still a click.
        press(cx, at, 1);
        let near = at + point(px(1.), px(0.));
        cx.simulate_mouse_move(near, MouseButton::Left, Modifiers::none());
        release(cx, near, 1);
        assert_eq!(opens(cx), [B1]);
    }

    #[gpui::test]
    fn a_right_press_closes_the_preview_and_stops_a_pending_open(cx: &mut TestAppContext) {
        let right = |cx: &mut VisualTestContext, at| {
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none())
        };
        let (view, cx, on) = on_first_citation(cx);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
        right(cx, on);
        assert_eq!(open_preview(cx, &view), None);
        click(cx, on);
        wait(cx, 100);
        right(cx, on);
        assert!(opens(cx).is_empty());
    }
}
