//! Rich text editor — adapted from `text/editor.rs` without Highlighter.
//!
//! # TODO: Font name lifetime strategy
//!
//! iced's `font::Family::Name(&'static str)` requires a `'static` lifetime,
//! but cosmic-text copies font names into `SmolStr` (via `FamilyOwned`).
//! When reading attrs back from cosmic-text, we get `Family::Name(&str)`
//! borrowed from the SmolStr — NOT the original `&'static str`.
//!
//! We explored several approaches:
//!
//! - **`Cow<'static, str>`**: Zero-cost for the forward path (`Borrowed`),
//!   allocates once on readback (`Owned`). But `Cow` isn't `Copy`, so `Font`
//!   and `Family` would lose `Copy`, rippling through all of iced.
//!
//! - **`Arc<str>`**: Same Copy problem as `Cow`, and allocates in both
//!   directions (ref-counted).
//!
//! - **Global string interning** (`Mutex<HashSet<&'static str>>`): Keeps
//!   `&'static str` and `Copy`, but requires locking on every readback.
//!
//! - **Local interner in `Internal`** (current approach): A `HashSet<&'static str>`
//!   on `Internal` populated on the write path (`set_span_style`,
//!   `set_paragraph_style`, default font). The read path (`style_at`,
//!   `paragraph_style`) looks up names without mutation or locking. If a name
//!   is missing, we panic — every font name entering through iced's API is
//!   `&'static str` and should have been registered.
//!
//! The long-term fix is likely changing `Family::Name` to `Cow<'static, str>`
//! and accepting the loss of `Copy` on `Font`, but that's a large cross-crate
//! refactor best done in a dedicated PR.
use crate::core::font;
use crate::core::text::rich_editor::{
    self, Action, Cursor, Direction, Edit, Motion, Position, Selection, paragraph, span::Style,
};
use crate::core::text::{Alignment, LineHeight, Wrapping};
use crate::core::{Color, Em, Font, LetterSpacing, Padding, Pixels, Point, Rectangle, Size};
use crate::text;

use cosmic_text::Edit as _;

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::ops::Range;
use std::sync::{self, Arc, RwLock};

/// A rich text editor.
#[derive(Debug, PartialEq)]
pub struct Editor(Option<Arc<Internal>>);

struct Internal {
    document: cosmic_text::Editor<'static>,
    selection: RwLock<Option<Selection>>,
    font: Font,
    bounds: Size,
    hint: bool,
    hint_factor: f32,
    version: text::Version,
    letter_spacing: LetterSpacing,
    tracking: Tracking,
    font_features: Vec<font::Feature>,
    font_variations: Vec<font::Variation>,
    line_height_ratio: f32,
    default_alignment: Alignment,
    default_style: Style,
    /// Every `&'static str` font name that has entered the editor.
    /// See module-level doc for the full rationale.
    font_names: HashSet<&'static str>,
}

impl Editor {
    /// Creates a new empty [`Editor`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the buffer of the [`Editor`].
    pub fn buffer(&self) -> &cosmic_text::Buffer {
        buffer_from_editor(&self.internal().document)
    }

    /// Creates a [`Weak`] reference to the [`Editor`].
    ///
    /// This is useful to avoid cloning the [`Editor`] when
    /// referential guarantees are unnecessary. For instance,
    /// when creating a rendering tree.
    pub fn downgrade(&self) -> Weak {
        let editor = self.internal();

        Weak {
            raw: Arc::downgrade(editor),
            bounds: editor.bounds,
        }
    }

    fn internal(&self) -> &Arc<Internal> {
        self.0
            .as_ref()
            .expect("Rich editor should always be initialized")
    }

    fn with_internal_mut<T>(&mut self, f: impl FnOnce(&mut Internal) -> T) -> T {
        let editor = self
            .0
            .take()
            .expect("Rich editor should always be initialized");

        // TODO: Handle multiple strong references somehow
        let mut internal =
            Arc::try_unwrap(editor).expect("Rich editor cannot have multiple strong references");

        // Clear cursor cache
        let _ = internal
            .selection
            .write()
            .expect("Write to cursor cache")
            .take();

        let result = f(&mut internal);

        self.0 = Some(Arc::new(internal));

        result
    }
}

impl rich_editor::Editor for Editor {
    fn with_text(text: &str) -> Self {
        let mut buffer = cosmic_text::Buffer::new_empty(cosmic_text::Metrics {
            font_size: 1.0,
            line_height: 1.0,
        });

        let mut font_system = text::font_system().write().expect("Write font system");

        buffer.set_text(
            text,
            &cosmic_text::Attrs::new(),
            cosmic_text::Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(font_system.raw(), false);

        Editor(Some(Arc::new(Internal {
            document: cosmic_text::Editor::new(buffer),
            version: font_system.version(),
            ..Default::default()
        })))
    }

    fn is_empty(&self) -> bool {
        let buffer = self.buffer();

        buffer.lines.is_empty() || (buffer.lines.len() == 1 && buffer.lines[0].text().is_empty())
    }

    fn line(&self, index: usize) -> Option<rich_editor::Line<'_>> {
        self.buffer()
            .lines
            .get(index)
            .map(|line| rich_editor::Line {
                text: Cow::Borrowed(line.text()),
                ending: match line.ending() {
                    cosmic_text::LineEnding::Lf => rich_editor::LineEnding::Lf,
                    cosmic_text::LineEnding::CrLf => rich_editor::LineEnding::CrLf,
                    cosmic_text::LineEnding::Cr => rich_editor::LineEnding::Cr,
                    cosmic_text::LineEnding::LfCr => rich_editor::LineEnding::LfCr,
                    cosmic_text::LineEnding::None => rich_editor::LineEnding::None,
                },
            })
    }

    fn line_count(&self) -> usize {
        self.buffer().lines.len()
    }

    fn copy(&self) -> Option<String> {
        self.internal().document.copy_selection()
    }

    fn selection(&self) -> Selection {
        let internal = self.internal();

        if let Ok(Some(cursor)) = internal.selection.read().as_deref() {
            return cursor.clone();
        }

        let cursor = internal.document.cursor();
        let buffer = buffer_from_editor(&internal.document);

        let cursor = match internal.document.selection_bounds() {
            Some((start, end)) => {
                let start_cursor = cosmic_text::Cursor::new(start.line, start.index);
                let end_cursor = cosmic_text::Cursor::new(end.line, end.index);

                let factor = 1.0 / internal.hint_factor;
                let regions = buffer
                    .layout_runs()
                    .flat_map(|run| {
                        // Empty lines within the selection range still need a
                        // visible indicator so the highlight looks continuous.
                        if run.glyphs.is_empty()
                            && run.line_i >= start_cursor.line
                            && run.line_i <= end_cursor.line
                        {
                            let w = run.line_height * 0.3;
                            let x = empty_line_x(run.x_offset, w, &buffer.lines, run.line_i);
                            return vec![
                                Rectangle {
                                    x,
                                    width: w,
                                    y: run.line_top,
                                    height: run.line_height,
                                } * factor,
                            ];
                        }

                        run.highlight(start_cursor, end_cursor)
                            .filter(|(_, width)| *width > 0.0)
                            .map(|(x, width)| {
                                Rectangle {
                                    x,
                                    width,
                                    y: run.line_top,
                                    height: run.line_height,
                                } * factor
                            })
                            .collect()
                    })
                    .collect();

                Selection::Range(regions)
            }
            _ => {
                let (caret_x, caret_y, caret_h) = caret_position(cursor, buffer);
                let f = 1.0 / internal.hint_factor;

                // Keep the 1px-wide caret within the editor bounds so it
                // isn't clipped on right-aligned (or end-of-line) text.
                let x = (caret_x * f).min(internal.bounds.width - 1.0).max(0.0);

                Selection::Caret(Rectangle::new(
                    Point::new(x, caret_y * f),
                    Size::new(1.0, caret_h * f),
                ))
            }
        };

        *internal.selection.write().expect("Write to cursor cache") = Some(cursor.clone());

        cursor
    }

    fn highlight_rect(&self, line: usize, from: usize, to: usize, f: &mut dyn FnMut(Rectangle)) {
        if from >= to {
            return;
        }

        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.document);
        let from_cursor = cosmic_text::Cursor::new(line, from);
        let to_cursor = cosmic_text::Cursor::new(line, to);
        let scale = 1.0 / internal.hint_factor;

        for run in buffer.layout_runs() {
            if run.line_i == line {
                for (x, w) in run.highlight(from_cursor, to_cursor) {
                    if w > 0.0 {
                        f(Rectangle {
                            x: x * scale,
                            width: w * scale,
                            y: run.line_top * scale,
                            height: run.line_height * scale,
                        });
                    }
                }
            }
        }
    }

    fn cursor(&self) -> Cursor {
        let editor = &self.internal().document;
        let cursor_pos = editor.cursor();

        // Use selection_bounds() to get the actual selected range.
        // This is important for Word/Line selections where the raw
        // Selection variant stores the click point, not the boundaries.
        match editor.selection_bounds() {
            Some((start, end)) => {
                let start_pos = Position {
                    line: start.line,
                    column: start.index,
                };
                let end_pos = Position {
                    line: end.line,
                    column: end.index,
                };

                // Place position at whichever bound the cursor is closest to
                if cursor_pos.line > end.line
                    || (cursor_pos.line == end.line && cursor_pos.index >= end.index)
                {
                    Cursor {
                        position: end_pos,
                        selection: Some(start_pos),
                    }
                } else {
                    Cursor {
                        position: start_pos,
                        selection: Some(end_pos),
                    }
                }
            }
            None => Cursor {
                position: Position {
                    line: cursor_pos.line,
                    column: cursor_pos.index,
                },
                selection: None,
            },
        }
    }

    fn perform(&mut self, action: Action) {
        let mut font_system = text::font_system().write().expect("Write font system");

        self.with_internal_mut(|internal| {
            let editor = &mut internal.document;

            match action {
                // Motion events
                Action::Move(motion) => {
                    if let Some((start, end)) = editor.selection_bounds() {
                        editor.set_selection(cosmic_text::Selection::None);

                        match motion {
                            Motion::Home
                            | Motion::End
                            | Motion::DocumentStart
                            | Motion::DocumentEnd => {
                                editor.action(
                                    font_system.raw(),
                                    cosmic_text::Action::Motion(to_motion(motion)),
                                );
                            }
                            _ => editor.set_cursor(match motion.direction() {
                                Direction::Left => start,
                                Direction::Right => end,
                            }),
                        }
                    } else {
                        editor.action(
                            font_system.raw(),
                            cosmic_text::Action::Motion(to_motion(motion)),
                        );
                    }
                }

                // Selection events
                Action::Select(motion) => {
                    let cursor = editor.cursor();

                    if editor.selection_bounds().is_none() {
                        editor.set_selection(cosmic_text::Selection::Normal(cursor));
                    }

                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Motion(to_motion(motion)),
                    );

                    // Deselect if selection matches cursor position
                    if let Some((start, end)) = editor.selection_bounds()
                        && start.line == end.line
                        && start.index == end.index
                    {
                        editor.set_selection(cosmic_text::Selection::None);
                    }
                }
                Action::SelectWord => {
                    let cursor = editor.cursor();

                    editor.set_selection(cosmic_text::Selection::Word(cursor));
                }
                Action::SelectLine => {
                    let cursor = editor.cursor();

                    editor.set_selection(cosmic_text::Selection::Line(cursor));
                }
                Action::SelectAll => {
                    let buffer = buffer_from_editor(editor);

                    if buffer.lines.len() > 1
                        || buffer
                            .lines
                            .first()
                            .is_some_and(|line| !line.text().is_empty())
                    {
                        let cursor = editor.cursor();

                        editor.set_selection(cosmic_text::Selection::Normal(cosmic_text::Cursor {
                            line: 0,
                            index: 0,
                            ..cursor
                        }));

                        editor.action(
                            font_system.raw(),
                            cosmic_text::Action::Motion(cosmic_text::Motion::BufferEnd),
                        );
                    }
                }

                // Editing events — no topmost_line_changed tracking
                Action::Edit(edit) => match edit {
                    Edit::Insert(c) => {
                        editor.action(font_system.raw(), cosmic_text::Action::Insert(c));
                    }
                    Edit::Paste(text) => {
                        editor.insert_string(&text, None);
                    }
                    Edit::Indent => {
                        editor.action(font_system.raw(), cosmic_text::Action::Indent);
                    }
                    Edit::Unindent => {
                        editor.action(font_system.raw(), cosmic_text::Action::Unindent);
                    }
                    Edit::Enter => {
                        editor.action(font_system.raw(), cosmic_text::Action::Enter);
                    }
                    Edit::Backspace => {
                        editor.action(font_system.raw(), cosmic_text::Action::Backspace);
                    }
                    Edit::Delete => {
                        editor.action(font_system.raw(), cosmic_text::Action::Delete);
                    }
                },

                // Mouse events
                Action::Click(position) => {
                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Click {
                            x: (position.x * internal.hint_factor) as i32,
                            y: (position.y * internal.hint_factor) as i32,
                        },
                    );
                }
                Action::Drag(position) => {
                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Drag {
                            x: (position.x * internal.hint_factor) as i32,
                            y: (position.y * internal.hint_factor) as i32,
                        },
                    );

                    // Deselect if selection matches cursor position
                    if let Some((start, end)) = editor.selection_bounds()
                        && start.line == end.line
                        && start.index == end.index
                    {
                        editor.set_selection(cosmic_text::Selection::None);
                    }
                }
                Action::Scroll { lines } => {
                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Scroll {
                            pixels: lines as f32 * buffer_from_editor(editor).metrics().line_height,
                        },
                    );
                }
            }
        });
    }

    fn move_to(&mut self, cursor: Cursor) {
        self.with_internal_mut(|internal| {
            // TODO: Expose `Affinity`
            internal.document.set_cursor(cosmic_text::Cursor {
                line: cursor.position.line,
                index: cursor.position.column,
                affinity: cosmic_text::Affinity::Before,
            });

            if let Some(selection) = cursor.selection {
                internal
                    .document
                    .set_selection(cosmic_text::Selection::Normal(cosmic_text::Cursor {
                        line: selection.line,
                        index: selection.column,
                        affinity: cosmic_text::Affinity::Before,
                    }));
            }
        });
    }

    fn bounds(&self) -> Size {
        self.internal().bounds
    }

    fn min_bounds(&self) -> Size {
        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.document);
        let (bounds, _has_rtl) = text::measure(buffer);
        let pad = buffer.vertical_pad();
        let mut bounds = bounds * (1.0 / internal.hint_factor);
        bounds.height += (pad.top + pad.bottom) / internal.hint_factor;
        bounds
    }

    fn visual_top_pad(&self) -> f32 {
        let internal = self.internal();
        text::visual_top_pad(buffer_from_editor(&internal.document)) / internal.hint_factor
    }

    fn visual_bottom_pad(&self) -> f32 {
        let internal = self.internal();
        text::visual_bottom_pad(buffer_from_editor(&internal.document)) / internal.hint_factor
    }

    fn hint_factor(&self) -> Option<f32> {
        let internal = self.internal();

        internal.hint.then_some(internal.hint_factor)
    }

    fn update(
        &mut self,
        new_bounds: Size,
        new_padding: Padding,
        new_font: Font,
        new_size: Pixels,
        new_line_height: LineHeight,
        new_letter_spacing: LetterSpacing,
        new_font_features: Vec<font::Feature>,
        new_font_variations: Vec<font::Variation>,
        new_wrapping: Wrapping,
        new_hint_factor: Option<f32>,
        new_default_style: Style,
    ) {
        self.with_internal_mut(|internal| {
            let mut font_system = text::font_system().write().expect("Write font system");

            let buffer = buffer_mut_from_editor(&mut internal.document);

            if font_system.version() != internal.version {
                log::trace!("Updating `FontSystem` of rich `Editor`...");

                for line in buffer.lines.iter_mut() {
                    line.reset();
                }

                internal.version = font_system.version();
            }

            let resized = new_size.0 * internal.hint_factor != buffer.metrics().font_size;
            let tracking_changed = new_letter_spacing != internal.letter_spacing
                || (resized && !internal.tracking.pixels.is_empty());

            // Rebase inherited attributes without replacing the authored spans.
            if new_font != internal.font
                || new_letter_spacing != internal.letter_spacing
                || new_font_features != internal.font_features
                || new_font_variations != internal.font_variations
            {
                internal.font = new_font;
                if let font::Family::Name(name) = new_font.family {
                    let _ = internal.font_names.insert(name);
                }
                internal.letter_spacing = new_letter_spacing;
                internal.font_features = new_font_features;
                internal.font_variations = new_font_variations;
            }

            let restyle = new_default_style != internal.default_style;
            if restyle || tracking_changed {
                internal.default_style = new_default_style;

                let base_attrs = text::to_attributes(
                    internal.font,
                    Em::ZERO,
                    &internal.font_features,
                    &internal.font_variations,
                );
                let default_attrs = style_to_attrs(
                    &internal.default_style,
                    &base_attrs,
                    internal.line_height_ratio,
                );

                let tracking = &mut internal.tracking;
                let spacing = internal.default_style.letter_spacing.or_else(|| {
                    (new_letter_spacing != LetterSpacing::ZERO).then_some(new_letter_spacing)
                });
                for line in buffer.lines.iter_mut() {
                    let old_defaults = line.attrs_list().defaults();
                    let mut defaults = if restyle {
                        default_attrs.clone()
                    } else {
                        old_defaults.clone()
                    };
                    let spacing = if Explicit::from_bits_truncate(old_defaults.metadata)
                        .contains(Explicit::PARAGRAPH_TRACKING)
                    {
                        defaults.metadata = old_defaults.metadata;
                        tracking.get(&old_defaults)
                    } else {
                        spacing
                    };
                    tracking.apply(&mut defaults, spacing, new_size);
                    let old_spans: Vec<_> = line
                        .attrs_list()
                        .spans()
                        .into_iter()
                        .map(|(range, span)| (range.clone(), span.as_attrs()))
                        .collect();
                    let mut new_list = cosmic_text::AttrsList::new(&defaults);
                    for (range, mut attrs) in old_spans {
                        rebase_attrs(&mut attrs, &old_defaults, &defaults, tracking, new_size);
                        new_list.add_span(range, &attrs);
                    }
                    let _ = line.set_attrs_list(new_list);
                }
            }

            let metrics = buffer.metrics();
            let new_line_height = new_line_height.to_absolute(new_size);
            let mut hinting_changed = false;

            let new_hint_factor = text::hint_factor(new_size, new_hint_factor);

            if new_hint_factor != internal.hint.then_some(internal.hint_factor) {
                internal.hint = new_hint_factor.is_some();
                internal.hint_factor = new_hint_factor.unwrap_or(1.0);

                buffer.set_hinting(if internal.hint {
                    cosmic_text::Hinting::Enabled
                } else {
                    cosmic_text::Hinting::Disabled
                });

                hinting_changed = true;
            }

            if new_size.0 != metrics.font_size
                || new_line_height.0 != metrics.line_height
                || hinting_changed
            {
                log::trace!("Updating `Metrics` of rich `Editor`...");

                buffer.set_metrics(cosmic_text::Metrics::new(
                    new_size.0 * internal.hint_factor,
                    new_line_height.0 * internal.hint_factor,
                ));
            }

            // Track line_height_ratio for formatting reference
            internal.line_height_ratio = new_line_height.0 / new_size.0;

            let new_wrap = text::to_wrap(new_wrapping);

            if new_wrap != buffer.wrap() {
                log::trace!("Updating `Wrap` strategy of rich `Editor`...");

                buffer.set_wrap(new_wrap);
            }

            buffer.set_vertical_pad(cosmic_text::VerticalPad {
                top: new_padding.top * internal.hint_factor,
                bottom: new_padding.bottom * internal.hint_factor,
            });

            if new_bounds != internal.bounds || hinting_changed {
                log::trace!("Updating size of rich `Editor`...");

                buffer.set_size(
                    Some(new_bounds.width * internal.hint_factor),
                    Some(new_bounds.height * internal.hint_factor),
                );

                internal.bounds = new_bounds;
            }

            internal.document.shape_as_needed(font_system.raw(), false);
        });
    }

    fn set_span_style(&mut self, line: usize, range: Range<usize>, style: &Style) {
        self.with_internal_mut(|internal| {
            if let Some(font) = style.font {
                internal.register_font(font);
            }
            let buffer = buffer_mut_from_editor(&mut internal.document);
            let size = Pixels(buffer.metrics().font_size / internal.hint_factor);
            if let Some(buffer_line) = buffer.lines.get_mut(line) {
                let base = buffer_line.attrs_list().defaults();
                let mut attrs = style_to_attrs(style, &base, internal.line_height_ratio);
                attrs.metadata = if !buffer_line.text().is_empty() {
                    Explicit::from_style(style).bits()
                } else if style.letter_spacing.is_some() {
                    Explicit::PARAGRAPH_TRACKING.bits()
                } else {
                    base.metadata
                };
                let spacing = style
                    .letter_spacing
                    .or_else(|| internal.tracking.get(&base));
                internal.tracking.apply(&mut attrs, spacing, size);

                if buffer_line.text().is_empty() {
                    // Empty lines have no characters to span. Update the
                    // line defaults so the style applies to future input
                    // and is visible in `style_at` / cursor queries.
                    let mut new_list = cosmic_text::AttrsList::new(&attrs);
                    // Re-add any existing spans (shouldn't be any, but be safe)
                    for (range, span_attrs) in buffer_line.attrs_list().spans() {
                        new_list.add_span(range.clone(), &span_attrs.as_attrs());
                    }
                    let _ = buffer_line.set_attrs_list(new_list);
                } else {
                    let mut new_list = buffer_line.attrs_list().clone();
                    new_list.add_span(range, &attrs);
                    let _ = buffer_line.set_attrs_list(new_list);
                }
            }
        });
    }

    fn set_paragraph_style(&mut self, line: usize, style: &paragraph::Style) {
        self.with_internal_mut(|internal| {
            if let Some(font) = style.style.font {
                internal.register_font(font);
            }
            let buffer = buffer_mut_from_editor(&mut internal.document);

            // Read buffer font_size (unhinted) before taking a mutable borrow on the line.
            let buffer_font_size = buffer.metrics().font_size
                / if internal.hint {
                    internal.hint_factor
                } else {
                    1.0
                };

            let lh_ratio = style
                .line_height
                .map(|lh: LineHeight| lh.to_absolute(Pixels(buffer_font_size)).0 / buffer_font_size)
                .unwrap_or(internal.line_height_ratio);

            if let Some(buffer_line) = buffer.lines.get_mut(line) {
                // Set default attrs for the line
                let base_attrs = text::to_attributes(
                    internal.font,
                    Em::ZERO,
                    &internal.font_features,
                    &internal.font_variations,
                );
                let mut defaults = style_to_attrs(&style.style, &base_attrs, lh_ratio);

                // If line_height is set but size is not, we still need per-line
                // metrics so cosmic-text uses the paragraph's line_height.
                if style.line_height.is_some() && style.style.size.is_none() {
                    defaults = defaults.metrics(cosmic_text::Metrics::new(
                        buffer_font_size,
                        buffer_font_size * lh_ratio,
                    ));
                }

                let size = Pixels(buffer_font_size);
                if style.style.letter_spacing.is_some() {
                    defaults.metadata = Explicit::PARAGRAPH_TRACKING.bits();
                }
                let spacing = style
                    .style
                    .letter_spacing
                    .or(internal.default_style.letter_spacing)
                    .or_else(|| {
                        (internal.letter_spacing != LetterSpacing::ZERO)
                            .then_some(internal.letter_spacing)
                    });
                internal.tracking.apply(&mut defaults, spacing, size);

                // Rebuild AttrsList with new defaults, preserving spans
                let old_defaults = buffer_line.attrs_list().defaults();
                let old_spans: Vec<_> = buffer_line
                    .attrs_list()
                    .spans()
                    .into_iter()
                    .map(|(range, span)| (range.clone(), span.as_attrs()))
                    .collect();
                let mut new_list = cosmic_text::AttrsList::new(&defaults);
                for (range, mut attrs) in old_spans {
                    rebase_attrs(
                        &mut attrs,
                        &old_defaults,
                        &defaults,
                        &mut internal.tracking,
                        size,
                    );
                    new_list.add_span(range, &attrs);
                }
                let _ = buffer_line.set_attrs_list(new_list);

                // Set alignment
                if let Some(align) = style.alignment {
                    let _ = buffer_line.set_align(text::to_align(align));
                }
            }
        });
    }

    fn align_x(&mut self, alignment: Alignment) {
        self.with_internal_mut(|internal| {
            let old = internal.default_alignment;
            let new_align = text::to_align(alignment);
            let buffer = buffer_mut_from_editor(&mut internal.document);

            if alignment != old {
                let old_align = text::to_align(old);
                for line in buffer.lines.iter_mut() {
                    let current = line.align();
                    if current == old_align || current.is_none() {
                        let _ = line.set_align(new_align);
                    }
                }
                internal.default_alignment = alignment;
            } else if new_align.is_some() {
                // Default unchanged, but ensure newly-created lines get it.
                for line in buffer.lines.iter_mut() {
                    if line.align().is_none() {
                        let _ = line.set_align(new_align);
                    }
                }
            }
        });
    }

    fn set_margin_left(&mut self, line: usize, margin: f32) {
        self.with_internal_mut(|internal| {
            let buffer = buffer_mut_from_editor(&mut internal.document);
            if let Some(buffer_line) = buffer.lines.get_mut(line) {
                let _ = buffer_line.set_margin_left(margin);
            }
        });
    }

    fn set_paragraph_spacing(&mut self, line: usize, top: f32, bottom: f32) {
        self.with_internal_mut(|internal| {
            let buffer = buffer_mut_from_editor(&mut internal.document);
            if let Some(buffer_line) = buffer.lines.get_mut(line) {
                let _ = buffer_line.set_margin_top(top);
                let _ = buffer_line.set_margin_bottom(bottom);
            }
        });
    }

    fn line_geometry(&self, line: usize) -> Option<rich_editor::paragraph::Geometry> {
        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.document);
        for run in buffer.layout_runs() {
            if run.line_i == line {
                return Some(rich_editor::paragraph::Geometry {
                    line_top: run.line_top,
                    line_height: run.line_height,
                    baseline_y: run.line_y,
                    x_offset: run.x_offset,
                });
            }
            if run.line_i > line {
                break;
            }
        }
        None
    }

    fn span_style_at(&self, line: usize, column: usize) -> Style {
        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.document);
        let Some(bl) = buffer.lines.get(line) else {
            return Style::default();
        };
        if bl.text().is_empty() {
            return Style::default();
        }
        let idx = if column > 0 && column >= bl.text().len() {
            column - 1
        } else {
            column
        };
        let defaults = bl.attrs_list().defaults();
        let span = bl.attrs_list().get_span(idx);
        attrs_to_style(&span, &defaults, &internal.font_names, &internal.tracking)
    }

    fn paragraph_style_at(&self, line: usize) -> paragraph::Style {
        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.document);
        buffer
            .lines
            .get(line)
            .map(|bl| {
                let defaults = bl.attrs_list().defaults();

                // Extract per-paragraph line_height from metrics_opt.
                let line_height = defaults.metrics_opt.map(|m| {
                    let m: cosmic_text::Metrics = m.into();
                    if m.font_size > 0.0 {
                        LineHeight::Relative(m.line_height / m.font_size)
                    } else {
                        LineHeight::Relative(internal.line_height_ratio)
                    }
                });

                paragraph::Style {
                    style: attrs_to_effective_style(
                        &defaults,
                        &internal.font_names,
                        &internal.tracking,
                    ),
                    alignment: bl.align().map(|a| match a {
                        cosmic_text::Align::Left => Alignment::Left,
                        cosmic_text::Align::Center => Alignment::Center,
                        cosmic_text::Align::Right => Alignment::Right,
                        cosmic_text::Align::Justified => Alignment::Justified,
                        cosmic_text::Align::End => Alignment::Default,
                    }),
                    spacing_after: None,
                    line_height,
                    ..Default::default()
                }
            })
            .unwrap_or_default()
    }

    fn scroll_by(&mut self, pixels: f32) {
        self.with_internal_mut(|internal| {
            let mut font_system = text::font_system().write().expect("Write font system");
            internal
                .document
                .action(font_system.raw(), cosmic_text::Action::Scroll { pixels });
        });
    }

    fn set_scrollable(&mut self, scrollable: bool) {
        use cosmic_text::Edit as _;
        self.with_internal_mut(|internal| {
            internal.document.set_scrollable(scrollable);
        });
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self(Some(Arc::new(Internal::default())))
    }
}

impl PartialEq for Internal {
    fn eq(&self, other: &Self) -> bool {
        self.font == other.font
            && self.letter_spacing == other.letter_spacing
            && self.bounds == other.bounds
            && buffer_from_editor(&self.document).metrics()
                == buffer_from_editor(&other.document).metrics()
    }
}

impl Default for Internal {
    fn default() -> Self {
        Self {
            document: cosmic_text::Editor::new(cosmic_text::Buffer::new_empty(
                cosmic_text::Metrics {
                    font_size: 1.0,
                    line_height: 1.0,
                },
            )),
            selection: RwLock::new(None),
            font: Font::default(),
            bounds: Size::ZERO,
            hint: false,
            hint_factor: 1.0,
            version: text::Version::default(),
            letter_spacing: LetterSpacing::ZERO,
            tracking: Tracking::default(),
            font_features: Vec::new(),
            font_variations: Vec::new(),
            line_height_ratio: 1.3,
            default_alignment: Alignment::Default,
            default_style: Style::default(),
            font_names: HashSet::new(),
        }
    }
}

impl Internal {
    fn register_font(&mut self, font: Font) {
        if let font::Family::Name(name) = font.family {
            let _ = self.font_names.insert(name);
        }
    }
}

impl fmt::Debug for Internal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Internal")
            .field("font", &self.font)
            .field("bounds", &self.bounds)
            .finish()
    }
}

/// A weak reference to an [`Editor`].
#[derive(Debug, Clone)]
pub struct Weak {
    raw: sync::Weak<Internal>,
    /// The bounds of the [`Editor`].
    pub bounds: Size,
}

impl Weak {
    /// Tries to update the reference into an [`Editor`].
    pub fn upgrade(&self) -> Option<Editor> {
        self.raw.upgrade().map(Some).map(Editor)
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

// A span can deliberately set the current paragraph value. Keep that distinction in
// the rich editor's private cosmic-text buffer when serializing or changing defaults.
bitflags::bitflags! {
    struct Explicit: usize {
        const BOLD = 1;
        const ITALIC = 1 << 1;
        const UNDERLINE = 1 << 2;
        const STRIKE = 1 << 3;
        const FONT = 1 << 4;
        const SIZE = 1 << 5;
        const COLOR = 1 << 6;
        const TRACKING = 1 << 7;
        const OPTICAL_SIZE = 1 << 8;
        const PARAGRAPH_TRACKING = 1 << 9;
    }
}

impl Explicit {
    fn from_style(style: &Style) -> Self {
        let mut fields = Self::empty();
        fields.set(Self::BOLD, style.bold.is_some());
        fields.set(Self::ITALIC, style.italic.is_some());
        fields.set(Self::UNDERLINE, style.underline.is_some());
        fields.set(Self::STRIKE, style.strikethrough.is_some());
        fields.set(Self::FONT, style.font.is_some());
        fields.set(Self::SIZE, style.size.is_some());
        fields.set(Self::COLOR, style.color.is_some());
        fields.set(Self::TRACKING, style.letter_spacing.is_some());
        fields.set(Self::OPTICAL_SIZE, style.optical_size.is_some());
        fields
    }
}

// Cosmic stores only em. Keep the authored pixel values in the editor so
// resizing and copying a span never round-trip them through its old font size.
// The high metadata bits travel with the formatting during edits.
#[derive(Default)]
struct Tracking {
    pixels: Vec<Pixels>,
}

impl Tracking {
    const SHIFT: u32 = Explicit::all().bits().ilog2() + 1;

    fn get(&self, attrs: &cosmic_text::Attrs<'_>) -> Option<LetterSpacing> {
        match attrs.metadata >> Self::SHIFT {
            0 => attrs.letter_spacing_opt.map(|value| Em(value.0).into()),
            i => Some(self.pixels[i - 1].into()),
        }
    }

    fn apply(
        &mut self,
        attrs: &mut cosmic_text::Attrs<'_>,
        spacing: Option<LetterSpacing>,
        size: Pixels,
    ) {
        attrs.metadata &= Explicit::all().bits();
        if let Some(LetterSpacing::Pixels(px)) = spacing {
            let index = self
                .pixels
                .iter()
                .position(|&value| value == px)
                .unwrap_or_else(|| {
                    self.pixels.push(px);
                    self.pixels.len() - 1
                });
            attrs.metadata |= (index + 1) << Self::SHIFT;
        }
        let size = attrs
            .metrics_opt
            .map_or(size, |m| Pixels(cosmic_text::Metrics::from(m).font_size));
        attrs.letter_spacing_opt =
            spacing.map(|value| cosmic_text::LetterSpacing(value.to_em(size).0));
    }
}

fn rebase_attrs<'a>(
    attrs: &mut cosmic_text::Attrs<'a>,
    old_defaults: &cosmic_text::Attrs<'_>,
    new_defaults: &cosmic_text::Attrs<'a>,
    tracking: &mut Tracking,
    size: Pixels,
) {
    let explicit = Explicit::from_bits_truncate(attrs.metadata);
    if !explicit.contains(Explicit::COLOR) && attrs.color_opt == old_defaults.color_opt {
        attrs.color_opt = new_defaults.color_opt;
    }
    if !explicit.contains(Explicit::FONT) && attrs.family == old_defaults.family {
        attrs.family = new_defaults.family;
    }
    if !explicit.contains(Explicit::BOLD) && attrs.weight == old_defaults.weight {
        attrs.weight = new_defaults.weight;
    }
    if !explicit.contains(Explicit::ITALIC) && attrs.style == old_defaults.style {
        attrs.style = new_defaults.style;
    }
    if attrs.stretch == old_defaults.stretch {
        attrs.stretch = new_defaults.stretch;
    }
    if !explicit.contains(Explicit::SIZE) && attrs.metrics_opt == old_defaults.metrics_opt {
        attrs.metrics_opt = new_defaults.metrics_opt;
    }
    let spacing = if explicit.contains(Explicit::TRACKING) {
        tracking.get(attrs)
    } else {
        tracking.get(new_defaults)
    };
    tracking.apply(attrs, spacing, size);
    if !explicit.contains(Explicit::OPTICAL_SIZE) && attrs.optical_size == old_defaults.optical_size
    {
        attrs.optical_size = new_defaults.optical_size;
    }
    let underline = attrs.text_decoration.underline;
    let strike = attrs.text_decoration.strikethrough;
    if attrs.text_decoration == old_defaults.text_decoration {
        attrs.text_decoration = new_defaults.text_decoration;
    }
    if explicit.contains(Explicit::UNDERLINE) {
        attrs.text_decoration.underline = underline;
    }
    if explicit.contains(Explicit::STRIKE) {
        attrs.text_decoration.strikethrough = strike;
    }
}

fn style_to_attrs<'a>(
    style: &Style,
    base: &cosmic_text::Attrs<'a>,
    line_height_ratio: f32,
) -> cosmic_text::Attrs<'a> {
    let mut attrs = base.clone();

    if let Some(bold) = style.bold {
        attrs = attrs.weight(if bold {
            cosmic_text::Weight::BOLD
        } else {
            cosmic_text::Weight::NORMAL
        });
    }

    if let Some(italic) = style.italic {
        attrs = attrs.style(if italic {
            cosmic_text::Style::Italic
        } else {
            cosmic_text::Style::Normal
        });
    }

    if let Some(underline) = style.underline {
        attrs.text_decoration.underline = if underline {
            cosmic_text::UnderlineStyle::Single
        } else {
            cosmic_text::UnderlineStyle::None
        };
    }

    if let Some(strikethrough) = style.strikethrough {
        attrs.text_decoration.strikethrough = strikethrough;
    }

    if let Some(size) = style.size {
        attrs = attrs.metrics(cosmic_text::Metrics::new(size, size * line_height_ratio));
    }

    if let Some(color) = style.color {
        attrs = attrs.color(text::to_color(color));
    }

    if let Some(opsz) = style.optical_size {
        attrs = attrs.optical_size(match opsz {
            font::OpticalSize::Auto => cosmic_text::OpticalSize::Auto,
            font::OpticalSize::Fixed(bits) => cosmic_text::OpticalSize::Fixed(f32::from_bits(bits)),
            font::OpticalSize::None => cosmic_text::OpticalSize::None,
        });
    }

    if let Some(font) = style.font {
        // Build new attrs from the font, then re-apply non-font style
        let mut font_attrs = text::to_attributes(font, Em::ZERO, &[], &[]);

        // Preserve bold/italic/size/color from the style
        if let Some(bold) = style.bold {
            font_attrs = font_attrs.weight(if bold {
                cosmic_text::Weight::BOLD
            } else {
                cosmic_text::Weight::NORMAL
            });
        } else {
            font_attrs = font_attrs.weight(attrs.weight);
        }

        if let Some(italic) = style.italic {
            font_attrs = font_attrs.style(if italic {
                cosmic_text::Style::Italic
            } else {
                cosmic_text::Style::Normal
            });
        } else {
            font_attrs = font_attrs.style(attrs.style);
        }

        if let Some(size) = style.size {
            font_attrs =
                font_attrs.metrics(cosmic_text::Metrics::new(size, size * line_height_ratio));
        } else if let Some(m) = attrs.metrics_opt {
            let m: cosmic_text::Metrics = m.into();
            font_attrs = font_attrs.metrics(cosmic_text::Metrics::new(m.font_size, m.line_height));
        }

        if let Some(color) = style.color {
            font_attrs = font_attrs.color(text::to_color(color));
        } else if let Some(c) = attrs.color_opt {
            font_attrs.color_opt = Some(c);
        }

        font_attrs.text_decoration = attrs.text_decoration;
        font_attrs.letter_spacing_opt = attrs.letter_spacing_opt;
        font_attrs.optical_size = attrs.optical_size;

        attrs = font_attrs;
    }

    attrs
}

fn attrs_to_style(
    attrs: &cosmic_text::Attrs<'_>,
    defaults: &cosmic_text::Attrs<'_>,
    font_names: &HashSet<&'static str>,
    tracking: &Tracking,
) -> Style {
    let explicit = Explicit::from_bits_truncate(attrs.metadata);
    let font = if explicit.contains(Explicit::FONT) || attrs.family != defaults.family {
        Some(Font {
            family: from_family(attrs.family, font_names),
            ..Font::default()
        })
    } else {
        None
    };

    let bold = attrs.weight >= cosmic_text::Weight::BOLD;
    let bold_default = defaults.weight >= cosmic_text::Weight::BOLD;
    let italic = attrs.style == cosmic_text::Style::Italic;
    let italic_default = defaults.style == cosmic_text::Style::Italic;
    let underline = attrs.text_decoration.underline != cosmic_text::UnderlineStyle::None;
    let underline_default = defaults.text_decoration.underline != cosmic_text::UnderlineStyle::None;
    let strikethrough = attrs.text_decoration.strikethrough;
    let strikethrough_default = defaults.text_decoration.strikethrough;

    Style {
        bold: (explicit.contains(Explicit::BOLD) || bold != bold_default).then_some(bold),
        italic: (explicit.contains(Explicit::ITALIC) || italic != italic_default).then_some(italic),
        underline: (explicit.contains(Explicit::UNDERLINE) || underline != underline_default)
            .then_some(underline),
        strikethrough: (explicit.contains(Explicit::STRIKE)
            || strikethrough != strikethrough_default)
            .then_some(strikethrough),
        color: attrs
            .color_opt
            .filter(|_| explicit.contains(Explicit::COLOR) || attrs.color_opt != defaults.color_opt)
            .map(|c| Color::from_rgba8(c.r(), c.g(), c.b(), c.a() as f32 / 255.0)),
        letter_spacing: if explicit.contains(Explicit::TRACKING)
            || tracking.get(attrs) != tracking.get(defaults)
        {
            tracking.get(attrs)
        } else {
            None
        },
        size: if explicit.contains(Explicit::SIZE) || attrs.metrics_opt != defaults.metrics_opt {
            attrs.metrics_opt.map(|m| {
                let m: cosmic_text::Metrics = m.into();
                m.font_size
            })
        } else {
            None
        },
        font,
        optical_size: if explicit.contains(Explicit::OPTICAL_SIZE)
            || attrs.optical_size != defaults.optical_size
        {
            Some(match attrs.optical_size {
                cosmic_text::OpticalSize::Auto => font::OpticalSize::Auto,
                cosmic_text::OpticalSize::Fixed(v) => font::OpticalSize::Fixed(v.to_bits()),
                cosmic_text::OpticalSize::None => font::OpticalSize::None,
            })
        } else {
            None
        },
    }
}

fn attrs_to_effective_style(
    attrs: &cosmic_text::Attrs<'_>,
    font_names: &HashSet<&'static str>,
    tracking: &Tracking,
) -> Style {
    Style {
        bold: Some(attrs.weight >= cosmic_text::Weight::BOLD),
        italic: Some(attrs.style == cosmic_text::Style::Italic),
        underline: Some(attrs.text_decoration.underline != cosmic_text::UnderlineStyle::None),
        strikethrough: Some(attrs.text_decoration.strikethrough),
        color: attrs
            .color_opt
            .map(|c| Color::from_rgba8(c.r(), c.g(), c.b(), c.a() as f32 / 255.0)),
        letter_spacing: tracking.get(attrs),
        size: attrs.metrics_opt.map(|m| {
            let m: cosmic_text::Metrics = m.into();
            m.font_size
        }),
        font: match attrs.family {
            cosmic_text::Family::SansSerif => None,
            family => Some(Font {
                family: from_family(family, font_names),
                ..Font::default()
            }),
        },
        optical_size: match attrs.optical_size {
            cosmic_text::OpticalSize::None => None,
            cosmic_text::OpticalSize::Auto => Some(font::OpticalSize::Auto),
            cosmic_text::OpticalSize::Fixed(v) => Some(font::OpticalSize::Fixed(v.to_bits())),
        },
    }
}

fn from_family(
    family: cosmic_text::Family<'_>,
    font_names: &HashSet<&'static str>,
) -> font::Family {
    match family {
        cosmic_text::Family::Name(name) => {
            font::Family::Name(font_names.get(name).copied().expect(
                "Font name must have been registered via set_span_style or set_paragraph_style",
            ))
        }
        cosmic_text::Family::SansSerif => font::Family::SansSerif,
        cosmic_text::Family::Serif => font::Family::Serif,
        cosmic_text::Family::Cursive => font::Family::Cursive,
        cosmic_text::Family::Fantasy => font::Family::Fantasy,
        cosmic_text::Family::Monospace => font::Family::Monospace,
    }
}

/// Find the caret rectangle for a cursor using layout runs.
///
/// Returns `(x, y, line_height)` in hinted (physical) pixels, where
/// For an empty line, adjust `x_offset` so that a visual indicator of the
/// given `width` stays within the line rather than extending past the right
/// edge (which is what happens with right-aligned text).
fn empty_line_x(
    x_offset: f32,
    width: f32,
    lines: &[cosmic_text::BufferLine],
    line_i: usize,
) -> f32 {
    match lines.get(line_i).and_then(cosmic_text::BufferLine::align) {
        Some(cosmic_text::Align::Right) | Some(cosmic_text::Align::End) => x_offset - width,
        Some(cosmic_text::Align::Center) => x_offset - width / 2.0,
        _ => x_offset,
    }
}

/// `line_height` comes from the matching layout run so it reflects
/// per-line variable heights.
fn caret_position(cursor: cosmic_text::Cursor, buffer: &cosmic_text::Buffer) -> (f32, f32, f32) {
    for run in buffer.layout_runs() {
        if run.line_i != cursor.line {
            continue;
        }

        let start = run.glyphs.first().map(|g| g.start).unwrap_or(0);
        let end = run.glyphs.last().map(|g| g.end).unwrap_or(0);

        // Check if cursor falls on this visual line
        let on_this_line = if start > cursor.index {
            false
        } else {
            match cursor.affinity {
                cosmic_text::Affinity::Before => cursor.index <= end,
                cosmic_text::Affinity::After => cursor.index < end,
            }
        };

        if on_this_line {
            let x = run
                .glyphs
                .iter()
                .take_while(|glyph| cursor.index > glyph.start)
                .last()
                .map(|g| g.x + g.w)
                .unwrap_or_else(|| run.glyphs.first().map(|g| g.x).unwrap_or(run.x_offset));

            return (x, run.line_top, run.line_height);
        }
    }

    // Cursor is past the last run — use the end of the last run on the cursor's line
    let mut last_x = 0.0;
    let mut last_y = 0.0;
    let mut last_h = buffer.metrics().line_height;
    for run in buffer.layout_runs() {
        if run.line_i == cursor.line {
            last_x = run.glyphs.last().map(|g| g.x + g.w).unwrap_or(run.x_offset);
            last_y = run.line_top;
            last_h = run.line_height;
        }
    }

    (last_x, last_y, last_h)
}

fn to_motion(motion: Motion) -> cosmic_text::Motion {
    match motion {
        Motion::Left => cosmic_text::Motion::Left,
        Motion::Right => cosmic_text::Motion::Right,
        Motion::Up => cosmic_text::Motion::Up,
        Motion::Down => cosmic_text::Motion::Down,
        Motion::WordLeft => cosmic_text::Motion::LeftWord,
        Motion::WordRight => cosmic_text::Motion::RightWord,
        Motion::Home => cosmic_text::Motion::Home,
        Motion::End => cosmic_text::Motion::End,
        Motion::PageUp => cosmic_text::Motion::PageUp,
        Motion::PageDown => cosmic_text::Motion::PageDown,
        Motion::DocumentStart => cosmic_text::Motion::BufferStart,
        Motion::DocumentEnd => cosmic_text::Motion::BufferEnd,
    }
}

fn buffer_from_editor<'a, 'b>(editor: &'a impl cosmic_text::Edit<'b>) -> &'a cosmic_text::Buffer
where
    'b: 'a,
{
    match editor.buffer_ref() {
        cosmic_text::BufferRef::Owned(buffer) => buffer,
        cosmic_text::BufferRef::Borrowed(buffer) => buffer,
        cosmic_text::BufferRef::Arc(buffer) => buffer,
    }
}

fn buffer_mut_from_editor<'a, 'b>(
    editor: &'a mut impl cosmic_text::Edit<'b>,
) -> &'a mut cosmic_text::Buffer
where
    'b: 'a,
{
    match editor.buffer_ref_mut() {
        cosmic_text::BufferRef::Owned(buffer) => buffer,
        cosmic_text::BufferRef::Borrowed(buffer) => buffer,
        cosmic_text::BufferRef::Arc(_buffer) => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::rich_editor::Editor as _;

    fn editor(text: &str) -> Editor {
        let mut ed = Editor::with_text(text);
        // Trigger layout so buffer lines are shaped.
        ed.update(
            Size::new(200.0, 200.0),
            Padding::ZERO,
            Font::default(),
            Pixels(16.0),
            LineHeight::default(),
            LetterSpacing::ZERO,
            Vec::new(),
            Vec::new(),
            Wrapping::Word,
            None,
            Style::default(),
        );
        ed
    }

    fn line_align(ed: &Editor, line: usize) -> Option<cosmic_text::Align> {
        ed.buffer()
            .lines
            .get(line)
            .and_then(cosmic_text::BufferLine::align)
    }

    #[test]
    fn letter_spacing_survives_resizing_and_distinguishes_inherited_tracking() {
        let mut ed = editor("AB");
        let mut style = Style {
            size: Some(10.0),
            ..Style::default()
        };
        ed.set_span_style(0, 0..1, &style);
        style.size = None;
        style.letter_spacing = Some(Pixels(-1.0).into());
        ed.set_span_style(0, 1..2, &style);

        for size in [20.0, 16.0] {
            ed.update(
                Size::new(200.0, 200.0),
                Padding::ZERO,
                Font::default(),
                Pixels(size),
                LineHeight::default(),
                Pixels(1.0).into(),
                Vec::new(),
                Vec::new(),
                Wrapping::Word,
                None,
                Style::default(),
            );
            let attrs = ed.buffer().lines[0].attrs_list();
            let at = |i| attrs.get_span(i).letter_spacing_opt.map(|s| s.0);
            assert_eq!(at(0), Some(0.1));
            assert_eq!(at(1), Some(-1.0 / size));
            assert_eq!(ed.span_style_at(0, 0).letter_spacing, None);
            assert_eq!(ed.span_style_at(0, 1).letter_spacing, style.letter_spacing);
        }
    }

    #[test]
    fn default_alignment_applies_to_all_lines() {
        let mut ed = editor("line one\nline two\nline three");

        // Initially no explicit alignment.
        assert_eq!(line_align(&ed, 0), None);
        assert_eq!(line_align(&ed, 1), None);
        assert_eq!(line_align(&ed, 2), None);

        ed.align_x(Alignment::Center);

        assert_eq!(line_align(&ed, 0), Some(cosmic_text::Align::Center));
        assert_eq!(line_align(&ed, 1), Some(cosmic_text::Align::Center));
        assert_eq!(line_align(&ed, 2), Some(cosmic_text::Align::Center));
    }

    #[test]
    fn default_alignment_preserves_explicit() {
        let mut ed = editor("line one\nline two\nline three");

        // Explicitly right-align line 1 via paragraph style.
        ed.set_paragraph_style(
            1,
            &rich_editor::paragraph::Style {
                alignment: Some(Alignment::Right),
                ..Default::default()
            },
        );
        assert_eq!(line_align(&ed, 1), Some(cosmic_text::Align::Right));

        // Set default to center — line 1 should stay Right.
        ed.align_x(Alignment::Center);

        assert_eq!(line_align(&ed, 0), Some(cosmic_text::Align::Center));
        assert_eq!(
            line_align(&ed, 1),
            Some(cosmic_text::Align::Right),
            "explicitly set line should keep its alignment"
        );
        assert_eq!(line_align(&ed, 2), Some(cosmic_text::Align::Center));
    }

    #[test]
    fn changing_default_updates_non_explicit_lines() {
        let mut ed = editor("aaa\nbbb");

        ed.align_x(Alignment::Center);
        assert_eq!(line_align(&ed, 0), Some(cosmic_text::Align::Center));
        assert_eq!(line_align(&ed, 1), Some(cosmic_text::Align::Center));

        // Change default to right.
        ed.align_x(Alignment::Right);
        assert_eq!(line_align(&ed, 0), Some(cosmic_text::Align::Right));
        assert_eq!(line_align(&ed, 1), Some(cosmic_text::Align::Right));
    }

    #[test]
    fn setting_default_to_default_restores_none() {
        let mut ed = editor("hello");

        ed.align_x(Alignment::Center);
        assert_eq!(line_align(&ed, 0), Some(cosmic_text::Align::Center));

        // Setting back to Default should restore None.
        ed.align_x(Alignment::Default);
        assert_eq!(line_align(&ed, 0), None);
    }

    #[test]
    fn same_default_is_noop() {
        let mut ed = editor("hello");

        ed.align_x(Alignment::Center);
        assert_eq!(line_align(&ed, 0), Some(cosmic_text::Align::Center));

        // Setting the same value again should not change anything.
        ed.align_x(Alignment::Center);
        assert_eq!(line_align(&ed, 0), Some(cosmic_text::Align::Center));
    }
}
