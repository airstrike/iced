//! Draw the mouse cursor from your own pixels.
use crate::{Point, Size};

use bytes::Bytes;

use std::fmt;
use std::hash;
use std::sync::atomic::{self, AtomicU64};

/// Builds an [`Icon`] from its RGBA pixels in the `sRGB` color space.
///
/// The `hotspot` is the pixel of the image that points at the cursor position.
///
/// The shell turns each [`Icon`] into a native cursor the first time it is
/// shown and reuses it afterwards, so build an [`Icon`] once and clone it.
pub fn from_rgba(
    rgba: impl Into<Bytes>,
    size: Size<u16>,
    hotspot: Point<u16>,
) -> Result<Icon, Error> {
    from_rgba_scaled(rgba, size, hotspot, 1.0)
}

/// Builds an [`Icon`] from RGBA pixels drawn at `scale` pixels per point.
///
/// The `size` and `hotspot` are in the image's pixels. The cursor shows at
/// `size / scale` points, so an image drawn at twice its size with a scale of
/// `2.0` stays sharp on a high-density screen. Platforms that can't scale a
/// cursor show the image at its pixel size.
pub fn from_rgba_scaled(
    rgba: impl Into<Bytes>,
    size: Size<u16>,
    hotspot: Point<u16>,
    scale: f32,
) -> Result<Icon, Error> {
    let rgba = rgba.into();

    if !rgba.len().is_multiple_of(4) {
        return Err(Error::ByteCountNotDivisibleBy4 {
            byte_count: rgba.len(),
        });
    }

    let pixel_count = rgba.len() / 4;
    let area = usize::from(size.width) * usize::from(size.height);

    if pixel_count != area {
        return Err(Error::DimensionsVsPixelCount { size, pixel_count });
    }

    if hotspot.x >= size.width || hotspot.y >= size.height {
        return Err(Error::HotspotOutOfBounds { size, hotspot });
    }

    if !(scale.is_finite() && scale > 0.0) {
        return Err(Error::InvalidScale);
    }

    Ok(Icon {
        id: Id::unique(),
        rgba,
        size,
        hotspot,
        scale,
    })
}

/// A mouse cursor drawn from RGBA pixels.
///
/// Clones are cheap and share the same [`Id`].
#[derive(Clone)]
pub struct Icon {
    id: Id,
    rgba: Bytes,
    size: Size<u16>,
    hotspot: Point<u16>,
    scale: f32,
}

impl Icon {
    /// Returns the unique [`Id`] of the [`Icon`].
    pub fn id(&self) -> Id {
        self.id
    }

    /// Returns the RGBA pixels of the [`Icon`].
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// Returns the size of the [`Icon`] in pixels.
    pub fn size(&self) -> Size<u16> {
        self.size
    }

    /// Returns the pixel of the [`Icon`] that points at the cursor position.
    pub fn hotspot(&self) -> Point<u16> {
        self.hotspot
    }

    /// Returns how many pixels of the [`Icon`] make up one point on screen.
    pub fn scale(&self) -> f32 {
        self.scale
    }
}

impl PartialEq for Icon {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Icon {}

impl PartialOrd for Icon {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Icon {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.id.cmp(&other.id)
    }
}

impl hash::Hash for Icon {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl fmt::Debug for Icon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Icon")
            .field("id", &self.id)
            .field("size", &self.size)
            .field("hotspot", &self.hotspot)
            .field("scale", &self.scale)
            .finish_non_exhaustive()
    }
}

/// The unique identifier of an [`Icon`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(u64);

impl Id {
    fn unique() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);

        Self(NEXT_ID.fetch_add(1, atomic::Ordering::Relaxed))
    }
}

/// An error produced when using [`from_rgba`] with invalid arguments.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The length of the RGBA data isn't divisible by 4, so it can't be read
    /// as 32bpp RGBA pixels.
    #[error(
        "The provided RGBA data (with length {byte_count}) isn't divisible \
        by 4. Therefore, it cannot be safely interpreted as 32bpp RGBA pixels"
    )]
    ByteCountNotDivisibleBy4 {
        /// The length of the provided RGBA data.
        byte_count: usize,
    },
    /// The number of pixels (`rgba.len() / 4`) isn't equal to the area of the size.
    #[error(
        "The number of RGBA pixels ({pixel_count}) does not match the \
        provided size ({}x{}).",
        size.width,
        size.height
    )]
    DimensionsVsPixelCount {
        /// The provided size.
        size: Size<u16>,
        /// The amount of pixels of the provided RGBA data.
        pixel_count: usize,
    },
    /// The hotspot lies outside of the image.
    #[error(
        "The hotspot ({}, {}) lies outside of the {}x{} image.",
        hotspot.x,
        hotspot.y,
        size.width,
        size.height
    )]
    HotspotOutOfBounds {
        /// The provided size.
        size: Size<u16>,
        /// The provided hotspot.
        hotspot: Point<u16>,
    },
    /// The scale isn't a finite number greater than zero.
    #[error("The scale of a cursor must be a finite number greater than zero.")]
    InvalidScale,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_rgba_accepts_matching_pixels() {
        let icon = from_rgba(vec![0; 2 * 3 * 4], Size::new(2, 3), Point::new(1, 2))
            .expect("pixels match the size");

        assert_eq!(icon.size(), Size::new(2, 3));
        assert_eq!(icon.hotspot(), Point::new(1, 2));
        assert_eq!(icon.clone(), icon);
    }

    #[test]
    fn from_rgba_rejects_bad_input() {
        assert_eq!(
            from_rgba(vec![0; 5], Size::new(1, 1), Point::new(0, 0)).err(),
            Some(Error::ByteCountNotDivisibleBy4 { byte_count: 5 })
        );
        assert_eq!(
            from_rgba(vec![0; 8], Size::new(1, 1), Point::new(0, 0)).err(),
            Some(Error::DimensionsVsPixelCount {
                size: Size::new(1, 1),
                pixel_count: 2,
            })
        );
        assert_eq!(
            from_rgba(vec![0; 4], Size::new(1, 1), Point::new(1, 0)).err(),
            Some(Error::HotspotOutOfBounds {
                size: Size::new(1, 1),
                hotspot: Point::new(1, 0),
            })
        );
    }

    #[test]
    fn from_rgba_scaled_keeps_pixels_and_scale() {
        let icon = from_rgba_scaled(
            vec![0; 64 * 64 * 4],
            Size::new(64, 64),
            Point::new(30, 2),
            2.0,
        )
        .expect("pixels match the size");

        assert_eq!(icon.size(), Size::new(64, 64));
        assert_eq!(icon.hotspot(), Point::new(30, 2));
        assert_eq!(icon.scale(), 2.0);
        assert_eq!(
            from_rgba(vec![0; 4], Size::new(1, 1), Point::new(0, 0))
                .expect("valid")
                .scale(),
            1.0
        );
    }

    #[test]
    fn from_rgba_scaled_rejects_bad_scale() {
        for scale in [0.0, -2.0, f32::NAN, f32::INFINITY] {
            assert_eq!(
                from_rgba_scaled(vec![0; 4], Size::new(1, 1), Point::new(0, 0), scale).err(),
                Some(Error::InvalidScale),
            );
        }
    }

    #[test]
    fn icons_differ_by_id() {
        let a = from_rgba(vec![0; 4], Size::new(1, 1), Point::new(0, 0)).expect("valid");
        let b = from_rgba(vec![0; 4], Size::new(1, 1), Point::new(0, 0)).expect("valid");

        assert_ne!(a, b);
    }
}
