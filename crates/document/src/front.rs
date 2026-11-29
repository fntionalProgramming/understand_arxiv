//! Title, authors and abstract read from the LaTeXML page itself.
//!
//! The app normally gets these from the arXiv API; in the browser that API is out of reach (it
//! sends no CORS header), so the web build reads them from the page instead.

use scraper::{ElementRef, Html, Node, Selector};

use crate::ParseError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Front {
    pub title: String,
    pub authors: Vec<String>,
    pub abstract_text: String,
}

pub fn parse_front(html: &str) -> Result<Front, ParseError> {
    let page = Html::parse_document(html);
    let select = |css: &str| Selector::parse(css).expect("static selector is valid");
    let title = page
        .select(&select(".ltx_title_document"))
        .next()
        .ok_or(ParseError::NotLatexml)?;
    let authors = page
        .select(&select(".ltx_personname"))
        .map(own_text)
        .filter(|name| !name.is_empty())
        .collect();
    let abstract_text = page
        .select(&select(".ltx_abstract .ltx_p"))
        .map(|p| squash(&p.text().collect::<String>()))
        .collect::<Vec<_>>()
        .join(" ");
    Ok(Front {
        title: squash(&title.text().collect::<String>()),
        authors,
        abstract_text,
    })
}

/// Only the element's own text: an author's name without footnote marks or affiliations.
fn own_text(el: ElementRef) -> String {
    let text: String = el
        .children()
        .filter_map(|node| match node.value() {
            Node::Text(t) => Some(t.to_string()),
            _ => None,
        })
        .collect();
    squash(&text)
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
