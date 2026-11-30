//! Clicks on citations: what a press and a release on a citation marker lead to.
//!
//! The rules are plain methods on [`Clicks`], without a window or timers, so every row of the
//! table below is a unit test. [`crate::citations::Cites`] carries them out: it keeps the timer
//! and opens the link. They work beside the hover and card rules of `citations::Rules`, which
//! know nothing of clicks: a press is heard by both, and neither's state depends on the other's.
//!
//! A press is *on* a citation `m` when the text under it reported `m` for that very press (over
//! its glyphs, never a hit left over from an earlier move). `W` is the double-click time of the
//! system. Left presses with `click_count` 1 start a click, with 2 they jump; the count of the
//! release is never read.
//!
//! | Event | State before | State after | Open of a source | Press does |
//! |---|---|---|---|---|
//! | press, left, count 1, on m | any | down on m | an earlier one is cancelled | as for any text |
//! | press, left, count 1, not on a citation | any | idle | cancelled | as for any text |
//! | press, left, count 2, on m | any | idle | cancelled | jumps to m's reference; no word is selected |
//! | press, left, count 2, not on a citation | any | idle | cancelled | selects the word |
//! | press, left, count 3 or more | any | idle | cancelled | selects the block; nothing jumps or opens |
//! | press, middle | any | idle | cancelled | as for any text; never jumps or opens |
//! | press, any button, anywhere in the window (toolbar, panels, the card, margins) | any | idle | cancelled | (heard first, before the paper's own handler) |
//! | release, left, down on m, over m again, nothing selected | down on m | waiting on m | starts, ends W later | |
//! | release, left, down on m, text selected | down on m | idle | none | |
//! | release, left, down on m, over another citation or none | down on m | idle | none | |
//! | release, any other button | down on m | idle | none | |
//! | release, with no press down on a citation (the second release of a double-click, a release after a press elsewhere) | idle | idle | none | |
//! | release while waiting (no press came in between) | waiting on m | waiting on m | kept | |
//! | W ends for the press that started the wait | waiting on m | idle | opens m's source once | |
//! | W ends for an older press | any | unchanged | none | |
//! | the text moves or is replaced (wheel, keys, zoom, a jump, a panel, another paper, back) | any | idle | cancelled | |
//! | pointer leaves the window, the hover or the card changes | any | unchanged | kept | |
//!
//! A click may move a pixel or so. What counts as a drag is what text selection already decides:
//! if any text was selected the release is a drag and opens nothing; movement that stays on the
//! same character selects nothing, so it is still a click. Text that can't be selected (a table
//! cell) has no drag, only the same-citation check.
use gpui::MouseButton;

/// What the paper does with a press besides what a press always does (focus, selection).
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Press {
    Plain,
    /// Jump to the reference of this citation instead of selecting a word.
    Jump(usize),
}

#[derive(Debug, Default, PartialEq, Clone, Copy)]
enum State {
    #[default]
    Idle,
    /// A left press with `click_count` 1 on a citation is down. `id` names that press.
    Down { cite: usize, id: u64 },
    /// It was released as a click; the open waits out the double-click time.
    Waiting { cite: usize, id: u64 },
}

#[derive(Debug, Default)]
pub struct Clicks {
    state: State,
    /// Counts presses, so an open belongs to the exact press that started it.
    presses: u64,
}

impl Clicks {
    /// A press on the paper, with the citation it is on (if any).
    pub fn press(&mut self, button: MouseButton, count: usize, on: Option<usize>) -> Press {
        self.presses += 1;
        self.state = State::Idle;
        match (button, count, on) {
            (MouseButton::Left, 1, Some(cite)) => {
                self.state = State::Down {
                    cite,
                    id: self.presses,
                };
                Press::Plain
            }
            (MouseButton::Left, 2, Some(cite)) => Press::Jump(cite),
            _ => Press::Plain,
        }
    }

    /// A release the paper heard for a press it had heard. `on` is the citation under the
    /// release, `selected` whether any text is selected. Returns the press to start the wait for.
    pub fn release(
        &mut self,
        button: MouseButton,
        on: Option<usize>,
        selected: bool,
    ) -> Option<u64> {
        let State::Down { cite, id } = self.state else {
            return None;
        };
        if button == MouseButton::Left && on == Some(cite) && !selected {
            self.state = State::Waiting { cite, id };
            Some(id)
        } else {
            self.state = State::Idle;
            None
        }
    }

    /// The wait that press `id` started has ended: the citation whose source to open, once.
    pub fn fire(&mut self, id: u64) -> Option<usize> {
        match self.state {
            State::Waiting { cite, id: waiting } if waiting == id => {
                self.state = State::Idle;
                Some(cite)
            }
            _ => None,
        }
    }

    /// Anything that ends a click: another press, the text moving.
    pub fn cancel(&mut self) {
        self.state = State::Idle;
    }

    #[cfg(test)]
    fn state(&self) -> State {
        self.state
    }
}

#[cfg(test)]
mod tests {
    use MouseButton::{Left, Middle, Right};

    use super::*;

    const DOWN: State = State::Down { cite: 4, id: 1 };

    fn down() -> Clicks {
        let mut clicks = Clicks::default();
        clicks.press(Left, 1, Some(4));
        assert_eq!(clicks.state(), DOWN);
        clicks
    }

    fn waiting() -> Clicks {
        let mut clicks = down();
        assert_eq!(clicks.release(Left, Some(4), false), Some(1));
        assert_eq!(clicks.state(), State::Waiting { cite: 4, id: 1 });
        clicks
    }

    /// Runs `f` from every state, and checks where each ends up.
    fn from_any(f: impl Fn(&mut Clicks) -> Press, press: Press, after: State) {
        for mut clicks in [Clicks::default(), down(), waiting()] {
            assert_eq!(f(&mut clicks), press);
            assert_eq!(clicks.state(), after);
        }
    }

    #[test]
    fn a_left_press_with_count_1_on_a_citation_starts_a_click() {
        let mut clicks = waiting();
        // It also ends the earlier click's wait: the new press is the one that counts.
        assert_eq!(clicks.press(Left, 1, Some(7)), Press::Plain);
        assert_eq!(clicks.state(), State::Down { cite: 7, id: 2 });
        assert_eq!(clicks.fire(1), None);
    }

    #[test]
    fn a_left_press_with_count_1_off_a_citation_is_just_a_press() {
        from_any(|c| c.press(Left, 1, None), Press::Plain, State::Idle);
    }

    #[test]
    fn the_second_press_jumps_and_never_starts_a_click() {
        from_any(|c| c.press(Left, 2, Some(4)), Press::Jump(4), State::Idle);
        from_any(|c| c.press(Left, 2, None), Press::Plain, State::Idle);
        // Its release then schedules nothing.
        let mut clicks = Clicks::default();
        clicks.press(Left, 2, Some(4));
        assert_eq!(clicks.release(Left, Some(4), false), None);
    }

    #[test]
    fn the_third_press_and_after_only_select() {
        for count in [3, 4, 9] {
            from_any(|c| c.press(Left, count, Some(4)), Press::Plain, State::Idle);
        }
        let mut clicks = Clicks::default();
        clicks.press(Left, 3, Some(4));
        assert_eq!(clicks.release(Left, Some(4), false), None);
    }

    #[test]
    fn other_buttons_never_start_a_click_or_jump() {
        for button in [Middle, Right] {
            for count in [1, 2, 3] {
                from_any(
                    |c| c.press(button, count, Some(4)),
                    Press::Plain,
                    State::Idle,
                );
            }
        }
    }

    #[test]
    fn a_release_over_the_same_citation_with_nothing_selected_starts_the_wait() {
        waiting();
    }

    #[test]
    fn a_release_after_a_selection_is_a_drag_and_opens_nothing() {
        let mut clicks = down();
        assert_eq!(clicks.release(Left, Some(4), true), None);
        assert_eq!(clicks.state(), State::Idle);
    }

    #[test]
    fn a_release_off_the_citation_or_on_another_opens_nothing() {
        for over in [None, Some(5)] {
            let mut clicks = down();
            assert_eq!(clicks.release(Left, over, false), None);
            assert_eq!(clicks.state(), State::Idle);
        }
    }

    #[test]
    fn a_release_of_another_button_opens_nothing() {
        for button in [Middle, Right] {
            let mut clicks = down();
            assert_eq!(clicks.release(button, Some(4), false), None);
            assert_eq!(clicks.state(), State::Idle);
        }
    }

    #[test]
    fn a_release_with_no_citation_down_does_nothing() {
        let mut clicks = Clicks::default();
        assert_eq!(clicks.release(Left, Some(4), false), None);
        assert_eq!(clicks.state(), State::Idle);
    }

    #[test]
    fn a_release_while_waiting_leaves_the_wait_alone() {
        let mut clicks = waiting();
        assert_eq!(clicks.release(Left, Some(4), false), None);
        assert_eq!(clicks.state(), State::Waiting { cite: 4, id: 1 });
        assert_eq!(clicks.fire(1), Some(4));
    }

    #[test]
    fn the_wait_ending_opens_the_citation_once() {
        let mut clicks = waiting();
        assert_eq!(clicks.fire(1), Some(4));
        assert_eq!(clicks.state(), State::Idle);
        assert_eq!(clicks.fire(1), None, "once");
    }

    #[test]
    fn the_wait_of_an_older_press_opens_nothing() {
        let mut clicks = waiting();
        clicks.press(Left, 1, Some(4));
        clicks.release(Left, Some(4), false);
        assert_eq!(clicks.fire(1), None, "press 1 is gone");
        assert_eq!(clicks.fire(2), Some(4));
    }

    #[test]
    fn the_text_moving_or_any_press_cancels_from_every_state() {
        for mut clicks in [Clicks::default(), down(), waiting()] {
            clicks.cancel();
            assert_eq!(clicks.state(), State::Idle);
            assert_eq!(clicks.fire(1), None);
        }
    }
}

/// The rules at work in a window, with real events. Every open is counted: gpui's test platform
/// keeps only the last link.
#[cfg(test)]
pub(crate) mod flow {
    use std::time::Duration;

    use document::{Block, BlockKind, Span};
    use gpui::{
        Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point,
        TestAppContext, VisualTestContext, point, px,
    };

    use crate::{
        citations::tests::{
            first_hit, line_start, open, open_paper, open_preview, paper, rest_on, wait,
        },
        paper_view::PaperView,
        system::tests::{INTERVAL, OPENED},
    };

    pub(crate) const B1: &str = "https://example.org/b1";
    const B2: &str = "HTTPS://EXAMPLE.ORG/b2";

    /// The test paper with a link in each of its two references (citations 0 and 3 lead to the
    /// first, 1, 2, 4 and 5 to the second).
    pub(crate) fn linked() -> store::Paper {
        let mut paper = paper();
        for (block, href) in [(4, B1), (5, B2)] {
            let BlockKind::Reference { spans, .. } = &mut paper.doc.blocks[block].kind else {
                panic!("block {block} is a reference");
            };
            spans.push(Span::Url {
                href: href.into(),
                text: "link".into(),
            });
        }
        // A heading at the end gives the paper a contents panel, without moving any block.
        paper.doc.blocks.push(Block {
            id: "S9".into(),
            kind: BlockKind::Heading {
                level: 1,
                number: Some("9".into()),
                spans: vec![Span::Text("Last".into())],
            },
        });
        // Text after the references, so a jump to one can put it at the top.
        paper.doc.blocks.extend((0..80).map(|i| Block {
            id: format!("F{i}"),
            kind: BlockKind::Paragraph(vec![Span::Text("Filler text. ".repeat(20))]),
        }));
        paper
    }

    fn press(cx: &mut VisualTestContext, at: Point<Pixels>, button: MouseButton, count: usize) {
        cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button,
            click_count: count,
            first_mouse: false,
        });
    }

    fn release(cx: &mut VisualTestContext, at: Point<Pixels>, button: MouseButton, count: usize) {
        cx.simulate_event(MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button,
            click_count: count,
        });
    }

    pub(crate) fn click(cx: &mut VisualTestContext, at: Point<Pixels>) {
        press(cx, at, MouseButton::Left, 1);
        release(cx, at, MouseButton::Left, 1);
    }

    /// The links opened so far, forgotten after.
    fn opened() -> Vec<String> {
        OPENED.with(|log| std::mem::take(&mut *log.borrow_mut()))
    }

    /// Waits out everything a click could still do, then says what was opened.
    pub(crate) fn opens(cx: &mut VisualTestContext) -> Vec<String> {
        wait(cx, 5000);
        opened()
    }

    fn rest_in(
        cx: &mut VisualTestContext,
        view: &Entity<PaperView>,
        text: &'static str,
        cite: usize,
    ) -> Point<Pixels> {
        let start = line_start(cx, text);
        rest_on(cx, view, start, cite)
    }

    fn first_citation(
        cx: &mut TestAppContext,
    ) -> (Entity<PaperView>, &mut VisualTestContext, Point<Pixels>) {
        let (view, cx) = open_paper(cx, linked(), |_| {});
        let on = rest_in(cx, &view, "text-0-0", 0);
        (view, cx, on)
    }

    #[gpui::test]
    fn a_click_opens_the_source_once_when_the_interval_ends_and_not_before(
        cx: &mut TestAppContext,
    ) {
        let (_view, cx, on) = first_citation(cx);
        click(cx, on);
        wait(cx, 499);
        assert!(opened().is_empty(), "the interval is 500 ms");
        wait(cx, 1);
        assert_eq!(opened(), [B1]);
        assert!(opens(cx).is_empty(), "once");
    }

    #[gpui::test]
    fn the_time_to_wait_is_the_systems_double_click_time(cx: &mut TestAppContext) {
        INTERVAL.set(Duration::from_millis(250));
        let (_view, cx, on) = first_citation(cx);
        click(cx, on);
        wait(cx, 249);
        assert!(opened().is_empty());
        wait(cx, 1);
        assert_eq!(opened(), [B1]);
    }

    #[gpui::test]
    fn a_click_on_a_citation_never_brings_its_card_back(cx: &mut TestAppContext) {
        let (view, cx, on) = first_citation(cx);
        click(cx, on);
        cx.simulate_mouse_move(on + point(px(1.), px(0.)), None, Modifiers::none());
        wait(cx, 3000);
        assert_eq!(open_preview(cx, &view), None);
        assert_eq!(opened(), [B1]);
    }

    #[gpui::test]
    fn a_second_press_that_counts_as_a_new_click_is_a_new_click(cx: &mut TestAppContext) {
        let (_view, cx, on) = first_citation(cx);
        click(cx, on);
        wait(cx, 500);
        assert_eq!(opened(), [B1]);
        // The system said count 1 again: too late to be a double-click, so a click of its own.
        click(cx, on);
        wait(cx, 499);
        assert!(opened().is_empty());
        wait(cx, 1);
        assert_eq!(opened(), [B1]);
    }

    #[gpui::test]
    fn a_second_click_before_the_first_one_opens_replaces_it(cx: &mut TestAppContext) {
        let (_view, cx, on) = first_citation(cx);
        click(cx, on);
        wait(cx, 300);
        click(cx, on);
        // The first would have opened at 500 ms; only the second does, at 300 + 500.
        wait(cx, 499);
        assert!(opened().is_empty());
        wait(cx, 1);
        assert_eq!(opened(), [B1]);
    }

    #[gpui::test]
    fn a_double_click_and_the_clicks_after_it_open_nothing(cx: &mut TestAppContext) {
        let (_view, cx, on) = first_citation(cx);
        for count in [1, 2, 3] {
            press(cx, on, MouseButton::Left, count);
            release(cx, on, MouseButton::Left, count);
        }
        assert!(opens(cx).is_empty());
    }

    /// Counts what one gesture opens, in a fresh window each time.
    fn gesture(
        cx: &mut TestAppContext,
        act: impl FnOnce(&mut VisualTestContext, Point<Pixels>),
    ) -> usize {
        let (_view, cx, on) = first_citation(cx);
        act(cx, on);
        opens(cx).len()
    }

    #[gpui::test]
    fn another_press_with_any_button_anywhere_cancels_the_open(cx: &mut TestAppContext) {
        let (_view, cx, on) = first_citation(cx);
        let tool = cx
            .debug_bounds("tool-note")
            .expect("the toolbar is drawn")
            .center();
        let margin = point(px(2.), on.y);
        let cases = [
            ("left in a margin", margin, MouseButton::Left),
            ("middle", on, MouseButton::Middle),
            ("right", on, MouseButton::Right),
            ("left on the toolbar", tool, MouseButton::Left),
            ("right on the toolbar", tool, MouseButton::Right),
        ];
        for (name, at, button) in cases {
            click(cx, on);
            wait(cx, 100);
            press(cx, at, button, 1);
            release(cx, at, button, 1);
            assert!(opens(cx).is_empty(), "{name}");
        }
    }

    #[gpui::test]
    fn a_press_on_a_side_panel_cancels_the_open(cx: &mut TestAppContext) {
        let (view, cx) = open_paper(cx, linked(), |_| {});
        let panel = cx
            .debug_bounds("toggle-contents")
            .expect("the panel is drawn");
        let on = rest_in(cx, &view, "text-0-0", 0);
        click(cx, on);
        wait(cx, 100);
        press(cx, panel.center(), MouseButton::Left, 1);
        assert!(opens(cx).is_empty());
    }

    #[gpui::test]
    fn a_press_on_the_card_cancels_the_open_and_leaves_the_card(cx: &mut TestAppContext) {
        let (view, cx, on) = first_citation(cx);
        click(cx, on);
        // Another citation's card opens 400 ms after the pointer gets there; the open is due
        // at 500 ms.
        let start = point(on.x + px(40.), on.y);
        rest_on(cx, &view, start, 1);
        wait(cx, 400);
        assert_eq!(open_preview(cx, &view), Some(1));
        let card = cx.debug_bounds("citation-preview").unwrap().center();
        cx.simulate_mouse_move(card, None, Modifiers::none());
        press(cx, card, MouseButton::Left, 1);
        release(cx, card, MouseButton::Left, 1);
        assert_eq!(open_preview(cx, &view), Some(1), "the card stays");
        assert!(opens(cx).is_empty());
    }

    #[gpui::test]
    fn scrolling_zooming_jumping_and_panels_cancel_the_open(cx: &mut TestAppContext) {
        use crate::paper_view::Scroll;
        let (view, cx, on) = first_citation(cx);
        type Act = Box<dyn Fn(&mut PaperView, &mut gpui::Context<PaperView>)>;
        let acts: Vec<(&str, Act)> = vec![
            ("keys", Box::new(|v, cx| v.scroll(Scroll::Line(1.), cx))),
            (
                "page",
                Box::new(|v, cx| {
                    v.scroll_step(px(10.), cx);
                }),
            ),
            ("zoom", Box::new(|v, cx| v.zoom(Some(0.1), cx))),
            ("jump", Box::new(|v, cx| v.go_to(3, cx))),
            ("panel", Box::new(|v, cx| v.show_contents(true, cx))),
        ];
        for (name, act) in acts {
            click(cx, on);
            wait(cx, 100);
            view.update(cx, |v, cx| act(v, cx));
            assert!(opens(cx).is_empty(), "{name}");
            view.update(cx, |v, cx| {
                v.show_contents(false, cx);
                v.zoom(None, cx);
                v.scroll(Scroll::Top, cx);
            });
            cx.run_until_parked();
        }
        // The wheel, with real events.
        click(cx, on);
        wait(cx, 100);
        cx.simulate_event(gpui::ScrollEvent {
            position: on,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-20.))),
            ..Default::default()
        });
        assert!(opens(cx).is_empty(), "the wheel");
    }

    #[gpui::test]
    fn the_pointer_leaving_the_window_does_not_cancel_the_open(cx: &mut TestAppContext) {
        let (_view, cx, on) = first_citation(cx);
        click(cx, on);
        wait(cx, 100);
        cx.simulate_event(gpui::MouseExitEvent {
            position: on,
            ..Default::default()
        });
        assert_eq!(opens(cx), [B1]);
    }

    #[gpui::test]
    fn a_middle_click_and_a_right_click_open_nothing(cx: &mut TestAppContext) {
        for button in [MouseButton::Middle, MouseButton::Right] {
            let n = gesture(cx, |cx, on| {
                press(cx, on, button, 1);
                release(cx, on, button, 1);
            });
            assert_eq!(n, 0, "{button:?}");
        }
    }

    #[gpui::test]
    fn a_drag_over_the_citation_selects_text_and_opens_nothing(cx: &mut TestAppContext) {
        let n = gesture(cx, |cx, on| {
            let end = on + point(px(120.), px(0.));
            press(cx, on, MouseButton::Left, 1);
            cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
            release(cx, end, MouseButton::Left, 1);
        });
        assert_eq!(n, 0);
    }

    #[gpui::test]
    fn a_press_on_one_citation_and_a_release_on_another_opens_nothing(cx: &mut TestAppContext) {
        let (view, cx, on) = first_citation(cx);
        let other = rest_on(cx, &view, on + point(px(30.), px(0.)), 1);
        cx.simulate_mouse_move(on, None, Modifiers::none());
        press(cx, on, MouseButton::Left, 1);
        cx.simulate_mouse_move(other, MouseButton::Left, Modifiers::none());
        release(cx, other, MouseButton::Left, 1);
        assert!(opens(cx).is_empty());
    }

    #[gpui::test]
    fn a_release_off_a_citation_in_a_table_cell_opens_nothing(cx: &mut TestAppContext) {
        let (view, cx) = open_paper(cx, linked(), |_| {});
        let at = first_hit(cx, &view, "cited-4", 4);
        let off = point(px(2.), at.y);
        press(cx, at, MouseButton::Left, 1);
        release(cx, off, MouseButton::Left, 1);
        assert!(opens(cx).is_empty());
    }

    #[gpui::test]
    fn a_pixel_of_movement_is_a_click_unless_it_selects_text(cx: &mut TestAppContext) {
        let (view, cx, on) = first_citation(cx);
        let mut last = on;
        while view.read_with(cx, |v, _| v.cites.hovered()) == Some(0) {
            last.x += px(1.);
            cx.simulate_mouse_move(last, None, Modifiers::none());
        }
        // The middle of the marker, where the two characters meet.
        let mid = point((on.x + last.x) / 2., on.y);
        let (mut clicks, mut drags) = (0, 0);
        for dx in -4..=4 {
            let to = mid + point(px(dx as f32), px(0.));
            press(cx, mid, MouseButton::Left, 1);
            cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            let selected = view.read_with(cx, |v, _| v.selected_text().is_some());
            release(cx, to, MouseButton::Left, 1);
            let n = opens(cx).len();
            assert_eq!(
                n,
                usize::from(!selected),
                "moved {dx} px, selected {selected}"
            );
            if selected {
                drags += 1;
            } else {
                clicks += 1;
            }
        }
        assert!(
            clicks > 0 && drags > 0,
            "the sweep saw both ({clicks}, {drags})"
        );
    }

    #[gpui::test]
    fn citations_in_a_table_cell_a_caption_and_a_math_flow_open(cx: &mut TestAppContext) {
        let (view, cx) = open_paper(cx, linked(), |_| {});
        let cell = first_hit(cx, &view, "cited-4", 4);
        click(cx, cell);
        assert_eq!(opens(cx), [B2], "table cell");
        let flow = rest_in(cx, &view, "text-1-0", 2);
        click(cx, flow);
        assert_eq!(opens(cx), [B2], "flow with math");
        let caption = rest_in(cx, &view, "text-2-0", 3);
        click(cx, caption);
        assert_eq!(opens(cx), [B1], "caption");
    }

    #[gpui::test]
    fn a_reference_without_a_source_opens_nothing(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let on = rest_in(cx, &view, "text-0-0", 0);
        click(cx, on);
        assert!(opens(cx).is_empty());
    }

    #[gpui::test]
    fn only_web_links_open_whatever_the_paper_says(cx: &mut TestAppContext) {
        for bad in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "file:///etc/passwd",
            "",
        ] {
            let (view, cx) = open_paper(cx, linked(), |list| list[0].source = Some(bad.into()));
            let on = rest_in(cx, &view, "text-0-0", 0);
            click(cx, on);
            assert!(opens(cx).is_empty(), "{bad:?}");
        }
    }

    #[gpui::test]
    fn a_click_on_a_marked_citation_selects_the_mark_and_opens(cx: &mut TestAppContext) {
        let (view, cx, on) = first_citation(cx);
        let mut last = on;
        while view.read_with(cx, |v, _| v.cites.hovered()) == Some(0) {
            last.x += px(1.);
            cx.simulate_mouse_move(last, None, Modifiers::none());
        }
        // A middle-button drag over the marker highlights it.
        press(cx, on, MouseButton::Middle, 1);
        cx.simulate_mouse_move(last, MouseButton::Middle, Modifiers::none());
        release(cx, last, MouseButton::Middle, 1);
        assert_eq!(view.read_with(cx, |v, _| v.marks()), 1);
        assert!(opens(cx).is_empty(), "a drag");
        let mid = point((on.x + last.x) / 2., on.y);
        cx.simulate_mouse_move(mid, None, Modifiers::none());
        click(cx, mid);
        assert!(view.read_with(cx, |v, _| v.selected_mark().is_some()));
        assert_eq!(opens(cx), [B1]);
    }

    #[gpui::test]
    fn a_tool_that_is_on_marks_dragged_text_only(cx: &mut TestAppContext) {
        let (view, cx, on) = first_citation(cx);
        cx.update(|_, cx| crate::paper_view::bind_keys(cx));
        cx.simulate_keystrokes("alt-1");
        click(cx, on);
        assert_eq!(opens(cx), [B1], "a click still opens");
        assert_eq!(view.read_with(cx, |v, _| v.marks()), 0, "and marks nothing");
    }

    #[gpui::test]
    fn a_double_click_on_a_citation_without_a_reference_selects_its_word(cx: &mut TestAppContext) {
        let (view, cx) = open_paper(cx, linked(), |_| {});
        let area = cx.debug_bounds("text-0-0").unwrap();
        let y = area.top() + px(6.);
        let mut found = false;
        // The seven has no reference, so it is no hit: scan for it between the two citations.
        let mut x = area.left() + px(60.);
        while x < area.left() + px(160.) && !found {
            let at = point(x, y);
            cx.simulate_mouse_move(at, None, Modifiers::none());
            if view.read_with(cx, |v, _| v.cites.hovered()).is_none() {
                press(cx, at, MouseButton::Left, 2);
                release(cx, at, MouseButton::Left, 2);
                found = view.read_with(cx, |v, _| v.selected_text()).as_deref() == Some("7");
            }
            x += px(2.);
        }
        assert!(found, "double-click selects the word");
        assert!(opens(cx).is_empty());
    }

    #[gpui::test]
    fn a_double_click_jumps_to_the_reference_and_selects_and_opens_nothing(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, on) = first_citation(cx);
        press(cx, on, MouseButton::Left, 1);
        release(cx, on, MouseButton::Left, 1);
        assert_eq!(view.read_with(cx, |v, _| v.top_item()), 0);
        press(cx, on, MouseButton::Left, 2);
        // Citation 0 leads to the first reference, block 4: list item 5.
        assert_eq!(view.read_with(cx, |v, _| v.top_item()), 5);
        assert_eq!(
            view.read_with(cx, |v, _| v.selected_text()),
            None,
            "no word"
        );
        release(cx, on, MouseButton::Left, 2);
        assert!(opens(cx).is_empty());
        assert_eq!(view.read_with(cx, |v, _| v.top_item()), 5);
    }

    #[gpui::test]
    fn a_third_press_acts_on_what_is_under_the_pointer_by_then(cx: &mut TestAppContext) {
        let (view, cx, on) = first_citation(cx);
        for count in [1, 2, 3] {
            press(cx, on, MouseButton::Left, count);
            release(cx, on, MouseButton::Left, count);
        }
        // No second jump, no open; the third press selected a block of the text now there.
        assert_eq!(view.read_with(cx, |v, _| v.top_item()), 5);
        assert!(view.read_with(cx, |v, _| v.selected_text().is_some()));
        assert!(opens(cx).is_empty());
    }

    #[gpui::test]
    fn the_jump_goes_to_the_citations_own_reference_when_two_print_the_same_label(
        cx: &mut TestAppContext,
    ) {
        let mut paper = linked();
        let reference = |id: &str| Block {
            id: id.into(),
            kind: BlockKind::Reference {
                label: "[1]".into(),
                spans: vec![Span::Text("Same label.".into())],
            },
        };
        // Block 0 cites the second of two references that both print "[1]".
        paper.doc.blocks.splice(
            0..6,
            [
                Block {
                    id: "P".into(),
                    kind: BlockKind::Paragraph(vec![Span::Cite {
                        target: "bib.two".into(),
                        text: "1".into(),
                    }]),
                },
                reference("bib.one"),
                reference("bib.two"),
            ],
        );
        let (view, cx) = open_paper(cx, paper, |_| {});
        let on = rest_in(cx, &view, "text-0-0", 0);
        press(cx, on, MouseButton::Left, 2);
        // The second reference is block 2: item 3, not the first one's item 2.
        assert_eq!(view.read_with(cx, |v, _| v.top_item()), 3);
    }

    #[gpui::test]
    fn a_citation_far_down_the_llama_2_paper_jumps_there(cx: &mut TestAppContext) {
        let mut paper = paper();
        paper.doc = document::parse_html(include_str!(
            "../../document/tests/fixtures/2307.09288v2.html"
        ))
        .unwrap();
        let cites = crate::citations::resolve(&paper.doc);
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
        // The selector must live for the rest of the test run: a few bytes, once.
        let selector: &'static str = Box::leak(format!("text-{block}-0").into_boxed_str());
        let at = first_hit(cx, &view, selector, cite);
        press(cx, at, MouseButton::Left, 2);
        release(cx, at, MouseButton::Left, 2);
        assert_eq!(view.read_with(cx, |v, _| v.top_item()), target + 1);
        assert!(opens(cx).is_empty());
    }
}
