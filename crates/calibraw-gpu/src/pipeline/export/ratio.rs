//! The width-to-height ratio of an export's shape, shared by carousel slides and frames.

/// The shape of an export: a carousel's slides or a frame's file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputRatio {
    #[default]
    FourFive,
    ThreeFour,
    Square,
    /// Width and height, each in `1..=MAX_TERM`.
    Custom {
        width: u16,
        height: u16,
    },
}

impl OutputRatio {
    /// The largest term of a custom ratio. Carousel slides are whole multiples of their ratio,
    /// so this keeps the smallest possible stencil small enough for small photos.
    pub const MAX_TERM: u16 = 99;

    /// Width and height, in their lowest terms.
    pub(super) fn lowest_terms(self) -> (u32, u32) {
        let (width, height) = self.terms();
        let (width, height) = (u32::from(width), u32::from(height));
        let (mut divisor, mut remainder) = (width, height);
        while remainder != 0 {
            (divisor, remainder) = (remainder, divisor % remainder);
        }
        (width / divisor, height / divisor)
    }

    /// The ratio with these terms: a preset when one matches.
    pub fn from_terms(width: u16, height: u16) -> Self {
        match (width, height) {
            (4, 5) => Self::FourFive,
            (3, 4) => Self::ThreeFour,
            (1, 1) => Self::Square,
            _ => Self::Custom { width, height },
        }
    }

    /// Width and height; custom terms are clamped to `1..=MAX_TERM`, as saved settings
    /// may hold any.
    pub fn terms(self) -> (u16, u16) {
        match self {
            Self::FourFive => (4, 5),
            Self::ThreeFour => (3, 4),
            Self::Square => (1, 1),
            Self::Custom { width, height } => (
                width.clamp(1, Self::MAX_TERM),
                height.clamp(1, Self::MAX_TERM),
            ),
        }
    }
}
