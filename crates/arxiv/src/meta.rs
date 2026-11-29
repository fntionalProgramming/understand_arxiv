//! Paper metadata from the arXiv API (`export.arxiv.org/api/query`, Atom XML).

use serde::Deserialize;

use crate::{ArxivError, ArxivId, Client, parse_id};

/// Metadata for one specific version of a paper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    /// Always carries a version: the requested one, or the latest if none was requested.
    pub id: ArxivId,
    pub title: String,
    pub authors: Vec<String>,
    pub abstract_text: String,
    pub categories: Vec<String>,
    /// RFC 3339 timestamps, as arXiv sends them.
    pub published: String,
    pub updated: String,
}

impl Client {
    /// Fetches metadata; for an unversioned `id` this resolves the latest version.
    pub async fn fetch_meta(&self, id: &ArxivId) -> Result<Metadata, ArxivError> {
        let url = format!("https://export.arxiv.org/api/query?id_list={id}");
        let response = self.get(&url).await?;
        let xml = response
            .text()
            .await
            .map_err(|source| ArxivError::Network {
                url: url.clone(),
                source,
            })?;
        parse_atom(&xml, id)
    }
}

#[derive(Deserialize)]
struct Feed {
    #[serde(rename = "entry", default)]
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    title: String,
    summary: String,
    published: String,
    updated: String,
    #[serde(rename = "author", default)]
    authors: Vec<Author>,
    #[serde(rename = "category", default)]
    categories: Vec<Category>,
}

#[derive(Deserialize)]
struct Author {
    name: String,
}

#[derive(Deserialize)]
struct Category {
    #[serde(rename = "@term")]
    term: String,
}

fn parse_atom(xml: &str, requested: &ArxivId) -> Result<Metadata, ArxivError> {
    let bad = |reason: String| ArxivError::BadMetadata {
        id: requested.to_string(),
        reason,
    };
    let feed: Feed = quick_xml::de::from_str(xml).map_err(|e| bad(e.to_string()))?;
    // An unknown ID gives an empty feed; a malformed one gives an entry pointing at /api/errors.
    let entry = feed
        .entries
        .into_iter()
        .next()
        .filter(|e| !e.id.contains("/api/errors"))
        .ok_or_else(|| ArxivError::NotFound {
            id: requested.to_string(),
        })?;

    let id = parse_id(&entry.id)
        .ok()
        .filter(|id| id.version().is_some() && id.id() == requested.id())
        .ok_or_else(|| bad(format!("unexpected entry id {:?}", entry.id)))?;

    Ok(Metadata {
        id,
        title: squash(&entry.title),
        authors: entry.authors.iter().map(|a| squash(&a.name)).collect(),
        abstract_text: squash(&entry.summary),
        categories: entry.categories.into_iter().map(|c| c.term).collect(),
        published: entry.published,
        updated: entry.updated,
    })
}

/// Atom text is hard-wrapped with indentation; collapse every whitespace run to one space.
fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOUND: &str = include_str!("../tests/fixtures/atom_2402.08954.xml");
    const NOT_FOUND: &str = include_str!("../tests/fixtures/atom_not_found.xml");

    #[test]
    fn parses_entry_and_resolves_latest_version() {
        let meta = parse_atom(FOUND, &parse_id("2402.08954").unwrap()).unwrap();
        assert_eq!(meta.id.to_string(), "2402.08954v1");
        assert_eq!(
            meta.title,
            "HTML papers on arXiv -- why it is important, and how we made it happen"
        );
        assert_eq!(meta.authors.len(), 5);
        assert_eq!(meta.authors[0], "Charles Frankston");
        assert!(
            meta.abstract_text
                .starts_with("In October 2023, arXiv made HTML")
        );
        assert_eq!(meta.categories, ["cs.DL"]);
        assert_eq!(meta.published, "2024-02-14T05:49:29Z");
    }

    #[test]
    fn empty_feed_is_not_found() {
        let err = parse_atom(NOT_FOUND, &parse_id("2402.99999").unwrap()).unwrap_err();
        assert!(matches!(err, ArxivError::NotFound { id } if id == "2402.99999"));
    }

    #[test]
    fn error_entry_is_not_found() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry>
            <id>http://arxiv.org/api/errors#incorrect_id_format_for_1234</id>
            <title>Error</title><summary>incorrect id format</summary>
            <published>x</published><updated>x</updated></entry></feed>"#;
        let err = parse_atom(xml, &parse_id("2402.08954").unwrap()).unwrap_err();
        assert!(matches!(err, ArxivError::NotFound { .. }));
    }

    #[test]
    fn garbage_is_bad_metadata() {
        let err = parse_atom("<html>oops", &parse_id("2402.08954").unwrap()).unwrap_err();
        assert!(matches!(err, ArxivError::BadMetadata { .. }));
    }

    #[test]
    fn squash_collapses_wrapping() {
        assert_eq!(squash("  A\n    wrapped\ttitle "), "A wrapped title");
    }
}
