//! The paper store: one Markdown file per paper, plus its raw HTML and figures, kept in the
//! [`Cache`] under these keys:
//!
//! ```text
//! papers/2402.08954v1.md                      metadata + body + ## Notes
//! papers/2402.08954v1/source.html             the HTML as fetched from arXiv
//! papers/2402.08954v1/figures/<name>          figure bytes, downloaded once
//! ```
//!
//! Projects are described in `projects.rs`.

mod cache;
mod context;
mod images;
mod markdown;
mod projects;
mod read;

use std::{io, path::PathBuf, sync::Arc};

use arxiv::{ArxivId, Metadata};
use document::Document;

pub use cache::Cache;
pub use context::quoted;
pub use images::{ImageError, ImageKind, MOST_BYTES, check_image};
pub use markdown::{FORMAT_VERSION, to_markdown};
pub use projects::{Project, Trashed, WorkStamp, work_to_json};
pub use read::{FormatError, from_markdown};

/// Everything stored about one paper version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paper {
    pub meta: Metadata,
    pub doc: Document,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("Couldn't access the saved copy ({key}): {source}")]
    Cache {
        key: String,
        #[source]
        source: io::Error,
    },
    #[error("The saved paper {key} can't be read: {source}")]
    Format {
        key: String,
        #[source]
        source: FormatError,
    },
    /// Broken, or written by a newer version of the app.
    #[error("Can't open this project: {key} can't be read ({source})")]
    Project {
        key: String,
        #[source]
        source: serde_json::Error,
    },
}

pub const CACHE_DIR: &str = "cache";

#[derive(Clone)]
pub struct Store {
    cache: Cache,
    /// Set if this reads and writes a project's own copy of its paper.
    project: Option<String>,
    /// Deleted projects go to the Mac's Trash, not to `trash/`. Never in tests.
    system_trash: bool,
    /// Held by everything that writes to a project.
    lock: Arc<tokio::sync::Mutex<()>>,
}

impl Store {
    /// The `cache/` folder in the directory the app runs from; in the browser, the IndexedDB
    /// database named `cache`.
    pub fn open_default() -> Result<Self, StoreError> {
        #[cfg(not(target_family = "wasm"))]
        let root = std::env::current_dir()
            .map_err(|source| StoreError::Cache {
                key: CACHE_DIR.into(),
                source,
            })?
            .join(CACHE_DIR);
        #[cfg(target_family = "wasm")]
        let root = PathBuf::from(CACHE_DIR);
        Ok(Self {
            system_trash: cfg!(not(target_family = "wasm")),
            ..Self::at(root)
        })
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self {
            cache: Cache::at(root),
            project: None,
            system_trash: false,
            lock: Arc::default(),
        }
    }

    pub fn cache(&self) -> &Cache {
        &self.cache
    }

    /// Where `key`, under `papers/`, is: in the shared folder or in the project's.
    fn key(&self, key: String) -> String {
        match &self.project {
            Some(id) => format!("projects/{id}/{key}"),
            None => key,
        }
    }

    async fn put(&self, key: String, bytes: &[u8]) -> Result<(), StoreError> {
        let Some(id) = &self.project else {
            return self.cache.put(&key, bytes).await;
        };
        let _lock = self.lock.lock().await;
        self.check_exists(id).await?;
        self.cache.put(&self.key(key), bytes).await
    }

    pub async fn has(&self, id: &ArxivId) -> bool {
        self.cache.has(&self.key(paper_key(id))).await
    }

    pub async fn read(&self, id: &ArxivId) -> Result<Paper, StoreError> {
        let key = self.key(paper_key(id));
        let bytes = self
            .cache
            .get(&key)
            .await?
            .ok_or_else(|| StoreError::Cache {
                key: key.clone(),
                source: io::ErrorKind::NotFound.into(),
            })?;
        let text = String::from_utf8_lossy(&bytes);
        from_markdown(&text).map_err(|source| StoreError::Format { key, source })
    }

    pub async fn write(&self, paper: &Paper) -> Result<(), StoreError> {
        let key = paper_key(&paper.meta.id);
        self.put(key, to_markdown(paper).as_bytes()).await
    }

    /// The paper's HTML as fetched from arXiv, if it was kept.
    pub async fn read_source(&self, id: &ArxivId) -> Result<Option<String>, StoreError> {
        let bytes = self.cache.get(&self.key(source_key(id))).await?;
        Ok(bytes.map(|b| String::from_utf8_lossy(&b).into_owned()))
    }

    pub async fn write_source(&self, id: &ArxivId, html: &str) -> Result<(), StoreError> {
        self.put(source_key(id), html.as_bytes()).await
    }

    pub async fn read_figure(
        &self,
        id: &ArxivId,
        src: &str,
    ) -> Result<Option<Vec<u8>>, StoreError> {
        self.cache.get(&self.key(figure_key(id, src))).await
    }

    pub async fn write_figure(
        &self,
        id: &ArxivId,
        src: &str,
        bytes: &[u8],
    ) -> Result<(), StoreError> {
        self.put(figure_key(id, src), bytes).await
    }
}

/// Key-safe form of an ID: old-style IDs contain a `/`, e.g. `math/0601001v1` → `math_0601001v1`.
fn stem(id: &ArxivId) -> String {
    id.to_string().replace('/', "_")
}

pub fn paper_key(id: &ArxivId) -> String {
    format!("papers/{}.md", stem(id))
}

fn source_key(id: &ArxivId) -> String {
    format!("papers/{}/source.html", stem(id))
}

/// Unique per figure URL: the path under `/html/` with `/` replaced, e.g.
/// `papers/1706.03762v7/figures/1706.03762v7_Figures_ModalNet-21.png`.
pub fn figure_key(id: &ArxivId, src: &str) -> String {
    let name = src.strip_prefix("https://arxiv.org/html/").unwrap_or(src);
    format!(
        "papers/{}/figures/{}",
        stem(id),
        name.replace(['/', ':'], "_")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use arxiv::parse_id;
    use pollster::block_on;
    use std::fs;

    fn temp_store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("arxiv-store-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Store::at(dir)
    }

    #[test]
    fn keys_follow_the_layout() {
        let old = parse_id("math/0601001v1").unwrap();
        assert_eq!(paper_key(&old), "papers/math_0601001v1.md");
        let new = parse_id("1706.03762v7").unwrap();
        assert_eq!(
            figure_key(
                &new,
                "https://arxiv.org/html/1706.03762v7/Figures/ModalNet-21.png"
            ),
            "papers/1706.03762v7/figures/1706.03762v7_Figures_ModalNet-21.png"
        );
    }

    #[test]
    fn cache_keeps_raw_bytes_and_reports_missing_entries() {
        let store = temp_store("bytes");
        let id = parse_id("2402.08954v1").unwrap();
        let png = [0x89, b'P', b'N', b'G', 0, 0xff, 0x00, 0x10];
        block_on(async {
            assert_eq!(
                store
                    .read_figure(&id, "https://arxiv.org/html/a.png")
                    .await
                    .unwrap(),
                None
            );
            store
                .write_figure(&id, "https://arxiv.org/html/a.png", &png)
                .await
                .unwrap();
            let back = store
                .read_figure(&id, "https://arxiv.org/html/a.png")
                .await
                .unwrap();
            assert_eq!(back.as_deref(), Some(png.as_slice()));
            assert!(!store.has(&id).await);
            assert!(matches!(
                store.read(&id).await,
                Err(StoreError::Cache { .. })
            ));
        });
        fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[test]
    fn writes_replace_whole_entries_and_leave_no_temp_files() {
        let store = temp_store("atomic");
        let id = parse_id("2402.08954v1").unwrap();
        block_on(async {
            store.write_source(&id, "first").await.unwrap();
            store.write_source(&id, "second").await.unwrap();
        });
        let dir = store.cache().root().join("v1/papers/2402.08954v1");
        assert_eq!(
            fs::read_to_string(dir.join("source.html")).unwrap(),
            "second"
        );
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["source.html"]);
        fs::remove_dir_all(store.cache().root()).unwrap();
    }
}
