//! Spatial opacity for an isolated group of drawing operations.
use crate::core::{self, Point, Rectangle};

/// A clamped opacity ramp along a line in local logical coordinates.
///
/// Opacity is constant on each line perpendicular to the axis. Outside
/// the segment it stays at the nearer endpoint's opacity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Linear {
    start: Point,
    end: Point,
    from: f32,
    to: f32,
}

impl Linear {
    /// Returns `None` unless the points are finite and distinct and both
    /// opacities belong to `0.0..=1.0`.
    pub fn new(start: Point, end: Point, from: f32, to: f32) -> Option<Self> {
        if start == end
            || !start.x.is_finite()
            || !start.y.is_finite()
            || !end.x.is_finite()
            || !end.y.is_finite()
            || !(0.0..=1.0).contains(&from)
            || !(0.0..=1.0).contains(&to)
        {
            return None;
        }

        Some(Self {
            start,
            end,
            from,
            to,
        })
    }

    /// The logical endpoints, which may lie outside the visible group.
    #[must_use]
    pub fn axis(self) -> [Point; 2] {
        [self.start, self.end]
    }

    /// The opacity at the start and end of the axis, respectively.
    #[must_use]
    pub fn opacities(self) -> [f32; 2] {
        [self.from, self.to]
    }
}

/// A renderer that can vary the opacity of a group across its surface.
pub trait Renderer: core::Renderer {
    /// Opens an isolated group clipped to `bounds`. Close it with
    /// [`end_opacity`](core::Renderer::end_opacity).
    fn start_linear_opacity(&mut self, bounds: Rectangle, ramp: Linear);

    /// Applies `ramp` once to the composited result of `draw`, including
    /// where its primitives overlap. Clipping the group to `bounds` leaves
    /// the ramp anchored to its original logical endpoints.
    fn with_linear_opacity(
        &mut self,
        bounds: Rectangle,
        ramp: Linear,
        draw: impl FnOnce(&mut Self),
    ) {
        self.start_linear_opacity(bounds, ramp);
        draw(self);
        self.end_opacity();
    }
}

#[cfg(debug_assertions)]
impl Renderer for () {
    fn start_linear_opacity(&mut self, _bounds: Rectangle, _ramp: Linear) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramps_preserve_endpoint_order_and_can_be_constant() {
        let a = Point::new(6., 4.);
        let b = Point::new(-10., 3.);
        for opacities in [[0., 1.], [1., 0.], [0.5, 0.5]] {
            let ramp = Linear::new(a, b, opacities[0], opacities[1]).unwrap();
            assert_eq!(ramp.axis(), [a, b]);
            assert_eq!(ramp.opacities(), opacities);
        }
    }

    #[test]
    fn ramps_require_a_finite_axis_and_unit_opacities() {
        let a = Point::ORIGIN;
        let b = Point::new(0., 1.);
        assert!(Linear::new(a, a, 0., 1.).is_none());
        for value in [f32::NAN, f32::NEG_INFINITY, f32::INFINITY] {
            assert!(Linear::new(Point::new(value, 0.), b, 0., 1.).is_none());
            assert!(Linear::new(a, Point::new(1., value), 0., 1.).is_none());
        }
        for value in [-0.1, 1.1, f32::NAN, f32::INFINITY] {
            assert!(Linear::new(a, b, value, 1.).is_none());
            assert!(Linear::new(a, b, 0., value).is_none());
        }
    }
}
