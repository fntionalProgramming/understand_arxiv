//! The window's root view: top bar with the link input, and the paper area.

use std::{path::Path, sync::Arc, time::Instant};

use arxiv::{ArxivId, Client};
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, SharedString, Task, Window,
    actions, div, prelude::*, px,
};
use store::Store;

use crate::{
    load,
    paper_view::{self, PaperView},
    theme::Theme,
    tokio_bridge,
};

actions!(reader, [Paste]);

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
    focus: FocusHandle,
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
}

impl Reader {
    pub fn new(client: Arc<Client>, store: Arc<Store>, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            mode: Mode::Focus,
            input: String::new(),
            view: View::Empty,
            client,
            store,
            loading: None,
            figures: None,
        }
    }

    /// Opens `input` as if it had been pasted.
    pub fn open_input(&mut self, input: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input = input;
        self.open(window, cx);
    }

    /// ⌘V anywhere: paste replaces the input and opens it right away.
    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.open_input(text.trim().to_string(), window, cx);
        }
    }

    // shortcut: no cursor, selection or IME in the input; paste is the main way in.
    // Upgrade to an EntityInputHandler-based field when editing links by hand matters.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform || keystroke.modifiers.control {
            return;
        }
        match keystroke.key.as_str() {
            "enter" => self.open(window, cx),
            "backspace" => {
                self.input.pop();
            }
            "escape" => self.input.clear(),
            _ => match &keystroke.key_char {
                Some(text) => self.input.push_str(text),
                None => return,
            },
        }
        cx.notify();
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.trim().to_string();
        if input.is_empty() {
            return;
        }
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
                let items = Arc::new(paper_view::prepare(&paper, &net_store));
                let saved = paper_view::saved_figures(&items);
                Ok::<_, load::LoadError>((paper, origin, items, saved))
            })
            .await;
            this.update_in(cx, |this, window, cx| {
                this.view = match result {
                    Ok((paper, origin, items, saved)) => {
                        eprintln!(
                            "opened {} ({origin:?}) in {:?}",
                            paper.meta.id,
                            started.elapsed()
                        );
                        let missing: Vec<_> = paper_view::figures(&items)
                            .filter(|f| !saved.contains(&f.path))
                            .map(|f| (f.src.clone(), f.path.clone()))
                            .collect();
                        let view = cx.new(|_| PaperView::new(items, saved));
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

    fn top_bar(&self, theme: Theme) -> impl IntoElement {
        let title: SharedString = match &self.view {
            View::Paper { title, .. } => title.clone(),
            _ => "aRxiv".into(),
        };
        div()
            .h(px(38.))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            // Room for the traffic lights of the transparent title bar.
            .pl(px(80.))
            .pr_3()
            .border_b_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(title),
            )
            .child(self.input_field(theme, px(320.)))
    }

    fn input_field(&self, theme: Theme, width: gpui::Pixels) -> impl IntoElement {
        let (text, color) = if self.input.is_empty() {
            ("Paste an arXiv link or ID".to_string(), theme.muted)
        } else {
            (self.input.clone(), theme.text)
        };
        div()
            .w(width)
            .h(px(26.))
            .px_2()
            .flex()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(theme.divider)
            .bg(theme.background)
            .text_sm()
            .text_color(color)
            .truncate()
            .child(text)
    }

    fn body(&self, theme: Theme) -> impl IntoElement {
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
                .child(self.input_field(theme, px(420.)))
                .child(div().text_xs().child("⌘V to paste · Return to open")),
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

/// Downloads each missing figure once (the client's rate limit spaces them), showing each as
/// soon as its file is saved. A failed figure keeps its placeholder.
fn download_figures(
    id: ArxivId,
    missing: Vec<(String, Arc<Path>)>,
    view: Entity<PaperView>,
    client: Arc<Client>,
    store: Arc<Store>,
    window: &Window,
    cx: &mut Context<Reader>,
) -> Task<()> {
    cx.spawn_in(window, async move |_, cx| {
        for (src, path) in missing {
            let (client, store, id) = (client.clone(), store.clone(), id.clone());
            let fetched = tokio_bridge::spawn(async move {
                let bytes = client.fetch_bytes(&src).await?;
                store.write_figure(&id, &src, &bytes)?;
                Ok::<_, load::LoadError>(())
            })
            .await;
            match fetched {
                Ok(()) => view.update(cx, |view, cx| view.figure_saved(path, cx)),
                Err(e) => eprintln!("figure not downloaded: {e}"),
            }
        }
    })
}

impl Focusable for Reader {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        div()
            .key_context("Reader")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::paste))
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .child(self.top_bar(theme))
            .child(match self.mode {
                // Canvas mode will zoom out to the whiteboard; until then it shows the paper.
                Mode::Focus | Mode::Canvas => self.body(theme),
            })
    }
}
