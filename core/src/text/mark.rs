//! Mark ranges of text, as a find bar marks its matches.
use crate::{Color, Rectangle};

/// A region of marked text, one per line a marked range covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    /// The bounds of the region, relative to its paragraph.
    pub bounds: Rectangle,
    /// Whether the region belongs to the active range.
    pub active: bool,
}

/// The colors of marked text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// The [`Color`] behind every marked range.
    pub color: Color,
    /// The [`Color`] behind the active range.
    pub active: Color,
}

/// Returns the bounds of the active range among the `marks`, if any.
pub fn active(marks: &[Mark]) -> Option<Rectangle> {
    marks
        .iter()
        .filter(|mark| mark.active)
        .map(|mark| mark.bounds)
        .reduce(|a, b| a.union(&b))
}

impl Default for Style {
    fn default() -> Self {
        Self {
            color: Color::from_rgba8(255, 214, 0, 0.45),
            active: Color::from_rgba8(255, 150, 0, 0.9),
        }
    }
}
