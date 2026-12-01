//! A project: one paper plus everything the user made for it. Pure data and maths: the undoable
//! commands, what each of a project's three files holds, and where things are in the view.
//! Reading and writing the files is in `store`.
//!
//! The files refuse fields they don't know, so data from a newer app version counts as unreadable
//! instead of losing what this version doesn't understand.

mod arrows;
mod camera;
mod canvas;
mod doc;
mod geometry;
mod index;
mod rows;
pub mod viewport;

pub use arrows::{hits, midpoint};
pub use camera::{Camera, area, canvas_zoom, limits};
pub use canvas::{Arrow, Content, End, Item, Object, Shape, Side, Target};
pub use doc::ProjectDoc;
pub use geometry::{Point, Rect, Size};
pub use index::Index;
pub use rows::Rows;

use document::Annotation;
use serde::{Deserialize, Serialize};

/// `document.json`: the user's work.
///
/// Files from before the canvas have no items or arrows, and files without any can be opened by
/// older versions of the app.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Work {
    pub annotations: Vec<Annotation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arrows: Vec<Arrow>,
}

/// `project.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Info {
    pub name: String,
    pub description: String,
    /// The paper's title and its versioned arXiv ID.
    pub title: String,
    pub arxiv_id: String,
    /// Milliseconds since 1970.
    pub last_opened: u64,
    /// The folder's size in bytes, as last computed; `None` until then.
    pub size: Option<u64>,
    /// Whether the app has started a Claude Code session here. A duplicate starts without one.
    #[serde(default)]
    pub claude_started: bool,
}

/// How the paper is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Mode {
    /// The reading view.
    #[default]
    Focus,
    Canvas,
}

impl Mode {
    fn is_focus(&self) -> bool {
        *self == Self::Focus
    }
}

/// `view.json`: how the project looked when it was last open. Never makes it dirty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewState {
    pub zoom: f32,
    /// The block at the top of the view; `None` is the title.
    pub block: Option<String>,
    /// How much of that block is above the view, from 0 to 1.
    pub offset: f32,
    /// How far the middle of the view is to the right of the middle of the paper, at 100 %.
    #[serde(default)]
    pub across: f32,
    pub contents_open: bool,
    pub notes_open: bool,
    /// Not used when the project opens again, because opening the panel starts Claude Code.
    pub panel_open: bool,
    /// `None` until the user changes it.
    pub panel_height: Option<f32>,
    /// Older versions of the app don't know the canvas's fields, so the reading view leaves them
    /// out. The fields above are for the reading view, also while the canvas is open.
    #[serde(default, skip_serializing_if = "Mode::is_focus")]
    pub mode: Mode,
    /// What the canvas shows. `None` if it's closed, or wasn't ready yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<Camera>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            zoom: 1.,
            block: None,
            offset: 0.,
            across: 0.,
            contents_open: true,
            notes_open: false,
            panel_open: false,
            panel_height: None,
            mode: Mode::Focus,
            camera: None,
        }
    }
}
