//! The renderer-independent document IR and the LaTeXML HTML → IR parser.

mod front;
mod ir;
mod parse;

pub use front::{Front, parse_front};
pub use ir::{Anchor, Block, BlockKind, Document, Image, Span};
pub use parse::{ParseError, parse_html};
