//! Points and rectangles, in document space or on the screen.

use serde::{Deserialize, Deserializer, Serialize, de::Error};

/// Far beyond any paper. Files and commands refuse numbers past this, infinity and NaN, so the
/// maths can't break, and a save can't write a number that can't be read again.
const FARTHEST: f32 = 1e7;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    #[serde(deserialize_with = "position")]
    pub x: f32,
    #[serde(deserialize_with = "position")]
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    #[serde(deserialize_with = "position")]
    pub x: f32,
    #[serde(deserialize_with = "position")]
    pub y: f32,
    #[serde(deserialize_with = "length")]
    pub width: f32,
    #[serde(deserialize_with = "length")]
    pub height: f32,
}

fn is_position(number: f32) -> bool {
    number.abs() <= FARTHEST
}

fn is_length(number: f32) -> bool {
    (0. ..=FARTHEST).contains(&number)
}

fn position<'de, D: Deserializer<'de>>(from: D) -> Result<f32, D::Error> {
    checked(from, is_position)
}

fn length<'de, D: Deserializer<'de>>(from: D) -> Result<f32, D::Error> {
    checked(from, is_length)
}

fn checked<'de, D: Deserializer<'de>>(from: D, is_ok: fn(f32) -> bool) -> Result<f32, D::Error> {
    let number = f32::deserialize(from)?;
    let error = || D::Error::custom(format!("{number} can't be a place or size on the canvas"));
    is_ok(number).then_some(number).ok_or_else(error)
}

impl Point {
    pub(crate) fn is_valid(self) -> bool {
        is_position(self.x) && is_position(self.y)
    }
}

impl Rect {
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn center(self) -> Point {
        Point {
            x: self.x + self.width / 2.,
            y: self.y + self.height / 2.,
        }
    }

    pub(crate) fn is_valid(self) -> bool {
        is_position(self.x)
            && is_position(self.y)
            && is_length(self.width)
            && is_length(self.height)
    }
}
