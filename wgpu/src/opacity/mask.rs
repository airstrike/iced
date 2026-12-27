use super::{Amount, Group};
use crate::core::{Rectangle, border};
use crate::graphics::opacity;

/// Uniforms shared by every opacity and backdrop blend pipeline.
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct Mask {
    metadata: [f32; 4],
    frame: [f32; 4],
    radii: [f32; 4],
    source_matrix: [f32; 4],
    clip_rotation: [f32; 4],
    ramp: [f32; 4],
    pub backdrop: [f32; 4],
}

impl Mask {
    pub fn new(group: &Group, factor: f32, operator: Option<u32>) -> Self {
        let bounds = group.bounds;
        let target = group.target();
        let rotation = group.placement.map_or(0., |p| p.radians);
        let (s, c) = rotation.sin_cos();
        let (alpha, ramp) = match group.amount {
            Amount::Uniform(alpha) => (alpha, [0.; 4]),
            Amount::Linear(linear) => {
                let [from, to] = linear.opacities();
                let [x, y, offset] = projection(bounds, linear);
                (from, [x, y, offset, to - from])
            }
        };
        let mut mask = Self {
            metadata: [alpha, operator.unwrap_or_default() as f32, 0., 0.],
            source_matrix: [
                c * target.width / bounds.width,
                -s * target.height / bounds.width,
                s * target.width / bounds.height,
                c * target.height / bounds.height,
            ],
            ramp,
            ..Self::default()
        };
        if let Some((rotation, radii)) = group.clip {
            let frame = rotation.frame;
            let (s, c) = rotation.radians.sin_cos();
            mask.clip_rotation = [c, s, 1., 0.];
            mask.frame = [
                (frame.x - bounds.x) * factor,
                (frame.y - bounds.y) * factor,
                frame.width * factor,
                frame.height * factor,
            ];
            mask.radii = border::fitted_radii(frame.size(), radii).map(|r| r * factor);
        }
        mask
    }
}

/// Project the group's source UV onto the uncut logical axis. Using the
/// exact bounds keeps texture allocation rounding out of the ramp. Scale
/// cancels between position and axis, and source UV already undoes rotation.
fn projection(bounds: Rectangle, linear: opacity::Linear) -> [f32; 3] {
    let [start, end] = linear.axis();
    let x = f64::from(end.x) - f64::from(start.x);
    let y = f64::from(end.y) - f64::from(start.y);
    let left = f64::from(bounds.x) - f64::from(start.x);
    let top = f64::from(bounds.y) - f64::from(start.y);
    let terms = [
        f64::from(bounds.width) * x,
        f64::from(bounds.height) * y,
        left * x + top * y,
    ];

    // Even an axis shorter than one normal float must yield finite
    // coefficients whose sum fits in the fragment shader.
    let largest = terms.into_iter().map(f64::abs).fold(0., f64::max);
    let divisor = (x * x + y * y).max(largest / (f64::from(f32::MAX) / 4.));
    terms.map(|term| (term / divisor) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Point;

    #[test]
    fn fractional_scroll_preserves_the_original_diagonal() {
        let ramp =
            opacity::Linear::new(Point::new(5.5, -10.25), Point::new(25.5, 9.75), 1., 0.).unwrap();
        let bounds = Rectangle {
            x: 1.5,
            y: 4.75,
            width: 32.25,
            height: 15.5,
        };
        let [x, y, offset] = projection(bounds, ramp);
        for (point, expected) in [(Point::new(10.5, 4.75), 0.5), (Point::new(25.5, 9.75), 1.)] {
            let u = (point.x - bounds.x) / bounds.width;
            let v = (point.y - bounds.y) / bounds.height;
            assert!((x * u + y * v + offset - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn finite_axes_remain_finite_at_shader_precision() {
        let bounds = Rectangle {
            x: 1.,
            y: 3.,
            width: 100.,
            height: 30.,
        };
        for extent in [f32::from_bits(1), f32::MAX] {
            let ramp =
                opacity::Linear::new(Point::ORIGIN, Point::new(extent, extent), 1., 0.).unwrap();
            let [x, y, offset] = projection(bounds, ramp);
            assert!((x + y + offset).is_finite());
        }
    }
}
