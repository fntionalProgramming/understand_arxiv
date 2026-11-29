//! The paper body (arXiv's LaTeXML HTML) and figure files.

use crate::{ArxivError, ArxivId, Client};

/// Every request this app makes goes here; anything else is refused.
const ARXIV_ORIGIN: &str = "https://arxiv.org/";

impl Client {
    /// Fetches the HTML rendering of `id`. Pass a versioned ID (from `fetch_meta`).
    pub async fn fetch_html(&self, id: &ArxivId) -> Result<String, ArxivError> {
        let url = html_url(id);
        let no_html = || ArxivError::NoHtmlVersion { id: id.to_string() };
        // The paper exists (fetch_meta succeeded), so a 404 here means "no HTML version".
        let response = match self.get(&url).await {
            Err(ArxivError::Status { status: 404, .. }) => return Err(no_html()),
            other => other?,
        };
        let body = response
            .text()
            .await
            .map_err(|source| ArxivError::Network { url, source })?;
        is_latexml(&body).then_some(body).ok_or_else(no_html)
    }

    /// Fetches a file (a figure) from arXiv.
    pub async fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>, ArxivError> {
        if !url.starts_with(ARXIV_ORIGIN) {
            return Err(ArxivError::NotArxiv {
                url: url.to_string(),
            });
        }
        let response = self.get(url).await?;
        let bytes = response
            .bytes()
            .await
            .map_err(|source| ArxivError::Network {
                url: url.to_string(),
                source,
            })?;
        Ok(bytes.to_vec())
    }
}

/// The page URL. Figure links in the page are relative to `https://arxiv.org/html/`.
pub fn html_url(id: &ArxivId) -> String {
    format!("{ARXIV_ORIGIN}html/{id}")
}

/// The version a page shows, from arXiv's "Back to Abstract" link (`href="/abs/<id>v<N>"`).
/// An unversioned `/html/<id>` request serves the latest version, so this is how the browser
/// build, which can't reach the API, learns which version it got.
pub fn version_in_page(html: &str, id: &ArxivId) -> Option<u32> {
    let marker = format!("href=\"/abs/{}v", id.id());
    let rest = &html[html.find(&marker)? + marker.len()..];
    let digits = rest.split('"').next()?;
    digits.parse().ok().filter(|&v| v >= 1)
}

/// arXiv serves an ordinary site page (not LaTeXML output) when it has no conversion.
fn is_latexml(body: &str) -> bool {
    body.contains("ltx_document")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_id;

    #[test]
    fn not_available_page_is_not_latexml() {
        let page = include_str!("../tests/fixtures/html_not_available.html");
        assert!(page.contains("No HTML for"));
        assert!(!is_latexml(page));
        assert!(is_latexml(r#"<article class="ltx_document">"#));
    }

    #[test]
    fn version_comes_from_the_abstract_link() {
        let id = parse_id("2402.08954").unwrap();
        let page = r#"<a href="/abs/2402.08954v3" title="Back to abstract">"#;
        assert_eq!(version_in_page(page, &id), Some(3));
        assert_eq!(version_in_page(r#"<a href="/abs/2402.08954v">"#, &id), None);
        assert_eq!(version_in_page("<p>no link</p>", &id), None);
        let old = parse_id("math/0601001").unwrap();
        assert_eq!(
            version_in_page(r#"href="/abs/math/0601001v2""#, &old),
            Some(2)
        );
    }

    #[test]
    fn html_url_keeps_old_style_slash() {
        let id = parse_id("math/0601001v1").unwrap();
        assert_eq!(html_url(&id), "https://arxiv.org/html/math/0601001v1");
    }

    #[tokio::test]
    async fn refuses_non_arxiv_urls() {
        let client = Client::new().unwrap();
        let err = client.fetch_bytes("https://example.com/x.png").await;
        assert!(matches!(err, Err(ArxivError::NotArxiv { .. })));
    }
}
