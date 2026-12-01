#![cfg_attr(target_family = "wasm", no_main)]

mod ask;
mod canvas_arrows;
mod canvas_images;
mod canvas_items;
mod canvas_notes;
mod canvas_view;
mod card;
mod citations;
#[cfg(not(target_family = "wasm"))]
mod claude;
mod composer;
mod contents;
mod formulas;
mod home;
mod home_view;
mod import_field;
mod jump;
mod load;
mod paper_view;
mod perf;
mod reader;
mod saving;
mod scaled_text;
#[cfg(not(target_family = "wasm"))]
mod session;
mod system;
#[cfg_attr(target_family = "wasm", path = "terminal_web.rs")]
mod terminal;
#[cfg(not(target_family = "wasm"))]
mod terminal_grid;
#[cfg(not(target_family = "wasm"))]
mod terminal_keys;
mod text_field;
mod theme;
mod tokio_bridge;
#[cfg(target_family = "wasm")]
mod web_shell;

use std::sync::Arc;

use gpui::{
    App, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, actions,
    prelude::*, px, size,
};

use reader::{
    Back, Bottom, LineDown, LineUp, NewProject, Next, PageDown, PageUp, Reader, Save, ShorterPanel,
    TallerPanel, Target, ToggleContents, TogglePanel, Top, ZoomIn, ZoomOut, ZoomReset,
};

actions!(app, [Quit]);

#[cfg(not(target_family = "wasm"))]
fn main() {
    run();
}

/// The browser build's entry point, called when the page loads the module.
#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    run();
}

/// The browser has no system fonts: bundle the UI font (IBM Plex Sans) and a monospace font for
/// math (Lilex). Both are under the SIL Open Font License; see `assets/fonts/`.
#[cfg(target_family = "wasm")]
fn load_fonts(cx: &App) {
    use std::borrow::Cow;
    let fonts = [
        Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSans-Italic.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSans-SemiBoldItalic.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/Lilex-Regular.ttf").as_slice()),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts.into()) {
        log_error(&format!("Couldn't load the fonts: {e:#}"));
    }
}

fn bind_keys(cx: &mut App) {
    text_field::bind_keys(cx);
    home_view::bind_keys(cx);
    paper_view::bind_keys(cx);
    #[cfg(not(target_family = "wasm"))]
    terminal::bind_keys(cx);
    // In the terminal, these go to the program. The composer's must not reach the paper.
    let paper = Some("Reader && !Terminal && !Composer");
    cx.bind_keys([
        KeyBinding::new("cmd-[", Back, None),
        KeyBinding::new("cmd-n", NewProject, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-s", Save, None),
        KeyBinding::new("ctrl-`", TogglePanel, None),
        KeyBinding::new("ctrl-up", TallerPanel, Some("Panel")),
        KeyBinding::new("ctrl-down", ShorterPanel, Some("Panel")),
        KeyBinding::new("cmd-\\", ToggleContents, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-0", ZoomReset, None),
        KeyBinding::new("down", LineDown, paper),
        KeyBinding::new("up", LineUp, paper),
        KeyBinding::new("pagedown", PageDown, paper),
        KeyBinding::new("pageup", PageUp, paper),
        KeyBinding::new("cmd-down", Bottom, None),
        KeyBinding::new("cmd-up", Top, None),
        KeyBinding::new("end", Bottom, paper),
        KeyBinding::new("home", Top, paper),
    ]);
}

fn run() {
    let client = match arxiv::Client::new() {
        Ok(client) => Arc::new(client),
        Err(e) => return log_error(&e.to_string()),
    };
    let store = match store::Store::open_default() {
        Ok(store) => Arc::new(store),
        Err(e) => return log_error(&e.to_string()),
    };

    #[cfg(not(target_family = "wasm"))]
    system::hold_quits();
    gpui_platform::application().run(move |cx: &mut App| {
        // Every way to quit ends here. This waits, because after it nothing else runs.
        #[cfg(not(target_family = "wasm"))]
        cx.on_app_quit(|_| {
            session::stop_all();
            async {}
        })
        .detach();
        #[cfg(target_family = "wasm")]
        load_fonts(cx);
        cx.set_reduce_motion(system::reduce_motion());
        bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(980.), px(760.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("aRxiv".into()),
                appears_transparent: true,
                traffic_light_position: Some(gpui::point(px(12.), px(12.))),
            }),
            ..Default::default()
        };
        let opened = cx.open_window(options, |window, cx| {
            let reader = cx.new(|cx| Reader::new(client, store, window, cx));
            // The setting may have changed while another app was in front.
            reader.update(cx, |_, cx| {
                cx.observe_window_activation(window, |_, window, cx| {
                    if window.is_window_active() {
                        cx.set_reduce_motion(system::reduce_motion());
                    }
                })
                .detach();
            });
            let closing = reader.clone();
            window.on_window_should_close(cx, move |window, cx| {
                closing.update(cx, |reader, cx| reader.can_close(window, cx))
            });
            // In the browser the page decides (web/shell.js).
            if cfg!(not(target_family = "wasm")) {
                window.focus(&reader.focus_handle(cx), cx);
            }
            // `arxiv-reader <link>` opens a paper at launch.
            if let Some(link) = std::env::args().nth(1) {
                reader.update(cx, |reader, cx| {
                    reader.leave(Next::Open(Target::Link(link)), window, cx);
                });
            }
            reader
        });
        match opened {
            Ok(window) => {
                let quit = move |cx: &mut App| {
                    let leave = window.update(cx, |reader, window, cx| {
                        reader.leave(Next::Quit, window, cx);
                    });
                    if leave.is_err() {
                        system::quit(cx); // The window is closed, and its project with it.
                    }
                };
                // Deferred, because the key press may come from this window, which can't be
                // updated until that's done.
                cx.on_action(move |_: &Quit, cx| cx.defer(quit));
                #[cfg(not(target_family = "wasm"))]
                {
                    let cx = cx.to_async();
                    // A task starts later, and starting one doesn't use gpui's state.
                    system::on_held_quit(move || {
                        cx.spawn(async move |cx| cx.update(quit)).detach()
                    });
                }
            }
            Err(e) => {
                log_error(&format!("Couldn't open the window: {e}"));
                cx.quit();
            }
        }
        cx.activate(true);
    });
}

/// stderr natively; the browser console on the web (stderr goes nowhere there).
fn log_error(message: &str) {
    #[cfg(target_family = "wasm")]
    web_sys::console::error_1(&message.into());
    #[cfg(not(target_family = "wasm"))]
    eprintln!("{message}");
}
