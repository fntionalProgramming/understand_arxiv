//! arXiv access: identifier parsing, metadata and HTML fetching.

mod id;

pub use id::{ArxivId, IdError, parse_id};
