//! Draw paragraphs.
use crate::alignment;
use crate::font;
use crate::text::{
    Alignment, Decoration, Difference, Ellipsis, Hit, LineHeight, Mark, Shaping, Span, Target,
    Text, Wrapping,
};
use crate::{Font, LetterSpacing, Pixels, Point, Rectangle, Size};

use std::ops::Range;

/// A text paragraph.
pub trait Paragraph: Sized + Default {
    /// Creates a new [`Paragraph`] laid out with the given [`Text`].
    fn with_text(text: Text<&str>) -> Self;

    /// Creates a new [`Paragraph`] laid out with the given [`Text`].
    fn with_spans<Link>(text: Text<&[Span<'_, Link>]>) -> Self;

    /// Lays out the [`Paragraph`] with some new boundaries.
    fn resize(&mut self, new_bounds: Size);

    /// Compares the [`Paragraph`] with some desired [`Text`] and returns the
    /// [`Difference`].
    fn compare(&self, text: Text<()>) -> Difference;

    /// Returns the text size of the [`Paragraph`] in [`Pixels`].
    fn size(&self) -> Pixels;

    /// Returns the hint factor of the [`Paragraph`].
    fn hint_factor(&self) -> Option<f32>;

    /// Returns the [`Font`] of the [`Paragraph`].
    fn font(&self) -> Font;

    /// Returns the [`LineHeight`] of the [`Paragraph`].
    fn line_height(&self) -> LineHeight;

    /// Returns the horizontal alignment of the [`Paragraph`].
    fn align_x(&self) -> Alignment;

    /// Returns the vertical alignment of the [`Paragraph`].
    fn align_y(&self) -> alignment::Vertical;

    /// Returns the [`Wrapping`] strategy of the [`Paragraph`]>
    fn wrapping(&self) -> Wrapping;

    /// Returns the [`Ellipsis`] strategy of the [`Paragraph`]>
    fn ellipsis(&self) -> Ellipsis;

    /// Returns the [`Shaping`] strategy of the [`Paragraph`]>
    fn shaping(&self) -> Shaping;

    /// Returns the letter spacing of the [`Paragraph`].
    fn letter_spacing(&self) -> LetterSpacing;

    /// Returns the font features of the [`Paragraph`].
    fn font_features(&self) -> &[font::Feature];

    /// Returns the font variations of the [`Paragraph`].
    fn font_variations(&self) -> &[font::Variation];

    /// Returns the available bounds used to layout the [`Paragraph`].
    fn bounds(&self) -> Size;

    /// Returns the minimum boundaries that can fit the contents of the
    /// [`Paragraph`].
    fn min_bounds(&self) -> Size;

    /// Bounds the glyph outlines relative to the paragraph origin at unit scale.
    fn ink_bounds(&self) -> Option<Rectangle> {
        self.ink_bounds_at(1.0)
    }

    /// Bounds the glyph outlines in logical units relative to the paragraph
    /// origin at the given device scale, before pixel snapping and antialiasing.
    /// Returns `None` for empty ink or when any glyph cannot be bounded.
    fn ink_bounds_at(&self, _scale: f32) -> Option<Rectangle> {
        None
    }

    /// Tests whether the provided point is within the boundaries of the
    /// [`Paragraph`], returning information about the nearest character.
    fn hit_test(&self, point: Point) -> Option<Hit>;

    /// Tests whether the provided point is within the boundaries of a
    /// [`Span`] in the [`Paragraph`], returning the index of the [`Span`]
    /// that was hit.
    fn hit_span(&self, point: Point) -> Option<usize>;

    /// Tests whether the provided point is inside the boundaries of a
    /// glyph in the [`Paragraph`].
    fn hit_glyph(&self, point: Point) -> bool {
        self.hit_test(point).is_some()
    }

    /// Returns all bounds for the provided [`Span`] index of the [`Paragraph`].
    /// A [`Span`] can have multiple bounds for each line it's on.
    fn span_bounds(&self, index: usize) -> Vec<Rectangle>;

    /// Selects the text between the given positions.
    ///
    /// The positions are relative to the origin of the [`Paragraph`].
    /// `start` is the position where the selection began, while `end`
    /// is its final position. The [`Target`] determines how the
    /// selection is expanded around these positions.
    fn select(&mut self, start: Point, end: Point, target: Target);

    /// Selects all the text of the [`Paragraph`].
    fn select_all(&mut self);

    /// Deselects any selected text.
    fn deselect(&mut self);

    /// Returns the regions of the current selection of the [`Paragraph`].
    ///
    /// Each [`Rectangle`] corresponds to a line of the selection.
    fn selection(&self) -> &[Rectangle];

    /// Returns the current selected text of the [`Paragraph`].
    ///
    // TODO: Make immutable
    fn copy(&mut self) -> Option<String>;

    /// Marks the given byte ranges of its text, replacing any it had;
    /// `active` is the index of the range to tell apart from the others.
    ///
    /// A find bar marks its matches this way. The ranges index the text
    /// the [`Paragraph`] was created with, its spans joined in order.
    fn mark(&mut self, ranges: &[Range<usize>], active: Option<usize>) {
        let _ = (ranges, active);
    }

    /// Returns the regions of the marked text of the [`Paragraph`].
    fn marks(&self) -> &[Mark] {
        &[]
    }

    /// Selects the given byte range of its text.
    fn select_range(&mut self, range: Range<usize>) {
        let _ = range;
    }

    /// The bounds of the given `decoration` line for the span at `index`,
    /// one rectangle per line the span occupies. Empty by default.
    fn decoration_bounds(&self, index: usize, decoration: Decoration) -> Vec<Rectangle> {
        let _ = (index, decoration);
        Vec::new()
    }

    /// Returns the minimum width that can fit the contents of the [`Paragraph`].
    fn min_width(&self) -> f32 {
        self.min_bounds().width
    }

    /// Returns the minimum height that can fit the contents of the [`Paragraph`].
    fn min_height(&self) -> f32 {
        self.min_bounds().height
    }
}

/// A [`Paragraph`] of plain text.
#[derive(Debug, Clone, Default)]
pub struct Plain<P: Paragraph> {
    raw: P,
    content: String,
}

impl<P: Paragraph> Plain<P> {
    /// Creates a new [`Plain`] paragraph.
    pub fn new(text: Text<String>) -> Self {
        Self {
            raw: P::with_text(text.as_ref()),
            content: text.content,
        }
    }

    /// Updates the plain [`Paragraph`] to match the given [`Text`], if needed.
    ///
    /// Returns true if the [`Paragraph`] changed.
    pub fn update(&mut self, text: Text<&str>) -> bool {
        if self.content != text.content {
            text.content.clone_into(&mut self.content);
            self.raw = P::with_text(text);
            return true;
        }

        match self.raw.compare(text.with_content(())) {
            Difference::None => false,
            Difference::Bounds => {
                self.raw.resize(text.bounds);
                true
            }
            Difference::Shape => {
                self.raw = P::with_text(text);
                true
            }
        }
    }

    /// Returns the horizontal alignment of the [`Paragraph`].
    pub fn align_x(&self) -> Alignment {
        self.raw.align_x()
    }

    /// Returns the vertical alignment of the [`Paragraph`].
    pub fn align_y(&self) -> alignment::Vertical {
        self.raw.align_y()
    }

    /// Returns the minimum boundaries that can fit the contents of the
    /// [`Paragraph`].
    pub fn min_bounds(&self) -> Size {
        self.raw.min_bounds()
    }

    /// Returns the minimum width that can fit the contents of the
    /// [`Paragraph`].
    pub fn min_width(&self) -> f32 {
        self.raw.min_width()
    }

    /// Returns the minimum height that can fit the contents of the
    /// [`Paragraph`].
    pub fn min_height(&self) -> f32 {
        self.raw.min_height()
    }

    /// Returns the cached [`Paragraph`].
    pub fn raw(&self) -> &P {
        &self.raw
    }

    /// Returns the cached [`Paragraph`], mutably.
    pub fn raw_mut(&mut self) -> &mut P {
        &mut self.raw
    }

    /// Returns the current content of the plain [`Paragraph`].
    pub fn content(&self) -> &str {
        &self.content
    }

    /// Returns the [`Paragraph`] as a [`Text`] definition.
    pub fn as_text(&self) -> Text<&str> {
        Text {
            content: &self.content,
            bounds: self.raw.bounds(),
            size: self.raw.size(),
            line_height: self.raw.line_height(),
            font: self.raw.font(),
            align_x: self.raw.align_x(),
            align_y: self.raw.align_y(),
            shaping: self.raw.shaping(),
            wrapping: self.raw.wrapping(),
            ellipsis: self.raw.ellipsis(),
            letter_spacing: self.raw.letter_spacing(),
            font_features: self.raw.font_features().to_vec(),
            font_variations: self.raw.font_variations().to_vec(),
            weight: None, // reconstructed from raw, weight already applied to font
            hint_factor: self.raw.hint_factor(),
        }
    }
}
