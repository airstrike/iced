use crate::{Em, Pixels};

/// The spacing added between glyphs.
///
/// A bare number denotes em units. Use [`Pixels`] for a fixed distance
/// independent of the font size, including in mixed-size text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LetterSpacing {
    /// A fraction of the current run's font size.
    Em(Em),
    /// An absolute distance in logical pixels.
    Pixels(Pixels),
}

impl LetterSpacing {
    /// The font's natural spacing.
    pub const ZERO: Self = Self::Em(Em::ZERO);

    /// Resolves the spacing for a run of the given logical font size.
    pub fn to_em(self, size: Pixels) -> Em {
        match self {
            Self::Em(em) => em,
            Self::Pixels(px) if size.0 > 0.0 => Em(px.0 / size.0),
            Self::Pixels(_) => Em::ZERO,
        }
    }
}

impl Default for LetterSpacing {
    fn default() -> Self {
        Self::ZERO
    }
}

impl From<Pixels> for LetterSpacing {
    fn from(value: Pixels) -> Self {
        Self::Pixels(value)
    }
}

impl From<Em> for LetterSpacing {
    fn from(value: Em) -> Self {
        Self::Em(value)
    }
}

impl From<f32> for LetterSpacing {
    fn from(value: f32) -> Self {
        Self::Em(value.into())
    }
}

impl From<i32> for LetterSpacing {
    fn from(value: i32) -> Self {
        Self::Em(value.into())
    }
}

impl From<u32> for LetterSpacing {
    fn from(value: u32) -> Self {
        Self::Em(value.into())
    }
}

impl From<usize> for LetterSpacing {
    fn from(value: usize) -> Self {
        Self::Em(value.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_resolve_at_the_run_size_while_numbers_stay_in_ems() {
        let spacing = LetterSpacing::from(Pixels(-0.5));
        assert_eq!(spacing.to_em(Pixels(20.0)), Em(-0.025));
        assert_eq!(spacing.to_em(Pixels::ZERO), Em::ZERO);
        assert_eq!(LetterSpacing::from(-0.5).to_em(Pixels(20.0)), Em(-0.5));
        assert_eq!(LetterSpacing::from(0), LetterSpacing::default());
    }
}
