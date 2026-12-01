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

pub(crate) fn checked<'de, D: Deserializer<'de>>(
    from: D,
    is_ok: fn(f32) -> bool,
) -> Result<f32, D::Error> {
    let number = f32::deserialize(from)?;
    let error = || {
        D::Error::custom(format!(
            "{number} can't be a place, size or scale on the canvas"
        ))
    };
    is_ok(number).then_some(number).ok_or_else(error)
}

impl Point {
    pub(crate) fn is_valid(self) -> bool {
        is_position(self.x) && is_position(self.y)
    }

    /// Moved as little as possible, to be inside `limits`.
    pub fn kept_in(self, limits: Rect) -> Self {
        Self {
            x: self.x.min(limits.right()).max(limits.x),
            y: self.y.min(limits.bottom()).max(limits.y),
        }
    }

    /// The point `part` of the way from here to `other`.
    pub(crate) fn toward(self, other: Self, part: f32) -> Self {
        Self {
            x: self.x + (other.x - self.x) * part,
            y: self.y + (other.y - self.y) * part,
        }
    }

    pub(crate) fn distance(self, other: Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

impl Rect {
    /// The smallest one with all the points in it, unless there are none.
    pub fn around(points: &[Point]) -> Option<Self> {
        let rects = points.iter().map(|p| Self::from_edges(p.x, p.y, p.x, p.y));
        rects.reduce(Self::union)
    }

    pub(crate) fn from_edges(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }

    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn contains(self, point: Point) -> bool {
        (self.x..=self.right()).contains(&point.x) && (self.y..=self.bottom()).contains(&point.y)
    }

    pub fn center(self) -> Point {
        Point {
            x: self.x + self.width / 2.,
            y: self.y + self.height / 2.,
        }
    }

    pub fn union(self, other: Self) -> Self {
        Self::from_edges(
            self.x.min(other.x),
            self.y.min(other.y),
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }

    /// Wider and higher by `by`, on each side.
    pub fn grown(self, by: Size) -> Self {
        Self {
            x: self.x - by.width,
            y: self.y - by.height,
            width: self.width + 2. * by.width,
            height: self.height + 2. * by.height,
        }
    }

    /// Moved as little as possible, to be inside `limits`.
    pub fn kept_in(self, limits: Self) -> Self {
        let keep = |start: f32, length: f32, from: f32, to: f32| start.min(to - length).max(from);
        Self {
            x: keep(self.x, self.width, limits.x, limits.right()),
            y: keep(self.y, self.height, limits.y, limits.bottom()),
            ..self
        }
    }

    pub(crate) fn is_valid(self) -> bool {
        is_position(self.x)
            && is_position(self.y)
            && is_length(self.width)
            && is_length(self.height)
    }
}
