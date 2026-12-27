use super::*;

use crate::core::{Degrees, Size, gradient};

#[test]
fn projected_linear_spans_the_extreme_corners_without_changing_backgrounds() {
    let bounds = Rectangle::new(Point::new(17., 11.), Size::new(342., 132.));
    let gradient = core::Gradient::Linear(gradient::Linear {
        angle: Degrees(113.).into(),
        stops: Stops::default(),
    });
    let [x1, y1, x2, y2] = pack(&gradient, bounds).direction;
    assert!((Point::new(x1, y1).distance(Point::new(x2, y2)) - 314.812_65).abs() < 0.0001);

    let Gradient::Linear(linear) = Gradient::projected(gradient, bounds) else {
        panic!("expected linear endpoints");
    };
    assert!(linear.start.distance(Point::new(19.368_496, 5.420_173)) < 0.0001);
    assert!(linear.end.distance(Point::new(356.631_5, 148.579_83)) < 0.0001);
    assert!((linear.start.distance(linear.end) - 366.389_16).abs() < 0.0001);
}

#[test]
fn projected_axes_keep_the_start_corner_when_reversed_or_transformed() {
    let bounds = Rectangle::with_size(Size::new(128., 128.));
    let transform = Transformation::translate(2., 3.) * Transformation::scale(2.);
    for (angle, start, end) in [
        (0., [64., 128.], [64., 0.]),
        (45., [0., 128.], [128., 0.]),
        (90., [0., 64.], [128., 64.]),
        (135., [0., 0.], [128., 128.]),
        (180., [64., 0.], [64., 128.]),
        (225., [128., 0.], [0., 128.]),
        (270., [128., 64.], [0., 64.]),
        (315., [128., 128.], [0., 0.]),
    ] {
        let source = gradient::Linear::new(Degrees(angle));
        let paint = Gradient::projected(source.into(), bounds);
        let Gradient::Linear(axis) = paint.transformed(transform) else {
            panic!("expected a linear gradient");
        };
        assert!(axis.start.distance(Point::from(start) * transform) < 0.0001);
        assert!(axis.end.distance(Point::from(end) * transform) < 0.0001);
    }
}

#[test]
fn projected_polar_gradients_keep_external_centers_and_ordered_stops() {
    let bounds = Rectangle::new(Point::new(10., 20.), Size::new(60., 80.));
    let center = Point::new(1.5, -0.125);
    let source = gradient::Radial {
        center,
        radius: 1.5,
        stops: Stops::default(),
    }
    .add_stop(0.5, Color::WHITE)
    .add_stop(0.5, Color::BLACK)
    .add_stop(1., Color::TRANSPARENT);
    let radial = core::Gradient::Radial(source);
    assert_eq!(pack(&radial, bounds).direction, [100., 10., 75., 0.]);
    let conic = core::Gradient::Conic(gradient::Conic {
        center,
        angle: core::Radians(1.25),
        stops: radial.stops().clone(),
    });
    let transform = Transformation::translate(2., 3.) * Transformation::scale(2.);
    for (gradient, direction) in [
        (radial, [202., 23., 120., 0.]),
        (conic, [202., 23., 1.25, 0.]),
    ] {
        let stops = gradient.stops().clone();
        let paint = Gradient::projected(gradient, bounds).transformed(transform);
        assert_eq!(paint.pack().direction, direction);
        assert_eq!(paint.stops(), &stops);
    }
}

#[test]
fn geometry_builders_keep_the_complete_authored_ramp() {
    let center = Point::new(16., 24.);
    let input = (0..17).rev().map(|index| ColorStop {
        offset: index as f32 / 16.,
        color: Color::BLACK,
    });
    let stops: Vec<_> = input
        .chain([ColorStop {
            offset: 0.5,
            color: Color::WHITE,
        }])
        .collect();
    let linear = Linear::new(Point::ORIGIN, center).add_stops(stops.iter().copied());
    let radial = Radial::new(center, 5.).add_stops(stops.iter().copied());
    let conic = Conic::new(center, 0.).add_stops(stops);

    for stops in [linear.stops, radial.stops, conic.stops] {
        let stops = stops.as_slice();
        assert_eq!(stops.len(), 18);
        assert!(stops.is_sorted_by(|a, b| a.offset <= b.offset));
        assert_eq!(
            stops[8],
            ColorStop {
                offset: 0.5,
                color: Color::BLACK
            }
        );
        assert_eq!(
            stops[9],
            ColorStop {
                offset: 0.5,
                color: Color::WHITE
            }
        );
    }
}

#[test]
fn inline_transport_keeps_f32_offsets_and_straight_linear_color() {
    let transparent = Color::from_rgba(0.1728395, 0.62741, 0.83391, 0.0);
    let translucent = Color::from_rgba(0.91834, 0.35008, 0.21073, 0.62917);
    let packed = Linear::new(Point::ORIGIN, Point::new(1.0, 0.0))
        .add_stop(0.50001, transparent)
        .add_stop(0.50002, translucent)
        .pack();

    assert_eq!(packed.meta, [0, 0, 2]);
    assert_eq!(packed.offsets, [0.50001, 0.50002]);
    assert_eq!(
        packed.colors,
        [transparent.into_linear(), translucent.into_linear()]
    );
}
