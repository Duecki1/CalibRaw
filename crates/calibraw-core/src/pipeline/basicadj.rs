use super::calibration::Calibration;
use super::card_switches::CardSwitches;
use super::film_negative::FilmSource;
use super::noise::DenoiseQuality;
use super::parametric_curve::ParametricCurve;
use super::sigmoid::{SceneRendering, SigmoidParams};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum DemosaicMode {
    #[default]
    Reference,
    FrequencyDomainChroma,
    Dual,
}

impl DemosaicMode {
    pub const fn shader_value(self) -> f32 {
        match self {
            Self::Reference => 0.0,
            Self::FrequencyDomainChroma => 1.0,
            Self::Dual => 2.0,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Reference => "Reference (RCD / Markesteijn 3-pass)",
            Self::FrequencyDomainChroma => "Frequency-domain chroma",
            Self::Dual => "Dual demosaic (robust)",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum HighlightReconstructionMethod {
    Off,
    Lch,
    #[default]
    InpaintOpposed,
}

impl HighlightReconstructionMethod {
    pub const fn shader_value(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Lch => 1.0,
            Self::InpaintOpposed => 2.0,
        }
    }
}

pub const MAX_POINT_CURVE_POINTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct PointCurve {
    #[serde(deserialize_with = "crate::migrations::point_curve_slots::deserialize")]
    pub points: [[f32; 2]; MAX_POINT_CURVE_POINTS],
    pub len: u32,
}

impl PointCurve {
    pub const fn linear() -> Self {
        let mut points = [[1.0, 1.0]; MAX_POINT_CURVE_POINTS];
        points[0] = [0.0, 0.0];
        Self { points, len: 2 }
    }

    pub fn reset(&mut self) {
        *self = Self::linear();
    }

    pub fn is_identity(&self) -> bool {
        let len = self.len.clamp(2, MAX_POINT_CURVE_POINTS as u32) as usize;
        if self.points[0][0].abs() > 1e-6 || (self.points[len - 1][0] - 1.0).abs() > 1e-6 {
            return false;
        }
        self.points[..len]
            .iter()
            .all(|point| (point[1] - point[0]).abs() <= 1e-6)
    }

    pub fn sanitize(&mut self) {
        const MIN_X_GAP: f32 = 0.005;

        self.len = self.len.clamp(2, MAX_POINT_CURVE_POINTS as u32);
        let len = self.len as usize;
        for index in 0..len {
            let lower = if index == 0 {
                0.0
            } else {
                self.points[index - 1][0] + MIN_X_GAP
            };
            let remaining = (len - 1 - index) as f32;
            let upper = 1.0 - MIN_X_GAP * remaining;
            self.points[index][0] = self.points[index][0].clamp(lower, upper.max(lower));
            self.points[index][1] = self.points[index][1].clamp(0.0, 1.0);
        }
        for point in &mut self.points[len..] {
            *point = [1.0, 1.0];
        }
    }
}

impl Default for PointCurve {
    fn default() -> Self {
        Self::linear()
    }
}

/// How capture sharpening (the Detail card's Amount, Radius, Detail and
/// Masking) sharpens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SharpenMethod {
    /// Richardson-Lucy deconvolution of luminance with a Gaussian blur, in
    /// the RAW stage after demosaicing, as darktable's and RawTherapee's
    /// capture sharpening (`capture_deconvolution.wgsl`).
    #[default]
    Deconvolution,
    /// The edge-aware local contrast boost of the scene tone pass
    /// (`detail_capture.wgsl`), whose result stays within each pixel's
    /// neighbourhood. Edits saved before [`Self::Deconvolution`] render with
    /// it (`migrations/capture_sharpening.rs`), and only on their own photo:
    /// presets and pasted settings take deconvolution
    /// ([`ExposureParams::use_deconvolution`]), so no new edit sharpens with
    /// it.
    ///
    /// migration: remove in v2.0.0, with the scene tone pass's global
    /// capture sharpening that renders it.
    Legacy,
}

impl SharpenMethod {
    /// The Amount of [`Self::Legacy`] when an edit saved none, which its
    /// slider resets to.
    pub const LEGACY_DEFAULT_AMOUNT: f32 = 40.0;
    /// The Radius of [`Self::Legacy`] when an edit saved none, which its
    /// slider resets to.
    pub const LEGACY_DEFAULT_RADIUS: f32 = 1.0;
}

/// How a tone control (the master tone curve, Contrast of a mask, Blacks)
/// treats a pixel's colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToneResponse {
    /// Map the smallest and largest linear Rec.2020 channels through the
    /// tone curve and keep the middle channel's relative position between
    /// them. This preserves RGB hue as contrast changes saturation
    /// (DNG SDK, `RefBaselineRGBTone`).
    #[default]
    Rgb,
    /// The control maps the luminance and scales RGB by the same ratio,
    /// keeping chromaticity: contrast leaves saturation as it was. Edits saved
    /// before [`Self::Rgb`] render with it (`migrations/tone_responses.rs`),
    /// which is never chosen for a new edit.
    ///
    /// migration: remove in v2.0.0, with the shader branches that read it.
    Luminance,
}

impl ToneResponse {
    /// Whether the control renders in [`Self::Luminance`], for the shader's
    /// legacy flags.
    pub const fn is_luminance(self) -> bool {
        matches!(self, Self::Luminance)
    }
}

/// Whether the photo develops in colour or black and white, the Color card's
/// choice (Lightroom's Treatment).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Treatment {
    #[default]
    Color,
    /// Black and white: the view node turns the photo grey where the colour
    /// mixers run, keeping each pixel's OKLab lightness, and the mix
    /// ([`ExposureParams::monochrome_mix`], and each mask's
    /// [`LocalAdjustments::monochrome_mix`]) brightens or darkens the grey
    /// by the colours before it (`apply_monochrome_mix` in
    /// view_transform.wgsl).
    ///
    /// Controls with no colour to act on do not render, globally or in a
    /// mask: Saturation, Vibrance, Hue, the colour mixer (Hue, Saturation and
    /// Luminance) and Point Color. Their values stay in the edit for a return
    /// to [`Self::Color`], and the mix stays for a return to black and white.
    /// White balance, Calibration, a mask's Temperature and Tint and the
    /// channel curves change the colours the mix reads; Color Grading, the
    /// LUT and colour grain, after the grey, tone it.
    ///
    /// [`LocalAdjustments::monochrome_mix`]: super::LocalAdjustments::monochrome_mix
    Monochrome,
}

impl Treatment {
    pub const fn is_monochrome(self) -> bool {
        matches!(self, Self::Monochrome)
    }

    /// Takes a reference for `skip_serializing_if`.
    pub const fn is_color(&self) -> bool {
        matches!(self, Self::Color)
    }
}

/// Whether every one of a mixer's eight colour bands is 0. Takes a reference
/// for `skip_serializing_if`.
pub(crate) fn bands_are_zero(bands: &[f32; 8]) -> bool {
    bands.iter().all(|value| *value == 0.0)
}

/// Whether the camera profile's own tone curve (the DCP's ProfileToneCurve)
/// renders the scene, in place of the sigmoid. A profile without one renders
/// with the sigmoid either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileToneCurve {
    /// The profile's curve maps the scene to the display, and the sigmoid
    /// settings and Contrast retone its result relative to the default
    /// sigmoid, so at their defaults the photo renders as the profile
    /// intends.
    #[default]
    Applied,
    /// The sigmoid maps the scene to the display, as for a profile without a
    /// curve.
    Ignored,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ColorGradeWheel {
    pub hue: f32,
    pub saturation: f32,
    pub luminance: f32,
}

impl Default for ColorGradeWheel {
    fn default() -> Self {
        Self {
            hue: 0.0,
            saturation: 0.0,
            luminance: 0.0,
        }
    }
}

impl ColorGradeWheel {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn is_neutral(self) -> bool {
        self.saturation.abs() <= 1e-6 && self.luminance.abs() <= 1e-6
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ColorGrading {
    pub shadows: ColorGradeWheel,
    pub midtones: ColorGradeWheel,
    pub highlights: ColorGradeWheel,
    pub global: ColorGradeWheel,
    pub blending: f32,
    pub balance: f32,
    /// The response of the wheels' Luminance in edits saved through schema
    /// 6, which can reverse tones at strong settings.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_luminance: bool,
}

impl Default for ColorGrading {
    fn default() -> Self {
        Self {
            shadows: ColorGradeWheel::default(),
            midtones: ColorGradeWheel::default(),
            highlights: ColorGradeWheel::default(),
            global: ColorGradeWheel::default(),
            blending: 50.0,
            balance: 0.0,
            legacy_luminance: false,
        }
    }
}

impl ColorGrading {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn is_neutral(self) -> bool {
        self.shadows.is_neutral()
            && self.midtones.is_neutral()
            && self.highlights.is_neutral()
            && self.global.is_neutral()
    }
}

const DARKTABLE_SIGMOID_CONTRAST_SOFT_MIN: f32 = 0.7;
const DARKTABLE_SIGMOID_CONTRAST_SOFT_MAX: f32 = 3.0;
pub const MIN_TEMPERATURE_KELVIN: f32 = 1_901.0;
pub const MAX_TEMPERATURE_KELVIN: f32 = 25_000.0;
/// Limits of the white-balance tint the sliders show:
/// 3000 × the CIE 1960 uv distance from the Planckian locus along the
/// isotherm, positive for whites greener than the locus, which balancing
/// turns magenta.
pub const MIN_WHITE_BALANCE_TINT: f32 = -150.0;
pub const MAX_WHITE_BALANCE_TINT: f32 = 150.0;
/// Change of the shown tint per unit of the stored tint offset.
///
/// Stored offsets keep the scale and sign they had when the tint was
/// darktable's Y multiplier (100 per unit of multiplier, positive greener):
/// near neutral daylight one such unit moved the white about 5 tints towards
/// green. Edits saved by older versions, and older versions reading newer
/// edits, therefore keep about the same tint.
pub const WHITE_BALANCE_TINT_PER_OFFSET: f32 = -5.0;
/// Limit of stored tint offsets: the full range of the darktable multiplier
/// (0.135 to 2.326) they were defined on.
pub const GLOBAL_TINT_OFFSET_LIMIT: f32 = 219.1;
pub const GLOBAL_TEMPERATURE_LIMIT: f32 = 500.0;

pub fn temperature_kelvin_from_offset(base_kelvin: f32, offset_mired: f32) -> f32 {
    let base_mired =
        1_000_000.0 / base_kelvin.clamp(MIN_TEMPERATURE_KELVIN, MAX_TEMPERATURE_KELVIN);
    (1_000_000.0 / (base_mired - offset_mired).max(1.0))
        .clamp(MIN_TEMPERATURE_KELVIN, MAX_TEMPERATURE_KELVIN)
}

pub fn temperature_offset_from_kelvin(base_kelvin: f32, target_kelvin: f32) -> f32 {
    let base = base_kelvin.clamp(MIN_TEMPERATURE_KELVIN, MAX_TEMPERATURE_KELVIN);
    let target = target_kelvin.clamp(MIN_TEMPERATURE_KELVIN, MAX_TEMPERATURE_KELVIN);
    (1_000_000.0 / base - 1_000_000.0 / target)
        .clamp(-GLOBAL_TEMPERATURE_LIMIT, GLOBAL_TEMPERATURE_LIMIT)
}

/// Shown tint for a stored offset from the as-shot tint `base_tint`.
pub fn white_balance_tint_from_offset(base_tint: f32, offset: f32) -> f32 {
    (base_tint + offset * WHITE_BALANCE_TINT_PER_OFFSET)
        .clamp(MIN_WHITE_BALANCE_TINT, MAX_WHITE_BALANCE_TINT)
}

/// Stored offset from the as-shot tint `base_tint` for a shown tint.
pub fn white_balance_tint_offset(base_tint: f32, target_tint: f32) -> f32 {
    ((target_tint.clamp(MIN_WHITE_BALANCE_TINT, MAX_WHITE_BALANCE_TINT) - base_tint)
        / WHITE_BALANCE_TINT_PER_OFFSET)
        .clamp(-GLOBAL_TINT_OFFSET_LIMIT, GLOBAL_TINT_OFFSET_LIMIT)
}

/// The global white balance of an edit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum WhiteBalance {
    /// Each photo's own as-shot white balance.
    #[default]
    AsShot,
    /// An absolute white balance. Copies and presets give every photo this
    /// white balance, limited to the slider ranges of its camera.
    Custom {
        /// Correlated colour temperature in kelvin.
        kelvin: f32,
        /// Tint in the units the slider shows, positive magenta (see
        /// [`MIN_WHITE_BALANCE_TINT`]).
        tint: f32,
        /// Temperature and tint offsets of this white balance from the
        /// as-shot white balance of the photo it was last set or opened on,
        /// written for readers up to v1.3. On a photo it was pasted into they
        /// lag behind until that photo is opened.
        ///
        /// migration: remove in v2.0.0 (`migrations::white_balance_offsets`).
        older_reader_offsets: [f32; 2],
    },
    /// Offsets from the as-shot white balance, the only form v1.3 and older
    /// saved: `temperature` in mired, `tint` in stored tint units (see
    /// [`WHITE_BALANCE_TINT_PER_OFFSET`]). Turning them into [`Self::Custom`]
    /// needs the photo, so they are converted when it is opened
    /// (`LoadedRaw::resolve_white_balance`); until then copies and presets
    /// move the shift as before.
    ///
    /// migration: remove in v2.0.0 (`migrations::white_balance_offsets`).
    LegacyOffset { temperature: f32, tint: f32 },
}

/// Which luminance range a Highlights adjustment affects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HighlightsResponse {
    /// Broad, guide-based response used through schema 8.
    /// migration: remove in v2.0.0
    Original,
    /// Broad range with ordered negative gain in schemas 9 through 11.
    /// migration: remove in v2.0.0
    Broad,
    /// Scene-adaptive bright range with limited gain at middle grey.
    #[default]
    Protected,
}

/// How negative Dehaze responds to the estimated scene transmission.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AddedHazeResponse {
    /// Unbounded dark-channel estimate through schema 6.
    /// migration: remove in v2.0.0
    Original,
    /// Ordered transmission without highlight protection in schemas 7 and 8.
    /// migration: remove in v2.0.0
    Ordered,
    #[default]
    Protected,
}

/// How the eight Color Mixer Hue sliders move colours around the OKLab wheel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MixerHueResponse {
    /// Weighted, potentially crossing bands from v1.5.1 and earlier.
    /// migration: remove in v2.0.0
    Original,
    /// Ordered anchors with 45% travel from v1.6.0.
    /// migration: remove in v2.0.0
    Limited,
    /// Ordered anchors from v1.6.1 that push and pull every neighbouring hue
    /// along on large moves.
    /// migration: remove in v2.0.0
    Wide,
    /// Anchors that move past the colours ahead of them and pull along only
    /// the next one behind.
    #[default]
    Local,
}

pub const HSL_HUE_LIMIT: f32 = 200.0;
pub const HUE_ROTATION_LIMIT_DEGREES: f32 = 180.0;

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ExposureParams {
    pub black_point: f32,
    pub exposure: f32,
    #[serde(default)]
    pub contrast: f32,
    pub sigmoid: SigmoidParams,
    /// Written in every file: one without it was saved before colours were
    /// rendered in attenuated primaries (`migrations/scene_rendering.rs`).
    #[serde(default)]
    pub scene_rendering: SceneRendering,
    /// Written in every file: one without it was saved before the profile's
    /// tone curve rendered (`migrations/profile_tone_curves.rs`).
    #[serde(default)]
    pub profile_tone_curve: ProfileToneCurve,
    #[serde(flatten, with = "crate::migrations::white_balance_offsets")]
    pub white_balance: WhiteBalance,
    /// Warm (+100) to cool (-100) shift of a rendered photo
    /// ([`LoadedRaw::is_display_referred_raster`]), which has no camera white
    /// balance to change. Other photos ignore it. Left out of files while
    /// zero, which stay as they were.
    ///
    /// [`LoadedRaw::is_display_referred_raster`]: super::LoadedRaw::is_display_referred_raster
    #[serde(default, skip_serializing_if = "super::geometry::is_zero")]
    pub raster_temperature: f32,
    #[serde(default)]
    pub hue: f32,
    pub saturation: f32,
    pub vibrance: f32,
    /// Colour or black and white. Left out of files while colour, which stay
    /// as they were.
    #[serde(default, skip_serializing_if = "Treatment::is_color")]
    pub treatment: Treatment,
    /// Brightness of the Tone Curve card, -100 to +100: brightens (positive) or
    /// darkens the midtones of the display-referred image while black and the
    /// display white stay where they are (`apply_display_brightness_amount` in
    /// tonemap.wgsl). Left out of files while zero, which stay as they were.
    #[serde(default, skip_serializing_if = "super::geometry::is_zero")]
    pub brightness: f32,
    /// Applied before [`Self::tone_curve`]. Left out of files while at rest,
    /// which stay as they were.
    #[serde(default, skip_serializing_if = "ParametricCurve::is_default")]
    pub parametric_curve: ParametricCurve,
    pub tone_curve: PointCurve,
    /// How [`Self::tone_curve`] treats colour; the red, green and blue
    /// curves are per channel either way. Written in every file: one without
    /// it was saved before [`ToneResponse::Rgb`] (`migrations/tone_responses.rs`).
    #[serde(default)]
    pub tone_curve_response: ToneResponse,
    pub tone_curve_red: PointCurve,
    pub tone_curve_green: PointCurve,
    pub tone_curve_blue: PointCurve,
    pub chroma_denoise: f32,
    #[serde(default)]
    pub luminance_denoise: f32,
    #[serde(default = "default_denoise_detail")]
    pub denoise_detail: f32,
    #[serde(default)]
    pub denoise_quality: DenoiseQuality,
    #[serde(default)]
    pub ai_denoise_enabled: bool,
    /// Share of the AI-denoised Bayer mosaic mixed with the original one, in
    /// `[0, 1]`. Ignored unless `ai_denoise_enabled`; X-Trans always uses 1.
    #[serde(default = "default_ai_denoise_amount")]
    pub ai_denoise_amount: f32,
    /// Repairs the hot pixels found in the mosaic before it is developed
    /// ([`remove_hot_pixels`]); a Detail card setting. It changes the source
    /// the edit develops rather than how it is developed, so renderers apply
    /// it to the decode (`SourceCorrections`). Left out of files while off,
    /// which stay as they were.
    ///
    /// [`remove_hot_pixels`]: super::remove_hot_pixels
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hot_pixel_removal: bool,
    /// The noise reduction, and a rendered photo's sharpening, still wait for
    /// the photo's own defaults, which depend on its camera and ISO: the
    /// Library edits photos without reading them. They are set when the photo
    /// is next decoded ([`LoadedRaw::settle_detail`]). Left out of files once
    /// they are, which stay as they were.
    ///
    /// [`LoadedRaw::settle_detail`]: super::LoadedRaw::settle_detail
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detail_pending: bool,
    pub demosaic_mode: DemosaicMode,
    pub dual_threshold: f32,
    pub frequency_chroma: f32,
    pub highlight_method: HighlightReconstructionMethod,
    pub highlight_clip: f32,
    pub highlight_reconstruction: f32,
    /// Chromatic aberration removal in `[0, 100]`, owned by the Lens
    /// Corrections card: moves red and blue back onto green by the photo's
    /// measured lateral aberration ([`LoadedRaw::lateral_chromatic_aberration`])
    /// and removes the axial colour fringes that remain.
    ///
    /// [`LoadedRaw::lateral_chromatic_aberration`]: super::LoadedRaw::lateral_chromatic_aberration
    #[serde(default)]
    pub chromatic_aberration: f32,
    /// How the source is read: a scanned film negative is developed as its
    /// positive. Left out of saved positives, whose files stay as they were.
    #[serde(default, skip_serializing_if = "FilmSource::is_positive")]
    pub film: FilmSource,

    pub highlights: f32,
    #[serde(
        default,
        rename = "legacy_highlights",
        with = "crate::migrations::highlights_reach",
        skip_serializing_if = "crate::migrations::highlights_reach::is_protected"
    )]
    pub highlights_response: HighlightsResponse,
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
    /// [`Self::tone_curve_response`].
    #[serde(default)]
    pub blacks_response: ToneResponse,
    pub texture: f32,
    pub clarity: f32,
    pub dehaze: f32,
    #[serde(
        default,
        rename = "legacy_dehaze",
        with = "crate::migrations::added_haze",
        skip_serializing_if = "crate::migrations::added_haze::is_protected"
    )]
    pub added_haze_response: crate::pipeline::AddedHazeResponse,

    /// Capture sharpening of the Detail card. With
    /// [`SharpenMethod::Deconvolution`] (`capture_deconvolution.wgsl`):
    /// Amount 0-150 runs `Amount / 5` Richardson-Lucy iterations, Radius is
    /// the Gaussian blur's sigma in sensor pixels from 0.2 to 1.5, or 0 for
    /// the photo's own ([`LoadedRaw::capture_radius`]), Detail 0-100 lowers
    /// the contrast threshold below which nothing is sharpened (25 keeps the
    /// photo's), and Masking 0-100 limits it to strong edges.
    ///
    /// [`LoadedRaw::capture_radius`]: super::LoadedRaw::capture_radius
    #[serde(default = "default_sharpen_amount")]
    pub sharpen_amount: f32,
    #[serde(default = "default_sharpen_radius")]
    pub sharpen_radius: f32,
    #[serde(default = "default_sharpen_detail")]
    pub sharpen_detail: f32,
    #[serde(default)]
    pub sharpen_masking: f32,
    /// How the four sharpening controls above sharpen.
    #[serde(default)]
    pub sharpen_method: SharpenMethod,

    pub hsl_hue: [f32; 8],
    #[serde(
        default,
        rename = "legacy_hsl_hue",
        with = "crate::migrations::mixer_hue",
        skip_serializing_if = "crate::migrations::mixer_hue::is_local"
    )]
    pub mixer_hue_response: MixerHueResponse,
    pub hsl_saturation: [f32; 8],
    /// The response of negative [`Self::hsl_saturation`] in edits saved
    /// through schema 6, which spares pale colours.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_hsl_saturation: bool,
    pub hsl_luminance: [f32; 8],
    /// The black-and-white mix, -100 to +100 per colour band of the mixer:
    /// how far the grey of each colour is darkened or brightened. Renders only
    /// while the photo is [`Treatment::Monochrome`], and the mixer's Hue,
    /// Saturation and Luminance only while it is not; all belong to the Color
    /// Mixer card. Left out of files while zero, which stay as they were.
    #[serde(default, skip_serializing_if = "bands_are_zero")]
    pub monochrome_mix: [f32; 8],

    #[serde(default)]
    pub point_colors: super::PointColors,
    #[serde(skip)]
    pub point_color_visualize: Option<usize>,

    pub color_grading: ColorGrading,

    /// Hue and saturation of the working primaries. Omitted when neutral.
    #[serde(default, skip_serializing_if = "Calibration::is_neutral")]
    pub calibration: Calibration,

    /// The cards switched off: their settings stay here and render at rest
    /// ([`Self::applied`]). Left out of files while every card is on, as
    /// files without it mean.
    #[serde(default, skip_serializing_if = "CardSwitches::is_empty")]
    pub cards_off: CardSwitches,
}

pub fn sigmoid_contrast_from_percent(contrast: f32) -> f32 {
    let amount = if contrast.is_finite() {
        (contrast / 100.0).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let default = SigmoidParams::default().contrast;
    if amount >= 0.0 {
        default * (DARKTABLE_SIGMOID_CONTRAST_SOFT_MAX / default).powf(amount)
    } else {
        default * (DARKTABLE_SIGMOID_CONTRAST_SOFT_MIN / default).powf(-amount)
    }
}

impl ExposureParams {
    pub fn sanitize_tone_curves(&mut self) {
        self.parametric_curve.sanitize();
        self.tone_curve.sanitize();
        self.tone_curve_red.sanitize();
        self.tone_curve_green.sanitize();
        self.tone_curve_blue.sanitize();
    }

    pub fn scene_referred_default() -> Self {
        Self::default()
    }

    /// The default edit of this edit's source, which canonical renderings
    /// such as mask sources and Camera match's fit develop. A film negative
    /// stays one: it is how the source is read, not an edit of it. The
    /// scene rendering stays, and the profile's tone curve stays applied or
    /// ignored, as the edit has them: they are the rendering the edit builds
    /// on, so a Camera match look fitted on the canonical rendering fits the
    /// edit's.
    pub fn source_reference(&self) -> Self {
        Self {
            film: self.film,
            scene_rendering: self.scene_rendering,
            profile_tone_curve: self.profile_tone_curve,
            ..Self::scene_referred_default()
        }
    }

    /// Moves capture sharpening kept with [`SharpenMethod::Legacy`] to
    /// deconvolution at the photo's own radius. Amount, Detail and Masking
    /// keep their values, which both methods read in the same ranges; the
    /// Radius was in the legacy method's units.
    ///
    /// migration: remove in v2.0.0, with [`SharpenMethod::Legacy`].
    pub fn use_deconvolution(&mut self) {
        if self.sharpen_method == SharpenMethod::Legacy {
            self.sharpen_method = SharpenMethod::Deconvolution;
            self.sharpen_radius = 0.0;
        }
    }
}

impl Default for ExposureParams {
    fn default() -> Self {
        Self {
            black_point: 0.0,
            exposure: 0.0,
            contrast: 0.0,
            sigmoid: SigmoidParams::default(),
            scene_rendering: SceneRendering::default(),
            profile_tone_curve: ProfileToneCurve::Applied,
            white_balance: WhiteBalance::AsShot,
            raster_temperature: 0.0,
            hue: 0.0,
            saturation: 0.0,
            vibrance: 0.0,
            treatment: Treatment::Color,
            brightness: 0.0,
            parametric_curve: ParametricCurve::default(),
            tone_curve: PointCurve::linear(),
            tone_curve_response: ToneResponse::Rgb,
            tone_curve_red: PointCurve::linear(),
            tone_curve_green: PointCurve::linear(),
            tone_curve_blue: PointCurve::linear(),
            chroma_denoise: 0.0,
            luminance_denoise: 0.0,
            denoise_detail: default_denoise_detail(),
            denoise_quality: DenoiseQuality::default(),
            ai_denoise_enabled: false,
            ai_denoise_amount: default_ai_denoise_amount(),
            hot_pixel_removal: false,
            detail_pending: false,
            demosaic_mode: DemosaicMode::Reference,
            dual_threshold: 20.0,
            frequency_chroma: 1.0,
            highlight_method: HighlightReconstructionMethod::InpaintOpposed,
            highlight_clip: 1.0,
            highlight_reconstruction: 1.0,
            chromatic_aberration: 0.0,
            film: FilmSource::Positive,
            highlights: 0.0,
            shadows: 0.0,
            legacy_shadows: false,
            highlights_response: HighlightsResponse::Protected,
            legacy_whites: false,
            whites: 0.0,
            blacks: 0.0,
            blacks_response: ToneResponse::Rgb,
            texture: 0.0,
            clarity: 0.0,
            dehaze: 0.0,
            added_haze_response: crate::pipeline::AddedHazeResponse::Protected,
            sharpen_amount: default_sharpen_amount(),
            sharpen_radius: default_sharpen_radius(),
            sharpen_detail: default_sharpen_detail(),
            sharpen_masking: 0.0,
            sharpen_method: SharpenMethod::Deconvolution,
            hsl_hue: [0.0; 8],
            mixer_hue_response: MixerHueResponse::Local,
            hsl_saturation: [0.0; 8],
            legacy_hsl_saturation: false,
            hsl_luminance: [0.0; 8],
            monochrome_mix: [0.0; 8],
            point_colors: super::PointColors::default(),
            point_color_visualize: None,
            color_grading: ColorGrading::default(),
            calibration: Calibration::default(),
            cards_off: CardSwitches::EMPTY,
        }
    }
}

pub(super) const fn default_denoise_detail() -> f32 {
    50.0
}

const fn default_ai_denoise_amount() -> f32 {
    1.0
}

/// Six Richardson-Lucy iterations ([`ExposureParams::sharpen_amount`]).
const fn default_sharpen_amount() -> f32 {
    30.0
}

/// The photo's own blur radius ([`ExposureParams::sharpen_radius`]).
const fn default_sharpen_radius() -> f32 {
    0.0
}

const fn default_sharpen_detail() -> f32 {
    25.0
}
