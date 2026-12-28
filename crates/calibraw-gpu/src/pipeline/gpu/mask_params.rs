//! Packing of local adjustment masks and mask effects into `MaskData` slots.

use super::graphics_atlas::SlotGraphic;
use super::*;
use crate::pipeline::effect_lanes::{light_rays, light_shafts, options, relight};
use crate::pipeline::MaskEffectSettings;
use crate::pipeline::{EffectLanes, PackContext};

/// Bits of `metadata[2]` of an effect slot that hold its instance; the bits
/// above hold its card's instance count minus one. Zero for an effect with
/// one instance. `mask_effect_instance` in mask_effects/effect_api.wgsl reads
/// them.
const INSTANCE_BITS: u32 = 8;

/// The slot of one instance of an effect, holding `lanes`.
fn effect_mask_data(
    effect: MaskEffect,
    active: bool,
    lanes: &EffectLanes,
    instance: usize,
    instance_count: usize,
) -> MaskData {
    let [adjust_0, adjust_1, adjust_2, adjust_3] = lanes.rows();
    // Both fit in INSTANCE_BITS: an effect has at most MAX_EFFECT_INSTANCES.
    let instances = instance as u32 | ((instance_count as u32 - 1) << INSTANCE_BITS);
    MaskData {
        metadata: [
            u32::from(active),
            u32::from(active),
            instances,
            effect.shader_id() << MASK_EFFECT_ID_SHIFT,
        ],
        adjust_0,
        adjust_1,
        adjust_2,
        adjust_3,
        effect_options: lanes.options(),
        ..MaskData::zeroed()
    }
}

/// Whether an active Fog or Smoke slot scatters the photograph's own lights.
pub(super) fn medium_uses_image_lights(data: &MaskData) -> bool {
    (data.applies(MaskEffect::Fog) || data.applies(MaskEffect::Smoke))
        && data.option(options::MEDIUM_IMAGE_LIGHTS) > 0.5
}

/// Whether an active Relight slot casts shadows on its own shading. Mirrors
/// the amount and shadow-strength checks of `apply_relight`.
pub(super) fn relight_casts_shadows(data: &MaskData) -> bool {
    emits_scene_light(data)
        && data.applies(MaskEffect::Relight)
        && data.percent(relight::SHADOWS) > 1e-6
}

/// Whether an active slot of a medium (Fog, Smoke) reads the light
/// bake: then every Relight light is in it, whether or not it casts shadows on
/// surfaces, as light in the air was always shadowed by the scene. Relight and
/// Light Rays read only their own lights.
fn reads_air_light(data: &MaskData) -> bool {
    !data.applies(MaskEffect::Relight)
        && !data.applies(MaskEffect::LightShafts)
        && data.scene_needs().is_some_and(|needs| needs.light_bake)
}

/// Whether an active slot places a light in the scene. Mirrors `emits` of
/// `scene_light_at` in scene_lights.wgsl, where a Light Rays source emits
/// only from its channel of the light bake.
fn emits_scene_light(data: &MaskData) -> bool {
    if data.applies(MaskEffect::Relight) {
        return data.percent(relight::AMOUNT) > 1e-6;
    }
    if data.applies(MaskEffect::LightShafts) {
        return light_shafts_emit(data);
    }
    data.applies(MaskEffect::LightRays)
        && data.percent(light_rays::AMOUNT) > 1e-6
        && (data.lane(light_rays::LENGTH) / 100.0).clamp(0.0, 2.0) > 1e-6
}

/// Whether an active Light Rays slot in its Scene style draws a source, which
/// then needs a light bake channel. Mirrors the checks of
/// `light_shafts_source` in light_shafts.wgsl.
fn light_shafts_emit(data: &MaskData) -> bool {
    data.applies(MaskEffect::LightShafts)
        && data.option(options::LIGHT_SHAFTS_FLAT) <= 0.5
        && data.percent(light_shafts::AMOUNT) > 1e-6
        && data.lane(light_shafts::LENGTH) > 1e-6
}

/// The slots of an effect, one per instance in order, with its settings as
/// its shader reads them. They are active when `enabled` and the settings
/// change the image; each instance's own values say whether it adds anything.
/// Empty for an adjustment.
pub(super) fn pack_effect_slots(
    effect: MaskEffect,
    settings: &crate::pipeline::MaskEffectSettings,
    enabled: bool,
) -> impl Iterator<Item = MaskData> + '_ {
    let count = settings.instance_count(effect);
    let active = enabled && settings.effect_is_active(effect);
    (0..count).filter_map(move |instance| {
        let context = PackContext { instance };
        let lanes = settings.pack(effect, &context)?;
        Some(effect_mask_data(effect, active, &lanes, instance, count))
    })
}

/// The slot of an adjustment `mask` of a photo that renders black and white
/// when `monochrome` ([`treated_adjustments`]).
pub(super) fn pack_adjustment_mask(mask: &LocalMask, monochrome: bool) -> MaskData {
    let adjustment = treated_adjustments(mask.adjustments, monochrome);
    let adjustment_enabled =
        mask.enabled && mask.adjustments_enabled && mask.effect.uses_adjustments();
    let has_hsl = adjustment.has_color_mixer();
    let curve_flags = adjustment.curve_feature_flags();
    let has_grading = adjustment.has_color_grading();
    let has_hue = adjustment.hue.abs() > 1e-6;
    let (hsl_hue_0, hsl_hue_1, hue_flags) =
        mixer_hue::pack_mixer_hue(adjustment.hsl_hue, adjustment.mixer_hue_response);
    let (hsl_saturation_0, hsl_saturation_1) = split_eight(adjustment.hsl_saturation);
    let (hsl_luminance_0, hsl_luminance_1) = split_eight(adjustment.hsl_luminance);
    let mut point_colors = [PackedPointColor::zeroed(); MAX_POINT_COLORS];
    for (destination, point) in point_colors.iter_mut().zip(adjustment.point_colors.iter()) {
        *destination = pack_point_color(*point);
    }
    MaskData {
        metadata: [
            u32::from(adjustment_enabled),
            u32::from(!adjustment.is_neutral()),
            curve_flags,
            u32::from(has_hsl)
                | (u32::from(has_grading) << 1)
                | (u32::from(has_hue) << 2)
                | legacy_luminance_bits(
                    adjustment.tone_curve_response,
                    adjustment.contrast_response,
                    adjustment.blacks_response,
                )
                | (u32::from(adjustment.legacy_shadows) * LEGACY_SHADOWS)
                | highlights_flags(adjustment.highlights_response)
                | (u32::from(adjustment.legacy_whites) * LEGACY_WHITES)
                | hue_flags
                | (u32::from(adjustment.legacy_hsl_saturation) * LEGACY_MIXER_SATURATION)
                | (u32::from(adjustment.color_grading.legacy_luminance) * LEGACY_GRADING_LUMINANCE)
                | added_haze_flags(adjustment.added_haze_response),
        ],
        adjust_0: [
            effect_params::adjustment::EXPOSURE.clamp(adjustment.exposure),
            effect_params::adjustment::CONTRAST.clamp(adjustment.contrast),
            effect_params::adjustment::HIGHLIGHTS.clamp(adjustment.highlights),
            effect_params::adjustment::SHADOWS.clamp(adjustment.shadows),
        ],
        adjust_1: [
            effect_params::adjustment::WHITES.clamp(adjustment.whites),
            effect_params::adjustment::BLACKS.clamp(adjustment.blacks),
            effect_params::adjustment::TEMPERATURE.clamp(adjustment.temperature),
            effect_params::adjustment::TINT.clamp(adjustment.tint),
        ],
        adjust_2: [
            effect_params::adjustment::SATURATION.clamp(adjustment.saturation),
            effect_params::adjustment::TEXTURE.clamp(adjustment.texture),
            effect_params::adjustment::CLARITY.clamp(adjustment.clarity),
            effect_params::adjustment::DEHAZE.clamp(adjustment.dehaze),
        ],
        adjust_3: [
            effect_params::adjustment::VIBRANCE.clamp(adjustment.vibrance),
            effect_params::adjustment::LUMINANCE_DENOISE.clamp(adjustment.luminance_denoise),
            effect_params::adjustment::COLOR_DENOISE.clamp(adjustment.color_denoise),
            effect_params::adjustment::SHARPNESS.clamp(adjustment.sharpness),
        ],
        effect_options: [0.0; 4],
        curves: pack_local_point_curve(&adjustment.tone_curve),
        grade_shadows: pack_color_grade_wheel(adjustment.color_grading.shadows),
        grade_midtones: pack_color_grade_wheel(adjustment.color_grading.midtones),
        grade_highlights: pack_color_grade_wheel(adjustment.color_grading.highlights),
        grade_global: pack_color_grade_wheel(adjustment.color_grading.global),
        grade_options: pack_view_options(
            adjustment.color_grading,
            adjustment.hue,
            adjustment.brightness,
        ),
        curves_red: pack_local_point_curve(&adjustment.tone_curve_red),
        curves_green: pack_local_point_curve(&adjustment.tone_curve_green),
        curves_blue: pack_local_point_curve(&adjustment.tone_curve_blue),
        hsl_hue_0,
        hsl_hue_1,
        hsl_saturation_0,
        hsl_saturation_1,
        hsl_luminance_0,
        hsl_luminance_1,
        point_colors,
        point_color_meta: [
            adjustment.point_colors.len() as u32,
            adjustment
                .point_color_visualize
                .map_or(0, |index| (index + 1) as u32),
            0,
            0,
        ],
    }
}

pub(super) fn render_mask_slot_count(masks: &MaskStack) -> usize {
    masks
        .masks
        .iter()
        .map(|mask| 1 + crate::pipeline::effect_places(&mask.effect_components))
        .sum::<usize>()
        + crate::pipeline::effect_places(&masks.global_effects)
}

/// The slots of `masks`, of a photo that renders black and white when
/// `monochrome` ([`ExposureParams::renders_monochrome`]), and what their
/// active Text and Image slots draw (graphics_atlas.rs).
pub(super) fn pack_mask_params(
    masks: &MaskStack,
    monochrome: bool,
) -> (Box<[MaskData]>, Vec<SlotGraphic>) {
    let mut packed = vec![MaskData::zeroed(); MAX_RENDER_MASK_SLOTS].into_boxed_slice();
    let mut graphics = Vec::new();
    let mut slot = 0;
    // Validation keeps every list within its places (MAX_EFFECT_COMPONENTS),
    // which MAX_RENDER_MASK_SLOTS covers; slots past it are left out rather
    // than written out of bounds.
    let mut place = |data: MaskData, layer: u32, settings: &MaskEffectSettings| {
        if let Some(destination) = packed.get_mut(slot) {
            *destination = data;
            destination.point_color_meta[2] = layer;
            if let Some(effect) = data.active_effect() {
                let instance = (data.metadata[2] & ((1 << INSTANCE_BITS) - 1)) as usize;
                if let Some(content) = settings.graphic(effect, instance) {
                    graphics.push(SlotGraphic { slot, content });
                }
            }
            slot += 1;
        }
    };
    for (layer, mask) in masks.masks.iter().enumerate() {
        let layer = layer as u32;
        if mask.effect == MaskEffect::Adjustment {
            place(
                pack_adjustment_mask(mask, monochrome),
                layer,
                &mask.effect_settings,
            );
        } else {
            for data in pack_effect_slots(mask.effect, &mask.effect_settings, mask.enabled) {
                place(data, layer, &mask.effect_settings);
            }
        }
        for component in &mask.effect_components {
            for data in pack_effect_slots(
                component.effect,
                &component.settings,
                mask.enabled && component.enabled,
            ) {
                place(data, layer, &component.settings);
            }
        }
    }
    for component in &masks.global_effects {
        for data in pack_effect_slots(component.effect, &component.settings, component.enabled) {
            place(data, u32::MAX, &component.settings);
        }
    }
    let used = slot;
    assign_scene_bake_lights(&mut packed[..used]);
    (packed, graphics)
}

/// Gives the first Relight slots that light the scene and cast shadows, every
/// Light Rays source (its rays are the air light of its channel), and every
/// Relight and legacy Light Rays slot that lights a medium,
/// in slot order, a channel of the light bake each (`scene::lights`), as its
/// number plus one in the flag bits of `metadata[3]` below the effect's ID
/// (`mask_effect_scene_bake_light` in effect_api.wgsl). Later ones cast none,
/// and their Light Rays sources draw nothing.
fn assign_scene_bake_lights(packed: &mut [MaskData]) {
    let air_read = packed.iter().any(reads_air_light);
    let lights = packed
        .iter_mut()
        .filter(|data| {
            relight_casts_shadows(data)
                || light_shafts_emit(data)
                || (air_read
                    && (data.applies(MaskEffect::Relight) || data.applies(MaskEffect::LightRays))
                    && emits_scene_light(data))
        })
        .take(SCENE_SHADOW_LIGHTS);
    for (channel, data) in lights.enumerate() {
        data.metadata[3] |= channel as u32 + 1;
    }
}

/// The light bake's channel of a slot's light, if it has one.
///
/// Only effect slots carry a channel: an adjustment slot keeps its view and
/// `LEGACY_LUMINANCE_*` flags in the same low bits of `metadata[3]`
/// (`pack_adjustment_mask`), which are not a channel. A channel is always
/// below [`SCENE_SHADOW_LIGHTS`] (`assign_scene_bake_lights`); the check
/// keeps callers that index by it in bounds whatever the bits hold.
pub(super) fn scene_bake_light_channel(data: &MaskData) -> Option<usize> {
    if data.effect_id() == MaskEffect::Adjustment.shader_id() {
        return None;
    }
    let bits = data.metadata[3] & MASK_SCENE_BAKE_LIGHT_BITS;
    let channel = (bits as usize).checked_sub(1)?;
    (channel < SCENE_SHADOW_LIGHTS).then_some(channel)
}
