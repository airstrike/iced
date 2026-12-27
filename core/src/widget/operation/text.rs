//! Operate on widgets that have text.
use crate::Point;
use crate::Rectangle;
use crate::Vector;
use crate::text::{Fragment, Target};
use crate::widget::operation::{Operation, Outcome};

use std::ops::Range;

/// The internal state of a widget that has text.
pub trait Text {
    /// Returns the text of the widget.
    fn text(&self) -> Fragment<'_>;

    /// Bounds the glyph outlines in layout coordinates at unit scale.
    ///
    /// Returns `None` for empty ink or when the widget cannot bound every glyph.
    fn ink_bounds(&self) -> Option<Rectangle> {
        self.ink_bounds_at(1.0)
    }

    /// Bounds the glyph outlines in layout coordinates at the given number
    /// of device pixels per logical pixel. This accounts for scale-dependent
    /// glyph shapes. Allow for pixel snapping and antialiasing separately.
    fn ink_bounds_at(&self, _scale: f32) -> Option<Rectangle> {
        None
    }

    /// Selects text between the given positions in layout coordinates.
    ///
    /// `start` is the position where the user started selecting from,
    /// while `end` is the final position of the selection.
    fn select(&mut self, start: Point, end: Point, target: Target);

    /// Selects all the text of the widget.
    fn select_all(&mut self);

    /// Deselects any selected text;
    fn deselect(&mut self);

    /// Returns the selected text, if any.
    ///
    // TODO: Make immutable
    fn copy(&mut self) -> Option<String>;

    /// Marks the given byte ranges of [`Text::text`], replacing any marks;
    /// `active` is the index of the range to tell apart from the others.
    ///
    /// Returns the bounds of the active range in layout coordinates, if
    /// it was marked.
    fn mark(&mut self, ranges: &[Range<usize>], active: Option<usize>) -> Option<Rectangle> {
        let _ = (ranges, active);
        None
    }

    /// Selects the given byte range of [`Text::text`], if the text can be
    /// selected.
    fn select_range(&mut self, range: Range<usize>) {
        let _ = range;
    }
}

impl Text for String {
    fn text(&self) -> Fragment<'_> {
        self.as_str().into()
    }

    fn select(&mut self, _start: Point, _end: Point, _target: Target) {}
    fn select_all(&mut self) {}
    fn deselect(&mut self) {}

    fn copy(&mut self) -> Option<String> {
        None
    }
}

/// Selects text between the given positions in layout coordinates.
///
/// `start` is the position where the user started selecting from,
/// while `end` is the final position of the selection.
pub fn select(start: Point, end: Point, target: Target) -> impl Operation {
    struct Select {
        start: Point,
        end: Point,
        target: Target,
        translation: Vector,
    }

    impl Operation for Select {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            let translation = self.translation;
            operate(self);
            self.translation = translation;
        }

        fn scrollable(
            &mut self,
            _id: Option<&crate::widget::Id>,
            _bounds: crate::Rectangle,
            _content: crate::Size,
            translation: crate::Vector,
            _state: &mut dyn super::Scrollable,
        ) {
            self.translation += translation;
        }

        fn text(
            &mut self,
            _id: Option<&crate::widget::Id>,
            bounds: crate::Rectangle,
            state: &mut dyn Text,
        ) {
            let start = self.start + self.translation;
            let end = self.end + self.translation;

            // Only the text a selection starts in grows it to whole words or
            // lines. Elsewhere, a paragraph snaps the start to its nearest
            // edge, and growing from there would select the word or line at
            // that edge although the selection never reaches the paragraph.
            let target = if bounds.contains(start) {
                self.target
            } else {
                Target::Character
            };

            state.select(start, end, target);
        }
    }

    Select {
        start,
        end,
        target,
        translation: Vector::ZERO,
    }
}

/// Selects all selectable text.
pub fn select_all() -> impl Operation {
    struct SelectAll;

    impl Operation for SelectAll {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }

        fn text(
            &mut self,
            _id: Option<&crate::widget::Id>,
            _bounds: crate::Rectangle,
            state: &mut dyn Text,
        ) {
            state.select_all();
        }
    }

    SelectAll
}

/// Deselects any selected text.
pub fn deselect() -> impl Operation {
    struct Deselect;

    impl Operation for Deselect {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }

        fn text(
            &mut self,
            _id: Option<&crate::widget::Id>,
            _bounds: crate::Rectangle,
            state: &mut dyn Text,
        ) {
            state.deselect();
        }
    }

    Deselect
}

/// Collects all the selected text.
pub fn copy() -> impl Operation<String> {
    struct Copy {
        text: String,
    }

    impl Operation<String> for Copy {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<String>)) {
            operate(self);
        }

        fn text(
            &mut self,
            _id: Option<&crate::widget::Id>,
            _bounds: crate::Rectangle,
            state: &mut dyn Text,
        ) {
            let Some(text) = state.copy() else {
                return;
            };

            if text.is_empty() {
                return;
            }

            if !self.text.is_empty() {
                self.text.push('\n');
            }

            self.text.push_str(&text);
        }

        fn finish(&self) -> Outcome<String> {
            Outcome::Some(self.text.clone())
        }
    }

    Copy {
        text: String::new(),
    }
}
