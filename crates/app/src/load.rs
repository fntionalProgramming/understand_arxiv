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
fn opens_offline(id: &ArxivId, store: &Store) -> bool {
    id.version().is_some() && store.has(id)
}

pub async fn open(
    client: &Client,
    store: &Store,
    input: &str,
) -> Result<(Paper, Origin), LoadError> {
    let id = parse_id(input)?;
    if opens_offline(&id, store) {
        return Ok((store.read(&id)?, Origin::Saved));
    }
    let meta = client.fetch_meta(&id).await?;
    if store.has(&meta.id) {
        return Ok((store.read(&meta.id)?, Origin::Saved));
    }
    let html = client.fetch_html(&meta.id).await?;
    // Keep the raw HTML even if parsing fails, so a parser fix never needs a re-download.
    store.write_source(&meta.id, &html)?;
    let doc = parse_html(&html)?;
    let paper = Paper { meta, doc };
    store.write(&paper)?;
    Ok((paper, Origin::Downloaded))
}

#[cfg(test)]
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
        store
            .write(&Paper {
                meta,
                doc: Document::default(),
            })
            .unwrap();
    }

    #[test]
    fn only_saved_versioned_ids_skip_the_network() {
        let store = temp_store("offline");
        save(&store, "2402.08954v1");
        assert!(opens_offline(&parse_id("2402.08954v1").unwrap(), &store));
        assert!(!opens_offline(&parse_id("2402.08954").unwrap(), &store));
        assert!(!opens_offline(&parse_id("2402.08954v2").unwrap(), &store));
        std::fs::remove_dir_all(store.root()).unwrap();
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
        std::fs::remove_dir_all(store.root()).unwrap();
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
