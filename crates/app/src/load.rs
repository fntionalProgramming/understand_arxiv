//! Opening a paper: parse the input, then either read the saved file or fetch, parse and store.
//!
//! Runs inside the Tokio bridge, never on the UI thread.

use arxiv::{ArxivError, ArxivId, Client, IdError, parse_id};
use document::{ParseError, parse_html};
use store::{FormatError, Paper, Project, Store, StoreError};
use web_time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error(transparent)]
    Id(#[from] IdError),
    #[error(transparent)]
    Arxiv(#[from] ArxivError),
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("Can't open this project: its copy of {id} can't be read.")]
    NoPaper { id: String },
    /// Only the browser build reads the version from the page.
    #[cfg(target_family = "wasm")]
    #[error("Couldn't tell which version of {id} arXiv sent.")]
    UnknownVersion { id: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Read from its Markdown file.
    Saved,
    /// Fetched from arXiv just now (and saved).
    Downloaded,
}

/// Milliseconds since 1970.
pub fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map_or(0, |time| time.as_millis() as u64)
}

/// The project for a link: the last opened one for exactly that version of the paper, or else a
/// new one.
pub async fn project_for(
    client: &Client,
    store: &Store,
    input: &str,
) -> Result<(String, Origin), LoadError> {
    let id = parse_id(input)?;
    if id.version().is_some()
        && let Some(project) = store.latest_project(&id).await?
    {
        return Ok((project, Origin::Saved));
    }
    let (paper, origin) = open(client, store, input).await?;
    let project = match store.latest_project(&paper.meta.id).await? {
        Some(project) => project,
        None => store.create_project(&paper.meta, "", "", now()).await?,
    };
    Ok((project, origin))
}

/// Opens a project and its own copy of the paper. Never uses the network.
pub async fn open_project(store: &Store, id: &str) -> Result<(Project, Paper), LoadError> {
    let project = store.read_project(id).await?;
    let paper = parse_id(&project.info.arxiv_id)?;
    let paper = read_saved(&store.project_papers(id), &paper)
        .await?
        .ok_or_else(|| LoadError::NoPaper {
            id: paper.to_string(),
        })?;
    let opened = store.update_project(id, |info| info.last_opened = now());
    if let Err(e) = opened.await {
        eprintln!("the last opened date wasn't saved: {e}");
    }
    Ok((project, paper))
}

/// A versioned ID that is already saved opens with no network call. An unversioned one asks
/// arXiv for the latest version first, so a newer version is never missed.
async fn opens_offline(id: &ArxivId, store: &Store) -> bool {
    id.version().is_some() && store.has(id).await
}

#[cfg(not(target_family = "wasm"))]
pub async fn open(
    client: &Client,
    store: &Store,
    input: &str,
) -> Result<(Paper, Origin), LoadError> {
    let id = parse_id(input)?;
    if opens_offline(&id, store).await
        && let Some(paper) = read_saved(store, &id).await?
    {
        return Ok((paper, Origin::Saved));
    }
    let meta = client.fetch_meta(&id).await?;
    if store.has(&meta.id).await
        && let Some(paper) = read_saved(store, &meta.id).await?
    {
        return Ok((paper, Origin::Saved));
    }
    let html = client.fetch_html(&meta.id).await?;
    // Keep the raw HTML even if parsing fails, so a parser fix never needs a re-download.
    store.write_source(&meta.id, &html).await?;
    let doc = parse_html(&html)?;
    let paper = Paper { meta, doc };
    store.write(&paper).await?;
    Ok((paper, Origin::Downloaded))
}

/// The browser build: arXiv's API sends no CORS header, so the page itself says which version
/// it is (an unversioned `/html/<id>` serves the latest) and gives the title, authors and
/// abstract. Categories and dates aren't on the page, so they stay empty here.
#[cfg(target_family = "wasm")]
pub async fn open(
    client: &Client,
    store: &Store,
    input: &str,
) -> Result<(Paper, Origin), LoadError> {
    let id = parse_id(input)?;
    if opens_offline(&id, store).await
        && let Some(paper) = read_saved(store, &id).await?
    {
        return Ok((paper, Origin::Saved));
    }
    let html = client.fetch_html(&id).await?;
    let version = arxiv::version_in_page(&html, &id)
        .or(id.version())
        .ok_or_else(|| LoadError::UnknownVersion { id: id.to_string() })?;
    let id = id.with_version(version);
    if store.has(&id).await
        && let Some(paper) = read_saved(store, &id).await?
    {
        return Ok((paper, Origin::Saved));
    }
    // Keep the raw HTML even if parsing fails, so a parser fix never needs a re-download.
    store.write_source(&id, &html).await?;
    let front = document::parse_front(&html)?;
    let doc = parse_html(&html)?;
    let meta = arxiv::Metadata {
        id,
        title: front.title,
        authors: front.authors,
        abstract_text: front.abstract_text,
        categories: Vec::new(),
        published: String::new(),
        updated: String::new(),
    };
    let paper = Paper { meta, doc };
    store.write(&paper).await?;
    Ok((paper, Origin::Downloaded))
}

/// A saved paper. One saved in an older file format is rebuilt from the HTML kept beside it
/// ("fetch once, then store": no download) and saved again; `None` if that HTML isn't there,
/// so the paper is fetched as if it had never been saved.
async fn read_saved(store: &Store, id: &ArxivId) -> Result<Option<Paper>, LoadError> {
    match store.read(id).await {
        Ok(paper) => Ok(Some(paper)),
        Err(StoreError::Format {
            source: FormatError::Outdated(meta),
            ..
        }) => {
            let Some(html) = store.read_source(id).await? else {
                return Ok(None);
            };
            let paper = Paper {
                meta: *meta,
                doc: parse_html(&html)?,
            };
            store.write(&paper).await?;
            Ok(Some(paper))
        }
        Err(e) => Err(e.into()),
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use crate::tokio_bridge::{block_on, spawn};
    use arxiv::Metadata;
    use document::Document;
    use std::sync::Arc;

    fn temp_store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("arxiv-app-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store::at(dir)
    }

    fn save(store: &Store, id: &str) {
        let meta = Metadata {
            id: parse_id(id).unwrap(),
            title: "Saved".into(),
            authors: vec![],
            abstract_text: String::new(),
            categories: vec![],
            published: String::new(),
            updated: String::new(),
        };
        let paper = Paper {
            meta,
            doc: Document::default(),
        };
        block_on(store.write(&paper)).unwrap();
    }

    #[test]
    fn only_saved_versioned_ids_skip_the_network() {
        let store = temp_store("offline");
        save(&store, "2402.08954v1");
        assert!(block_on(opens_offline(
            &parse_id("2402.08954v1").unwrap(),
            &store
        )));
        assert!(!block_on(opens_offline(
            &parse_id("2402.08954").unwrap(),
            &store
        )));
        assert!(!block_on(opens_offline(
            &parse_id("2402.08954v2").unwrap(),
            &store
        )));
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[test]
    fn saved_paper_opens_without_arxiv() {
        // 2402.99999 doesn't exist on arXiv: any network call would fail with NotFound.
        let store = Arc::new(temp_store("open"));
        save(&store, "2402.99999v1");
        let client = Arc::new(Client::new().unwrap());
        let (paper, origin) = {
            let (client, store) = (client.clone(), store.clone());
            block_on(spawn(async move {
                open(&client, &store, "https://arxiv.org/abs/2402.99999v1").await
            }))
            .unwrap()
        };
        assert_eq!(
            (paper.meta.title.as_str(), origin),
            ("Saved", Origin::Saved)
        );
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[test]
    fn a_saved_paper_gets_one_project_with_its_own_copy() {
        // As above, any network call would fail.
        let store = Arc::new(temp_store("project"));
        save(&store, "2402.99999v1");
        let open = || {
            let store = store.clone();
            block_on(spawn(async move {
                let client = Client::new().unwrap();
                let (id, _) = project_for(&client, &store, "2402.99999v1").await?;
                open_project(&store, &id).await
            }))
            .unwrap()
        };
        let (project, paper) = open();
        assert_eq!(project.info.arxiv_id, "2402.99999v1");
        assert_eq!(project.info.name, "Saved");
        // The second time there's no need for the shared copy.
        std::fs::remove_dir_all(store.cache().root().join("v1/papers")).unwrap();
        let (again, same_paper) = open();
        assert_eq!((again.id, same_paper), (project.id, paper));
        assert!(again.info.last_opened >= project.info.last_opened);
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[test]
    fn old_format_papers_are_rebuilt_from_their_saved_html() {
        // 2402.99999 doesn't exist on arXiv: any network call would fail with NotFound.
        let store = Arc::new(temp_store("migrate"));
        let id = parse_id("2402.99999v1").unwrap();
        save(&store, "2402.99999v1");
        let source = r#"<article class="ltx_document"><figure id="T1" class="ltx_table">
            <table class="ltx_tabular"><tr><td colspan="2">merged</td></tr></table>
            </figure></article>"#;
        block_on(store.write_source(&id, source)).unwrap();
        // Turn the saved file into a version-1 file.
        let path = store.cache().root().join("v1/papers/2402.99999v1.md");
        let old = std::fs::read_to_string(&path)
            .unwrap()
            .replace("format_version: 2", "format_version: 1");
        std::fs::write(&path, old).unwrap();

        let client = Arc::new(Client::new().unwrap());
        let (paper, origin) = {
            let store = store.clone();
            block_on(spawn(
                async move { open(&client, &store, "2402.99999v1").await },
            ))
            .unwrap()
        };
        assert_eq!(origin, Origin::Saved);
        assert_eq!(paper.meta.title, "Saved", "metadata kept from the old file");
        assert!(
            matches!(&paper.doc.blocks[0].kind, document::BlockKind::Table { grids, .. } if grids[0].rows[0][0].colspan == 2)
        );
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("format_version: 2"),
            "saved again in the new format"
        );
        std::fs::remove_dir_all(store.cache().root()).unwrap();
    }

    #[test]
    fn bad_input_fails_before_any_request() {
        let store = Arc::new(temp_store("bad"));
        let client = Arc::new(Client::new().unwrap());
        let err = block_on(spawn(
            async move { open(&client, &store, "not a link").await },
        ))
        .unwrap_err();
        assert!(matches!(err, LoadError::Id(IdError::Invalid(_))));
    }
}
