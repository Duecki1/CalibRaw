//! How a block of text or an image combines with the photo under it.

/// The separable blend modes of W3C Compositing and Blending Level 1
/// (graphics.wgsl). Edits store the names, so the order may change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Darken,
    Multiply,
    ColorBurn,
    Lighten,
    Screen,
    ColorDodge,
    Overlay,
    SoftLight,
    HardLight,
    Difference,
    Exclusion,
}

impl BlendMode {
    /// Every mode, in the groups a list separates.
    pub const GROUPS: [&'static [Self]; 5] = [
        &[Self::Normal],
        &[Self::Darken, Self::Multiply, Self::ColorBurn],
        &[Self::Lighten, Self::Screen, Self::ColorDodge],
        &[Self::Overlay, Self::SoftLight, Self::HardLight],
        &[Self::Difference, Self::Exclusion],
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Darken => "Darken",
            Self::Multiply => "Multiply",
            Self::ColorBurn => "Color burn",
            Self::Lighten => "Lighten",
            Self::Screen => "Screen",
            Self::ColorDodge => "Color dodge",
            Self::Overlay => "Overlay",
            Self::SoftLight => "Soft light",
            Self::HardLight => "Hard light",
            Self::Difference => "Difference",
            Self::Exclusion => "Exclusion",
        }
    }

    /// What the shaders know the mode by.
    pub const fn shader_id(self) -> u32 {
        self as u32
    }

    /// For edits, which leave Normal out.
    pub(in crate::pipeline) fn is_normal(&self) -> bool {
        *self == Self::Normal
    }
}
