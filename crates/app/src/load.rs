//! Opening a paper: parse the input, then either read the saved file or fetch, parse and store.
//!
//! Runs inside the Tokio bridge, never on the UI thread.

use arxiv::{ArxivError, ArxivId, Client, IdError, parse_id};
use document::{ParseError, parse_html};
use store::{Paper, Store, StoreError};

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
    if opens_offline(&id, store).await {
        return Ok((store.read(&id).await?, Origin::Saved));
    }
    let meta = client.fetch_meta(&id).await?;
    if store.has(&meta.id).await {
        return Ok((store.read(&meta.id).await?, Origin::Saved));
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
    if opens_offline(&id, store).await {
        return Ok((store.read(&id).await?, Origin::Saved));
    }
    let html = client.fetch_html(&id).await?;
    let version = arxiv::version_in_page(&html, &id)
        .or(id.version())
        .ok_or_else(|| LoadError::UnknownVersion { id: id.to_string() })?;
    let id = id.with_version(version);
    if store.has(&id).await {
        return Ok((store.read(&id).await?, Origin::Saved));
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
