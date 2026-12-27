//! `LocalAdjustments`: the adjustments a mask applies.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct LocalAdjustments {
    pub exposure: f32,
    pub contrast: f32,
    /// How [`Self::contrast`] treats colour. Written in every file: masks
    /// without it were saved before [`ToneResponse::Rgb`]
    /// (`migrations/tone_responses.rs`).
    ///
    /// [`ToneResponse::Rgb`]: crate::pipeline::ToneResponse::Rgb
    #[serde(default)]
    pub contrast_response: crate::pipeline::ToneResponse,
    pub highlights: f32,
    #[serde(
        default,
        rename = "legacy_highlights",
        with = "crate::migrations::highlights_reach",
        skip_serializing_if = "crate::migrations::highlights_reach::is_protected"
    )]
    pub highlights_response: crate::pipeline::HighlightsResponse,
    pub shadows: f32,
    /// The response of this control in edits saved through schema 5.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_shadows: bool,
    pub whites: f32,
    /// Whites saved through schema 9 had a broad response around the median.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_whites: bool,
    pub blacks: f32,
    /// How [`Self::blacks`] treats colour, written like
    /// [`Self::contrast_response`].
    #[serde(default)]
    pub blacks_response: crate::pipeline::ToneResponse,
    pub temperature: f32,
    pub tint: f32,
    #[serde(default)]
    pub hue: f32,
    /// As [`ExposureParams::vibrance`](crate::pipeline::ExposureParams::vibrance),
    /// inside the mask. Left out of files while zero.
    #[serde(default, skip_serializing_if = "crate::pipeline::geometry::is_zero")]
    pub vibrance: f32,
    pub saturation: f32,
    pub texture: f32,
    pub clarity: f32,
    pub dehaze: f32,
    /// Noise reduction of the brightness inside the mask, on top of the
    /// photo's own (`mask_denoise.wgsl`). Left out of files while zero.
    #[serde(default, skip_serializing_if = "crate::pipeline::geometry::is_zero")]
    pub luminance_denoise: f32,
    /// The same for colour noise.
    #[serde(default, skip_serializing_if = "crate::pipeline::geometry::is_zero")]
    pub color_denoise: f32,
    /// Sharpens above zero and softens below it. Left out of files while zero.
    #[serde(default, skip_serializing_if = "crate::pipeline::geometry::is_zero")]
    pub sharpness: f32,
    #[serde(
        default,
        rename = "legacy_dehaze",
        with = "crate::migrations::added_haze",
        skip_serializing_if = "crate::migrations::added_haze::is_protected"
    )]
    pub added_haze_response: crate::pipeline::AddedHazeResponse,
    /// As [`ExposureParams::brightness`](crate::pipeline::ExposureParams::brightness),
    /// inside the mask. Left out of files while zero.
    #[serde(default, skip_serializing_if = "crate::pipeline::geometry::is_zero")]
    pub brightness: f32,
    pub tone_curve: crate::pipeline::PointCurve,
    /// How [`Self::tone_curve`] treats colour, written like
    /// [`Self::contrast_response`].
    #[serde(default)]
    pub tone_curve_response: crate::pipeline::ToneResponse,
    pub tone_curve_red: crate::pipeline::PointCurve,
    pub tone_curve_green: crate::pipeline::PointCurve,
    pub tone_curve_blue: crate::pipeline::PointCurve,
    pub hsl_hue: [f32; 8],
    #[serde(
        default,
        rename = "legacy_hsl_hue",
        with = "crate::migrations::mixer_hue",
        skip_serializing_if = "crate::migrations::mixer_hue::is_local"
    )]
    pub mixer_hue_response: crate::pipeline::MixerHueResponse,
    pub hsl_saturation: [f32; 8],
    /// The response of negative [`Self::hsl_saturation`] in edits saved
    /// through schema 6, which spares pale colours.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_hsl_saturation: bool,
    pub hsl_luminance: [f32; 8],
    /// As [`ExposureParams::monochrome_mix`](crate::pipeline::ExposureParams::monochrome_mix),
    /// inside the mask: the mix of a black-and-white photo, which renders
    /// in place of this mask's colour mixer. Left out of files while zero.
    #[serde(
        default,
        skip_serializing_if = "crate::pipeline::basicadj::bands_are_zero"
    )]
    pub monochrome_mix: [f32; 8],
    #[serde(default)]
    pub point_colors: crate::pipeline::PointColors,
    #[serde(skip)]
    pub point_color_visualize: Option<usize>,
    pub color_grading: crate::pipeline::ColorGrading,
}

impl Default for LocalAdjustments {
    fn default() -> Self {
        use effect_params::adjustment;

        Self {
            exposure: adjustment::EXPOSURE.default,
            contrast: adjustment::CONTRAST.default,
            contrast_response: crate::pipeline::ToneResponse::Rgb,
            highlights: adjustment::HIGHLIGHTS.default,
            shadows: adjustment::SHADOWS.default,
            legacy_shadows: false,
            highlights_response: crate::pipeline::HighlightsResponse::Protected,
            legacy_whites: false,
            whites: adjustment::WHITES.default,
            blacks: adjustment::BLACKS.default,
            blacks_response: crate::pipeline::ToneResponse::Rgb,
            temperature: adjustment::TEMPERATURE.default,
            tint: adjustment::TINT.default,
            hue: adjustment::HUE.default,
            vibrance: adjustment::VIBRANCE.default,
            saturation: adjustment::SATURATION.default,
            texture: adjustment::TEXTURE.default,
            clarity: adjustment::CLARITY.default,
            dehaze: adjustment::DEHAZE.default,
            luminance_denoise: adjustment::LUMINANCE_DENOISE.default,
            color_denoise: adjustment::COLOR_DENOISE.default,
            sharpness: adjustment::SHARPNESS.default,
            added_haze_response: crate::pipeline::AddedHazeResponse::Protected,
            brightness: adjustment::BRIGHTNESS.default,
            tone_curve: crate::pipeline::PointCurve::linear(),
            tone_curve_response: crate::pipeline::ToneResponse::Rgb,
            tone_curve_red: crate::pipeline::PointCurve::linear(),
            tone_curve_green: crate::pipeline::PointCurve::linear(),
            tone_curve_blue: crate::pipeline::PointCurve::linear(),
            hsl_hue: [0.0; 8],
            mixer_hue_response: crate::pipeline::MixerHueResponse::Local,
            hsl_saturation: [0.0; 8],
            legacy_hsl_saturation: false,
            hsl_luminance: [0.0; 8],
            monochrome_mix: [0.0; 8],
            point_colors: crate::pipeline::PointColors::default(),
            point_color_visualize: None,
            color_grading: crate::pipeline::ColorGrading::default(),
        }
    }
}

impl LocalAdjustments {
    pub fn curve_feature_flags(self) -> u32 {
        u32::from(!self.tone_curve.is_identity())
            | (u32::from(!self.tone_curve_red.is_identity()) << 1)
            | (u32::from(!self.tone_curve_green.is_identity()) << 2)
            | (u32::from(!self.tone_curve_blue.is_identity()) << 3)
    }

    pub fn has_color_mixer(self) -> bool {
        self.hsl_hue
            .iter()
            .chain(&self.hsl_saturation)
            .chain(&self.hsl_luminance)
            .any(|value| value.abs() > 1e-6)
    }

    pub fn has_color_grading(self) -> bool {
        !self.color_grading.is_neutral()
    }

    pub fn is_neutral(self) -> bool {
        let mut normalized = self;
        if normalized.color_grading.is_neutral() {
            normalized.color_grading = crate::pipeline::ColorGrading::default();
        }
        if !normalized.point_colors.has_adjustments() {
            normalized.point_colors.clear();
        }
        normalized.point_color_visualize = None;
        normalized == Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn sanitize_tone_curves(&mut self) {
        self.tone_curve.sanitize();
        self.tone_curve_red.sanitize();
        self.tone_curve_green.sanitize();
        self.tone_curve_blue.sanitize();
    }
}
