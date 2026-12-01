//! Jumping to a reference: a smooth scroll that stops with it a third of the way down, a
//! flash of colour over it, and the way back to the text.

use std::time::Duration;

use gpui::{
    AnyElement, Bounds, Context, ListOffset, Pixels, Role, Task, Window, canvas, div, point,
    prelude::*, px, size,
};
use web_time::Instant;

use crate::{
    paper_view::{PaperView, ROW_GAP},
    theme::Theme,
};

/// How long the scroll takes.
const GLIDE: Duration = Duration::from_millis(250);
/// How strong the flash is. It stays that way, then fades.
const FLASH: f32 = 0.4;
const HOLD: Duration = Duration::from_millis(300);
const FADE: Duration = Duration::from_millis(1200);
/// How long the flash stays with reduced motion, which doesn't fade.
const STILL: Duration = Duration::from_secs(1);
/// How long "Back to text" is shown after a jump.
const PILL: Duration = Duration::from_secs(10);

/// The jumps in the open paper. Opening another paper makes a new view, with none.
#[derive(Default)]
pub struct Jumps {
    /// Where each jump started, the latest one last: down the paper, and across it. The second
    /// one is at 100 %, so zooming doesn't change it.
    places: Vec<(ListOffset, f32)>,
    glide: Option<Glide>,
    /// What has to stay where it is, until the next frame draws the new zoom level.
    pub held: Option<Held>,
    /// The reference (list item) that flashes, and since when.
    flash: Option<(usize, Instant)>,
    /// The "Back to text" pill is shown, if there is somewhere to return to.
    pill: bool,
    /// Ends the flash, then the pill. The next jump replaces it.
    timer: Option<Task<()>>,
}

impl Jumps {
    /// The text is moving some other way: the scroll to the reference ends where it is.
    pub fn stop(&mut self) {
        self.glide = None;
        self.held = None;
    }

    /// The zoom changed, and all the heights with it. `held` has to stay where it is.
    pub fn zoomed(&mut self, held: Option<Held>, ratio: f32) {
        self.held = held;
        for (place, _) in &mut self.places {
            place.offset_in_item *= ratio;
        }
    }

    #[cfg(test)]
    pub(crate) fn heading_to(&self) -> Option<usize> {
        self.glide.as_ref().map(|glide| glide.item)
    }
}

/// The scroll to a reference, while it runs.
struct Glide {
    item: usize,
    started: Instant,
    /// How far down the view the reference was at the start: 0 if it was above the view, and
    /// `Pixels::MAX` if it was too far down to be measured.
    from: Pixels,
}

/// A point in the paper: a list item, how much of it is above the point, and how far the point
/// is down the view.
#[derive(Clone, Copy)]
pub struct Held {
    pub item: usize,
    pub above: Above,
    pub down: Pixels,
}

#[derive(Clone, Copy)]
pub enum Above {
    /// From 0 to 1.
    Part(f32),
    /// At 100 %.
    Length(f32),
}

/// Where the view has to be in one frame.
#[derive(Clone, Copy)]
pub struct Step {
    pub item: usize,
    view: Bounds<Pixels>,
    to: Place,
}

#[derive(Clone, Copy)]
enum Place {
    /// For a [`Glide`] that started at `from`. `left` is how much of the way is still ahead, from
    /// 1 to 0.
    Third { from: Pixels, left: f32 },
    /// Where it was, for a new zoom level.
    Held(Held),
}

impl Step {
    /// Goes over the item's row, which [`PaperView::jump_step`] has put at the top of the list
    /// (or lower, if the paper ends). The list then measures the rows above it and moves to the
    /// right place before anything is painted, so no frame shows a wrong one.
    pub fn place_row(self, zoom: f32) -> AnyElement {
        canvas(
            move |row, window, _| {
                let height = self.view.size.height;
                let top = match self.to {
                    Place::Third { from, left } => {
                        let rest = (height / 3.).max(row.top() - self.view.top());
                        // From far below, only the last half view, so the reference is in sight
                        // at once.
                        let start = from.min(rest + height / 2.);
                        rest + (start - rest) * left
                    }
                    Place::Held(held) => match held.above {
                        Above::Part(part) => held.down - row.size.height * part,
                        Above::Length(length) => held.down - px(length * zoom),
                    },
                };
                let view_top = point(row.left(), row.top() - top);
                window.request_autoscroll(Bounds::new(view_top, size(px(0.), height)));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

/// How much of an ease-out (cubic) over `whole` is left after `elapsed`, from 1 to 0.
pub fn left(elapsed: Duration, whole: Duration) -> f32 {
    (1. - elapsed.as_secs_f32() / whole.as_secs_f32())
        .max(0.)
        .powi(3)
}

fn flash_opacity(elapsed: Duration) -> f32 {
    FLASH * left(elapsed.saturating_sub(HOLD), FADE)
}

/// The flash over a reference's row. It takes no mouse input, so the text under it works as usual.
pub fn flash_overlay(opacity: f32, zoom: f32, theme: Theme) -> AnyElement {
    div()
        .debug_selector(|| "reference-flash".into())
        .absolute()
        .inset_0()
        .bottom(px(ROW_GAP * zoom))
        .rounded(px(4. * zoom))
        .bg(theme.accent.opacity(opacity))
        .into_any_element()
}

impl PaperView {
    /// Scrolls smoothly until list item `item` (a reference) is a third of the way down the view,
    /// or as near to that as the ends of the paper allow.
    pub fn jump(&mut self, item: usize, cx: &mut Context<Self>) {
        self.text_moved(cx);
        if self.board.is_open() {
            self.board.places.push(self.board.camera_now());
            self.show_row(item, cx);
            return self.flash(item, cx);
        }
        let place = (self.list.logical_scroll_top(), self.across.offset);
        self.jumps.places.push(place);
        // The list knows where a row is only below the top of the view. Rows it hasn't measured
        // count as 0 px, but it has measured well past the bottom, where the exact place doesn't
        // matter.
        let from = if item < self.top_item() {
            px(0.)
        } else {
            self.list.bounds_for_item(item).map_or(Pixels::MAX, |row| {
                row.top() - self.list.viewport_bounds().top()
            })
        };
        let started = cx.background_executor().now();
        self.jumps.glide = Some(Glide {
            item,
            started,
            from,
        });
        self.flash(item, cx);
    }

    /// Flashes the reference, and shows "Back to text" for a while.
    fn flash(&mut self, item: usize, cx: &mut Context<Self>) {
        let started = cx.background_executor().now();
        self.jumps.flash = Some((item, started));
        self.jumps.pill = true;
        let flash = if cx.reduce_motion() {
            STILL
        } else {
            HOLD + FADE
        };
        self.jumps.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(flash).await;
            this.update(cx, |view, cx| {
                view.jumps.flash = None;
                cx.notify();
            })
            .ok();
            cx.background_executor().timer(PILL - flash).await;
            this.update(cx, |view, cx| {
                view.jumps.pill = false;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// What's at a place down the window. Until a frame draws the new zoom level, that's still
    /// what the zoom before it held.
    pub fn hold(&self, y: Pixels) -> Option<Held> {
        let area = self.list.viewport_bounds();
        let rows = (self.top_item()..self.list.item_count())
            .map_while(|item| Some((item, self.list.bounds_for_item(item)?)));
        let row = rows.take_while(|(_, row)| row.top() <= y).last();
        let held = row.map(|(item, row)| Held {
            item,
            above: Above::Part(((y - row.top()) / row.size.height.max(px(1.))).min(1.)),
            down: y - area.top(),
        });
        self.jumps.held.or(held)
    }

    /// Returns to where the latest jump started; false if there's no jump to return from.
    pub fn back_to_text(&mut self, cx: &mut Context<Self>) -> bool {
        if self.board.is_open() {
            return self.board.places.pop().is_some_and(|camera| {
                self.text_moved(cx);
                self.jumps.flash = None;
                self.board.look(camera);
                cx.notify();
                true
            });
        }
        let Some((place, across)) = self.jumps.places.pop() else {
            return false;
        };
        self.text_moved(cx);
        self.jumps.flash = None;
        self.list.scroll_to(place);
        self.across.offset = across;
        self.clamp_across();
        cx.notify();
        true
    }

    /// Called by each render, before it makes the list: the step to draw now, if any.
    pub fn jump_step(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Step> {
        let (item, to) = if let Some(held) = self.jumps.held.take() {
            (held.item, Place::Held(held))
        } else {
            let glide = self.jumps.glide.as_ref()?;
            let (item, from) = (glide.item, glide.from);
            let elapsed = cx.background_executor().now() - glide.started;
            let left = if cx.reduce_motion() {
                0.
            } else {
                left(elapsed, GLIDE)
            };
            if left == 0. {
                self.jumps.glide = None;
            }
            (item, Place::Third { from, left })
        };
        // The list doesn't know its place yet if the project was reopened on the canvas.
        let view = match self.list.viewport_bounds() {
            list if list.size.height > px(0.) => list,
            _ => self.board.view.get(),
        };
        let step = Step { item, view, to };
        self.list.scroll_to(ListOffset {
            item_ix: step.item,
            offset_in_item: px(0.),
        });
        // Also after the last step: the next frame draws the citations' link nodes again.
        window.request_animation_frame();
        Some(step)
    }

    /// Called by each render: the list item that flashes, and how strongly right now.
    pub fn jump_flash(&self, window: &Window, cx: &Context<Self>) -> Option<(usize, f32)> {
        let (item, started) = self.jumps.flash?;
        if cx.reduce_motion() {
            return Some((item, FLASH));
        }
        window.request_animation_frame();
        let elapsed = cx.background_executor().now() - started;
        Some((item, flash_opacity(elapsed)))
    }

    /// The "Back to text" button at the bottom of the paper. Only the button itself takes clicks;
    /// the wheel scrolls through it.
    pub fn back_pill(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let stays = match self.board.is_open() {
            true => self.board.places.is_empty(),
            false => self.jumps.places.is_empty(),
        };
        if !self.jumps.pill || stays {
            return None;
        }
        let button = div()
            .id("back-to-text")
            .debug_selector(|| "back-to-text".into())
            .role(Role::Button)
            .aria_label("Back to text")
            .px_3()
            .py_1()
            .rounded_full()
            .border_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .shadow_md()
            .text_sm()
            .text_color(theme.accent)
            .cursor_pointer()
            .hover(|style| style.bg(theme.divider))
            .block_mouse_except_scroll()
            .on_click(cx.listener(|view, _, _, cx| {
                view.back_to_text(cx);
            }))
            .child("Back to text");
        let row = div().absolute().bottom_4().left_0().right_0();
        let row = row.flex().justify_center().child(button);
        Some(row.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use document::BlockKind;
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::citations::tests::{open_paper, wait};

    /// How far the top of list item `item` is below the top of the view, and the view's height.
    fn place(
        view: &Entity<PaperView>,
        item: usize,
        cx: &mut VisualTestContext,
    ) -> (Pixels, Pixels) {
        let (row, area) = view.read_with(cx, |v, _| {
            (v.list.bounds_for_item(item), v.list.viewport_bounds())
        });
        (row.expect("drawn").top() - area.top(), area.size.height)
    }

    /// Lets `ms` pass, then draws a frame if one was asked for.
    fn frame(cx: &mut VisualTestContext, ms: u64) {
        wait(cx, ms);
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }

    /// Llama 2, and the list item of its last reference, far past anything measured.
    fn llama(cx: &mut TestAppContext) -> (Entity<PaperView>, usize, &mut VisualTestContext) {
        let mut paper = crate::contents::tests::paper(0);
        let html = include_str!("../../document/tests/fixtures/2307.09288v2.html");
        paper.doc = document::parse_html(html).unwrap();
        let is_reference = |kind: &BlockKind| matches!(kind, BlockKind::Reference { .. });
        let last = paper.doc.blocks.iter().rposition(|b| is_reference(&b.kind));
        let (view, cx) = open_paper(cx, paper, |_| {});
        (view, last.expect("it has references") + 1, cx)
    }

    #[gpui::test]
    fn a_jump_to_a_far_reference_ends_a_third_of_the_way_down(cx: &mut TestAppContext) {
        let (view, item, cx) = llama(cx);
        view.update(cx, |v, cx| v.jump(item, cx));
        cx.run_until_parked();
        // Even the first frame is on the way there, and each one is nearer.
        let mut last = Pixels::MAX;
        for ms in [0, 50, 100] {
            frame(cx, ms);
            let (top, height) = place(&view, item, cx);
            assert!(height / 3. < top && top <= height && top <= last, "{top}");
            last = top;
        }
        frame(cx, 100);
        let (top, height) = place(&view, item, cx);
        assert!((top - height / 3.).abs() < px(1.), "{top} of {height}");
    }

    #[gpui::test]
    fn the_reference_flashes_and_fades(cx: &mut TestAppContext) {
        let at = |ms| flash_opacity(Duration::from_millis(ms));
        assert_eq!((at(0), at(300), at(1500)), (0.4, 0.4, 0.));
        assert!(0. < at(900) && at(900) < 0.4);

        let (view, item, cx) = llama(cx);
        view.update(cx, |v, cx| v.jump(item, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("reference-flash").is_some());
        wait(cx, 1500);
        assert!(cx.debug_bounds("reference-flash").is_none());
    }

    #[gpui::test]
    fn the_pill_leads_back_and_is_gone_after_10_s(cx: &mut TestAppContext) {
        let (view, item, cx) = llama(cx);
        let start = view.read_with(cx, |v, _| v.list.logical_scroll_top());
        view.update(cx, |v, cx| v.jump(item, cx));
        cx.run_until_parked();
        let pill = cx.debug_bounds("back-to-text").expect("a pill");
        cx.simulate_click(pill.center(), Modifiers::none());
        assert_eq!(
            view.read_with(cx, |v, _| v.list.logical_scroll_top()),
            start
        );
        assert!(cx.debug_bounds("back-to-text").is_none());

        view.update(cx, |v, cx| v.jump(item, cx));
        wait(cx, 1500);
        wait(cx, 8499);
        assert!(cx.debug_bounds("back-to-text").is_some());
        wait(cx, 1);
        assert!(cx.debug_bounds("back-to-text").is_none());
    }

    #[gpui::test]
    fn after_a_zoom_the_way_back_still_leads_to_the_same_sentence(cx: &mut TestAppContext) {
        let (view, item, cx) = llama(cx);
        cx.simulate_resize(size(px(800.), px(700.)));
        view.update(cx, |v, cx| v.zoom_to(2., None, cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.scroll(crate::paper_view::Scroll::Line(1.), cx)
        });
        let sideways = |distance: f32, cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.simulate_event(gpui::ScrollEvent {
                position: point(px(400.), px(400.)),
                delta: gpui::ScrollDelta::Pixels(point(px(distance), px(0.))),
                ..Default::default()
            });
            view.read_with(cx, |v, _| v.across.offset)
        };
        let across = sideways(-200., cx);
        let top = |cx: &mut VisualTestContext| {
            let top = view.read_with(cx, |v, _| v.list.logical_scroll_top());
            (top.item_ix, f32::from(top.offset_in_item))
        };
        let start = top(cx);
        view.update(cx, |v, cx| v.jump(item, cx));
        assert_ne!(sideways(300., cx), across);
        cx.run_until_parked();
        view.update(cx, |v, cx| v.zoom_to(4., None, cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| v.back_to_text(cx));
        assert_eq!(top(cx), (start.0, start.1 * 2.));
        assert_eq!(view.read_with(cx, |v, _| v.across.offset), across);
    }

    #[gpui::test]
    fn with_reduced_motion_the_jump_is_instant(cx: &mut TestAppContext) {
        let (view, item, cx) = llama(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        view.update(cx, |v, cx| v.jump(item, cx));
        cx.run_until_parked();
        let (top, height) = place(&view, item, cx);
        assert!((top - height / 3.).abs() < px(1.), "{top} of {height}");
        // The highlight doesn't fade; it goes after a second.
        let flash = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| view.update(cx, |v, cx| v.jump_flash(window, cx)))
        };
        wait(cx, 999);
        assert_eq!(flash(cx), Some((item, 0.4)));
        wait(cx, 1);
        assert_eq!(flash(cx), None);
    }
}
