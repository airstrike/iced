//! Draw paragraphs.
mod ink;

use crate::core;
use crate::core::alignment;
use crate::core::font;
use crate::core::text::{
    Alignment, Decoration, Ellipsis, Hit, LineHeight, Mark, Shaping, Span, Target, Text, Wrapping,
};
use crate::core::{Font, LetterSpacing, Padding, Pixels, Point, Rectangle, Size};
use crate::text;

use std::fmt;
use std::ops::Range;
use std::sync::{self, Arc};

/// A bunch of text.
#[derive(Clone, PartialEq)]
pub struct Paragraph(Arc<Internal>);

#[derive(Clone)]
struct Internal {
    buffer: cosmic_text::Buffer,
    font: Font,
    shaping: Shaping,
    wrapping: Wrapping,
    ellipsis: Ellipsis,
    align_x: Alignment,
    align_y: alignment::Vertical,
    bounds: Size,
    min_bounds: Size,
    overflow: Padding,
    version: text::Version,
    letter_spacing: LetterSpacing,
    font_features: Vec<font::Feature>,
    font_variations: Vec<font::Variation>,
    hint: bool,
    hint_factor: f32,
    selection: Option<Selection>,
    marked: Vec<Marked>,
    marks: Vec<Mark>,
    marked_ranges: Vec<Range<usize>>,
    marked_active: Option<usize>,
    last_click: Option<Point>,
}

#[derive(Clone)]
struct Selection {
    start: cosmic_text::Cursor,
    end: cosmic_text::Cursor,
    regions: Vec<Rectangle>,
}

#[derive(Clone, Copy)]
struct Marked {
    start: cosmic_text::Cursor,
    end: cosmic_text::Cursor,
    active: bool,
}

impl Marked {
    fn new(buffer: &cosmic_text::Buffer, range: &Range<usize>, active: bool) -> Self {
        Self {
            start: cursor(buffer, range.start, cosmic_text::Affinity::After),
            end: cursor(buffer, range.end, cosmic_text::Affinity::Before),
            active,
        }
    }
}

/// The cursor at a byte `offset` of the buffer's text, its lines joined by
/// their endings.
fn cursor(
    buffer: &cosmic_text::Buffer,
    offset: usize,
    affinity: cosmic_text::Affinity,
) -> cosmic_text::Cursor {
    let mut start = 0;
    let last = buffer.lines.len().saturating_sub(1);

    for (line, buffer_line) in buffer.lines.iter().enumerate() {
        let text = buffer_line.text();
        let end = start + text.len() + buffer_line.ending().as_str().len();

        if offset < end || line == last {
            return cosmic_text::Cursor {
                line,
                index: text.floor_char_boundary(offset.saturating_sub(start).min(text.len())),
                affinity,
            };
        }

        start = end;
    }

    cosmic_text::Cursor::default()
}

fn marks(buffer: &cosmic_text::Buffer, marked: &[Marked]) -> Vec<Mark> {
    marked
        .iter()
        .flat_map(|marked| {
            text::regions(buffer, marked.start, marked.end)
                .into_iter()
                .map(|bounds| Mark {
                    bounds,
                    active: marked.active,
                })
        })
        .collect()
}

impl Paragraph {
    /// Creates a new empty [`Paragraph`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the buffer of the [`Paragraph`].
    pub fn buffer(&self) -> &cosmic_text::Buffer {
        &self.internal().buffer
    }

    /// Creates a [`Weak`] reference to the [`Paragraph`].
    ///
    /// This is useful to avoid cloning the [`Paragraph`] when
    /// referential guarantees are unnecessary. For instance,
    /// when creating a rendering tree.
    pub fn downgrade(&self) -> Weak {
        let paragraph = self.internal();

        Weak {
            raw: Arc::downgrade(paragraph),
            min_bounds: paragraph.min_bounds,
            overflow: paragraph.overflow,
            align_x: paragraph.align_x,
            align_y: paragraph.align_y,
        }
    }

    fn internal(&self) -> &Arc<Internal> {
        &self.0
    }
}

fn resolved_font<Content>(text: &Text<Content>) -> Font {
    text.font.weight(text.weight.unwrap_or(text.font.weight))
}

impl core::text::Paragraph for Paragraph {
    fn with_text(text: Text<&str>) -> Self {
        log::trace!("Allocating plain paragraph: {}", text.content);

        let mut font_system = text::font_system().write().expect("Write font system");

        let (hint, hint_factor) = match text::hint_factor(text.size, text.hint_factor) {
            Some(hint_factor) => (true, hint_factor),
            _ => (false, 1.0),
        };

        let mut buffer = cosmic_text::Buffer::new(
            font_system.raw(),
            cosmic_text::Metrics::new(
                f32::from(text.size) * hint_factor,
                f32::from(text.line_height.to_absolute(text.size)) * hint_factor,
            ),
        );

        if hint {
            buffer.set_hinting(cosmic_text::Hinting::Enabled);
        }

        buffer.set_size(
            Some(text.bounds.width * hint_factor),
            Some(text.bounds.height * hint_factor),
        );

        buffer.set_wrap(text::to_wrap(text.wrapping));
        buffer.set_ellipsize(text::to_ellipsize(
            text.ellipsis,
            text.bounds.height * hint_factor,
        ));

        let font = resolved_font(&text);

        buffer.set_text(
            text.content,
            &text::to_attributes(
                font,
                text.letter_spacing.to_em(text.size),
                &text.font_features,
                &text.font_variations,
            ),
            text::to_shaping(
                text.shaping,
                text.content,
                !text.font_features.is_empty() || !text.font_variations.is_empty(),
            ),
            None,
        );
        buffer.shape_until_scroll(font_system.raw(), false);

        let min_bounds = text::align(&mut buffer, font_system.raw(), text.align_x) / hint_factor;
        let overflow = text::overflow(&buffer) / hint_factor;

        Self(Arc::new(Internal {
            buffer,
            hint,
            hint_factor,
            font,
            align_x: text.align_x,
            align_y: text.align_y,
            shaping: text.shaping,
            wrapping: text.wrapping,
            ellipsis: text.ellipsis,
            bounds: text.bounds,
            min_bounds,
            overflow,
            version: font_system.version(),
            selection: None,
            marked: Vec::new(),
            marks: Vec::new(),
            marked_ranges: Vec::new(),
            marked_active: None,
            last_click: None,
            letter_spacing: text.letter_spacing,
            font_features: text.font_features,
            font_variations: text.font_variations,
        }))
    }

    fn with_spans<Link>(text: Text<&[Span<'_, Link>]>) -> Self {
        log::trace!("Allocating rich paragraph: {} spans", text.content.len());

        let mut font_system = text::font_system().write().expect("Write font system");

        let (hint, hint_factor) = match text::hint_factor(text.size, text.hint_factor) {
            Some(hint_factor) => (true, hint_factor),
            _ => (false, 1.0),
        };

        let mut buffer = cosmic_text::Buffer::new(
            font_system.raw(),
            cosmic_text::Metrics::new(
                f32::from(text.size) * hint_factor,
                f32::from(text.line_height.to_absolute(text.size)) * hint_factor,
            ),
        );

        if hint {
            buffer.set_hinting(cosmic_text::Hinting::Enabled);
        }

        buffer.set_size(
            Some(text.bounds.width * hint_factor),
            Some(text.bounds.height * hint_factor),
        );

        buffer.set_wrap(text::to_wrap(text.wrapping));

        let font = resolved_font(&text);
        buffer.set_rich_text(
            text.content.iter().enumerate().map(|(i, span)| {
                let span_features = if span.font_features.is_empty() {
                    &text.font_features
                } else {
                    &span.font_features
                };

                let span_variations = if span.font_variations.is_empty() {
                    &text.font_variations
                } else {
                    &span.font_variations
                };

                let size = span.size.unwrap_or(text.size);
                let attrs = text::to_attributes(
                    span.font.unwrap_or(font),
                    span.letter_spacing
                        .unwrap_or(text.letter_spacing)
                        .to_em(size),
                    span_features,
                    span_variations,
                );

                let attrs = match (span.size, span.line_height) {
                    (None, None) => attrs,
                    _ => attrs.metrics(cosmic_text::Metrics::new(
                        f32::from(size) * hint_factor,
                        f32::from(
                            span.line_height
                                .unwrap_or(text.line_height)
                                .to_absolute(size),
                        ) * hint_factor,
                    )),
                };

                let attrs = if let Some(color) = span.color {
                    attrs.color(text::to_color(color))
                } else {
                    attrs
                };

                let attrs = attrs.padding(cosmic_text::SpanPadding {
                    start: span.padding.left,
                    end: span.padding.right,
                });

                let mut attrs = attrs.metadata(i);
                if span.underline || span.link.is_some() {
                    attrs.text_decoration.underline = cosmic_text::UnderlineStyle::Single;
                }
                attrs.text_decoration.strikethrough = span.strikethrough;

                (span.text.as_ref(), attrs)
            }),
            &text::to_attributes(
                font,
                text.letter_spacing.to_em(text.size),
                &text.font_features,
                &text.font_variations,
            ),
            cosmic_text::Shaping::Advanced,
            None,
        );

        buffer.shape_until_scroll(font_system.raw(), false);

        let min_bounds = text::align(&mut buffer, font_system.raw(), text.align_x) / hint_factor;
        let overflow = text::overflow(&buffer) / hint_factor;

        Self(Arc::new(Internal {
            buffer,
            hint,
            hint_factor,
            font,
            align_x: text.align_x,
            align_y: text.align_y,
            shaping: text.shaping,
            wrapping: text.wrapping,
            ellipsis: text.ellipsis,
            bounds: text.bounds,
            min_bounds,
            overflow,
            version: font_system.version(),
            selection: None,
            marked: Vec::new(),
            marks: Vec::new(),
            marked_ranges: Vec::new(),
            marked_active: None,
            last_click: None,
            letter_spacing: text.letter_spacing,
            font_features: text.font_features,
            font_variations: text.font_variations,
        }))
    }

    fn resize(&mut self, new_bounds: Size) {
        let paragraph = Arc::make_mut(&mut self.0);

        let mut font_system = text::font_system().write().expect("Write font system");

        paragraph.buffer.set_size(
            Some(new_bounds.width * paragraph.hint_factor),
            Some(new_bounds.height * paragraph.hint_factor),
        );
        paragraph
            .buffer
            .shape_until_scroll(font_system.raw(), false);

        let min_bounds = text::align(&mut paragraph.buffer, font_system.raw(), paragraph.align_x)
            / paragraph.hint_factor;

        paragraph.bounds = new_bounds;
        paragraph.min_bounds = min_bounds;
        paragraph.overflow = text::overflow(&paragraph.buffer) / paragraph.hint_factor;

        if let Some(Selection { start, end, .. }) = paragraph.selection {
            paragraph.selection = Some(Selection {
                start,
                end,
                regions: text::regions(&paragraph.buffer, start, end),
            });
        }

        if !paragraph.marked.is_empty() {
            paragraph.marks = marks(&paragraph.buffer, &paragraph.marked);
        }
    }

    fn compare(&self, text: Text<()>) -> core::text::Difference {
        let font_system = text::font_system().read().expect("Read font system");
        let paragraph = self.internal();
        let metrics = paragraph.buffer.metrics();

        if paragraph.version != font_system.version
            || metrics.font_size != text.size.0 * paragraph.hint_factor
            || metrics.line_height
                != text.line_height.to_absolute(text.size).0 * paragraph.hint_factor
            || paragraph.font != resolved_font(&text)
            || paragraph.shaping != text.shaping
            || paragraph.wrapping != text.wrapping
            || paragraph.ellipsis != text.ellipsis
            || paragraph.letter_spacing != text.letter_spacing
            || paragraph.font_features != text.font_features
            || paragraph.font_variations != text.font_variations
            || paragraph.align_x != text.align_x
            || paragraph.align_y != text.align_y
            || paragraph.hint.then_some(paragraph.hint_factor)
                != text::hint_factor(text.size, text.hint_factor)
        {
            core::text::Difference::Shape
        } else if paragraph.bounds != text.bounds {
            core::text::Difference::Bounds
        } else {
            core::text::Difference::None
        }
    }

    fn hint_factor(&self) -> Option<f32> {
        self.0.hint.then_some(self.0.hint_factor)
    }

    fn size(&self) -> Pixels {
        Pixels(self.0.buffer.metrics().font_size / self.0.hint_factor)
    }

    fn font(&self) -> Font {
        self.0.font
    }

    fn line_height(&self) -> LineHeight {
        LineHeight::Absolute(Pixels(
            self.0.buffer.metrics().line_height / self.0.hint_factor,
        ))
    }

    fn align_x(&self) -> Alignment {
        self.internal().align_x
    }

    fn align_y(&self) -> alignment::Vertical {
        self.internal().align_y
    }

    fn wrapping(&self) -> Wrapping {
        self.0.wrapping
    }

    fn ellipsis(&self) -> Ellipsis {
        self.0.ellipsis
    }

    fn shaping(&self) -> Shaping {
        self.0.shaping
    }

    fn letter_spacing(&self) -> LetterSpacing {
        self.0.letter_spacing
    }

    fn font_features(&self) -> &[font::Feature] {
        &self.0.font_features
    }

    fn font_variations(&self) -> &[font::Variation] {
        &self.0.font_variations
    }

    fn bounds(&self) -> Size {
        self.0.bounds
    }

    fn min_bounds(&self) -> Size {
        self.internal().min_bounds
    }

    fn ink_bounds_at(&self, scale: f32) -> Option<Rectangle> {
        ink::bounds(self.buffer(), self.0.hint_factor, scale)
    }

    fn hit_test(&self, point: Point) -> Option<Hit> {
        let cursor = self
            .internal()
            .buffer
            .hit(point.x * self.0.hint_factor, point.y * self.0.hint_factor)?;

        Some(Hit {
            line: cursor.line,
            index: cursor.index,
        })
    }

    fn hit_glyph(&self, point: Point) -> bool {
        self.internal().buffer.layout_runs().any(|run| {
            let line_top = run.line_top;
            let line_height = run.line_height;

            if line_top > point.y || line_top + line_height < point.y {
                return false;
            }

            run.glyphs
                .iter()
                .any(|glyph| glyph.x <= point.x && glyph.x + glyph.w >= point.x)
        })
    }

    fn hit_span(&self, point: Point) -> Option<usize> {
        let internal = self.internal();

        let cursor = internal
            .buffer
            .hit(point.x * self.0.hint_factor, point.y * self.0.hint_factor)?;
        let line = internal.buffer.lines.get(cursor.line)?;

        if cursor.index >= line.text().len() {
            return None;
        }

        let index = match cursor.affinity {
            cosmic_text::Affinity::Before => cursor.index.saturating_sub(1),
            cosmic_text::Affinity::After => cursor.index,
        };

        let mut hit = None;
        let glyphs = line
            .layout_opt()
            .as_ref()?
            .iter()
            .flat_map(|line| line.glyphs.iter());

        for glyph in glyphs {
            if glyph.start <= index && index < glyph.end {
                hit = Some(glyph);
                break;
            }
        }

        Some(hit?.metadata)
    }

    fn span_bounds(&self, index: usize) -> Vec<Rectangle> {
        let internal = self.internal();

        let scale = 1.0 / internal.hint_factor;

        let mut bounds = Vec::new();
        let mut current = None;
        let mut current_baseline = 0.0;

        let mut y = 0.0;
        let buffer_height = internal.buffer.metrics().line_height;
        let glyphs = internal
            .buffer
            .lines
            .iter()
            .filter_map(|paragraph| paragraph.layout_opt().map(Vec::as_slice))
            .flat_map(|lines| lines.iter())
            .flat_map(move |line| {
                let line_height = line.line_height(buffer_height);
                let ink_height = line.max_ascent + line.max_descent;

                // The renderer centers the line's ink within the line
                // height and places the baseline `max_ascent` below the
                // top of the ink:
                let baseline = y + (line_height - ink_height) / 2.0 + line.max_ascent;

                let glyphs = line.glyphs.iter().map(move |glyph| (baseline, glyph));

                y += line_height;

                glyphs
            })
            .skip_while(|(_, glyph)| glyph.metadata != index)
            .take_while(|(_, glyph)| glyph.metadata == index);

        for (baseline, glyph) in glyphs {
            // Glyphs can be offset from the line's baseline (e.g. by complex
            // scripts); mirror the anchor used in `LayoutGlyph::physical`:
            let anchor = baseline + glyph.y - glyph.font_size * glyph.y_offset;
            let ink_top = anchor - glyph.ascender;
            let ink_bottom = anchor + glyph.descender;

            match current.as_mut() {
                None => {
                    current_baseline = baseline;
                    current = Some(
                        Rectangle::new(
                            Point::new(glyph.x, ink_top),
                            Size::new(glyph.w, ink_bottom - ink_top),
                        ) * scale,
                    );
                }
                Some(current) if baseline != current_baseline => {
                    bounds.push(*current);
                    current_baseline = baseline;
                    *current = Rectangle::new(
                        Point::new(glyph.x, ink_top),
                        Size::new(glyph.w, ink_bottom - ink_top),
                    ) * scale;
                }
                Some(current) => {
                    // Union the glyph's ink with the span's bounds on this
                    // line:
                    let left = current.x.min(glyph.x * scale);
                    let top = current.y.min(ink_top * scale);
                    let right = (current.x + current.width).max((glyph.x + glyph.w) * scale);
                    let bottom = (current.y + current.height).max(ink_bottom * scale);
                    *current = Rectangle::new(
                        Point::new(left, top),
                        Size::new(right - left, bottom - top),
                    );
                }
            }
        }

        bounds.extend(current);
        bounds
    }

    fn select(&mut self, start: Point, end: Point, target: Target) {
        use cosmic_text::Edit;

        let paragraph = Arc::make_mut(&mut self.0);
        let mut font_system = text::font_system().write().expect("write font system");

        // Simulate a selection drag
        let mut editor =
            cosmic_text::Editor::new(cosmic_text::BufferRef::Borrowed(&mut paragraph.buffer));

        if start == end {
            paragraph.last_click = Some(start);
        }

        let start = paragraph.last_click.unwrap_or(start);

        editor.action(&mut font_system.raw, {
            let x = start.x as i32;
            let y = start.y as i32;

            match target {
                Target::Character => cosmic_text::Action::Click { x, y },
                Target::Word => cosmic_text::Action::DoubleClick { x, y },
                Target::Line => cosmic_text::Action::TripleClick { x, y },
            }
        });

        editor.action(
            &mut font_system.raw,
            cosmic_text::Action::Drag {
                x: end.x as i32,
                y: end.y as i32,
            },
        );

        let Some((start, end)) = editor.selection_bounds() else {
            paragraph.selection = None;
            return;
        };

        let cursor = editor.cursor();

        let selection = match editor.selection() {
            cosmic_text::Selection::None => cursor,
            cosmic_text::Selection::Normal(selection)
            | cosmic_text::Selection::Line(selection)
            | cosmic_text::Selection::Word(selection) => selection,
        };

        // If the cursor and selection both fall at either edge of the paragraph,
        // nullify the selection.
        if cursor == selection
            && ((cursor.line == 0 && cursor.index == 0)
                || (cursor.line + 1 == paragraph.buffer.lines.len()
                    && cursor.index == paragraph.buffer.lines[cursor.line].text().len()))
        {
            paragraph.selection = None;
            return;
        }

        paragraph.selection = Some(Selection {
            start,
            end,
            regions: text::regions(&paragraph.buffer, start, end),
        });
    }

    fn select_all(&mut self) {
        let paragraph = Arc::make_mut(&mut self.0);

        let start = cosmic_text::Cursor {
            line: 0,
            index: 0,
            affinity: cosmic_text::Affinity::Before,
        };

        let end = cosmic_text::Cursor {
            line: paragraph.buffer.lines.len().saturating_sub(1),
            index: paragraph
                .buffer
                .lines
                .last()
                .map(|line| line.text().floor_char_boundary(line.text().len()))
                .unwrap_or_default(),
            affinity: cosmic_text::Affinity::After,
        };

        paragraph.selection = Some(Selection {
            start,
            end,
            regions: text::regions(&paragraph.buffer, start, end),
        });
    }

    fn deselect(&mut self) {
        let paragraph = Arc::make_mut(&mut self.0);
        paragraph.selection = None;
    }

    fn selection(&self) -> &[Rectangle] {
        self.internal()
            .selection
            .as_ref()
            .map(|selection| selection.regions.as_slice())
            .unwrap_or_default()
    }

    fn mark(&mut self, ranges: &[Range<usize>], active: Option<usize>) {
        // Marking it as it is must not clone a shared paragraph: a find
        // bar marks every paragraph again on each search.
        let internal = self.internal();
        let active = active.filter(|_| !ranges.is_empty());

        if internal.marked_ranges == ranges && internal.marked_active == active {
            return;
        }

        let paragraph = Arc::make_mut(&mut self.0);
        paragraph.marked_ranges = ranges.to_vec();
        paragraph.marked_active = active;

        paragraph.marked = ranges
            .iter()
            .enumerate()
            .filter(|(_, range)| range.start < range.end)
            .map(|(i, range)| Marked::new(&paragraph.buffer, range, Some(i) == active))
            .collect();

        paragraph.marks = marks(&paragraph.buffer, &paragraph.marked);
    }

    fn marks(&self) -> &[Mark] {
        &self.internal().marks
    }

    fn select_range(&mut self, range: Range<usize>) {
        let paragraph = Arc::make_mut(&mut self.0);

        if range.start >= range.end {
            paragraph.selection = None;
            return;
        }

        let Marked { start, end, .. } = Marked::new(&paragraph.buffer, &range, false);

        paragraph.selection = Some(Selection {
            start,
            end,
            regions: text::regions(&paragraph.buffer, start, end),
        });
    }

    fn copy(&mut self) -> Option<String> {
        use cosmic_text::Edit;

        let paragraph = Arc::make_mut(&mut self.0);
        let selection = paragraph.selection.as_ref()?;

        let mut editor =
            cosmic_text::Editor::new(cosmic_text::BufferRef::Borrowed(&mut paragraph.buffer));

        editor.set_selection(cosmic_text::Selection::Normal(selection.start));
        editor.set_cursor(selection.end);
        editor.copy_selection()
    }

    fn decoration_bounds(&self, index: usize, decoration: Decoration) -> Vec<Rectangle> {
        let internal = self.internal();
        let scale = 1.0 / self.0.hint_factor;
        let mut bounds = Vec::new();

        for run in internal.buffer.layout_runs() {
            // Each span's glyphs carry their `Span` index as metadata (set in
            // `with_spans`), mapping a decoration span to its `Span`.
            for span in run.decorations.iter().filter(|span| {
                run.glyphs
                    .get(span.glyph_range.start)
                    .is_some_and(|glyph| glyph.metadata == index)
            }) {
                let x_range = span.x_range(&run);
                if x_range.is_empty() {
                    continue;
                }

                let decorations = span.data.text_decoration;
                let font_size = span.font_size;
                let mut line = |y: f32, thickness: f32| {
                    bounds.push(
                        Rectangle::new(
                            Point::new(x_range.start, y),
                            Size::new(x_range.end - x_range.start, thickness.max(1.0)),
                        ) * scale,
                    );
                };

                match decoration {
                    Decoration::Underline
                        if decorations.underline != cosmic_text::UnderlineStyle::None =>
                    {
                        let metrics = span.data.underline_metrics;
                        let y = run.line_y - metrics.offset * font_size;
                        let thickness = metrics.thickness * font_size;
                        line(y, thickness);

                        if decorations.underline == cosmic_text::UnderlineStyle::Double {
                            line(y + 2.0 * thickness.max(1.0), thickness);
                        }
                    }
                    Decoration::Strikethrough if decorations.strikethrough => {
                        let metrics = span.data.strikethrough_metrics;
                        line(
                            run.line_y - metrics.offset * font_size,
                            metrics.thickness * font_size,
                        );
                    }
                    Decoration::Overline if decorations.overline => {
                        let y = (run.line_y - span.data.ascent * font_size).max(run.line_top);
                        line(y, span.data.underline_metrics.thickness * font_size);
                    }
                    _ => {}
                }
            }
        }

        bounds
    }
}

impl Default for Paragraph {
    fn default() -> Self {
        Self(Arc::new(Internal::default()))
    }
}

impl fmt::Debug for Paragraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let paragraph = self.internal();

        f.debug_struct("Paragraph")
            .field("font", &paragraph.font)
            .field("shaping", &paragraph.shaping)
            .field("horizontal_alignment", &paragraph.align_x)
            .field("vertical_alignment", &paragraph.align_y)
            .field("bounds", &paragraph.bounds)
            .field("min_bounds", &paragraph.min_bounds)
            .finish()
    }
}

impl PartialEq for Internal {
    fn eq(&self, other: &Self) -> bool {
        self.font == other.font
            && self.shaping == other.shaping
            && self.align_x == other.align_x
            && self.align_y == other.align_y
            && self.bounds == other.bounds
            && self.min_bounds == other.min_bounds
            && self.buffer.metrics() == other.buffer.metrics()
    }
}

impl Default for Internal {
    fn default() -> Self {
        Self {
            buffer: cosmic_text::Buffer::new_empty(cosmic_text::Metrics {
                font_size: 1.0,
                line_height: 1.0,
            }),
            font: Font::default(),
            shaping: Shaping::default(),
            wrapping: Wrapping::default(),
            ellipsis: Ellipsis::default(),
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            bounds: Size::ZERO,
            min_bounds: Size::ZERO,
            overflow: Padding::ZERO,
            version: text::Version::default(),
            letter_spacing: LetterSpacing::ZERO,
            font_features: Vec::new(),
            font_variations: Vec::new(),
            hint: false,
            hint_factor: 1.0,
            selection: None,
            marked: Vec::new(),
            marks: Vec::new(),
            marked_ranges: Vec::new(),
            marked_active: None,
            last_click: None,
        }
    }
}

/// A weak reference to a [`Paragraph`].
#[derive(Debug, Clone)]
pub struct Weak {
    raw: sync::Weak<Internal>,
    /// The minimum bounds of the [`Paragraph`].
    pub min_bounds: Size,
    /// How far its glyphs overflow its minimum bounds, above and below.
    pub overflow: Padding,
    /// The horizontal alignment of the [`Paragraph`].
    pub align_x: Alignment,
    /// The vertical alignment of the [`Paragraph`].
    pub align_y: alignment::Vertical,
}

impl Weak {
    /// Tries to update the reference into a [`Paragraph`].
    pub fn upgrade(&self) -> Option<Paragraph> {
        self.raw.upgrade().map(Paragraph)
    }
}

impl PartialEq for Weak {
    fn eq(&self, other: &Self) -> bool {
        match (self.raw.upgrade(), other.raw.upgrade()) {
            (Some(p1), Some(p2)) => p1 == p2,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::Paragraph as _;
    use std::slice;

    fn recipe<Content>(content: Content) -> Text<Content> {
        Text {
            content,
            bounds: Size::new(1000.0, f32::INFINITY),
            size: Pixels(20.0),
            line_height: LineHeight::Relative(1.5),
            font: Font::default(),
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::default(),
            wrapping: Wrapping::default(),
            ellipsis: Ellipsis::default(),
            letter_spacing: LetterSpacing::ZERO,
            font_features: Vec::new(),
            font_variations: Vec::new(),
            weight: None,
            hint_factor: None,
        }
    }

    fn rich_paragraph(content: &[Span<'_, ()>]) -> Paragraph {
        Paragraph::with_spans(recipe(content))
    }

    #[test]
    fn letter_spacing_uses_each_runs_logical_font_size() {
        let spans: [Span<'_, ()>; 3] = [
            Span::new("A"),
            Span::new("B").size(10.0),
            Span::new("C").size(10.0).letter_spacing(-0.04),
        ];
        let mut text = recipe(spans.as_slice());
        text.letter_spacing = Pixels(-1.0).into();
        text.hint_factor = Some(2.0);
        let paragraph = Paragraph::with_spans(text);
        let attrs = paragraph.buffer().lines[0].attrs_list();
        let at = |i| attrs.get_span(i).letter_spacing_opt.map(|s| s.0);
        assert_eq!(at(0), Some(-0.05));
        assert_eq!(at(1), Some(-0.1));
        assert_eq!(at(2), Some(-0.04));
    }

    #[test]
    fn changing_only_the_weight_reshapes_unchanged_text() {
        let mut text = recipe("Forecast");
        let mut paragraph = core::text::paragraph::Plain::<Paragraph>::new(
            text.with_content(text.content.to_owned()),
        );

        text.weight = Some(font::Weight::Bold);
        assert!(paragraph.update(text.clone()));
        assert!(!paragraph.update(text.clone()));

        text.weight = None;
        assert!(paragraph.update(text));
    }

    #[test]
    fn marks_follow_byte_ranges_across_lines_and_spans() {
        let paragraph_of = |spans: &[Span<'_, ()>]| {
            let mut paragraph = rich_paragraph(spans);
            // "find" in the first line, then "the end" across the line break.
            paragraph.mark(&[11..15, 21..28], Some(1));
            paragraph
        };

        let plain = paragraph_of(&[Span::new(
            "marks that find
the end",
        )]);
        let split = paragraph_of(&[
            Span::new("marks that fi"),
            Span::new("nd\nthe "),
            Span::new("end"),
        ]);

        for paragraph in [&plain, &split] {
            let marks = paragraph.marks();
            let lines: Vec<f32> = marks.iter().map(|mark| mark.bounds.y).collect();

            assert_eq!(marks.iter().filter(|mark| !mark.active).count(), 1);
            assert!(marks.iter().filter(|mark| mark.active).count() >= 1);
            assert!(lines.iter().any(|y| *y > lines[0]), "{marks:?}");
        }

        assert_eq!(plain.marks(), split.marks());
    }

    #[test]
    fn marking_a_paragraph_as_it_is_keeps_it_shared() {
        let mut paragraph = rich_paragraph(&[Span::new("shared")]);
        let shared = paragraph.clone();

        paragraph.mark(&[], None);
        assert!(Arc::ptr_eq(&paragraph.0, &shared.0));

        let range = 0..3;
        paragraph.mark(slice::from_ref(&range), Some(0));
        let marked = paragraph.clone();
        paragraph.mark(slice::from_ref(&range), Some(0));
        assert!(Arc::ptr_eq(&paragraph.0, &marked.0));
    }

    #[test]
    fn select_range_selects_the_bytes_it_names() {
        let mut paragraph = rich_paragraph(&[Span::new("copy this word")]);

        paragraph.select_range(5..9);

        assert_eq!(paragraph.copy().as_deref(), Some("this"));
    }

    #[test]
    fn balanced_wrap_preserves_shaped_rich_spans_after_resizing() {
        let mut recipe = Text {
            content: "word word word word",
            bounds: Size::new(1000.0, f32::INFINITY),
            size: Pixels(20.0),
            line_height: LineHeight::Relative(1.5),
            font: Font::default(),
            align_x: Alignment::Center,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::Word,
            ellipsis: Ellipsis::None,
            letter_spacing: LetterSpacing::ZERO,
            font_features: Vec::new(),
            font_variations: Vec::new(),
            weight: None,
            hint_factor: None,
        };
        let unwrapped_width = Paragraph::with_text(recipe.clone()).min_bounds().width;
        // Enough space for three words, leaving one word alone on line two.
        recipe.bounds.width = unwrapped_width * 0.8;
        let ordinary = Paragraph::with_text(recipe.clone());
        let widths = |paragraph: &Paragraph| {
            paragraph
                .buffer()
                .layout_runs()
                .map(|run| run.line_w)
                .collect::<Vec<_>>()
        };
        let greedy = widths(&ordinary);
        assert_eq!(greedy.len(), 2);
        assert!(greedy[0] > greedy[1] * 2.0);

        recipe.wrapping = Wrapping::Balanced;
        let expected = widths(&Paragraph::with_text(recipe.clone()));
        assert_eq!(expected.len(), 2);
        assert!((expected[0] - expected[1]).abs() < 1.0);

        let spans = [Span::<()>::new("word word "), Span::new("word word")];
        let bounds = recipe.bounds;
        let mut rich = Paragraph::with_spans(recipe.with_content(&spans[..]));
        assert_eq!(widths(&rich), expected);
        assert_eq!(rich.span_bounds(1).len(), 1);
        rich.resize(Size::new(unwrapped_width + 2.0, f32::INFINITY));
        assert_eq!(widths(&rich).len(), 1);
        rich.resize(bounds);
        assert_eq!(widths(&rich), expected);
    }

    /// A line height smaller than the font's ascent plus descent keeps the
    /// box at the line height and centers the glyphs in it, overflowing it
    /// evenly above and below, as CSS's negative half-leading does.
    #[test]
    fn tight_line_height_centers_glyphs_in_the_line_box() {
        let recipe = |content, line_height| Text {
            content,
            bounds: Size::new(1000.0, f32::INFINITY),
            size: Pixels(20.0),
            line_height,
            font: Font::default(),
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::default(),
            wrapping: Wrapping::default(),
            ellipsis: Ellipsis::default(),
            letter_spacing: LetterSpacing::ZERO,
            font_features: Vec::new(),
            font_variations: Vec::new(),
            weight: None,
            hint_factor: None,
        };

        let tight = Paragraph::with_text(recipe("Hg", LineHeight::Relative(1.0)));
        let run = tight.buffer().layout_runs().next().unwrap();
        let content_area = run.max_ascent + run.max_descent;
        assert!(content_area > 20.0);

        assert_eq!(tight.min_bounds().height, 20.0);

        let half_leading = (20.0 - content_area) / 2.0;
        assert!((run.line_y - (half_leading + run.max_ascent)).abs() < 1e-3);
        assert!((tight.0.overflow.top + half_leading).abs() < 1e-3);
        assert!((tight.0.overflow.bottom + half_leading).abs() < 1e-3);

        let two_lines = Paragraph::with_text(recipe("H\ng", LineHeight::Relative(1.0)));
        assert_eq!(two_lines.min_bounds().height, 40.0);

        let loose = Paragraph::with_text(recipe("Hg", LineHeight::Relative(1.5)));
        assert_eq!(loose.min_bounds().height, 30.0);
        assert_eq!(loose.0.overflow, Padding::ZERO);
    }

    /// Bounds should cover the ink of the span, without stretching to the
    /// line height.
    #[test]
    fn span_bounds_cover_ink() {
        let paragraph = rich_paragraph(&[Span::new("a"), Span::new("a").size(40.0)]);

        let small = paragraph.span_bounds(0);
        let big = paragraph.span_bounds(1);

        assert_eq!(small.len(), 1);
        assert_eq!(big.len(), 1);

        let buffer = paragraph.buffer();
        let line = &buffer.lines[0].layout_opt().unwrap()[0];
        let line_height = line.line_height(buffer.metrics().line_height);
        let ink_height = line.max_ascent + line.max_descent;
        let centering = (line_height - ink_height) / 2.0;

        // The larger span determines the line's ink:
        assert!((big[0].y - centering).abs() < 1e-2);
        assert!((big[0].height - ink_height).abs() < 1e-2);

        // Both spans share the line's baseline:
        let baseline = centering + line.max_ascent;
        assert!((small[0].y + line.max_ascent / 2.0 - baseline).abs() < 1e-2);
        assert!((big[0].y + line.max_ascent - baseline).abs() < 1e-2);

        // The smaller span is strictly inside the line's ink box...
        assert!(small[0].y > centering);
        assert!(small[0].y + small[0].height < centering + ink_height);
        assert!((small[0].height - ink_height / 2.0).abs() < 1e-2);

        // ...and the ink stays inside the line box:
        if ink_height < line_height {
            assert!(big[0].height < line_height);
        }
    }

    /// Bounds should cover the horizontal extent of the span's glyphs.
    #[test]
    fn span_bounds_cover_width() {
        let paragraph = rich_paragraph(&[Span::new("Hello"), Span::new(", world!")]);

        let first = paragraph.span_bounds(0);
        let second = paragraph.span_bounds(1);

        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);

        let buffer = paragraph.buffer();
        let line = &buffer.lines[0].layout_opt().unwrap()[0];

        // The first span starts at the beginning of the line and is a
        // proper prefix of it:
        assert!((first[0].x - 0.0).abs() < 1e-2);
        assert!(first[0].width > 0.0);
        assert!(first[0].width < line.w);

        // The second span starts where the first span ends, and ends at
        // the end of the line:
        assert!((second[0].x - (first[0].x + first[0].width)).abs() < 1e-2);
        assert!((second[0].x + second[0].width - line.w).abs() < 1e-2);
    }

    /// A span on multiple lines produces one bounds per line.
    #[test]
    fn span_bounds_cover_each_line() {
        let paragraph = rich_paragraph(&[Span::new("ab\ncd")]);

        let bounds = paragraph.span_bounds(0);

        assert_eq!(bounds.len(), 2);

        let buffer = paragraph.buffer();
        let line_height = buffer.metrics().line_height;

        for bounds in &bounds {
            assert!((bounds.x - 0.0).abs() < 1e-2);
            assert!(bounds.height > 0.0);
            assert!(bounds.height < line_height);
        }

        // The lines are stacked without overlap, and both lines have the
        // same ink height:
        assert!(bounds[0].y + bounds[0].height <= bounds[1].y + 1e-2);
        assert!((bounds[0].height - bounds[1].height).abs() < 1e-2);
    }
}
