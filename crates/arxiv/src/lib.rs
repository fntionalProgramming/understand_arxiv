//! arXiv access: identifier parsing, metadata and HTML fetching.

mod client;
mod id;
mod meta;

pub use client::{ArxivError, Client};
pub use id::{ArxivId, IdError, parse_id};
pub use meta::Metadata;
