//! What the user puts on the canvas. The paper isn't one of these: its top left corner is always
//! at (0, 0), and everything else is placed in the same document space, at 100 %.

use document::Anchor;
use serde::{Deserialize, Serialize};

use crate::{Point, Rect};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// Newer items have higher ids and are drawn on top.
    pub id: u64,
    pub bounds: Rect,
    pub content: Content,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Content {
    Text(String),
    Sticky(String),
    /// The number that the image's file is named after, so a file's name is never a path that
    /// someone else wrote.
    Image(u64),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arrow {
    pub id: u64,
    pub from: End,
    /// The end with the arrowhead.
    pub to: End,
    pub shape: Shape,
    pub label: Option<String>,
}

/// An arrow's end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum End {
    Bound(Target),
    Free(Point),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Target {
    /// The middle of one of an item's sides.
    Side { item: u64, side: Side },
    /// A text range in the paper, like an annotation's: `to` is exclusive.
    Text { from: Anchor, to: Anchor },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Shape {
    #[default]
    Straight,
    Elbow,
}

/// Something the user made that can be seen on the canvas, by its id. In this order, each kind
/// is drawn over the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Object {
    Annotation(u64),
    Item(u64),
    Arrow(u64),
}

impl Side {
    /// The middle of this side.
    pub fn middle(self, of: Rect) -> Point {
        let Point { x, y } = of.center();
        match self {
            Self::Top => Point { x, y: of.y },
            Self::Right => Point { x: of.right(), y },
            Self::Bottom => Point { x, y: of.bottom() },
            Self::Left => Point { x: of.x, y },
        }
    }
}
