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
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "the paper wires the rules in the next commit")
)]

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
