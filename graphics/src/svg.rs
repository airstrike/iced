//! Rasterize vector images with smooth edges.
use resvg::tiny_skia::{Pixmap, PixmapMut, PremultipliedColorU8, Transform};
use resvg::usvg::Tree;

/// The most pixels an image may have while it is oversampled; 4 MiB of memory.
///
/// Images of up to 256x256 pixels are drawn 4 times as large, and images of up
/// to 512x512 pixels twice as large.
const BUDGET: u64 = 1024 * 1024;

/// Renders the [`Tree`] onto an empty `target`.
///
/// `resvg` measures how much of a pixel is covered in only 4x4 samples, which
/// leaves visible steps along curves and slopes. Therefore, images that are not
/// too large are drawn at a multiple of their size and averaged down.
pub fn render(tree: &Tree, transform: Transform, target: &mut PixmapMut<'_>) {
    let (width, height) = (target.width(), target.height());

    let oversampled = [4, 2].into_iter().find_map(|factor| {
        let pixels = u64::from(width) * u64::from(height) * u64::from(factor * factor);

        if pixels > BUDGET {
            return None;
        }

        Some((factor, Pixmap::new(width * factor, height * factor)?))
    });

    let Some((factor, mut oversampled)) = oversampled else {
        resvg::render(tree, transform, target);
        return;
    };

    let scale = factor as f32;

    resvg::render(
        tree,
        transform.post_scale(scale, scale),
        &mut oversampled.as_mut(),
    );

    average(&oversampled, factor as usize, target);
}

/// Sets each pixel of the `target` to the mean of its `factor` x `factor` pixels
/// in the `source`.
///
/// The colors are premultiplied, so transparent pixels do not bleed into the edges.
fn average(source: &Pixmap, factor: usize, target: &mut PixmapMut<'_>) {
    let stride = source.width() as usize;
    let width = target.width() as usize;
    let samples = (factor * factor) as u32;

    let rows = source.pixels().chunks_exact(stride * factor);

    for (rows, target) in rows.zip(target.pixels_mut().chunks_exact_mut(width)) {
        for (x, pixel) in target.iter_mut().enumerate() {
            let mut sum = [0; 4];

            for row in rows.chunks_exact(stride) {
                for sample in &row[x * factor..(x + 1) * factor] {
                    sum[0] += u32::from(sample.red());
                    sum[1] += u32::from(sample.green());
                    sum[2] += u32::from(sample.blue());
                    sum[3] += u32::from(sample.alpha());
                }
            }

            let [r, g, b, a] = sum.map(|sum| ((sum + samples / 2) / samples) as u8);

            *pixel = PremultipliedColorU8::from_rgba(r, g, b, a)
                .expect("The mean of a color is at most the mean of its alpha");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use resvg::usvg::Options;

    fn draw(svg: &str, size: u32) -> Pixmap {
        let tree = Tree::from_str(svg, &Options::default()).expect("Parse SVG");
        let scale = size as f32 / tree.size().width();

        let mut pixmap = Pixmap::new(size, size).expect("Create pixmap");
        render(
            &tree,
            Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );

        pixmap
    }

    /// Returns the largest difference between the alpha of a pixel of a circle
    /// and how much of the pixel is actually inside of it.
    fn error(size: u32) -> f32 {
        const SAMPLES: u32 = 32;

        let circle = draw(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="5" cy="5" r="4.7" fill="#f00"/></svg>"##,
            size,
        );

        let center = size as f32 / 2.0;
        let radius = size as f32 * 0.47;
        let sample = |i: u32| (i as f32 + 0.5) / SAMPLES as f32;

        circle
            .pixels()
            .iter()
            .zip(0..)
            .map(|(pixel, i)| {
                let (x, y) = ((i % size) as f32, (i / size) as f32);

                let inside = (0..SAMPLES * SAMPLES)
                    .filter(|i| {
                        let x = x + sample(i % SAMPLES) - center;
                        let y = y + sample(i / SAMPLES) - center;

                        x.hypot(y) < radius
                    })
                    .count();

                let coverage = inside as f32 / (SAMPLES * SAMPLES) as f32;

                (f32::from(pixel.alpha()) / 255.0 - coverage).abs()
            })
            .fold(0.0, f32::max)
    }

    #[test]
    fn curves_are_covered_precisely() {
        for size in [14, 18, 68, 136, 256] {
            let error = error(size);

            assert!(error < 0.05, "{error} at {size}");
        }
    }

    #[test]
    fn edges_on_the_pixel_grid_stay_sharp() {
        let square = draw(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect x="1" y="2" width="5" height="4" fill="#fff"/></svg>"##,
            16,
        );

        for (pixel, i) in square.pixels().iter().zip(0..) {
            let (x, y) = (i % 16, i / 16);
            let is_inside = (2..12).contains(&x) && (4..12).contains(&y);

            assert_eq!(pixel.alpha(), if is_inside { 255 } else { 0 }, "{x}, {y}");
        }
    }

    #[test]
    fn edges_keep_their_color() {
        let circle = draw(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="5" cy="5" r="4.7" fill="#f00"/></svg>"##,
            33,
        );

        for pixel in circle.pixels() {
            assert_eq!(pixel.red(), pixel.alpha());
            assert_eq!((pixel.green(), pixel.blue()), (0, 0));
        }
    }

    #[test]
    fn images_beyond_the_budget_are_drawn_directly() {
        let square = draw(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><rect width="1" height="1" fill="#fff"/></svg>"##,
            600,
        );

        assert!(square.pixels().iter().all(|pixel| pixel.alpha() == 255));
    }
}
