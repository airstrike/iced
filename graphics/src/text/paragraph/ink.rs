//! Outline bounds for the glyphs in a laid-out paragraph.
use crate::core::Rectangle;
use crate::text;
use cosmic_text::skrifa::outline::pen::{ControlBoundsPen, OutlinePen};
use cosmic_text::{Command, SubpixelBin, SwashCache};

pub(super) fn bounds(
    buffer: &cosmic_text::Buffer,
    hint_factor: f32,
    scale: f32,
) -> Option<Rectangle> {
    let factor = scale / hint_factor;
    if !factor.is_finite() || factor <= 0.0 {
        return None;
    }

    let mut fonts = text::font_system().write().ok()?;
    let mut cache = SwashCache::new();
    let mut face = None;
    let mut pen = ControlBoundsPen::new();

    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            let size = glyph.font_size * factor;
            if !size.is_finite() || size <= 0.0 {
                return None;
            }
            let mut key = glyph.physical((0.0, 0.0), factor).cache_key;

            // Swash prefers color layers and bitmap strikes to the nominal
            // outline, whose bounds need not enclose those other sources.
            if face != Some(key.font_id) {
                let font = fonts.raw().get_font_by_key(
                    key.font_id,
                    key.font_weight,
                    glyph.optical_size.resolve(size),
                    key.variations_hash,
                )?;
                let font = font.as_swash();
                if [*b"COLR", *b"CBDT", *b"sbix"]
                    .into_iter()
                    .any(|tag| font.table(u32::from_be_bytes(tag)).is_some())
                {
                    return None;
                }
                face = Some(key.font_id);
            }

            // The outline includes hinting and synthetic italics. Its shape
            // is independent of the subpixel bin used to rasterize it.
            key.x_bin = SubpixelBin::Zero;
            let commands = cache.get_outline_commands(fonts.raw(), key)?;
            let x = (glyph.x + glyph.font_size * glyph.x_offset) / hint_factor
                - buffer.scroll().horizontal;
            let y = (run.line_y + glyph.y - glyph.font_size * glyph.y_offset) / hint_factor;
            if !x.is_finite() || !y.is_finite() {
                return None;
            }

            // A Bézier segment lies inside its control points' convex hull.
            // Font outlines are y-up and the layout is y-down.
            let mut include = |dx: f32, dy: f32| pen.move_to(x + dx / scale, y - dy / scale);
            for command in commands {
                match *command {
                    Command::MoveTo(p) | Command::LineTo(p) => include(p.x, p.y),
                    Command::QuadTo(a, p) => {
                        include(a.x, a.y);
                        include(p.x, p.y);
                    }
                    Command::CurveTo(a, b, p) => {
                        include(a.x, a.y);
                        include(b.x, b.y);
                        include(p.x, p.y);
                    }
                    Command::Close => {}
                }
            }
        }
    }

    let bounds = pen.bounding_box()?;
    let ink = Rectangle {
        x: bounds.x_min,
        y: bounds.y_min,
        width: bounds.x_max - bounds.x_min,
        height: bounds.y_max - bounds.y_min,
    };
    (ink.width.is_finite() && ink.height.is_finite() && ink.width > 0.0 && ink.height > 0.0)
        .then_some(ink)
}

#[cfg(test)]
mod tests {
    use crate::core::alignment;
    use crate::core::text::paragraph;
    use crate::core::text::{
        Alignment, Ellipsis, LineHeight, Paragraph as _, Shaping, Text, Wrapping,
    };
    use crate::core::widget::operation::Text as _;
    use crate::core::widget::text::Operand;
    use crate::core::{Font, Layout, LetterSpacing, Pixels, Point, Size};
    use crate::text::{self, Paragraph};
    use std::borrow::Cow;

    fn recipe(content: &str) -> Text<&str> {
        text::font_system()
            .write()
            .unwrap()
            .load_font(Cow::Borrowed(include_bytes!(
                "../../../fonts/FiraSans-Regular.ttf"
            )));

        Text {
            content,
            bounds: Size::new(1000.0, f32::INFINITY),
            size: Pixels(64.0),
            line_height: LineHeight::Relative(1.5),
            font: Font::new("Fira Sans"),
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::Word,
            ellipsis: Ellipsis::None,
            letter_spacing: LetterSpacing::ZERO,
            font_features: Vec::new(),
            font_variations: Vec::new(),
            weight: None,
            hint_factor: None,
        }
    }

    #[test]
    fn a_text_operand_places_ink_at_the_draw_anchor() {
        let mut text = recipe("High tide");
        text.align_x = Alignment::Right;
        text.align_y = alignment::Vertical::Center;
        let mut paragraph =
            paragraph::Plain::<Paragraph>::new(text.with_content(text.content.to_owned()));
        let layout = Layout::new(Size::new(500.0, 200.0)).move_to(Point::new(10.0, 20.0));
        let size = paragraph.min_bounds();

        for scale in [1.0, 2.0] {
            let local = paragraph.raw().ink_bounds_at(scale).unwrap();
            let operand = Operand {
                paragraph: &mut paragraph,
                layout,
                selectable: false,
            };
            let ink = operand.ink_bounds_at(scale).unwrap();
            assert_eq!(ink.x, local.x + (510.0 - size.width));
            assert_eq!(ink.y, local.y + (20.0 + (200.0 - size.height) / 2.0));
            assert_eq!(ink.size(), local.size());
            assert!(ink.width > 0.0 && ink.width < size.width);
            assert!(ink.height > 0.0 && ink.height < size.height);
        }
    }

    #[test]
    fn wrapped_ink_follows_both_baselines_after_resize() {
        let mut paragraph = Paragraph::with_text(recipe("Hg Hg"));
        let single = paragraph.ink_bounds().unwrap();
        let width = paragraph.min_width() * 0.75;
        paragraph.resize(Size::new(width, f32::INFINITY));
        let wrapped = paragraph.ink_bounds().unwrap();
        let mut lines = paragraph.buffer().layout_runs();
        let top = lines.next().unwrap().line_y;
        let bottom = lines.next().unwrap().line_y;
        assert!(lines.next().is_none());
        assert!(wrapped.y < top && wrapped.y + wrapped.height > bottom);
        assert!(wrapped.width < single.width);
        assert!((wrapped.height - single.height - (bottom - top)).abs() < 0.001);
    }

    #[test]
    fn an_overhanging_outline_extends_past_its_advance() {
        let paragraph = Paragraph::with_text(recipe("f"));
        for scale in [1.0, 2.0] {
            let ink = paragraph.ink_bounds_at(scale).unwrap();
            assert!(ink.x + ink.width > paragraph.min_width());
        }
    }

    #[test]
    fn empty_or_unavailable_ink_has_no_bounds() {
        assert!(String::from("unshaped").ink_bounds().is_none());
        assert!(Paragraph::with_text(recipe("")).ink_bounds().is_none());
        let paragraph = Paragraph::with_text(recipe("readable"));
        for scale in [0.0, -1.0, f32::INFINITY, f32::NAN] {
            assert!(paragraph.ink_bounds_at(scale).is_none());
        }
    }
}
