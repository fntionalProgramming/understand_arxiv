//! Citation markers as links: which text is a citation and what it points to.
//! [`resolve`] runs off the UI thread when the paper opens; drawing only reads its result.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::Rc,
    time::Duration,
};

use document::{BlockKind, Document, LinkKind, resolve_links, source_url};
use gpui::{
    Anchor, AnyElement, AvailableSpace, Bounds, Context, DispatchPhase, HoverListenerMode,
    MouseButton, MouseDownEvent, MouseExitEvent, MouseUpEvent, Pixels, Point, Role, SharedString,
    Subscription, Task, TextLayout, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};

use crate::{
    clicks::{Clicks, Press},
    paper_view::PaperView,
    system,
    theme::Theme,
};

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
    /// The char offset its text starts at: with the citation it names this drawn marker.
    pub part: usize,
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

/// One drawn marker: which citation, and which text of it (the char offset the text starts at, as
/// a marker over several words is drawn in several texts), with where that text was drawn.
#[derive(Clone, Copy, PartialEq)]
pub struct Target {
    pub cite: usize,
    pub part: usize,
    pub text: Bounds<Pixels>,
}

/// The marker under the pointer and the line box there, reported by the text it's over on each
/// mouse move and taken by the paper's handler for that same event (so it's empty over margins).
#[derive(Clone, Copy)]
pub struct Seen {
    pub target: Target,
    pub line: Bounds<Pixels>,
}

pub type Hit = Rc<Cell<Option<Seen>>>;

/// Where each marker was drawn in the frame being drawn: `(citation, part)` to its text's bounds.
pub type Frame = Rc<RefCell<HashMap<(usize, usize), Bounds<Pixels>>>>;

/// Records, as its text is laid out, where the markers in it are drawn.
pub fn track(layout: TextLayout, keys: Vec<(usize, usize)>, frame: Frame) -> AnyElement {
    canvas(
        move |_, _, _| {
            let text = layout.bounds();
            frame
                .borrow_mut()
                .extend(keys.iter().map(|key| (*key, text)));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .into_any_element()
}

/// What to do about the two timers, and whether the paper needs drawing again.
#[derive(Debug, Default, PartialEq)]
struct Act {
    /// The 400 ms wait for the card of a citation.
    wait: Timer<usize>,
    /// The 300 ms grace time before the card closes.
    grace: Timer<()>,
    redraw: bool,
}

#[derive(Debug, Default, PartialEq, Clone, Copy)]
enum Timer<T> {
    #[default]
    Keep,
    Stop,
    Start(T),
}

/// The open card: the marker it belongs to and the spot on that marker's line it hangs from.
#[derive(Clone, Copy)]
struct Card {
    target: Target,
    spot: Bounds<Pixels>,
}

/// The rules for the hovered marker, the card and the dismissed marker. No window, no timers:
/// each event changes the state and says what the timers should do ([`Act`]), so the table is
/// tested without drawing anything. [`Cites`] applies the answers.
///
/// A *marker* is a citation plus the text it is drawn in ([`Target`]). H is the hovered marker,
/// C the open card, D the dismissed marker (its card was closed by a press or Esc, and it must not
/// open again by itself). "Over the card" means the pointer is on the card, which also makes the
/// paper unhovered.
///
/// | Event | H | D | C | Wait | Grace |
/// |---|---|---|---|---|---|
/// | move, no button, onto marker m | m | kept if m, else none | kept | start for m unless C or D is m | stop if C is m, else start if C |
/// | move, no button, onto the same marker | follows its text | | | | |
/// | move, no button, off a marker | none | none | kept | stop | start if C |
/// | move with a button held, pressed on the paper or anywhere else (a drag) | none | kept | kept | stop | |
/// | press (any button) anywhere in the window outside the card, a card open or not | kept | the marker under the press itself (its own exact hit, over glyphs only, even with no move before), else H, else kept | closed if open | stop | stop |
/// | release, including the second of a double-click | nothing changes until the next move | | | | |
/// | the second press of a double-click | as the press row | | | | |
/// | pointer into the card | | | kept | | stop |
/// | pointer out of the card | | | kept | | start if C |
/// | pointer leaves the paper, no button | none | none | kept | stop | start if C and not over the card |
/// | pointer leaves the paper in a drag | none | kept | kept | stop | start if C and not over the card |
/// | pointer leaves the window | none | none | closed | stop | stop |
/// | Esc, C open | as a press | | | | key stops |
/// | Esc, no C | nothing changes, the key goes on | | | | |
/// | scroll, jump, zoom, panel change | none | none | closed | stop | stop |
/// | H, C or D drawn elsewhere or not drawn | none | none | closed | stop | stop |
/// | wait ends for m, with room | m | | opened | | stop |
/// | wait ends for m, no room | m | | none (so Esc isn't spent on an invisible card) | | stop |
/// | C has no room any more | | | closed after the frame | | stop |
/// | grace ends | | | closed | | |
/// | another paper opens | everything is dropped with the view, timers included | | | | |
///
/// Clicks on a marker (`clicks.rs`) have their own table and state. The two work side by side: a
/// press is heard by both (it closes the card and dismisses its marker here, and starts or ends a
/// click there), and anything that moves the text (the "scroll, jump, zoom, panel change" row, a
/// paper opening) also ends a click that is waiting to open. Neither's state depends on the other's.
///
/// Markers are compared by citation number: every drawn part of one citation (each word of a
/// flow) is that citation, so moving between its words changes nothing.
///
/// Not handled yet: Esc closing a card in another window.
#[derive(Default)]
struct Rules {
    hover: Option<Target>,
    dismissed: Option<Target>,
    card: Option<Card>,
    over_card: bool,
    /// The line of text the pointer is on, and where the pointer is.
    line: Bounds<Pixels>,
    pointer: Point<Pixels>,
}

impl Rules {
    fn cites(&self) -> (Option<usize>, Option<usize>, Option<usize>) {
        (
            self.hover.map(|t| t.cite),
            self.dismissed.map(|t| t.cite),
            self.card.map(|c| c.target.cite),
        )
    }

    /// The pointer moved over the paper onto `seen` (or off any marker).
    fn moved(&mut self, pointer: Point<Pixels>, seen: Option<Seen>, dragging: bool) -> Act {
        self.pointer = pointer;
        if let Some(seen) = seen {
            self.line = seen.line;
        }
        if dragging {
            let was = self.hover.take().is_some();
            return Act {
                wait: Timer::Stop,
                redraw: was,
                ..Act::default()
            };
        }
        let target = seen.map(|seen| seen.target);
        if target.map(|t| t.cite) != self.dismissed.map(|t| t.cite) {
            self.dismissed = None;
        }
        let before = self.hover.map(|t| t.cite);
        // The marker follows the text it's drawn in, which can change under the pointer.
        self.hover = target;
        let (hover, dismissed, card) = self.cites();
        if hover == before {
            return Act::default();
        }
        Act {
            // A new marker restarts the wait; moving within one, or a redraw, doesn't.
            wait: match hover {
                Some(cite) if card != Some(cite) && dismissed != Some(cite) => Timer::Start(cite),
                _ => Timer::Stop,
            },
            // Crossing another marker doesn't end the countdown early, or restart it.
            grace: match (hover, card) {
                (Some(h), Some(c)) if h == c => Timer::Stop,
                (_, Some(_)) => Timer::Start(()),
                _ => Timer::Keep,
            },
            redraw: true,
        }
    }

    /// The pointer left the paper. Onto the card, which also unhovers the paper, it doesn't
    /// count: the card says so itself, in whichever order the two hear it.
    fn left_paper(&mut self, dragging: bool) -> Act {
        let was = self.hover.take().is_some();
        // Really leaving the marker, unless a drag from the press that dismissed it carried it.
        if !dragging {
            self.dismissed = None;
        }
        Act {
            wait: Timer::Stop,
            grace: if self.card.is_some() && !self.over_card {
                Timer::Start(())
            } else {
                Timer::Keep
            },
            redraw: was,
        }
    }

    fn over_card(&mut self, over: bool) -> Act {
        self.over_card = over;
        Act {
            grace: match (over, self.card.is_some()) {
                (true, _) => Timer::Stop,
                (false, true) => Timer::Start(()),
                _ => Timer::Keep,
            },
            ..Act::default()
        }
    }

    /// A press or Esc: closes the card, and the marker under the pointer must not open it again
    /// by itself.
    fn close(&mut self) -> Act {
        self.close_for(None)
    }

    /// [`Self::close`] for a press that found `pressed` under it. That exact hit is the one to
    /// remember: with no move before the press, the hover knows nothing yet.
    fn close_for(&mut self, pressed: Option<Target>) -> Act {
        // A press while the hover is empty (the second press of a double-click, after a small
        // drag) keeps what the first one dismissed.
        self.dismissed = pressed.or(self.hover).or(self.dismissed);
        let was = self.dismiss().redraw;
        Act {
            wait: Timer::Stop,
            grace: Timer::Stop,
            redraw: was,
        }
    }

    /// The text under the pointer changed, or the pointer is gone: forget what was under it.
    fn reset(&mut self) -> Act {
        let was = self.hover.take().is_some();
        let mut act = self.close();
        self.dismissed = None;
        act.redraw |= was;
        act
    }

    /// The grace time ended: closes the card, leaving the rest alone.
    fn dismiss(&mut self) -> Act {
        self.over_card = false;
        Act {
            grace: Timer::Stop,
            redraw: self.card.take().is_some(),
            ..Act::default()
        }
    }

    /// Where a card would hang from: a spot on the line under the pointer, so it never covers the
    /// glyphs there.
    fn spot(&self) -> Bounds<Pixels> {
        let (at, line) = (self.pointer, self.line);
        Bounds::new(
            point(at.x - px(8.), line.top()),
            gpui::size(px(16.), line.size.height),
        )
    }

    /// The wait for `cite` ended.
    fn show(&mut self, cite: usize, fits: bool) -> Act {
        let Some(target) = self.hover.filter(|t| t.cite == cite) else {
            return Act::default();
        };
        let spot = self.spot();
        // No room: no card, so nothing invisible is open to take the next Esc.
        self.card = fits.then_some(Card { target, spot });
        Act {
            wait: Timer::Stop,
            grace: Timer::Stop,
            redraw: true,
        }
    }
}

/// What the paper knows about citations while it's open: the rules and their timers.
#[derive(Default)]
pub struct Cites {
    list: Vec<Citation>,
    pub hit: Hit,
    pub frame: Frame,
    rules: Rules,
    /// Waits out [`DELAY`]; dropping it cancels the wait.
    wait: Option<Task<()>>,
    /// Counts down [`GRACE`]; dropping it cancels it.
    grace: Option<Task<()>>,
    /// What a press and a release on a citation lead to (`clicks.rs`).
    clicks: Clicks,
    /// Waits out the double-click time after a click, then opens the source. Dropping it cancels
    /// the open; it holds the view only weakly.
    open: Option<Task<()>>,
    /// Whether the notes and contents panels were open when last drawn.
    panels: (bool, bool),
    /// Esc closes an open card wherever the focus is, before anything else sees the key.
    _escape: Option<Subscription>,
}

/// The card's line height, its padding and border in px, and the most lines of text it shows.
const LINE: f32 = 20.;
const CARD_PADDING: f32 = 26.;
const MAX_LINES: f32 = 8.;

/// The narrowest card worth showing, and the room kept between the card and the window's edge.
const MIN_WIDTH: f32 = 120.;
const EDGE: f32 = 8.;

/// The size of the card that fits beside the line `spot` in a window of `view` size, or `None`
/// when there is no room for the label and one line of text. The one check for opening a card,
/// drawing it and keeping it open: above or below the line (whichever has more room, less 12 px
/// for the gap and the margin), at most 360 px wide and 16 px narrower than the window.
fn room(
    spot: Bounds<Pixels>,
    view: gpui::Size<Pixels>,
    has_label: bool,
) -> Option<(Pixels, Pixels, usize)> {
    let width = px(360.).min(view.width - px(2. * EDGE));
    let height = spot.top().max(view.height - spot.bottom()) - px(12.);
    let label = if has_label { LINE } else { 0. };
    let lines = ((height.as_f32() - CARD_PADDING - label) / LINE)
        .floor()
        .min(MAX_LINES);
    (width.as_f32() >= MIN_WIDTH && lines >= 1.).then_some((width, height, lines as usize))
}

/// How long the card stays after the pointer leaves, so it can be reached across the gap.
const GRACE: Duration = Duration::from_millis(300);

/// How long the pointer rests on a citation before its card opens.
const DELAY: Duration = Duration::from_millis(400);

impl Cites {
    pub fn set_list(&mut self, list: Vec<Citation>) {
        self.list = list;
    }

    /// Carries out what the rules ask of the timers.
    fn apply(&mut self, act: Act, window: &mut Window, cx: &mut Context<PaperView>) {
        match act.wait {
            Timer::Keep => {}
            Timer::Stop => self.wait = None,
            Timer::Start(cite) => {
                self.wait = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(DELAY).await;
                    this.update_in(cx, |view, window, cx| {
                        view.cites.show(cite, window.viewport_size(), cx)
                    })
                    .ok();
                }));
            }
        }
        match act.grace {
            Timer::Keep => {}
            Timer::Stop => self.grace = None,
            Timer::Start(()) => {
                if self.grace.is_none() {
                    self.grace = Some(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(GRACE).await;
                        this.update(cx, |view, cx| view.cites.dismiss(cx)).ok();
                    }));
                }
            }
        }
        if act.redraw {
            cx.notify();
        }
    }

    /// [`Self::apply`] for the events that have no window to hand: they only stop timers.
    fn apply_stopping(&mut self, act: Act, cx: &mut Context<PaperView>) {
        debug_assert!(
            !matches!(act.wait, Timer::Start(_)) && !matches!(act.grace, Timer::Start(()))
        );
        if act.wait == Timer::Stop {
            self.wait = None;
        }
        if act.grace == Timer::Stop {
            self.grace = None;
        }
        if act.redraw {
            cx.notify();
        }
    }

    /// Esc with a card open closes it and goes no further, so an open note keeps its text.
    /// With none open the key goes on as before, in the paper and in text fields.
    pub fn watch_escape(&mut self, cx: &mut Context<PaperView>) {
        let view = cx.weak_entity();
        self._escape = Some(cx.intercept_keystrokes(move |event, _, cx| {
            let key = &event.keystroke;
            if key.key == "escape" && !key.modifiers.modified() {
                let closed = view
                    .update(cx, |view, cx| view.close_preview(cx))
                    .unwrap_or(false);
                if closed {
                    cx.stop_propagation();
                }
            }
        }));
    }

    /// Called as the paper is drawn: opening or closing a side panel moves the text, so what was
    /// under the pointer is no longer known. Quiet, as it runs while drawing.
    pub fn follow_panels(&mut self, notes: bool, contents: bool) {
        if self.panels != (notes, contents) {
            self.panels = (notes, contents);
            let act = self.rules.reset();
            self.wait = None;
            self.grace = None;
            self.cancel_open();
            debug_assert!(act.wait == Timer::Stop);
        }
    }

    /// Last in the paper's tree, so it paints after the texts: if a marker the pointer or the card
    /// depends on wasn't drawn where it was, or at all, forget the hover and close the card. The
    /// change is made after the frame, and only when there is something to forget, so a frame
    /// never asks for another.
    pub fn watch(&self, cx: &mut Context<PaperView>) -> AnyElement {
        let r = &self.rules;
        let watched: Vec<Target> = [r.hover, r.card.map(|c| c.target), r.dismissed]
            .into_iter()
            .flatten()
            .collect();
        let card = r.card.map(|c| {
            let has_label = self
                .list
                .get(c.target.cite)
                .is_some_and(|c| !c.label.is_empty());
            (c.spot, has_label)
        });
        let (frame, view) = (self.frame.clone(), cx.weak_entity());
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                // A card that has lost its room (the window shrank) isn't drawn, so it mustn't
                // stay open to take the next Esc.
                if card.is_some_and(|(spot, label)| {
                    room(spot, window.viewport_size(), label).is_none()
                }) {
                    let view = view.clone();
                    window.defer(cx, move |_, cx| {
                        view.update(cx, |view, cx| view.cites.dismiss(cx)).ok();
                    });
                }
                let drawn = std::mem::take(&mut *frame.borrow_mut());
                let moved = watched
                    .iter()
                    .any(|t| drawn.get(&(t.cite, t.part)) != Some(&t.text));
                if moved {
                    window.defer(cx, move |_, cx| {
                        view.update(cx, |view, cx| view.cites.text_moved(cx)).ok();
                    });
                }
            },
        )
        .absolute()
        .into_any_element()
    }

    /// Hears the pointer leave the window from anywhere in it, hovered or not, and forgets
    /// what was under it. Also hears every press, with any button, before anything can stop it.
    pub fn window_events(cx: &mut Context<PaperView>) -> AnyElement {
        let view = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let exits = view.clone();
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        exits.update(cx, |view, cx| view.cites.reset(cx)).ok();
                    }
                });
                let releases = view.clone();
                let view = view.clone();
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        view.update(cx, |view, cx| view.cites.press_anywhere(cx))
                            .ok();
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        // As for a press: what an earlier event reported is not this release's.
                        releases.update(cx, |view, _| view.cites.hit.take()).ok();
                    }
                });
            },
        )
        .absolute()
        .into_any_element()
    }

    #[cfg(test)]
    pub(crate) fn hovered(&self) -> Option<usize> {
        self.rules.hover.map(|t| t.cite)
    }

    #[cfg(test)]
    pub(crate) fn open_card(&self) -> Option<usize> {
        self.rules.card.map(|c| c.target.cite)
    }

    /// True over a citation that leads to a reference.
    pub fn pointing(&self) -> bool {
        self.rules.hover.is_some()
    }

    /// The pointer moved over the paper: reads what the texts under it reported. While a button
    /// is held for a drag, citations are not hovered: a card would block the drag.
    pub fn moved(
        &mut self,
        pointer: Point<Pixels>,
        dragging: bool,
        window: &mut Window,
        cx: &mut Context<PaperView>,
    ) {
        let seen = self.take_hit();
        let act = self.rules.moved(pointer, seen, dragging);
        self.apply(act, window, cx);
    }

    /// What the texts under the pointer reported for the event being handled, once.
    fn take_hit(&mut self) -> Option<Seen> {
        self.hit
            .take()
            .filter(|seen| seen.target.cite < self.list.len())
    }

    /// A press on the paper: closes the card, and the citation it landed on, hovered or not, is
    /// remembered so its card doesn't open by itself. It may also start a click. The second press
    /// of a double-click on a citation says which list item to jump to: its reference.
    pub fn pressed(
        &mut self,
        button: MouseButton,
        count: usize,
        cx: &mut Context<PaperView>,
    ) -> Option<usize> {
        let pressed = self.take_hit().map(|seen| seen.target);
        let press = self.clicks.press(button, count, pressed.map(|t| t.cite));
        let act = self.rules.close_for(pressed);
        self.apply_stopping(act, cx);
        match press {
            // List item = block index + 1: the title is the first item.
            Press::Jump(cite) => self.list.get(cite).map(|c| c.target + 1),
            Press::Plain => None,
        }
    }

    /// The release that ends a press on the paper. After a click on a citation the double-click
    /// time passes before its source opens, so a second click can jump instead.
    pub fn released(
        &mut self,
        button: MouseButton,
        selected: bool,
        window: &mut Window,
        cx: &mut Context<PaperView>,
    ) {
        let on = self.take_hit().map(|seen| seen.target.cite);
        let Some(id) = self.clicks.release(button, on, selected) else {
            return;
        };
        let wait = system::double_click_interval();
        self.open = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |view, cx| view.cites.open_source(id, cx))
                .ok();
        }));
    }

    /// The wait of press `id` ended: opens the source of the citation it was on, if it has one.
    fn open_source(&mut self, id: u64, cx: &mut Context<PaperView>) {
        let Some(cite) = self.clicks.fire(id) else {
            return;
        };
        self.open = None;
        if let Some(url) = self.list.get(cite).and_then(|c| c.source.as_deref()) {
            system::open_url(url, cx);
        }
    }

    /// Ends a click that is waiting to open.
    fn cancel_open(&mut self) {
        self.clicks.cancel();
        self.open = None;
    }

    /// The text moved or was replaced (the wheel, keys, zoom, a jump, a panel, another paper):
    /// what was under the pointer is unknown and no click is waiting any more.
    pub fn text_moved(&mut self, cx: &mut Context<PaperView>) {
        self.cancel_open();
        self.reset(cx);
    }

    fn show(&mut self, cite: usize, view: gpui::Size<Pixels>, cx: &mut Context<PaperView>) {
        let spot = self.rules.spot();
        let has_label = self.list.get(cite).is_some_and(|c| !c.label.is_empty());
        let act = self.rules.show(cite, room(spot, view, has_label).is_some());
        self.apply_stopping(act, cx);
    }

    /// The grace time ended.
    fn dismiss(&mut self, cx: &mut Context<PaperView>) {
        let act = self.rules.dismiss();
        self.apply_stopping(act, cx);
    }

    /// Closes the card at once (Esc, any press outside it) and drops the wait. The pointer stays
    /// on its marker, which is remembered so the card doesn't open again by itself. True if it
    /// was open.
    pub fn close(&mut self, cx: &mut Context<PaperView>) -> bool {
        let was = self.rules.card.is_some();
        let act = self.rules.close();
        self.apply_stopping(act, cx);
        was
    }

    /// A press with any button anywhere in the window, heard first: it ends the wait for a card
    /// and closes one open, unless the press is on the card itself.
    fn press_anywhere(&mut self, cx: &mut Context<PaperView>) {
        // Whatever an earlier event reported is not this press's: the texts under it report again.
        self.hit.take();
        self.cancel_open();
        if !self.rules.over_card {
            self.close(cx);
        }
    }

    /// Esc: closes the card if there is one, and says so. With none, nothing changes at all.
    pub fn escape(&mut self, cx: &mut Context<PaperView>) -> bool {
        self.rules.card.is_some() && self.close(cx)
    }

    /// [`Self::close`], and forget the hover as well: the text under the pointer has changed or
    /// the pointer is gone. The next real move works out the hover again.
    pub fn reset(&mut self, cx: &mut Context<PaperView>) {
        let act = self.rules.reset();
        self.apply_stopping(act, cx);
    }

    /// The pointer left the paper.
    pub fn left_paper(&mut self, dragging: bool, window: &mut Window, cx: &mut Context<PaperView>) {
        let act = self.rules.left_paper(dragging);
        self.apply(act, window, cx);
    }

    fn over_card(&mut self, over: bool, window: &mut Window, cx: &mut Context<PaperView>) {
        let act = self.rules.over_card(over);
        self.apply(act, window, cx);
    }

    /// The card of the citation the pointer rested on, near where it rested.
    pub fn preview(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<PaperView>,
    ) -> Option<AnyElement> {
        let Card { target, spot } = self.rules.card?;
        let citation = self.list.get(target.cite)?;
        let (width, height, lines) =
            room(spot, window.viewport_size(), !citation.label.is_empty())?;
        let label = (!citation.label.is_empty()).then(|| {
            div()
                .debug_selector(|| "citation-label".into())
                .truncate()
                .text_color(theme.muted)
                .child(citation.label.clone())
        });
        let card =
            div()
                .id("citation-preview")
                .debug_selector(|| "citation-preview".into())
                .max_w(width)
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(theme.divider)
                .bg(theme.surface)
                .shadow_md()
                .text_size(px(14.))
                .line_height(px(LINE))
                .max_h(height)
                .overflow_hidden()
                .text_color(theme.text)
                // Nothing under it reacts to the pointer, and a press on it isn't a press on the paper.
                .block_mouse_except_scroll()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // A key press clears ordinary hover, which would end the card under a still pointer.
                .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                .on_hover(cx.listener(|view, over: &bool, window, cx| {
                    view.cites.over_card(*over, window, cx)
                }))
                // Any button, anywhere else: the toolbar and the margins included.
                .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                    view.cites.close(cx);
                }))
                .children(label)
                .child(
                    div()
                        .debug_selector(|| "citation-text".into())
                        .line_clamp(lines)
                        .child(citation.text.clone()),
                );
        // Below the line, or above it where there is no room, and inside the window.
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
    use std::{sync::Arc, time::Duration};

    use document::{Block, BlockKind, Cell, Grid, Span};
    use gpui::{
        Bounds, Entity, Focusable, Modifiers, MouseButton, Pixels, TestAppContext,
        VisualTestContext, point, px,
    };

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
                .with_contents(crate::contents::sections(&paper.doc), false)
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
        assert_eq!(view.read_with(cx, |v, _| v.cites.hovered()), None);
        assert!(!hand(cx));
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
    fn another_citation_restarts_the_wait_but_a_redraw_and_small_moves_do_not(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = open(cx);
        let start = line_start(cx, "text-0-0");
        let first = rest_on(cx, &view, start, 0);
        wait(cx, 300);
        // A redraw, and a move inside the same citation, leave the wait alone.
        view.update(cx, |_, cx| cx.notify());
        cx.simulate_mouse_move(first + point(px(1.), px(1.)), None, Modifiers::none());
        wait(cx, 100);
        assert_eq!(open_preview(cx, &view), Some(0));
        // Resting on the second citation starts its own 400 ms.
        view.update(cx, |v, cx| {
            v.cites.reset(cx);
            cx.notify();
        });
        rest_on(cx, &view, start, 1);
        wait(cx, 300);
        rest_on(cx, &view, start, 0);
        wait(cx, 300);
        assert_eq!(open_preview(cx, &view), None);
        wait(cx, 100);
        assert_eq!(open_preview(cx, &view), Some(0));
    }

    /// Opens the preview of the first citation of the first paragraph; returns the line's start.
    fn open_first(cx: &mut VisualTestContext, view: &Entity<PaperView>) -> gpui::Point<Pixels> {
        let start = line_start(cx, "text-0-0");
        cx.simulate_mouse_move(start, None, Modifiers::none());
        rest_on(cx, view, start, 0);
        wait(cx, 400);
        assert_eq!(open_preview(cx, view), Some(0));
        start
    }

    /// Like [`open_first`], but returns where the pointer rests on the citation.
    fn open_on(cx: &mut VisualTestContext, view: &Entity<PaperView>) -> gpui::Point<Pixels> {
        let start = line_start(cx, "text-0-0");
        let on = rest_on(cx, view, start, 0);
        wait(cx, 400);
        assert_eq!(open_preview(cx, view), Some(0));
        on
    }

    #[gpui::test]
    fn leaving_the_citation_starts_a_grace_time_that_ends_in_a_close(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let start = open_first(cx, &view);
        cx.simulate_mouse_move(point(px(2.), start.y), None, Modifiers::none());
        wait(cx, 299);
        assert_eq!(open_preview(cx, &view), Some(0));
        wait(cx, 1);
        assert_eq!(open_preview(cx, &view), None);
    }

    #[gpui::test]
    fn the_pointer_can_cross_to_the_preview_and_a_press_in_it_keeps_it(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let start = open_first(cx, &view);
        let card = cx.debug_bounds("citation-preview").unwrap();
        // Out of the citation and onto the card: the paper is unhovered, the preview stays.
        cx.simulate_mouse_move(point(px(2.), start.y), None, Modifiers::none());
        wait(cx, 100);
        cx.simulate_mouse_move(card.center(), None, Modifiers::none());
        wait(cx, 1000);
        assert_eq!(open_preview(cx, &view), Some(0));
        // A key press clears ordinary hover; the preview must not end under a still pointer.
        cx.simulate_keystrokes("x");
        wait(cx, 1000);
        assert_eq!(open_preview(cx, &view), Some(0));
        cx.simulate_click(card.center(), Modifiers::none());
        wait(cx, 1000);
        assert_eq!(open_preview(cx, &view), Some(0));
        // Leaving the card starts the countdown again.
        cx.simulate_mouse_move(point(px(2.), start.y), None, Modifiers::none());
        wait(cx, 299);
        assert_eq!(open_preview(cx, &view), Some(0));
        wait(cx, 1);
        assert_eq!(open_preview(cx, &view), None);
    }

    #[gpui::test]
    fn crossing_another_citation_neither_ends_the_grace_early_nor_stops_its_own_wait(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = open(cx);
        // Leave the first citation for the plain text after it.
        let mut gap = open_on(cx, &view);
        while view.read_with(cx, |v, _| v.cites.hovered()) == Some(0) {
            gap.x += px(2.);
            cx.simulate_mouse_move(gap, None, Modifiers::none());
        }
        wait(cx, 100);
        rest_on(cx, &view, gap, 1);
        wait(cx, 199);
        assert_eq!(open_preview(cx, &view), Some(0));
        wait(cx, 1);
        assert_eq!(
            open_preview(cx, &view),
            None,
            "the grace time ended on time"
        );
        // The second citation's own 400 ms started when the pointer got there, 200 ms ago.
        wait(cx, 199);
        assert_eq!(open_preview(cx, &view), None);
        wait(cx, 1);
        assert_eq!(open_preview(cx, &view), Some(1));
    }

    #[gpui::test]
    fn escape_scrolling_a_press_outside_and_leaving_the_window_close_it_at_once(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = open(cx);
        cx.update(|window, cx| {
            crate::paper_view::bind_keys(cx);
            window.focus(&view.focus_handle(cx), cx);
        });
        let start = open_first(cx, &view);
        let reopen = |cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(point(px(2.), start.y), None, Modifiers::none());
            wait(cx, 300);
            open_first(cx, &view);
        };
        cx.simulate_keystrokes("escape");
        assert_eq!(open_preview(cx, &view), None);
        reopen(cx);
        cx.simulate_event(gpui::ScrollEvent {
            position: start,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-20.))),
            ..Default::default()
        });
        assert_eq!(open_preview(cx, &view), None);
        reopen(cx);
        reopen(cx);
        // The wheel works over the card too, and closes it.
        let card = cx.debug_bounds("citation-preview").unwrap();
        cx.simulate_mouse_move(card.center(), None, Modifiers::none());
        cx.simulate_event(gpui::ScrollEvent {
            position: card.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-20.))),
            ..Default::default()
        });
        assert_eq!(open_preview(cx, &view), None);
        reopen(cx);
        cx.simulate_mouse_down(point(px(2.), start.y), MouseButton::Left, Modifiers::none());
        assert_eq!(open_preview(cx, &view), None);
        reopen(cx);
        cx.simulate_event(gpui::MouseExitEvent {
            position: start,
            ..Default::default()
        });
        assert_eq!(open_preview(cx, &view), None);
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

    fn open_doc(
        cx: &mut TestAppContext,
        blocks: Vec<Block>,
    ) -> (Entity<PaperView>, &mut VisualTestContext) {
        let mut paper = paper();
        paper.doc = Document { blocks };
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

    fn para(id: &str, spans: Vec<Span>) -> Block {
        Block {
            id: id.into(),
            kind: BlockKind::Paragraph(spans),
        }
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

    /// Checks that each paragraph's node sits on the first glyphs of its marker; returns how many
    /// paragraphs have the marker start on a later line.
    fn nodes_sit_on_their_markers(
        cx: &mut TestAppContext,
        words: std::ops::Range<usize>,
        marker: &str,
    ) -> usize {
        let mut blocks: Vec<Block> = words
            .map(|n| {
                para(
                    &format!("p{n}"),
                    vec![
                        text(&"word ".repeat(n)),
                        cite("bib.b1", marker),
                        text(" tail"),
                    ],
                )
            })
            .collect();
        blocks.push(reference("bib.b1", "[22]", "body"));
        let count = blocks.len() - 1;
        let (view, cx) = open_doc(cx, blocks);
        let mut later = 0;
        for k in 0..count {
            let selector: &'static str = Box::leak(format!("text-{k}-0").into_boxed_str());
            let name: &'static str = Box::leak(format!("citation-link-{k}").into_boxed_str());
            let top = cx.debug_bounds(selector).expect("the text is drawn").top();
            let hit = first_hit(cx, &view, selector, k);
            let node = cx.debug_bounds(name).expect("a node for it");
            // The node is where the first glyphs are: on their line, starting at them.
            assert!(
                node.top() <= hit.y && hit.y < node.bottom(),
                "{k}: {node:?} {hit:?}"
            );
            assert!(
                (node.left() - hit.x).abs() <= px(4.),
                "{k}: {node:?} {hit:?}"
            );
            later += usize::from(hit.y > top + px(23.));
        }
        later
    }

    #[gpui::test]
    fn the_link_node_starts_where_the_marker_starts_even_at_a_soft_wrap(cx: &mut TestAppContext) {
        // One line holds about 16 words, so these markers start the first or the second line.
        assert!(nodes_sit_on_their_markers(cx, 13..20, "Smith") > 0);
    }

    #[gpui::test]
    fn the_link_node_of_a_marker_across_a_wrap_starts_on_its_first_part(cx: &mut TestAppContext) {
        let marker = "alpha beta gamma delta epsilon zeta eta theta";
        nodes_sit_on_their_markers(cx, 11..19, marker);
    }

    #[gpui::test]
    fn a_drag_paused_on_a_citation_opens_no_preview_and_keeps_selecting(cx: &mut TestAppContext) {
        let mut blocks = vec![para(
            "a",
            vec![
                text("Start here "),
                cite("bib.b1", "22"),
                text(" and more text"),
            ],
        )];
        for i in 0..4 {
            blocks.push(para(
                &format!("b{i}"),
                vec![text(&"following text ".repeat(4))],
            ));
        }
        blocks.push(reference(
            "bib.b1",
            "[22]",
            &"A long reference text. ".repeat(12),
        ));
        let (view, cx) = open_doc(cx, blocks);
        let start = line_start(cx, "text-0-0");
        let none = Modifiers::none();
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        let mut at = start;
        // Drag along the line until the pointer is over the citation, then pause.
        while view.read_with(cx, |v, _| v.cites.hovered()).is_none() && at.x < start.x + px(300.) {
            at.x += px(2.);
            cx.simulate_mouse_move(at, MouseButton::Left, none);
        }
        wait(cx, 1000);
        assert_eq!(open_preview(cx, &view), None, "no preview during a drag");
        assert!(cx.debug_bounds("citation-preview").is_none());
        // Keep dragging down: nothing is in the way.
        let below = cx.debug_bounds("text-2-0").unwrap();
        let to = point(at.x + px(10.), below.top() + px(6.));
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        wait(cx, 1000);
        let selected = view.read_with(cx, |v, _| v.selected_text()).unwrap();
        assert!(
            selected.starts_with("Start here 22 and more text\n\n"),
            "{selected}"
        );
        assert!(
            selected.contains(&"following text ".repeat(4)),
            "{selected}"
        );
        // Into the third paragraph: the drag was not stopped on the citation.
        assert_eq!(selected.split("\n\n").count(), 3, "{selected}");
        assert_eq!(open_preview(cx, &view), None, "none after the release");
    }

    #[gpui::test]
    fn the_card_stays_in_the_window_and_off_the_citation_under_the_pointer(
        cx: &mut TestAppContext,
    ) {
        // A small window: every paragraph is a few lines, so citations end up near the top, the
        // bottom and the right edge.
        let mut blocks: Vec<Block> = (6..16)
            .map(|n| {
                para(
                    &format!("p{n}"),
                    vec![
                        text(&"word ".repeat(n)),
                        cite("bib.b1", "Smith"),
                        text(" tail"),
                    ],
                )
            })
            .collect();
        blocks.push(reference(
            "bib.b1",
            "[22]",
            &"A long reference text. ".repeat(12),
        ));
        let count = blocks.len() - 1;
        let (view, cx) = open_doc(cx, blocks);
        let window = Bounds::new(point(px(0.), px(0.)), gpui::size(px(420.), px(640.)));
        cx.simulate_resize(window.size);
        cx.run_until_parked();
        let (mut below, mut above, mut right_edge) = (0, 0, 0);
        for k in 0..count {
            let selector: &'static str = Box::leak(format!("text-{k}-0").into_boxed_str());
            let Some(area) = cx.debug_bounds(selector) else {
                continue;
            };
            if area.bottom() > window.bottom() || area.top() < window.top() {
                continue;
            }
            // Away from the previous card, then onto this citation.
            cx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
            wait(cx, 300);
            let on = first_hit(cx, &view, selector, k);
            wait(cx, 400);
            assert_eq!(open_preview(cx, &view), Some(k), "{k}");
            let card = cx.debug_bounds("citation-preview").unwrap();
            assert!(!card.contains(&on), "{k}: {card:?} covers {on:?}");
            assert!(
                card.left() >= window.left()
                    && card.right() <= window.right()
                    && card.top() >= window.top()
                    && card.bottom() <= window.bottom(),
                "{k}: {card:?} is outside {window:?}"
            );
            // A press on the citation is a press on the paper, not on the card.
            cx.simulate_mouse_down(on, MouseButton::Left, Modifiers::none());
            assert_eq!(open_preview(cx, &view), None, "{k}");
            cx.simulate_mouse_up(on, MouseButton::Left, Modifiers::none());
            below += usize::from(card.top() > on.y);
            above += usize::from(card.bottom() < on.y);
            right_edge += usize::from(on.x > window.right() - px(120.));
        }
        assert!(
            below > 0 && above > 0 && right_edge > 0,
            "{below} {above} {right_edge}"
        );
    }

    /// Opens the first preview, then runs `close` and says whether the card is gone at once.
    fn closes_at_once(
        cx: &mut TestAppContext,
        close: impl FnOnce(&mut VisualTestContext, &Entity<PaperView>, gpui::Point<Pixels>),
    ) -> bool {
        let (view, cx) = open(cx);
        cx.update(|window, cx| {
            crate::paper_view::bind_keys(cx);
            window.focus(&view.focus_handle(cx), cx);
        });
        let on = open_on(cx, &view);
        close(cx, &view, on);
        // Not 300 ms later by the grace time: right away.
        open_preview(cx, &view).is_none()
    }

    #[gpui::test]
    fn a_right_press_on_the_paper_closes_it_at_once(cx: &mut TestAppContext) {
        assert!(closes_at_once(cx, |cx, _, on| {
            cx.simulate_mouse_down(on, MouseButton::Right, Modifiers::none());
        }));
    }

    #[gpui::test]
    fn a_press_on_the_toolbar_closes_it_at_once(cx: &mut TestAppContext) {
        assert!(closes_at_once(cx, |cx, _, _| {
            let button = cx
                .debug_bounds("tool-highlight")
                .expect("the toolbar")
                .center();
            cx.simulate_mouse_move(button, None, Modifiers::none());
            cx.simulate_mouse_down(button, MouseButton::Left, Modifiers::none());
        }));
    }

    #[gpui::test]
    fn jumping_to_another_place_closes_it_at_once(cx: &mut TestAppContext) {
        assert!(closes_at_once(cx, |cx, view, _| {
            view.update(cx, |v, cx| v.go_to(3, cx));
        }));
    }

    #[gpui::test]
    fn leaving_the_window_closes_it_at_once_after_a_key_or_from_the_toolbar(
        cx: &mut TestAppContext,
    ) {
        assert!(closes_at_once(cx, |cx, _, on| {
            cx.simulate_keystrokes("x");
            cx.simulate_event(gpui::MouseExitEvent {
                position: on,
                ..Default::default()
            });
        }));
        assert!(closes_at_once(cx, |cx, _, on| {
            let button = cx.debug_bounds("tool-highlight").unwrap().center();
            cx.simulate_mouse_move(button, None, Modifiers::none());
            cx.simulate_event(gpui::MouseExitEvent {
                position: on,
                ..Default::default()
            });
        }));
    }

    #[gpui::test]
    fn escape_closes_it_at_once_wherever_the_focus_is(cx: &mut TestAppContext) {
        assert!(closes_at_once(cx, |cx, _, _| {
            cx.update(|window, cx| window.blur(cx));
            cx.simulate_keystrokes("escape");
        }));
    }

    /// A paragraph that is one long citation, then enough plain ones to scroll through.
    fn long_citation_doc() -> Vec<Block> {
        let mut blocks = vec![para("a", vec![cite("bib.b1", &"word ".repeat(140))])];
        blocks.extend((0..80).map(|i| para(&format!("b{i}"), vec![text("plain")])));
        blocks.push(reference("bib.b1", "[22]", "body"));
        blocks
    }

    fn scroll_wheel(cx: &mut VisualTestContext, at: gpui::Point<Pixels>, dy: f32) {
        cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(dy))),
            ..Default::default()
        });
    }

    #[gpui::test]
    fn a_small_scroll_over_a_citation_lets_it_open_again_on_the_next_move(cx: &mut TestAppContext) {
        let (view, cx) = open_doc(cx, long_citation_doc());
        let start = line_start(cx, "text-0-0") + point(px(0.), px(30.));
        let on = rest_on(cx, &view, start, 0);
        scroll_wheel(cx, on, -2.);
        cx.simulate_mouse_move(on + point(px(1.), px(0.)), None, Modifiers::none());
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
    }

    #[gpui::test]
    fn scrolling_a_citation_away_takes_the_hand_with_it(cx: &mut TestAppContext) {
        let (view, cx) = open_doc(cx, long_citation_doc());
        let start = line_start(cx, "text-0-0");
        let on = rest_on(cx, &view, start, 0);
        scroll_wheel(cx, on, -3000.);
        cx.run_until_parked();
        wait(cx, 1000);
        assert!(!view.read_with(cx, |v, _| v.cites.pointing()));
        assert_eq!(open_preview(cx, &view), None);
        // The same from the keys, and from the automatic scroll.
        view.update(cx, |v, cx| v.scroll(crate::paper_view::Scroll::Top, cx));
        cx.run_until_parked();
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        view.update(cx, |v, cx| {
            v.scroll(crate::paper_view::Scroll::Line(1.), cx)
        });
        assert!(!view.read_with(cx, |v, _| v.cites.pointing()));
        view.update(cx, |v, cx| v.scroll(crate::paper_view::Scroll::Top, cx));
        cx.run_until_parked();
        rest_on(cx, &view, start, 0);
        view.update(cx, |v, cx| v.scroll_step(px(10.), cx));
        assert!(!view.read_with(cx, |v, _| v.cites.pointing()));
    }

    #[gpui::test]
    fn zooming_cancels_a_wait_for_text_that_has_moved(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        cx.update(|window, cx| {
            crate::paper_view::bind_keys(cx);
            window.focus(&view.focus_handle(cx), cx);
        });
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        view.update(cx, |v, cx| v.zoom(Some(0.5), cx));
        cx.run_until_parked();
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), None, "zoom");
        // The next real move works out the hover again.
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
    }

    #[gpui::test]
    fn opening_the_contents_cancels_a_wait_for_text_that_has_moved(cx: &mut TestAppContext) {
        let mut paper = paper();
        paper.doc.blocks.insert(
            0,
            Block {
                id: "S0".into(),
                kind: BlockKind::Heading {
                    level: 1,
                    number: Some("1".into()),
                    spans: vec![text("Intro")],
                },
            },
        );
        let cites = resolve(&paper.doc);
        let items = Arc::new(crate::paper_view::prepare_with(&paper, &cites));
        let sections = crate::contents::sections(&paper.doc);
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(items, Images::new(), cx)
                .with_texts(block_texts(&paper))
                .with_links(cites.list)
                .with_contents(sections, false)
        });
        cx.run_until_parked();
        let start = line_start(cx, "text-1-0");
        rest_on(cx, &view, start, 0);
        // The 220 px panel pushes the column right while the pointer stays where it is.
        view.update(cx, |v, cx| v.show_contents(true, cx));
        cx.run_until_parked();
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), None);
    }

    #[gpui::test]
    fn after_escape_the_preview_does_not_come_back_by_itself(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        cx.update(|window, cx| {
            crate::paper_view::bind_keys(cx);
            window.focus(&view.focus_handle(cx), cx);
        });
        let on = open_on(cx, &view);
        cx.simulate_keystrokes("escape");
        cx.simulate_mouse_move(on + point(px(1.), px(0.)), None, Modifiers::none());
        wait(cx, 2000);
        assert_eq!(open_preview(cx, &view), None);
        // Leaving the citation and coming back is a new visit.
        cx.simulate_mouse_move(point(px(2.), on.y), None, Modifiers::none());
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
    }

    #[gpui::test]
    fn a_marker_over_several_words_has_no_gap_between_them_at_fractional_widths(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = open(cx);
        // gpui rounds each word's box up, so a word's box is a little wider than its glyphs.
        for zoom in [0.1, 0.2, 0.3] {
            view.update(cx, |v, cx| v.zoom(Some(zoom), cx));
            cx.run_until_parked();
            let start = line_start(cx, "text-1-0");
            let mut seen = Vec::new();
            let mut x = start.x;
            while x < start.x + px(500.) {
                cx.simulate_mouse_move(point(x, start.y), None, Modifiers::none());
                seen.push(view.read_with(cx, |v, _| v.cites.hovered()));
                x += px(0.25);
            }
            // The citation is one run; the last word's own slack and the empty end are not it.
            assert_eq!(runs(&seen), [None, Some(2), None], "zoom +{zoom}");
        }
    }

    /// Rests on citations near the top, the middle and the bottom of a `width` by `height`
    /// window and checks each card: never over the pointer, never past any edge, never wider
    /// than `width` less 16 px, and absent when there is no room. Returns how many citations
    /// were tested and how many cards were shown.
    fn cards_fit(cx: &mut TestAppContext, label: &str, width: f32, height: f32) -> (usize, usize) {
        let mut blocks: Vec<Block> = (0..30)
            .map(|i| {
                para(
                    &format!("b{i}"),
                    vec![text("Text "), cite("bib.b1", "Smith et al"), text(" tail")],
                )
            })
            .collect();
        blocks.push(reference(
            "bib.b1",
            label,
            &"A long reference text. ".repeat(20),
        ));
        let (view, cx) = open_doc(cx, blocks);
        cx.simulate_resize(gpui::size(px(width), px(height)));
        cx.run_until_parked();
        // Citations whose first line can be pointed at, even if the window cuts the paragraph;
        // in a very short window the title fills it, so scroll one into view.
        let pointable = |cx: &mut VisualTestContext| -> Vec<usize> {
            (0..30)
                .filter(|k| {
                    let selector: &'static str = Box::leak(format!("text-{k}-0").into_boxed_str());
                    cx.debug_bounds(selector)
                        .is_some_and(|b| b.top() >= px(0.) && b.top() + px(8.) < px(height))
                })
                .collect()
        };
        let mut visible = pointable(cx);
        for _ in 0..10 {
            if !visible.is_empty() {
                break;
            }
            view.update(cx, |v, cx| {
                v.scroll(crate::paper_view::Scroll::Line(1.), cx)
            });
            cx.run_until_parked();
            visible = pointable(cx);
        }
        assert!(
            !visible.is_empty(),
            "w={width} h={height}: nothing to point at"
        );
        let picks = [
            visible[0],
            visible[visible.len() / 2],
            visible[visible.len() - 1],
        ];
        let (mut tested, mut shown) = (0, 0);
        for k in picks {
            let selector: &'static str = Box::leak(format!("text-{k}-0").into_boxed_str());
            cx.simulate_mouse_move(point(px(1.), px(height - 1.)), None, Modifiers::none());
            wait(cx, 400);
            let start = line_start(cx, selector);
            let on = rest_on(cx, &view, start, k);
            tested += 1;
            wait(cx, 400);
            let Some(card) = cx.debug_bounds("citation-preview") else {
                continue;
            };
            shown += 1;
            let window = Bounds::new(point(px(0.), px(0.)), gpui::size(px(width), px(height)));
            let at = format!("w={width} h={height} k={k}: {card:?}");
            assert!(!card.contains(&on), "{at} covers {on:?}");
            assert!(
                card.left() >= window.left()
                    && card.right() <= window.right()
                    && card.top() >= window.top()
                    && card.bottom() <= window.bottom(),
                "{at} leaves the window"
            );
            assert!(
                card.size.width <= px(f32::min(360., width - 16.)),
                "{at} is too wide"
            );
        }
        (tested, shown)
    }

    #[gpui::test]
    fn a_card_never_covers_its_citation_or_leaves_the_window_at_any_size(cx: &mut TestAppContext) {
        let long = "Touvron, Martin, Stone, Albert, Almahairi, Babaei, Bashlykov, Batra, Bhargava, Bhosale, Bhatt, Bia";
        assert_eq!(long.chars().count(), 98);
        for label in ["[22]", long, &"Very long label ".repeat(60)] {
            for height in [120., 250., 300., 400., 450., 500., 760., 1080.] {
                let (tested, _) = cards_fit(cx, label, 800., height);
                assert!(tested > 0, "h={height}: no citation was tested");
            }
            // Narrow windows, short and tall.
            for width in [240., 300., 350., 365., 370., 800.] {
                for height in [260., 300., 700.] {
                    let (tested, _) = cards_fit(cx, label, width, height);
                    assert!(tested > 0, "w={width} h={height}: no citation was tested");
                }
            }
        }
        // Room for a whole card shows one; room for nothing, none.
        assert!(cards_fit(cx, "[22]", 800., 760.).1 > 0);
        assert!(cards_fit(cx, "[22]", 370., 700.).1 > 0);
    }

    #[test]
    fn the_room_for_a_card_is_one_check() {
        let view = |w, h| gpui::size(px(w), px(h));
        let line = |top| Bounds::new(point(px(50.), px(top)), gpui::size(px(16.), px(23.)));
        // 20 px label + 20 px text + 26 px padding + 12 px = 78 px beside the line.
        assert!(room(line(40.), view(800., 40. + 23. + 78.), true).is_some());
        assert!(room(line(40.), view(800., 40. + 23. + 77.), true).is_none());
        // Without a label, 20 px less. Above the line counts too.
        assert!(room(line(60.), view(800., 100.), false).is_some());
        assert!(room(line(57.), view(800., 100.), true).is_none());
        // Width: 360, or the window less 16 px, or none below 120.
        assert_eq!(
            room(line(300.), view(800., 700.), true).unwrap().0,
            px(360.)
        );
        assert_eq!(
            room(line(300.), view(240., 700.), true).unwrap().0,
            px(224.)
        );
        assert!(room(line(300.), view(135., 700.), true).is_none());
        assert!(room(line(300.), view(136., 700.), true).is_some());
    }

    #[gpui::test]
    fn a_long_label_is_one_line_and_only_whole_lines_of_text_show(cx: &mut TestAppContext) {
        let label = "Very long label ".repeat(60);
        let mut blocks = vec![para(
            "a",
            vec![text("Text "), cite("bib.b1", "Smith"), text(" tail")],
        )];
        blocks.push(reference(
            "bib.b1",
            &label,
            &"A long reference text. ".repeat(40),
        ));
        let (view, cx) = open_doc(cx, blocks);
        cx.simulate_resize(gpui::size(px(800.), px(300.)));
        cx.run_until_parked();
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        wait(cx, 400);
        let card = cx.debug_bounds("citation-preview").expect("there is room");
        let label = cx.debug_bounds("citation-label").unwrap();
        assert!(label.size.height <= px(21.), "{label:?}");
        let text = cx.debug_bounds("citation-text").unwrap();
        // Whole 20 px lines only.
        assert_eq!(text.size.height.as_f32() % 20., 0., "{text:?}");
        assert!(card.size.height <= px(300.) - px(12.), "{card:?}");
    }

    #[gpui::test]
    fn a_click_on_the_citation_that_closed_its_card_does_not_open_it_again(
        cx: &mut TestAppContext,
    ) {
        let none = Modifiers::none();
        // A press, a 1 px drag, a release, then the pointer over the same citation.
        let (view, cx) = open(cx);
        let on = open_on(cx, &view);
        cx.simulate_mouse_down(on, MouseButton::Left, none);
        assert_eq!(open_preview(cx, &view), None);
        cx.simulate_mouse_move(on + point(px(1.), px(0.)), MouseButton::Left, none);
        cx.simulate_mouse_up(on + point(px(1.), px(0.)), MouseButton::Left, none);
        cx.simulate_mouse_move(on, None, none);
        wait(cx, 2000);
        assert_eq!(open_preview(cx, &view), None, "after a click with jitter");
        // A click with no movement, too.
        cx.simulate_mouse_down(on, MouseButton::Left, none);
        cx.simulate_mouse_up(on, MouseButton::Left, none);
        cx.simulate_mouse_move(on + point(px(1.), px(0.)), None, none);
        wait(cx, 2000);
        assert_eq!(open_preview(cx, &view), None, "after a still click");
        // Leaving the citation and coming back is a new visit.
        cx.simulate_mouse_move(point(px(2.), on.y), None, none);
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        wait(cx, 400);
        assert_eq!(
            open_preview(cx, &view),
            Some(0),
            "after leaving and coming back"
        );
    }

    #[gpui::test]
    fn a_drag_from_the_dismissing_press_that_ends_elsewhere_ends_the_memory(
        cx: &mut TestAppContext,
    ) {
        let none = Modifiers::none();
        let (view, cx) = open(cx);
        let on = open_on(cx, &view);
        let away = point(px(2.), on.y);
        cx.simulate_mouse_down(on, MouseButton::Left, none);
        cx.simulate_mouse_move(away, MouseButton::Left, none);
        cx.simulate_mouse_up(away, MouseButton::Left, none);
        // The first move without a button, off the citation, ends the memory.
        cx.simulate_mouse_move(away + point(px(1.), px(0.)), None, none);
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
    }

    /// A paper of `blocks` whose display formulas can be sent to the view by hand.
    fn open_with_formulas(
        cx: &mut TestAppContext,
        blocks: Vec<Block>,
    ) -> (
        Entity<PaperView>,
        Vec<crate::paper_view::FormulaRef>,
        &mut VisualTestContext,
    ) {
        let mut paper = paper();
        paper.doc = Document { blocks };
        let cites = resolve(&paper.doc);
        let items = Arc::new(crate::paper_view::prepare_with(&paper, &cites));
        let wanted = crate::paper_view::formulas(&items);
        let (view, cx) = cx.add_window_view(|_, cx| {
            PaperView::new(items, Images::new(), cx)
                .with_texts(block_texts(&paper))
                .with_links(cites.list)
        });
        cx.run_until_parked();
        (view, wanted, cx)
    }

    /// A tall picture for a display formula, which makes the text after it move down.
    fn arrive(
        cx: &mut VisualTestContext,
        view: &Entity<PaperView>,
        wanted: &[crate::paper_view::FormulaRef],
    ) {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="120"></svg>"#;
        let formula = wanted.iter().find(|f| f.display).unwrap();
        let picture = crate::paper_view::Formula {
            image: Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Svg,
                svg.to_vec(),
            )),
            width: 60.,
            height: 120.,
            baseline: 60.,
            size: formula.size,
        };
        view.update(cx, |v, cx| v.formula_ready(formula.key(), picture, cx));
        cx.run_until_parked();
    }

    fn equation() -> Block {
        Block {
            id: "e".into(),
            kind: BlockKind::DisplayMath {
                latex: "E".into(),
                number: None,
            },
        }
    }

    fn cited(id: &str) -> Block {
        para(
            id,
            vec![text("See "), cite("bib.b1", "Smith et al"), text(" tail")],
        )
    }

    #[gpui::test]
    fn text_that_moves_under_the_pointer_cancels_the_wait_and_closes_the_card(
        cx: &mut TestAppContext,
    ) {
        let blocks = || vec![equation(), cited("a"), reference("bib.b1", "[22]", "body")];
        // During the wait.
        let (view, wanted, cx) = open_with_formulas(cx, blocks());
        let start = line_start(cx, "text-1-0");
        rest_on(cx, &view, start, 0);
        arrive(cx, &view, &wanted);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), None, "during the wait");
        assert!(
            !view.read_with(cx, |v, _| v.cites.pointing()),
            "the hand is gone"
        );
        // With the card open.
        let (view, wanted, cx) = open_with_formulas(cx, blocks());
        let start = line_start(cx, "text-1-0");
        rest_on(cx, &view, start, 0);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
        arrive(cx, &view, &wanted);
        assert_eq!(open_preview(cx, &view), None, "with the card open");
    }

    #[gpui::test]
    fn text_that_does_not_move_keeps_the_wait_and_the_card(cx: &mut TestAppContext) {
        // A formula below the citation, or after another copy of it, moves nothing under the
        // pointer.
        let blocks = vec![
            cited("a"),
            equation(),
            cited("b"),
            reference("bib.b1", "[22]", "body"),
        ];
        let (view, wanted, cx) = open_with_formulas(cx, blocks);
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        arrive(cx, &view, &wanted);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0), "the wait went on");
        // An unrelated redraw doesn't close the card either.
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(open_preview(cx, &view), Some(0));
    }

    #[gpui::test]
    fn a_resize_that_moves_the_text_cancels_the_wait_and_closes_the_card(cx: &mut TestAppContext) {
        for with_card in [false, true] {
            let blocks = vec![
                para(
                    "a",
                    vec![
                        text(&"word ".repeat(30)),
                        cite("bib.b1", "Smith"),
                        text(" tail"),
                    ],
                ),
                reference("bib.b1", "[22]", "body"),
            ];
            let (view, cx) = open_doc(cx, blocks);
            cx.simulate_resize(gpui::size(px(1000.), px(700.)));
            cx.run_until_parked();
            first_hit(cx, &view, "text-0-0", 0);
            if with_card {
                wait(cx, 400);
                assert_eq!(open_preview(cx, &view), Some(0));
            }
            // The column is centred, so a wider window moves the text sideways.
            cx.simulate_resize(gpui::size(px(1300.), px(700.)));
            cx.run_until_parked();
            wait(cx, 400);
            assert_eq!(open_preview(cx, &view), None, "card {with_card}");
            assert!(
                !view.read_with(cx, |v, _| v.cites.pointing()),
                "card {with_card}"
            );
        }
    }

    #[gpui::test]
    fn a_marker_hovered_on_its_second_line_is_watched_too(cx: &mut TestAppContext) {
        let marker =
            "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron";
        let blocks = vec![
            equation(),
            para("a", vec![text(&"word ".repeat(12)), cite("bib.b1", marker)]),
            reference("bib.b1", "[22]", "body"),
        ];
        let (view, wanted, cx) = open_with_formulas(cx, blocks);
        let area = cx.debug_bounds("text-1-0").unwrap();
        // A point on the marker's last line, which is not its first.
        let mut at = point(area.left() + px(1.), area.bottom() - px(8.));
        while view.read_with(cx, |v, _| v.cites.hovered()) != Some(0) {
            at.x += px(2.);
            cx.simulate_mouse_move(at, None, Modifiers::none());
            assert!(at.x < area.right());
        }
        assert!(at.y > area.top() + px(23.), "on a later line");
        arrive(cx, &view, &wanted);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), None);
    }

    #[gpui::test]
    fn a_dismissed_citation_that_moves_is_a_new_one(cx: &mut TestAppContext) {
        let none = Modifiers::none();
        let blocks = vec![equation(), cited("a"), reference("bib.b1", "[22]", "body")];
        let (view, wanted, cx) = open_with_formulas(cx, blocks);
        let start = line_start(cx, "text-1-0");
        let on = rest_on(cx, &view, start, 0);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
        // Press on it (the card closes), then the text moves while the button is down.
        cx.simulate_mouse_down(on, MouseButton::Left, none);
        cx.simulate_mouse_move(on + point(px(1.), px(0.)), MouseButton::Left, none);
        arrive(cx, &view, &wanted);
        cx.simulate_mouse_up(on, MouseButton::Left, none);
        // The pointer goes straight to where the citation is now.
        let moved = line_start(cx, "text-1-0");
        cx.simulate_mouse_move(point(on.x, moved.y), None, none);
        assert_eq!(view.read_with(cx, |v, _| v.cites.hovered()), Some(0));
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
    }

    #[gpui::test]
    fn a_stale_marker_left_behind_does_not_close_the_card_when_it_moves(cx: &mut TestAppContext) {
        let none = Modifiers::none();
        // A above the equation, B below it: a formula arriving moves B and not A.
        let blocks = vec![
            cited("a"),
            equation(),
            cited("b"),
            reference("bib.b1", "[22]", "body"),
        ];
        let (view, wanted, cx) = open_with_formulas(cx, blocks);
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
        let card = cx.debug_bounds("citation-preview").unwrap();
        // Across B, then into A's card.
        let start = line_start(cx, "text-2-0");
        rest_on(cx, &view, start, 1);
        cx.simulate_mouse_move(card.center(), None, none);
        wait(cx, 1000);
        assert_eq!(
            open_preview(cx, &view),
            Some(0),
            "the pointer is on the card"
        );
        arrive(cx, &view, &wanted);
        assert_eq!(open_preview(cx, &view), Some(0), "B moved, A's card stays");
    }

    fn marker(cite: usize) -> Seen {
        let text = Bounds::new(point(px(10.), px(10.)), gpui::size(px(300.), px(23.)));
        Seen {
            target: Target {
                cite,
                part: 0,
                text,
            },
            line: text,
        }
    }

    fn at() -> gpui::Point<Pixels> {
        point(px(50.), px(20.))
    }

    fn open_card(rules: &mut Rules, cite: usize) {
        rules.moved(at(), Some(marker(cite)), false);
        rules.show(cite, true);
        assert_eq!(rules.card.map(|c| c.target.cite), Some(cite));
    }

    #[test]
    fn the_table_moving_over_markers() {
        let mut r = Rules::default();
        let onto = r.moved(at(), Some(marker(1)), false);
        assert_eq!(
            (onto.wait, onto.grace, onto.redraw),
            (Timer::Start(1), Timer::Keep, true)
        );
        // The same marker again: nothing to do.
        assert_eq!(r.moved(at(), Some(marker(1)), false), Act::default());
        // Another one restarts the wait; off any marker stops it.
        assert_eq!(r.moved(at(), Some(marker(2)), false).wait, Timer::Start(2));
        let off = r.moved(at(), None, false);
        assert_eq!((off.wait, off.redraw), (Timer::Stop, true));
        // With a button held, nothing is hovered, and the wait stops.
        r.moved(at(), Some(marker(1)), false);
        let drag = r.moved(at(), Some(marker(1)), true);
        assert_eq!((drag.wait, r.hover.is_none()), (Timer::Stop, true));
    }

    #[test]
    fn moving_between_the_words_of_one_citation_changes_nothing() {
        // The citation number is what counts for the hover, the wait and the dismissal: each
        // word of a marker in a flow is its own text (its own `part`), but one marker.
        let word = |part| {
            let mut seen = marker(1);
            seen.target.part = part;
            seen
        };
        let mut r = Rules::default();
        r.moved(at(), Some(word(0)), false);
        assert_eq!(r.moved(at(), Some(word(5)), false), Act::default());
        assert_eq!(
            r.hover.map(|t| t.part),
            Some(5),
            "but it follows the word it is on"
        );
        r.close();
        assert_eq!(
            r.moved(at(), Some(word(9)), false),
            Act::default(),
            "still dismissed"
        );
    }

    #[test]
    fn the_table_card_and_grace() {
        let mut r = Rules::default();
        open_card(&mut r, 1);
        // Onto another marker: its own wait, and the grace time starts.
        let other = r.moved(at(), Some(marker(2)), false);
        assert_eq!(
            (other.wait, other.grace),
            (Timer::Start(2), Timer::Start(()))
        );
        // Back onto the card's marker: no wait, the grace time stops.
        let back = r.moved(at(), Some(marker(1)), false);
        assert_eq!((back.wait, back.grace), (Timer::Stop, Timer::Stop));
        // Off the marker: grace starts. Into the card: stops. Out of it: starts.
        assert_eq!(r.moved(at(), None, false).grace, Timer::Start(()));
        assert_eq!(r.over_card(true).grace, Timer::Stop);
        assert_eq!(r.over_card(false).grace, Timer::Start(()));
        // Leaving the paper onto the card doesn't start it; leaving elsewhere does.
        r.over_card(true);
        assert_eq!(r.left_paper(false).grace, Timer::Keep);
        r.over_card(false);
        assert_eq!(r.left_paper(false).grace, Timer::Start(()));
        // The grace time ending closes the card and leaves the rest.
        assert!(r.dismiss().redraw && r.card.is_none());
    }

    #[test]
    fn the_table_closing_and_forgetting() {
        let mut r = Rules::default();
        open_card(&mut r, 1);
        // A press closes the card and remembers the marker, which doesn't open again.
        let press = r.close();
        assert_eq!(
            (press.wait, press.grace, press.redraw),
            (Timer::Stop, Timer::Stop, true)
        );
        assert_eq!(r.dismissed.map(|t| t.cite), Some(1));
        r.moved(at(), None, false);
        let again = r.moved(at(), Some(marker(1)), false);
        assert_eq!(
            again.wait,
            Timer::Start(1),
            "it was left with no button, so it is new"
        );
        // Reset forgets the hover and the card; the next move starts again.
        open_card(&mut r, 1);
        r.reset();
        assert!(r.hover.is_none() && r.card.is_none() && r.dismissed.is_none());
        // Showing for a marker that is no longer hovered does nothing.
        assert_eq!(r.show(1, true), Act::default());
    }

    #[gpui::test]
    fn a_double_click_on_the_citation_does_not_reopen_its_card(cx: &mut TestAppContext) {
        let none = Modifiers::none();
        let (view, cx) = open(cx);
        let on = open_on(cx, &view);
        let near = on + point(px(1.), px(0.));
        // First click, with a small drag that clears the hover; then the second press.
        cx.simulate_mouse_down(on, MouseButton::Left, none);
        cx.simulate_mouse_move(near, MouseButton::Left, none);
        cx.simulate_mouse_up(near, MouseButton::Left, none);
        cx.simulate_mouse_down(near, MouseButton::Left, none);
        cx.simulate_mouse_up(near, MouseButton::Left, none);
        cx.simulate_mouse_move(on, None, none);
        wait(cx, 2000);
        assert_eq!(open_preview(cx, &view), None);
    }

    #[gpui::test]
    fn leaving_the_paper_with_no_button_makes_the_dismissed_citation_new(cx: &mut TestAppContext) {
        let none = Modifiers::none();
        let (view, cx) = open(cx);
        let on = open_on(cx, &view);
        cx.simulate_mouse_down(on, MouseButton::Left, none);
        cx.simulate_mouse_up(on, MouseButton::Left, none);
        // Straight to the toolbar, which no paper move sees, for a while; then straight back.
        let button = cx.debug_bounds("tool-highlight").unwrap().center();
        cx.simulate_mouse_move(button, None, none);
        wait(cx, 3000);
        cx.simulate_mouse_move(on, None, none);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(0));
        // Leaving in a drag doesn't count: the press was on the marker and the drag is the click's.
        cx.simulate_mouse_down(on, MouseButton::Left, none);
        cx.simulate_mouse_move(button, MouseButton::Left, none);
        cx.simulate_mouse_up(button, MouseButton::Left, none);
        cx.simulate_mouse_move(on, None, none);
        wait(cx, 2000);
        assert_eq!(open_preview(cx, &view), None);
    }

    #[gpui::test]
    fn escape_with_no_card_open_changes_nothing(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        cx.update(|window, cx| {
            crate::paper_view::bind_keys(cx);
            window.focus(&view.focus_handle(cx), cx);
        });
        let start = line_start(cx, "text-0-0");
        rest_on(cx, &view, start, 0);
        wait(cx, 100);
        cx.simulate_keystrokes("escape");
        // The wait for the card goes on, and the marker isn't dismissed.
        wait(cx, 300);
        assert_eq!(open_preview(cx, &view), Some(0));
    }

    /// A window too short for any card beside the first line of text in view, with that line's
    /// first citation under a selection (something Esc normally clears).
    fn short_window(cx: &mut TestAppContext) -> (Entity<PaperView>, &mut VisualTestContext) {
        let (view, cx) = open(cx);
        cx.update(|window, cx| {
            crate::paper_view::bind_keys(cx);
            window.focus(&view.focus_handle(cx), cx);
        });
        cx.simulate_resize(gpui::size(px(800.), px(100.)));
        // Scroll until the first paragraph is just under the toolbar: little room below it, and
        // above it only the toolbar.
        for _ in 0..12 {
            if cx
                .debug_bounds("text-0-0")
                .is_some_and(|b| b.top() < px(70.))
            {
                break;
            }
            view.update(cx, |v, cx| {
                v.scroll(crate::paper_view::Scroll::Line(0.5), cx)
            });
            cx.run_until_parked();
        }
        (view, cx)
    }

    fn select_along(cx: &mut VisualTestContext, start: gpui::Point<Pixels>) {
        let none = Modifiers::none();
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        cx.simulate_mouse_move(start + point(px(30.), px(0.)), MouseButton::Left, none);
        cx.simulate_mouse_up(start + point(px(30.), px(0.)), MouseButton::Left, none);
    }

    #[gpui::test]
    fn a_card_with_no_room_is_not_open_and_esc_does_its_normal_job(cx: &mut TestAppContext) {
        let (view, cx) = short_window(cx);
        let start = line_start(cx, "text-0-0");
        select_along(cx, start);
        assert!(view.read_with(cx, |v, _| v.selected_text()).is_some());
        rest_on(cx, &view, start, 0);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), None, "no card is open");
        assert!(cx.debug_bounds("citation-preview").is_none());
        cx.simulate_keystrokes("escape");
        assert!(
            view.read_with(cx, |v, _| v.selected_text()).is_none(),
            "the first Esc cleared the selection"
        );
    }

    #[gpui::test]
    fn an_open_card_that_has_no_room_any_more_is_cleared_and_esc_works_again(
        cx: &mut TestAppContext,
    ) {
        // A resize normally ends the hover first; this puts the card in the state a resize that
        // keeps the pointer in place would leave: open, with no room.
        let (view, cx) = short_window(cx);
        let start = line_start(cx, "text-0-0");
        select_along(cx, start);
        rest_on(cx, &view, start, 0);
        view.update(cx, |v, cx| {
            v.cites.rules.show(0, true);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(open_preview(cx, &view), None, "cleared after the frame");
        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |v, _| v.selected_text()).is_none());
    }

    #[gpui::test]
    fn a_right_press_during_the_wait_cancels_it(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let start = line_start(cx, "text-0-0");
        let on = rest_on(cx, &view, start, 0);
        wait(cx, 300);
        cx.simulate_mouse_down(on, MouseButton::Right, Modifiers::none());
        wait(cx, 500);
        assert_eq!(open_preview(cx, &view), None);
    }

    #[gpui::test]
    fn a_drag_that_starts_outside_the_paper_hovers_and_opens_nothing(cx: &mut TestAppContext) {
        let none = Modifiers::none();
        let (view, cx) = open(cx);
        let start = line_start(cx, "text-0-0");
        let on = rest_on(cx, &view, start, 0);
        let away = point(px(2.), on.y);
        cx.simulate_mouse_move(away, None, none);
        // The button went down somewhere else (a toolbar, a panel) and is still held.
        cx.simulate_mouse_move(on, MouseButton::Left, none);
        assert_eq!(view.read_with(cx, |v, _| v.cites.hovered()), None);
        assert!(!view.read_with(cx, |v, _| v.cites.pointing()));
        wait(cx, 1000);
        assert_eq!(open_preview(cx, &view), None);
    }

    #[gpui::test]
    fn a_press_with_no_move_before_it_reports_its_own_citation(cx: &mut TestAppContext) {
        let none = Modifiers::none();
        let (view, cx) = open(cx);
        // Find a point on citation 0 and leave: the pointer then jumps there and presses.
        let start = line_start(cx, "text-0-0");
        let on = rest_on(cx, &view, start, 0);
        cx.simulate_mouse_move(point(px(2.), on.y), None, none);
        view.update(cx, |v, cx| v.cites.reset(cx));
        cx.simulate_mouse_down(on, MouseButton::Left, none);
        cx.simulate_mouse_up(on, MouseButton::Left, none);
        // The first move after the press is onto that citation: it was pressed, so no card.
        cx.simulate_mouse_move(on + point(px(1.), px(0.)), None, none);
        wait(cx, 2000);
        assert_eq!(open_preview(cx, &view), None);
    }

    #[gpui::test]
    fn a_press_never_reuses_an_old_hit(cx: &mut TestAppContext) {
        let none = Modifiers::none();
        let (view, cx) = open(cx);
        let start = line_start(cx, "text-0-0");
        let on = rest_on(cx, &view, start, 0);
        let plain = point(px(2.), on.y);
        cx.simulate_mouse_move(plain, None, none);
        // A hit left over from some earlier event, then a press on plain text elsewhere.
        let stale = view.read_with(cx, |v, _| v.cites.hit.clone());
        stale.set(Some(Seen {
            target: Target {
                cite: 0,
                part: 0,
                text: Bounds::default(),
            },
            line: Bounds::default(),
        }));
        cx.simulate_mouse_down(plain, MouseButton::Left, none);
        cx.simulate_mouse_up(plain, MouseButton::Left, none);
        assert!(stale.get().is_none(), "the press took it or cleared it");
        cx.simulate_mouse_move(on, None, none);
        wait(cx, 400);
        assert_eq!(
            open_preview(cx, &view),
            Some(0),
            "citation 0 was not pressed"
        );
    }
}
