mod history;
mod load;
mod paper_view;
mod perf;
mod reader;
mod theme;
mod tokio_bridge;

use std::sync::Arc;

use gpui::{
    App, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, actions,
    prelude::*, px, size,
};

use reader::{
    Back, Bottom, LineDown, LineUp, PageDown, PageUp, Paste, Reader, TogglePanel, Top, ZoomIn,
    ZoomOut, ZoomReset,
};

actions!(app, [Quit]);

fn main() {
    let client = match arxiv::Client::new() {
        Ok(client) => Arc::new(client),
        Err(e) => return eprintln!("{e}"),
    };
    let store = match store::Store::open_default() {
        Ok(store) => Arc::new(store),
        Err(e) => return eprintln!("{e}"),
    };

    gpui_platform::application().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("cmd-v", Paste, None),
            KeyBinding::new("cmd-[", Back, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-j", TogglePanel, None),
            KeyBinding::new("cmd-=", ZoomIn, None),
            KeyBinding::new("cmd-+", ZoomIn, None),
            KeyBinding::new("cmd--", ZoomOut, None),
            KeyBinding::new("cmd-0", ZoomReset, None),
            KeyBinding::new("down", LineDown, None),
            KeyBinding::new("up", LineUp, None),
            KeyBinding::new("pagedown", PageDown, None),
            KeyBinding::new("pageup", PageUp, None),
            KeyBinding::new("cmd-down", Bottom, None),
            KeyBinding::new("cmd-up", Top, None),
            KeyBinding::new("end", Bottom, None),
            KeyBinding::new("home", Top, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());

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
            window.focus(&reader.focus_handle(cx), cx);
            // `arxiv-reader <link>` opens a paper at launch.
            if let Some(link) = std::env::args().nth(1) {
                reader.update(cx, |reader, cx| reader.open_input(link, window, cx));
            }
            reader
        });
        if let Err(e) = opened {
            eprintln!("Couldn't open the window: {e}");
            cx.quit();
        }
        cx.activate(true);
    });
}
