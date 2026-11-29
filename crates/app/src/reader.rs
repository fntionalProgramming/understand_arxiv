//! The window's root view: top bar with the link input, and the paper area.

use std::sync::Arc;

use web_time::Instant;

use arxiv::{ArxivId, Client};
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseMoveEvent,
    Pixels, SharedString, Subscription, Task, Window, actions, div, prelude::*, px,
};
use store::Store;

use crate::{
    history::History,
    load,
    paper_view::{self, PaperView, Scroll},
    perf,
    theme::Theme,
    tokio_bridge,
};

actions!(
    reader,
    [
        Paste,
        Back,
        TogglePanel,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        LineDown,
        LineUp,
        PageDown,
        PageUp,
        Top,
        Bottom
    ]
);

const PANEL_MIN_HEIGHT: f32 = 80.;

/// What the window shows. Canvas (the whiteboard) is designed for but not built in Phase 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Focus,
    #[allow(dead_code)]
    Canvas,
}

enum View {
    Empty,
    Loading(SharedString),
    Paper {
        title: SharedString,
        view: Entity<PaperView>,
    },
    Error(SharedString),
}

pub struct Reader {
    /// The window's root focus: paper scrolling and shortcuts.
    focus: FocusHandle,
    /// The link input; clicking it focuses it.
    input_focus: FocusHandle,
    /// Why the typed link can't be opened (`field.invalid`), shown at the field.
    field_error: Option<SharedString>,
    history: History,
    mode: Mode,
    /// The link input's text.
    input: String,
    view: View,
    client: Arc<Client>,
    store: Arc<Store>,
    /// The paper being opened; replacing it drops (cancels) the previous one.
    loading: Option<Task<()>>,
    /// Figure downloads for the open paper; dropped (stopped) when another paper opens.
    figures: Option<Task<()>>,
    /// The bottom panel, reserved for the prompt terminal (an empty placeholder in Phase 1).
    panel_open: bool,
    panel_height: Pixels,
    resizing_panel: bool,
    _appearance: Subscription,
}

impl Reader {
    pub fn new(
        client: Arc<Client>,
        store: Arc<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            input_focus: cx.focus_handle(),
            field_error: None,
            history: History::default(),
            mode: Mode::Focus,
            input: String::new(),
            view: View::Empty,
            client,
            store,
            loading: None,
            figures: None,
            panel_open: false,
            panel_height: px(200.),
            resizing_panel: false,
            // Light/dark follows the system, live.
            _appearance: cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        }
    }

    /// Opens `input` as if it had been pasted.
    pub fn open_input(&mut self, input: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input = input;
        self.open(window, cx);
    }

    /// ⌘[ or the Back button: the previous paper (from disk), or the start screen.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        let showing_paper = matches!(self.view, View::Paper { .. });
        match self.history.back(showing_paper) {
            Some(id) => self.open_input(id.to_string(), window, cx),
            None => {
                self.view = View::Empty;
                self.input.clear();
                self.field_error = None;
                self.loading = None;
                self.figures = None;
                window.focus(&self.input_focus, cx);
                cx.notify();
            }
        }
    }

    /// ⌘V anywhere: paste replaces the input and opens it right away.
    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        // The async read is the one that works in the browser (the sync read is always empty
        // there). It starts now, inside the key press or click, as browsers require.
        let read = cx.read_from_clipboard_async();
        cx.spawn_in(window, async move |this, cx| {
            let text = match read.await {
                Ok(item) => item.and_then(|item| item.text()),
                Err(e) => {
                    let message = format!("Couldn't read the clipboard: {e}");
                    return this
                        .update(cx, |this, cx| {
                            this.field_error = Some(message.into());
                            cx.notify();
                        })
                        .ok();
                }
            };
            this.update_in(cx, |this, window, cx| match text {
                Some(text) => this.open_input(text.trim().to_string(), window, cx),
                None => {
                    this.field_error = Some("The clipboard has no text to paste.".into());
                    cx.notify();
                }
            })
            .ok()
        })
        .detach();
    }

    // shortcut: no cursor movement, selection or IME in the input; paste is the main way in.
    // Upgrade to an EntityInputHandler-based field when editing links by hand matters.
    fn input_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform || keystroke.modifiers.control {
            return;
        }
        match keystroke.key.as_str() {
            "enter" => return self.open(window, cx),
            "backspace" => {
                self.input.pop();
            }
            "escape" => self.input.clear(),
            _ => match &keystroke.key_char {
                Some(text) => self.input.push_str(text),
                None => return,
            },
        }
        // Typing fixes the problem, so the message about the old text goes.
        self.field_error = None;
        cx.stop_propagation();
        cx.notify();
    }

    /// Space pages down, like Preview, whenever the link input isn't focused.
    fn key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.key == "space" && !keystroke.modifiers.platform {
            let page = if keystroke.modifiers.shift { -1. } else { 1. };
            self.scroll(Scroll::Page(page), cx);
        }
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.trim().to_string();
        if input.is_empty() {
            return;
        }
        // A link that can't be an arXiv ID is reported at the field; the typed text stays.
        if let Err(e) = arxiv::parse_id(&input) {
            self.field_error = Some(e.to_string().into());
            window.focus(&self.input_focus, cx);
            return cx.notify();
        }
        self.field_error = None;
        window.focus(&self.focus, cx);
        self.view = View::Loading(format!("Opening {input}…").into());
        cx.notify();
        let (client, store) = (self.client.clone(), self.store.clone());
        let started = Instant::now();
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            // Fetch, parse and prepare the display items all off the UI thread.
            let net_store = store.clone();
            let net_client = client.clone();
            let result = tokio_bridge::spawn(async move {
                let (paper, origin) = load::open(&net_client, &net_store, &input).await?;
                let items = Arc::new(paper_view::prepare(&paper));
                // Figures already in the cache show at once; the rest download afterwards.
                let mut images = paper_view::Images::new();
                let mut missing = Vec::new();
                for src in paper_view::figure_srcs(&items) {
                    // A figure the cache can't read is simply fetched again.
                    match net_store
                        .read_figure(&paper.meta.id, &src)
                        .await
                        .ok()
                        .flatten()
                    {
                        Some(bytes) => {
                            if let Some(image) = paper_view::figure_image(&src, bytes) {
                                images.insert(src, image);
                            }
                        }
                        None => missing.push(src),
                    }
                }
                Ok::<_, load::LoadError>((paper, origin, items, images, missing))
            })
            .await;
            this.update_in(cx, |this, window, cx| {
                this.view = match result {
                    Ok((paper, origin, items, images, missing)) => {
                        eprintln!(
                            "opened {} ({origin:?}) in {:?}",
                            paper.meta.id,
                            started.elapsed()
                        );
                        this.history.opened(paper.meta.id.clone());
                        let view = cx.new(|_| PaperView::new(items, images));
                        if perf::enabled() {
                            perf::after_open(view.clone(), started, window);
                        }
                        this.figures = Some(download_figures(
                            paper.meta.id,
                            missing,
                            view.clone(),
                            client,
                            store,
                            window,
                            cx,
                        ));
                        View::Paper {
                            title: paper.meta.title.clone().into(),
                            view,
                        }
                    }
                    Err(e) => View::Error(e.to_string().into()),
                };
                this.loading = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn top_bar(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, title_color): (SharedString, _) = match (&self.field_error, &self.view) {
            (Some(error), _) => (error.clone(), theme.error),
            (None, View::Paper { title, .. }) => (title.clone(), theme.text),
            (None, _) => ("aRxiv".into(), theme.text),
        };
        div()
            .h(px(38.))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            // Room for the traffic lights of the transparent macOS title bar.
            .pl(px(if cfg!(target_family = "wasm") {
                12.
            } else {
                80.
            }))
            .pr_3()
            .border_b_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            // The title bar is transparent, so this bar is what the user drags the window by.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .when(!matches!(self.view, View::Empty), |bar| {
                bar.child(
                    div()
                        .id("back")
                        .flex_none()
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .text_sm()
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.divider))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| this.back(&Back, window, cx)))
                        .child("‹ Back"),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(title_color)
                    .child(title),
            )
            // The empty state has its own, centered input: show only one.
            .when(!matches!(self.view, View::Empty), |bar| {
                bar.child(self.input_field(theme, px(360.), window, cx))
            })
    }

    /// The link input (`field.focus`: accent ring and caret while focused) with a Paste button.
    fn input_field(
        &self,
        theme: Theme,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = self.input_focus.is_focused(window);
        let (text, color) = if self.input.is_empty() {
            ("Paste an arXiv link or ID".to_string(), theme.muted)
        } else {
            (self.input.clone(), theme.text)
        };
        let border = match (&self.field_error, focused) {
            (Some(_), _) => theme.error,
            (None, true) => theme.accent,
            (None, false) => theme.divider,
        };
        div()
            .id("link-input")
            .track_focus(&self.input_focus)
            .on_key_down(cx.listener(Self::input_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.input_focus, cx);
                    cx.stop_propagation(); // Don't start a window drag from the top bar.
                    cx.notify();
                }),
            )
            .w(width)
            .h(px(28.))
            .pl_2()
            .pr(px(3.))
            .flex()
            .items_center()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(theme.background)
            .cursor_text()
            .text_sm()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .text_color(color)
                    .child(div().truncate().child(text))
                    .when(focused, |row| {
                        row.child(div().w(px(1.)).h(px(15.)).bg(theme.text))
                    }),
            )
            .child(
                div()
                    .id("paste-link")
                    .flex_none()
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .text_xs()
                    .text_color(theme.accent)
                    .bg(theme.surface)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.divider))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| this.paste(&Paste, window, cx)))
                    .child("Paste link"),
            )
    }

    fn body(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let centered = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .text_color(theme.muted);
        match &self.view {
            View::Empty => centered
                .child(self.input_field(theme, px(460.), window, cx))
                .child(match &self.field_error {
                    Some(error) => div().text_xs().text_color(theme.error).child(error.clone()),
                    None => div()
                        .text_xs()
                        .child("⌘V pastes and opens · Return opens what you typed"),
                }),
            View::Loading(message) => centered.child(message.clone()),
            View::Error(message) => centered.child(
                div()
                    .max_w(px(520.))
                    .text_color(theme.error)
                    .child(message.clone()),
            ),
            View::Paper { view, .. } => div().flex_1().min_h_0().child(view.clone()),
        }
    }
}

/// Downloads each missing figure once (the client's rate limit spaces them) into the cache, and
/// shows it from those bytes. A failed figure keeps its placeholder.
fn download_figures(
    id: ArxivId,
    missing: Vec<String>,
    view: Entity<PaperView>,
    client: Arc<Client>,
    store: Arc<Store>,
    window: &Window,
    cx: &mut Context<Reader>,
) -> Task<()> {
    cx.spawn_in(window, async move |_, cx| {
        for src in missing {
            let (client, store, id, key) = (client.clone(), store.clone(), id.clone(), src.clone());
            let fetched = tokio_bridge::spawn(async move {
                let bytes = client.fetch_bytes(&key).await?;
                // Still show a figure the cache failed to keep; it's fetched again next time.
                if let Err(e) = store.write_figure(&id, &key, &bytes).await {
                    eprintln!("figure not cached: {e}");
                }
                Ok::<_, load::LoadError>(bytes)
            })
            .await;
            match fetched.map(|bytes| paper_view::figure_image(&src, bytes)) {
                Ok(Some(image)) => view.update(cx, |view, cx| view.figure_ready(src, image, cx)),
                Ok(None) => eprintln!("figure in a format that can't be shown: {src}"),
                Err(e) => eprintln!("figure not downloaded: {e}"),
            }
        }
    })
}

impl Reader {
    fn paper(&self) -> Option<&Entity<PaperView>> {
        match &self.view {
            View::Paper { view, .. } => Some(view),
            _ => None,
        }
    }

    fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        if let Some(view) = self.paper() {
            view.update(cx, |view, cx| view.scroll(scroll, cx));
        }
    }

    fn zoom(&mut self, step: Option<f32>, cx: &mut Context<Self>) {
        if let Some(view) = self.paper() {
            view.update(cx, |view, cx| view.zoom(step, cx));
        }
    }

    fn bottom_panel(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(self.panel_height)
            .flex_none()
            .flex()
            .flex_col()
            .bg(theme.surface)
            .border_t_1()
            .border_color(theme.divider)
            .child(
                // Drag handle: a thin strip along the top edge.
                div().h(px(5.)).w_full().cursor_row_resize().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| this.resizing_panel = true),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(theme.muted)
                    .child("Prompt terminal: coming in a later phase"),
            )
    }

    fn resize_panel(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.resizing_panel {
            return;
        }
        let window_height = window.viewport_size().height;
        let max = (window_height * 0.8).max(px(PANEL_MIN_HEIGHT));
        self.panel_height = (window_height - event.position.y).clamp(px(PANEL_MIN_HEIGHT), max);
        cx.notify();
    }
}

impl Focusable for Reader {
    /// The link input: the first thing to do in an empty window.
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.input_focus.clone()
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        div()
            .key_context("Reader")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(|this, _: &TogglePanel, _, cx| {
                this.panel_open = !this.panel_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(Some(0.1), cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(Some(-0.1), cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.zoom(None, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.scroll(Scroll::Line(1.), cx)))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.scroll(Scroll::Line(-1.), cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.scroll(Scroll::Page(1.), cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.scroll(Scroll::Page(-1.), cx)))
            .on_action(cx.listener(|this, _: &Top, _, cx| this.scroll(Scroll::Top, cx)))
            .on_action(cx.listener(|this, _: &Bottom, _, cx| this.scroll(Scroll::Bottom, cx)))
            .on_mouse_move(cx.listener(Self::resize_panel))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.resizing_panel = false),
            )
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .child(self.top_bar(theme, window, cx))
            .child(match self.mode {
                // Canvas mode will zoom out to the whiteboard; until then it shows the paper.
                Mode::Focus | Mode::Canvas => self.body(theme, window, cx),
            })
            .when(self.panel_open, |root| {
                root.child(self.bottom_panel(theme, cx))
            })
    }
}
