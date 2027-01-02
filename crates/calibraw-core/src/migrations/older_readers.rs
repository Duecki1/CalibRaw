//! Writing sidecars and presets that v1.3 and older can still open.
//!
//! migration: remove in v2.0.0
//!
//! Devices share sidecars and may run different versions, so a file saved
//! here stays readable by those versions where it can:
//! - Up to v1.3, readers require the `ca_red` and `ca_blue` fields of the
//!   retired demosaic chromatic-aberration shift. No release could set them,
//!   so they are written as 0 and ignored when read.
//! - Up to v1.3, readers require a `feather` in colour-range masks, which
//!   now soften their edge as part of Tolerance. It is written as those
//!   versions' default and ignored when read.
//! - Up to v1.2, readers require the Effects-card slider fields that edits no
//!   longer hold. They are written at rest, so those readers decode the edit
//!   and show the effects that replaced the sliders as effect components,
//!   while [`super::LegacyEffectSliders`] reads them back as nothing to
//!   migrate.
//! - Those readers cannot decode a Relight effect or a custom crop aspect
//!   ratio and would drop a manual lens correction or chromatic aberration
//!   removal. Edits with any of them are written with schema 2, which they
//!   report as newer instead of as corrupt, so they never replace the file
//!   with an unedited one. Every other edit is written with schema 1, whose
//!   layout schema 2 shares.
//! - Up to v1.3, readers would drop a LUT, a perspective correction or an
//!   aspect stretch and cannot decode a Select People mask. Edits with any of them are written
//!   with schema 3, which shares the same layout and which those readers
//!   report as newer.
//! - Up to v1.4, readers reject the scene normals' assets as unreferenced.
//!   They read only the first of Relight's lights or Light Rays' sources,
//!   which are stored where those effects kept their one light. Edits with
//!   any of these are written with schema 4, which shares the same layout and
//!   which those readers report as newer.
//! - Readers of schema 4, development builds after v1.4, read scene depth as
//!   one 8-bit map. Edits holding scene depth are written with schema 5, its
//!   layout as `SceneDepth`, which those readers report as newer.
//! - Every reader before schema 5 reads Relight's `relief` and `depth` and
//!   Fog's `start`, which edits now hold as `relief_scale`, `light_depth` and
//!   `start_depth` (`scene_depth_controls`): they would show a Relight or Fog
//!   at its defaults and save it so. Edits with a Relight or a Fog are
//!   written with schema 5 too, and presets with their schema 5.
//! - Every reader before schema 5 ignores the card switches and would show
//!   and save a card that is off as on. Edits with a card off are written
//!   with schema 5 too; presets never hold switch states.
//! - Readers before the Glow with styles cannot decode it or the legacy
//!   highlight Glow it replaced (`highlight_glow`). Edits with either are
//!   written with schema 5 too. A Glowing Area is written as the
//!   Glow those readers know, without Self-illuminating, which they read as on.
//! - Readers of schema 13 (v1.6.1) cannot decode the Glow's Shape style
//!   and would apply a lens profile in place of a built-in lens correction.
//!   They ignore a mask's Vibrance and Detail card and would save the edit
//!   without them. Edits with any of these are written with schema 14.
//! - Every reader up to v1.6.1 ignores what the library leaves to a photo's
//!   first open (`LensSource::Automatic`, `ExposureParams::detail_pending`):
//!   it applies the matched lens profile and keeps the detail settings as
//!   stored. No edit is lost, so these keep the schema they had.
//! - Every reader up to v1.6.1 ignores that a camera profile is the one new
//!   photos start with (`EditState::camera_profile_unchecked`): it says so when
//!   the profile does not fit the photo's camera, and takes the automatic one
//!   all the same.
//! - Every reader up to v1.6.1 ignores the scene rendering
//!   (`scene_rendering`) and renders bright colours, and the Fujifilm DR200
//!   and DR400 modes' exposure, as it always has. No edit is lost either.
//! - Readers of schema 15, development builds after v1.6.1, read a Depth Range
//!   mask's positions as disparity (`depth_range_scale`). Edits with a mask
//!   that selects by distance are written with schema 16.
//! - Every reader before schema 17 would drop a sidecar's snapshots with its
//!   next save. A sidecar with snapshots is written with at least schema 17,
//!   whatever its edits need.
//! - Every reader before schema 18 ignores the image a Camera match is fitted
//!   to (`camera_match_image`): it would drop the image with its next save and
//!   fit the look to the embedded preview. Edits with one are written with
//!   schema 18.
//! - Readers of schema 18, development builds after v1.6.1, would drop the
//!   parametric curve, the width of Text's blocks, the crop of Image's images
//!   and the blend mode of both. Edits with one are written with schema 19.
//! - Readers before schema 20 cannot decode the Surface effect. Edits with
//!   one are written with schema 20.
//! - Readers before schema 21 would drop a spatial mixed-light white-balance
//!   map (`local_white_balance`). Edits with one are written with schema 21.
//! - Readers before schema 22 would drop the exposure a Camera match look gives
//!   the corners (`SceneOffsets::corner_ev`). Edits with one are written with
//!   schema 22.

use super::effect_sliders::GlobalSliders;
use crate::pipeline::camera_look::CameraLook;
use crate::pipeline::graphics::BlendMode;
use crate::pipeline::{
    CropAspectRatio, ExposureParams, GlowStyle, MaskEffect, MaskRgbImage, MixerHueResponse,
};
use crate::sidecar::{EditState, LensSource};
use serde::{Serialize, Serializer};

/// The sidecar and preset schema that v1.2 and older read.
pub(crate) const V1_SCHEMA_VERSION: u32 = 1;
/// The newest sidecar and preset schema that v1.3 reads.
pub(crate) const V2_SCHEMA_VERSION: u32 = 2;
/// The newest sidecar and preset schema that v1.4 reads.
pub(crate) const V3_SCHEMA_VERSION: u32 = 3;
/// The newest sidecar and preset schema that keeps scene depth as an 8-bit
/// map, read by development builds after v1.4.
pub(crate) const V4_SCHEMA_VERSION: u32 = 4;
/// Last schema with the original Shadows and colour mixer Hue responses.
pub(crate) const V5_SCHEMA_VERSION: u32 = 5;
/// Last schema with the original responses of negative colour mixer
/// Saturation, of the Color Grading wheels' Luminance and of negative
/// Dehaze, read by v1.6.
pub(crate) const V6_SCHEMA_VERSION: u32 = 6;
/// Last schema with limited travel for new Color Mixer Hue edits.
pub(crate) const V7_SCHEMA_VERSION: u32 = 7;
/// Last schema with guide-based negative Highlights.
pub(crate) const V8_SCHEMA_VERSION: u32 = 8;
/// Last schema with broad Whites.
pub(crate) const V9_SCHEMA_VERSION: u32 = 9;
/// Last schema without the Text and Image effects.
pub(crate) const V10_SCHEMA_VERSION: u32 = 10;
/// Last schema with broad Highlights.
pub(crate) const V11_SCHEMA_VERSION: u32 = 11;
/// Last schema without fitted Camera Match white-balance gains.
pub(crate) const V12_SCHEMA_VERSION: u32 = 12;
/// Last schema without the Glow's Shape style and a mask's Vibrance and Detail
/// card, and whose Color Mixer Hue pushes the colours ahead of a move, read by
/// v1.6.1.
pub(crate) const V13_SCHEMA_VERSION: u32 = 13;
/// Last schema whose scene depth used the retired depth/normal models and
/// legacy XY-encoded normals without a `normals_encoding` tag.
pub(crate) const V14_SCHEMA_VERSION: u32 = 14;
/// Last schema whose Depth Range masks all select in disparity.
pub(crate) const V15_SCHEMA_VERSION: u32 = 15;
/// Last schema without snapshots.
pub(crate) const V16_SCHEMA_VERSION: u32 = 16;
/// Last schema whose Camera match looks are all fitted to the embedded
/// preview, and the oldest with snapshots.
pub(crate) const V17_SCHEMA_VERSION: u32 = 17;
/// Last schema without the parametric curve and without Text's width,
/// Image's crop and their blend modes.
pub(crate) const V18_SCHEMA_VERSION: u32 = 18;
/// Last schema without the Surface effect, and the oldest with the parametric
/// curve, Text's width, Image's crop and their blend modes.
pub(crate) const V19_SCHEMA_VERSION: u32 = 19;
/// Last schema without a spatial mixed-light white-balance map, and the oldest
/// with the Surface effect.
pub(crate) const V20_SCHEMA_VERSION: u32 = 20;
/// Last schema whose Camera match looks leave the corners as they are, and the
/// oldest with a spatial mixed-light white-balance map (`local_white_balance`).
pub(crate) const V21_SCHEMA_VERSION: u32 = 21;
/// The newest schema an edit needs: the first with Camera match looks that
/// brighten the corners.
pub(crate) const V22_SCHEMA_VERSION: u32 = 22;

/// Serializes `exposure` with the chromatic-aberration shift and the
/// Effects-card sliders at rest.
pub(crate) fn serialize_exposure<S: Serializer>(
    exposure: &ExposureParams,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct WithRestingFields<'a> {
        #[serde(flatten)]
        exposure: &'a ExposureParams,
        ca_red: f32,
        ca_blue: f32,
        #[serde(flatten)]
        sliders: GlobalSliders,
    }
    WithRestingFields {
        exposure,
        ca_red: 0.0,
        ca_blue: 0.0,
        sliders: GlobalSliders::default(),
    }
    .serialize(serializer)
}

/// Colour-range feather written for readers up to v1.3: their default.
const RESTING_COLOR_FEATHER: f32 = 0.12;

/// Serializes the fields of a colour-range mask with the retired `feather`
/// at rest. The mask source is never stored.
pub(crate) fn serialize_color_range<S: Serializer>(
    _source: &Option<MaskRgbImage>,
    sample: &[f32; 3],
    tolerance: &f32,
    grow: &f32,
    sampled: &bool,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct ColorRange<'a> {
        sample: &'a [f32; 3],
        tolerance: f32,
        grow: f32,
        feather: f32,
        sampled: bool,
    }
    ColorRange {
        sample,
        tolerance: *tolerance,
        grow: *grow,
        feather: RESTING_COLOR_FEATHER,
        sampled: *sampled,
    }
    .serialize(serializer)
}

/// The schema to write `edits` with: [`V1_SCHEMA_VERSION`] when readers up to
/// v1.2 can decode them, [`V2_SCHEMA_VERSION`] when readers up to v1.3 can,
/// [`V3_SCHEMA_VERSION`] when readers up to v1.4 can, [`V4_SCHEMA_VERSION`]
/// when readers of the 8-bit depth map can, and schema 5 for scene
/// depth, for Relight's and Fog's scene controls, for cards switched off and
/// for the effects no earlier reader knows: the Glow with styles, the legacy
/// highlight Glow, Light Shafts, Lens Blur (`Defocus`) and Color Fringe. Versioned Shadows and Hue require schema 6,
/// negative mixer Saturation, grading Luminance and negative Dehaze can
/// require schema 7. Wide Color Mixer Hue needs schema 8 and ordered
/// negative Highlights or protected added haze needs schema 9. Narrow Whites
/// needs schema 10, and the Text and Image effects, which no earlier reader
/// decodes, need schema 11. Protected Highlights requires schema 12 and
/// fitted Camera Match gains schema 13. Local Color Mixer Hue, the Glow's
/// Shape style and a built-in lens correction, which no earlier reader
/// decodes, and a mask's Vibrance and Detail card, which earlier readers drop,
/// need schema 14, scene depth from the current model schema 15, Depth Range
/// masks that select by distance schema 16, an image Camera match is fitted to
/// schema 18, the parametric curve, Text's width, Image's crop and their blend
/// modes schema 19, the Surface effect schema 20, a spatial mixed-light
/// white-balance map schema 21 and a Camera match look that brightens the
/// corners schema 22.
pub(crate) fn schema_version(edits: &EditState) -> u32 {
    let masks = &edits.masks;
    let uses_effect = |effects: &[MaskEffect]| {
        masks
            .global_effects
            .iter()
            .chain(masks.masks.iter().flat_map(|mask| &mask.effect_components))
            .any(|component| effects.contains(&component.effect))
            || masks
                .masks
                .iter()
                .any(|mask| effects.contains(&mask.effect))
    };
    let effect_settings = || {
        masks
            .global_effects
            .iter()
            .chain(masks.masks.iter().flat_map(|mask| &mask.effect_components))
            .map(|component| &component.settings)
            .chain(masks.masks.iter().map(|mask| &mask.effect_settings))
    };
    let shaped_glow =
        effect_settings().any(|settings| settings.styled_glow.style == GlowStyle::Shape);
    let blended_or_shaped_graphic = effect_settings().any(|settings| {
        let mut blocks = settings.text.blocks.as_slice().iter();
        let mut items = settings.image.items.as_slice().iter();
        blocks.any(|block| block.width != 0.0 || block.blend != BlendMode::Normal)
            || items.any(|item| item.crop.is_some() || item.blend != BlendMode::Normal)
    });
    let look_scene = edits.camera_match.look().map(CameraLook::scene);
    if look_scene.is_some_and(|scene| scene.corner_ev != 0.0) {
        return V22_SCHEMA_VERSION;
    }
    if edits.local_white_balance.is_some() {
        return V21_SCHEMA_VERSION;
    }
    if uses_effect(&[MaskEffect::Surface]) {
        return V20_SCHEMA_VERSION;
    }
    if !edits.exposure.parametric_curve.is_default() || blended_or_shaped_graphic {
        return V19_SCHEMA_VERSION;
    }
    if edits.camera_match.reference_image().is_some() {
        return V18_SCHEMA_VERSION;
    }
    if super::depth_range_scale::uses_distance(masks) {
        return V16_SCHEMA_VERSION;
    }
    if masks.scene_depth.is_some() {
        return V15_SCHEMA_VERSION;
    }
    if shaped_glow
        || super::mixer_hue::uses(edits, MixerHueResponse::Local)
        || edits.lens.source == LensSource::Embedded
        || masks.masks.iter().any(|mask| {
            let adjustments = &mask.adjustments;
            adjustments.vibrance != 0.0
                || adjustments.luminance_denoise != 0.0
                || adjustments.color_denoise != 0.0
                || adjustments.sharpness != 0.0
        })
    {
        return V14_SCHEMA_VERSION;
    }
    if look_scene.is_some_and(|scene| !scene.balance.is_neutral()) {
        return V13_SCHEMA_VERSION;
    }
    if super::highlights_reach::uses_versioned_control(edits) {
        return V12_SCHEMA_VERSION;
    }
    if uses_effect(&[MaskEffect::Text, MaskEffect::Image]) {
        return V11_SCHEMA_VERSION;
    }
    if super::whites::uses_versioned_control(edits) {
        return V10_SCHEMA_VERSION;
    }
    if super::negative_highlights::uses_versioned_control(edits)
        || super::added_haze::uses_versioned_control(edits)
    {
        return V9_SCHEMA_VERSION;
    }
    if super::mixer_hue::uses(edits, MixerHueResponse::Wide) {
        return V8_SCHEMA_VERSION;
    }
    if super::mixer_saturation::uses_versioned_control(edits)
        || super::grading_luminance::uses_versioned_control(edits)
        || super::negative_dehaze::uses_versioned_control(edits)
    {
        return V7_SCHEMA_VERSION;
    }
    if super::mixer_and_shadows::uses_versioned_controls(edits) {
        return V6_SCHEMA_VERSION;
    }
    let cards_off = !edits.exposure.cards_off.is_empty()
        || masks.has_cards_off()
        || edits
            .subject_refinement
            .as_ref()
            .is_some_and(|refinement| !refinement.enabled);
    if masks.scene_depth.is_some()
        || uses_effect(&[
            MaskEffect::Relight,
            MaskEffect::Fog,
            MaskEffect::StyledGlow,
            MaskEffect::LegacyHighlightGlow,
            MaskEffect::LightShafts,
            MaskEffect::Defocus,
            MaskEffect::ColorFringe,
        ])
        || cards_off
    {
        return V5_SCHEMA_VERSION;
    }
    let has_instances = masks
        .global_effects
        .iter()
        .chain(masks.masks.iter().flat_map(|mask| &mask.effect_components))
        .any(|component| component.places() > 1);
    if has_instances {
        return V4_SCHEMA_VERSION;
    }
    if edits.look_lut.is_some()
        || masks.has_people_masks()
        || !edits.geometry.perspective.is_identity()
        || edits.geometry.aspect_stretch != 0.0
    {
        return V3_SCHEMA_VERSION;
    }
    let custom_aspect = matches!(edits.geometry.aspect_ratio, CropAspectRatio::Custom { .. });
    let removes_chromatic_aberration = edits.exposure.chromatic_aberration != 0.0;
    let manual_lens = matches!(edits.lens.source, LensSource::Manual(_));
    if manual_lens || custom_aspect || removes_chromatic_aberration {
        V2_SCHEMA_VERSION
    } else {
        V1_SCHEMA_VERSION
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::luts::{LookLut, LutId};
    use crate::pipeline::{
        AdjustmentGroup, AdjustmentGroupSet, EffectComponent, MaskKind, MaskNames,
    };
    use crate::presets::Preset;
    use crate::sidecar::{decode, default_edit_state, encode, EditSelection};
    use serde_json::Value;
    use std::sync::Arc;

    /// Edits with a Glow, and a Relight on the photo or in a mask when asked.
    fn edits(relight: Option<bool>) -> EditState {
        let mut edits = default_edit_state();
        let masks = Arc::make_mut(&mut edits.masks);
        masks
            .global_effects
            .push(EffectComponent::new(MaskEffect::Glow));
        masks
            .add_mask(MaskKind::Radial, &MaskNames::ENGLISH)
            .unwrap();
        match relight {
            Some(false) => masks
                .global_effects
                .push(EffectComponent::new(MaskEffect::Relight)),
            Some(true) => masks.masks[0]
                .effect_components
                .push(EffectComponent::new(MaskEffect::Relight)),
            None => {}
        }
        edits
    }

    fn document(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).unwrap()
    }

    #[test]
    fn edits_without_relight_stay_readable_by_v1_2() {
        let edits = edits(None);
        let bytes = encode(edits.clone()).unwrap();
        let document = document(&bytes);
        assert_eq!(document["schema_version"], V1_SCHEMA_VERSION);
        // The fields v1.3 and v1.2 require, at the defaults they gave them.
        let exposure = &document["edits"]["exposure"];
        for (field, value) in [
            ("ca_red", 0.0),
            ("ca_blue", 0.0),
            ("glow_amount", 0.0),
            ("glow_radius", 50.0),
            ("glow_threshold", 60.0),
            ("vignette_amount", 0.0),
            ("vignette_midpoint", 50.0),
            ("vignette_roundness", 0.0),
            ("vignette_feather", 50.0),
            ("vignette_highlights", 0.0),
        ] {
            assert_eq!(exposure[field], value, "{field}");
        }
        let loaded = decode(&bytes).unwrap();
        assert!(!loaded.migrated);
        assert_eq!(loaded.edits, edits);
    }

    #[test]
    fn relight_anywhere_is_written_with_the_current_schema() {
        for in_mask in [false, true] {
            let edits = edits(Some(in_mask));
            let bytes = encode(edits.clone()).unwrap();
            assert_eq!(document(&bytes)["schema_version"], V5_SCHEMA_VERSION);
            let loaded = decode(&bytes).unwrap();
            assert!(!loaded.migrated);
            assert_eq!(loaded.edits, edits, "in_mask={in_mask}");
        }
    }

    #[test]
    fn manual_lens_correction_is_written_as_schema_2() {
        let mut edits = edits(None);
        edits.lens.enabled = true;
        edits.lens.source = LensSource::Manual(crate::pipeline::ManualLensCorrection {
            distortion: 12.0,
            vignetting: -4.0,
        });
        let bytes = encode(edits.clone()).unwrap();
        assert_eq!(document(&bytes)["schema_version"], V2_SCHEMA_VERSION);
        assert_eq!(decode(&bytes).unwrap().edits, edits);
    }

    #[test]
    fn chromatic_aberration_removal_is_written_as_schema_2() {
        let mut edits = edits(None);
        edits.exposure.chromatic_aberration = 60.0;
        let bytes = encode(edits.clone()).unwrap();
        assert_eq!(document(&bytes)["schema_version"], V2_SCHEMA_VERSION);
        assert_eq!(decode(&bytes).unwrap().edits, edits);
    }

    #[test]
    fn a_custom_crop_ratio_is_written_as_schema_2() {
        let mut edits = edits(None);
        edits.geometry.aspect_ratio = CropAspectRatio::Custom {
            width: 5,
            height: 4,
        };
        let bytes = encode(edits.clone()).unwrap();
        assert_eq!(document(&bytes)["schema_version"], V2_SCHEMA_VERSION);
        assert_eq!(decode(&bytes).unwrap().edits, edits);

        edits.geometry.aspect_ratio = CropAspectRatio::FourThree;
        let bytes = encode(edits).unwrap();
        assert_eq!(document(&bytes)["schema_version"], V1_SCHEMA_VERSION);
    }

    #[test]
    fn a_lut_is_written_as_schema_3() {
        let mut edits = edits(None);
        edits.look_lut = Some(LookLut {
            id: LutId::of_bytes(b"film"),
            name: "Film".to_owned(),
            amount: 0.5,
        });
        let bytes = encode(edits.clone()).unwrap();
        assert_eq!(document(&bytes)["schema_version"], V3_SCHEMA_VERSION);
        let loaded = decode(&bytes).unwrap();
        assert!(!loaded.migrated);
        assert_eq!(loaded.edits, edits);

        let selection = EditSelection {
            lut: true,
            ..EditSelection::default()
        };
        let preset = Preset::new("Film", "", selection, &edits).unwrap();
        let bytes = preset.encode().unwrap();
        assert_eq!(document(&bytes)["schema_version"], V3_SCHEMA_VERSION);
        assert_eq!(Preset::decode(&bytes).unwrap(), preset);
    }

    #[test]
    fn presets_choose_their_schema_like_sidecars() {
        let selection = EditSelection {
            adjustment_groups: AdjustmentGroupSet::from_iter([AdjustmentGroup::Effects]),
            masks: true,
            ..EditSelection::default()
        };
        for (relight, expected) in [(None, V1_SCHEMA_VERSION), (Some(false), V5_SCHEMA_VERSION)] {
            let preset = Preset::new("Light", "", selection, &edits(relight)).unwrap();
            let bytes = preset.encode().unwrap();
            assert_eq!(document(&bytes)["schema_version"], expected);
            assert_eq!(Preset::decode(&bytes).unwrap(), preset);
        }
    }
}
