//! A project: one paper plus everything the user made for it. Pure data and maths: the undoable
//! commands, what each of a project's three files holds, and where things are in the view.
//! Reading and writing the files is in `store`.
//!
//! The files refuse fields they don't know, so data from a newer app version counts as unreadable
//! instead of losing what this version doesn't understand.

mod doc;
pub mod viewport;

pub use doc::{Change, ProjectDoc};

use document::Annotation;
use serde::{Deserialize, Serialize};

/// `document.json`: the user's work.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Work {
    pub annotations: Vec<Annotation>,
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
        }
    }
}
