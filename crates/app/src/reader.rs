//! The window's root view: the navbar, and Home or the open project below it.

use std::{sync::Arc, time::Duration};

use web_time::Instant;

use arxiv::{ArxivId, Client};
use gpui::{
    App, ClickEvent, Context, DragMoveEvent, Entity, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, Pixels, Role, SharedString, Subscription, Task, Window, actions, div, prelude::*,
    px, relative,
};
use project::{
    Mode, ViewState,
    viewport::{self, Zoom},
};
use store::Store;

use crate::{
    ask::AskEvent,
    citations, contents, formulas,
    home::{self, Home},
    load,
    paper_view::{self, PaperView, Scroll, ToggleMode},
    perf,
    saving::{Closing, OpenProject, Reloaded, Status},
    system,
    terminal::Terminal,
    theme::Theme,
    tokio_bridge,
};

actions!(
    reader,
    [
        Back,
        NewProject,
        Save,
        TogglePanel,
        TallerPanel,
        ShorterPanel,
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

/// How long the zoom has to stay the same before the formulas are rendered again.
const ZOOM_PAUSE: Duration = Duration::from_millis(100);

const PANEL_MIN_HEIGHT: Pixels = px(120.);
/// Parts of the window's height.
const PANEL_MAX_HEIGHT: f32 = 0.85;
const PANEL_DEFAULT_HEIGHT: f32 = 0.3;
/// How much ⌃↑ and ⌃↓ change the panel's height.
const PANEL_STEP: Pixels = px(40.);

/// What the user drags to resize the panel.
struct PanelEdge;

enum View {
    Home,
    Loading(SharedString),
    Paper {
        title: SharedString,
        view: Entity<PaperView>,
    },
    Error(SharedString),
}

/// What to open.
pub enum Target {
    /// The project for an arXiv link or ID, or a new one.
    Link(String),
    /// A project's id.
    Project(String),
}

/// What happens once the open project can close.
pub enum Next {
    Home,
    Open(Target),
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
    home: Entity<Home>,
    _open: Subscription,
    view: View,
    /// The project behind the paper on screen.
    project: Option<Entity<OpenProject>>,
    _project_changed: Option<[Subscription; 4]>,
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
    /// The zoom level of the open paper and the navbar.
    zoom: f32,
    /// The zoom level of its formulas. `None` while they aren't drawn.
    formula_zoom: Option<f32>,
    /// The mode of the open paper and the navbar.
    mode: Mode,
    /// The bottom panel's content, for the open project.
    terminal: Option<Entity<Terminal>>,
    /// The space below the paper, set when the panel opens; `None` while it's closed. Resizing
    /// the panel doesn't change it, so the paper stays as it is.
    reserved: Option<Pixels>,
    /// The height the user chose for the panel.
    panel_height: Option<Pixels>,
    /// The contents panel.
    contents_open: bool,
    _appearance: Subscription,
    _activation: Subscription,
    /// The page's requests (browser build).
    #[cfg(target_family = "wasm")]
    _page: (Task<()>, [Subscription; 2]),
}

impl Reader {
    pub fn new(
        client: Arc<Client>,
        store: Arc<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let home = cx.new(|cx| Home::new(client.clone(), store.clone(), window, cx));
        let _open = cx.subscribe_in(&home, window, |this, _, home::Open(id), window, cx| {
            this.leave(Next::Open(Target::Project(id.clone())), window, cx);
        });
        Self {
            focus: cx.focus_handle(),
            home: home.clone(),
            _open,
            view: View::Home,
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
            zoom: 1.,
            formula_zoom: None,
            mode: Mode::Focus,
            terminal: None,
            reserved: None,
            panel_height: None,
            contents_open: true,
            // Light/dark follows the system, live.
            _appearance: cx.observe_window_appearance(window, |this, window, cx| {
                // Formulas are pictures in the text colour, so they're drawn again.
                this.render_math(Duration::ZERO, window, cx);
                cx.notify();
            }),
            _activation: cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.save(cx);
                } else if let Some(project) = &this.project {
                    project.update(cx, OpenProject::check_disk);
                }
            }),
            #[cfg(target_family = "wasm")]
            _page: (
                Self::listen_to_page(window, cx),
                [
                    cx.observe_self(|this, cx| this.tell_page(cx)),
                    cx.observe(&home, |this, _, cx| this.tell_page(cx)),
                ],
            ),
        }
    }

    /// ⌘[: where the latest jump in the paper started, then Home.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.paper().cloned()
            && view.update(cx, |view, cx| view.back_to_text(cx))
        {
            return;
        }
        if !matches!(self.view, View::Home) {
            self.leave(Next::Home, window, cx);
        }
    }

    fn show_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_paper(cx);
        self.view = View::Home;
        self.loading = None;
        self.figures = None;
        self.math = None;
        self.home.update(cx, |home, cx| home.show(window, cx));
        cx.notify();
    }

    /// ⌘N
    fn new_project(&mut self, _: &NewProject, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.view, View::Home) {
            let new = home::Command::Open(home::NEW.into());
            self.home.update(cx, |home, cx| home.run(new, window, cx));
        }
    }

    /// Space pages down, like Preview, unless a note is being written.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let paper = self.paper();
        let typing = paper.is_some_and(|paper| paper.read(cx).is_typing(window, cx));
        if keystroke.key == "space" && !keystroke.modifiers.platform && !typing {
            let page = if keystroke.modifiers.shift { -1. } else { 1. };
            self.scroll(Scroll::Page(page), cx);
        }
    }

    fn show(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_paper(cx);
        window.focus(&self.focus, cx);
        self.view = View::Loading("Opening paper…".into());
        cx.notify();
        let (client, store) = (self.client.clone(), self.store.clone());
        let started = Instant::now();
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            // Fetch, parse and prepare the display items all off the UI thread.
            let net_store = store.clone();
            let net_client = client.clone();
            let result = tokio_bridge::spawn(async move {
                let (id, origin) = match target {
                    Target::Link(link) => load::project_for(&net_client, &net_store, &link).await?,
                    Target::Project(id) => (id, load::Origin::Saved),
                };
                let (project, paper) = load::open_project(&net_store, &id).await?;
                let papers = net_store.project_papers(&id);
                let sections = contents::sections(&paper.doc);
                let cites = citations::resolve(&paper.doc);
                for href in &cites.unresolved {
                    // Escaped, because the paper's HTML can put anything in it.
                    let id = &paper.meta.id;
                    crate::log_error(&format!("link to {href:?} leads nowhere in {id}"));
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
                        let items_for_math = items.clone();
                        let left = project.view.clone();
                        this.contents_open = left.contents_open;
                        this.panel_height = left.panel_height.map(px);
                        let project_id = project.id.clone();
                        let images_in = (this.store.clone(), project_id.clone());
                        let (store_too, id) = (this.store.clone(), project.id.clone());
                        let resume = project.info.claude_started;
                        let texts = Arc::new(paper_view::block_texts(&paper));
                        this.terminal = Some(cx.new(|cx| {
                            Terminal::new(store_too, id, resume, cx).with_texts(texts.clone())
                        }));
                        let project = cx.new(|cx| {
                            OpenProject::new(project, this.store.clone(), cx)
                                .with_texts(texts.clone())
                        });
                        let doc = project.read(cx).doc().clone();
                        #[cfg(not(target_family = "wasm"))]
                        let asker = crate::claude::Asker {
                            folders: crate::claude::search_path(),
                            project: this.store.project_folder(&project_id),
                            paper: store::paper_key(&paper.meta.id),
                        };
                        let view = cx.new(|cx| {
                            let view = PaperView::new(items, images, cx)
                                .with_contents(sections, left.contents_open)
                                .with_texts(texts.to_vec())
                                .with_links(links)
                                .with_doc(doc, cx)
                                .with_images(images_in.0, images_in.1)
                                .with_view(&left);
                            #[cfg(not(target_family = "wasm"))]
                            let view = view.with_asker(asker);
                            view
                        });
                        this.set_project(project, &view, window, cx);
                        // The paper takes the keyboard, so its keys (⌘/, ⇧⌘N, …) work before
                        // any click. In the browser the page puts its own focus there too.
                        window.focus(&view.focus_handle(cx), cx);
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
                this.render_math(Duration::ZERO, window, cx);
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
                this.hold_quits(cx);
                cx.notify();
            }),
            cx.subscribe_in(&project, window, |this, _, _: &Reloaded, window, cx| {
                if let Some(view) = this.paper() {
                    view.update(cx, |view, cx| view.reloaded(window, cx));
                }
            }),
            // Scrolling, zooming and the panels all notify.
            cx.observe_in(view, window, |this, view, window, cx| {
                this.keep_view(cx);
                let mode = view.read(cx).mode();
                if std::mem::replace(&mut this.mode, mode) != mode {
                    cx.notify();
                }
                let zoom = view.read(cx).zoom_level();
                if this.zoom != zoom {
                    this.zoom = zoom;
                    cx.notify();
                }
                let zoom = view.read(cx).formula_zoom();
                if this.formula_zoom != zoom {
                    this.formula_zoom = zoom;
                    // Rendered again at the new size, so formulas stay sharp.
                    this.render_math(ZOOM_PAUSE, window, cx);
                }
            }),
            cx.subscribe_in(view, window, |this, _, event, window, cx| match event {
                AskEvent::Save => this.save(cx),
                AskEvent::Terminal(question) => this.open_panel(question.clone(), window, cx),
            }),
        ]);
        self.zoom = view.read(cx).zoom_level();
        self.formula_zoom = view.read(cx).formula_zoom();
        self.mode = view.read(cx).mode();
        self.project = Some(project);
    }

    /// Tells the project how the paper looks now.
    fn keep_view(&self, cx: &mut Context<Self>) {
        if let (Some(project), Some(view)) = (&self.project, self.paper()) {
            let state = ViewState {
                panel_open: self.reserved.is_some(),
                panel_height: self.panel_height.map(f32::from),
                ..view.read(cx).view_state()
            };
            project.update(cx, |project, cx| project.set_view(state, cx));
            self.hold_quits(cx);
        }
    }

    /// Makes quits from outside the app wait while something isn't saved.
    fn hold_quits(&self, cx: &App) {
        let project = self.project.as_ref();
        let ready = project.is_none_or(|p| p.read(cx).closing(cx) == Closing::Ready);
        system::set_unsaved(!ready);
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
            self.stop_claude(cx);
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
        self.stop_claude(cx);
        if let Some(paper) = self.paper() {
            paper.update(cx, |paper, cx| paper.free_images(window, cx));
        }
        self.hold_quits(cx);
        match next {
            Next::Home => self.show_home(window, cx),
            Next::Open(target) => self.show(target, window, cx),
            Next::CloseWindow => window.remove_window(),
            Next::Quit => system::quit(cx),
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
            if matches!(self.next, Some(Next::Quit)) {
                // The Dock or a logout can quit the app while it's behind other windows.
                cx.activate(true);
            }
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

    /// Shows the page what changed (browser build). On the Mac, rendering does that.
    #[cfg(target_family = "wasm")]
    fn tell_page(&self, cx: &App) {
        use crate::web_shell::{show, show_home};
        let (view, message, title) = match &self.view {
            View::Home => ("home", "", ""),
            View::Loading(message) => ("loading", message.as_str(), ""),
            View::Error(message) => ("error", message.as_str(), ""),
            View::Paper { title, .. } => ("paper", "", title.as_str()),
        };
        let zoom = self
            .paper()
            .map(|view| zoom_text(view.read(cx).zoom_level()));
        let project = self.project.as_ref();
        let status = project.map_or(Status::Idle, |project| project.read(cx).status(cx));
        let status = format!("{status:?}");
        let mode = (self.paper()).map(|view| format!("{:?}", view.read(cx).mode()));
        let bar = [
            view,
            message,
            title,
            zoom.as_deref().unwrap_or_default(),
            &status,
            mode.as_deref().unwrap_or_default(),
        ];
        show("bar", bar.map(str::to_string).into());
        show_home(self.home.read(cx), cx);
    }

    /// Carries out what the user does on the page (browser build).
    #[cfg(target_family = "wasm")]
    fn listen_to_page(window: &Window, cx: &mut Context<Self>) -> Task<()> {
        use crate::{
            canvas_images::Source,
            web_shell::{self, Action},
        };
        let actions = web_shell::actions();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(action) = actions.recv().await {
                let applied = this.update_in(cx, |this, window, cx| match action {
                    Action::Home => this.leave(Next::Home, window, cx),
                    Action::Save => this.save(cx),
                    Action::Panel => this.toggle_panel(window, cx),
                    Action::Answer(choice) => this.choose(choice, window, cx),
                    Action::Zoom(zoom) => this.zoom(zoom, cx),
                    Action::Mode(mode) => this.set_mode(mode, window, cx),
                    // Like the Mac's, so it only zooms over the paper. Its listeners run later,
                    // when this reader isn't being updated.
                    Action::Pinch(position, delta) => window.defer(cx, move |window, cx| {
                        let pinch = gpui::PinchEvent {
                            position,
                            delta,
                            ..Default::default()
                        };
                        window.dispatch_event(gpui::PlatformInput::Pinch(pinch), cx);
                    }),
                    Action::Image(bytes, at) => {
                        if let Some(view) = this.paper().filter(|_| this.mode == Mode::Canvas) {
                            let images = vec![Source::Bytes(bytes)];
                            view.update(cx, |view, cx| view.add_images(images, at, cx).detach());
                        }
                    }
                    Action::OnHome(command) => {
                        (this.home).update(cx, |home, cx| home.run(command, window, cx));
                    }
                    Action::Type(field, text) => {
                        (this.home).update(cx, |home, cx| web_shell::typed(home, &field, text, cx))
                    }
                    Action::Blur => this
                        .home
                        .update(cx, |home, cx| web_shell::blurred(home, cx)),
                });
                if applied.is_err() {
                    return; // The window is gone.
                }
            }
        })
    }

    /// Home: the app's name. A project: "Home", the paper's title and whether it's edited, and
    /// the zoom and save status.
    fn navbar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let title: SharedString = match &self.view {
            View::Paper { title, .. } => title.clone(),
            _ => "aRxiv".into(),
        };
        let status = self.project.as_ref().map(|p| p.read(cx).status(cx));
        let zoom = self.paper().map(|view| {
            let zoom = zoom_text(view.read(cx).zoom_level());
            bar_item("Reset zoom", theme)
                .aria_label(format!("{zoom}, reset zoom"))
                .on_click(cx.listener(|this, _, _, cx| this.zoom(Zoom::Reset, cx)))
                .child(zoom)
        });
        let home = (!matches!(self.view, View::Home)).then(|| {
            bar_button("Home", theme).on_click(cx.listener(|this, _, window, cx| {
                this.leave(Next::Home, window, cx);
            }))
        });
        let modes = self.paper().map(|view| {
            let current = view.read(cx).mode();
            let modes = [("Focus", Mode::Focus), ("Canvas", Mode::Canvas)];
            let modes = modes.map(|(label, mode)| {
                // `tab.selected`
                bar_button(label, theme)
                    .aria_selected(mode == current)
                    .when(mode == current, |button| {
                        button
                            .bg(theme.accent.opacity(0.15))
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_mode(mode, window, cx);
                    }))
            });
            let modes = div().id("mode").flex().flex_none().children(modes);
            let modes = modes.rounded_sm().border_1().border_color(theme.divider);
            modes.role(Role::Group).aria_label("Mode")
        });
        // A panel at the bottom of a window.
        let picture = div()
            .w(px(16.))
            .h(px(13.))
            .flex()
            .flex_col()
            .justify_end()
            .rounded_xs()
            .border_1()
            .border_color(theme.accent)
            .child(div().h(px(4.)).bg(theme.accent));
        let panel = (self.terminal.is_some()).then(|| {
            bar_item("Toggle panel", theme)
                .child(picture)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_panel(window, cx)))
        });
        let muted = || div().flex_none().text_color(theme.muted);
        let side = || div().flex_1().flex().items_center().gap_2();
        let middle = div()
            .min_w_0()
            .flex()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(title),
            )
            .when(status == Some(Status::Edited), |middle| {
                middle.child(muted().child("Edited"))
            });
        div()
            .h(px(38.))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            // Room for the traffic lights, and the same on the right to keep the title centred.
            .px(px(80.))
            .text_sm()
            .border_b_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            // The title bar is transparent, so this bar is what the user drags the window by. The
            // keyboard stays where it is.
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.prevent_default();
                window.start_window_move();
            })
            .child(side().children(home).children(modes))
            .child(middle)
            .child(
                side()
                    .justify_end()
                    .children(status.and_then(|status| self.save_status(status, theme, cx)))
                    .children(zoom)
                    .children(panel),
            )
    }

    /// `status.saving`, `status.success`, `status.error` or `status.conflict`, with its choices.
    fn save_status(
        &self,
        status: Status,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (text, color, choices): (_, _, &[(Choice, &str)]) = match status {
            // "Edited" is next to the title.
            Status::Idle | Status::Edited => return None,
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
            bar_button(label, theme)
                .on_click(cx.listener(move |this, _, window, cx| this.choose(choice, window, cx)))
        });
        let status = div().flex_none().flex().items_center().gap_1();
        let text = div()
            .id("save-status")
            .role(Role::Status)
            .aria_label(text)
            .text_color(color)
            .child(text);
        Some(status.child(text).children(buttons))
    }

    fn body(&self, theme: Theme) -> impl IntoElement {
        // In the browser the page shows everything but the paper.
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
            View::Home => div().flex_1().min_h_0().child(self.home.clone()),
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

fn bar_button(label: &'static str, theme: Theme) -> gpui::Stateful<gpui::Div> {
    bar_item(label, theme).child(label)
}

/// A button without its content.
fn bar_item(label: &'static str, theme: Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(label)
        .debug_selector(|| label.into())
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .px_2()
        .py(px(2.))
        .rounded_sm()
        .text_color(theme.accent)
        .cursor_pointer()
        .hover(|style| style.bg(theme.divider))
        // A click here doesn't drag the window.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn zoom_text(zoom: f32) -> String {
    format!("{:.0}%", zoom * 100.)
}

/// Renders each formula (or loads it from the cache) after the paper is on screen, so opening
/// stays fast; each replaces its LaTeX text, or its old picture, as soon as it's ready.
#[allow(clippy::too_many_arguments)]
fn render_formulas(
    pause: Duration,
    wanted: Arc<Vec<paper_view::FormulaRef>>,
    color: u32,
    zoom: f32,
    view: Entity<PaperView>,
    store: Arc<Store>,
    window: &Window,
    cx: &mut Context<Reader>,
) -> Task<()> {
    // Only the zoom keys' levels are likely to be used again.
    let keep = viewport::STEPS.contains(&zoom);
    cx.spawn_in(window, async move |_, cx| {
        cx.background_executor().timer(pause).await;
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
            let rendered = tokio_bridge::spawn(async move {
                formulas::render(&store, &source, &style, keep).await
            })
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
        view.update(cx, |view, cx| view.formulas_settled(cx));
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

    /// From the navbar. The keyboard goes back to the paper.
    fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.paper() {
            view.update(cx, |view, cx| view.set_mode(mode, cx));
            window.focus(&view.focus_handle(cx), cx);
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

    /// Zooms with a key or the navbar. The middle of the paper stays put.
    fn zoom(&self, zoom: Zoom, cx: &mut Context<Self>) {
        if let Some(view) = self.paper() {
            view.update(cx, |view, cx| view.zoom_step(zoom, cx));
        }
    }

    /// (Re)renders the open paper's formulas for the current zoom and text colour after a pause,
    /// replacing a render already under way. Cached per size and colour, so going back is
    /// instant. While no formula is drawn, it's only done if the canvas is waiting for it.
    fn render_math(&mut self, pause: Duration, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.paper().cloned() else {
            self.math = None;
            return;
        };
        if self.formula_zoom.is_none() && view.read(cx).board.is_settled() {
            self.math = None;
            return;
        }
        let color = Theme::for_window(window).text_rgb();
        let zoom = self.formula_zoom.unwrap_or(1.);
        let formulas = self.formula_list.clone();
        let store = self.store.clone();
        self.math = Some(render_formulas(
            pause, formulas, color, zoom, view, store, window, cx,
        ));
    }

    /// Opens the panel, if a project is open, starts Claude Code, and asks it this question.
    /// Nothing else opens the panel.
    pub fn open_panel(
        &mut self,
        question: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(terminal) = self.terminal.clone() else {
            return;
        };
        let height = self.panel_height(window);
        self.reserved.get_or_insert(height);
        terminal.update(cx, |terminal, cx| terminal.open(question, window, cx));
        window.focus(&terminal.focus_handle(cx), cx);
        self.keep_view(cx);
        cx.notify();
    }

    /// The panel's button, or ⌃`. Claude Code keeps running while the panel is closed.
    fn toggle_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reserved.is_none() {
            return self.open_panel(None, window, cx);
        }
        self.reserved = None;
        if let Some(paper) = self.paper() {
            window.focus(&paper.focus_handle(cx), cx);
        }
        self.keep_view(cx);
        cx.notify();
    }

    /// Closes the panel and stops Claude Code everywhere, because the project closes.
    fn stop_claude(&mut self, cx: &mut Context<Self>) {
        if let Some(paper) = self.paper() {
            paper.update(cx, |paper, _| paper.stop_asking());
        }
        self.reserved = None;
        if let Some(terminal) = self.terminal.take() {
            terminal.update(cx, |terminal, _| terminal.stop());
        }
    }

    fn panel_height(&self, window: &Window) -> Pixels {
        let full = window.viewport_size().height;
        let height = self.panel_height.unwrap_or(full * PANEL_DEFAULT_HEIGHT);
        height.min(full * PANEL_MAX_HEIGHT).max(PANEL_MIN_HEIGHT)
    }

    /// Changes only the panel. `None` is the default height.
    fn set_panel_height(
        &mut self,
        height: Option<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.panel_height = height;
        self.panel_height = height.map(|_| self.panel_height(window));
        self.keep_view(cx);
        cx.notify();
    }

    /// Over the paper, not next to it.
    fn bottom_panel(
        &self,
        terminal: Entity<Terminal>,
        theme: Theme,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let edge = div()
            .id("panel-edge")
            .debug_selector(|| "panel-edge".into())
            .flex_none()
            .h(px(6.))
            .cursor_row_resize()
            .on_drag(PanelEdge, |_, _, _, cx| cx.new(|_| gpui::Empty))
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    this.set_panel_height(None, window, cx);
                }
            }));
        div()
            .id("panel")
            .key_context("Panel")
            .on_action(cx.listener(|this, _: &TallerPanel, window, cx| {
                this.set_panel_height(Some(this.panel_height(window) + PANEL_STEP), window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShorterPanel, window, cx| {
                this.set_panel_height(Some(this.panel_height(window) - PANEL_STEP), window, cx);
            }))
            // It also gets moves outside the panel.
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<PanelEdge>, window, cx| {
                    let height = window.viewport_size().height - event.event.position.y;
                    this.set_panel_height(Some(height), window, cx);
                }),
            )
            .debug_selector(|| "panel".into())
            .role(Role::Region)
            .aria_label("Claude Code")
            .occlude()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .h(self.panel_height(window))
            .flex()
            .flex_col()
            .bg(theme.surface)
            .border_t_1()
            .border_color(theme.divider)
            .shadow_lg()
            .child(edge)
            .child(div().flex_1().min_h_0().child(terminal))
    }
}

impl Focusable for Reader {
    /// The projects: the first thing to use in a new window.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.home.read(cx).focus.clone()
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        div()
            .key_context("Reader")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::new_project))
            .on_action(
                cx.listener(|this, _: &TogglePanel, window, cx| this.toggle_panel(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Save, _, cx| this.save(cx)))
            .on_action(cx.listener(|this, _: &ToggleContents, _, cx| this.toggle_contents(cx)))
            // While the paper has the keyboard, it gets this first.
            .on_action(cx.listener(|this, _: &ToggleMode, window, cx| {
                if let Some(view) = this.paper() {
                    view.update(cx, |view, cx| view.toggle_mode(cx));
                    window.focus(&view.focus_handle(cx), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(Zoom::In, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(Zoom::Out, cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.zoom(Zoom::Reset, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.scroll(Scroll::Line(1.), cx)))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.scroll(Scroll::Line(-1.), cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.scroll(Scroll::Page(1.), cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.scroll(Scroll::Page(-1.), cx)))
            .on_action(cx.listener(|this, _: &Top, _, cx| this.scroll(Scroll::Top, cx)))
            .on_action(cx.listener(|this, _: &Bottom, _, cx| this.scroll(Scroll::Bottom, cx)))
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            // In the browser the navbar is HTML.
            .when(cfg!(not(target_family = "wasm")), |root| {
                root.child(self.navbar(theme, cx))
            })
            .child(self.body(theme))
            .children(self.reserved.map(|height| {
                let most = relative(PANEL_MAX_HEIGHT);
                div().flex_none().h(height).max_h(most)
            }))
            .children(
                (self.reserved.and(self.terminal.clone()))
                    .map(|terminal| self.bottom_panel(terminal, theme, window, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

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
                reader.leave(Next::Open(Target::Link("2402.99999v1".into())), window, cx)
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
        // Nothing to return to, so Back leads Home.
        assert!(reader.read_with(cx, |r, _| r.paper().is_some()));
        cx.simulate_keystrokes("cmd-[");
        assert!(reader.read_with(cx, |r, _| matches!(r.view, View::Home)));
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
                let title = "A paper".into();
                reader.view = View::Paper { title, view };
                cx.notify();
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
    fn a_quit_from_the_dock_waits_for_the_save(cx: &mut TestAppContext) {
        use crate::system::{on_held_quit, tests::can_quit};
        use std::{cell::Cell, rc::Rc};
        assert!(can_quit(), "nothing is open");
        let (reader, store, id, cx) = with_edited_project("quit", cx);
        assert!(can_quit(), "nothing could start the quit again");
        let held = Rc::new(Cell::new(0));
        let count = held.clone();
        on_held_quit(move || count.set(count.get() + 1));

        let blocked = crate::saving::tests::block_saves(&store, &id);
        assert!(!can_quit());
        cx.update(|window, cx| reader.update(cx, |r, cx| r.leave(Next::Quit, window, cx)));
        cx.run_until_parked();
        assert!(cx.has_pending_prompt() && !can_quit());
        assert_eq!(held.get(), 2);

        std::fs::remove_dir(blocked).unwrap();
        cx.simulate_prompt_answer("Retry");
        cx.run_until_parked();
        assert_eq!(marks_on_disk(&store, &id), 1);
        assert!(can_quit());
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

    /// A window that shows Home, with room for four columns.
    fn at_home(
        store: Arc<Store>,
        cx: &mut TestAppContext,
    ) -> (Entity<Reader>, &mut gpui::VisualTestContext) {
        cx.executor().allow_parking();
        cx.update(crate::text_field::bind_keys);
        cx.update(crate::home_view::bind_keys);
        cx.update(|cx| cx.bind_keys([gpui::KeyBinding::new("cmd-n", NewProject, None)]));
        let client = Arc::new(Client::new().unwrap());
        let (reader, cx) = cx.add_window_view(|window, cx| Reader::new(client, store, window, cx));
        cx.simulate_resize(gpui::size(px(1200.), px(800.)));
        cx.run_until_parked();
        (reader, cx)
    }

    /// Clicks the element with this debug name.
    fn click(name: &'static str, cx: &mut gpui::VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(name).expect(name);
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    }

    /// Lets work on the network thread finish.
    fn wait_until(
        reader: &Entity<Reader>,
        cx: &mut gpui::VisualTestContext,
        done: impl Fn(&Reader, &App) -> bool,
    ) {
        for _ in 0..500 {
            cx.run_until_parked();
            if reader.read_with(cx, |reader, cx| done(reader, cx)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("it took too long");
    }

    #[gpui::test]
    fn the_new_project_tile_is_after_the_last_card(cx: &mut TestAppContext) {
        let store = crate::home::tests::store_with(3, "reader-grid");
        let (_reader, cx) = at_home(store.clone(), cx);
        // The last opened project is first.
        let cards = [
            "card-2402.99999v1-3",
            "card-2402.99999v1-2",
            "card-2402.99999v1-1",
        ];
        let cells = cards.map(|card| cx.debug_bounds(card).expect(card).origin);
        let tile = cx.debug_bounds("new-project").unwrap().origin;
        let in_order = [cells[0], cells[1], cells[2], tile].map(|cell| (cell.x, cell.y));
        let expected = [0., 1., 2., 3.].map(|n| (cells[0].x + px(256. * n), cells[0].y));
        assert_eq!(in_order, expected);
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn without_projects_there_is_only_the_tile_and_help(cx: &mut TestAppContext) {
        let store = crate::home::tests::store_with(0, "reader-empty");
        let (reader, cx) = at_home(store.clone(), cx);
        assert!(cx.debug_bounds("new-project").is_some());
        assert!(cx.debug_bounds("help").is_some());
        assert!(reader.read_with(cx, |r, cx| r.home.read(cx).cards().is_empty()));
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn importing_a_pdf_link_opens_a_project_with_that_version(cx: &mut TestAppContext) {
        // The paper is saved, so this doesn't use the network.
        let store = crate::home::tests::store_with(0, "reader-import");
        let (reader, cx) = at_home(store.clone(), cx);
        let url = "https://arxiv.org/pdf/2402.99999v1";
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.into()));
        // From the keyboard: the link, and then the name.
        cx.simulate_keystrokes("cmd-n cmd-v tab");
        cx.simulate_input("Mine");
        click("submit", cx);
        wait_until(&reader, cx, |r, _| r.paper().is_some());

        click("Home", cx);
        wait_until(&reader, cx, |r, cx| r.home.read(cx).cards().len() == 1);
        let card = reader.read_with(cx, |r, cx| r.home.read(cx).cards().remove(0));
        assert_eq!(card.name, "Mine");
        assert_eq!(card.lines[..2], ["Saved", "2402.99999v1"]);
        // Return opens the card.
        cx.simulate_keystrokes("enter");
        wait_until(&reader, cx, |r, _| r.paper().is_some());
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn a_failed_import_keeps_the_dialog_and_the_link(cx: &mut TestAppContext) {
        use crate::{home::Kind, import_field::State};
        let store = crate::home::tests::store_with(0, "reader-failed");
        let paper = store.cache().root().join("v1/papers/2402.99999v1.md");
        std::fs::write(paper, "broken").unwrap();
        let (reader, cx) = at_home(store.clone(), cx);
        click("new-project", cx);
        cx.simulate_input("2402.99999v1");
        let field = |reader: &Reader, cx: &App| {
            let Kind::Create(link) = &reader.home.read(cx).form().unwrap().kind else {
                panic!("it isn't the create dialog");
            };
            let link = link.read(cx);
            (
                link.state().clone(),
                link.field().read(cx).text().to_string(),
            )
        };
        // "Import paper", and then "Try again".
        for _ in 0..2 {
            click("submit", cx);
            wait_until(&reader, cx, |r, cx| {
                matches!(field(r, cx).0, State::Error(_))
            });
            assert!(cx.debug_bounds("dialog").is_some());
            assert_eq!(reader.read_with(cx, field).1, "2402.99999v1");
        }
        cx.simulate_keystrokes("escape");
        reader.read_with(cx, |r, cx| {
            let home = r.home.read(cx);
            assert!(home.form().is_none());
            assert_eq!(home.current(), home::NEW);
        });
        cx.update(|window, cx| assert!(reader.read(cx).focus_handle(cx).is_focused(window)));
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn undo_brings_a_card_back_from_the_trash(cx: &mut TestAppContext) {
        let store = crate::home::tests::store_with(2, "reader-undo");
        let (_reader, cx) = at_home(store.clone(), cx);
        let card = "card-2402.99999v1-1";
        let at = cx.debug_bounds(card).unwrap().center();
        cx.simulate_mouse_down(at, MouseButton::Right, gpui::Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, gpui::Modifiers::none());
        click("Move to Trash", cx);
        assert!(cx.debug_bounds(card).is_none());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(9));
        click("undo", cx);
        assert!(cx.debug_bounds(card).is_some());

        // The same menu from the keyboard.
        cx.simulate_keystrokes("left left shift-f10 down down down down down enter");
        cx.run_until_parked();
        assert!(cx.debug_bounds("card-2402.99999v1-2").is_none());
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn a_click_in_the_name_being_edited_keeps_editing(cx: &mut TestAppContext) {
        let store = crate::home::tests::store_with(1, "reader-rename");
        let (reader, cx) = at_home(store.clone(), cx);
        cx.simulate_keystrokes("shift-f10");
        click("Rename", cx);
        cx.simulate_input(" again");
        click("rename", cx);
        reader.read_with(cx, |r, cx| {
            assert!(matches!(r.view, View::Home));
            let form = r.home.read(cx).form().expect("the name is still edited");
            assert_eq!(form.name.read(cx).text(), "Saved again");
        });
        // Nor does a click next to it.
        let card = cx.debug_bounds("card-2402.99999v1-1").unwrap();
        let next_to_it = gpui::point(card.center().x, card.bottom() - px(4.));
        assert!(!cx.debug_bounds("rename").unwrap().contains(&next_to_it));
        cx.simulate_click(next_to_it, gpui::Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input(" and again");
        reader.read_with(cx, |r, cx| {
            let form = r.home.read(cx).form().expect("the name is still edited");
            assert!(form.name.read(cx).text().contains(" and again"));
        });
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn after_a_save_the_card_has_the_new_size(cx: &mut TestAppContext) {
        let (reader, store, id, cx) = with_edited_project("reader-size", cx);
        let size = || crate::tokio_bridge::block_on(store.read_project(&id)).map(|p| p.info.size);
        let before = size().unwrap();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        let status = reader.read_with(cx, |r, cx| r.project.as_ref().unwrap().read(cx).status(cx));
        assert_eq!(status, Status::Saved);
        let saved = size().unwrap();
        assert!(saved > before);

        click("Home", cx);
        reader.read_with(cx, |r, cx| {
            let home::List::Ready(projects) = r.home.read(cx).list() else {
                panic!("the projects aren't listed");
            };
            assert_eq!(projects[0].1.as_ref().unwrap().size, saved);
        });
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

    #[gpui::test]
    fn the_panel_opens_only_for_the_user_at_its_last_height(cx: &mut TestAppContext) {
        let store = crate::home::tests::store_with(1, "reader-panel");
        let view = ViewState {
            panel_open: true,
            panel_height: Some(333.),
            ..ViewState::default()
        };
        let id = "2402.99999v1-1";
        crate::tokio_bridge::block_on(store.write_view(id, &view)).unwrap();
        let (reader, cx) = at_home(store.clone(), cx);
        cx.update(|_, cx| crate::bind_keys(cx));
        let height = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            Some(cx.debug_bounds("panel")?.size.height)
        };
        cx.simulate_keystrokes("ctrl-`");
        assert_eq!(height(cx), None, "there's none on Home");
        cx.simulate_keystrokes("enter");
        wait_until(&reader, cx, |r, _| r.paper().is_some());
        assert_eq!(height(cx), None);
        click("Toggle panel", cx);
        assert_eq!(height(cx), Some(px(333.)));
        cx.simulate_keystrokes("ctrl-`");
        assert_eq!(height(cx), None);
        cx.simulate_keystrokes("ctrl-`");
        assert_eq!(height(cx), Some(px(333.)));
        click("Home", cx);
        wait_until(&reader, cx, |r, cx| r.home.read(cx).cards().len() == 1);
        assert_eq!(height(cx), None);
        // The project's size may still be on its way there.
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    /// A reader with a saved project open, whose paper has text, and the project's id.
    fn with_paper<'a>(
        name: &str,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<Reader>,
        Arc<Store>,
        String,
        &'a mut gpui::VisualTestContext,
    ) {
        cx.executor().allow_parking();
        cx.update(crate::bind_keys);
        let dir = std::env::temp_dir().join(format!("arxiv-reader-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Store::at(dir));
        let paper = crate::contents::tests::paper(2);
        let id = tokio_bridge::block_on(async {
            store.write(&paper).await.unwrap();
            store.create_project(&paper.meta, "", "", 1).await.unwrap()
        });
        let client = Arc::new(Client::new().unwrap());
        let (reader, cx) =
            cx.add_window_view(|window, cx| Reader::new(client, store.clone(), window, cx));
        open(&reader, &id, cx);
        (reader, store, id, cx)
    }

    fn open(reader: &Entity<Reader>, id: &str, cx: &mut gpui::VisualTestContext) {
        reader.update_in(cx, |reader, window, cx| {
            reader.leave(Next::Open(Target::Project(id.into())), window, cx);
        });
        wait_until(reader, cx, |r, _| r.paper().is_some());
    }

    /// Selects a paragraph's first word.
    fn select(reader: &Entity<Reader>, cx: &mut gpui::VisualTestContext) -> Entity<PaperView> {
        let paper = reader.read_with(cx, |r, _| r.paper().unwrap().clone());
        paper.update(cx, |paper, cx| {
            paper.selection = Some(((1, 0), (1, 4)));
            cx.notify();
        });
        cx.run_until_parked();
        paper
    }

    #[gpui::test]
    fn tab_switches_modes_but_not_in_a_text_field(cx: &mut TestAppContext) {
        let (reader, store, _, cx) = with_paper("reader-mode", cx);
        let view = select(&reader, cx);
        let press = |keys, cx: &mut gpui::VisualTestContext| {
            cx.simulate_keystrokes(keys);
            view.read_with(cx, |v, _| v.mode())
        };
        assert_eq!(press("n tab", cx), Mode::Focus, "a note is being written");
        assert_eq!(press("enter tab", cx), Mode::Canvas);
        wait_until(&reader, cx, |r, _| r.mode == Mode::Canvas);
        click("Focus", cx);
        assert_eq!(press("", cx), Mode::Focus);
        click("Canvas", cx);
        assert_eq!(press("", cx), Mode::Canvas);
        // After a click there, the paper has the keyboard.
        assert_eq!(press("tab", cx), Mode::Focus);
        let project = reader.read_with(cx, |r, _| r.project.clone().unwrap());
        let edited = |cx: &App| project.read(cx).doc().read(cx).version();
        let before = cx.update(|_, cx| edited(cx));
        press("tab", cx);
        assert_eq!(cx.update(|_, cx| edited(cx)), before, "it's view state");
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn the_papers_keys_work_after_a_click_in_a_side_panel(cx: &mut TestAppContext) {
        let (reader, store, _, cx) = with_paper("reader-panels", cx);
        let view = select(&reader, cx);
        crate::canvas_view::tests::measure(&view, cx);
        cx.update(|window, _| window.activate_window()); // Space needs it.
        cx.simulate_keystrokes("n w h y enter");
        let press = |keys, cx: &mut gpui::VisualTestContext| {
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
            view.read_with(cx, |v, _| v.mode())
        };
        for panel in ["contents-entry-1", "note-1"] {
            click(panel, cx);
            assert_eq!(press("tab", cx), Mode::Canvas, "{panel}");
            click(panel, cx);
            press("a ! space", cx);
            view.update(cx, |v, cx| {
                let board = &mut v.board;
                assert_eq!(board.tool.take(), Some(crate::canvas_items::Tool::Arrow));
                assert!(board.scale() < 1. && board.space, "{panel}");
                v.hold_space(false, cx);
                v.zoom_canvas(1., None, cx);
            });
            click(panel, cx);
            assert_eq!(press("tab", cx), Mode::Focus, "{panel}");
        }
        // Wherever else the keyboard is, too.
        cx.update(|window, cx| window.focus(&reader.read(cx).focus.clone(), cx));
        assert_eq!(press("tab tab", cx), Mode::Focus);
        assert_eq!(press("tab", cx), Mode::Canvas);

        // But not in a note, which a click still starts.
        click("edit-note-1", cx);
        assert_eq!(press("a tab", cx), Mode::Canvas);
        let notes = view.read_with(cx, |v, cx| v.doc.read(cx).annotations().to_vec());
        assert_eq!(notes[0].note.as_deref(), Some("whya"));
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn a_reload_isnt_overwritten_by_what_was_being_edited_or_dragged(cx: &mut TestAppContext) {
        use project::{Arrow, Content, End, Object, Point, Rect, Shape};
        let (reader, store, id, cx) = with_paper("reader-reload", cx);
        let view = select(&reader, cx);
        crate::canvas_view::tests::measure(&view, cx);
        cx.simulate_keystrokes("n o l d enter tab");
        cx.run_until_parked();
        let (note, item, arrow) = view.update(cx, |v, cx| {
            let Point { x, y } = v.board.center();
            let (width, height) = (80., 60.);
            let bounds = Rect {
                x,
                y,
                width,
                height,
            };
            let item = v.add_item(Content::Text("old".into()), bounds, cx);
            let arrow = Arrow {
                id: 0,
                from: End::Free(Point { x: 0., y }),
                to: End::Free(Point { x: 90., y }),
                shape: Shape::Straight,
                label: Some("old".into()),
            };
            let arrow = v.edit(cx, |doc| doc.add_arrow(arrow));
            (v.doc.read(cx).annotations()[0].id, item, arrow)
        });
        let project = reader.read_with(cx, |r, _| r.project.clone().unwrap());
        let saved = |r: &Reader, cx: &App| {
            let project = r.project.as_ref().unwrap().read(cx);
            !project.doc().read(cx).is_dirty()
        };
        for step in ["note", "item", "arrow", "drag"] {
            project.update(cx, OpenProject::save_now);
            wait_until(&reader, cx, saved);
            let center = cx.debug_bounds(format!("item-{item}").leak());
            let (at, none) = (center.unwrap().center(), gpui::Modifiers::none());
            view.update_in(cx, |v, window, cx| match step {
                "note" => v.edit_note(note, window, cx),
                "item" => v.edit_text(Object::Item(item), window, cx),
                "arrow" => v.edit_text(Object::Arrow(arrow), window, cx),
                _ => {}
            });
            if step == "drag" {
                let to = at + gpui::point(px(30.), px(30.));
                cx.simulate_mouse_down(at, MouseButton::Left, none);
                cx.simulate_mouse_move(to, MouseButton::Left, none);
            }
            // Another program changes the file.
            let (mut work, _) = tokio_bridge::block_on(store.read_work(&id)).unwrap();
            work.annotations[0].note = Some(format!("new {step}"));
            work.items[0].content = Content::Text(format!("new {step}"));
            work.items[0].bounds.x += 5.;
            work.arrows[0].label = Some(format!("new {step}"));
            tokio_bridge::block_on(store.write_work(&id, &work)).unwrap();
            project.update(cx, OpenProject::check_disk);
            let now = |cx: &App| project.read(cx).doc().read(cx).work().clone();
            wait_until(&reader, cx, |_, cx| now(cx) == work);
            match step {
                "drag" => cx.simulate_mouse_up(at, MouseButton::Left, none),
                _ => cx.simulate_input("x"),
            }
            cx.run_until_parked();
            assert_eq!(cx.update(|_, cx| now(cx)), work, "{step}");
            assert_eq!(view.read_with(cx, |v, _| v.board.selected), None);
        }
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn images_are_copied_into_the_project_and_still_there_later(cx: &mut TestAppContext) {
        use crate::canvas_view::tests::measure;
        let (reader, store, id, cx) = with_paper("reader-image", cx);
        let folder = store.cache().root().join("files");
        std::fs::create_dir_all(&folder).unwrap();
        // The name says nothing about what's in a file.
        let (good, svg) = (folder.join("good.txt"), folder.join("svg.png"));
        let mut damaged = paper_view::tests::SQUARE_PNG.to_vec();
        std::fs::write(&good, &damaged).unwrap();
        std::fs::write(&svg, "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();

        let view = select(&reader, cx);
        measure(&view, cx);
        click("Canvas", cx);
        let items = |view: &Entity<PaperView>, cx: &App| view.read(cx).doc.read(cx).items().len();
        // The picker is first, then a drop.
        click("Image", cx);
        cx.simulate_path_prompt_response(|_| Some(vec![svg]));
        for _ in 0..500 {
            if cx.debug_bounds("image-error").is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            cx.run_until_parked();
        }
        assert!(cx.debug_bounds("image-error").is_some());
        assert_eq!(cx.update(|_, cx| items(&view, cx)), 0);
        let position = view.read_with(cx, |v, _| v.board.view.get().center());
        let paths = gpui::ExternalPaths([good.clone()].into_iter().collect());
        cx.simulate_event(gpui::FileDropEvent::Entered { position, paths });
        cx.simulate_event(gpui::FileDropEvent::Submit { position });
        wait_until(&reader, cx, |_, cx| items(&view, cx) == 1);
        assert!(cx.debug_bounds("image-error").is_none());
        std::fs::remove_file(&good).unwrap();
        let item = view.read_with(cx, |v, cx| v.doc.read(cx).items()[0].clone());
        assert_eq!(item.content, project::Content::Image(1));
        let at = view.read_with(cx, |v, _| v.board.to_doc(position));
        assert_eq!(item.bounds.center(), at);
        // Undo leaves the file, so redo has it, and its number isn't used again.
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(cx.update(|_, cx| items(&view, cx)), 0);
        cx.simulate_keystrokes("shift-cmd-z");
        assert_eq!(cx.update(|_, cx| items(&view, cx)), 1);

        // After it's saved and opened again, it opens on the canvas with its image.
        let shown = |broken: bool, reader: &Entity<Reader>, cx: &mut gpui::VisualTestContext| {
            let view = reader.read_with(cx, |r, _| r.paper().unwrap().clone());
            measure(&view, cx);
            for _ in 0..500 {
                if view.read_with(cx, |v, _| v.board.gallery.is_loaded(1)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
                cx.run_until_parked();
            }
            crate::canvas_view::tests::frame(cx);
            assert_eq!(
                view.read_with(cx, |v, cx| v.doc.read(cx).items().to_vec()),
                std::slice::from_ref(&item)
            );
            assert!(view.read_with(cx, |v, _| v.board.gallery.is_loaded(1)));
            assert_eq!(cx.debug_bounds("broken-image").is_some(), broken);
        };
        open(&reader, &id, cx);
        wait_until(&reader, cx, |r, _| r.paper().is_some_and(|v| *v != view));
        shown(false, &reader, cx);
        let copy = tokio_bridge::block_on(store.duplicate_project(&id, 9)).unwrap();
        // Something changed this file. It has the right start, but it can't be decoded.
        damaged.truncate(damaged.len() / 2);
        let file = store.project_folder(&copy).join("assets/1");
        std::fs::write(file, damaged).unwrap();
        let view = reader.read_with(cx, |r, _| r.paper().unwrap().clone());
        let image = view.read_with(cx, |v, _| v.board.gallery.image(1).unwrap());
        assert!(cx.update(|_, cx| image.is_asset_cached(cx)));
        open(&reader, &copy, cx);
        assert!(!cx.update(|_, cx| image.is_asset_cached(cx)), "it's freed");
        wait_until(&reader, cx, |r, _| r.paper().is_some_and(|v| *v != view));
        shown(true, &reader, cx);
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn a_short_answer_is_under_its_passage_and_still_there_later(cx: &mut TestAppContext) {
        let script = "echo run >> runs; echo '{\"is_error\":false,\"result\":\"Because.\"}'";
        let folder = crate::session::tests::fake("reader-short", script);
        let (reader, store, id, cx) = with_paper("short", cx);
        cx.simulate_keystrokes("c");
        assert!(cx.debug_bounds("composer").is_none(), "nothing is selected");
        let paper = select(&reader, cx);
        paper.update(cx, |paper, _| {
            paper.asks.asker = Some(crate::ask::tests::fake_asker(&folder));
        });
        cx.simulate_keystrokes("cmd-c");
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("Some"));
        assert!(cx.debug_bounds("composer").is_none());

        cx.simulate_keystrokes("c");
        let text = cx.debug_bounds("text-1-0").unwrap();
        let composer = cx.debug_bounds("composer").unwrap();
        let below = composer.top() - text.bottom();
        assert!(px(3.) <= below && below <= px(5.), "{below}");
        // An empty question isn't sent, and the paper gets none of these keys.
        let top = paper.read_with(cx, |paper, _| paper.list.logical_scroll_top());
        cx.simulate_keystrokes("enter down pagedown");
        cx.simulate_input("c h?");
        let now = paper.read_with(cx, |paper, _| paper.list.logical_scroll_top());
        assert_eq!(now, top);
        let question = |cx: &App| {
            let marks = paper.read(cx).doc.read(cx).annotations();
            assert!(marks.len() < 2);
            marks.first()?.question.clone()
        };
        assert_eq!(cx.update(|_, cx| question(cx)), None);
        cx.simulate_keystrokes("enter");
        wait_until(&reader, cx, |_, cx| {
            question(cx).is_some_and(|question| question.answer.is_some())
        });
        let sent = cx.update(|_, cx| question(cx)).unwrap();
        assert_eq!(
            (sent.text.as_str(), sent.answer),
            ("c h?", Some("Because.".into()))
        );
        let card = cx.debug_bounds("card-1").unwrap();
        let text = cx.debug_bounds("text-1-0").unwrap();
        let below = card.top() - text.bottom() - px(paper_view::ROW_GAP);
        assert!(below.abs() <= px(1.), "{below}");

        click("Home", cx);
        wait_until(&reader, cx, |r, _| matches!(r.view, View::Home));
        open(&reader, &id, cx);
        assert_eq!(cx.debug_bounds("card-1"), Some(card));
        let runs = std::fs::read_to_string(folder.join("runs")).unwrap();
        assert_eq!(runs, "run\n", "opening the project doesn't ask again");
        std::fs::remove_dir_all(folder).unwrap();
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn a_long_question_is_in_the_terminal_and_can_be_sent_again(cx: &mut TestAppContext) {
        // It shows its first prompt, and then every byte it gets.
        let script = "stty raw -echo; printf '%s' \"$5\" | tr '\\n' ' '
            printf '\\033[?2004h'; exec cat -vtu";
        let folder = crate::session::tests::fake("reader-long", script);
        let (reader, store, id, cx) = with_paper("long", cx);
        let paper = select(&reader, cx);
        let terminal = cx.new(|cx| {
            crate::terminal::tests::fake_terminal(store.clone(), id.clone(), &folder, cx)
        });
        reader.update(cx, |reader, _| reader.terminal = Some(terminal));
        cx.simulate_keystrokes("c");
        // From the field to "Short", and then to "Long", which gives the field the keyboard back.
        cx.simulate_keystrokes("tab tab space");
        assert_eq!(paper.read_with(cx, |p, _| p.mode()), Mode::Focus);
        let keystroke = gpui::Keystroke::parse("space").unwrap();
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        cx.simulate_input("Why?");
        cx.simulate_keystrokes("enter");
        let asked = "> Some  My question: Why?";
        wait_until(&reader, cx, |r, cx| shown(r, cx).contains(asked));
        let first = reader.read_with(cx, shown);
        assert!(first.starts_with("Give a 5-line summary"), "{first}");
        assert!(cx.debug_bounds("panel").is_some());
        let saved = tokio_bridge::block_on(store.read_work(&id)).unwrap().0;
        let question = saved.annotations[0].question.as_ref().unwrap();
        assert_eq!((question.text.as_str(), &question.answer), ("Why?", &None));
        assert!(cx.debug_bounds("card-1").is_none());

        // The marker is at the end of the passage. It only opens the panel.
        cx.simulate_keystrokes("ctrl-`");
        assert!(cx.debug_bounds("panel").is_none());
        let (text, marker) = ("text-1-0", "marker-1");
        let (text, at) = (
            cx.debug_bounds(text).unwrap(),
            cx.debug_bounds(marker).unwrap(),
        );
        assert!(text.left() < at.left() && at.right() < text.right());
        assert!((at.top() - text.bottom()).abs() < px(6.));
        click(marker, cx);
        assert!(cx.debug_bounds("panel").is_some());
        assert_eq!(reader.read_with(cx, shown), first);

        paper.update(cx, |paper, cx| paper.ask(1, cx));
        wait_until(&reader, cx, |r, cx| shown(r, cx).contains("^[[201~"));
        assert!(!reader.read_with(cx, shown).contains("^M"));
        std::fs::remove_dir_all(folder).unwrap();
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn c_asks_about_a_selected_highlight_and_leaves_it_as_it_is(cx: &mut TestAppContext) {
        let (reader, store, _, cx) = with_paper("highlight", cx);
        let paper = select(&reader, cx);
        let marks = |cx: &mut gpui::VisualTestContext| {
            paper.read_with(cx, |paper, cx| paper.doc.read(cx).annotations().to_vec())
        };
        cx.simulate_keystrokes("h");
        let highlight = marks(cx);
        cx.simulate_keystrokes("c");
        cx.simulate_input("Why?");
        cx.simulate_keystrokes("enter");
        let all = marks(cx);
        assert_eq!(all[..1], highlight);
        assert_eq!((&all[1].from, &all[1].to), (&all[0].from, &all[0].to));
        assert_eq!(all[1].question.as_ref().unwrap().text, "Why?");

        // A click there picks the question, which can be asked about again.
        paper.update(cx, |paper, _| paper.selected = Some(all[1].id));
        cx.simulate_keystrokes("c");
        assert!(cx.debug_bounds("composer").is_some());
        cx.simulate_keystrokes("escape");
        // C does nothing on a hidden highlight.
        paper.update(cx, |paper, _| paper.selected = Some(all[0].id));
        cx.simulate_keystrokes("ctrl-shift-h c");
        assert!(cx.debug_bounds("composer").is_none());
        // Selected text comes first.
        paper.update(cx, |paper, _| paper.selection = Some(((2, 1), (2, 3))));
        let asked = paper.read_with(cx, |paper, cx| paper.passage_to_ask(cx));
        assert_eq!(asked, Some(((2, 1), (2, 3))));
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn the_paper_menu_asks_too_and_esc_closes_the_composer(cx: &mut TestAppContext) {
        let (reader, store, _, cx) = with_paper("menu", cx);
        let right_click = |cx: &mut gpui::VisualTestContext| {
            let at = cx.debug_bounds("text-1-0").unwrap().center();
            cx.simulate_mouse_down(at, MouseButton::Right, gpui::Modifiers::none());
            cx.run_until_parked();
        };
        right_click(cx);
        assert!(
            cx.debug_bounds("Ask Claude").is_none(),
            "nothing is selected"
        );
        let paper = select(&reader, cx);
        right_click(cx);
        click("Ask Claude", cx);
        assert!(cx.debug_bounds("Ask Claude").is_none());
        assert!(cx.debug_bounds("composer").is_some());
        // From the field to the first button.
        cx.simulate_keystrokes("tab escape");
        assert!(cx.debug_bounds("composer").is_none());
        let focus = paper.read_with(cx, |paper, cx| paper.focus_handle(cx));
        assert!(cx.update(|window, _| focus.is_focused(window)));
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    /// A reader whose panel is open and runs this script instead of Claude Code.
    fn with_terminal<'a>(
        script: &str,
        name: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Reader>, Arc<Store>, &'a mut gpui::VisualTestContext) {
        cx.executor().allow_parking();
        cx.update(crate::bind_keys);
        let (reader, store, id, cx) = with_edited_project(name, cx);
        let folder = crate::session::tests::fake(name, script);
        reader.update_in(cx, |reader, window, cx| {
            let store = store.clone();
            let new = |cx: &mut Context<Terminal>| {
                crate::terminal::tests::fake_terminal(store, id, &folder, cx)
            };
            reader.terminal = Some(cx.new(new));
            reader.open_panel(None, window, cx);
        });
        wait_until(&reader, cx, |r, cx| shown(r, cx).contains("ready"));
        std::fs::remove_dir_all(folder).unwrap();
        (reader, store, cx)
    }

    /// What the terminal shows.
    fn shown(reader: &Reader, cx: &App) -> String {
        let terminal = reader.terminal.as_ref().unwrap().read(cx);
        crate::terminal::tests::shown(terminal)
    }

    #[gpui::test]
    fn keys_reach_the_program_only_while_the_terminal_has_the_keyboard(cx: &mut TestAppContext) {
        // It shows every byte it gets.
        let script = "stty raw -echo; printf 'ready:'; exec cat -vtu";
        let (reader, store, cx) = with_terminal(script, "reader-keys", cx);
        let paper = reader.read_with(cx, |r, _| r.paper().unwrap().clone());
        cx.update(|window, cx| window.focus(&paper.focus_handle(cx), cx));
        cx.simulate_keystrokes("x up");
        cx.update(|window, cx| reader.update(cx, |reader, cx| reader.open_panel(None, window, cx)));
        cx.simulate_keystrokes("y escape tab up space home ctrl-c");
        wait_until(&reader, cx, |r, cx| shown(r, cx).contains("^C"));
        let shown = reader.read_with(cx, shown);
        assert_eq!(shown.trim_end(), "ready:y^[^I^[[A ^[[H^C");
        assert_eq!(paper.read_with(cx, |p, _| p.mode()), Mode::Focus);
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn closing_the_project_stops_the_program(cx: &mut TestAppContext) {
        let script = "printf \"$$ ready\"; exec sleep 100";
        let (reader, store, cx) = with_terminal(script, "reader-stop", cx);
        let shown = reader.read_with(cx, shown);
        let group = shown.split(' ').next().unwrap().parse().unwrap();
        assert!(crate::session::tests::is_running(group));
        click("Home", cx);
        wait_until(&reader, cx, |_, _| {
            !crate::session::tests::is_running(group)
        });
        assert!(reader.read_with(cx, |r, _| r.terminal.is_none()));
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn gestures_zoom_only_over_the_paper_itself(cx: &mut TestAppContext) {
        cx.update(crate::bind_keys);
        let store = Arc::new(Store::at(std::env::temp_dir().join("arxiv-reader-test")));
        let (reader, view, cx) = waiting_to_open(cx, store.clone());
        reader.update_in(cx, |reader, window, cx| {
            let new = |cx: &mut Context<Terminal>| Terminal::new(store, "none".into(), false, cx);
            reader.terminal = Some(cx.new(new));
            reader.open_panel(None, window, cx);
            reader.set_panel_height(Some(px(400.)), window, cx);
        });
        cx.run_until_parked();
        let area = view.read_with(cx, |v, _| v.list.viewport_bounds());
        let panel = cx.debug_bounds("panel").unwrap();
        let covered = gpui::point(area.center().x, area.bottom() - px(20.));
        assert!(panel.contains(&covered));
        let pinch = |position, cx: &mut gpui::VisualTestContext| {
            // A div would ignore a pinch after this.
            cx.simulate_keystrokes("shift");
            cx.simulate_event(gpui::PinchEvent {
                position,
                delta: 0.5,
                ..Default::default()
            });
            view.read_with(cx, |v, _| v.zoom_level())
        };
        assert_eq!(pinch(covered, cx), 1.);
        assert_eq!(
            pinch(area.center() - gpui::point(px(0.), px(150.)), cx),
            1.5
        );

        let top = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |v, _| v.list.logical_scroll_top())
        };
        let scroll = |control, cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.simulate_event(gpui::ScrollEvent {
                position: area.origin + gpui::point(px(50.), px(50.)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-10.))),
                modifiers: gpui::Modifiers {
                    control,
                    ..Default::default()
                },
                ..Default::default()
            });
            (view.read_with(cx, |v, _| v.zoom_level()), top(cx))
        };
        let start = top(cx);
        let (zoom, scrolled) = scroll(false, cx);
        assert!(zoom == 1.5 && scrolled != start);
        assert!(scroll(true, cx).0 < 1.5);
    }

    #[gpui::test]
    fn a_click_on_the_zoom_resets_it(cx: &mut TestAppContext) {
        let (reader, store, _, cx) = with_edited_project("reader-zoom", cx);
        reader.update(cx, |reader, cx| reader.zoom(Zoom::In, cx));
        cx.run_until_parked();
        assert_eq!(reader.read_with(cx, |r, _| zoom_text(r.zoom)), "110%");
        click("Reset zoom", cx);
        assert_eq!(reader.read_with(cx, |r, _| zoom_text(r.zoom)), "100%");
        // Home has no zoom.
        reader.update_in(cx, |reader, window, cx| reader.show_home(window, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("Reset zoom").is_none());
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn after_several_quick_zooms_formulas_are_rendered_once(cx: &mut TestAppContext) {
        let (reader, store, _, cx) = with_edited_project("reader-formulas", cx);
        cx.executor().allow_parking();
        let formula = paper_view::FormulaRef {
            latex: "x".into(),
            display: true,
            size: 15.,
        };
        let pictures = store.cache().root().join("v1/math");
        let count = move || std::fs::read_dir(&pictures).map_or(0, Iterator::count);
        reader.update(cx, |reader, cx| {
            reader.formula_list = Arc::new(vec![formula]);
            cx.notify();
        });
        let view = reader.read_with(cx, |r, _| r.paper().unwrap().clone());
        for _ in 0..3 {
            reader.update(cx, |reader, cx| reader.zoom(Zoom::In, cx));
            cx.run_until_parked(); // The pause starts.
            citations::tests::wait(cx, 50);
        }
        assert_eq!(
            (view.read_with(cx, |v, _| v.zoom_level()), count()),
            (1.5, 0)
        );
        citations::tests::wait(cx, 50);
        wait_until(&reader, cx, |_, _| count() > 0);
        // One picture for each size, so the first two zooms didn't render any.
        assert_eq!(count(), 1);

        // Between the steps, formulas are rendered too, but not cached.
        view.update(cx, |v, cx| v.zoom_to(1.37, None, cx));
        cx.run_until_parked();
        citations::tests::wait(cx, 100);
        wait_until(&reader, cx, |_, cx| {
            let mut formulas = view.read(cx).formulas.values();
            formulas.any(|formula| formula.size == 15. * 1.37)
        });
        assert_eq!(count(), 1);
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn the_canvas_is_ready_after_failed_and_replaced_formulas(cx: &mut TestAppContext) {
        let (reader, store, _, cx) = with_edited_project("reader-settled", cx);
        cx.executor().allow_parking();
        let formula = |latex: &str| paper_view::FormulaRef {
            latex: latex.into(),
            display: true,
            size: 15.,
        };
        let formulas = vec![formula("x"), formula(r"\notacommand{x}")];
        reader.update_in(cx, |reader, window, cx| {
            reader.formula_list = Arc::new(formulas);
            reader.render_math(Duration::ZERO, window, cx);
        });
        let view = reader.read_with(cx, |r, _| r.paper().unwrap().clone());
        // A new zoom replaces that render.
        reader.update(cx, |reader, cx| reader.zoom(Zoom::In, cx));
        cx.run_until_parked();
        citations::tests::wait(cx, 100);
        wait_until(&reader, cx, |_, cx| view.read(cx).board.is_settled());
        assert_eq!(view.read_with(cx, |v, _| v.formulas.len()), 1);
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn formulas_wait_below_30_percent_on_the_canvas(cx: &mut TestAppContext) {
        let (reader, store, _, cx) = with_edited_project("reader-bars", cx);
        cx.executor().allow_parking();
        let formula = paper_view::FormulaRef {
            latex: "x".into(),
            display: true,
            size: 15.,
        };
        let view = reader.read_with(cx, |r, _| r.paper().unwrap().clone());
        // Like a project that's opened again there. The canvas still gets its first render.
        reader.update(cx, |r, _| r.formula_list = Arc::new(vec![formula]));
        let camera = project::Camera {
            offset: project::Point { x: 0., y: 0. },
            scale: 0.2,
        };
        let look = |scale, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, cx| {
                let camera = project::Camera { scale, ..camera };
                v.board.reopen(Some(camera), (0, 0.), 1.);
                cx.notify();
            });
            cx.run_until_parked(); // The pause starts, if it's rendered.
        };
        let rendered = |size, cx: &mut gpui::VisualTestContext| {
            citations::tests::wait(cx, 100);
            wait_until(&reader, cx, |_, cx| {
                let mut formulas = view.read(cx).formulas.values();
                formulas.any(|formula| formula.size == size)
            });
        };
        look(0.2, cx);
        reader.update_in(cx, |r, window, cx| {
            r.render_math(Duration::ZERO, window, cx)
        });
        rendered(15., cx);
        wait_until(&reader, cx, |_, cx| view.read(cx).board.is_settled());
        look(0.5, cx);
        rendered(7.5, cx);
        // Below 30 %, nothing is rendered, and what was about to be isn't either.
        look(0.4, cx);
        look(0.1, cx);
        assert!(reader.read_with(cx, |r, _| r.math.is_none() && r.zoom == 0.1));
        look(0.2, cx);
        assert!(reader.read_with(cx, |r, _| r.math.is_none()));
        look(0.4, cx);
        rendered(6., cx);
        let _ = std::fs::remove_dir_all(store.cache().root());
    }

    #[gpui::test]
    fn resizing_the_panel_leaves_the_paper_as_it_is(cx: &mut TestAppContext) {
        cx.update(crate::bind_keys);
        let store = Arc::new(Store::at(std::env::temp_dir().join("arxiv-reader-test")));
        let (reader, view, cx) = waiting_to_open(cx, store.clone());
        cx.simulate_resize(gpui::size(px(1200.), px(800.)));
        reader.update(cx, |reader, cx| {
            let new = |cx: &mut Context<Terminal>| Terminal::new(store, "none".into(), false, cx);
            reader.terminal = Some(cx.new(new));
            cx.notify();
        });
        cx.run_until_parked();
        let paper = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            let text = cx.debug_bounds("text-0-0").unwrap();
            (text, view.read_with(cx, |v, _| v.list.viewport_bounds()))
        };
        let height = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.debug_bounds("panel").unwrap().size.height
        };
        let closed = paper(cx);
        cx.simulate_keystrokes("ctrl-`");
        let open = paper(cx);
        assert_eq!(height(cx), px(240.));
        assert_eq!(open.1.size.height, closed.1.size.height - px(240.));

        let none = gpui::Modifiers::none();
        // Higher up, too high, lower down, and too low.
        for (to, expected) in [(400., 400.), (0., 680.), (650., 150.), (790., 120.)] {
            let edge = cx.debug_bounds("panel-edge").unwrap().center();
            assert_eq!(cx.debug_bounds("panel-edge").unwrap().size.height, px(6.));
            let to = gpui::point(edge.x, px(to));
            cx.simulate_mouse_down(edge, MouseButton::Left, none);
            cx.simulate_mouse_move(to, MouseButton::Left, none);
            cx.simulate_mouse_move(to, MouseButton::Left, none);
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            assert_eq!(height(cx), px(expected));
            assert!(paper(cx) == open);
        }
        cx.simulate_keystrokes("ctrl-up ctrl-up ctrl-down");
        assert_eq!(height(cx), px(160.));
        let position = cx.debug_bounds("panel-edge").unwrap().center();
        let (button, modifiers, click_count) = (MouseButton::Left, none, 2);
        cx.simulate_event(gpui::MouseDownEvent {
            button,
            position,
            modifiers,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button,
            position,
            modifiers,
            click_count,
        });
        assert_eq!(height(cx), px(240.));
        assert!(paper(cx) == open);
        cx.simulate_keystrokes("ctrl-`");
        assert!(paper(cx) == closed);
    }
}
