//! Table-of-contents tests on saved arXiv HTML (no network).

use document::{TocEntry, parse_html, table_of_contents};
use scraper::{ElementRef, Html, Selector};

const FIXTURES: &[&str] = &[
    "1706.03762v7",
    "2006.11239v2",
    "2307.09288v2",
    "2402.08954v1",
];

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}.html", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn toc(html: &str) -> Vec<TocEntry> {
    table_of_contents(&parse_html(html).unwrap())
}

#[test]
fn transformer_has_its_sections_numbers_and_nesting() {
    let toc = toc(&fixture("1706.03762v7"));
    let entry = |id: &str| {
        toc.iter()
            .find(|e| e.id == id)
            .unwrap_or_else(|| panic!("no entry {id}"))
    };
    let shown = |e: &TocEntry| (e.level, e.number.clone(), e.title.clone());

    assert_eq!(shown(&toc[0]), (1, None, "Abstract".into()));
    assert_eq!(
        shown(entry("S3.SS2.SSS2")),
        (3, Some("3.2.2".into()), "Multi-Head Attention".into())
    );
    assert_eq!(shown(entry("bib")), (1, None, "References".into()));
    let sections: Vec<_> = toc
        .iter()
        .filter(|e| e.level == 1)
        .filter_map(|e| e.number.as_deref())
        .collect();
    assert_eq!(sections, ["1", "2", "3", "4", "5", "6", "7"]);
}

/// arXiv's own contents sidebar, as (target id, nesting depth), from the page's navigation.
fn arxiv_toc(html: &str) -> Vec<(String, u8)> {
    let page = Html::parse_document(html);
    let nav = Selector::parse("nav.ltx_page_navbar > nav.ltx_TOC").unwrap();
    let links = Selector::parse("li.ltx_tocentry > a").unwrap();
    let Some(nav) = page.select(&nav).next() else {
        return Vec::new();
    };
    nav.select(&links)
        .map(|a| {
            let id = a.attr("href").unwrap().trim_start_matches('#').to_string();
            let depth = a
                .ancestors()
                .filter_map(ElementRef::wrap)
                .take_while(|el| el.id() != nav.id())
                .filter(|el| el.value().name() == "ol")
                .count();
            (id, depth as u8)
        })
        .collect()
}

/// arXiv's sidebar leaves out DDPM's unnumbered appendix "Extra information" (`Ax1`), so its
/// paragraphs show one level up there; ours keep them inside it.
const PARENT_LEFT_OUT_BY_ARXIV: &[&str] = &["Ax1.SS0.SSS0.Px1", "Ax1.SS0.SSS0.Px2"];

#[test]
fn every_arxiv_contents_entry_is_ours_at_the_same_depth() {
    for name in FIXTURES {
        let html = fixture(name);
        let ours: Vec<_> = toc(&html).into_iter().map(|e| (e.id, e.level)).collect();
        let theirs = arxiv_toc(&html);
        assert!(!theirs.is_empty(), "{name}: no arXiv contents found");
        // In order; ours may hold more (arXiv leaves out some unnumbered appendices).
        let mut rest = ours.iter();
        for (id, depth) in &theirs {
            let Some((_, our_depth)) = rest.find(|(our_id, _)| our_id == id) else {
                panic!("{name}: {id} missing or out of order in {ours:?}");
            };
            if PARENT_LEFT_OUT_BY_ARXIV.contains(&id.as_str()) {
                assert_eq!(*our_depth, depth + 1, "{name}: {id}");
            } else {
                assert_eq!(our_depth, depth, "{name}: {id}");
            }
        }
    }
}
