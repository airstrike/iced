//! Draw and edit text.
use crate::core::font;
use crate::core::text::editor::{self, Action, Cursor, Direction, Edit, Motion, Selection};
use crate::core::text::highlighter;
use crate::core::text::{Alignment, LineHeight, Parser, Position, Wrapping};
use crate::core::{Em, Font, LetterSpacing, Pixels, Point, Size};
use crate::text;

use cosmic_text::Edit as _;

use std::borrow::Cow;
use std::fmt;
use std::sync::{self, Arc, RwLock};

/// A multi-line text editor.
#[derive(Debug, PartialEq)]
pub struct Editor(Option<Arc<Internal>>);

struct Internal {
    editor: cosmic_text::Editor<'static>,
    /// Where Up and Down aim for on the lines they reach, in physical pixels:
    /// the column the caret had before the first of them.
    preferred_x: Option<f32>,
    selection: RwLock<Option<Selection>>,
    history: History,
    font: Font,
    bounds: Size,
    alignment: Alignment,
    topmost_line_changed: Option<usize>,
    hint: bool,
    hint_factor: f32,
    version: text::Version,
    letter_spacing: Em,
    font_features: Vec<font::Feature>,
}

impl Editor {
    /// Creates a new empty [`Editor`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the buffer of the [`Editor`].
    pub fn buffer(&self) -> &cosmic_text::Buffer {
        buffer_from_editor(&self.internal().editor)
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
            .expect("Editor should always be initialized")
    }

    fn with_internal_mut<T>(&mut self, f: impl FnOnce(&mut Internal) -> T) -> T {
        let editor = self.0.take().expect("Editor should always be initialized");

        // TODO: Handle multiple strong references somehow
        let mut internal =
            Arc::try_unwrap(editor).expect("Editor cannot have multiple strong references");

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

impl editor::Editor for Editor {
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
            editor: cosmic_text::Editor::new(buffer),
            version: font_system.version(),
            ..Default::default()
        })))
    }

    fn is_empty(&self) -> bool {
        let buffer = self.buffer();

        buffer.lines.is_empty() || (buffer.lines.len() == 1 && buffer.lines[0].text().is_empty())
    }

    fn line(&self, index: usize) -> Option<editor::Line<'_>> {
        self.buffer().lines.get(index).map(|line| editor::Line {
            text: Cow::Borrowed(line.text()),
            ending: match line.ending() {
                cosmic_text::LineEnding::Lf => editor::LineEnding::Lf,
                cosmic_text::LineEnding::CrLf => editor::LineEnding::CrLf,
                cosmic_text::LineEnding::Cr => editor::LineEnding::Cr,
                cosmic_text::LineEnding::LfCr => editor::LineEnding::LfCr,
                cosmic_text::LineEnding::None => editor::LineEnding::None,
            },
        })
    }

    fn line_count(&self) -> usize {
        self.buffer().lines.len()
    }

    fn copy(&self) -> Option<String> {
        self.internal().editor.copy_selection()
    }

    fn selection(&self) -> Option<editor::Selection> {
        let internal = self.internal();

        if let Ok(Some(cursor)) = internal.selection.read().as_deref() {
            return Some(cursor.clone());
        }

        let cursor = internal.editor.cursor();
        let buffer = buffer_from_editor(&internal.editor);
        let scroll = buffer.scroll();

        let cursor = match internal.editor.selection_bounds() {
            Some((start, end)) => Selection::Range(Arc::from(text::regions(buffer, start, end))),
            _ => {
                let line_height = buffer.metrics().line_height;
                let visual_lines_offset = visual_lines_offset(cursor.line, buffer);
                let line = buffer.lines.get(cursor.line)?;
                let layout = line.layout_opt()?;

                let empty_offset = match internal.alignment {
                    Alignment::Default | Alignment::Left | Alignment::Justified => 0.0,
                    Alignment::Center => internal.bounds.width / 2.0,
                    Alignment::Right => internal.bounds.width,
                };

                let (visual_line, offset) = layout
                    .iter()
                    .enumerate()
                    .find_map(|(i, line)| {
                        let (start, offset) = line
                            .glyphs
                            .first()
                            .map(|glyph| (glyph.start, glyph.x))
                            .unwrap_or((0, empty_offset));

                        let end = line.glyphs.last().map(|glyph| glyph.end).unwrap_or(0);

                        let is_cursor_before_start = start > cursor.index;

                        let is_cursor_before_end = match cursor.affinity {
                            cosmic_text::Affinity::Before => cursor.index <= end,
                            cosmic_text::Affinity::After => cursor.index < end,
                        };

                        if is_cursor_before_start {
                            // Sometimes, the glyph we are looking for is right
                            // between lines. This can happen when a line wraps
                            // on a space.
                            // In that case, we can assume the cursor is at the
                            // end of the previous line.
                            // i is guaranteed to be > 0 because `start` is always
                            // 0 for the first line, so there is no way for the
                            // cursor to be before it.
                            Some((i - 1, layout[i - 1].w + offset))
                        } else if is_cursor_before_end {
                            let x: f32 = line
                                .glyphs
                                .iter()
                                .take_while(|glyph| cursor.index > glyph.start)
                                .map(|glyph| glyph.w)
                                .sum();

                            Some((i, x + offset))
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| {
                        (
                            layout.len().saturating_sub(1),
                            layout
                                .last()
                                .map(|line| {
                                    line.w
                                        + line
                                            .glyphs
                                            .first()
                                            .map(|glyph| glyph.x)
                                            .unwrap_or(empty_offset)
                                })
                                .unwrap_or(empty_offset),
                        )
                    });

                Selection::Caret(Point::new(
                    (offset - scroll.horizontal) / internal.hint_factor,
                    ((visual_lines_offset + visual_line as i32) as f32 * line_height
                        - scroll.vertical)
                        / internal.hint_factor,
                ))
            }
        };

        *internal.selection.write().expect("Write to cursor cache") = Some(cursor.clone());

        Some(cursor)
    }

    fn cursor(&self) -> Cursor {
        let editor = &self.internal().editor;

        let position = {
            let cursor = editor.cursor();

            Position {
                line: cursor.line,
                index: cursor.index,
            }
        };

        let selection = match editor.selection() {
            cosmic_text::Selection::None => None,
            cosmic_text::Selection::Normal(cursor)
            | cosmic_text::Selection::Line(cursor)
            | cosmic_text::Selection::Word(cursor) => Some(Position {
                line: cursor.line,
                index: cursor.index,
            }),
        };

        Cursor {
            position,
            selection,
        }
    }

    fn perform(&mut self, action: Action) {
        let mut font_system = text::font_system().write().expect("Write font system");

        self.with_internal_mut(|internal| {
            let editor = &mut internal.editor;

            // Up and Down remember the caret's column across shorter lines;
            // anything else that moves the caret sets a new one.
            let is_vertical = matches!(
                action,
                Action::Move(Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown)
                    | Action::Select(Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown)
                    | Action::Scroll { .. }
            );
            if !is_vertical {
                internal.preferred_x = None;
            }

            // Moving the caret or the selection ends the step being typed.
            if !matches!(action, Action::Edit(_) | Action::Scroll { .. }) {
                internal.history.close();
            }

            match action {
                Action::Move(
                    motion @ (Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown),
                ) => {
                    // A selection collapses to the edge the motion leaves from.
                    if let Some((start, end)) = editor.selection_bounds() {
                        editor.set_selection(cosmic_text::Selection::None);
                        editor.set_cursor(match motion.direction() {
                            Direction::Left => start,
                            Direction::Right => end,
                        });
                        internal.preferred_x = None;
                    }

                    move_vertically(editor, &mut internal.preferred_x, motion, font_system.raw());

                    if buffer_from_editor(editor).wrap() == cosmic_text::Wrap::None {
                        let cursor = cosmic_text::Cursor {
                            affinity: cosmic_text::Affinity::Before,
                            ..editor.cursor()
                        };

                        editor.set_cursor(cursor);
                    }

                    shape_until_cursor(editor, &mut font_system.raw);
                }
                Action::Select(
                    motion @ (Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown),
                ) => {
                    let cursor = editor.cursor();

                    if editor.selection_bounds().is_none() {
                        editor.set_selection(cosmic_text::Selection::Normal(cursor));
                    }

                    move_vertically(editor, &mut internal.preferred_x, motion, font_system.raw());

                    if let Some((start, end)) = editor.selection_bounds()
                        && start.line == end.line
                        && start.index == end.index
                    {
                        editor.set_selection(cosmic_text::Selection::None);
                    }

                    shape_until_cursor(editor, &mut font_system.raw);
                }
                Action::Move(motion @ (Motion::Home | Motion::End)) => {
                    editor.set_selection(cosmic_text::Selection::None);
                    move_to_line_edge(editor, motion == Motion::End, font_system.raw());
                    shape_until_cursor(editor, &mut font_system.raw);
                }
                Action::Select(motion @ (Motion::Home | Motion::End)) => {
                    let cursor = editor.cursor();

                    if editor.selection_bounds().is_none() {
                        editor.set_selection(cosmic_text::Selection::Normal(cursor));
                    }

                    move_to_line_edge(editor, motion == Motion::End, font_system.raw());

                    if let Some((start, end)) = editor.selection_bounds()
                        && start.line == end.line
                        && start.index == end.index
                    {
                        editor.set_selection(cosmic_text::Selection::None);
                    }

                    shape_until_cursor(editor, &mut font_system.raw);
                }
                // Motion events
                Action::Move(motion) => {
                    if let Some((start, end)) = editor.selection_bounds() {
                        editor.set_selection(cosmic_text::Selection::None);

                        match motion {
                            // These motions are performed as-is even when a selection
                            // is present
                            Motion::Home
                            | Motion::End
                            | Motion::DocumentStart
                            | Motion::DocumentEnd => {
                                editor.action(
                                    font_system.raw(),
                                    cosmic_text::Action::Motion(to_motion(motion)),
                                );
                            }
                            // Other motions simply move the cursor to one end of the selection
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

                    if buffer_from_editor(editor).wrap() == cosmic_text::Wrap::None {
                        let cursor = cosmic_text::Cursor {
                            affinity: cosmic_text::Affinity::Before,
                            ..editor.cursor()
                        };

                        editor.set_cursor(cursor);
                    }

                    shape_until_cursor(editor, &mut font_system.raw);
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

                    shape_until_cursor(editor, &mut font_system.raw);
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

                // Editing events
                Action::Edit(edit) => {
                    let lines_before_edit = buffer_from_editor(editor).lines.len();

                    let topmost_line_before_edit = editor
                        .selection_bounds()
                        .map(|(start, _)| start)
                        .unwrap_or_else(|| editor.cursor())
                        .line;

                    let kind = match edit {
                        Edit::Insert(_) => Kind::Typing,
                        Edit::Backspace | Edit::Delete if editor.selection_bounds().is_none() => {
                            Kind::Deleting
                        }
                        _ => Kind::Other,
                    };

                    let before = Caret::of(editor);

                    if !matches!(edit, Edit::Undo | Edit::Redo) {
                        editor.start_change();
                    }

                    match edit {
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
                        Edit::BackspaceWord => {
                            if editor.selection() == cosmic_text::Selection::None {
                                editor
                                    .set_selection(cosmic_text::Selection::Normal(editor.cursor()));

                                editor.action(
                                    font_system.raw(),
                                    cosmic_text::Action::Motion(cosmic_text::Motion::PreviousWord),
                                );
                            }

                            editor.action(font_system.raw(), cosmic_text::Action::Backspace);
                        }
                        Edit::BackspaceLine => {
                            if editor.selection() == cosmic_text::Selection::None {
                                editor
                                    .set_selection(cosmic_text::Selection::Normal(editor.cursor()));

                                editor.action(
                                    font_system.raw(),
                                    cosmic_text::Action::Motion(cosmic_text::Motion::Home),
                                );
                            }

                            editor.action(font_system.raw(), cosmic_text::Action::Backspace);
                        }
                        Edit::Delete => {
                            editor.action(font_system.raw(), cosmic_text::Action::Delete);
                        }
                        Edit::DeleteWord => {
                            if editor.selection() == cosmic_text::Selection::None {
                                editor
                                    .set_selection(cosmic_text::Selection::Normal(editor.cursor()));

                                editor.action(
                                    font_system.raw(),
                                    cosmic_text::Action::Motion(cosmic_text::Motion::NextWord),
                                );
                            }

                            editor.action(font_system.raw(), cosmic_text::Action::Delete);
                        }
                        Edit::DeleteLine => {
                            if editor.selection() == cosmic_text::Selection::None {
                                editor
                                    .set_selection(cosmic_text::Selection::Normal(editor.cursor()));

                                editor.action(
                                    font_system.raw(),
                                    cosmic_text::Action::Motion(cosmic_text::Motion::End),
                                );
                            }

                            editor.action(font_system.raw(), cosmic_text::Action::Delete);
                        }
                        Edit::Undo => {
                            if let Some(step) = internal.history.undo() {
                                let mut change = step.change.clone();
                                change.reverse();

                                let _ = editor.apply_change(&change);
                                step.before.restore(editor);
                            }
                        }
                        Edit::Redo => {
                            if let Some(step) = internal.history.redo() {
                                let _ = editor.apply_change(&step.change);
                                step.after.restore(editor);
                            }
                        }
                    }

                    if let Some(change) = editor.finish_change() {
                        internal
                            .history
                            .push(kind, change, before, Caret::of(editor));
                    }

                    let lines_after_edit = buffer_from_editor(editor).lines.len();

                    if lines_after_edit > lines_before_edit {
                        let align = text::to_align(internal.alignment);

                        for line in &mut buffer_mut_from_editor(editor).lines {
                            let _ = line.set_align(align);
                        }
                    }

                    let cursor = editor.cursor();
                    let selection_start = editor
                        .selection_bounds()
                        .map(|(start, _)| start)
                        .unwrap_or(cursor);

                    internal.topmost_line_changed =
                        Some(selection_start.line.min(topmost_line_before_edit));

                    shape_until_cursor(editor, &mut font_system.raw);
                }

                // Mouse events
                Action::Click(position, kind) => {
                    let scroll = buffer_from_editor(editor).scroll();

                    let x = ((position.x + scroll.horizontal) * internal.hint_factor) as i32;
                    let y = (position.y * internal.hint_factor) as i32;

                    editor.action(
                        font_system.raw(),
                        match kind {
                            iced_core::mouse::click::Kind::Single => {
                                cosmic_text::Action::Click { x, y }
                            }
                            iced_core::mouse::click::Kind::Double => {
                                cosmic_text::Action::DoubleClick { x, y }
                            }
                            iced_core::mouse::click::Kind::Triple => {
                                cosmic_text::Action::TripleClick { x, y }
                            }
                        },
                    );

                    shape_until_cursor(editor, &mut font_system.raw);
                }
                Action::Drag(position) => {
                    let scroll = buffer_from_editor(editor).scroll();

                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Drag {
                            x: ((position.x + scroll.horizontal) * internal.hint_factor) as i32,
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

                    shape_until_cursor(editor, &mut font_system.raw);
                }
                Action::Scroll { lines } => {
                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Scroll {
                            pixels: lines as f32 * buffer_from_editor(editor).metrics().line_height,
                        },
                    );

                    buffer_mut_from_editor(editor).shape_until_scroll(&mut font_system.raw, false);
                }
            }
        });
    }

    fn move_to(&mut self, cursor: Cursor) {
        self.with_internal_mut(|internal| {
            internal.preferred_x = None;
            internal.history.close();

            // TODO: Expose `Affinity`
            internal.editor.set_cursor(cosmic_text::Cursor {
                line: cursor.position.line,
                index: cursor.position.index,
                affinity: cosmic_text::Affinity::Before,
            });

            if let Some(selection) = cursor.selection {
                internal
                    .editor
                    .set_selection(cosmic_text::Selection::Normal(cosmic_text::Cursor {
                        line: selection.line,
                        index: selection.index,
                        affinity: cosmic_text::Affinity::Before,
                    }));
            } else {
                internal.editor.set_selection(cosmic_text::Selection::None);
            }
        });
    }

    fn bounds(&self) -> Size {
        self.internal().bounds
    }

    fn min_bounds(&self) -> Size {
        let internal = self.internal();

        let (bounds, _has_rtl) = text::measure(buffer_from_editor(&internal.editor));

        bounds * (1.0 / internal.hint_factor)
    }

    fn hint_factor(&self) -> Option<f32> {
        let internal = self.internal();

        internal.hint.then_some(internal.hint_factor)
    }

    fn update(
        &mut self,
        new_bounds: Size,
        new_font: Font,
        new_size: Pixels,
        new_line_height: LineHeight,
        new_letter_spacing: LetterSpacing,
        new_font_features: Vec<font::Feature>,
        new_wrapping: Wrapping,
        new_alignment: Alignment,
        new_hint_factor: Option<f32>,
        new_parser: &mut impl Parser,
    ) {
        self.with_internal_mut(|internal| {
            let mut font_system = text::font_system().write().expect("Write font system");

            let buffer = buffer_mut_from_editor(&mut internal.editor);

            if font_system.version() != internal.version {
                log::trace!("Updating `FontSystem` of `Editor`...");

                for line in buffer.lines.iter_mut() {
                    line.reset();
                }

                internal.version = font_system.version();
                internal.topmost_line_changed = Some(0);
            }

            let new_letter_spacing = new_letter_spacing.to_em(new_size);

            if new_font != internal.font
                || new_letter_spacing != internal.letter_spacing
                || new_font_features != internal.font_features
            {
                for line in buffer.lines.iter_mut() {
                    let _ = line.set_attrs_list(cosmic_text::AttrsList::new(&text::to_attributes(
                        new_font,
                        new_letter_spacing,
                        &new_font_features,
                        &[],
                    )));
                }

                internal.font = new_font;
                internal.letter_spacing = new_letter_spacing;
                internal.font_features = new_font_features;
                internal.topmost_line_changed = Some(0);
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
                log::trace!("Updating `Metrics` of `Editor`...");

                buffer.set_metrics(cosmic_text::Metrics::new(
                    new_size.0 * internal.hint_factor,
                    new_line_height.0 * internal.hint_factor,
                ));
            }

            let new_wrap = text::to_wrap(new_wrapping);

            if new_wrap != buffer.wrap() {
                log::trace!("Updating `Wrap` strategy of `Editor`...");

                buffer.set_wrap(new_wrap);
            }

            if new_bounds != internal.bounds || hinting_changed {
                log::trace!("Updating size of `Editor`...");

                buffer.set_size(
                    Some(new_bounds.width * internal.hint_factor),
                    Some(new_bounds.height * internal.hint_factor),
                );

                if internal.bounds == Size::ZERO {
                    buffer.set_scroll(cosmic_text::Scroll::default());
                }

                internal.bounds = new_bounds;
            }

            if new_alignment != internal.alignment {
                let new_align = text::to_align(new_alignment);

                for line in &mut buffer.lines {
                    let _ = line.set_align(new_align);
                }

                internal.alignment = new_alignment;
            }

            buffer.shape_until_scroll(font_system.raw(), false);

            if let Some(topmost_line_changed) = internal.topmost_line_changed.take() {
                log::trace!("Notifying parser of line change: {topmost_line_changed}");
                new_parser.change_line(topmost_line_changed);
            }

            internal.editor.shape_as_needed(font_system.raw(), false);
        });
    }

    fn overwrite(&mut self, new_text: &str) {
        self.with_internal_mut(|internal| {
            let mut font_system = text::font_system().write().expect("Write font system");

            let cursor = internal.editor.cursor();
            let buffer = buffer_mut_from_editor(&mut internal.editor);

            buffer.set_text(
                new_text,
                &text::to_attributes(
                    internal.font,
                    internal.letter_spacing,
                    &internal.font_features,
                    &[],
                ),
                cosmic_text::Shaping::Advanced,
                text::to_align(internal.alignment),
            );

            let line = cursor.line.min(buffer.lines.len().saturating_sub(1));

            let new_cursor = cosmic_text::Cursor {
                line,
                index: buffer
                    .lines
                    .get(line)
                    .map(|line| line.text().floor_char_boundary(cursor.index))
                    .unwrap_or_default(),
                affinity: if !buffer.lines.is_empty() {
                    cursor.affinity
                } else {
                    cosmic_text::Affinity::Before
                },
            };

            internal.editor.set_cursor(new_cursor);

            shape_until_cursor(&mut internal.editor, &mut font_system.raw);
        });
    }

    fn highlight<P: Parser>(
        &mut self,
        font: Font,
        parser: &mut P,
        highlight: impl Fn(P::Output) -> highlighter::Style,
    ) {
        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.editor);

        let scroll = buffer.scroll();
        let mut window = (internal.bounds.height * internal.hint_factor
            / buffer.metrics().line_height)
            .ceil() as i32;

        let last_visible_line = buffer.lines[scroll.line..]
            .iter()
            .enumerate()
            .find_map(|(i, line)| {
                let visible_lines = line.layout_opt()?.len() as i32;

                if window > visible_lines {
                    window -= visible_lines;
                    None
                } else {
                    Some(scroll.line + i)
                }
            })
            .unwrap_or(buffer.lines.len().saturating_sub(1));

        let current_line = parser.current_line();

        if current_line > last_visible_line {
            return;
        }

        let editor = self.0.take().expect("Editor should always be initialized");

        let mut internal =
            Arc::try_unwrap(editor).expect("Editor cannot have multiple strong references");

        let mut font_system = text::font_system().write().expect("Write font system");

        let attributes =
            text::to_attributes(font, internal.letter_spacing, &internal.font_features, &[]);

        for line in &mut buffer_mut_from_editor(&mut internal.editor).lines
            [current_line..=last_visible_line]
        {
            let mut list = cosmic_text::AttrsList::new(&attributes);

            for (range, output) in parser.parse_line(line.text()) {
                let format = highlight(output);

                if format.color.is_some() || format.style.is_some() {
                    list.add_span(
                        range,
                        &cosmic_text::Attrs {
                            color_opt: format.color.map(text::to_color),
                            ..if let Some(style) = format.style {
                                cosmic_text::Attrs {
                                    style: text::to_style(style),
                                    ..attributes.clone()
                                }
                            } else {
                                attributes.clone()
                            }
                        },
                    );
                }
            }

            let _ = line.set_attrs_list(list);
        }

        internal.editor.shape_as_needed(font_system.raw(), false);

        self.0 = Some(Arc::new(internal));
    }

    fn text_size(&self) -> Pixels {
        let internal = self.internal();

        Pixels(buffer_from_editor(&internal.editor).metrics().font_size / internal.hint_factor)
    }

    fn line_height(&self) -> LineHeight {
        let internal = self.internal();

        LineHeight::Absolute(Pixels(
            buffer_from_editor(&internal.editor).metrics().line_height / internal.hint_factor,
        ))
    }

    fn font(&self) -> Font {
        self.internal().font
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
            && buffer_from_editor(&self.editor).metrics()
                == buffer_from_editor(&other.editor).metrics()
    }
}

impl Default for Internal {
    fn default() -> Self {
        Self {
            editor: cosmic_text::Editor::new(cosmic_text::Buffer::new_empty(
                cosmic_text::Metrics {
                    font_size: 1.0,
                    line_height: 1.0,
                },
            )),
            preferred_x: None,
            selection: RwLock::new(None),
            history: History::new(),
            font: Font::default(),
            bounds: Size::ZERO,
            alignment: Alignment::Default,
            topmost_line_changed: None,
            hint: false,
            hint_factor: 1.0,
            version: text::Version::default(),
            letter_spacing: Em::ZERO,
            font_features: Vec::new(),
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

fn visual_lines_offset(line: usize, buffer: &cosmic_text::Buffer) -> i32 {
    let scroll = buffer.scroll();

    let start = scroll.line.min(line);
    let end = scroll.line.max(line);

    let visual_lines_offset: usize = buffer.lines[start..]
        .iter()
        .take(end - start)
        .map(|line| line.layout_opt().map(Vec::len).unwrap_or_default())
        .sum();

    visual_lines_offset as i32 * if scroll.line < line { 1 } else { -1 }
}

/// Move the caret of `editor` up or down by `motion` to the character
/// nearest the column in `preferred_x`, or to the caret's own column, which
/// it then remembers.
fn move_vertically(
    editor: &mut cosmic_text::Editor<'static>,
    preferred_x: &mut Option<f32>,
    motion: Motion,
    font_system: &mut cosmic_text::FontSystem,
) {
    let cursor = editor.cursor();

    let moved = editor.with_buffer_mut(|buffer| {
        let x = match *preferred_x {
            Some(x) => x,
            None => {
                let at = buffer.layout_cursor(font_system, cursor)?;
                let line = buffer.line_layout(font_system, at.line)?.get(at.layout)?;

                line.glyphs
                    .iter()
                    .find(|glyph| cursor.index < glyph.end)
                    .map(|glyph| glyph.x)
                    .or_else(|| line.glyphs.last().map(|glyph| glyph.x + glyph.w))
                    .unwrap_or_default()
            }
        };

        let (moved, _) = buffer.cursor_motion(font_system, cursor, None, to_motion(motion))?;
        let at = buffer.layout_cursor(font_system, moved)?;
        let line = buffer.line_layout(font_system, at.line)?.get(at.layout)?;

        let nearest = line
            .glyphs
            .iter()
            .find(|glyph| x < glyph.x + glyph.w / 2.0)
            .map(|glyph| (glyph.start, cosmic_text::Affinity::After))
            .or_else(|| {
                line.glyphs
                    .last()
                    .map(|glyph| (glyph.end, cosmic_text::Affinity::Before))
            });

        let moved = match nearest {
            Some((index, affinity)) => cosmic_text::Cursor {
                index,
                affinity,
                ..moved
            },
            None => moved,
        };

        Some((moved, x))
    });

    if let Some((cursor, x)) = moved {
        editor.set_cursor(cursor);
        *preferred_x = Some(x);
    }
}

/// Move the caret to the start or the `end` of the visual line it is on: a
/// wrapped line has an edge at every wrap, where the caret stays on the line
/// it left.
fn move_to_line_edge(
    editor: &mut cosmic_text::Editor<'static>,
    end: bool,
    font_system: &mut cosmic_text::FontSystem,
) {
    let cursor = editor.cursor();

    let edge = editor.with_buffer_mut(|buffer| {
        let at = buffer.layout_cursor(font_system, cursor)?;
        let line = buffer.line_layout(font_system, at.line)?.get(at.layout)?;

        Some(if end {
            let index = line.glyphs.iter().map(|glyph| glyph.end).max()?;
            (index, cosmic_text::Affinity::Before)
        } else {
            let index = line.glyphs.iter().map(|glyph| glyph.start).min()?;
            (index, cosmic_text::Affinity::After)
        })
    });

    let (index, affinity) = edge.unwrap_or_else(|| {
        let length = buffer_from_editor(editor)
            .lines
            .get(cursor.line)
            .map_or(0, |line| line.text().len());

        if end {
            (length, cosmic_text::Affinity::Before)
        } else {
            (0, cosmic_text::Affinity::After)
        }
    });

    editor.set_cursor(cosmic_text::Cursor {
        index,
        affinity,
        ..cursor
    });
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

fn shape_until_cursor(
    editor: &mut cosmic_text::Editor<'static>,
    font_system: &mut cosmic_text::FontSystem,
) {
    let cursor = editor.cursor();
    let buffer = buffer_mut_from_editor(editor);

    buffer.shape_until_cursor(font_system, cursor, false, true);

    if let Some((x, _)) = editor.cursor_position() {
        let buffer = buffer_mut_from_editor(editor);
        let scroll = buffer.scroll();
        let (width, _) = buffer.size();

        const CURSOR_WIDTH: f32 = 2.0; // TODO: Configurable!

        buffer.set_scroll(cosmic_text::Scroll {
            horizontal: scroll.horizontal
                + (x as f32 + CURSOR_WIDTH - scroll.horizontal - width.unwrap_or_default())
                    .clamp(0.0, CURSOR_WIDTH),
            ..scroll
        });
    }
}

/// The undo history of an [`Editor`].
///
/// A run of typing or deleting at one caret is a single step; any other edit
/// is a step of its own.
#[derive(Default)]
struct History {
    steps: Vec<Step>,
    current: usize,
    /// The kind of the last edit, while the next edit of the same kind at the
    /// caret it left may join its step.
    open: Option<Kind>,
}

struct Step {
    change: cosmic_text::Change,
    before: Caret,
    after: Caret,
}

/// What an edit did, to decide whether it joins the step before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Typing,
    Deleting,
    Other,
}

/// The caret and selection of the editor around a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Caret {
    cursor: cosmic_text::Cursor,
    selection: cosmic_text::Selection,
}

impl Caret {
    fn of(editor: &cosmic_text::Editor<'_>) -> Self {
        Self {
            cursor: editor.cursor(),
            selection: editor.selection(),
        }
    }

    fn restore(self, editor: &mut cosmic_text::Editor<'_>) {
        editor.set_cursor(self.cursor);
        editor.set_selection(self.selection);
    }
}

impl History {
    fn new() -> Self {
        Self::default()
    }

    fn undo(&mut self) -> Option<&Step> {
        self.open = None;

        if self.current == 0 {
            return None;
        }

        self.current -= 1;
        self.steps.get(self.current)
    }

    fn redo(&mut self) -> Option<&Step> {
        self.open = None;

        if self.current >= self.steps.len() {
            return None;
        }

        let step = self.steps.get(self.current);
        self.current += 1;
        step
    }

    fn push(&mut self, kind: Kind, change: cosmic_text::Change, before: Caret, after: Caret) {
        if change.items.is_empty() {
            self.open = None;
            return;
        }

        let joins = self.open == Some(kind) && self.current == self.steps.len();

        match self.steps.last_mut() {
            Some(step) if joins && step.after == before => {
                step.change.items.extend(change.items);
                step.after = after;
            }
            _ => {
                self.steps.truncate(self.current);
                self.steps.push(Step {
                    change,
                    before,
                    after,
                });
                self.current += 1;
            }
        }

        self.open = (kind != Kind::Other).then_some(kind);
    }

    fn close(&mut self) {
        self.open = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::Editor as _;

    fn type_text(editor: &mut Editor, text: &str) {
        for c in text.chars() {
            editor.perform(Action::Edit(Edit::Insert(c)));
        }
    }

    fn undo(editor: &mut Editor) {
        editor.perform(Action::Edit(Edit::Undo));
    }

    /// An editor laid out `width` pixels wide, wrapping at word bounds.
    fn wrapped(text: &str, width: f32) -> Editor {
        let mut editor = Editor::with_text(text);
        editor.update(
            Size::new(width, f32::INFINITY),
            Font::default(),
            Pixels(16.0),
            LineHeight::default(),
            LetterSpacing::default(),
            Vec::new(),
            Wrapping::Word,
            Alignment::Default,
            None,
            &mut crate::core::text::parser::PlainText,
        );
        editor
    }

    fn caret(editor: &Editor) -> (usize, usize) {
        let position = editor.cursor().position;
        (position.line, position.index)
    }

    #[test]
    fn home_and_end_stop_at_the_wraps_of_a_line() {
        let text = "alpha beta gamma delta epsilon zeta eta theta";
        let mut editor = wrapped(text, 80.0);
        editor.perform(Action::Move(Motion::DocumentStart));

        editor.perform(Action::Move(Motion::End));
        let (line, end) = caret(&editor);
        assert_eq!(line, 0);
        assert!(0 < end && end < text.len(), "the first row ends at {end}");

        // Home on the second row lands at its start, past the space the
        // first row wrapped at.
        editor.perform(Action::Move(Motion::Down));
        editor.perform(Action::Move(Motion::Home));
        let (line, start) = caret(&editor);
        assert_eq!(line, 0);
        assert!(end < start && start <= end + 1, "{end} {start}");

        editor.perform(Action::Select(Motion::End));
        let selected = editor.cursor();
        assert_eq!(selected.selection.map(|anchor| anchor.index), Some(start));
        assert!(selected.position.index > start);
    }

    #[test]
    fn up_and_down_leave_a_selection_from_its_edge() {
        let mut editor = wrapped("one\ntwo\nthree", 400.0);
        editor.perform(Action::Move(Motion::Down));
        editor.perform(Action::Select(Motion::Right));

        editor.perform(Action::Move(Motion::Down));
        assert_eq!(caret(&editor), (2, 1));
        assert_eq!(editor.cursor().selection, None);

        editor.perform(Action::Move(Motion::Up));
        editor.perform(Action::Select(Motion::Right));
        editor.perform(Action::Move(Motion::Up));
        assert_eq!(caret(&editor), (0, 1));
    }

    #[test]
    fn a_run_of_typing_undoes_as_one_step() {
        let mut editor = Editor::with_text("");

        type_text(&mut editor, "hello");
        undo(&mut editor);

        assert_eq!(editor.text(), "");
    }

    #[test]
    fn a_paste_is_a_step_of_its_own() {
        let mut editor = Editor::with_text("");

        type_text(&mut editor, "one");
        editor.perform(Action::Edit(Edit::Paste(Arc::new(" two".to_owned()))));
        type_text(&mut editor, " three");

        undo(&mut editor);
        assert_eq!(editor.text(), "one two");

        undo(&mut editor);
        assert_eq!(editor.text(), "one");

        undo(&mut editor);
        assert_eq!(editor.text(), "");
    }

    #[test]
    fn a_run_of_deleting_undoes_as_one_step() {
        let mut editor = Editor::with_text("");

        type_text(&mut editor, "hello");
        editor.perform(Action::Move(Motion::Left));

        for _ in 0..3 {
            editor.perform(Action::Edit(Edit::Backspace));
        }
        assert_eq!(editor.text(), "ho");

        undo(&mut editor);
        assert_eq!(editor.text(), "hello");
        assert_eq!(editor.cursor().position, Position { line: 0, index: 4 });
    }

    #[test]
    fn moving_the_caret_ends_the_step() {
        let mut editor = Editor::with_text("");

        type_text(&mut editor, "ab");
        editor.perform(Action::Move(Motion::Left));
        type_text(&mut editor, "c");
        assert_eq!(editor.text(), "acb");

        undo(&mut editor);
        assert_eq!(editor.text(), "ab");
        assert_eq!(editor.cursor().position, Position { line: 0, index: 1 });

        undo(&mut editor);
        assert_eq!(editor.text(), "");
    }

    #[test]
    fn enter_and_word_deletion_are_steps_of_their_own() {
        let mut editor = Editor::with_text("");

        type_text(&mut editor, "one two");
        editor.perform(Action::Edit(Edit::BackspaceWord));
        assert_eq!(editor.text(), "one ");

        editor.perform(Action::Edit(Edit::Enter));
        type_text(&mut editor, "x");
        assert_eq!(editor.text(), "one \nx");

        undo(&mut editor);
        assert_eq!(editor.text(), "one \n");

        undo(&mut editor);
        assert_eq!(editor.text(), "one ");

        undo(&mut editor);
        assert_eq!(editor.text(), "one two");

        undo(&mut editor);
        assert_eq!(editor.text(), "");
    }

    #[test]
    fn undo_restores_the_selection_and_redo_the_caret() {
        let mut editor = Editor::with_text("");

        type_text(&mut editor, "hello");
        editor.perform(Action::SelectAll);
        type_text(&mut editor, "x");
        assert_eq!(editor.text(), "x");

        undo(&mut editor);
        assert_eq!(editor.text(), "hello");
        assert_eq!(editor.cursor().position, Position { line: 0, index: 5 });
        assert_eq!(
            editor.cursor().selection,
            Some(Position { line: 0, index: 0 })
        );

        editor.perform(Action::Edit(Edit::Redo));
        assert_eq!(editor.text(), "x");
        assert_eq!(editor.cursor().position, Position { line: 0, index: 1 });
        assert_eq!(editor.cursor().selection, None);
    }
}
