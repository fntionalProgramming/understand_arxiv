//! The renderer-independent document IR and the LaTeXML HTML → IR parser.

mod annotation;
mod front;
mod ir;
mod parse;
mod toc;

pub use annotation::{Annotation, Color, Mark, Position, covered};
pub use front::{Front, parse_front};
pub use ir::{Align, Anchor, Block, BlockKind, Cell, Document, Grid, Image, Rule, Span};
pub use parse::{ParseError, parse_html};
pub use toc::{TocEntry, table_of_contents};
