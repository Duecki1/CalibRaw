//! `GpuParams`: edit parameters packed into the uniform layouts the WGSL stages read.

use super::defocus::{defocus_reaches_map, is_defocus};
use super::graphics_atlas::SlotGraphic;
use super::styled_glow::{
    is_built_on_map, is_shape, is_styled_glow, styled_glow_map_grid, styled_glow_near_top,
    styled_glow_reads_map_levels, styled_glow_reads_near, styled_glow_shapes_of,
    styled_glow_splits_spread, styled_glow_streaks_of, StyledGlowStreaks,
};
use super::*;
use crate::pipeline::camera_look::{CameraBalance, SceneOffsets};
use crate::pipeline::effect_lanes::{
    glow, light_rays, light_shafts, neon, options, pixelate, relight, styled_glow, surface,
};
use crate::pipeline::{
    CaptureDeconvolution, EffectOption, EffectPass, Lane, LensVignetting, SceneNeeds,
    SceneRendering, ToneGuide,
};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(super) struct CameraUniforms {
    pub(super) black_point: f32,
    pub(super) highlight_clip: f32,
    pub(super) chroma_denoise: f32,
    pub(super) highlight_reconstruction: f32,
    pub(super) tone_analysis_scale: f32,
    pub(super) tone_guide_radius: f32,
    pub(super) demosaic_mode: f32,
    pub(super) dual_threshold: f32,
    pub(super) frequency_chroma: f32,
    /// [`ViewTransformMode::shader_value`].
    pub(super) view_transform_mode: u32,
    /// [`scene_rendering_value`].
    pub(super) scene_rendering: u32,
    /// [`SceneOffsets::corner_ev`] of the edit's camera look
    /// (`corner_share_at` in scene_source.wgsl).
    pub(super) corner_exposure_ev: f32,
    /// [`HighlightReconstructionMethod::shader_value`], then the cells across and down the
    /// highlight model the pipeline uploaded (0 without one), then 1 when the source is a
    /// binned view with clipped photosites, whose clipping texture the pipeline uploaded.
    pub(super) highlight_options: [f32; 4],
    pub(super) noise_shot: [f32; 4],
    pub(super) noise_read: [f32; 4],
    pub(super) noise_options: [f32; 4],
    pub(super) wb: [f32; 4],
    pub(super) cam_to_srgb_0: [f32; 4],
    pub(super) cam_to_srgb_1: [f32; 4],
    pub(super) cam_to_srgb_2: [f32; 4],
    pub(super) black_levels: [f32; 4],
    pub(super) white_levels: [f32; 4],
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) tile_origin_x: i32,
    pub(super) tile_origin_y: i32,
    pub(super) full_width: u32,
    pub(super) full_height: u32,
    pub(super) abi_version: u32,
    pub(super) abi_size_bytes: u32,
    pub(super) tone_histogram_bounds: [u32; 4],
    pub(super) profile_hue_sat: [u32; 4],
    pub(super) profile_look: [u32; 4],
    pub(super) profile_tone: [u32; 4],
    pub(super) profile_flags: [u32; 4],
    pub(super) ai_denoise_enabled: u32,
    pub(super) user_exposure_bits: u32,
    /// Weight in `[0, 1]` of the AI-denoised plane (G) of a packed Bayer raw
    /// texture against the original mosaic (R). The pipeline uploads 0 when its
    /// raw texture has no AI plane.
    pub(super) ai_cfa_weight: f32,
    /// Shorter edge in pixels of the whole photo at its native resolution
    /// ([`LoadedRaw::source_extent`]); `full_width` and `full_height` give the
    /// processing resolution. `resolution_scale` in common.wgsl reads both.
    pub(super) source_short_edge: u32,
    /// Chromatic aberration amount in `[0, 1]`, then the gains that white-
    /// balance the scene's red, green and blue (1 unless the scene is a
    /// camera-linear raster's unbalanced camera RGB).
    pub(super) chromatic_aberration: [f32; 4],
    /// The photo's lateral chromatic aberration of red and of blue
    /// ([`crate::pipeline::LateralChromaticAberration::coefficients`]),
    /// scaled by the amount.
    pub(super) lateral_ca_red: [f32; 4],
    pub(super) lateral_ca_blue: [f32; 4],
    /// The film negative `film_positive` in scene_source.wgsl inverts: its
    /// base in the units of the scene texture, then the mode (`FILM_MODE_*`)
    /// as a float.
    pub(super) film_base: [f32; 4],
    /// The exponent of each channel's density, then the print exposure in EV.
    pub(super) film_exponents: [f32; 4],
    /// Gains of the positive's camera RGB, then 0. They apply the white
    /// balance relative to the as-shot one, less any the camera transform
    /// applies.
    pub(super) film_gains: [f32; 4],
    /// Capture sharpening by deconvolution (capture_deconvolution.wgsl): the
    /// blur's sigma in processing pixels, darktable's contrast sensitivity
    /// (0-1), Masking (0-1) and the share of the last iteration kept.
    pub(super) capture_sharpening: [f32; 4],
    /// The normalized sensor level a photosite counts as clipped at for the
    /// deconvolution's mask, then where clipping is read (`CAPTURE_CLIP_*`),
    /// then 0.
    pub(super) capture_clip: [f32; 4],
    /// Local mixed-light white-balance residual grid in `profile_data`:
    /// `[width, height, offset_words, 0]`. Zero width or height disables it.
    pub(super) local_wb_map: [u32; 4],
}

/// `capture_clip[1]`: where capture_deconvolution.wgsl reads clipping.
/// Nowhere: a raster without a clipping record, whose white level is not
/// where light clipped.
pub(super) const CAPTURE_CLIP_NONE: f32 = 0.0;
/// The mosaic's photosites.
pub(super) const CAPTURE_CLIP_MOSAIC: f32 = 1.0;
/// The clipping texture of a binned view or of a reduced camera-linear
/// raster.
pub(super) const CAPTURE_CLIP_TEXTURE: f32 = 2.0;
/// The source pixels of a camera-linear raster that records its clipping per
/// pixel ([`RasterClipping::PerPixel`]).
///
/// [`RasterClipping::PerPixel`]: crate::pipeline::RasterClipping::PerPixel
pub(super) const CAPTURE_CLIP_RASTER: f32 = 3.0;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(super) struct PackedPointColor {
    pub(super) sample_range: [f32; 4],
    pub(super) hue_range: [f32; 4],
    pub(super) saturation_range: [f32; 4],
    pub(super) luminance_range: [f32; 4],
    pub(super) shifts: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<CameraUniforms>() == CAMERA_UNIFORMS_SIZE_BYTES as usize);

/// How `film_positive` in scene_source.wgsl reads the scene: as it is, or as
/// a colour or black-and-white negative (`FILM_MODE_*` there, where colour is
/// any value but the other two).
pub(super) const FILM_MODE_POSITIVE: u32 = 0;
pub(super) const FILM_MODE_COLOR: u32 = 1;
pub(super) const FILM_MODE_MONOCHROME: u32 = 2;

/// Bits of the tone controls that render with [`ToneResponse::Luminance`]:
/// in [`SceneToneUniforms::legacy_luminance_tone`] for the edit's, and in an
/// adjustment slot's `metadata[3]`, above its view flags and below
/// `MASK_EFFECT_ID_SHIFT`, for the mask's (`LEGACY_LUMINANCE_*` in
/// common.wgsl). Contrast has the bit only in a mask: the edit's Contrast
/// shapes the sigmoid, which is per channel.
///
/// migration: remove in v2.0.0, with [`ToneResponse::Luminance`].
///
/// [`ToneResponse::Luminance`]: crate::pipeline::ToneResponse::Luminance
pub(super) const LEGACY_LUMINANCE_TONE_CURVE: u32 = 1 << 3;
pub(super) const LEGACY_LUMINANCE_CONTRAST: u32 = 1 << 4;
pub(super) const LEGACY_LUMINANCE_BLACKS: u32 = 1 << 5;
pub(super) const LEGACY_SHADOWS: u32 = 1 << 6;
pub(super) const LEGACY_MIXER_HUE: u32 = 1 << 7;
/// Negative mixer Saturation saved through schema 6, in the same places
/// (`LEGACY_MIXER_SATURATION` in common.wgsl).
///
/// migration: remove in v2.0.0, with `legacy_hsl_saturation`.
pub(super) const LEGACY_MIXER_SATURATION: u32 = 1 << 8;
/// Color Grading wheel Luminance saved through schema 6, in the same places
/// (`LEGACY_GRADING_LUMINANCE` in common.wgsl).
///
/// migration: remove in v2.0.0, with `ColorGrading::legacy_luminance`.
pub(super) const LEGACY_GRADING_LUMINANCE: u32 = 1 << 9;
/// Negative Dehaze saved through schema 6, in the same places
/// (`LEGACY_DEHAZE` in common.wgsl).
///
/// migration: remove in v2.0.0, with `AddedHazeResponse::Original`.
pub(super) const LEGACY_DEHAZE: u32 = 1 << 10;
/// Ordered mixer Hue saved in schemas 6 and 7, in the same places.
///
/// migration: remove in v2.0.0, with `MixerHueResponse::Limited`.
pub(super) const LIMITED_MIXER_HUE: u32 = 1 << 11;
/// Wide mixer Hue saved in schemas 8 to 13, in the same places: the two bits
/// above together, as a mask slot has no other left.
///
/// migration: remove in v2.0.0, with `MixerHueResponse::Wide`.
pub(super) const WIDE_MIXER_HUE: u32 = LEGACY_MIXER_HUE | LIMITED_MIXER_HUE;
/// Negative Highlights saved through schema 8, in the same places.
///
/// migration: remove in v2.0.0, with `HighlightsResponse::Original`.
pub(super) const LEGACY_HIGHLIGHTS: u32 = 1 << 12;
/// Added haze saved in schemas 7 and 8, in the same places.
/// migration: remove in v2.0.0, with `AddedHazeResponse::Ordered`.
pub(super) const ORDERED_DEHAZE: u32 = 1 << 13;
/// Broad Whites saved through schema 9, in the same places.
/// migration: remove in v2.0.0, with `legacy_whites`.
pub(super) const LEGACY_WHITES: u32 = 1 << 14;

/// migration: remove in v2.0.0, with `HighlightsResponse::Broad`.
pub(super) const BROAD_HIGHLIGHTS: u32 = 1 << 15;

pub(super) fn highlights_flags(response: crate::pipeline::HighlightsResponse) -> u32 {
    use crate::pipeline::HighlightsResponse;
    match response {
        HighlightsResponse::Original => LEGACY_HIGHLIGHTS,
        HighlightsResponse::Broad => BROAD_HIGHLIGHTS,
        HighlightsResponse::Protected => 0,
    }
}

pub(super) fn added_haze_flags(response: crate::pipeline::AddedHazeResponse) -> u32 {
    use crate::pipeline::AddedHazeResponse;
    match response {
        AddedHazeResponse::Original => LEGACY_DEHAZE,
        AddedHazeResponse::Ordered => ORDERED_DEHAZE,
        AddedHazeResponse::Protected => 0,
    }
}

/// The `LEGACY_LUMINANCE_*` bits of the controls set to
/// [`ToneResponse::Luminance`](crate::pipeline::ToneResponse::Luminance).
///
/// migration: remove in v2.0.0, with the bits.
pub(super) fn legacy_luminance_bits(
    tone_curve: crate::pipeline::ToneResponse,
    contrast: crate::pipeline::ToneResponse,
    blacks: crate::pipeline::ToneResponse,
) -> u32 {
    (u32::from(tone_curve.is_luminance()) * LEGACY_LUMINANCE_TONE_CURVE)
        | (u32::from(contrast.is_luminance()) * LEGACY_LUMINANCE_CONTRAST)
        | (u32::from(blacks.is_luminance()) * LEGACY_LUMINANCE_BLACKS)
}

/// How `apply_view_node` maps graded RGB to display-linear RGB
/// (`VIEW_TRANSFORM_*` in common.wgsl).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewTransformMode {
    /// A developed raster at the reference tone curve keeps its rendered values.
    Passthrough,
    /// Scene radiance (RAWs, camera-linear and scene-referred rasters) takes
    /// the sigmoid view transform. `working_from_camera` in scene_source.wgsl
    /// also compresses these sources, and those of the profile tone modes,
    /// into Rec.2020.
    SceneSigmoid,
    /// A developed raster whose tone curve differs from the reference is
    /// retoned relative to it: each value is mapped back through the reference
    /// curve and forward through the edited one. The mapping is the identity
    /// at the reference curve, so tone edits start continuously from the
    /// rendered photo instead of jumping to the scene transform.
    DisplayRetone,
    /// Scene radiance rendered by the camera profile's tone curve
    /// ([`ProfileToneCurve::Applied`]) while the sigmoid is at the reference
    /// curve.
    ProfileTone,
    /// [`Self::ProfileTone`] with a sigmoid that differs from the reference:
    /// the curve's display values are retoned as [`Self::DisplayRetone`]
    /// retones a developed raster, so Contrast and the sigmoid settings work
    /// on the profile's rendering and start continuously from it.
    ProfileToneRetone,
}

impl ViewTransformMode {
    /// The mode of `exposure` rendering `raw` with `profile`, the camera
    /// profile the render applies (`GpuParamContext::color`).
    pub(super) fn select(
        raw: &LoadedRaw,
        profile: &CameraProfile,
        exposure: &ExposureParams,
    ) -> Self {
        let at_reference_curve = same_tone_curve(
            tone_sigmoid_coefficients(exposure),
            reference_sigmoid_coefficients(),
        );
        let scene_radiance = !raw.uses_display_tones(exposure);
        let profile_tone = profile.tone_curve.is_some()
            && exposure.profile_tone_curve == ProfileToneCurve::Applied;
        match (scene_radiance, profile_tone, at_reference_curve) {
            (true, false, _) => Self::SceneSigmoid,
            (true, true, true) => Self::ProfileTone,
            (true, true, false) => Self::ProfileToneRetone,
            (false, _, true) => Self::Passthrough,
            (false, _, false) => Self::DisplayRetone,
        }
    }

    pub(super) const fn shader_value(self) -> u32 {
        match self {
            Self::Passthrough => 0,
            Self::SceneSigmoid => 1,
            Self::DisplayRetone => 2,
            Self::ProfileTone => 3,
            Self::ProfileToneRetone => 4,
        }
    }
}

/// `CameraUniforms::scene_rendering`
/// (`SCENE_RENDERING_HUE_PRESERVING` in common.wgsl).
pub(super) const fn scene_rendering_value(rendering: SceneRendering) -> u32 {
    match rendering {
        SceneRendering::AttenuatedPrimaries => 0,
        SceneRendering::HuePreserving => 1,
    }
}

/// The sigmoid of the edit: its Sigmoid settings with Contrast mapped onto the
/// sigmoid contrast.
pub(super) fn tone_sigmoid_coefficients(exposure: &ExposureParams) -> SigmoidCoefficients {
    sigmoid_coefficients(SigmoidParams {
        contrast: sigmoid_contrast_from_percent(exposure.contrast),
        ..exposure.sigmoid
    })
}

/// The sigmoid a developed raster is taken to be rendered with: the curve of
/// default settings.
pub(super) fn reference_sigmoid_coefficients() -> SigmoidCoefficients {
    sigmoid_coefficients(SigmoidParams::default())
}

/// Whether both coefficient sets describe the same tone curve. Hue
/// preservation and colour processing only change how a curve is applied.
/// Exact comparison is intended: default settings always derive bit-identical
/// coefficients, and any edit must leave passthrough.
fn same_tone_curve(a: SigmoidCoefficients, b: SigmoidCoefficients) -> bool {
    a.white_target == b.white_target
        && a.black_target == b.black_target
        && a.paper_exposure == b.paper_exposure
        && a.film_fog == b.film_fog
        && a.film_power == b.film_power
        && a.paper_power == b.paper_power
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(super) struct SceneToneUniforms {
    pub(super) exposure: f32,
    pub(super) saturation: f32,
    pub(super) vibrance: f32,
    /// The edit's tone controls that render with the luminance response:
    /// [`LEGACY_LUMINANCE_TONE_CURVE`] and [`LEGACY_LUMINANCE_BLACKS`].
    ///
    /// migration: remove in v2.0.0, with the bits.
    pub(super) legacy_luminance_tone: u32,
    pub(super) basic_tone: [f32; 4],
    /// The edit's sigmoid: white target, black target, log2 paper exposure, film fog.
    pub(super) sigmoid_curve: [f32; 4],
    /// Film power, paper power, hue preservation, colour processing.
    pub(super) sigmoid_power: [f32; 4],
    /// [`reference_sigmoid_coefficients`], packed like `sigmoid_curve` and
    /// `sigmoid_power`; [`ViewTransformMode::DisplayRetone`] inverts it.
    pub(super) reference_sigmoid_curve: [f32; 4],
    pub(super) reference_sigmoid_power: [f32; 4],
    /// Global point curves (master, red, green, blue, parametric), each packed by
    /// [`pack_local_point_curve`]: eight point pairs, then `[count, identity, 0, 0]`.
    pub(super) tone_curves: [[[f32; 4]; LOCAL_POINT_CURVE_BLOCKS]; 5],
    pub(super) hsl_hue_0: [f32; 4],
    pub(super) hsl_hue_1: [f32; 4],
    pub(super) hsl_saturation_0: [f32; 4],
    pub(super) hsl_saturation_1: [f32; 4],
    /// The colour mixer's Luminance, or in its place a black-and-white
    /// photo's mix, then the mixer's Hue and Saturation at rest
    /// (`treatment.rs`).
    pub(super) hsl_luminance_0: [f32; 4],
    pub(super) hsl_luminance_1: [f32; 4],
    pub(super) mask_counts: [u32; 4],
    pub(super) grade_shadows: [f32; 4],
    pub(super) grade_midtones: [f32; 4],
    pub(super) grade_highlights: [f32; 4],
    pub(super) grade_global: [f32; 4],
    pub(super) grade_options: [f32; 4],
    pub(super) rec2020_to_xyz: [[f32; 4]; 3],
    pub(super) xyz_to_rec2020: [[f32; 4]; 3],
    pub(super) xyz_to_bradford: [[f32; 4]; 3],
    pub(super) bradford_to_xyz: [[f32; 4]; 3],
    pub(super) point_colors: [PackedPointColor; MAX_POINT_COLORS],
    pub(super) point_color_meta: [u32; 4],
    /// The edit's LUT (`GpuParams::with_look_lut`): amount (0 without a LUT),
    /// lattice points per axis, 0, 0.
    pub(super) look_lut: [f32; 4],
    /// The LUT's domain minimum, then the reciprocal of its extent, per channel.
    pub(super) look_lut_domain_min: [f32; 4],
    pub(super) look_lut_domain_scale: [f32; 4],
    /// [`ExposureParams::raster_temperature`] on a rendered photo, 0 on any
    /// other, then 0, 0, 0.
    pub(super) raster_temperature: [f32; 4],
    /// [`TREATMENT_MONOCHROME`] for a black-and-white edit
    /// ([`Treatment::Monochrome`]), else 0; then 0, 0, 0. Only the view node
    /// reads it.
    ///
    /// [`Treatment::Monochrome`]: calibraw_core::pipeline::Treatment::Monochrome
    pub(super) treatment: [u32; 4],
}

/// `SceneToneUniforms::treatment[0]` of a black-and-white edit; matches
/// `TREATMENT_MONOCHROME` in common.wgsl.
pub(super) const TREATMENT_MONOCHROME: u32 = 1;

const _: () =
    assert!(std::mem::size_of::<SceneToneUniforms>() == SCENE_TONE_UNIFORMS_SIZE_BYTES as usize);

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(super) struct EffectsUniforms {
    // Texture, clarity, dehaze, reserved.
    pub(super) presence: [f32; 4],
    // Sharpening amount, radius, detail, masking.
    pub(super) sharpen: [f32; 4],
    // Radius of the shared Glow diffusion; then for the Glow with styles, 1
    // when its near pyramid and when its full-image map are ready to be read
    // (`effects_for_upload`); reserved.
    pub(super) glow_diffusion: [f32; 4],
    // The frame and calibration of Vignette effects: the output width and height, two reserved,
    // then the rows of the homography from normalized source to output position (0–1 across
    // the output), each with one reserved.
    pub(super) vignette_frame: [f32; 4],
    pub(super) vignette_projection: [[f32; 4]; 3],
    pub(super) vignette_dark_half_fit: [f32; 4],
    pub(super) vignette_dark_full_fit: [f32; 4],
    pub(super) vignette_light_half_fit: [f32; 4],
    pub(super) vignette_light_full_fit: [f32; 4],
    pub(super) capture_scale_sigma: [f32; 4],
    pub(super) capture_thresholds: [f32; 4],
    pub(super) capture_mask_coherence: [f32; 4],
}

const _: () =
    assert!(std::mem::size_of::<EffectsUniforms>() == EFFECTS_UNIFORMS_SIZE_BYTES as usize);
const _: () = assert!(GPU_STAGE_UNIFORM_SIZE_BYTES == 2_640);

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(super) struct MaskData {
    pub(super) metadata: [u32; 4],
    pub(super) adjust_0: [f32; 4],
    pub(super) adjust_1: [f32; 4],
    pub(super) adjust_2: [f32; 4],
    /// Effect slots' lanes 12 to 15; an adjustment's Vibrance, Luminance and
    /// Color noise reduction and Sharpness.
    pub(super) adjust_3: [f32; 4],
    // Per-slot switches of effect slots (`effect_lanes::options` in calibraw-core).
    pub(super) effect_options: [f32; 4],
    pub(super) curves: [[f32; 4]; LOCAL_POINT_CURVE_BLOCKS],
    pub(super) grade_shadows: [f32; 4],
    pub(super) grade_midtones: [f32; 4],
    pub(super) grade_highlights: [f32; 4],
    pub(super) grade_global: [f32; 4],
    pub(super) grade_options: [f32; 4],
    pub(super) curves_red: [[f32; 4]; LOCAL_POINT_CURVE_BLOCKS],
    pub(super) curves_green: [[f32; 4]; LOCAL_POINT_CURVE_BLOCKS],
    pub(super) curves_blue: [[f32; 4]; LOCAL_POINT_CURVE_BLOCKS],
    pub(super) hsl_hue_0: [f32; 4],
    pub(super) hsl_hue_1: [f32; 4],
    pub(super) hsl_saturation_0: [f32; 4],
    pub(super) hsl_saturation_1: [f32; 4],
    /// The colour mixer's Luminance, or in its place a black-and-white
    /// photo's mix, then the mixer's Hue and Saturation at rest
    /// (`treatment.rs`).
    pub(super) hsl_luminance_0: [f32; 4],
    pub(super) hsl_luminance_1: [f32; 4],
    pub(super) point_colors: [PackedPointColor; MAX_POINT_COLORS],
    pub(super) point_color_meta: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<MaskData>() == 1_504);

impl MaskData {
    /// The slot's [`MaskEffect::shader_id`] (`Common::mask_effect_id`).
    pub(super) fn effect_id(&self) -> u32 {
        self.metadata[3] >> MASK_EFFECT_ID_SHIFT
    }

    /// Whether the slot is enabled and changes the image: an adjustment that
    /// is not neutral, or an active effect (`Common::mask_slot_active`).
    pub(super) fn is_active(&self) -> bool {
        self.metadata[0] != 0 && self.metadata[1] != 0
    }

    /// Whether the slot is active and applies `effect`
    /// (`Common::mask_slot_applies`).
    pub(super) fn applies(&self, effect: MaskEffect) -> bool {
        self.is_active() && self.effect_id() == effect.shader_id()
    }

    /// The effect of an active slot.
    pub(super) fn active_effect(&self) -> Option<MaskEffect> {
        self.is_active()
            .then(|| MaskEffect::from_shader_id(self.effect_id()))
            .flatten()
    }

    /// What the slot's active effect reads of the scene bake: its registry
    /// row's needs, none for Light Rays' 2D style, which draws without depth,
    /// or for a Lens Blur that blurs evenly (Focus by depth off).
    pub(super) fn scene_needs(&self) -> Option<SceneNeeds> {
        let effect = self.active_effect()?;
        if effect == MaskEffect::LightShafts && self.option(options::LIGHT_SHAFTS_FLAT) > 0.5 {
            return Some(SceneNeeds::NONE);
        }
        if effect == MaskEffect::Defocus && self.option(options::DEFOCUS_DEPTH) < 0.5 {
            return Some(SceneNeeds::NONE);
        }
        Some(effect.scene_needs())
    }

    /// Whether the slot's active effect renders more coarsely in the Draft
    /// tier: its registry row's [`MaskEffect::has_draft_tier`], except for a
    /// Glow whose style draws no shapes, which renders the same in both, so a
    /// drag of it needs no Final render after it. An adjustment does while it
    /// reduces noise.
    pub(super) fn has_draft_tier(&self) -> bool {
        self.active_effect().is_some_and(|effect| match effect {
            MaskEffect::Adjustment => self.reduces_noise(),
            MaskEffect::StyledGlow => effect.has_draft_tier() && is_shape(self),
            _ => effect.has_draft_tier(),
        })
    }

    /// Whether the slot is an active adjustment that reduces noise
    /// (mask_denoise.wgsl).
    pub(super) fn reduces_noise(&self) -> bool {
        let [_vibrance, luminance, color, _sharpness] = self.adjust_3;
        self.applies(MaskEffect::Adjustment) && luminance.max(color) > 1e-6
    }

    /// Whether the slot is active and its effect runs in `pass`.
    pub(super) fn runs_in(&self, pass: EffectPass) -> bool {
        self.active_effect()
            .is_some_and(|effect| effect.runs_in(pass))
    }

    /// An effect slot's lane: component `n % 4` of `adjust_{n / 4}`
    /// ([`EffectLanes::rows`]).
    pub(super) fn lane(&self, lane: Lane) -> f32 {
        let row = match lane.index() / 4 {
            0 => &self.adjust_0,
            1 => &self.adjust_1,
            2 => &self.adjust_2,
            _ => &self.adjust_3,
        };
        row[lane.index() % 4]
    }

    /// Sets an effect slot's lane, for values the GPU pipeline adds as it
    /// uploads the slot (the graphics atlas's `ATLAS_*`).
    pub(super) fn set_lane(&mut self, lane: Lane, value: f32) {
        let row = match lane.index() / 4 {
            0 => &mut self.adjust_0,
            1 => &mut self.adjust_1,
            2 => &mut self.adjust_2,
            _ => &mut self.adjust_3,
        };
        row[lane.index() % 4] = value;
    }

    /// A percentage lane as a fraction in [0, 1] (`mask_effect_percent`).
    pub(super) fn percent(&self, lane: Lane) -> f32 {
        (self.lane(lane) / 100.0).clamp(0.0, 1.0)
    }

    pub(super) fn option(&self, option: EffectOption) -> f32 {
        self.effect_options[option.index()]
    }
}

/// How carefully the costly effects render: Draft while a control, a light's
/// handle or the view is dragged, so a drag stays quick; Final when the
/// preview is idle, and for every export. Draft builds the light bake and the
/// air light more coarsely (`scene::lights`), gathers Lens Blur one level
/// coarser (`defocus`) and the Glow's shapes one mip coarser (`styled_glow`),
/// and reduces the noise of masks with a smaller kernel (mask_denoise.wgsl).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RenderTier {
    #[default]
    Final,
    Draft,
}

#[derive(Clone, Debug)]
pub struct GpuParams {
    pub(super) camera: CameraUniforms,
    pub(super) scene_tone: SceneToneUniforms,
    pub(super) effects: EffectsUniforms,
    mask_data: Box<[MaskData]>,
    /// What the Text and Image slots of `mask_data` draw, which the pipeline
    /// uploads to its graphics atlas with the parameters.
    graphics: Vec<SlotGraphic>,
    /// The depth result the scene bake is made from (`scene`).
    pub(super) depth_result: Option<SceneDepth>,
    /// How carefully the costly effects render.
    render_tier: RenderTier,
    /// The LUT `scene_tone.look_lut` describes, uploaded with the parameters.
    look_lut: Option<Arc<CubeLut>>,
    /// The camera profile `camera` describes, whose tables the pipeline
    /// uploads with the parameters.
    pub(super) profile_color: Arc<ProfileColor>,
    /// Optional spatial mixed-light white-balance residual grid uploaded into
    /// the tail of `profile_buffer`.
    pub(super) local_white_balance: Option<Arc<calibraw_core::pipeline::LocalWhiteBalanceMap>>,
    /// The highlight model `camera.highlight_options` describes, uploaded with
    /// the parameters.
    pub(super) highlight_model: Option<Arc<HighlightModel>>,
    /// Richardson-Lucy iterations the RAW stage runs for capture sharpening
    /// (`camera.capture_sharpening`), 0 without deconvolution or where its
    /// blur is too narrow at the processing resolution
    /// (`processing_capture_deconvolution`).
    capture_iterations: u32,
    /// The frame Glow shapes' rotations are turned into
    /// (`with_vignette_geometry`); the identity until it is called.
    glow_shape_frame: GlowShapeFrame,
    /// [`LoadedRaw::lens_vignetting`] of the photo rendered.
    lens_vignetting: LensVignetting,
}

/// How the output's geometry turns, and whether it mirrors, the source frame
/// at its centre, which a Glow shape's rotation is turned by so the shape
/// stands as set in the output. Shapes are mirror-symmetric about their up
/// axis, so a mirrored frame only reverses the rotation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct GlowShapeFrame {
    /// The turn nearest the source-to-output map's Jacobian, its mirror
    /// along x taken out first when it has one, in radians, clockwise on
    /// screen (y down in both frames).
    angle: f32,
    mirrored: bool,
}

impl GlowShapeFrame {
    /// The frame of `mapping` from a source of `source` pixels: its
    /// Jacobian in pixels at the source's centre.
    fn of(mapping: &GeometryMapping, [source_width, source_height]: [f32; 2]) -> Self {
        let m = mapping.output_uv_from_source_uv().rows();
        let w = 0.5 * (m[2][0] + m[2][1]) + m[2][2];
        let output_uv = [0, 1].map(|row| (0.5 * (m[row][0] + m[row][1]) + m[row][2]) / w);
        let [output_width, output_height] = mapping.output_size();
        let output = [output_width, output_height];
        let source = [source_width.max(1.0), source_height.max(1.0)];
        let jacobian: [[f32; 2]; 2] = [0, 1].map(|row| {
            [0, 1].map(|column| {
                (m[row][column] - output_uv[row] * m[2][column]) / w * output[row] / source[column]
            })
        });
        let [[a, b], [c, d]] = jacobian;
        if w <= 0.0 || jacobian.iter().flatten().any(|value| !value.is_finite()) {
            return Self::default();
        }
        let mirrored = a * d - b * c < 0.0;
        // With the mirror x → −x taken out: the Jacobian times diag(−1, 1).
        let [a, c] = if mirrored { [-a, -c] } else { [a, c] };
        Self {
            angle: (c - b).atan2(a + d),
            mirrored,
        }
    }

    /// The `DIRECTION` lane that turns a shape by `rotation` in the output.
    fn lane(self, rotation: f32) -> f32 {
        if self.mirrored {
            self.angle - rotation
        } else {
            rotation - self.angle
        }
    }

    /// The rotation in the output a lane in this frame holds.
    fn rotation(self, lane: f32) -> f32 {
        if self.mirrored {
            self.angle - lane
        } else {
            lane + self.angle
        }
    }
}

impl GpuParams {
    /// The camera uniforms for a pipeline whose raw texture does or does not
    /// carry an AI-denoised plane. Without one the AI weight is forced to 0, so
    /// the shader never blends with the zero G channel of an `R16Uint` texture.
    pub(super) fn camera_for_raw_texture(&self, has_ai_cfa: bool) -> CameraUniforms {
        let mut camera = self.camera;
        if !has_ai_cfa {
            camera.ai_cfa_weight = 0.0;
        }
        camera
    }

    /// `camera` for a pipeline that could not upload the highlight model: without its
    /// cell counts the shader rebuilds clipped photosites as neutral.
    pub(super) fn without_highlight_model(mut camera: CameraUniforms) -> CameraUniforms {
        camera.highlight_options[1] = 0.0;
        camera.highlight_options[2] = 0.0;
        camera
    }

    pub(super) fn scene_tone_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(&self.scene_tone)
    }

    pub(super) fn effects_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(&self.effects)
    }

    pub(super) fn mask_data_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.mask_data[..])
    }

    /// The mask slots the shaders read: the first `mask_counts[0]`.
    pub(super) fn mask_slots(&self) -> &[MaskData] {
        let count = (self.scene_tone.mask_counts[0] as usize).min(MAX_RENDER_MASK_SLOTS);
        &self.mask_data[..count]
    }

    /// What the Text and Image slots draw.
    pub(super) fn graphics(&self) -> &[SlotGraphic] {
        &self.graphics
    }

    /// The output frame in pixels (`effect_output_size`), which the graphics
    /// atlas draws its blocks for.
    pub(super) fn output_frame(&self) -> [f32; 2] {
        let [width, height, ..] = self.effects.vignette_frame;
        [width.max(1.0), height.max(1.0)]
    }
}

/// An enabled Glowing Area slot, which emits into the shared Glow diffusion.
/// Mirrors `mask_glow_self_illuminating_active` in `mask_effects/glow.wgsl`.
pub(super) fn is_self_illuminating_glow(mask: &MaskData) -> bool {
    mask.applies(MaskEffect::Glow)
}

/// A Glow slot that lights the scene. Mirrors `mask_glow_lights_scene` in
/// `mask_effects/glow.wgsl`.
fn glow_lights_scene(mask: &MaskData) -> bool {
    is_self_illuminating_glow(mask)
        && mask.percent(glow::AMOUNT) > 1e-6
        && mask.percent(glow::SCENE_LIGHT) > 1e-6
}

/// A Neon slot that lights the scene. Mirrors `neon_lights_scene` in
/// `mask_effects/neon.wgsl`.
fn neon_lights_scene(mask: &MaskData) -> bool {
    mask.applies(MaskEffect::Neon)
        && mask.percent(neon::AMOUNT) > 1e-6
        && mask.percent(neon::SCENE_LIGHT) > 1e-6
}

pub(super) fn split_eight(values: [f32; 8]) -> ([f32; 4], [f32; 4]) {
    (
        [values[0], values[1], values[2], values[3]],
        [values[4], values[5], values[6], values[7]],
    )
}

pub(super) fn pack_point_color(point: PointColor) -> PackedPointColor {
    let point = point.sanitized();
    let range = |r: crate::pipeline::PointColorRange| [r.min, r.inner_min, r.inner_max, r.max];
    PackedPointColor {
        sample_range: [
            point.sample_hsl[0],
            point.sample_hsl[1],
            point.sample_hsl[2],
            point.range,
        ],
        hue_range: range(point.hue_range),
        saturation_range: range(point.saturation_range),
        luminance_range: range(point.luminance_range),
        shifts: [
            point.hue_shift / 200.0,
            point.saturation_shift / 100.0,
            point.luminance_shift / 100.0,
            0.0,
        ],
    }
}

const POINT_CURVE_PAIRS: usize = MAX_POINT_CURVE_POINTS / 2;
const LOCAL_POINT_CURVE_BLOCKS: usize = POINT_CURVE_PAIRS + 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PackedPointCurve {
    pub(super) pairs: [[f32; 4]; POINT_CURVE_PAIRS],
    pub(super) meta: [f32; 4],
}

pub(super) fn pack_point_curve(curve: &PointCurve) -> PackedPointCurve {
    let pairs = std::array::from_fn(|pair| {
        [
            curve.points[pair * 2][0],
            curve.points[pair * 2][1],
            curve.points[pair * 2 + 1][0],
            curve.points[pair * 2 + 1][1],
        ]
    });
    PackedPointCurve {
        pairs,
        meta: [
            curve.len.clamp(2, MAX_POINT_CURVE_POINTS as u32) as f32,
            if curve.is_identity() { 1.0 } else { 0.0 },
            0.0,
            0.0,
        ],
    }
}

pub(super) fn pack_local_point_curve(curve: &PointCurve) -> [[f32; 4]; LOCAL_POINT_CURVE_BLOCKS] {
    let curve = pack_point_curve(curve);
    let mut packed = [[0.0; 4]; LOCAL_POINT_CURVE_BLOCKS];
    packed[..POINT_CURVE_PAIRS].copy_from_slice(&curve.pairs);
    packed[POINT_CURVE_PAIRS] = curve.meta;
    packed
}

pub(super) fn pack_color_grade_wheel(wheel: crate::pipeline::ColorGradeWheel) -> [f32; 4] {
    [
        color_grade_hue_turns(wheel.hue),
        (wheel.saturation / 100.0).clamp(0.0, 1.0),
        (wheel.luminance / 100.0).clamp(-1.0, 1.0),
        0.0,
    ]
}

fn color_grade_hue_turns(hue_degrees: f32) -> f32 {
    let hue = hue_degrees.rem_euclid(360.0) / 60.0;
    let sector = hue.floor() as u32;
    let fraction = hue - sector as f32;
    let value = 0.9;
    let (r, g, b) = match sector % 6 {
        0 => (value, value * fraction, 0.0),
        1 => (value * (1.0 - fraction), value, 0.0),
        2 => (0.0, value, value * fraction),
        3 => (0.0, value * (1.0 - fraction), value),
        4 => (value * fraction, 0.0, value),
        _ => (value, 0.0, value * (1.0 - fraction)),
    };
    let [_, a, b] = linear_srgb_to_oklab([r, g, b].map(srgb_decode));
    b.atan2(a).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU
}

pub(super) fn shader_highlight_method(
    cfa_kind: CfaKind,
    method: HighlightReconstructionMethod,
) -> f32 {
    match (cfa_kind, method) {
        (CfaKind::XTrans, HighlightReconstructionMethod::Lch) => {
            HighlightReconstructionMethod::InpaintOpposed.shader_value()
        }
        // One channel leaves no unclipped colour to rebuild a clipped one from.
        (CfaKind::Monochrome, _) => HighlightReconstructionMethod::Off.shader_value(),
        (_, method) => method.shader_value(),
    }
}

/// The view node's options (`grade_options`), packed alike for the edit and
/// each mask: colour grading's blending and balance as fractions, the hue
/// rotation in degrees and Brightness, -100 to 100.
pub(super) fn pack_view_options(
    grading: crate::pipeline::ColorGrading,
    hue: f32,
    brightness: f32,
) -> [f32; 4] {
    [
        (grading.blending / 100.0).clamp(0.0, 1.0),
        (grading.balance / 100.0).clamp(-1.0, 1.0),
        effect_params::adjustment::HUE.clamp(hue),
        effect_params::adjustment::BRIGHTNESS.clamp(brightness),
    ]
}

/// Per-channel `coefficients` (R, G1, B, G2) with both greens at their mean
/// when the sensor has a second green, for stages that treat the greens as
/// one colour.
pub(super) fn canonicalize_greens(mut coefficients: [f32; 4], green2_present: bool) -> [f32; 4] {
    if green2_present {
        let green = 0.5 * (coefficients[1] + coefficients[3]);
        coefficients[1] = green;
        coefficients[3] = green;
    }
    coefficients
}

#[derive(Clone, Copy)]
pub(super) struct GpuTileInfo {
    pub(super) origin_x: i32,
    pub(super) origin_y: i32,
    pub(super) full_width: u32,
    pub(super) full_height: u32,
}

pub(super) struct GpuParamContext<'a> {
    pub(super) exposure: &'a ExposureParams,
    pub(super) masks: &'a MaskStack,
    pub(super) raw: &'a LoadedRaw,
    /// The camera profile colour rendered: `raw`'s own, or another profile
    /// of the same photo.
    pub(super) color: &'a ProfileColor,
    pub(super) tile: GpuTileInfo,
}

impl GpuParams {
    pub fn new(exposure: &ExposureParams, masks: &MaskStack, raw: &LoadedRaw) -> Self {
        Self::new_for_tile(exposure, masks, raw, 0, 0, raw.width, raw.height)
    }

    pub fn new_for_tile(
        exposure: &ExposureParams,
        masks: &MaskStack,
        raw: &LoadedRaw,
        tile_origin_x: i32,
        tile_origin_y: i32,
        full_width: u32,
        full_height: u32,
    ) -> Self {
        Self::new_for_tile_with_profile_color(
            exposure,
            masks,
            raw,
            &raw.profile_color,
            [tile_origin_x, tile_origin_y],
            [full_width, full_height],
        )
    }

    /// [`Self::new`] rendering `profile_color` instead of `raw`'s own: the
    /// colour another camera profile gives the same photo
    /// (`LoadedRaw::profile_color_for_selection`), to preview it.
    pub fn new_with_profile_color(
        exposure: &ExposureParams,
        masks: &MaskStack,
        raw: &LoadedRaw,
        profile_color: &Arc<ProfileColor>,
    ) -> Self {
        Self::new_for_tile_with_profile_color(
            exposure,
            masks,
            raw,
            profile_color,
            [0, 0],
            [raw.width, raw.height],
        )
    }

    /// [`Self::new_for_tile`] rendering `profile_color` instead of `raw`'s
    /// own ([`Self::new_with_profile_color`]).
    pub fn new_for_tile_with_profile_color(
        exposure: &ExposureParams,
        masks: &MaskStack,
        raw: &LoadedRaw,
        profile_color: &Arc<ProfileColor>,
        [tile_origin_x, tile_origin_y]: [i32; 2],
        [full_width, full_height]: [u32; 2],
    ) -> Self {
        let context = GpuParamContext {
            exposure,
            masks,
            raw,
            color: profile_color,
            tile: GpuTileInfo {
                origin_x: tile_origin_x,
                origin_y: tile_origin_y,
                full_width,
                full_height,
            },
        };
        let (mask_data, graphics) = pack_mask_params(masks, exposure.renders_monochrome());
        let capture = processing_capture_deconvolution(&context);
        let (camera, highlight_model) = pack_camera_params(&context, capture);
        Self {
            camera,
            highlight_model,
            capture_iterations: capture.map_or(0, CaptureDeconvolution::passes),
            glow_shape_frame: GlowShapeFrame::default(),
            scene_tone: pack_scene_tone_params(&context),
            effects: pack_effect_params(&context, &mask_data),
            mask_data,
            graphics,
            depth_result: masks.scene_depth.clone(),
            render_tier: RenderTier::default(),
            look_lut: None,
            profile_color: Arc::clone(profile_color),
            local_white_balance: None,
            lens_vignetting: raw.lens_vignetting(),
        }
    }

    /// Applies a spatial mixed-light white-balance residual grid in
    /// `scene_source.wgsl` before camera characterization.
    pub fn with_local_white_balance(
        mut self,
        map: Option<&Arc<calibraw_core::pipeline::LocalWhiteBalanceMap>>,
    ) -> Self {
        self.local_white_balance = map.cloned();
        self
    }

    /// Applies a camera look's scene offsets where the camera profile's
    /// default exposure applies (`scene_source.wgsl`): the exposure adds to
    /// it, the corner exposure is taken as it is, whatever the edit's lens
    /// correction does, and the balance scales the camera's red and blue. [`SceneOffsets::NONE`] leaves the parameters
    /// unchanged.
    pub fn with_scene_offsets(mut self, offsets: SceneOffsets) -> Self {
        let SceneOffsets {
            exposure_ev,
            corner_ev,
            balance,
        } = offsets;
        if exposure_ev != 0.0 && exposure_ev.is_finite() {
            let default_ev = f32::from_bits(self.camera.profile_flags[2]);
            self.camera.profile_flags[2] = (default_ev + exposure_ev).to_bits();
        }
        if corner_ev.is_finite() {
            self.camera.corner_exposure_ev = corner_ev;
        }
        self.with_camera_balance(balance)
    }

    /// Apply relative gains to demosaiced linear camera RGB, just before
    /// conversion to working RGB. The same columns also carry the user's
    /// sensor gains on LinearRaw rasters. Sensor clipping and noise statistics
    /// continue to use their original white balance.
    fn with_camera_balance(mut self, balance: CameraBalance) -> Self {
        if !balance.is_neutral() {
            let [red, blue] = balance.red_blue_ev().map(f32::exp2);
            for row in [
                &mut self.camera.cam_to_srgb_0,
                &mut self.camera.cam_to_srgb_1,
                &mut self.camera.cam_to_srgb_2,
            ] {
                row[0] *= red;
                row[2] *= blue;
            }
        }
        self
    }

    /// Applies `look`'s LUT at its amount after tone mapping (look_lut.wgsl)
    /// and its scene offsets, a camera look's ([`Self::with_scene_offsets`]).
    /// A lens profile that corrects the photo's vignetting replaces the look's
    /// corner exposure, so the corners are not brightened twice.
    /// `None`, or an amount of 0 without an offset, leaves the image as
    /// without a LUT.
    pub fn with_look_lut(mut self, look: Option<&ResolvedLook>) -> Self {
        if let Some(look) = look {
            let mut offsets = look.scene;
            if self.lens_vignetting == LensVignetting::Profile {
                offsets.corner_ev = 0.0;
            }
            self = self.with_scene_offsets(offsets);
        }
        let look = look.filter(|look| look.amount > 0.0);
        self.look_lut = look.map(|look| Arc::clone(&look.lut));
        let (uniform, domain_min, domain_scale) = match look {
            Some(look) => {
                let lut = &look.lut;
                let [min_r, min_g, min_b] = lut.domain_min();
                let [max_r, max_g, max_b] = lut.domain_max();
                (
                    [look.amount.min(1.0), lut.size() as f32, 0.0, 0.0],
                    [min_r, min_g, min_b, 0.0],
                    [
                        1.0 / (max_r - min_r),
                        1.0 / (max_g - min_g),
                        1.0 / (max_b - min_b),
                        0.0,
                    ],
                )
            }
            None => ([0.0; 4], [0.0; 4], [0.0; 4]),
        };
        self.scene_tone.look_lut = uniform;
        self.scene_tone.look_lut_domain_min = domain_min;
        self.scene_tone.look_lut_domain_scale = domain_scale;
        self
    }

    /// The LUT these parameters apply, if any.
    pub fn look_lut(&self) -> Option<&CubeLut> {
        self.look_lut.as_deref()
    }

    /// The scene and tone uniforms, with the LUT switched off when the
    /// pipeline could not upload it.
    /// The effect uniforms as uploaded: whether the Glow's near pyramid and
    /// full-image map are ready, which the pipeline knows once it has
    /// allocated them (`prepare_styled_glow`).
    pub(super) fn effects_for_upload(
        &self,
        styled_glow_near: bool,
        styled_glow_map: bool,
    ) -> EffectsUniforms {
        let mut effects = self.effects;
        effects.glow_diffusion[1] = f32::from(u8::from(styled_glow_near));
        effects.glow_diffusion[2] = f32::from(u8::from(styled_glow_map));
        effects
    }

    pub(super) fn scene_tone_for_upload(&self, look_lut_uploaded: bool) -> SceneToneUniforms {
        let mut scene_tone = self.scene_tone;
        if !look_lut_uploaded {
            scene_tone.look_lut = [0.0; 4];
        }
        scene_tone
    }

    /// Renders the costly effects at `tier`: Draft while the user drags a
    /// control, a light or the view, Final otherwise (the default, and what
    /// exports use).
    pub fn with_render_tier(mut self, tier: RenderTier) -> Self {
        self.render_tier = tier;
        self
    }

    /// Whether the render depends on its tier (`with_render_tier`): it
    /// builds a light bake, or an active slot's effect has a Draft tier
    /// (`MaskData::has_draft_tier`). A Draft render of these parameters
    /// needs a Final one once the drag ends.
    pub fn uses_render_tier(&self) -> bool {
        self.needs_light_bake() || self.mask_slots().iter().any(MaskData::has_draft_tier)
    }

    /// Places Vignette effects in the output frame of `geometry`: the shaders map each source
    /// position to its output position. Also turns Glow shapes upright in that frame.
    pub fn with_vignette_geometry(mut self, geometry: GeometryTransform) -> Self {
        let mapping =
            GeometryMapping::new(geometry, self.camera.full_width, self.camera.full_height);
        let [output_width, output_height] = mapping.output_size();
        self.effects.vignette_frame = [output_width, output_height, 0.0, 0.0];
        let projection = mapping.output_uv_from_source_uv().rows();
        self.effects.vignette_projection = projection.map(|[x, y, w]| [x, y, w, 0.0]);
        self.orient_glow_shapes(&mapping);
        self
    }

    /// Turns each Glow shape's `DIRECTION` lane, its rotation in the output
    /// as packed, into the source frame for `mapping`, so the shape keeps it
    /// after the photo is turned, flipped or straightened. The output's
    /// rotation stays the user's however often the geometry changes, as the
    /// lane is first turned back from the frame applied before.
    fn orient_glow_shapes(&mut self, mapping: &GeometryMapping) {
        let frame = GlowShapeFrame::of(
            mapping,
            [
                self.camera.full_width as f32,
                self.camera.full_height as f32,
            ],
        );
        let previous = std::mem::replace(&mut self.glow_shape_frame, frame);
        if previous == frame {
            return;
        }
        let count = self.mask_slots().len();
        for mask in &mut self.mask_data[..count] {
            if is_styled_glow(mask) && is_shape(mask) {
                let rotation = previous.rotation(mask.lane(styled_glow::DIRECTION));
                mask.set_lane(styled_glow::DIRECTION, frame.lane(rotation));
            }
        }
    }

    pub fn with_global_tone_histogram_bounds(
        mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Self {
        let x0 = x.min(self.camera.full_width);
        let y0 = y.min(self.camera.full_height);
        self.camera.tone_histogram_bounds = [
            x0,
            y0,
            x.saturating_add(width).min(self.camera.full_width),
            y.saturating_add(height).min(self.camera.full_height),
        ];
        self
    }

    pub fn with_mask_uv_rect(mut self, rect: [f32; 4]) -> Self {
        self.set_mask_uv_rect(rect);
        self.scene_tone.mask_counts[3] = u32::MAX;
        self
    }

    pub fn with_mask_uv_rect_and_extent(
        mut self,
        rect: [f32; 4],
        texture_extent: [u32; 2],
    ) -> Self {
        self.set_mask_uv_rect(rect);
        let width = texture_extent[0].clamp(1, u16::MAX as u32);
        let height = texture_extent[1].clamp(1, u16::MAX as u32);
        self.scene_tone.mask_counts[3] = width | (height << 16);
        self
    }

    fn set_mask_uv_rect(&mut self, rect: [f32; 4]) {
        let pack = |u: f32, v: f32| {
            let u = (u.clamp(0.0, 1.0) * 65_535.0).round() as u32;
            let v = (v.clamp(0.0, 1.0) * 65_535.0).round() as u32;
            u | (v << 16)
        };
        let min_u = rect[0].min(rect[2]);
        let min_v = rect[1].min(rect[3]);
        let max_u = rect[0].max(rect[2]);
        let max_v = rect[1].max(rect[3]);
        self.scene_tone.mask_counts[1] = pack(min_u, min_v);
        self.scene_tone.mask_counts[2] = pack(max_u, max_v);
    }

    /// Whether a render may sample `layer` of the mask atlas: an enabled
    /// slot is masked by it. The shaders test a slot before they read its
    /// mask, so the layers of the other masks need no upload.
    pub fn reads_mask_layer(&self, layer: usize) -> bool {
        self.mask_slots()
            .iter()
            .any(|slot| slot.metadata[0] != 0 && slot.point_color_meta[2] as usize == layer)
    }

    pub(super) fn uses_ai_denoise(&self) -> bool {
        self.camera.ai_denoise_enabled != 0
    }

    /// Richardson-Lucy iterations of capture sharpening, each a blur-divide
    /// and a blur-multiply pass (capture_deconvolution.wgsl); 0 skips its
    /// passes.
    pub(super) fn capture_iterations(&self) -> u32 {
        self.capture_iterations
    }

    /// Chromatic aberration runs between the demosaic finish and colour
    /// denoise whenever its amount is above zero, even for a photo without
    /// lateral aberration: its fringe removal still applies.
    pub(super) fn needs_chromatic_aberration_passes(&self) -> bool {
        self.camera.chromatic_aberration[0] > 0.0
    }

    /// Dual demosaicing with a zero threshold keeps the reference demosaic
    /// (`dual_blend` in dual_demosaic.wgsl), as darktable's does.
    pub(super) fn needs_dual_demosaic_passes(&self) -> bool {
        self.camera.demosaic_mode >= 1.5 && self.camera.dual_threshold > 0.0
    }

    /// How many Texture and Clarity cascade levels the scene effects pass
    /// reads: every level for Clarity, fewer for Texture alone, none without
    /// either. Covers every call of `apply_texture_and_clarity_values`
    /// (creative_effects.wgsl): the global values and adjustment masks.
    pub(super) fn detail_pyramid_levels(&self) -> Option<usize> {
        let [global_texture, global_clarity, ..] = self.effects.presence;
        let local_values = self
            .mask_slots()
            .iter()
            .filter(|mask| mask.applies(MaskEffect::Adjustment))
            .map(|mask| (mask.adjust_2[1], mask.adjust_2[2]));
        let (mut texture, mut clarity) = (global_texture.abs() > 1e-6, global_clarity.abs() > 1e-6);
        for (local_texture, local_clarity) in local_values {
            texture |= local_texture.abs() > 1e-6;
            clarity |= local_clarity.abs() > 1e-6;
        }
        if clarity {
            Some(DETAIL_PYRAMID_LEVELS)
        } else if texture {
            Some(DETAIL_PYRAMID_TEXTURE_LEVELS)
        } else {
            None
        }
    }

    /// Whether anything after the scene tone pass runs. Dehaze is applied
    /// in the scene preparation and needs none of these passes.
    pub(super) fn needs_intermediate_adjustment_passes(&self) -> bool {
        let [global_texture, global_clarity, ..] = self.effects.presence;
        let global_effects = self.scene_tone.saturation.abs() > 1e-6
            || self.scene_tone.vibrance.abs() > 1e-6
            || global_texture.abs() > 1e-6
            || global_clarity.abs() > 1e-6;
        let local_effects = self.mask_slots().iter().any(|local| {
            let Some(effect) = local.active_effect() else {
                return false;
            };
            // Effects after the display transform (Grain, Vignette) or in the
            // scene tone pass (Sharpen) need none of these passes. Their
            // packed controls are not adjustments.
            if effect != MaskEffect::Adjustment {
                return effect.passes().iter().any(|pass| pass.is_intermediate());
            }

            let tone = local.adjust_0[1..].iter().any(|value| value.abs() > 1e-6);
            let white_balance = local.adjust_1[0].abs() > 1e-6
                || local.adjust_1[2].abs() > 1e-6
                || local.adjust_1[3].abs() > 1e-6;
            let curves = local.metadata[2] != 0;
            let [saturation, texture, clarity, _dehaze] = local.adjust_2;
            let [vibrance, ..] = local.adjust_3;
            let presence_or_chroma = [saturation, vibrance, texture, clarity]
                .iter()
                .any(|value| value.abs() > 1e-6);
            tone || white_balance || curves || presence_or_chroma
        });
        global_effects || local_effects
    }

    /// How many noise reduction levels of masks (mask_denoise.wgsl) run before
    /// the scene preparation: none without a mask that reduces noise, and in a
    /// reduced preview only those below the native octaves the levels cover,
    /// past which one would copy its input. Always even, so the last level
    /// lands in the output scratch, which the scene preparation then reads.
    pub(super) fn mask_denoise_levels(&self) -> usize {
        if !self.mask_slots().iter().any(MaskData::reduces_noise) {
            return 0;
        }
        // `processing_per_source_pixel` in common.wgsl.
        let short_edge = self.camera.full_width.min(self.camera.full_height).max(1);
        let native_per_pixel = self.camera.source_short_edge as f32 / short_edge as f32;
        let octaves = MASK_DENOISE_OCTAVES - native_per_pixel.max(1.0).log2();
        let levels = octaves.ceil().clamp(0.0, MASK_DENOISE_LEVELS as f32) as usize;
        levels.next_multiple_of(2)
    }

    /// Whether the mask tone pass (`apply_local_scene_tone_node`) changes the
    /// image: it applies every active adjustment slot, and copies its input
    /// without one.
    pub(super) fn needs_local_tone_pass(&self) -> bool {
        self.mask_slots()
            .iter()
            .any(|mask| mask.applies(MaskEffect::Adjustment))
    }

    /// Whether the scene effects pass (`apply_scene_effects_node`) runs: where
    /// it changes the image, with global Saturation, Vibrance, Texture or
    /// Clarity, an adjustment slot with one of them, or an effect that runs in
    /// it (Neon), which mirrors what its shader skips; and where it copies its
    /// input for Surface, whose cascade measures the first work texture and
    /// which changes the image in the second.
    pub(super) fn needs_scene_effects_pass(&self) -> bool {
        let [global_texture, global_clarity, ..] = self.effects.presence;
        let set = |value: f32| value != 0.0;
        set(self.scene_tone.saturation)
            || set(self.scene_tone.vibrance)
            || set(global_texture)
            || set(global_clarity)
            || self
                .surface_levels()
                .is_some_and(|levels| levels > 0 || self.needs_local_tone_pass())
            || self.mask_slots().iter().any(|mask| {
                if mask.runs_in(EffectPass::SceneEffects) {
                    return true;
                }
                let [saturation, texture, clarity, _dehaze] = mask.adjust_2;
                let [vibrance, ..] = mask.adjust_3;
                // `apply_local_scene_effect_nodes` skips a slot at or below 1e-7.
                mask.applies(MaskEffect::Adjustment)
                    && [saturation, vibrance, texture, clarity]
                        .iter()
                        .any(|value| value.abs() > 1e-7)
            })
    }

    /// How many levels of Surface's cascade (surface.wgsl) run, `None` without
    /// the effect: none for Glow alone, and in a reduced preview only those up
    /// to the widest base. Otherwise odd, so the last level lands in the output
    /// scratch, which `apply_surface_node` then reads.
    pub(super) fn surface_levels(&self) -> Option<usize> {
        let mut slots = self
            .mask_slots()
            .iter()
            .filter(|mask| mask.runs_in(EffectPass::Surface))
            .peekable();
        slots.peek()?;
        if !slots.any(|mask| {
            [surface::SHINE, surface::PORES, surface::BLOTCHES]
                .iter()
                .any(|&lane| mask.lane(lane) != 0.0)
        }) {
            return Some(0);
        }
        // `resolution_scale` in common.wgsl.
        let short_edge = self.camera.full_width.min(self.camera.full_height).max(1) as f32;
        let source_edge = match self.camera.source_short_edge {
            0 => short_edge,
            edge => edge as f32,
        };
        let scale = (source_edge / 1080.0).clamp(0.55, MAX_RESOLUTION_SCALE as f32) * short_edge
            / source_edge;
        let sigma = SURFACE_WIDEST_SIGMA * scale;
        // The level count whose variance (`detail_level_variance`) is sigma²,
        // with a margin for the shader's rounding.
        let levels = 0.5 * (3.0 * sigma * sigma + 1.0).log2() + 1e-3;
        Some((levels.ceil() as usize | 1).min(DETAIL_PYRAMID_LEVELS))
    }

    /// Whether the creative pass (`apply_creative_effects`) changes the image:
    /// a slot effect that runs in it, Glow or Light Rays, or light that Glow and
    /// Neon cast on the scene. Without any it copies its input unchanged, and the
    /// output stage skips it: it is the largest program of the chain, and on
    /// some mobile GPUs (Adreno) even that copy costs as much as all other
    /// passes together.
    pub(super) fn needs_creative_pass(&self) -> bool {
        self.needs_scene_emission()
            || self.mask_slots().iter().any(|mask| {
                mask.runs_in(EffectPass::Creative) || mask.runs_in(EffectPass::CreativeLight)
            })
    }

    pub(super) fn needs_glow_passes(&self) -> bool {
        self.mask_slots().iter().any(is_self_illuminating_glow)
    }

    /// The Glow-with-styles slots, each a layer of its pyramids
    /// (`styled_glow`).
    pub(super) fn styled_glow_slots(&self) -> usize {
        self.mask_slots()
            .iter()
            .filter(|mask| is_styled_glow(mask))
            .count()
    }

    /// The Lens Blur slots, each a group of layers of its textures
    /// (`defocus`).
    pub(super) fn defocus_slots(&self) -> usize {
        self.mask_slots()
            .iter()
            .filter(|mask| is_defocus(mask))
            .count()
    }

    /// Whether a Lens Blur reaches the bins of its full-image map, which an
    /// export then builds in a prepass and a view of part of the image shares
    /// with the full frame.
    pub fn needs_defocus_map(&self) -> bool {
        let (width, height) = (
            self.camera.full_width.max(1),
            self.camera.full_height.max(1),
        );
        let aspect = width.max(height) as f32 / width.min(height) as f32;
        self.mask_slots()
            .iter()
            .filter(|mask| is_defocus(mask))
            .any(|mask| defocus_reaches_map(mask, aspect))
    }

    /// Whether a Glow reads the full-image map, which an export then builds
    /// in a prepass: its streaks, shapes and Split always, its spread when it reaches past the
    /// near pyramid at this pipeline's resolution. The near pyramid's reach is
    /// a share of the image that shrinks as the resolution grows. Dispersion
    /// widens red's profile by DISPERSION · log2(630 / 532) octaves
    /// (styled_glow.wgsl), less than a quarter octave per unit.
    pub(super) fn needs_styled_glow_map(&self) -> bool {
        let short_edge = self.camera.full_width.min(self.camera.full_height);
        let near_top = styled_glow_near_top(short_edge);
        self.mask_slots()
            .iter()
            .filter(|mask| is_styled_glow(mask))
            .any(|mask| {
                is_built_on_map(mask)
                    || mask.lane(styled_glow::REACH) + 0.25 * mask.lane(styled_glow::DISPERSION)
                        > near_top
            })
    }

    /// Whether a Glow slot reads the near pyramid, given whether the map is
    /// ready.
    pub(super) fn styled_glow_reads_near(&self, map_ready: bool) -> bool {
        styled_glow_reads_near(self.mask_slots(), map_ready)
    }

    /// Whether a Bloom, Diffusion or Halation slot splits, so the map's
    /// passes build its split spread.
    pub(super) fn styled_glow_splits_spread(&self) -> bool {
        styled_glow_splits_spread(self.mask_slots())
    }

    /// Whether a Glow slot reads the map's levels after the first.
    pub(super) fn styled_glow_reads_map_levels(&self) -> bool {
        styled_glow_reads_map_levels(self.mask_slots())
    }

    /// Whether a Glow slot draws shapes, which the map's passes build.
    pub(super) fn styled_glow_shapes(&self) -> bool {
        styled_glow_shapes_of(self.mask_slots())
    }

    /// The streak passes the Glow slots need: as many lines as the Star with
    /// the most Points, both ways for any Streak or Star, as far as the
    /// longest streaks reach.
    pub(super) fn styled_glow_streaks(&self) -> StyledGlowStreaks {
        let [width, height] =
            styled_glow_map_grid([self.camera.full_width, self.camera.full_height]);
        styled_glow_streaks_of(self.mask_slots(), width.min(height))
    }

    /// Whether this pipeline renders the whole image rather than a crop or an
    /// export tile.
    pub(super) fn renders_whole_image(&self) -> bool {
        let camera = &self.camera;
        camera.tile_origin_x == 0
            && camera.tile_origin_y == 0
            && camera.width == camera.full_width
            && camera.height == camera.full_height
    }

    /// Whether an active Pixelate effect reads the block cache. Mirrors
    /// `pixelate_is_active` in `pixelate.wgsl`; block sizes too small to be
    /// cached still run the pass, which then writes nothing.
    pub(super) fn needs_pixelate_block_pass(&self) -> bool {
        self.mask_slots().iter().any(|mask| {
            mask.applies(MaskEffect::Pixelate)
                && mask.percent(pixelate::AMOUNT) > 1e-6
                && mask.lane(pixelate::BLOCK_SIZE) > 1.0
        })
    }

    /// Whether an effect samples the image-light map (Image lights on Fog or
    /// Smoke), so the export tone prepass must build it.
    pub(super) fn needs_image_lights(&self) -> bool {
        self.mask_slots().iter().any(medium_uses_image_lights)
    }

    /// A Lens Blur or Glow map runs the RAW scene over every tile again
    /// between tone analysis and final output.
    pub(crate) fn has_export_map_prepass(&self) -> bool {
        self.needs_defocus_map() || self.needs_styled_glow_map()
    }

    /// Whether a tiled export builds Lens Blur's and the Glow's full-image
    /// maps, as `begin_export_defocus` and `begin_export_styled_glow` decide.
    pub(crate) fn export_map_prepasses(&self) -> (bool, bool) {
        (self.needs_defocus_map(), self.needs_styled_glow_map())
    }

    /// Whether a tiled export needs the whole-photo tone prepass. The view
    /// transform handles Blacks and global Contrast without it. Highlights,
    /// Shadows and Whites use the guide and histogram; mask Contrast also
    /// reads the median. Keep all creative effects on the full path since
    /// they can consume global maps, scene lighting or ambient percentiles.
    pub(crate) fn needs_export_tone_prepass(&self) -> bool {
        self.scene_tone.basic_tone[..3].iter().any(|&v| v != 0.0)
            || self.needs_haze()
            || self.mask_slots().iter().any(|slot| {
                slot.is_active()
                    && (!slot.applies(MaskEffect::Adjustment)
                        || slot.adjust_0[1..].iter().any(|&v| v != 0.0)
                        || slot.adjust_1[0] != 0.0)
            })
    }

    /// Whether a tiled export of these parameters runs the tone guide: its
    /// tone prepass and final tiles do when [`Self::needs_export_tone_prepass`],
    /// and a Lens Blur or Glow map prepass always does. The export's halo
    /// reserves the guide's support only then.
    pub(crate) fn export_tone_guide(&self) -> ToneGuide {
        if self.needs_export_tone_prepass() || self.has_export_map_prepass() {
            ToneGuide::Runs
        } else {
            ToneGuide::Skipped
        }
    }

    /// Whether global or mask Dehaze applies (`dehaze_amount_at` in
    /// scene_adjustments.wgsl), so the haze map must be built.
    pub(super) fn needs_haze(&self) -> bool {
        self.effects.presence[2].abs() > 1e-6
            || self
                .mask_slots()
                .iter()
                .any(|mask| mask.applies(MaskEffect::Adjustment) && mask.adjust_2[3].abs() > 1e-7)
    }

    /// Whether an active effect reads the scene bake
    /// ([`MaskData::scene_needs`]), which needs a depth result.
    pub(super) fn needs_scene_bake(&self) -> bool {
        self.depth_result.is_some()
            && (self.needs_scene_emission()
                || self
                    .mask_slots()
                    .iter()
                    .filter_map(MaskData::scene_needs)
                    .any(|needs| needs.geometry))
    }

    /// Whether an active effect reads the light bake and a light casts
    /// shadows into it.
    pub(super) fn needs_light_bake(&self) -> bool {
        self.needs_scene_bake()
            && self
                .mask_slots()
                .iter()
                .filter_map(MaskData::scene_needs)
                .any(|needs| needs.light_bake)
            && self
                .mask_slots()
                .iter()
                .any(|mask| scene_bake_light_channel(mask).is_some())
    }

    /// Whether an active effect reads the air light (L3), which needs the
    /// light bake.
    pub(super) fn needs_air_light(&self) -> bool {
        self.needs_light_bake()
            && self
                .mask_slots()
                .iter()
                .filter_map(MaskData::scene_needs)
                .any(|needs| needs.air_light)
    }

    /// The tier of the costly effects.
    pub(super) fn render_tier(&self) -> RenderTier {
        self.render_tier
    }

    /// The lights of the light bake in their channels
    /// (`assign_scene_bake_lights`), and the tier to build them in.
    pub(super) fn scene_light_set(&self) -> SceneLightSet {
        let mut lights = [None; SCENE_SHADOW_LIGHTS];
        for mask in self.mask_slots() {
            let Some(channel) = scene_bake_light_channel(mask) else {
                continue;
            };
            lights[channel] = Some(if mask.applies(MaskEffect::LightRays) {
                // A point light at the farthest surface (control depth 100).
                SceneShadowLight {
                    kind: SceneLightKind::LightRays,
                    source: [
                        mask.lane(light_rays::SOURCE_X),
                        mask.lane(light_rays::SOURCE_Y),
                    ],
                    light_depth: 100.0,
                    relief_scale: 1.0,
                    size: 0.0,
                    reach: mask.lane(light_rays::LENGTH),
                    penetration: 0.0,
                }
            } else if mask.applies(MaskEffect::LightShafts) {
                // A point light at the farthest surface (control depth 100).
                SceneShadowLight {
                    kind: SceneLightKind::LightShafts,
                    source: [
                        mask.lane(light_shafts::SOURCE_X),
                        mask.lane(light_shafts::SOURCE_Y),
                    ],
                    light_depth: 100.0,
                    relief_scale: 1.0,
                    size: 0.0,
                    reach: mask.lane(light_shafts::LENGTH),
                    penetration: mask.percent(light_shafts::PENETRATION),
                }
            } else {
                SceneShadowLight {
                    kind: SceneLightKind::Relight,
                    source: [mask.lane(relight::SOURCE_X), mask.lane(relight::SOURCE_Y)],
                    light_depth: mask.lane(relight::LIGHT_DEPTH),
                    relief_scale: mask.lane(relight::RELIEF_SCALE) / 100.0,
                    size: mask.percent(relight::SIZE),
                    reach: mask.lane(relight::REACH),
                    penetration: 0.0,
                }
            });
        }
        SceneLightSet {
            lights,
            quality: self.render_tier,
        }
    }

    /// Whether an effect lights the scene by emission (scene_emission.wgsl),
    /// so the output stage builds its light. Mirrors `scene_emission_present`.
    pub(super) fn needs_scene_emission(&self) -> bool {
        self.mask_slots()
            .iter()
            .any(|mask| glow_lights_scene(mask) || neon_lights_scene(mask))
    }

    /// Whether a Neon slot lights the scene, which reads the contour grid.
    fn needs_contours(&self) -> bool {
        self.mask_slots().iter().any(neon_lights_scene)
    }

    /// Whether a Surface slot changes the broad light.
    fn needs_broad_light(&self) -> bool {
        self.mask_slots()
            .iter()
            .any(|mask| mask.applies(MaskEffect::Surface) && mask.lane(surface::GLOW) != 0.0)
    }

    /// Whether an effect reads `map`, which the tone stage, or the export tone
    /// prepass, must then build.
    pub(super) fn needs_full_image_map(&self, map: FullImageMap) -> bool {
        match map {
            FullImageMap::ImageLights => self.needs_image_lights(),
            FullImageMap::Haze => self.needs_haze(),
            FullImageMap::Contours => self.needs_contours(),
            FullImageMap::BroadLight => self.needs_broad_light(),
        }
    }

    pub(super) fn needs_blur_passes(&self) -> bool {
        self.mask_slots()
            .iter()
            .any(|mask| mask.runs_in(EffectPass::Blur))
    }

    pub(super) fn needs_progressive_blur_passes(&self) -> bool {
        self.mask_slots()
            .iter()
            .any(|mask| mask.applies(MaskEffect::Blur))
    }
}
