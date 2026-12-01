//! Projects: one folder each, under these keys. The other files hold everything before
//! `project.json` is written, so a folder without it is an unfinished copy, not a project.
//!
//! ```text
//! projects/<id>/project.json       name, description, last opened, size
//! projects/<id>/document.json      the user's work
//! projects/<id>/view.json          zoom, scroll, open panels
//! projects/<id>/CLAUDE.md          what Claude Code reads (see `context.rs`), and:
//! projects/<id>/notes.md           the marks and notes
//! projects/<id>/qa-history.md      the questions and answers
//! projects/<id>/assets/<number>    the images on the canvas (see `images.rs`)
//! projects/<id>/papers/…           its own copy of the paper, laid out like papers/
//! ```
//!
//! A project whose files can't be read is never written to.

use std::{fs, io, path::PathBuf};

use arxiv::{ArxivId, Metadata};
use project::{Info, ViewState, Work};
use serde::{Serialize, de::DeserializeOwned};

use crate::{Store, StoreError, cache::Stamp, paper_key, stem};

const INFO: &str = "project.json";
const WORK: &str = "document.json";
const VIEW: &str = "view.json";

/// A project as it was read.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub id: String,
    pub info: Info,
    pub work: Work,
    pub on_disk: WorkStamp,
    pub view: ViewState,
}

/// Which `document.json` was last read or written: its date on the Mac, its contents in the
/// browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkStamp(Stamp);

/// A project that was moved to the Trash, for Undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trashed {
    id: String,
    /// Where it is in the Mac's Trash; `None` if it's under `trash/`.
    place: Option<PathBuf>,
}

/// The folder of a project, or the file `name` in it.
pub(crate) fn key(id: &str, name: &str) -> String {
    format!("projects/{id}/{name}")
}

impl Store {
    /// The project's own copy of its paper. Writing to it fails once the project is gone.
    pub fn project_papers(&self, id: &str) -> Store {
        Store {
            project: Some(id.into()),
            ..self.clone()
        }
    }

    /// Where the project is on the Mac.
    pub fn project_folder(&self, id: &str) -> PathBuf {
        self.cache.path(&key(id, ""))
    }

    /// Every project's id, with its details or why it can't be opened; the last opened first.
    pub async fn projects(&self) -> Result<Vec<(String, Result<Info, StoreError>)>, StoreError> {
        let mut projects = Vec::new();
        for id in self.project_ids().await? {
            let info = self.read_project(&id).await.map(|project| project.info);
            projects.push((id, info));
        }
        projects.sort_by_key(|(_, info)| {
            std::cmp::Reverse(info.as_ref().map_or(0, |info| info.last_opened))
        });
        Ok(projects)
    }

    async fn project_ids(&self) -> Result<Vec<String>, StoreError> {
        let keys = self.cache.keys("projects/").await?;
        let id = |key: &String| {
            let id = key.strip_prefix("projects/")?.strip_suffix(INFO)?;
            let id = id.strip_suffix('/')?;
            (!id.contains('/')).then(|| id.to_string())
        };
        Ok(keys.iter().filter_map(id).collect())
    }

    /// The most recently opened project for exactly this version of a paper. Its work may still
    /// turn out to be unreadable.
    pub async fn latest_project(&self, paper: &ArxivId) -> Result<Option<String>, StoreError> {
        let mut latest = None;
        for id in self.project_ids().await? {
            if let Ok(info) = self.read_json::<Info>(&key(&id, INFO)).await
                && info.arxiv_id == paper.to_string()
            {
                latest = latest.max(Some((info.last_opened, id)));
            }
        }
        Ok(latest.map(|(_, id)| id))
    }

    pub async fn read_project(&self, id: &str) -> Result<Project, StoreError> {
        let info = self.read_json(&key(id, INFO)).await?;
        let (work, on_disk) = self.read_work(id).await?;
        let view = if self.cache.has(&key(id, VIEW)).await {
            self.read_json(&key(id, VIEW)).await?
        } else {
            ViewState::default()
        };
        Ok(Project {
            id: id.into(),
            info,
            work,
            on_disk,
            view,
        })
    }

    /// Makes a project for a paper that is in `papers/`, from a copy of it. An empty `name`
    /// becomes the paper's title. Returns the new project's id. `now` is in ms since 1970.
    pub async fn create_project(
        &self,
        paper: &Metadata,
        name: &str,
        description: &str,
        now: u64,
    ) -> Result<String, StoreError> {
        let _lock = self.lock.lock().await;
        let id = self.new_id(&stem(&paper.id), now).await?;
        let mut files = self
            .cache
            .keys(&format!("papers/{}/", stem(&paper.id)))
            .await?;
        files.push(paper_key(&paper.id));
        for file in files {
            self.cache.copy(&file, &key(&id, &file)).await?;
        }
        self.write_json(&key(&id, WORK), &Work::default()).await?;
        let name = if name.is_empty() { &paper.title } else { name };
        let info = Info {
            name: name.into(),
            description: description.into(),
            title: paper.title.clone(),
            arxiv_id: paper.id.to_string(),
            last_opened: now,
            size: None,
            claude_started: false,
        };
        self.write_json(&key(&id, INFO), &info).await?;
        Ok(id)
    }

    /// An id that no project or unfinished copy has.
    async fn new_id(&self, stem: &str, mut now: u64) -> Result<String, StoreError> {
        loop {
            let id = format!("{stem}-{now}");
            if self.cache.keys(&key(&id, "")).await?.is_empty() {
                return Ok(id);
            }
            now += 1;
        }
    }

    /// Changes a project's details (its name, description or last opened date).
    pub async fn update_project(
        &self,
        id: &str,
        change: impl FnOnce(&mut Info),
    ) -> Result<Info, StoreError> {
        let _lock = self.lock.lock().await;
        self.change_info(id, change).await
    }

    /// Computes the size of a project's folder and keeps it in the project's details.
    pub async fn refresh_size(&self, id: &str) -> Result<Info, StoreError> {
        let _lock = self.lock.lock().await;
        let size = self.cache.size(&key(id, "")).await?;
        self.change_info(id, |info| info.size = Some(size)).await
    }

    async fn change_info(
        &self,
        id: &str,
        change: impl FnOnce(&mut Info),
    ) -> Result<Info, StoreError> {
        // Reads the other files too, because nothing is written if one of them is unreadable.
        let before = self.read_project(id).await?.info;
        let mut info = before.clone();
        change(&mut info);
        if info != before {
            self.write_json(&key(id, INFO), &info).await?;
        }
        Ok(info)
    }

    /// Copies a project, named "… copy". Returns the copy's id.
    pub async fn duplicate_project(&self, id: &str, now: u64) -> Result<String, StoreError> {
        let _lock = self.lock.lock().await;
        let mut info = self.read_project(id).await?.info;
        info.name.push_str(" copy");
        info.claude_started = false;
        let copy = self.new_id(&info.arxiv_id.replace('/', "_"), now).await?;
        let from = key(id, "");
        for file in self.cache.keys(&from).await? {
            let name = &file[from.len()..];
            if name != INFO {
                self.cache.copy(&file, &key(&copy, name)).await?;
            }
        }
        self.write_json(&key(&copy, INFO), &info).await?;
        Ok(copy)
    }

    /// Moves a project to the Mac's Trash, or to `trash/` in the browser and in tests.
    pub async fn trash_project(&self, id: &str) -> Result<Trashed, StoreError> {
        let _lock = self.lock.lock().await;
        self.check_exists(id).await?;
        let place = if self.system_trash {
            let moved = move_to_trash(self.project_folder(id));
            Some(moved.map_err(|source| StoreError::Cache {
                key: key(id, ""),
                source,
            })?)
        } else {
            self.move_all(&key(id, ""), &format!("trash/{id}/")).await?;
            None
        };
        let id = id.into();
        Ok(Trashed { id, place })
    }

    /// Undoes [`trash_project`](Self::trash_project).
    pub async fn restore_project(&self, trashed: &Trashed) -> Result<(), StoreError> {
        let _lock = self.lock.lock().await;
        let folder = key(&trashed.id, "");
        match &trashed.place {
            // Fails if the folder is there again.
            Some(place) => {
                fs::rename(place, self.cache.path(&folder)).map_err(|source| StoreError::Cache {
                    key: folder,
                    source,
                })
            }
            None => {
                self.move_all(&format!("trash/{}/", trashed.id), &folder)
                    .await
            }
        }
    }

    /// Copies everything, `project.json` last, and only then removes the originals.
    async fn move_all(&self, from: &str, to: &str) -> Result<(), StoreError> {
        let mut files = self.cache.keys(from).await?;
        files.sort_by_key(|file| file[from.len()..] == *INFO);
        for file in files {
            let copy = format!("{to}{}", &file[from.len()..]);
            self.cache.copy(&file, &copy).await?;
        }
        self.cache.remove_all(from).await
    }

    /// The project's work, and which file it came from.
    pub async fn read_work(&self, id: &str) -> Result<(Work, WorkStamp), StoreError> {
        let key = key(id, WORK);
        // Before the contents: a change between the two is then noticed later, not missed.
        let on_disk = WorkStamp(self.cache.stamp(&key).await?);
        Ok((self.read_json(&key).await?, on_disk))
    }

    /// The project's work, if anyone changed the file since it was `known`.
    pub async fn changed_work(
        &self,
        id: &str,
        known: &WorkStamp,
    ) -> Result<Option<(Work, WorkStamp)>, StoreError> {
        if self.cache.stamp(&key(id, WORK)).await? == known.0 {
            return Ok(None);
        }
        self.read_work(id).await.map(Some)
    }

    pub async fn write_work(&self, id: &str, work: &Work) -> Result<WorkStamp, StoreError> {
        let _lock = self.lock.lock().await;
        self.check_exists(id).await?;
        self.write_json(&key(id, WORK), work).await.map(WorkStamp)
    }

    pub async fn write_view(&self, id: &str, view: &ViewState) -> Result<(), StoreError> {
        let _lock = self.lock.lock().await;
        self.check_exists(id).await?;
        self.write_json(&key(id, VIEW), view).await.map(drop)
    }

    /// Fails if the project is gone, so a late write can't bring back part of its folder.
    pub(crate) async fn check_exists(&self, id: &str) -> Result<(), StoreError> {
        let key = key(id, INFO);
        if self.cache.has(&key).await {
            return Ok(());
        }
        Err(StoreError::Cache {
            key,
            source: io::ErrorKind::NotFound.into(),
        })
    }

    async fn read_json<T: DeserializeOwned>(&self, key: &str) -> Result<T, StoreError> {
        let bytes = self.cache.get(key).await?;
        let bytes = bytes.ok_or_else(|| StoreError::Cache {
            key: key.into(),
            source: io::ErrorKind::NotFound.into(),
        })?;
        serde_json::from_slice(&bytes).map_err(|source| StoreError::Project {
            key: key.into(),
            source,
        })
    }

    async fn write_json(&self, key: &str, value: &impl Serialize) -> Result<Stamp, StoreError> {
        self.cache.put_stamped(key, &to_json(key, value)?).await
    }
}

/// What `document.json` holds for this work, to export it.
pub fn work_to_json(work: &Work) -> Result<Vec<u8>, StoreError> {
    to_json(WORK, work)
}

fn to_json(key: &str, value: &impl Serialize) -> Result<Vec<u8>, StoreError> {
    serde_json::to_vec_pretty(value).map_err(|source| StoreError::Project {
        key: key.into(),
        source,
    })
}

/// Moves a folder to the Mac's Trash and returns where it is there.
#[cfg(not(target_family = "wasm"))]
fn move_to_trash(folder: PathBuf) -> io::Result<PathBuf> {
    use objc2_foundation::{NSFileManager, NSURL};
    let url = NSURL::from_directory_path(folder).ok_or(io::ErrorKind::InvalidInput)?;
    let mut place = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut place))
        .map_err(|e| io::Error::other(e.localizedDescription().to_string()))?;
    place
        .and_then(|url| url.to_file_path())
        .ok_or_else(|| io::Error::other("it's in the Trash, but macOS didn't say where"))
}

/// The browser has no Trash, so `system_trash` is off there.
#[cfg(target_family = "wasm")]
fn move_to_trash(_: PathBuf) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use document::{Anchor, Annotation, Color, Document, Mark};
    use pollster::block_on;
    use project::{Arrow, Camera, Content, End, Item, Mode, Point, Rect, Shape, Side, Target};

    const FIGURE: &str = "https://arxiv.org/html/a.png";

    /// A store in a temporary folder, with one saved paper.
    pub fn with_paper(name: &str) -> (Store, Metadata) {
        let dir =
            std::env::temp_dir().join(format!("arxiv-projects-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::at(dir);
        let meta = Metadata {
            id: arxiv::parse_id("math/0601001v1").unwrap(),
            title: "A paper".into(),
            authors: vec![],
            abstract_text: String::new(),
            categories: vec![],
            published: String::new(),
            updated: String::new(),
        };
        let paper = crate::Paper {
            meta: meta.clone(),
            doc: Document::default(),
        };
        block_on(async {
            store.write(&paper).await.unwrap();
            store.write_figure(&meta.id, FIGURE, b"png").await.unwrap();
        });
        (store, meta)
    }

    pub fn work() -> Work {
        let at = |offset| Anchor {
            block: "S1.p1".into(),
            offset,
        };
        Work {
            annotations: vec![Annotation {
                id: 1,
                from: at(0),
                to: at(4),
                mark: Mark::Underline,
                color: Color::Blue,
                note: Some("why".into()),
                question: None,
            }],
            ..Work::default()
        }
    }

    #[test]
    fn a_project_keeps_its_own_paper_work_and_details() {
        let (store, meta) = with_paper("create");
        block_on(async {
            let id = store.create_project(&meta, "", "Why", 5).await.unwrap();
            let papers = store.project_papers(&id);
            assert_eq!(papers.read(&meta.id).await.unwrap().meta, meta);
            let figure = papers.read_figure(&meta.id, FIGURE).await.unwrap();
            assert_eq!(figure.as_deref(), Some(b"png".as_slice()));

            store.write_work(&id, &work()).await.unwrap();
            let view = ViewState {
                zoom: 1.5,
                ..ViewState::default()
            };
            store.write_view(&id, &view).await.unwrap();
            store
                .update_project(&id, |info| info.name = "Renamed".into())
                .await
                .unwrap();
            let project = store.read_project(&id).await.unwrap();
            assert_eq!((project.work, project.view), (work(), view));
            assert_eq!(project.info.name, "Renamed");
            assert_eq!(project.info.description, "Why");
            assert_eq!(project.info.title, "A paper");
        });
        fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[test]
    fn work_without_questions_or_a_canvas_is_saved_as_before() {
        let json = work_to_json(&work()).unwrap();
        let text = String::from_utf8_lossy(&json);
        for new in ["question", "items", "arrows"] {
            assert!(!text.contains(new));
        }
        assert_eq!(serde_json::from_slice::<Work>(&json).unwrap(), work());
    }

    #[test]
    fn the_canvas_is_saved_and_impossible_numbers_are_refused() {
        let text = |offset| Anchor {
            block: "S1.p1".into(),
            offset,
        };
        let bounds = Rect {
            x: -20.5,
            y: 0.1,
            width: 200.,
            height: 80.,
        };
        let canvas = Work {
            items: vec![Item {
                id: 1,
                bounds,
                content: Content::Sticky("Why?".into()),
            }],
            arrows: vec![Arrow {
                id: 2,
                from: End::Bound(Target::Side {
                    item: 1,
                    side: Side::Right,
                }),
                to: End::Bound(Target::Text {
                    from: text(2),
                    to: text(9),
                }),
                shape: Shape::Elbow,
                label: None,
            }],
            ..work()
        };
        let json = String::from_utf8(work_to_json(&canvas).unwrap()).unwrap();
        assert_eq!(serde_json::from_str::<Work>(&json).unwrap(), canvas);
        // As an f32, 1e300 would be infinite, and it would be saved as null.
        for bad in ["1e300", "-1e8", "null"] {
            let json = json.replace("-20.5", bad);
            assert!(serde_json::from_str::<Work>(&json).is_err(), "{bad}");
        }
        let negative = json.replace("200.0", "-200.0");
        assert!(serde_json::from_str::<Work>(&negative).is_err());
    }

    #[test]
    fn the_canvas_view_is_saved_and_impossible_cameras_are_refused() {
        let mut view = ViewState::default();
        let focus = serde_json::to_string(&view).unwrap();
        assert!(!focus.contains("mode") && !focus.contains("camera"));
        assert_eq!(serde_json::from_str::<ViewState>(&focus).unwrap(), view);

        view.mode = Mode::Canvas;
        view.camera = Some(Camera {
            offset: Point { x: -7.5, y: 80. },
            scale: 0.0625,
        });
        let json = serde_json::to_string(&view).unwrap();
        assert_eq!(serde_json::from_str::<ViewState>(&json).unwrap(), view);
        for (good, bad) in [("0.0625", "0"), ("0.0625", "1e300"), ("-7.5", "1e300")] {
            let json = json.replace(good, bad);
            assert!(serde_json::from_str::<ViewState>(&json).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_size_is_the_sum_of_the_folders_files() {
        let (store, meta) = with_paper("size");
        block_on(async {
            let id = store.create_project(&meta, "", "", 5).await.unwrap();
            let before = store.cache.size(&key(&id, "")).await.unwrap();
            let size = store.refresh_size(&id).await.unwrap().size;
            assert_eq!(size, Some(before));
            store.write_work(&id, &work()).await.unwrap();
            assert!(store.refresh_size(&id).await.unwrap().size > size);
        });
        fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[test]
    fn a_duplicate_is_separate_and_the_last_opened_project_is_used() {
        let (store, meta) = with_paper("duplicate");
        block_on(async {
            let id = store.create_project(&meta, "Mine", "", 5).await.unwrap();
            store.write_work(&id, &work()).await.unwrap();
            store
                .update_project(&id, |info| info.claude_started = true)
                .await
                .unwrap();
            let copy = store.duplicate_project(&id, 5).await.unwrap();
            store.write_work(&id, &Work::default()).await.unwrap();
            let read = store.read_project(&copy).await.unwrap();
            assert_eq!((read.info.name.as_str(), read.work), ("Mine copy", work()));
            assert!(!read.info.claude_started);
            let original = store.read_project(&id).await.unwrap();
            assert!(original.info.claude_started);
            assert!(store.project_papers(&copy).has(&meta.id).await);

            for (project, now) in [(&id, 8), (&copy, 7)] {
                store
                    .update_project(project, |info| info.last_opened = now)
                    .await
                    .unwrap();
            }
            let listed = store.projects().await.unwrap();
            assert_eq!([&listed[0].0, &listed[1].0], [&id, &copy]);
            assert_eq!(store.latest_project(&meta.id).await.unwrap(), Some(id));
            let other = meta.id.with_version(2);
            assert_eq!(store.latest_project(&other).await.unwrap(), None);
        });
        fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[test]
    fn a_project_from_a_newer_app_is_listed_but_never_opened_or_changed() {
        let (store, meta) = with_paper("newer");
        block_on(async {
            let id = store.create_project(&meta, "", "", 5).await.unwrap();
            let newer = br#"{"annotations": [], "slides": []}"#;
            store.cache.put(&key(&id, WORK), newer).await.unwrap();
            let before = store.cache.get(&key(&id, INFO)).await.unwrap();

            assert!(store.read_project(&id).await.is_err());
            assert!(store.update_project(&id, |i| i.name.clear()).await.is_err());
            assert!(store.refresh_size(&id).await.is_err());
            assert!(store.duplicate_project(&id, 5).await.is_err());
            assert_eq!(store.cache.get(&key(&id, INFO)).await.unwrap(), before);
            let listed = store.projects().await.unwrap();
            assert!(listed.len() == 1 && listed[0].0 == id && listed[0].1.is_err());
        });
        fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[test]
    fn a_trashed_project_comes_back_whole() {
        let (store, meta) = with_paper("trash");
        block_on(async {
            let id = store.create_project(&meta, "", "", 5).await.unwrap();
            store.write_work(&id, &work()).await.unwrap();
            let before = store.read_project(&id).await.unwrap();
            let folder = store.project_folder(&id);

            // Once through `trash/`, as in the browser, and once as from the Mac's Trash.
            for mac in [false, true] {
                let trashed = if mac {
                    let place = store.cache.path("a-trash");
                    fs::rename(&folder, &place).unwrap();
                    Trashed {
                        id: id.clone(),
                        place: Some(place),
                    }
                } else {
                    store.trash_project(&id).await.unwrap()
                };
                assert!(store.projects().await.unwrap().is_empty());
                assert!(!folder.exists());
                // A late write doesn't bring back part of the folder.
                let papers = store.project_papers(&id);
                assert!(store.write_work(&id, &work()).await.is_err());
                assert!(papers.write_source(&meta.id, "").await.is_err());

                store.restore_project(&trashed).await.unwrap();
                let after = store.read_project(&id).await.unwrap();
                assert_eq!((&after.info, &after.work), (&before.info, &before.work));
                assert!(papers.has(&meta.id).await);
            }
        });
        fs::remove_dir_all(store.cache().root()).unwrap();
    }
}
