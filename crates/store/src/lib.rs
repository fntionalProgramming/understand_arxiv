//! Local storage: one Markdown file per paper, plus its raw HTML and figures beside it.
//!
//! ```text
//! papers/2402.08954v1.md                     metadata + body + ## Notes
//! papers/2402.08954v1/source.html            the HTML as fetched from arXiv
//! papers/2402.08954v1/figures/<name>.png     figures, downloaded once
//! ```

mod markdown;
mod read;

use std::{
    fs, io,
    io::Write as _,
    path::{Path, PathBuf},
};

use arxiv::{ArxivId, Metadata};
use document::Document;

pub use markdown::{FORMAT_VERSION, to_markdown};
pub use read::{FormatError, from_markdown};

/// Everything stored about one paper version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paper {
    pub meta: Metadata,
    pub doc: Document,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("Couldn't find your home folder (HOME is not set).")]
    NoHome,
    #[error("Couldn't access {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("The saved paper {} can't be read: {source}", path.display())]
    Format {
        path: PathBuf,
        #[source]
        source: FormatError,
    },
}

pub struct Store {
    root: PathBuf,
}

impl Store {
    /// `~/Library/Application Support/aRxiv/papers`.
    pub fn open_default() -> Result<Self, StoreError> {
        let home = std::env::var_os("HOME").ok_or(StoreError::NoHome)?;
        Ok(Self::at(
            Path::new(&home).join("Library/Application Support/aRxiv/papers"),
        ))
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn paper_path(&self, id: &ArxivId) -> PathBuf {
        self.root.join(format!("{}.md", stem(id)))
    }

    pub fn has(&self, id: &ArxivId) -> bool {
        self.paper_path(id).is_file()
    }

    pub fn read(&self, id: &ArxivId) -> Result<Paper, StoreError> {
        let path = self.paper_path(id);
        let text = fs::read_to_string(&path).map_err(|source| StoreError::Io {
            path: path.clone(),
            source,
        })?;
        from_markdown(&text).map_err(|source| StoreError::Format { path, source })
    }

    pub fn write(&self, paper: &Paper) -> Result<(), StoreError> {
        atomic_write(
            &self.paper_path(&paper.meta.id),
            to_markdown(paper).as_bytes(),
        )
    }

    pub fn write_source(&self, id: &ArxivId, html: &str) -> Result<(), StoreError> {
        atomic_write(&self.paper_dir(id).join("source.html"), html.as_bytes())
    }

    /// Where the figure at arXiv URL `src` is kept. Unique per URL: the path under `/html/`
    /// with `/` replaced, e.g. `1706.03762v7_Figures_ModalNet-21.png`.
    pub fn figure_path(&self, id: &ArxivId, src: &str) -> PathBuf {
        let name = src.strip_prefix("https://arxiv.org/html/").unwrap_or(src);
        self.paper_dir(id)
            .join("figures")
            .join(name.replace(['/', ':'], "_"))
    }

    pub fn write_figure(&self, id: &ArxivId, src: &str, bytes: &[u8]) -> Result<(), StoreError> {
        atomic_write(&self.figure_path(id, src), bytes)
    }

    fn paper_dir(&self, id: &ArxivId) -> PathBuf {
        self.root.join(stem(id))
    }
}

/// File-name form of an ID: old-style IDs contain a `/`, e.g. `math/0601001v1` → `math_0601001v1`.
fn stem(id: &ArxivId) -> String {
    id.to_string().replace('/', "_")
}

/// Write to `<path>.tmp`, flush to disk, then rename: a crash leaves the old file or the new one,
/// never half of one.
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let io_err = |source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_err)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let mut file = fs::File::create(&tmp).map_err(io_err)?;
    file.write_all(bytes).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    fs::rename(&tmp, path).map_err(io_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use arxiv::parse_id;

    fn temp_store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("arxiv-store-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Store::at(dir)
    }

    #[test]
    fn paths_follow_the_layout() {
        let store = Store::at("/papers");
        let old = parse_id("math/0601001v1").unwrap();
        assert_eq!(
            store.paper_path(&old),
            Path::new("/papers/math_0601001v1.md")
        );
        let new = parse_id("1706.03762v7").unwrap();
        assert_eq!(
            store.figure_path(
                &new,
                "https://arxiv.org/html/1706.03762v7/Figures/ModalNet-21.png"
            ),
            Path::new("/papers/1706.03762v7/figures/1706.03762v7_Figures_ModalNet-21.png")
        );
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_file() {
        let store = temp_store("atomic");
        let id = parse_id("2402.08954v1").unwrap();
        store.write_source(&id, "first").unwrap();
        store.write_source(&id, "second").unwrap();
        let dir = store.root().join("2402.08954v1");
        assert_eq!(
            fs::read_to_string(dir.join("source.html")).unwrap(),
            "second"
        );
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["source.html"]);
        fs::remove_dir_all(store.root()).unwrap();
    }
}
