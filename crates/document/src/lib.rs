//! The renderer-independent document IR and the LaTeXML HTML → IR parser.

mod annotation;
mod front;
mod ir;
mod links;
mod parse;
mod toc;

pub use annotation::{Annotation, Color, Length, Mark, Position, Question, covered, covered_text};
pub use front::{Front, parse_front};
pub use ir::{Align, Anchor, Block, BlockKind, Cell, Document, Grid, Image, Rule, Span};
pub use links::{Link, LinkKind, Unresolved, resolve_links, source_url};
pub use parse::{ParseError, parse_html};
pub use toc::{TocEntry, table_of_contents};
