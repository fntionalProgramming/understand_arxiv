//! Home: a grid of project cards that ends in a "New project" tile. This is its state, for the
//! Mac and the browser. Both send it [`Command`]s; `home_view.rs` draws it on the Mac, and the
//! page (`web/`) does in the browser.

use std::sync::Arc;

use arxiv::{ArxivId, Client};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString,
    Subscription, Task, Window, prelude::*,
};
use project::Info;
use store::{Store, StoreError};

use crate::{
    card::Card,
    import_field::{ArxivImportField, Submitted},
    load,
    saving::off_thread,
    text_field::{FieldEvent, TextField},
    tokio_bridge,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
}

/// What the user does on Home. A cell is a project's id, or [`NEW`].
pub enum Command {
    /// Makes this the current cell.
    Focus(String),
    /// Moves by one cell, in a grid with this many columns.
    Step(Step, usize),
    Open(String),
    /// "Import paper", "Try again", "Save changes", or Return in a field.
    Submit,
    /// Esc or "Cancel".
    Cancel,
}

/// The "New project" tile.
pub const NEW: &str = "";

/// Each project's id, and its details or why it can't be read.
type Projects = Vec<(String, Result<Info, StoreError>)>;

/// The projects, or why they can't be listed.
pub enum List {
    Loading,
    Ready(Projects),
    Failed(SharedString),
}

/// What a [`Form`] is for.
pub enum Kind {
    /// The create dialog.
    Create(Entity<ArxivImportField>),
}

/// The fields being filled in.
pub struct Form {
    pub kind: Kind,
    pub name: Entity<TextField>,
    pub description: Entity<TextField>,
    /// Imports the paper. Dropping it stops that.
    importing: Option<Task<()>>,
    _events: Vec<Subscription>,
}

impl Form {
    /// The name and the description.
    fn texts(&self, cx: &App) -> [String; 2] {
        [&self.name, &self.description].map(|field| field.read(cx).text().trim().to_string())
    }
}

/// Moves the keyboard. In the browser the page does that.
fn focus(to: &FocusHandle, window: &mut Window, cx: &mut App) {
    if cfg!(not(target_family = "wasm")) {
        window.focus(to, cx);
    }
}

/// A project to open.
pub struct Open(pub String);

pub struct Home {
    client: Arc<Client>,
    store: Arc<Store>,
    pub focus: FocusHandle,
    pub scroll: ScrollHandle,
    list: List,
    /// The cell the keyboard is on. The last one is the "New project" tile.
    current: usize,
    /// Reads the list, and then works out missing sizes.
    reading: Option<Task<()>>,
    form: Option<Form>,
}

impl EventEmitter<Open> for Home {}

impl Home {
    pub fn new(
        client: Arc<Client>,
        store: Arc<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut home = Self {
            client,
            store,
            focus: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            list: List::Loading,
            current: 0,
            reading: None,
            form: None,
        };
        home.show(window, cx);
        home
    }

    /// Starts Home again, with the projects as they are now.
    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list = List::Loading;
        self.current = 0;
        self.form = None;
        self.take_focus(window, cx);
        self.read(cx);
    }

    /// Puts the keyboard on the grid.
    fn take_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        focus(&self.focus, window, cx);
        self.scroll.scroll_to_item(self.current);
        cx.notify();
    }

    pub fn form(&self) -> Option<&Form> {
        self.form.as_ref()
    }

    pub fn list(&self) -> &List {
        &self.list
    }

    fn projects(&self) -> &[(String, Result<Info, StoreError>)] {
        match &self.list {
            List::Ready(projects) => projects,
            _ => &[],
        }
    }

    pub fn cards(&self) -> Vec<Card> {
        let now = load::now();
        let card = |(id, info): &(String, Result<Info, _>)| Card::new(id, info.as_ref().ok(), now);
        self.projects().iter().map(card).collect()
    }

    /// The cell the keyboard is on.
    pub fn current(&self) -> &str {
        self.projects()
            .get(self.current)
            .map_or(NEW, |(id, _)| id.as_str())
    }

    /// Where a cell is, unless it's gone.
    fn index(&self, cell: &str) -> Option<usize> {
        if cell == NEW {
            return Some(self.projects().len());
        }
        self.projects().iter().position(|(id, _)| id == cell)
    }

    pub fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::Focus(cell) => {
                if let Some(ix) = self.index(&cell)
                    && ix != self.current
                {
                    self.current = ix;
                    cx.notify();
                }
            }
            Command::Step(step, columns) => self.step(step, columns, window, cx),
            Command::Open(id) if id == NEW => self.create(window, cx),
            Command::Open(id) => self.open(&id, cx),
            Command::Submit => self.submit(cx),
            Command::Cancel => self.cancel(window, cx),
        }
    }

    /// Opens the create dialog.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let link = cx.new(|cx| ArxivImportField::new(window, cx));
        let field = link.read(cx).field().clone();
        let mut form = self.new_form(Kind::Create(link.clone()), ["", ""], window, cx);
        form._events.extend([
            cx.observe(&link, |_, _, cx| cx.notify()),
            cx.subscribe_in(&link, window, |this, _, Submitted(id), window, cx| {
                this.import(id.clone(), window, cx);
            }),
            cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if matches!(event, FieldEvent::Cancelled) {
                    this.cancel(window, cx);
                }
            }),
        ]);
        self.form = Some(form);
        focus(&field.focus_handle(cx), window, cx);
        cx.notify();
    }

    fn new_form(
        &self,
        kind: Kind,
        texts: [&str; 2],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Form {
        let mut events = Vec::new();
        let mut field = |name: &'static str, text: &str| {
            let field = cx.new(|cx| {
                let mut field = TextField::new("", cx).named(name);
                field.set_text(text.to_string(), cx);
                field
            });
            let on_event =
                cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
                    FieldEvent::Changed => cx.notify(),
                    FieldEvent::Submitted => this.submit(cx),
                    FieldEvent::Cancelled => this.cancel(window, cx),
                });
            events.push(on_event);
            field
        };
        Form {
            kind,
            name: field("Name (optional)", texts[0]),
            description: field("Description (optional)", texts[1]),
            importing: None,
            _events: events,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &self.form {
            match &form.kind {
                Kind::Create(link) => link.update(cx, ArxivImportField::submit),
            }
        }
    }

    /// Closes the form. An import stops at its next step: the paper may still be saved, but
    /// nothing opens, and no project is made unless that had already begun.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.form.take() {
            match form.kind {
                Kind::Create(_) => self.current = self.projects().len(),
            }
        }
        self.take_focus(window, cx);
    }

    /// Fetches a paper, unless it's saved, and makes a new project for it.
    fn import(&mut self, id: ArxivId, window: &mut Window, cx: &mut Context<Self>) {
        let (client, store) = (self.client.clone(), self.store.clone());
        let importing = cx.spawn_in(window, async move |this, cx| {
            let fetched = {
                let store = store.clone();
                let open = async move { load::open(&client, &store, &id.to_string()).await };
                tokio_bridge::spawn(open).await
            };
            let result = match fetched {
                Ok((paper, _)) => {
                    let create = this.update(cx, |this, cx| {
                        let [name, description] = this.form.as_ref()?.texts(cx);
                        let create = async move {
                            let now = load::now();
                            let meta = &paper.meta;
                            store.create_project(meta, &name, &description, now).await
                        };
                        Some(off_thread(create, cx))
                    });
                    let Ok(Some(create)) = create else { return };
                    create.await.map_err(load::LoadError::from)
                }
                Err(e) => Err(e),
            };
            this.update(cx, |this, cx| this.imported(result, cx)).ok();
        });
        if let Some(form) = &mut self.form {
            form.importing = Some(importing);
        }
    }

    fn imported(&mut self, project: Result<String, load::LoadError>, cx: &mut Context<Self>) {
        let Some(Form {
            kind: Kind::Create(link),
            ..
        }) = &self.form
        else {
            return;
        };
        match project {
            Ok(id) => {
                link.update(cx, ArxivImportField::done);
                self.form = None;
                cx.emit(Open(id));
            }
            Err(e) => link.update(cx, |link, cx| link.failed(e.to_string(), cx)),
        }
        cx.notify();
    }

    fn step(&mut self, step: Step, columns: usize, window: &mut Window, cx: &mut Context<Self>) {
        let next = match step {
            Step::Left => self.current.checked_sub(1),
            Step::Right => Some(self.current + 1),
            Step::Up => self.current.checked_sub(columns),
            Step::Down => Some(self.current + columns),
        };
        if let Some(next) = next.filter(|next| *next <= self.projects().len()) {
            self.current = next;
            self.take_focus(window, cx);
        }
    }

    fn open(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some((id, Ok(_))) = self.projects().iter().find(|(other, _)| other == id) {
            cx.emit(Open(id.clone()));
        }
    }

    /// Reads the projects again, and then works out the sizes that aren't known yet.
    fn read(&mut self, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let list = off_thread(async move { store.projects().await }, cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let list = list.await;
            let Ok(unsized_projects) = this.update(cx, |this, cx| this.set_list(list, cx)) else {
                return;
            };
            for id in unsized_projects {
                let sized = this.update(cx, |this, cx| {
                    let (store, id) = (this.store.clone(), id.clone());
                    off_thread(async move { store.refresh_size(&id).await }, cx)
                });
                let Ok(sized) = sized else { return };
                let shown = match sized.await {
                    Ok(info) => this.update(cx, |this, cx| this.set_info(&id, info, cx)),
                    Err(e) => {
                        eprintln!("a project's size isn't known: {e}");
                        Ok(())
                    }
                };
                if shown.is_err() {
                    return;
                }
            }
        }));
    }

    /// Returns the projects whose size isn't known.
    fn set_list(
        &mut self,
        list: Result<Projects, StoreError>,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        // The keyboard stays on its card, or on the tile.
        let current = self.current().to_string();
        let loading = matches!(self.list, List::Loading);
        self.list = match list {
            Ok(projects) => List::Ready(projects),
            Err(e) => List::Failed(e.to_string().into()),
        };
        let last = self.projects().len();
        self.current = match self.index(&current) {
            Some(ix) if !loading => ix,
            _ => self.current.min(last),
        };
        cx.notify();
        let unsized_project = |(id, info): &(String, Result<Info, _>)| {
            matches!(info, Ok(Info { size: None, .. })).then(|| id.clone())
        };
        self.projects().iter().filter_map(unsized_project).collect()
    }

    fn set_info(&mut self, id: &str, new: Info, cx: &mut Context<Self>) {
        if let List::Ready(projects) = &mut self.list
            && let Some((_, Ok(info))) = projects.iter_mut().find(|(other, _)| other == id)
        {
            *info = new;
            cx.notify();
        }
    }
}

#[cfg(test)]
pub mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::tokio_bridge::block_on;

    /// A temporary store with this many projects.
    pub fn store_with(count: u64, name: &str) -> Arc<Store> {
        let (store, first) = crate::saving::tests::new_project(name);
        let id = arxiv::parse_id(&first.info.arxiv_id).unwrap();
        let paper = block_on(store.read(&id)).unwrap();
        if count == 0 {
            block_on(store.trash_project(&first.id)).unwrap();
        }
        for n in 1..count {
            let name = format!("Project {n}");
            block_on(store.create_project(&paper.meta, &name, "", n + 1)).unwrap();
        }
        store
    }

    fn home<'a>(
        count: u64,
        name: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Home>, Arc<Store>, &'a mut VisualTestContext) {
        let store = store_with(count, name);
        let client = Arc::new(Client::new().unwrap());
        let in_home = store.clone();
        let window = cx.add_empty_window();
        let home = window.update(|window, cx| cx.new(|cx| Home::new(client, in_home, window, cx)));
        (home, store, window)
    }

    #[gpui::test]
    fn the_grid_is_never_held_up_by_sizes(cx: &mut TestAppContext) {
        let (home, store, cx) = home(2, "home-sizes", cx);
        home.read_with(cx, |home, _| assert!(matches!(home.list, List::Loading)));
        let mut seen = Vec::new();
        while cx.executor().tick() {
            let lines = home.read_with(cx, |home, _| home.cards().pop().map(|card| card.lines));
            seen.extend(lines.and_then(|mut lines| lines.pop()));
        }
        assert!(seen[0].ends_with("· —"), "{seen:?}");
        assert!(!seen[seen.len() - 1].ends_with("· —"), "{seen:?}");
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    /// Opens the create dialog and submits a link to the paper in the temporary store.
    fn import(home: &Entity<Home>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            home.update(cx, |home, cx| {
                home.run(Command::Open(NEW.into()), window, cx);
                if let Some(Form {
                    kind: Kind::Create(link),
                    ..
                }) = &home.form
                {
                    let field = link.read(cx).field().clone();
                    let url = "https://arxiv.org/pdf/2402.99999v1";
                    field.update(cx, |field, cx| field.set_text(url, cx));
                }
                home.run(Command::Submit, window, cx);
            });
        });
    }

    #[gpui::test]
    fn esc_stops_an_import(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (home, store, cx) = home(0, "home-cancel", cx);
        cx.run_until_parked();
        import(&home, cx);
        cx.update(|window, cx| {
            home.update(cx, |home, cx| {
                assert!(home.form.as_ref().unwrap().importing.is_some());
                home.run(Command::Cancel, window, cx);
                assert_eq!((home.form.is_none(), home.current()), (true, NEW));
            });
        });
        // The fetch runs on the network thread. Nothing waits for it any more.
        block_on(tokio_bridge::spawn(async {}));
        cx.run_until_parked();
        assert!(block_on(store.projects()).unwrap().is_empty());
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn arrow_keys_move_by_cell_and_by_row(cx: &mut TestAppContext) {
        let (home, store, cx) = home(3, "home-steps", cx);
        cx.run_until_parked();
        let steps = [
            (Step::Left, 0),
            (Step::Right, 1),
            (Step::Down, 3),
            (Step::Down, 3),
            (Step::Up, 1),
        ];
        for (step, expected) in steps {
            cx.update(|window, cx| {
                home.update(cx, |home, cx| home.run(Command::Step(step, 2), window, cx));
            });
            assert_eq!(home.read_with(cx, |home, _| home.current), expected);
        }
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }
}
