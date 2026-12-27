//! Compare grouped foreground coverage with the original rendered surface.
use iced_wgpu::Renderer;
use iced_wgpu::core::renderer::{Headless, Quad, Renderer as _, Rotation, Scale};
use iced_wgpu::core::{Color, Degrees, Point, Rectangle, Size, Transformation, gradient};
use iced_wgpu::graphics::gradient::Renderer as _;
use iced_wgpu::graphics::opacity::Renderer as _;
use iced_wgpu::graphics::{self, opacity};

const SIZE: Size<u32> = Size::new(144, 88);

fn card(renderer: &mut Renderer, scale: u32, body: impl FnOnce(&mut Renderer)) -> Vec<u8> {
    renderer.reset(Rectangle::with_size((SIZE.width, SIZE.height).into()));
    renderer.hint(Scale {
        window: scale as f32,
        application: 1.,
    });
    let placement = Transformation::translate(7.25, 2.75) * Transformation::scale(1.5);
    renderer.with_transformation(placement, |renderer| {
        let bounds = Rectangle::new(Point::new(4., 6.5), Size::new(80., 44.75));
        super::fill(renderer, bounds, Color::from_rgb8(17, 60, 171));
        let highlight = gradient::Linear::new(Degrees(120.))
            .add_stop(0., Color::TRANSPARENT)
            .add_stop(1., Color::WHITE.scale_alpha(0.4));
        let paint = graphics::Gradient::projected(highlight.into(), bounds);
        let quad = Quad {
            bounds,
            ..Quad::default()
        };
        renderer.fill_gradient_quad(quad, paint.clone());
        renderer.fill_gradient_quad(quad, paint);
        body(renderer);
    });
    Headless::screenshot(renderer, SIZE * scale, scale as f32, Color::TRANSPARENT)
}

#[test]
fn overlapping_marks_fade_once_and_reveal_the_original_gradient_through_a_clip() {
    let Some(mut renderer) = super::headless() else {
        return;
    };
    eprintln!("linear opacity on {}", renderer.name());
    for scale in [1, 2] {
        let sample = |bytes: &[u8], x: u32, y: u32| -> [u8; 4] {
            let index = ((y * SIZE.width * scale + x) * scale * 4) as usize;
            bytes[index..index + 4].try_into().unwrap()
        };
        let empty = card(&mut renderer, scale, |_| {});
        assert_ne!(sample(&empty, 24, 73), sample(&empty, 117, 73));
        for (top, reveal) in [(6.5, 1.), (32.5, 1.), (32.5, 0.5)] {
            let actual = card(&mut renderer, scale, |renderer| {
                let visible = Rectangle::new(Point::new(4., top), Size::new(80., 51.25 - top));
                let ramp =
                    opacity::Linear::new(Point::new(4., 28.), Point::new(4., 44.), 1., 1. - reveal)
                        .unwrap();
                renderer.with_linear_opacity(visible, ramp, |renderer| {
                    for x in [4., 34.] {
                        let mark = Rectangle::new(Point::new(x, 6.5), Size::new(50., 44.75));
                        super::fill(renderer, mark, Color::WHITE);
                    }
                });
            });
            // The middle column is in both marks. All three columns must
            // interpolate in the working color space by the same amount.
            for x in [24, 74, 117] {
                for y in [21, 46, 54, 60, 64, 73] {
                    let local = (y as f32 + 0.5 / scale as f32 - 2.75) / 1.5;
                    let alpha = if local < top {
                        0.
                    } else {
                        1. - reveal * ((local - 28.) / 16.).clamp(0., 1.)
                    };
                    let pixel = sample(&actual, x, y);
                    let backdrop = sample(&empty, x, y);
                    if alpha == 0. {
                        assert_eq!(pixel, backdrop, "original surface at ({x}, {y})");
                        continue;
                    }
                    let target = backdrop.map(|byte| {
                        let value = f64::from(byte) / 255.;
                        if graphics::color::GAMMA_CORRECTION {
                            super::decode(value)
                        } else {
                            value
                        }
                    });
                    let expected = super::encode(super::mix(target, [1.; 4], alpha.into()));
                    assert!(
                        super::close(pixel, expected, super::TOLERANCE),
                        "{scale}× at ({x}, {y}), clip {top}, reveal {reveal}: expected {expected:?}, got {pixel:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn an_oblique_mask_rotates_with_its_rounded_content() {
    let Some(mut renderer) = super::headless() else {
        return;
    };
    let bounds = super::square(48.);
    let placement = Rotation {
        frame: Rectangle::new(Point::new(8., 8.), bounds.size()),
        radians: std::f32::consts::FRAC_PI_2,
    };
    let ramp = opacity::Linear::new(Point::new(16., 16.), Point::new(32., 32.), 0.2, 0.8).unwrap();
    let pixels = super::draw(&mut renderer, Size::new(64, 64), |renderer| {
        renderer.start_rotation(bounds, placement);
        renderer.start_content_clip(bounds, bounds, [12.; 4]);
        renderer.with_linear_opacity(bounds, ramp, |renderer| {
            super::fill(renderer, bounds, Color::WHITE);
        });
        renderer.end_content_clip();
        renderer.end_opacity();
    });
    assert_eq!(pixels[9 * 64 + 9], [0; 4]);
    for (x, y) in [(16, 42), (19, 30), (43, 40), (48, 16)] {
        // After a quarter turn, the source x + y is 48 + x - y.
        let t = ((16. + x as f64 - y as f64) / 32.).clamp(0., 1.);
        let expected = super::encode([0.2 + 0.6 * t; 4]);
        let actual = pixels[y * 64 + x];
        assert!(
            super::close(actual, expected, super::TOLERANCE),
            "({x}, {y}) expected {expected:?}, got {actual:?}"
        );
    }
}
