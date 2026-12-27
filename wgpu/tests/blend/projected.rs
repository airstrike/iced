//! Read native gradient quads at physical pixel centers, with or without canvas support.
use super::{close, encode, fill, premultiplied};
use iced_wgpu::Renderer;
use iced_wgpu::core::renderer::{Headless, Quad, Renderer as _};
use iced_wgpu::core::{Color, Degrees, Point, Rectangle, Size, Transformation, border, gradient};
use iced_wgpu::graphics::{self, gradient::Renderer as _};

const RED: Color = Color::from_rgb(1., 0., 0.);
const GREEN: Color = Color::from_rgb(0., 1., 0.);
const BLUE: Color = Color::from_rgb(0., 0., 1.);

fn headless() -> Option<Renderer> {
    let renderer = super::headless()?;
    eprintln!(
        "gradient quads: obtained {} adapter, gamma correction = {}",
        renderer.name(),
        graphics::color::GAMMA_CORRECTION
    );
    Some(renderer)
}

struct Pixels {
    bytes: Vec<u8>,
    width: u32,
    scale: u32,
}

impl Pixels {
    fn capture(
        renderer: &mut Renderer,
        size: Size<u32>,
        scale: u32,
        draw: impl FnOnce(&mut Renderer),
    ) -> Self {
        renderer.reset(Rectangle::with_size((size.width, size.height).into()));
        draw(renderer);
        let physical = size * scale;
        Self {
            bytes: Headless::screenshot(renderer, physical, scale as f32, Color::TRANSPARENT),
            width: physical.width,
            scale,
        }
    }

    fn check(&self, [x, y]: [u32; 2], color: Color) {
        let start = ((y * self.width + x) * self.scale * 4) as usize;
        let actual = self.bytes[start..start + 4].try_into().unwrap();
        let expected = encode(premultiplied(color));
        assert!(
            close(actual, expected, 2),
            "{}× at ({x}, {y}) expected {expected:?}, got {actual:?}",
            self.scale
        );
    }
}

#[test]
fn projected_and_legacy_ramps_keep_their_full_span_under_a_clip() {
    let Some(mut renderer) = headless() else {
        return;
    };
    let bounds = Rectangle::new(Point::new(4., 8.), Size::new(342., 132.));
    let quad = Quad {
        bounds,
        border: border::rounded(18).width(4).color(GREEN),
        ..Quad::default()
    };
    let ramp = gradient::Linear::new(Degrees(113.))
        .add_stop(0., Color { a: 0., ..RED })
        .add_stop(1., BLUE);
    let clip = Rectangle {
        width: 300.,
        ..bounds
    };
    let placement = Transformation::translate(9., 11.) * Transformation::scale(1.5);
    for scale in [1, 2] {
        let pixels = Pixels::capture(&mut renderer, Size::new(540, 450), scale, |renderer| {
            renderer.with_transformation(placement, |renderer| {
                renderer.with_layer(clip, |renderer| {
                    let paint = graphics::Gradient::projected(ramp.clone().into(), bounds);
                    renderer.fill_gradient_quad(quad, paint);
                    let mark = Rectangle::new(Point::new(128., 40.), Size::new(8., 8.));
                    fill(renderer, mark, Color::BLACK);
                });
            });
            let below = Transformation::translate(0., 220.) * placement;
            renderer.with_transformation(below, |renderer| {
                renderer.with_layer(clip, |renderer| renderer.fill_quad(quad, ramp.clone()));
            });
        });

        // The transformed top card begins at (15, 23). Its last 63 pixels are clipped.
        pixels.check([16, 24], Color::TRANSPARENT);
        pixels.check([19, 122], GREEN);
        pixels.check([467, 122], Color::TRANSPARENT);
        pixels.check([206, 76], Color::BLACK);

        // Project from the card center onto the 113° axis. The projected span
        // uses both sides, while the legacy chord uses the larger component.
        let half = 0.5 / scale as f32;
        for [x, y] in [[48, 11], [10, 99], [300, 125], [444, 185]] {
            let dx = (x as f32 + half) / 1.5 - 171.;
            let dy = (y as f32 + half) / 1.5 - 66.;
            let distance = dx * 0.920_504_87 + dy * 0.390_731_13;
            for (top, span) in [(23, 366.389_16), (243, 314.812_65)] {
                let t = (0.5 + distance / span).clamp(0., 1.);
                pixels.check([15 + x, top + y], Color::from_linear_rgba(1. - t, 0., t, t));
            }
        }
    }
}

#[test]
fn a_radial_center_outside_the_quad_scales_with_its_radius() {
    let Some(mut renderer) = headless() else {
        return;
    };
    let bounds = Rectangle::new(Point::new(4., 8.), Size::new(120., 160.));
    let quad = Quad {
        bounds,
        ..Quad::default()
    };
    let ramp = gradient::Radial {
        center: Point::new(-0.125, 0.25),
        radius: 1.75,
        ..gradient::Radial::new()
    }
    .add_stop(0., Color::BLACK)
    .add_stop(1., Color::WHITE);
    for scale in [1, 2] {
        let pixels = Pixels::capture(&mut renderer, Size::new(410, 270), scale, |renderer| {
            let placement = Transformation::translate(9., 11.) * Transformation::scale(1.5);
            renderer.with_transformation(placement, |renderer| {
                let paint = graphics::Gradient::projected(ramp.clone().into(), bounds);
                renderer.fill_gradient_quad(quad, paint);
            });
            let beside = Transformation::translate(200., 0.) * placement;
            renderer.with_transformation(beside, |renderer| renderer.fill_quad(quad, ramp.clone()));
        });
        // The projected center is (-7.5, 83). The half-longer-side unit is
        // 80 before scaling, compared with the legacy half-diagonal of 100.
        let half = 0.5 / scale as f32;
        for [x, y] in [[17, 83], [105, 100], [188, 81], [180, 242]] {
            let distance = (x as f32 + half + 7.5).hypot(y as f32 + half - 83.);
            for (left, unit) in [(0, 80.), (200, 100.)] {
                let t = (distance / (unit * 1.75 * 1.5)).min(1.);
                pixels.check([left + x, y], Color::from_linear_rgba(t, t, t, 1.));
            }
        }
    }
}

#[test]
fn an_explicit_axis_keeps_every_stop_and_the_right_side_of_a_tie() {
    let Some(mut renderer) = headless() else {
        return;
    };
    let blue = Color { a: 0.5, ..BLUE };
    let color = |i: u32| [RED, GREEN, blue][i as usize % 3];
    for scale in [1, 2] {
        let at = |x: u32| (x as f32 + 0.5 / scale as f32 - 16.) / 128.;
        let edge = at(84);
        let band = 1. / 32_768.;
        let ramp = graphics::gradient::Linear::new(Point::new(16., 8.), Point::new(144., 8.))
            .add_stops((0..17).map(|i| gradient::ColorStop {
                offset: at(20 + 3 * i),
                color: color(i),
            }))
            .add_stop(at(82), RED)
            .add_stop(edge - band, RED)
            .add_stop(edge - band, GREEN)
            .add_stop(edge, GREEN)
            .add_stop(edge, blue)
            .add_stop(edge + band, blue)
            .add_stop(edge + band, Color::WHITE);
        let pixels = Pixels::capture(&mut renderer, Size::new(200, 32), scale, |renderer| {
            let quad = Quad {
                bounds: Rectangle::new(Point::new(4., 4.), Size::new(192., 24.)),
                ..Quad::default()
            };
            renderer.fill_gradient_quad(quad, ramp.into());
        });
        for i in 0..17 {
            pixels.check([20 + 3 * i, 12], color(i));
        }
        for (x, expected) in [
            (8, RED),
            (83, RED),
            (84, blue),
            (85, Color::WHITE),
            (179, Color::WHITE),
        ] {
            pixels.check([x, 12], expected);
        }
    }
}
