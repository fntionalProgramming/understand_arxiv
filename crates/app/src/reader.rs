//! The window's root view: top bar with the link input, and the paper area.

use std::sync::Arc;

use web_time::Instant;

use arxiv::{ArxivId, Client};
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseMoveEvent,
    Pixels, SharedString, Subscription, Task, Window, actions, div, prelude::*, px,
};
use project::ViewState;
use store::Store;

use crate::{
    citations, contents, formulas,
    history::History,
    load,
    paper_view::{self, PaperView, Scroll},
    perf,
    saving::{Closing, OpenProject, Status},
    text_field::{FieldEvent, TextField},
    theme::Theme,
    tokio_bridge,
};

actions!(
    reader,
    [
        Back,
        Save,
        TogglePanel,
        ToggleContents,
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

/// What happens once the open project can close.
pub enum Next {
    Back,
    Open(String),
    CloseWindow,
    Quit,
}

/// What the user can do about a project that isn't saved, in the bar and in the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Retry,
    Export,
    CloseWithoutSaving,
    KeepMine,
    LoadFromDisk,
}

pub struct Reader {
    /// The window's root focus: paper scrolling and shortcuts.
    focus: FocusHandle,
    /// The link field: a real text field (cursor, selection, shortcuts, paste).
    field: Entity<TextField>,
    /// Why the typed link can't be opened (`field.invalid`), shown at the field.
    field_error: Option<SharedString>,
    history: History,
    mode: Mode,
    view: View,
    /// The project behind the paper on screen.
    project: Option<Entity<OpenProject>>,
    _project_changed: Option<[Subscription; 2]>,
    /// Set while the project is closing.
    next: Option<Next>,
    /// The dialog about a project that can't be saved is open.
    asking: bool,
    client: Arc<Client>,
    store: Arc<Store>,
    /// The paper being opened; replacing it drops (cancels) the previous one.
    loading: Option<Task<()>>,
    /// Figure downloads for the open paper; dropped (stopped) when another paper opens.
    figures: Option<Task<()>>,
    /// Formula rendering for the open paper; dropped (stopped) when another paper opens.
    math: Option<Task<()>>,
    /// The open paper's formulas, rendered again when the zoom or the light/dark appearance
    /// changes.
    formula_list: Arc<Vec<paper_view::FormulaRef>>,
    /// The bottom panel, reserved for the prompt terminal (an empty placeholder in Phase 1).
    panel_open: bool,
    /// The contents panel.
    contents_open: bool,
    panel_height: Pixels,
    resizing_panel: bool,
    _appearance: Subscription,
    _activation: Subscription,
    _field_events: Subscription,
    /// The page's open/back requests (browser build).
    #[cfg(target_family = "wasm")]
    _page: Task<()>,
}

impl Reader {
    pub fn new(
        client: Arc<Client>,
        store: Arc<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| TextField::new("Paste an arXiv link or ID", cx));
        let _field_events = cx.subscribe_in(&field, window, |this, _, event, window, cx| {
            match event {
                // Editing fixes the problem, so the message about the old text goes; the Open
                // button appears or disappears with the text.
                FieldEvent::Changed => this.field_error = None,
                FieldEvent::Submitted => this.open(window, cx),
                FieldEvent::Cancelled => {}
            }
            cx.notify();
        });
        Self {
            focus: cx.focus_handle(),
            field,
            field_error: None,
            history: History::default(),
            mode: Mode::Focus,
            view: View::Empty,
            project: None,
            _project_changed: None,
            next: None,
            asking: false,
            client,
            store,
            loading: None,
            figures: None,
            math: None,
            formula_list: Arc::default(),
            panel_open: false,
            contents_open: true,
            panel_height: px(200.),
            resizing_panel: false,
            // Light/dark follows the system, live.
            _appearance: cx.observe_window_appearance(window, |this, window, cx| {
                // Formulas are pictures in the text colour, so they're drawn again.
                this.render_math(window, cx);
                cx.notify();
            }),
            _activation: cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.save(cx);
                } else if let Some(project) = &this.project {
                    project.update(cx, OpenProject::check_disk);
                }
            }),
            _field_events,
            #[cfg(target_family = "wasm")]
            _page: Self::listen_to_page(window, cx),
        }
    }

    /// Puts `link` in the field and opens it (launch argument, Back).
    pub fn open_input(&mut self, link: String, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| field.set_text(link, cx));
        self.open(window, cx);
    }

    /// ⌘[ or the Back button: where the latest jump in the paper started, then the previous paper
    /// (from disk), or the start screen.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.paper().cloned()
            && view.update(cx, |view, cx| view.back_to_text(cx))
        {
            return;
        }
        self.leave(Next::Back, window, cx);
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let showing_paper = matches!(self.view, View::Paper { .. });
        match self.history.back(showing_paper) {
            Some(id) => self.open_input(id.to_string(), window, cx),
            None => {
                self.leave_paper(cx);
                self.view = View::Empty;
                self.field.update(cx, |field, cx| field.clear(window, cx));
                self.field_error = None;
                self.loading = None;
                self.figures = None;
                self.math = None;
                self.focus_field(window, cx);
                self.announce();
                cx.notify();
            }
        }
    }

    /// Space pages down, like Preview, unless a text field (link or note) is focused.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let typing = self.field.focus_handle(cx).is_focused(window)
            || matches!(&self.view, View::Paper { view, .. } if view.read(cx).is_typing(window, cx));
        if keystroke.key == "space" && !keystroke.modifiers.platform && !typing {
            let page = if keystroke.modifiers.shift { -1. } else { 1. };
            self.scroll(Scroll::Page(page), cx);
        }
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.field.read(cx).text().trim().to_string();
        if input.is_empty() {
            return;
        }
        // A link that can't be an arXiv ID is reported at the field; the typed text stays.
        if let Err(e) = arxiv::parse_id(&input) {
            self.field_error = Some(e.to_string().into());
            self.focus_field(window, cx);
            self.announce();
            return cx.notify();
        }
        self.field_error = None;
        cx.notify();
        self.leave(Next::Open(input), window, cx);
    }

    /// Opens the project for a link that [`open`](Self::open) has checked.
    fn show(&mut self, input: String, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_paper(cx);
        window.focus(&self.focus, cx);
        self.view = View::Loading(format!("Opening {input}…").into());
        self.announce();
        cx.notify();
        let (client, store) = (self.client.clone(), self.store.clone());
        let started = Instant::now();
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            // Fetch, parse and prepare the display items all off the UI thread.
            let net_store = store.clone();
            let net_client = client.clone();
            let result = tokio_bridge::spawn(async move {
                let (id, origin) = load::project_for(&net_client, &net_store, &input).await?;
                let (project, paper) = load::open_project(&net_store, &id).await?;
                let papers = net_store.project_papers(&id);
                let sections = contents::sections(&paper.doc);
                let cites = citations::resolve(&paper.doc);
                for href in &cites.unresolved {
                    eprintln!("link to {href} leads nowhere in {}", paper.meta.id);
                }
                let items = Arc::new(paper_view::prepare_with(&paper, &cites));
                // Figures already in the cache show at once; the rest download afterwards.
                let mut images = paper_view::Images::new();
                let mut missing = Vec::new();
                for src in paper_view::figure_srcs(&items) {
                    // A figure the cache can't read is simply fetched again.
                    match papers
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
                Ok::<_, load::LoadError>((
                    project, paper, origin, items, images, missing, sections, cites.list,
                ))
            })
            .await;
            this.update_in(cx, |this, window, cx| {
                this.view = match result {
                    Ok((project, paper, origin, items, images, missing, sections, links)) => {
                        eprintln!(
                            "opened {} ({origin:?}) in {:?}",
                            paper.meta.id,
                            started.elapsed()
                        );
                        this.history.opened(paper.meta.id.clone());
                        let items_for_math = items.clone();
                        let left = project.view.clone();
                        this.contents_open = left.contents_open;
                        this.panel_open = left.panel_open;
                        this.set_panel_height(px(left.panel_height), window);
                        let project_id = project.id.clone();
                        let project =
                            cx.new(|cx| OpenProject::new(project, this.store.clone(), cx));
                        let doc = project.read(cx).doc().clone();
                        let texts = paper_view::block_texts(&paper);
                        let view = cx.new(|cx| {
                            PaperView::new(items, images, cx)
                                .with_contents(sections, left.contents_open)
                                .with_texts(texts)
                                .with_links(links)
                                .with_doc(doc, cx)
                                .with_view(&left)
                        });
                        this.set_project(project, &view, window, cx);
                        // The paper takes the keyboard, so its keys (⌘/, ⇧⌘N, …) work before
                        // any click. In the browser the page's HTML owns focus.
                        if cfg!(not(target_family = "wasm")) {
                            window.focus(&view.focus_handle(cx), cx);
                        }
                        if perf::enabled() {
                            perf::after_open(view.clone(), started, window);
                        }
                        this.formula_list = Arc::new(paper_view::formulas(&items_for_math));
                        this.figures = Some(download_figures(
                            paper.meta.id,
                            project_id,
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
                this.render_math(window, cx);
                this.announce();
                cx.notify();
            })
            .ok();
        }));
    }

    fn set_project(
        &mut self,
        project: Entity<OpenProject>,
        view: &Entity<PaperView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._project_changed = Some([
            cx.observe_in(&project, window, |this, _, window, cx| {
                this.close_if_saved(window, cx);
                this.announce_save(cx);
                cx.notify();
            }),
            // Scrolling, zooming and the panels all notify.
            cx.observe(view, |this, _, cx| this.keep_view(cx)),
        ]);
        self.project = Some(project);
    }

    /// Tells the project how the paper looks now.
    fn keep_view(&self, cx: &mut Context<Self>) {
        if let (Some(project), Some(view)) = (&self.project, self.paper()) {
            let state = ViewState {
                panel_open: self.panel_open,
                panel_height: self.panel_height.into(),
                ..view.read(cx).view_state()
            };
            project.update(cx, |project, cx| project.set_view(state, cx));
        }
    }

    /// Saves now: ⌘S, or the window is no longer in front.
    fn save(&self, cx: &mut Context<Self>) {
        self.keep_view(cx);
        if let Some(project) = &self.project {
            project.update(cx, OpenProject::save_now);
        }
    }

    /// Whether the window can close now. If not, it closes once the project is saved.
    pub fn can_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.keep_view(cx);
        let project = self.project.as_ref();
        if project.is_none_or(|p| p.read(cx).closing(cx) == Closing::Ready) {
            return true;
        }
        self.leave(Next::CloseWindow, window, cx);
        false
    }

    /// Saves and closes the open project, and then does `next`.
    pub fn leave(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking {
            return; // The answer decides.
        }
        self.next = Some(next);
        self.save(cx);
        self.close_if_saved(window, cx);
    }

    /// Goes on with [`leave`](Self::leave) as soon as the project is saved, and asks the user if
    /// it can't be.
    fn close_if_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.next.is_none() || self.asking {
            return;
        }
        let project = self.project.as_ref();
        match project.map_or(Closing::Ready, |project| project.read(cx).closing(cx)) {
            Closing::Ready => self.go_on(window, cx),
            Closing::Wait => self.save(cx),
            Closing::Blocked => {
                let reason = project.map(|project| project.read(cx).error().to_string());
                self.ask(reason.unwrap_or_default(), window, cx);
            }
        }
    }

    /// Closes the project, saved or not, and does what was waiting for that.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(next) = self.next.take() else {
            return;
        };
        self.project = None;
        self._project_changed = None;
        self.announce_save(cx);
        match next {
            Next::Back => self.go_back(window, cx),
            Next::Open(input) => self.show(input, window, cx),
            Next::CloseWindow => window.remove_window(),
            Next::Quit => cx.quit(),
        }
    }

    /// The dialog about a project that can't be saved. `choose` gets the answer.
    fn ask(&mut self, reason: String, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = true;
        let status = self.project.as_ref().map(|p| p.read(cx).status(cx));
        let (message, reason, choices) = if status == Some(Status::Conflict) {
            (
                "This project was changed by another program",
                "Choose which version to keep.".to_string(),
                vec![
                    (Choice::KeepMine, "Keep mine"),
                    (Choice::LoadFromDisk, "Load from disk"),
                ],
            )
        } else {
            let close = match self.next {
                Some(Next::Quit) => "Quit without saving",
                _ => "Close without saving",
            };
            (
                "Your changes aren't saved",
                reason,
                vec![
                    (Choice::Retry, "Retry"),
                    (Choice::Export, "Export a copy…"),
                    (Choice::CloseWithoutSaving, close),
                ],
            )
        };
        #[cfg(target_family = "wasm")]
        {
            let _ = window;
            crate::web_shell::ask(message, &reason, &choices);
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let (choices, labels): (Vec<_>, Vec<_>) = choices.into_iter().unzip();
            let level = gpui::PromptLevel::Warning;
            let answer = window.prompt(level, message, Some(&reason), &labels, cx);
            cx.spawn_in(window, async move |this, cx| {
                let choice = answer.await.ok().and_then(|ix| choices.get(ix).copied());
                this.update_in(cx, |this, window, cx| {
                    this.asking = false;
                    match choice {
                        Some(choice) => this.choose(choice, window, cx),
                        None => this.next = None,
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Carries out a choice made in the bar or in the dialog.
    pub fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = false;
        let Some(project) = self.project.clone() else {
            return;
        };
        match choice {
            Choice::Retry => self.save(cx),
            Choice::Export => return self.export(project, window, cx),
            Choice::CloseWithoutSaving => return self.go_on(window, cx),
            Choice::KeepMine => project.update(cx, OpenProject::keep_mine),
            Choice::LoadFromDisk => project.update(cx, OpenProject::load_from_disk),
        }
        self.close_if_saved(window, cx);
    }

    /// Writes the user's work to a file of their choice, and then asks again.
    fn export(
        &mut self,
        project: Entity<OpenProject>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = project.read(cx);
        let name = format!("{}.json", project.name().replace(['/', ':'], "-"));
        let work = match store::work_to_json(project.doc().read(cx).work()) {
            Ok(work) => work,
            Err(e) => return self.ask(e.to_string(), window, cx),
        };
        #[cfg(target_family = "wasm")]
        {
            crate::web_shell::download(&name, &String::from_utf8_lossy(&work));
            self.exported("The copy is in your downloads.".into(), window, cx);
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.asking = true;
            let folder = std::env::home_dir().unwrap_or_default();
            let path = cx.prompt_for_new_path(&folder, Some(&name));
            cx.spawn_in(window, async move |this, cx| {
                let result = match path.await {
                    Ok(Ok(Some(path))) => {
                        let write = cx.background_spawn(async move { std::fs::write(path, work) });
                        match write.await {
                            Ok(()) => "The copy is saved.".into(),
                            Err(e) => format!("Couldn't save the copy: {e}"),
                        }
                    }
                    Ok(Err(e)) => format!("Couldn't save the copy: {e}"),
                    _ => "No copy was saved.".into(),
                };
                this.update_in(cx, |this, window, cx| this.exported(result, window, cx))
                    .ok();
            })
            .detach();
        }
    }

    /// Shows how the export went, unless the project could be saved in the meantime.
    fn exported(&mut self, result: String, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = false;
        let project = self.project.as_ref();
        if project.is_some_and(|p| p.read(cx).closing(cx) == Closing::Blocked) {
            self.ask(result, window, cx);
        } else {
            self.close_if_saved(window, cx);
        }
    }

    /// The paper on screen is about to go: a click on one of its citations must not open its
    /// source later. The paper can outlive the swap for a while (its figure and formula tasks hold
    /// it), so this says so now instead of waiting for it to be dropped.
    fn leave_paper(&self, cx: &mut Context<Self>) {
        if let Some(view) = self.paper() {
            view.update(cx, |view, cx| view.cites.text_moved(cx));
        }
    }

    /// Puts the keyboard in the link field. In the browser the page's own `<input>` is the field
    /// and its JS owns focus: focusing gpui's field there would move the browser's focus to
    /// gpui's hidden text area and away from the page's input.
    fn focus_field(&self, window: &mut Window, cx: &mut Context<Self>) {
        if cfg!(not(target_family = "wasm")) {
            window.focus(&self.field.focus_handle(cx), cx);
        }
    }

    /// In the browser the page's HTML bar shows the state, so tell it; natively the gpui top bar
    /// reads the same state when it renders.
    fn announce(&self) {
        #[cfg(target_family = "wasm")]
        {
            use crate::web_shell::{Status, status};
            match (&self.field_error, &self.view) {
                (Some(error), _) => status(Status::Error, error, ""),
                (None, View::Empty) => status(Status::Empty, "", ""),
                (None, View::Loading(message)) => status(Status::Loading, message, ""),
                (None, View::Error(message)) => status(Status::Error, message, ""),
                (None, View::Paper { title, .. }) => status(Status::Ready, "", title),
            }
        }
    }

    /// The same for the save status.
    fn announce_save(&self, _cx: &App) {
        #[cfg(target_family = "wasm")]
        crate::web_shell::save_status(match &self.project {
            Some(project) => project.read(_cx).status(_cx),
            None => Status::Idle,
        });
    }

    /// Carries out what the page's HTML bar asks for (browser build).
    #[cfg(target_family = "wasm")]
    fn listen_to_page(window: &Window, cx: &mut Context<Self>) -> Task<()> {
        use crate::web_shell::{Command, commands};
        let commands = commands();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(command) = commands.recv().await {
                let applied = this.update_in(cx, |this, window, cx| match command {
                    Command::Open(link) => this.open_input(link, window, cx),
                    Command::Back => this.back(&Back, window, cx),
                    Command::Save => this.save(cx),
                    Command::Choose(choice) => this.choose(choice, window, cx),
                });
                if applied.is_err() {
                    return; // The window is gone.
                }
            }
        })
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
            .children(self.save_status(theme, cx))
            // The empty state has its own, centered input: show only one.
            .when(!matches!(self.view, View::Empty), |bar| {
                bar.child(self.input_field(theme, px(360.), window, cx))
            })
    }

    /// `status.saving`, `status.success`, `status.error` or `status.conflict`, with its choices.
    fn save_status(&self, theme: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (text, color, choices): (_, _, &[(Choice, &str)]) =
            match self.project.as_ref()?.read(cx).status(cx) {
                Status::Idle => return None,
                Status::Edited => ("Edited", theme.muted, &[]),
                Status::Saving => ("Saving…", theme.muted, &[]),
                Status::Saved => ("Saved", theme.muted, &[]),
                Status::Failed => ("Not saved", theme.error, &[(Choice::Retry, "Retry")]),
                Status::Conflict => (
                    "Changed by another program",
                    theme.error,
                    &[
                        (Choice::KeepMine, "Keep mine"),
                        (Choice::LoadFromDisk, "Load from disk"),
                    ],
                ),
            };
        let buttons = choices.iter().map(|&(choice, label)| {
            div()
                .id(label)
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .text_color(theme.accent)
                .cursor_pointer()
                .hover(|style| style.bg(theme.divider))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| this.choose(choice, window, cx)))
                .child(label)
        });
        let status = div().flex_none().flex().items_center().gap_1().text_sm();
        let text = div().text_color(color).child(text);
        Some(status.child(text).children(buttons))
    }

    /// The link field (`field.focus`: accent ring while focused). The Open paper button appears
    /// once there's something to open.
    fn input_field(
        &self,
        theme: Theme,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = self.field.focus_handle(cx).is_focused(window);
        let has_text = !self.field.read(cx).text().trim().is_empty();
        let border = match (&self.field_error, focused) {
            (Some(_), _) => theme.error,
            (None, true) => theme.accent,
            (None, false) => theme.divider,
        };
        div()
            .id("link-input")
            // Don't start a window drag from the top bar when clicking into the field.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
            .text_color(theme.text)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(self.field.clone()),
            )
            .when(has_text, |row| {
                row.child(
                    div()
                        .id("open-paper")
                        .flex_none()
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .text_xs()
                        .text_color(theme.accent)
                        .bg(theme.surface)
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.divider))
                        .on_click(cx.listener(|this, _, window, cx| this.open(window, cx)))
                        .child("Open paper"),
                )
            })
    }

    fn body(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        // In the browser the page shows the empty, loading and error states; the canvas holds
        // only the paper.
        if cfg!(target_family = "wasm") && !matches!(self.view, View::Paper { .. }) {
            return div().flex_1();
        }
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
                        .child("Paste or type a link, then press Return"),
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

/// Renders each formula (or loads it from the cache) after the paper is on screen, so opening
/// stays fast; each replaces its LaTeX text as soon as it's ready.
fn render_formulas(
    wanted: Arc<Vec<paper_view::FormulaRef>>,
    color: u32,
    zoom: f32,
    view: Entity<PaperView>,
    store: Arc<Store>,
    window: &Window,
    cx: &mut Context<Reader>,
) -> Task<()> {
    cx.spawn_in(window, async move |_, cx| {
        let (started, total) = (Instant::now(), wanted.len());
        let mut rendered_count = 0;
        for formula in wanted.iter() {
            let size = formula.size * zoom;
            let style = math::Style {
                display: formula.display,
                size,
                color,
            };
            let (store, source) = (store.clone(), formula.latex.clone());
            let rendered =
                tokio_bridge::spawn(async move { formulas::render(&store, &source, &style).await })
                    .await;
            if let Some(r) = rendered {
                let picture = paper_view::Formula {
                    image: Arc::new(gpui::Image::from_bytes(
                        gpui::ImageFormat::Svg,
                        r.svg.into_bytes(),
                    )),
                    width: r.width,
                    height: r.height,
                    baseline: r.baseline,
                    size,
                };
                let key = formula.key();
                view.update(cx, |view, cx| view.formula_ready(key, picture, cx));
                rendered_count += 1;
            }
        }
        eprintln!(
            "rendered {rendered_count} of {total} formulas in {:?}",
            started.elapsed()
        );
    })
}

/// Gets each figure the project doesn't have and shows it: from the shared copy of the paper, or
/// else downloaded once (the client's rate limit spaces them) and kept in both. A failed figure
/// keeps its placeholder. Then updates the project's size.
#[allow(clippy::too_many_arguments)]
fn download_figures(
    id: ArxivId,
    project: String,
    missing: Vec<String>,
    view: Entity<PaperView>,
    client: Arc<Client>,
    store: Arc<Store>,
    window: &Window,
    cx: &mut Context<Reader>,
) -> Task<()> {
    cx.spawn_in(window, async move |_, cx| {
        let papers = store.project_papers(&project);
        for src in missing {
            let (client, id, key) = (client.clone(), id.clone(), src.clone());
            let (store, papers) = (store.clone(), papers.clone());
            let fetched = tokio_bridge::spawn(async move {
                let shared = store.read_figure(&id, &key).await.ok().flatten();
                let bytes = match shared {
                    Some(bytes) => bytes,
                    None => {
                        let bytes = client.fetch_bytes(&key).await?;
                        // Still show a figure that couldn't be kept; it's fetched again next time.
                        if let Err(e) = store.write_figure(&id, &key, &bytes).await {
                            eprintln!("figure not cached: {e}");
                        }
                        bytes
                    }
                };
                if let Err(e) = papers.write_figure(&id, &key, &bytes).await {
                    eprintln!("figure not kept in the project: {e}");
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
        let size = tokio_bridge::spawn(async move { store.refresh_size(&project).await });
        if let Err(e) = size.await {
            eprintln!("the project's size wasn't updated: {e}");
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

    fn toggle_contents(&mut self, cx: &mut Context<Self>) {
        self.contents_open = !self.contents_open;
        let open = self.contents_open;
        if let Some(view) = self.paper() {
            view.update(cx, |view, cx| view.show_contents(open, cx));
        }
    }

    fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        if let Some(view) = self.paper() {
            view.update(cx, |view, cx| view.scroll(scroll, cx));
        }
    }

    fn zoom(&mut self, step: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.paper() {
            view.update(cx, |view, cx| view.zoom(step, cx));
            // Rendered again at the new size, so formulas stay sharp.
            self.render_math(window, cx);
        }
    }

    /// (Re)renders the open paper's formulas for the current zoom and text colour, replacing a
    /// render already under way. Cached per size and colour, so going back is instant.
    fn render_math(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.paper().cloned() else {
            self.math = None;
            return;
        };
        let color = Theme::for_window(window).text_rgb();
        let zoom = view.read(cx).zoom_level();
        let formulas = self.formula_list.clone();
        let store = self.store.clone();
        self.math = Some(render_formulas(
            formulas, color, zoom, view, store, window, cx,
        ));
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
        let height = window.viewport_size().height - event.position.y;
        self.set_panel_height(height, window);
        cx.notify();
    }

    fn set_panel_height(&mut self, height: Pixels, window: &Window) {
        let max = (window.viewport_size().height * 0.8).max(px(PANEL_MIN_HEIGHT));
        self.panel_height = height.clamp(px(PANEL_MIN_HEIGHT), max);
    }
}

impl Focusable for Reader {
    /// The link field: the first thing to use in an empty window.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        div()
            .key_context("Reader")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(|this, _: &TogglePanel, _, cx| {
                this.panel_open = !this.panel_open;
                this.keep_view(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Save, _, cx| this.save(cx)))
            .on_action(cx.listener(|this, _: &ToggleContents, _, cx| this.toggle_contents(cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, window, cx| this.zoom(Some(0.1), window, cx)))
            .on_action(
                cx.listener(|this, _: &ZoomOut, window, cx| this.zoom(Some(-0.1), window, cx)),
            )
            .on_action(cx.listener(|this, _: &ZoomReset, window, cx| this.zoom(None, window, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.scroll(Scroll::Line(1.), cx)))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.scroll(Scroll::Line(-1.), cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.scroll(Scroll::Page(1.), cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.scroll(Scroll::Page(-1.), cx)))
            .on_action(cx.listener(|this, _: &Top, _, cx| this.scroll(Scroll::Top, cx)))
            .on_action(cx.listener(|this, _: &Bottom, _, cx| this.scroll(Scroll::Bottom, cx)))
            .on_mouse_move(cx.listener(Self::resize_panel))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if std::mem::take(&mut this.resizing_panel) {
                        this.keep_view(cx);
                    }
                }),
            )
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            // In the browser the page's HTML bar stands in for the gpui top bar.
            .when(cfg!(not(target_family = "wasm")), |root| {
                root.child(self.top_bar(theme, window, cx))
            })
            .child(match self.mode {
                // Canvas mode will zoom out to the whiteboard; until then it shows the paper.
                Mode::Focus | Mode::Canvas => self.body(theme, window, cx),
            })
            .when(self.panel_open, |root| {
                root.child(self.bottom_panel(theme, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ClipboardItem, TestAppContext};

    #[gpui::test]
    fn pasting_fills_the_field_without_opening(cx: &mut TestAppContext) {
        cx.update(crate::text_field::bind_keys);
        let store = Arc::new(Store::at(std::env::temp_dir().join("arxiv-reader-test")));
        let client = Arc::new(Client::new().unwrap());
        let (reader, cx) = cx.add_window_view(|window, cx| Reader::new(client, store, window, cx));
        cx.update(|window, cx| window.focus(&reader.focus_handle(cx), cx));
        cx.run_until_parked();

        cx.write_to_clipboard(ClipboardItem::new_string(
            "https://arxiv.org/abs/2402.08954".into(),
        ));
        cx.simulate_keystrokes("cmd-v");
        cx.update(|_, cx| {
            let reader = reader.read(cx);
            assert_eq!(
                reader.field.read(cx).text(),
                "https://arxiv.org/abs/2402.08954"
            );
            assert!(
                matches!(reader.view, View::Empty),
                "paste must not open the paper"
            );
        });

        // Return opens; a link that can't be an arXiv ID is reported at the field instead.
        cx.simulate_keystrokes("cmd-a backspace");
        cx.simulate_input("not a link");
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            let reader = reader.read(cx);
            assert!(reader.field_error.is_some());
            assert!(matches!(reader.view, View::Empty));
            assert_eq!(
                reader.field.read(cx).text(),
                "not a link",
                "the typed text stays"
            );
        });
    }

    /// A reader showing the test paper with a link behind each citation, and a click on its
    /// first citation that is waiting to open it.
    fn waiting_to_open(
        cx: &mut TestAppContext,
        store: Arc<Store>,
    ) -> (
        Entity<Reader>,
        Entity<PaperView>,
        &mut gpui::VisualTestContext,
    ) {
        use crate::citations::{self, tests as flow};
        let client = Arc::new(Client::new().unwrap());
        let (reader, cx) = cx.add_window_view(|window, cx| Reader::new(client, store, window, cx));
        let paper = flow::linked();
        let cites = citations::resolve(&paper.doc);
        let items = Arc::new(paper_view::prepare_with(&paper, &cites));
        let view = reader.update(cx, |reader, cx| {
            let view = cx.new(|cx| {
                PaperView::new(items, paper_view::Images::new(), cx)
                    .with_texts(paper_view::block_texts(&paper))
                    .with_links(cites.list)
            });
            reader.view = View::Paper {
                title: "A paper".into(),
                view: view.clone(),
            };
            cx.notify();
            view
        });
        cx.run_until_parked();
        let start = citations::tests::line_start(cx, "text-0-0");
        let on = citations::tests::rest_on(cx, &view, start, 0);
        flow::click(cx, on);
        citations::tests::wait(cx, 100);
        (reader, view, cx)
    }

    #[gpui::test]
    fn opening_another_paper_cancels_a_waiting_open(cx: &mut TestAppContext) {
        use crate::tokio_bridge::block_on;
        // 2402.99999v1 is saved, so opening it reads the file and never asks arXiv.
        let dir = std::env::temp_dir().join(format!("arxiv-app-{}-reader", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Store::at(&dir));
        let paper = store::Paper {
            meta: arxiv::Metadata {
                id: arxiv::parse_id("2402.99999v1").unwrap(),
                title: "Saved".into(),
                authors: vec![],
                abstract_text: String::new(),
                categories: vec![],
                published: String::new(),
                updated: String::new(),
            },
            doc: document::Document::default(),
        };
        block_on(store.write(&paper)).unwrap();
        assert!(block_on(store.has(&paper.meta.id)));
        // The read runs on the network thread, which the test scheduler must be told about.
        cx.executor().allow_parking();
        let (reader, view, cx) = waiting_to_open(cx, store);
        cx.update(|window, cx| {
            reader.update(cx, |reader, cx| {
                reader.open_input("2402.99999v1".into(), window, cx)
            })
        });
        assert!(citations::tests::opens(cx).is_empty());
        drop(view);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn the_back_key_returns_to_the_text_and_then_leaves_the_paper(cx: &mut TestAppContext) {
        cx.update(|cx| cx.bind_keys([gpui::KeyBinding::new("cmd-[", Back, None)]));
        let store = Arc::new(Store::at(std::env::temp_dir().join("arxiv-reader-test")));
        let (reader, view, cx) = waiting_to_open(cx, store);
        view.update(cx, |v, cx| v.scroll(Scroll::Line(1.), cx));
        cx.run_until_parked();
        let top = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |v, _| v.list.logical_scroll_top())
        };
        let start = top(cx);
        for item in [40, 60] {
            view.update(cx, |v, cx| v.jump(item, cx));
            cx.run_until_parked();
        }
        cx.simulate_keystrokes("cmd-[");
        assert_ne!(top(cx), start, "the second jump started elsewhere");
        cx.simulate_keystrokes("cmd-[");
        assert_eq!(top(cx), start);
        // Nothing to return to: there's no earlier paper, so Back leads to the start screen.
        assert!(reader.read_with(cx, |r, _| r.paper().is_some()));
        cx.simulate_keystrokes("cmd-[");
        assert!(reader.read_with(cx, |r, _| matches!(r.view, View::Empty)));
    }

    /// A reader with a new project open, which has one unsaved edit.
    fn with_edited_project<'a>(
        name: &str,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<Reader>,
        Arc<Store>,
        String,
        &'a mut gpui::VisualTestContext,
    ) {
        let (store, project) = crate::saving::tests::new_project(name);
        let (id, client) = (project.id.clone(), Arc::new(Client::new().unwrap()));
        let (reader, cx) =
            cx.add_window_view(|window, cx| Reader::new(client, store.clone(), window, cx));
        let project = cx.new(|cx| OpenProject::new(project, store.clone(), cx));
        cx.update(|window, cx| {
            reader.update(cx, |reader, cx| {
                let view =
                    cx.new(|cx| PaperView::new(Arc::default(), paper_view::Images::new(), cx));
                reader.set_project(project.clone(), &view, window, cx);
            })
        });
        crate::saving::tests::edit(&project, cx);
        (reader, store, id, cx)
    }

    fn marks_on_disk(store: &Store, id: &str) -> usize {
        let (work, _) = crate::tokio_bridge::block_on(store.read_work(id)).unwrap();
        work.annotations.len()
    }

    #[gpui::test]
    fn a_failing_save_holds_back_closing_the_window(cx: &mut TestAppContext) {
        let (reader, store, id, cx) = with_edited_project("closing", cx);
        let blocked = crate::saving::tests::block_saves(&store, &id);
        let close = cx.update(|window, cx| reader.update(cx, |r, cx| r.can_close(window, cx)));
        assert!(!close);
        cx.run_until_parked();
        // Trying again fails too, and the question comes back.
        cx.simulate_prompt_answer("Retry");
        cx.run_until_parked();
        let (message, _) = cx.pending_prompt().expect("there's a dialog");
        assert_eq!(message, "Your changes aren't saved");
        assert_eq!((marks_on_disk(&store, &id), cx.windows().len()), (0, 1));

        std::fs::remove_dir(blocked).unwrap();
        cx.simulate_prompt_answer("Retry");
        cx.run_until_parked();
        assert_eq!((marks_on_disk(&store, &id), cx.windows().len()), (1, 0));
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn back_can_close_a_project_without_saving(cx: &mut TestAppContext) {
        let (reader, store, id, cx) = with_edited_project("discard", cx);
        crate::saving::tests::block_saves(&store, &id);
        cx.update(|window, cx| reader.update(cx, |r, cx| r.back(&Back, window, cx)));
        cx.run_until_parked();
        assert!(reader.read_with(cx, |r, _| r.project.is_some()));
        cx.simulate_prompt_answer("Close without saving");
        cx.run_until_parked();
        assert!(reader.read_with(cx, |r, _| r.project.is_none()));
        assert_eq!(marks_on_disk(&store, &id), 0);
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn leaving_the_window_saves_at_once(cx: &mut TestAppContext) {
        let (_reader, store, id, cx) = with_edited_project("blur", cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(marks_on_disk(&store, &id), 0);
        cx.deactivate_window();
        assert_eq!(marks_on_disk(&store, &id), 1);
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn the_key_and_the_button_toggle_the_contents(cx: &mut TestAppContext) {
        cx.update(|cx| cx.bind_keys([gpui::KeyBinding::new("cmd-\\", ToggleContents, None)]));
        let store = Arc::new(Store::at(std::env::temp_dir().join("arxiv-reader-test")));
        let client = Arc::new(Client::new().unwrap());
        let (reader, cx) = cx.add_window_view(|window, cx| Reader::new(client, store, window, cx));
        cx.update(|window, cx| {
            reader.update(cx, |reader, cx| {
                let paper = crate::contents::tests::paper(2);
                let items = Arc::new(paper_view::prepare(&paper));
                let sections = contents::sections(&paper.doc);
                let open = reader.contents_open;
                let view = cx.new(|cx| {
                    PaperView::new(items, paper_view::Images::new(), cx)
                        .with_contents(sections, open)
                });
                reader.view = View::Paper {
                    title: "A paper".into(),
                    view,
                };
                window.focus(&reader.focus, cx);
            })
        });
        cx.run_until_parked();
        let shown =
            |cx: &mut gpui::VisualTestContext| cx.debug_bounds("contents-entry-0").is_some();
        assert!(shown(cx), "the contents start open");

        cx.simulate_keystrokes("cmd-\\");
        cx.run_until_parked();
        assert!(!shown(cx));

        let button = cx
            .debug_bounds("toggle-contents")
            .expect("a button shows them");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(shown(cx));
        assert!(reader.read_with(cx, |reader, _| reader.contents_open));
    }
}
