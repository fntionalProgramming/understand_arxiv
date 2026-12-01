//! Home: a grid of project cards that ends in a "New project" tile. This is its state, for the
//! Mac and the browser. Both send it [`Command`]s; `home_view.rs` draws it on the Mac, and the
//! page (`web/`) does in the browser.

use std::{sync::Arc, time::Duration};

use arxiv::{ArxivId, Client};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Point, ScrollHandle,
    SharedString, Subscription, Task, Window, prelude::*,
};
use project::Info;
use store::{Store, StoreError, Trashed};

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

/// How long Undo is offered after a move to the Trash.
const UNDO: Duration = Duration::from_secs(10);

/// What a card's menu offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Open,
    Rename,
    Details,
    Duplicate,
    ShowInFinder,
    Trash,
}

impl Item {
    pub const ALL: [Item; 6] = [
        Item::Open,
        Item::Rename,
        Item::Details,
        Item::Duplicate,
        Item::ShowInFinder,
        Item::Trash,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Item::Open => "Open",
            Item::Rename => "Rename",
            Item::Details => "Edit details…",
            Item::Duplicate => "Duplicate",
            Item::ShowInFinder => "Show in Finder",
            Item::Trash => "Move to Trash",
        }
    }

    /// A project that can't be read can only be found or moved to the Trash.
    fn works(self, broken: bool) -> bool {
        match self {
            Item::ShowInFinder => cfg!(not(target_family = "wasm")),
            Item::Trash => true,
            _ => !broken,
        }
    }
}

/// The open menu of a card.
pub struct Menu {
    /// The project.
    pub id: String,
    /// Where it was opened; `None` is at the card (from the keyboard).
    pub at: Option<Point<Pixels>>,
    pub items: Vec<Item>,
    /// The item the keyboard is on.
    pub current: usize,
}

/// What the user does on Home. A cell is a project's id, or [`NEW`].
pub enum Command {
    /// The page's keyboard is on this cell.
    #[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
    Focus(String),
    /// Moves by one cell, in a grid with this many columns.
    Step(Step, usize),
    Open(String),
    /// Opens a card's menu, at the cursor if there is one.
    Menu(String, Option<Point<Pixels>>),
    Choose(Item),
    /// Takes the last project out of the Trash again.
    Undo,
    /// "Import paper", "Try again", "Save changes", or Return in a field.
    Submit,
    /// Esc or "Cancel".
    Cancel,
}

/// The "New project" tile.
pub const NEW: &str = "";
/// What Home says when there are no projects.
pub const HELP: &str = "Import an arXiv paper to start your first project";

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
    /// The dialog for a project's details.
    Details(String),
    /// The name on a project's card.
    Rename(String),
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
    menu: Option<Menu>,
    /// `action.undo`: the name of the project that was just moved to the Trash.
    trashed: Option<(String, Trashed)>,
    /// Takes the Undo button away.
    undo_ends: Option<Task<()>>,
    pub undo_focus: FocusHandle,
    /// The "…" button of the current card.
    pub more: FocusHandle,
    /// `action.failed`, or `dialog.error` while a project's details are open.
    failed: Option<SharedString>,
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
            menu: None,
            trashed: None,
            undo_ends: None,
            undo_focus: cx.focus_handle().tab_stop(true),
            more: cx.focus_handle().tab_stop(true),
            failed: None,
        };
        home.show(window, cx);
        home
    }

    /// Starts Home again, with the projects as they are now.
    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list = List::Loading;
        self.current = 0;
        self.form = None;
        self.menu = None;
        self.failed = None;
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

    pub fn has_dialog(&self) -> bool {
        let form = self.form.as_ref();
        form.is_some_and(|form| !matches!(form.kind, Kind::Rename(_)))
    }

    pub fn menu(&self) -> Option<&Menu> {
        self.menu.as_ref()
    }

    pub fn failed(&self) -> Option<&SharedString> {
        self.failed.as_ref()
    }

    /// The project that Undo takes out of the Trash.
    pub fn trashed(&self) -> Option<&str> {
        self.trashed.as_ref().map(|(name, _)| name.as_str())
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
            Command::Menu(id, at) => self.open_menu(id, at, window, cx),
            Command::Choose(item) => self.choose(item, window, cx),
            Command::Undo => self.undo(window, cx),
            Command::Submit => self.submit(window, cx),
            Command::Cancel => self.cancel(window, cx),
        }
    }

    /// Opens the create dialog, unless one is open.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_dialog() {
            return;
        }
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
        self.menu = None;
        self.failed = None;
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
                    FieldEvent::Submitted => this.submit(window, cx),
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

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let id = match &form.kind {
            Kind::Create(link) => return link.update(cx, ArxivImportField::submit),
            Kind::Details(id) | Kind::Rename(id) => id.clone(),
        };
        let [name, description] = form.texts(cx);
        let (store, project) = (self.store.clone(), id.clone());
        let save = async move {
            let change = |info: &mut Info| {
                info.name = if name.is_empty() {
                    info.title.clone()
                } else {
                    name
                };
                info.description = description;
            };
            store.update_project(&project, change).await
        };
        let save = off_thread(save, cx);
        self.change(save, window, cx, move |this, info, window, cx| {
            let Some(info) = info else { return };
            this.set_info(&id, info, cx);
            if let Some(Form {
                kind: Kind::Details(open) | Kind::Rename(open),
                ..
            }) = &this.form
                && *open == id
            {
                this.cancel(window, cx);
            }
        });
    }

    /// Closes the menu or the form. An import stops at its next step: the paper may still be saved, but
    /// nothing opens, and no project is made unless that had already begun.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_none()
            && let Some(form) = self.form.take()
        {
            self.failed = None;
            if matches!(form.kind, Kind::Create(_)) {
                self.current = self.projects().len();
            }
        }
        self.take_focus(window, cx);
    }

    fn open_menu(
        &mut self,
        id: String,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((ix, (_, info))) = (self.projects().iter().enumerate()).find(|(_, p)| p.0 == id)
        else {
            return;
        };
        let broken = info.is_err();
        let items = Item::ALL.into_iter().filter(|item| item.works(broken));
        self.menu = Some(Menu {
            id,
            at,
            items: items.collect(),
            current: 0,
        });
        self.form = None;
        self.current = ix;
        self.take_focus(window, cx);
    }

    /// Does what one of the open menu's items says.
    fn choose(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.menu.take().map(|menu| menu.id) else {
            return;
        };
        self.take_focus(window, cx);
        let project = self.projects().iter().find(|project| project.0 == id);
        let info = project.and_then(|(_, info)| info.as_ref().ok()).cloned();
        let store = self.store.clone();
        match (item, info) {
            (Item::Open, _) => self.open(&id, cx),
            (Item::Rename, Some(info)) => self.edit(Kind::Rename(id), &info, window, cx),
            (Item::Details, Some(info)) => self.edit(Kind::Details(id), &info, window, cx),
            (Item::Rename | Item::Details, None) => {}
            (Item::Duplicate, _) => {
                let copy = async move { store.duplicate_project(&id, load::now()).await };
                let copy = off_thread(copy, cx);
                self.change(copy, window, cx, |_, _, _, _| {});
            }
            (Item::ShowInFinder, _) => {
                // Without the slash at the end.
                let folder: std::path::PathBuf = store.project_folder(&id).components().collect();
                cx.reveal_path(&folder);
            }
            (Item::Trash, info) => {
                let name = info.map_or_else(|| id.clone(), |info| info.name);
                let project = id.clone();
                let trash = off_thread(async move { store.trash_project(&project).await }, cx);
                self.change(trash, window, cx, move |this, trashed, window, cx| {
                    let Some(trashed) = trashed else { return };
                    if let List::Ready(projects) = &mut this.list {
                        projects.retain(|(other, _)| *other != id);
                    }
                    this.offer_undo(name, trashed, window, cx);
                });
            }
        }
    }

    /// Opens a form with a project's name and description.
    fn edit(&mut self, kind: Kind, info: &Info, window: &mut Window, cx: &mut Context<Self>) {
        let texts = [info.name.as_str(), info.description.as_str()];
        let form = self.new_form(kind, texts, window, cx);
        focus(&form.name.focus_handle(cx), window, cx);
        self.form = Some(form);
        self.failed = None;
        cx.notify();
    }

    fn offer_undo(
        &mut self,
        name: String,
        trashed: Trashed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.trashed = Some((name, trashed));
        self.undo_ends = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(UNDO).await;
            this.update_in(cx, |this, window, cx| {
                this.trashed = None;
                if this.undo_focus.is_focused(window) {
                    this.take_focus(window, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, trashed)) = self.trashed.take() else {
            return;
        };
        self.take_focus(window, cx);
        let (store, again) = (self.store.clone(), trashed.clone());
        let restore = off_thread(async move { store.restore_project(&trashed).await }, cx);
        self.change(restore, window, cx, |this, restored, window, cx| {
            if restored.is_none() && this.trashed.is_none() {
                this.offer_undo(name, again, window, cx);
            }
        });
    }

    /// Waits for a change to a project. `done` gets its result, or `None` after showing why it
    /// failed. Then the projects are read again.
    fn change<T: 'static>(
        &mut self,
        change: impl Future<Output = Result<T, StoreError>> + 'static,
        window: &Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Option<T>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.failed = None;
        cx.notify();
        let change = cx.spawn_in(window, async move |this, cx| {
            let result = change.await;
            this.update_in(cx, |this, window, cx| {
                if let Err(e) = &result {
                    this.failed = Some(e.to_string().into());
                }
                done(this, result.ok(), window, cx);
                this.read(cx);
                cx.notify();
            })
            .ok();
        });
        change.detach();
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
        if self.form.is_some() {
            return;
        }
        if let Some(menu) = &mut self.menu {
            let last = menu.items.len() - 1;
            match step {
                Step::Up => menu.current = menu.current.saturating_sub(1),
                Step::Down => menu.current = last.min(menu.current + 1),
                Step::Left | Step::Right => {}
            }
            return cx.notify();
        }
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
            self.form = None;
            self.menu = None;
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

    fn choose(home: &Entity<Home>, item: Item, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            home.update(cx, |home, cx| {
                home.run(Command::Menu(home.current().into(), None), window, cx);
                home.run(Command::Choose(item), window, cx);
            });
        });
        cx.run_until_parked();
    }

    fn names(home: &Entity<Home>, cx: &VisualTestContext) -> Vec<String> {
        home.read_with(cx, |home, _| {
            home.cards().into_iter().map(|card| card.name).collect()
        })
    }

    #[gpui::test]
    fn the_menu_renames_edits_and_duplicates(cx: &mut TestAppContext) {
        let (home, store, cx) = home(1, "home-menu", cx);
        cx.run_until_parked();
        for (item, name) in [(Item::Rename, "Renamed"), (Item::Details, "Edited")] {
            choose(&home, item, cx);
            cx.update(|window, cx| {
                home.update(cx, |home, cx| {
                    let form = home.form.as_ref().unwrap();
                    form.name.update(cx, |field, cx| field.set_text(name, cx));
                    let text = format!("{name} text");
                    (form.description).update(cx, |field, cx| field.set_text(text, cx));
                    home.run(Command::Submit, window, cx);
                });
            });
            cx.run_until_parked();
            assert_eq!(names(&home, cx), [name]);
            assert!(home.read_with(cx, |home, _| home.form.is_none()));
        }
        choose(&home, Item::Duplicate, cx);
        assert_eq!(names(&home, cx).len(), 2);
        let projects = block_on(store.projects()).unwrap();
        for (_, info) in projects {
            assert_eq!(info.unwrap().description, "Edited text");
        }
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn a_failed_move_is_shown_and_undo_ends_after_10_s(cx: &mut TestAppContext) {
        let (home, store, cx) = home(2, "home-trash", cx);
        cx.run_until_parked();
        // A file where the trash folder would go.
        let trash = store.cache().root().join("v1/trash");
        std::fs::write(&trash, "").unwrap();
        choose(&home, Item::Trash, cx);
        assert_eq!(names(&home, cx).len(), 2);
        assert!(home.read_with(cx, |home, _| home.failed.is_some()
            && home.trashed.is_none()));

        std::fs::remove_file(&trash).unwrap();
        choose(&home, Item::Trash, cx);
        assert_eq!(names(&home, cx).len(), 1);
        assert!(home.read_with(cx, |home, _| home.failed.is_none()
            && home.trashed.is_some()));
        cx.executor().advance_clock(UNDO);
        cx.run_until_parked();
        assert!(home.read_with(cx, |home, _| home.trashed.is_none()));
        assert_eq!(std::fs::read_dir(trash).unwrap().count(), 1);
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
