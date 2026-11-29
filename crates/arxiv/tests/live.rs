//! Hits the real arXiv. Run with `cargo test -p arxiv -- --ignored`.

use arxiv::{ArxivError, Client, parse_id};

#[tokio::test]
#[ignore = "network: fetches from arxiv.org"]
async fn fetches_a_recent_paper() {
    let client = Client::new().unwrap();
    let meta = client
        .fetch_meta(&parse_id("2402.08954").unwrap())
        .await
        .unwrap();
    assert!(meta.id.version().is_some());
    assert!(meta.title.contains("HTML papers on arXiv"));

    let html = client.fetch_html(&meta.id).await.unwrap();
    assert!(html.contains("ltx_document"));
}

#[tokio::test]
#[ignore = "network: fetches from arxiv.org"]
async fn reports_missing_html() {
    let client = Client::new().unwrap();
    let err = client
        .fetch_html(&parse_id("hep-th/9711200v3").unwrap())
        .await
        .unwrap_err();
    assert!(matches!(err, ArxivError::NoHtmlVersion { .. }), "{err}");
}
