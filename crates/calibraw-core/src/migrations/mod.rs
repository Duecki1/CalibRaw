//! Reading sidecars and presets saved in older layouts, and moving app data
//! older versions saved elsewhere.
//!
//! Every conversion from an older layout lives in this folder, so the current
//! model carries no compatibility code. Each one is marked
//! `migration: remove in vX.Y.Z`: from that version on, the files it converts
//! are no longer read, and the migration is deleted together with its tests.
//! `cargo xtask migrations` lists every marker and fails once the workspace
//! version reaches one. AGENTS.md has the policy for choosing the version.
//!
//! Compatibility code that cannot be separated from the code it adapts stays
//! there with the same marker and is listed here:
//! - `LocalMask::effect` and `effect_settings`: masks with one legacy effect,
//!   converted when the mask is opened (`pipeline/masks.rs`).
//! - Presets that carry global effects in the masks category
//!   (`presets.rs`).
//! - White balance stored as offsets (`WhiteBalance::LegacyOffset` and
//!   `older_reader_offsets`, `pipeline/basicadj.rs`), converted when the
//!   photo is opened (`LoadedRaw::resolve_white_balance`,
//!   `pipeline/raw_loader/white_balance.rs`). Their file layout is read and
//!   written by `white_balance_offsets`.
//! - Performance settings versions 1 to 10: the old desktop decoded-RAW
//!   cache default, automatic vignetting correction, Develop navigation
//!   labels, on memory-constrained devices the Preview quality tiers, the
//!   Develop card order before Calibration moved above Lens Corrections, the
//!   export watermark's margin before it became an offset from its anchor
//!   (`SavedWatermark::margin`), the export watermark's kind, an image
//!   before text watermarks existed, and HDD mode turned on before it became
//!   automatic, updated when the settings are loaded (`calibraw-ui`,
//!   `performance_settings.rs`).
//! - The dragged height of the tool sheet that v1.6.0 and v1.6.1 saved on
//!   Android, which starts at its own height again (`calibraw-ui`,
//!   `app/lifecycle/startup.rs`).
//! - Saved AI-denoise results of version 2, whose Bayer samples above the
//!   white level are restored from the RAW when they are loaded
//!   (`calibraw-ai`, `models/denoise/result_cache.rs`).
//! - Saved AI-denoise results of version 3, which do not record the model
//!   that made them, read as results of an unknown model
//!   (`MODEL_UNRECORDED_VERSION`, `calibraw-ai`,
//!   `models/denoise/result_cache.rs`).
//! - The legacy Shadows and mixer Hue responses (global and masked) in
//!   tonemap.wgsl and view_transform.wgsl, selected by the flags set in
//!   mixer_and_shadows for schemas through 5.
//! - The limited ordered mixer Hue response in GPU parameter packing for
//!   active bands saved in schemas 6 and 7, and the wide one saved in schemas
//!   8 to 13, with its interpolation in view_transform.wgsl (`mixer_hue`).
//! - The legacy response of negative mixer Saturation (global and masked) in
//!   view_transform.wgsl, selected by the flags set in mixer_saturation for
//!   schemas through 6.
//! - The legacy response of the Color Grading wheels' Luminance (global and
//!   masked) in view_transform.wgsl, selected by the flags set in
//!   grading_luminance for schemas through 6.
//! - The legacy response of negative Dehaze (global and masked) in haze.wgsl
//!   and its share in scene_adjustments.wgsl (`dehaze_amount_at`), selected
//!   by the flags set in negative_dehaze for schemas through 6.
//! - Added haze in schemas 7 and 8 uses ordered transmission without
//!   highlight protection (`added_haze`). Both older responses are selected
//!   per adjustment in scene_adjustments.wgsl and haze.wgsl.
//! - Broad Whites in tonemap.wgsl for edits and masks saved through schema 9,
//!   selected by the flags set in whites.
//! - Broad Highlights in tonemap.wgsl for active adjustments saved through
//!   schema 11 (`highlights_reach`).
//! - Negative Highlights in tonemap.wgsl for edits and masks saved through
//!   schema 8, selected by the flags set in negative_highlights.
//! - Tone controls that render with the luminance response
//!   (`ToneResponse::Luminance`, `pipeline/basicadj.rs`), set by
//!   `tone_responses`, and the shader branches that render it, chosen by
//!   `legacy_luminance_tone` and an adjustment slot's `metadata[3]`
//!   (`calibraw-gpu`: `tonemap.wgsl`, `scene_adjustments.wgsl`,
//!   `view_transform.wgsl`, `pipeline/gpu/stage_params.rs`,
//!   `pipeline/gpu/mask_params.rs`).
//! - Capture sharpening with the legacy method (`SharpenMethod::Legacy`,
//!   `pipeline/basicadj.rs`), set by `capture_sharpening`, and the scene tone
//!   pass's global capture sharpening that renders it (`calibraw-gpu`:
//!   `scene_adjustments.wgsl`, `pipeline/gpu/stage_params.rs`), the move to
//!   deconvolution of sharpening that presets and paste copy
//!   (`ExposureParams::use_deconvolution`, called by `sidecar/transfer.rs`
//!   and the Detail card in `calibraw-ui`), and the library thumbnail's
//!   check for edits, which compares a sidecar saved without a method with
//!   those versions' defaults (`sidecar/files.rs`,
//!   `load_photo_preview_info`).
//! - Library thumbnails 1.6 cached, kept for photos it rendered as this
//!   version does (`thumbnail_cache::rendered_as_in_1_6`, with the probes
//!   `dng_decodes_as_in_1_6` and `tiff_stored_upright` in
//!   `pipeline/tiff_loader.rs`): developed thumbnails saved with 1.6's salt
//!   (`DevelopedThumbnailStamp::From1_6`, `sidecar.rs`, read by
//!   `sidecar/desktop.rs`, `calibraw-ffi`'s `android/thumbnail_cache.rs` and
//!   `calibraw-ui`'s `platform/ios_library.rs`), and previews of rendered
//!   images: on desktop those stamped with generation 3
//!   (`STAMP_GENERATION_1_6`, `thumbnail_cache.rs`), on Android those stored
//!   as "raw-v4" (`load_cached_library_preview`).
//! - Depth Anything V2 Small, the depth model before Distill-Any-Depth
//!   Small, removed from the model folder on start-up (`calibraw-ui`,
//!   `app/ai/models.rs`), and Distill-Any-Depth Small and MoGe-2, retired when
//!   DA3Metric-Large replaced them.
//! - The model files that v1.5.1 to v1.6.1 downloaded for the subject models,
//!   the SAM 2.1 encoder and Big-LaMa, which the user may keep using until
//!   the app closes instead of downloading the updated ones (`calibraw-ai`,
//!   `registry/previous.rs`; `calibraw-ui`, `AiState::previous_models` and
//!   the consent dialog, `app/ai/consent.rs`).
//! - Depth Range masks that select in disparity
//!   (`DepthRangeScale::Disparity`, `pipeline/masks/mask_geometry.rs`), set by
//!   `depth_range_scale` for masks saved through schema 15, and the selection
//!   map they use (`SceneDepth::selection_map`, `pipeline/scene_depth.rs`).
//! - Legacy XY-encoded `SceneNormals` (`SceneNormalEncoding::LegacyXy`,
//!   `pipeline/masks/primitives.rs`) and its shader/ground/bake compatibility
//!   branches (`calibraw-gpu`: `shaders/scene/bake_common.wgsl`,
//!   `pipeline/gpu/scene/ground.rs`, `pipeline/gpu/scene/mod.rs`), kept so old
//!   edits render as before until the user refreshes their scene depth
//!   (`scene_depth_model`).
//! - The rendering of bright and out-of-gamut colours in edits saved by v1.6.1
//!   and earlier (`SceneRendering::HuePreserving`, `pipeline/sigmoid.rs`), set
//!   by `scene_rendering`, and the shader functions that render it, chosen by
//!   `CameraUniforms::scene_rendering` (`calibraw-gpu`: `color.wgsl`,
//!   `tonemap.wgsl`, `scene_source.wgsl`).
//!
//! The start-up removals run through `remove_retired_app_data`
//! (`calibraw-ui`, `app/lifecycle/startup.rs`). The ONNX Runtime selection
//! move (`onnx_runtime_selection`) runs from `move_onnx_runtime_selection`
//! (`calibraw-ui`, `app/ai/models.rs`) before the app reads it.
//!
//! `older_readers` works the other way: it writes sidecars and presets so
//! that v1.2 and older can still open them.

pub(crate) mod added_haze;
pub(crate) mod capture_sharpening;
mod component_names;
pub(crate) mod depth_range_feather;
pub(crate) mod depth_range_scale;
pub(crate) mod edit_fingerprints;
mod effect_sliders;
pub(crate) mod grading_luminance;
mod highlight_glow;
pub(crate) mod highlights_reach;
pub(crate) mod mixer_and_shadows;
pub(crate) mod mixer_hue;
pub(crate) mod mixer_saturation;
pub(crate) mod negative_dehaze;
pub(crate) mod negative_highlights;
pub(crate) mod older_readers;
pub mod onnx_runtime_selection;
pub(crate) mod point_curve_slots;
mod profile_tone_curves;
mod scene_depth_controls;
mod scene_depth_layout;
pub(crate) mod scene_depth_model;
pub(crate) mod scene_depth_normals;
mod scene_rendering;
mod tone_responses;
pub(crate) mod white_balance_offsets;
pub(crate) mod whites;

pub(crate) use effect_sliders::LegacyEffectSliders;
pub(crate) use scene_depth_layout::LegacySceneDepth;

use crate::sidecar::EditState;
use capture_sharpening::LegacyCaptureSharpening;
use highlight_glow::LegacyHighlightGlows;
use profile_tone_curves::LegacyProfileToneCurve;
use scene_depth_controls::LegacySceneControls;
use scene_rendering::LegacySceneRendering;
use serde::{Deserialize, Deserializer};
use tone_responses::LegacyToneResponses;

/// What older layouts kept in a serialized `edits` object besides what the
/// edit decodes: the Effects-card sliders, Relight's old scene controls, the
/// Self-illuminating switch of Glows, which tone controls were saved without
/// a response, whether capture sharpening was saved with its method, and
/// whether the profile tone curve choice and the scene rendering were saved.
/// Read in the same pass as a document's header.
#[derive(Debug, Default)]
pub(crate) struct LegacyEdits {
    sliders: LegacyEffectSliders,
    scene_controls: LegacySceneControls,
    highlight_glows: LegacyHighlightGlows,
    tone_responses: LegacyToneResponses,
    capture_sharpening: LegacyCaptureSharpening,
    profile_tone_curve: LegacyProfileToneCurve,
    scene_rendering: LegacySceneRendering,
}

impl<'de> Deserialize<'de> for LegacyEdits {
    /// Each reader looks at the same object.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let edits = serde_json::Value::deserialize(deserializer)?;
        let read = |error: serde_json::Error| serde::de::Error::custom(error);
        Ok(Self {
            sliders: LegacyEffectSliders::deserialize(&edits).map_err(read)?,
            scene_controls: LegacySceneControls::deserialize(&edits).map_err(read)?,
            highlight_glows: LegacyHighlightGlows::deserialize(&edits).map_err(read)?,
            tone_responses: LegacyToneResponses::deserialize(&edits).map_err(read)?,
            capture_sharpening: LegacyCaptureSharpening::deserialize(&edits).map_err(read)?,
            profile_tone_curve: LegacyProfileToneCurve::deserialize(&edits).map_err(read)?,
            scene_rendering: LegacySceneRendering::deserialize(&edits).map_err(read)?,
        })
    }
}

impl LegacyEdits {
    /// Drops the Effects-card sliders and keeps the rest.
    pub(crate) fn without_global(self) -> Self {
        Self {
            sliders: self.sliders.without_global(),
            ..self
        }
    }

    /// Whether the profile tone curve choice was saved. Its migration needs
    /// what the document says about the edit as a whole (whether the photo
    /// was edited, which categories a preset carries), so the caller runs it
    /// rather than [`migrate_edits`].
    pub(crate) fn profile_tone_curve(&self) -> LegacyProfileToneCurve {
        self.profile_tone_curve
    }

    /// Whether the scene rendering was saved, for the caller to migrate as
    /// [`Self::profile_tone_curve`].
    pub(crate) fn scene_rendering(&self) -> LegacySceneRendering {
        self.scene_rendering
    }
}

/// Brings edits decoded from a sidecar or preset up to date. `legacy` must be
/// read from the same document, before any mask is removed or reordered.
/// Returns whether the edits changed, so the file can be saved again in the
/// current layout.
pub(crate) fn migrate_edits(
    edits: &mut EditState,
    legacy: LegacyEdits,
    schema_version: u32,
) -> bool {
    // First, while every mask is where the document saved it.
    let mixer_and_shadows = mixer_and_shadows::migrate(edits, schema_version);
    let mixer_hue = mixer_hue::migrate(edits, schema_version);
    let mixer_saturation = mixer_saturation::migrate(edits, schema_version);
    let grading_luminance = grading_luminance::migrate(edits, schema_version);
    let negative_dehaze = negative_dehaze::migrate(edits, schema_version);
    let whites = whites::migrate(edits, schema_version);
    let negative_highlights = negative_highlights::migrate(edits, schema_version);
    let highlights_reach = highlights_reach::migrate(edits, schema_version);
    let added_haze = added_haze::migrate(edits, schema_version);
    let tone_responses = legacy.tone_responses.migrate(edits);
    let capture_sharpening = legacy.capture_sharpening.migrate(edits);
    // Before the sliders, which then find the highlight Glows they would add.
    let highlight_glows = legacy.highlight_glows.migrate(edits);
    let effects = legacy.sliders.migrate(edits);
    let scene_controls = legacy.scene_controls.migrate(edits);
    let names = component_names::migrate(edits);
    mixer_and_shadows
        || mixer_hue
        || mixer_saturation
        || grading_luminance
        || negative_dehaze
        || whites
        || highlights_reach
        || negative_highlights
        || added_haze
        || highlight_glows
        || effects
        || scene_controls
        || names
        || tone_responses
        || capture_sharpening
}
