//! `ARXIV_PERF=1`: time to first frame, then an automatic scroll through the whole paper that
//! reports frame times, to check the 60 fps target.

use std::time::Duration;

use web_time::Instant;

use gpui::{App, Entity, Window, px};

use crate::paper_view::PaperView;

pub fn enabled() -> bool {
    std::env::var_os("ARXIV_PERF").is_some()
}

/// Logs when the first frame showing the paper starts, then runs [`scroll_benchmark`].
pub fn after_open(view: Entity<PaperView>, started: Instant, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        eprintln!(
            "perf: first frame {:?} after the link was submitted",
            started.elapsed()
        );
        scroll_benchmark(view, Vec::new(), Instant::now(), window, cx);
    });
}

/// Scrolls one step per frame until the end, recording the time between frames.
fn scroll_benchmark(
    view: Entity<PaperView>,
    mut frames: Vec<Duration>,
    last: Instant,
    window: &mut Window,
    cx: &mut App,
) {
    let now = Instant::now();
    frames.push(now - last);
    let at_end = view.update(cx, |view, cx| view.scroll_step(px(30.), cx));
    if at_end || frames.len() >= 20_000 {
        // The first interval includes the benchmark's own start-up.
        return report(&mut frames[1..]);
    }
    window.on_next_frame(move |window, cx| scroll_benchmark(view, frames, now, window, cx));
}

fn report(frames: &mut [Duration]) {
    if frames.is_empty() {
        return eprintln!("perf: paper fits on one screen, nothing to scroll");
    }
    let total: Duration = frames.iter().sum();
    frames.sort();
    let at = |q: f64| frames[((frames.len() - 1) as f64 * q) as usize];
    let slow = frames
        .iter()
        .filter(|f| f.as_secs_f64() > 1.0 / 58.0)
        .count();
    eprintln!(
        "perf: scrolled {} frames in {:.2?}: {:.1} fps, p50 {:.2?}, p95 {:.2?}, max {:.2?}, {slow} frames over 17 ms",
        frames.len(),
        total,
        frames.len() as f64 / total.as_secs_f64(),
        at(0.5),
        at(0.95),
        at(1.0),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_handles_empty_and_single_frames() {
        report(&mut []);
        report(&mut [Duration::from_millis(16)]);
    }
}
