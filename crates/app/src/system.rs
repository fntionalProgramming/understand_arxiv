//! The system calls the app makes, in one place: the double-click time, reduced motion and opening
//! a link.

use std::time::Duration;

use gpui::App;

/// How long the second click of a double-click may take. On the Mac it is the system setting
/// (System Settings, Mouse), which is also what decides `click_count` there. In the browser it is
/// 500 ms: gpui_web groups clicks that are less than 400 ms apart, so 500 ms always covers it,
/// provided every press cancels what was waiting.
pub fn double_click_interval() -> Duration {
    #[cfg(test)]
    return tests::INTERVAL.with(std::cell::Cell::get);
    #[cfg(all(not(test), not(target_family = "wasm")))]
    // Reads the user's setting; it takes no argument and touches no state of ours.
    return Duration::try_from_secs_f64(objc2_app_kit::NSEvent::doubleClickInterval())
        .ok()
        .filter(|wait| !wait.is_zero())
        .unwrap_or(FALLBACK);
    #[cfg(all(not(test), target_family = "wasm"))]
    return FALLBACK;
}

#[cfg(not(test))]
const FALLBACK: Duration = Duration::from_millis(500);

/// Whether the user asked for less motion: "Reduce motion" in the Mac's accessibility settings, or
/// the browser's `prefers-reduced-motion`. Only `main` calls this and passes the answer to gpui;
/// everything else asks `cx.reduce_motion()`.
pub fn reduce_motion() -> bool {
    #[cfg(not(target_family = "wasm"))]
    return objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    #[cfg(target_family = "wasm")]
    return web_sys::window()
        .and_then(|window| {
            let query = window.match_media("(prefers-reduced-motion: reduce)");
            query.ok().flatten()
        })
        .is_some_and(|query| query.matches());
}

/// True for `http` and `https` links, whatever the case of the scheme, and nothing else. Paper
/// text is untrusted: this is checked again where a link is opened.
pub fn is_web_link(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && rest.strip_prefix("//").is_some_and(|host| !host.is_empty())
}

/// Opens `url` in the user's browser; false if it isn't a web link, and nothing happens.
///
/// On the Mac that is the system's `open`. In the browser it is `window.open` with `noopener` and
/// `noreferrer`, because gpui_web's `open_url` sets neither and the new page could reach ours.
/// With `noopener` the browser returns no window even when the page did open, so that result says
/// nothing about a blocked popup and is not looked at.
pub fn open_url(url: &str, cx: &mut App) -> bool {
    if !is_web_link(url) {
        return false;
    }
    #[cfg(test)]
    tests::OPENED.with(|log| log.borrow_mut().push(url.to_string()));
    #[cfg(not(target_family = "wasm"))]
    cx.open_url(url);
    #[cfg(target_family = "wasm")]
    {
        let _ = cx;
        let opened = web_sys::window().map(|window| {
            window.open_with_url_and_target_and_features(url, "_blank", "noopener,noreferrer")
        });
        if let Some(Err(e)) = opened {
            web_sys::console::warn_1(&format!("could not open {url}: {e:?}").into());
        }
    }
    true
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    thread_local! {
        /// Every link opened on this thread, in order: gpui's test platform keeps only the last.
        pub(crate) static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        /// What the system's double-click time is, for the rules to read.
        pub(crate) static INTERVAL: Cell<Duration> = const { Cell::new(Duration::from_millis(500)) };
    }

    pub(crate) fn opened() -> Vec<String> {
        OPENED.with(|log| log.borrow().clone())
    }

    #[test]
    fn only_web_links_are_opened_whatever_the_case() {
        for ok in [
            "https://example.org/a",
            "http://example.org",
            "HTTPS://EXAMPLE.ORG",
            "Http://example.org/x?y=1#z",
        ] {
            assert!(is_web_link(ok), "{ok}");
        }
        for refused in [
            "",
            "   ",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,hi",
            "ftp://example.org",
            "example.org",
            "https:",
            "https://",
            "https:example.org",
            " https://example.org",
            "ｈttps://example.org",
            "é://x",
        ] {
            assert!(!is_web_link(refused), "{refused:?}");
        }
    }

    #[test]
    fn the_interval_comes_from_the_system_and_is_never_zero() {
        // Not under `cfg(test)`, which reads a fixed value: this is the setting's own range.
        let wait = Duration::try_from_secs_f64(objc2_app_kit::NSEvent::doubleClickInterval());
        assert!(wait.is_ok_and(|w| w >= Duration::from_millis(100) && w <= Duration::from_secs(5)));
        assert_eq!(double_click_interval(), Duration::from_millis(500));
    }

    #[gpui::test]
    fn a_link_opens_once_and_a_refused_one_never(cx: &mut gpui::TestAppContext) {
        let open = |cx: &mut gpui::TestAppContext, url| cx.update(|cx| open_url(url, cx));
        assert!(!open(cx, "javascript:alert(1)"));
        assert!(!open(cx, "FILE:///etc/passwd"));
        assert!(!open(cx, ""));
        assert!(opened().is_empty());
        assert!(open(cx, "HTTPS://example.org/a"));
        assert_eq!(opened(), ["HTTPS://example.org/a"]);
    }
}
