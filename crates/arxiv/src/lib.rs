//! arXiv access: identifier parsing, metadata and HTML fetching.

mod client;
mod html;
mod id;
mod meta;

pub use client::{ArxivError, Client};
pub use html::html_url;
pub use id::{ArxivId, IdError, parse_id};
pub use meta::Metadata;
