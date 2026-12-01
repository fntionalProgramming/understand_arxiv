//! Saving the open project: autosave, retries, and changes made to its file by other programs.

use std::{sync::Arc, time::Duration};

use gpui::{App, Context, Entity, EventEmitter, Subscription, Task, prelude::*};
use project::{ProjectDoc, ViewState};
use store::{Project, Store, StoreError, WorkStamp};

/// How long after an edit the project is saved, at the latest.
const AUTOSAVE: Duration = Duration::from_secs(1);
/// How long after each failure in a row the next try comes; the last one repeats.
const RETRIES: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(30),
];
/// How long "Saved" is shown.
const SAVED: Duration = Duration::from_secs(2);

/// What the bar says about the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Edited,
    Saving,
    Saved,
    Failed,
    /// Another program changed the file, and there are unsaved edits.
    Conflict,
}

/// Whether the project can close without losing anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    Ready,
    /// Something has to be saved first.
    Wait,
    /// Saving failed, or there's a conflict: the user has to choose.
    Blocked,
}

/// The id and the plain text of each of the paper's blocks, to quote marked text from.
pub type Texts = Arc<Vec<(String, String)>>;

pub struct OpenProject {
    id: String,
    name: String,
    store: Arc<Store>,
    texts: Texts,
    doc: Entity<ProjectDoc>,
    /// The version of `doc` when it was last looked at.
    seen: u64,
    /// The `document.json` that was last read or written.
    on_disk: WorkStamp,
    view: ViewState,
    saved_view: ViewState,
    /// The one read or write under way. The next one starts only after it.
    running: Option<Task<()>>,
    saving: bool,
    /// Save whatever isn't saved yet, as soon as nothing is running.
    wanted: bool,
    /// The file has to be checked before anything else is written.
    check: bool,
    /// Nothing is written until the user has chosen which version to keep.
    conflict: bool,
    failures: usize,
    error: String,
    /// The next autosave or retry.
    timer: Option<Task<()>>,
    /// Shows "Saved" until it ends.
    just_saved: Option<Task<()>>,
    _edits: Subscription,
}

/// The work was read again from disk, because another program changed it.
pub struct Reloaded;

impl EventEmitter<Reloaded> for OpenProject {}

impl OpenProject {
    pub fn new(project: Project, store: Arc<Store>, cx: &mut Context<Self>) -> Self {
        let doc = cx.new(|_| ProjectDoc::new(project.work));
        Self {
            _edits: cx.observe(&doc, |this, _, cx| this.changed(cx)),
            id: project.id,
            name: project.info.name,
            store,
            texts: Texts::default(),
            doc,
            seen: 0,
            on_disk: project.on_disk,
            saved_view: project.view.clone(),
            view: project.view,
            running: None,
            saving: false,
            wanted: false,
            check: false,
            conflict: false,
            failures: 0,
            error: String::new(),
            timer: None,
            just_saved: None,
        }
    }

    pub fn with_texts(mut self, texts: Texts) -> Self {
        self.texts = texts;
        self
    }

    pub fn doc(&self) -> &Entity<ProjectDoc> {
        &self.doc
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Why the last save failed.
    pub fn error(&self) -> &str {
        &self.error
    }

    pub fn status(&self, cx: &App) -> Status {
        match self.doc.read(cx).is_dirty() {
            _ if self.conflict => Status::Conflict,
            _ if self.saving => Status::Saving,
            true if self.failures > 0 => Status::Failed,
            true => Status::Edited,
            false if self.just_saved.is_some() => Status::Saved,
            false => Status::Idle,
        }
    }

    pub fn closing(&self, cx: &App) -> Closing {
        let dirty = self.doc.read(cx).is_dirty();
        if self.running.is_some() {
            Closing::Wait
        } else if self.conflict || (dirty && self.failures > 0) {
            Closing::Blocked
        } else if dirty || (self.view != self.saved_view && self.failures == 0) {
            Closing::Wait
        } else {
            Closing::Ready
        }
    }

    /// The view was scrolled, zoomed and so on. This never makes the project dirty.
    pub fn set_view(&mut self, view: ViewState, cx: &mut Context<Self>) {
        self.view = view;
        if self.view != self.saved_view && self.timer.is_none() {
            self.save_after(AUTOSAVE, cx);
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        let doc = self.doc.read(cx);
        let edited = std::mem::replace(&mut self.seen, doc.version()) != doc.version();
        // Another edit doesn't start the wait again, so typing without a pause is saved too.
        if edited && doc.is_dirty() && self.timer.is_none() {
            self.save_after(AUTOSAVE, cx);
        }
        cx.notify();
    }

    fn save_after(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| this.save_now(cx)).ok();
        }));
    }

    /// Saves everything that isn't saved yet.
    pub fn save_now(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        self.wanted = true;
        self.next(cx);
    }

    /// Checks whether another program changed the project (the window is in front again).
    pub fn check_disk(&mut self, cx: &mut Context<Self>) {
        self.check = true;
        self.next(cx);
    }

    /// Starts the next read or write, unless one is running or the user has to choose first.
    fn next(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() || self.conflict {
            return;
        }
        let dirty = self.doc.read(cx).is_dirty();
        if self.check {
            self.start_check(cx);
        } else if self.wanted && dirty {
            self.start_save(cx);
        } else if self.wanted && self.view != self.saved_view {
            self.start_save_view(cx);
        } else {
            self.wanted = false;
            if self.timer.is_none() && (dirty || self.view != self.saved_view) {
                self.save_after(AUTOSAVE, cx);
            }
        }
        cx.notify();
    }

    fn start_save(&mut self, cx: &mut Context<Self>) {
        let doc = self.doc.read(cx);
        let (version, work) = (doc.version(), doc.work().clone());
        let (store, id) = (self.store.clone(), self.id.clone());
        let texts = self.texts.clone();
        let save = off_thread(
            async move {
                let on_disk = store.write_work(&id, &work).await?;
                // Claude Code, which reads them, needs the Mac app.
                if cfg!(not(target_family = "wasm"))
                    && let Err(e) = store.write_notes(&id, &texts).await
                {
                    eprintln!("the notes for Claude Code weren't updated: {e}");
                }
                if let Err(e) = store.refresh_size(&id).await {
                    eprintln!("the project's size wasn't updated: {e}");
                }
                Ok(on_disk)
            },
            cx,
        );
        self.saving = true;
        self.run(save, cx, move |this, on_disk, cx| {
            this.on_disk = on_disk;
            this.doc.update(cx, |doc, cx| {
                // Not the current version: there may have been edits during the save.
                doc.saved(version);
                cx.notify();
            });
            this.just_saved = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SAVED).await;
                this.update(cx, |this, cx| {
                    this.just_saved = None;
                    cx.notify();
                })
                .ok();
            }));
        });
    }

    fn start_save_view(&mut self, cx: &mut Context<Self>) {
        self.saved_view = self.view.clone();
        let (store, id, view) = (self.store.clone(), self.id.clone(), self.view.clone());
        let save = off_thread(
            async move {
                // It isn't the user's work, so this isn't worth a message or a retry.
                if let Err(e) = store.write_view(&id, &view).await {
                    eprintln!("the view wasn't saved: {e}");
                }
                Ok(())
            },
            cx,
        );
        self.run(save, cx, |_, _, _| {});
    }

    fn start_check(&mut self, cx: &mut Context<Self>) {
        let (store, id) = (self.store.clone(), self.id.clone());
        let known = self.on_disk.clone();
        let check = off_thread(async move { store.changed_work(&id, &known).await }, cx);
        self.run(check, cx, |this, changed, cx| {
            this.check = false;
            let Some((work, on_disk)) = changed else {
                return;
            };
            if this.doc.read(cx).is_dirty() {
                this.conflict = true;
                this.doc.update(cx, |doc, _| doc.disk_changed());
            } else {
                this.load(ProjectDoc::new(work), on_disk, cx);
            }
        });
    }

    fn load(&mut self, loaded: ProjectDoc, on_disk: WorkStamp, cx: &mut Context<Self>) {
        self.on_disk = on_disk;
        self.doc.update(cx, |doc, cx| {
            *doc = loaded;
            cx.notify();
        });
        cx.emit(Reloaded);
    }

    /// Ends a conflict by saving the project as it is here.
    pub fn keep_mine(&mut self, cx: &mut Context<Self>) {
        if self.conflict && self.running.is_none() {
            self.conflict = false;
            // The user has chosen, so the file isn't looked at again before it's overwritten.
            self.check = false;
            self.save_now(cx);
        }
    }

    /// Ends a conflict by loading the project as the other program left it.
    pub fn load_from_disk(&mut self, cx: &mut Context<Self>) {
        if !self.conflict || self.running.is_some() {
            return;
        }
        let (store, id) = (self.store.clone(), self.id.clone());
        let read = off_thread(async move { store.read_work(&id).await }, cx);
        self.run(read, cx, |this, (work, on_disk), cx| {
            this.conflict = false;
            this.load(ProjectDoc::new(work), on_disk, cx);
        });
        cx.notify();
    }

    /// Waits for `job`. If it worked, calls `done`; if not, tries again later.
    fn run<T: 'static>(
        &mut self,
        job: impl Future<Output = Result<T, StoreError>> + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        self.running = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                this.running = None;
                let saved = std::mem::take(&mut this.saving);
                match result {
                    Ok(value) => {
                        done(this, value, cx);
                        // A check that worked doesn't mean that saving works again.
                        if saved || !this.doc.read(cx).is_dirty() {
                            this.failures = 0;
                        }
                        this.next(cx);
                    }
                    Err(e) => {
                        this.error = e.to_string();
                        this.wanted = false;
                        let wait = RETRIES[this.failures.min(RETRIES.len() - 1)];
                        this.failures += 1;
                        this.save_after(wait, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }
}

/// File work, away from the UI thread.
#[cfg(not(target_family = "wasm"))]
pub fn off_thread<T: Send + 'static>(
    job: impl Future<Output = T> + Send + 'static,
    cx: &App,
) -> Task<T> {
    cx.background_spawn(job)
}

/// The browser's storage doesn't block.
#[cfg(target_family = "wasm")]
pub fn off_thread<F: Future>(job: F, _: &App) -> F {
    job
}

#[cfg(test)]
pub mod tests {
    use std::{fs, path::PathBuf};

    use document::{Anchor, Annotation, Color, Mark};
    use gpui::TestAppContext;
    use project::Work;

    use super::*;
    use crate::tokio_bridge::block_on;

    /// A new project for a saved paper, in a temporary store.
    pub fn new_project(name: &str) -> (Arc<Store>, Project) {
        let dir = std::env::temp_dir().join(format!("arxiv-saving-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Arc::new(Store::at(dir));
        let meta = arxiv::Metadata {
            id: arxiv::parse_id("2402.99999v1").unwrap(),
            title: "Saved".into(),
            authors: vec![],
            abstract_text: String::new(),
            categories: vec![],
            published: String::new(),
            updated: String::new(),
        };
        let paper = store::Paper {
            meta: meta.clone(),
            doc: document::Document::default(),
        };
        let project = block_on(async {
            store.write(&paper).await.unwrap();
            let id = store.create_project(&meta, "", "", 1).await.unwrap();
            store.read_project(&id).await.unwrap()
        });
        (store, project)
    }

    pub fn edit(project: &Entity<OpenProject>, cx: &mut TestAppContext) {
        let at = |offset| Anchor {
            block: "S1.p1".into(),
            offset,
        };
        let annotation = Annotation {
            id: 0,
            from: at(0),
            to: at(4),
            mark: Mark::Highlight,
            color: Color::Yellow,
            note: None,
            question: None,
        };
        let doc = project.read_with(cx, |project, _| project.doc.clone());
        doc.update(cx, |doc, cx| {
            doc.add(annotation);
            cx.notify();
        });
        cx.run_until_parked();
    }

    /// How many annotations are in memory and on disk.
    fn counts(project: &Entity<OpenProject>, cx: &TestAppContext) -> (usize, usize) {
        project.read_with(cx, |project, cx| {
            let (work, _) = block_on(project.store.read_work(&project.id)).unwrap();
            let doc = project.doc.read(cx);
            (doc.annotations().len(), work.annotations.len())
        })
    }

    fn status(project: &Entity<OpenProject>, cx: &TestAppContext) -> Status {
        project.read_with(cx, |project, cx| project.status(cx))
    }

    fn wait(cx: &TestAppContext, seconds: u64) {
        cx.executor().advance_clock(Duration::from_secs(seconds));
        cx.run_until_parked();
    }

    /// A folder with the name of the temporary file, which makes every save fail.
    pub fn block_saves(store: &Store, id: &str) -> PathBuf {
        let path = store.project_folder(id).join("document.json.tmp");
        fs::create_dir(&path).unwrap();
        path
    }

    #[gpui::test]
    fn an_edit_is_saved_after_a_second(cx: &mut TestAppContext) {
        let (store, project) = new_project("autosave");
        let (root, id) = (store.cache().root().to_path_buf(), project.id.clone());
        let texts = Arc::new(vec![("S1.p1".to_string(), "Attention".to_string())]);
        let project = cx.new(|cx| OpenProject::new(project, store.clone(), cx).with_texts(texts));
        edit(&project, cx);
        assert_eq!(status(&project, cx), Status::Edited);
        assert_eq!(counts(&project, cx), (1, 0));

        wait(cx, 1);
        assert_eq!(status(&project, cx), Status::Saved);
        let info = block_on(store.read_project(&id)).unwrap().info;
        assert!(info.size.is_some(), "the size is updated with each save");
        let notes = fs::read_to_string(store.project_folder(&id).join("notes.md")).unwrap();
        assert!(notes.contains("> Atte\n"), "{notes}");
        // Nothing closes the project, as when the app is force-quit, and the edit is there.
        assert_eq!(counts(&project, cx), (1, 1));
        wait(cx, 2);
        assert_eq!(status(&project, cx), Status::Idle);

        // A save works without them too.
        let notes = store.project_folder(&id).join("notes.md");
        fs::remove_file(&notes).unwrap();
        fs::create_dir(&notes).unwrap();
        edit(&project, cx);
        wait(cx, 1);
        assert_eq!(status(&project, cx), Status::Saved);
        assert_eq!(counts(&project, cx), (2, 2));
        fs::remove_dir_all(root).unwrap();
    }

    #[gpui::test]
    fn editing_without_a_pause_is_saved_every_second(cx: &mut TestAppContext) {
        let (store, project) = new_project("steady");
        let project = cx.new(|cx| OpenProject::new(project, store.clone(), cx));
        for _ in 0..4 {
            edit(&project, cx);
            cx.executor().advance_clock(Duration::from_millis(600));
            cx.run_until_parked();
        }
        let (memory, disk) = counts(&project, cx);
        assert!(memory == 4 && disk >= 2, "{disk} of {memory} edits saved");
        fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn a_failed_save_keeps_the_edits_and_is_tried_again(cx: &mut TestAppContext) {
        let (store, project) = new_project("failed");
        let blocked = block_saves(&store, &project.id);
        let project = cx.new(|cx| OpenProject::new(project, store.clone(), cx));
        edit(&project, cx);
        // The first try after 1 s, then again after 1 s and after 5 s.
        for seconds in [1, 1, 5] {
            wait(cx, seconds);
            assert_eq!(status(&project, cx), Status::Failed);
            assert_eq!(counts(&project, cx), (1, 0));
        }
        fs::remove_dir(blocked).unwrap();
        wait(cx, 29);
        assert_eq!(status(&project, cx), Status::Failed);
        wait(cx, 1);
        assert_eq!(status(&project, cx), Status::Saved);
        assert_eq!(counts(&project, cx), (1, 1));
        fs::remove_dir_all(store.cache().root()).unwrap();
    }

    /// Writes an empty document, as another program, with a new date.
    fn change_on_disk(store: &Store, id: &str) {
        let path = store.project_folder(id).join("document.json");
        fs::write(&path, r#"{"annotations": []}"#).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        file.set_modified(later).unwrap();
    }

    #[gpui::test]
    fn a_changed_file_is_loaded_or_not_overwritten(cx: &mut TestAppContext) {
        let (store, project) = new_project("conflict");
        let id = project.id.clone();
        let project = cx.new(|cx| OpenProject::new(project, store.clone(), cx));
        let check = |cx: &mut TestAppContext| {
            change_on_disk(&store, &id);
            project.update(cx, OpenProject::check_disk);
            cx.run_until_parked();
        };
        edit(&project, cx);
        wait(cx, 3);
        check(cx);
        assert_eq!(counts(&project, cx), (0, 0), "nothing unsaved: loaded");
        assert_eq!(status(&project, cx), Status::Idle);

        // Nothing writes to the file while there's a conflict.
        edit(&project, cx);
        check(cx);
        wait(cx, 60);
        project.update(cx, OpenProject::save_now);
        wait(cx, 1);
        assert_eq!(status(&project, cx), Status::Conflict);
        assert_eq!(counts(&project, cx), (1, 0));
        project.update(cx, OpenProject::keep_mine);
        cx.run_until_parked();
        assert_eq!(status(&project, cx), Status::Saved);
        assert_eq!(counts(&project, cx), (1, 1));

        edit(&project, cx);
        check(cx);
        assert_eq!(status(&project, cx), Status::Conflict);
        project.update(cx, OpenProject::load_from_disk);
        cx.run_until_parked();
        assert_eq!(counts(&project, cx), (0, 0));
        assert_eq!(project.read_with(cx, |p, cx| p.closing(cx)), Closing::Ready);
        assert_eq!(block_on(store.read_work(&id)).unwrap().0, Work::default());
        fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn keep_mine_saves_after_another_look_at_the_file(cx: &mut TestAppContext) {
        let (store, project) = new_project("keep-mine");
        let id = project.id.clone();
        let project = cx.new(|cx| OpenProject::new(project, store.clone(), cx));
        edit(&project, cx);
        change_on_disk(&store, &id);
        // The second time, the window comes back during the conflict.
        for _ in 0..2 {
            project.update(cx, OpenProject::check_disk);
            cx.run_until_parked();
            assert_eq!(status(&project, cx), Status::Conflict);
        }
        project.update(cx, OpenProject::keep_mine);
        cx.run_until_parked();
        assert_eq!(status(&project, cx), Status::Saved);
        assert_eq!(counts(&project, cx), (1, 1));
        fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[gpui::test]
    fn a_failed_save_is_still_shown_after_a_check(cx: &mut TestAppContext) {
        let (store, project) = new_project("failed-check");
        block_saves(&store, &project.id);
        let project = cx.new(|cx| OpenProject::new(project, store.clone(), cx));
        edit(&project, cx);
        wait(cx, 1);
        assert_eq!(status(&project, cx), Status::Failed);
        project.update(cx, OpenProject::check_disk);
        cx.run_until_parked();
        assert_eq!(status(&project, cx), Status::Failed);
        fs::remove_dir_all(store.cache().root()).unwrap();
    }
}
