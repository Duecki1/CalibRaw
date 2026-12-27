#import calibraw::common as Common
#import calibraw::color as Color
#import calibraw::basic_adjustments as BasicAdjustments
#import calibraw::profile as Profile
#import calibraw::tonemap as Tonemap
#import calibraw::detail_capture as DetailCapture
#import calibraw::detail_utils as DetailUtils
#import calibraw::scene_source as SceneSource
#import calibraw::haze as Haze

@group(0) @binding(12) var out_tex: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(21) var adjustment_base_out: texture_storage_2d<rgba16float /* CALIBRAW_WORK_FORMAT */, write>;
@group(0) @binding(23) var local_effects_out: texture_storage_2d<rgba16float /* CALIBRAW_WORK_FORMAT */, write>;
@group(0) @binding(24) var local_effects_tex: texture_2d<f32>;
@group(0) @binding(25) var creative_effects_out: texture_storage_2d<rgba16float /* CALIBRAW_WORK_FORMAT */, write>;
@group(0) @binding(26) var final_adjustment_tex: texture_2d<f32>;
@group(0) @binding(27) var local_mask_tex: texture_2d_array<f32>;
@group(0) @binding(28) var local_mask_sampler: sampler;
@group(0) @binding(29) var display_linear_out: texture_storage_2d<rgba16float /* CALIBRAW_WORK_FORMAT */, write>;
@group(0) @binding(30) var glow_work_tex: texture_2d<f32>;
@group(0) @binding(31) var glow_work_out: texture_storage_2d<rgba16float /* CALIBRAW_WORK_FORMAT */, write>;
// Masks over the full image (`full_image_mask_weight`).
@group(0) @binding(34) var full_image_mask_tex: texture_2d_array<f32>;
// Pixelate block cache (layout in mask_effects/pixelate.wgsl).
@group(0) @binding(36) var pixelate_blocks_tex: texture_2d<f32>;
@group(0) @binding(37) var pixelate_blocks_out: texture_storage_2d<rgba16float /* CALIBRAW_WORK_FORMAT */, write>;

// `pos` is in tile pixels with integers at pixel centers, as `local_effects_at`
// reads them; fractional positions address the mask between pixel centers.
fn local_mask_uv(pos: vec2<f32>) -> vec2<f32> {
    let full_size = vec2<f32>(
        f32(max(Common::camera_uniforms.full_width, 1u)),
        f32(max(Common::camera_uniforms.full_height, 1u)),
    );
    let global_pos = pos + vec2<f32>(Common::tile_origin()) + vec2<f32>(0.5);
    let full_uv = clamp(global_pos / full_size, vec2<f32>(0.0), vec2<f32>(1.0));
    if Common::scene_tone_uniforms.mask_counts.w == 0u {
        return full_uv;
    }
    let packed_min = Common::scene_tone_uniforms.mask_counts.y;
    let packed_max = Common::scene_tone_uniforms.mask_counts.z;
    let rect_min = vec2<f32>(
        f32(packed_min & 65535u),
        f32(packed_min >> 16u),
    ) / 65535.0;
    let rect_max = vec2<f32>(
        f32(packed_max & 65535u),
        f32(packed_max >> 16u),
    ) / 65535.0;
    return (full_uv - rect_min) / max(rect_max - rect_min, vec2<f32>(1.0 / 65535.0));
}

fn local_mask_texture_uv(region_uv: vec2<f32>) -> vec2<f32> {
    if Common::scene_tone_uniforms.mask_counts.w == 0u {
        return region_uv;
    }
    let atlas_size_u = textureDimensions(local_mask_tex);
    var valid_size_u = atlas_size_u;
    if Common::scene_tone_uniforms.mask_counts.w != 0xffffffffu {
        valid_size_u = vec2<u32>(
            Common::scene_tone_uniforms.mask_counts.w & 65535u,
            Common::scene_tone_uniforms.mask_counts.w >> 16u,
        );
    }
    let atlas_size = vec2<f32>(max(atlas_size_u, vec2<u32>(1u)));
    let valid_size = vec2<f32>(max(valid_size_u, vec2<u32>(1u)));
    let half_texel = vec2<f32>(0.5) / valid_size;
    let safe_region_uv = clamp(region_uv, half_texel, vec2<f32>(1.0) - half_texel);
    return safe_region_uv * valid_size / atlas_size;
}

// Mask coverage at full-image `uv` from the full-image mask atlas, which holds
// the masks of effects that act beyond a tile or zoomed view
// (`MaskEffect::reads_full_image_mask`). Coverage at the frame's edge extends
// beyond it. Effects without a mask layer cover every position fully.
fn full_image_mask_weight(uv: vec2<f32>, index: u32) -> f32 {
    let layer = Common::mask_point_color_meta(index).z;
    if layer == 0xffffffffu { return 1.0; }
    let atlas_size = vec2<f32>(textureDimensions(full_image_mask_tex));
    let half_texel = vec2<f32>(0.5) / atlas_size;
    return textureSampleLevel(
        full_image_mask_tex,
        local_mask_sampler,
        clamp(uv, half_texel, vec2<f32>(1.0) - half_texel),
        i32(layer),
        0.0,
    ).x;
}

fn local_mask_weight(pos: vec2<i32>, index: u32) -> f32 {
    return local_mask_weight_at(vec2<f32>(pos), index);
}

// Mask coverage at a tile pixel position that may lie between pixel centers.
// Effects without a mask layer (global effects) cover every position fully.
fn local_mask_weight_at(pos: vec2<f32>, index: u32) -> f32 {
    let layer = Common::mask_point_color_meta(index).z;
    if layer == 0xffffffffu { return 1.0; }
    let uv = local_mask_uv(pos);
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return 0.0;
    }
    return textureSampleLevel(
        local_mask_tex,
        local_mask_sampler,
        local_mask_texture_uv(uv),
        i32(layer),
        0.0,
    ).x;
}

fn apply_local_exposure_nodes(pos: vec2<i32>, input_rgb: vec3<f32>) -> vec3<f32> {
    var rgb = input_rgb;
    let count = Common::mask_slot_count();
    for (var index = 0u; index < count; index = index + 1u) {
        let state = Common::mask_metadata(index);
        if !Common::mask_slot_applies(state, 0u) { continue; }
        let value = clamp(Common::mask_adjust_0_field(index).x, -5.0, 5.0);
        if abs(value) <= 1e-7 { continue; }
        let weight = local_mask_weight(pos, index);
        if weight <= 1e-5 { continue; }
        rgb = rgb * exp2(value * weight);
    }
    return rgb;
}

// The perceptual amount of global and mask Dehaze at a pixel. Amounts add up
// in the exponent of the haze model (haze.wgsl), so one transmission serves
// every mask. The shares weight each response by its contribution
// to added haze so mixed masks stay continuous at their feathered edges.
fn dehaze_amount_at(pos: vec2<i32>) -> Haze::DehazeAmount {
    let global = BasicAdjustments::perceptual_control(Common::effects_uniforms.presence.z);
    var amount = global;
    var added = max(-global, 0.0);
    // migration: remove in v2.0.0, with LEGACY_DEHAZE and the legacy share.
    let flags = Common::scene_tone_uniforms.legacy_luminance_tone;
    let older = Common::LEGACY_DEHAZE | Common::ORDERED_DEHAZE;
    var legacy_added = select(0.0, added, (flags & Common::LEGACY_DEHAZE) != 0u);
    var protected_added = select(0.0, added, (flags & older) == 0u);
    let count = Common::mask_slot_count();
    for (var index = 0u; index < count; index = index + 1u) {
        let state = Common::mask_metadata(index);
        if !Common::mask_slot_applies(state, 0u) { continue; }
        let value = Common::mask_adjust_2_field(index).w;
        if abs(value) <= 1e-7 { continue; }
        let weight = local_mask_weight(pos, index);
        if weight <= 1e-5 { continue; }
        let local = weight * BasicAdjustments::perceptual_control(value);
        amount = amount + local;
        added = added + max(-local, 0.0);
        if (state.w & Common::LEGACY_DEHAZE) != 0u {
            legacy_added = legacy_added + max(-local, 0.0);
        } else if (state.w & older) == 0u {
            protected_added = protected_added + max(-local, 0.0);
        }
    }
    return Haze::DehazeAmount(
        clamp(amount, -1.0, 1.0),
        select(0.0, legacy_added / added, added > 0.0),
        select(0.0, protected_added / added, added > 0.0),
    );
}

fn adjustment_base_at(pos: vec2<i32>) -> vec3<f32> {
    // Binding 22 is stage-relative: pre-tone here, post-tone in the presence pass.
    return DetailCapture::adjustment_base_at(pos);
}

fn adjustment_base_linear_at(pos: vec2<f32>) -> vec3<f32> {
#ifdef WORK_FILTERABLE
    let size = vec2<f32>(textureDimensions(DetailCapture::adjustment_base_tex));
    let uv = (pos + vec2<f32>(0.5)) / size;
    return textureSampleLevel(
        DetailCapture::adjustment_base_tex,
        local_mask_sampler,
        uv,
        0.0,
    ).rgb;
#else
    let base = vec2<i32>(floor(pos));
    let f = pos - vec2<f32>(base);
    return mix(
        mix(adjustment_base_at(base), adjustment_base_at(base + vec2<i32>(1, 0)), f.x),
        mix(adjustment_base_at(base + vec2<i32>(0, 1)), adjustment_base_at(base + vec2<i32>(1, 1)), f.x),
        f.y,
    );
#endif
}

fn local_effects_at(pos: vec2<i32>) -> vec3<f32> {
    return textureLoad(local_effects_tex, Common::clamp_pos(pos), 0).xyz;
}

// The colour and alpha of the input. Only mask Blur stages give alpha a
// meaning: each stores the next stage's blur amount there (blur.wgsl).
fn local_effects_rgba_at(pos: vec2<i32>) -> vec4<f32> {
    return textureLoad(local_effects_tex, Common::clamp_pos(pos), 0);
}

// A step of `reference_pixels` at the reference scale. `maximum` is the
// largest step in native pixels (the export tile halos reserve it), so a
// reduced preview limits the step at the same share of the photo.
fn presence_step(reference_pixels: f32, maximum: i32) -> i32 {
    let limit = f32(maximum) * Common::processing_per_source_pixel();
    return clamp(
        i32(round(min(reference_pixels * DetailUtils::presence_reference_scale(), limit))),
        1,
        maximum,
    );
}

fn bilateral_log_luminance(
    pos: vec2<i32>,
    radius: i32,
    step: i32,
    range_strength: f32,
) -> f32 {
    let center = Common::log_luminance(adjustment_base_at(pos));
    let sigma = max(f32(radius) * 0.72, 0.85);
    var sum = 0.0;
    var sum_w = 0.0;

    for (var dy = -3; dy <= 3; dy = dy + 1) {
        for (var dx = -3; dx <= 3; dx = dx + 1) {
            if abs(dx) > radius || abs(dy) > radius { continue; }
            let sample_ev = Common::log_luminance(
                adjustment_base_at(pos + vec2<i32>(dx * step, dy * step)),
            );
            let distance_squared = f32(dx * dx + dy * dy);
            let spatial = exp(-0.5 * distance_squared / (sigma * sigma));
            let delta = sample_ev - center;
            let range = exp(-range_strength * delta * delta);
            let weight = spatial * range;
            sum = sum + sample_ev * weight;
            sum_w = sum_w + weight;
        }
    }
    return sum / max(sum_w, 1e-6);
}

fn local_curve_block(mask_index: u32, curve: u32, block: u32) -> vec4<f32> {
    if curve == 1u { return Common::mask_curves_red(mask_index, block); }
    if curve == 2u { return Common::mask_curves_green(mask_index, block); }
    if curve == 3u { return Common::mask_curves_blue(mask_index, block); }
    return Common::mask_curves(mask_index, block);
}

fn local_curve_point(mask_index: u32, curve: u32, index: u32) -> vec2<f32> {
    let packed = local_curve_block(mask_index, curve, index / 2u);
    return select(packed.xy, packed.zw, (index & 1u) != 0u);
}

fn local_curve_tangent(mask_index: u32, curve: u32, index: u32, count: u32) -> f32 {
    if index == 0u {
        let endpoint = local_curve_point(mask_index, curve, 0u);
        let raw_slope = Tonemap::tone_curve_secant(
            endpoint,
            local_curve_point(mask_index, curve, 1u),
        );
        return Tonemap::limit_scene_curve_endpoint_tangent(endpoint.y, raw_slope);
    }
    if index + 1u >= count {
        return Tonemap::tone_curve_secant(
            local_curve_point(mask_index, curve, count - 2u),
            local_curve_point(mask_index, curve, count - 1u),
        );
    }
    let previous = Tonemap::tone_curve_secant(
        local_curve_point(mask_index, curve, index - 1u),
        local_curve_point(mask_index, curve, index),
    );
    let next = Tonemap::tone_curve_secant(
        local_curve_point(mask_index, curve, index),
        local_curve_point(mask_index, curve, index + 1u),
    );
    return Tonemap::tone_curve_interior_tangent(previous, next);
}

// As Tonemap::tone_curve_floor, for a mask's curve.
fn local_curve_floor(mask_index: u32, curve: u32) -> f32 {
    let count = u32(clamp(local_curve_block(mask_index, curve, 8u).x, 2.0, 16.0));
    var lowest = local_curve_point(mask_index, curve, 0u).y;
    for (var index = 1u; index < count; index = index + 1u) {
        lowest = min(lowest, local_curve_point(mask_index, curve, index).y);
    }
    return lowest;
}

fn local_curve_value(mask_index: u32, curve: u32, input: f32) -> f32 {
    let count = u32(clamp(local_curve_block(mask_index, curve, 8u).x, 2.0, 16.0));
    let x = clamp(input, 0.0, 1.0);
    var segment = count - 2u;
    for (var index = 0u; index + 1u < count; index = index + 1u) {
        if x <= local_curve_point(mask_index, curve, index + 1u).x {
            segment = index;
            break;
        }
    }

    return Tonemap::tone_curve_hermite(
        x,
        local_curve_point(mask_index, curve, segment),
        local_curve_point(mask_index, curve, segment + 1u),
        local_curve_tangent(mask_index, curve, segment, count),
        local_curve_tangent(mask_index, curve, segment + 1u, count),
    );
}

// Slope used to extend the curve below scene value 0. As in
// `Tonemap::scene_curve_zero_slope`, a first point above x = 0 means the curve
// is flat there, so negative values map to the curve's black.
fn local_scene_curve_zero_slope(mask_index: u32, curve: u32) -> f32 {
    if local_curve_point(mask_index, curve, 0u).x > 0.0 {
        return 0.0;
    }
    let count = u32(clamp(local_curve_block(mask_index, curve, 8u).x, 2.0, 16.0));
    let encoded_black = local_curve_value(mask_index, curve, 0.0);
    let encoded_slope = local_curve_tangent(mask_index, curve, 0u, count);
    return Tonemap::decoded_scene_curve_zero_slope(encoded_black, encoded_slope);
}

// As Tonemap::apply_scene_channel_curve: only values below 0 evaluate the
// curve's black and zero slope.
fn apply_local_scene_channel_curve(mask_index: u32, curve: u32, value: f32) -> f32 {
    if value < 0.0 {
        let encoded_black = local_curve_value(mask_index, curve, 0.0);
        let black = Tonemap::scene_curve_decode(encoded_black);
        return Tonemap::clamp_scene_curve_value(
            black + value * local_scene_curve_zero_slope(mask_index, curve),
        );
    }
    return Tonemap::scene_curve_decode(
        local_curve_value(mask_index, curve, Tonemap::scene_curve_encode(value)),
    );
}

// A mask's master curve, applied as `Tonemap::apply_rgb_master_curve`
// applies the edit's.
fn apply_local_rgb_master_curve(mask_index: u32, rgb: vec3<f32>) -> vec3<f32> {
    let range = Tonemap::channel_range(rgb);
    let toned_range = vec2<f32>(
        apply_local_scene_channel_curve(mask_index, 0u, range.x),
        apply_local_scene_channel_curve(mask_index, 0u, range.y),
    );
    return Tonemap::limit_scene_curve_rgb_ratio_preserving(
        Tonemap::hue_locked_tone(rgb, range, toned_range),
    );
}

fn apply_local_curves_for_mask(mask_index: u32, input_rgb: vec3<f32>) -> vec3<f32> {
    var adjusted = input_rgb;
    let state = Common::mask_metadata(mask_index);
    if (state.z & 1u) != 0u && (state.w & Common::LEGACY_LUMINANCE_TONE_CURVE) == 0u {
        adjusted = apply_local_rgb_master_curve(mask_index, adjusted);
    } else if (state.z & 1u) != 0u {
        // migration: remove in v2.0.0, with LEGACY_LUMINANCE_TONE_CURVE: the
        // curve maps the luminance and scales the colour.
        let luminance = max(dot(adjusted, Common::LUMA), 0.0);
        let encoded_black = local_curve_value(mask_index, 0u, 0.0);
        let black_luminance = Tonemap::scene_curve_decode(encoded_black);
        let curved = Tonemap::scene_curve_decode(
            local_curve_value(mask_index, 0u, Tonemap::scene_curve_encode(luminance)),
        );
        adjusted = Tonemap::remap_scene_luminance(
            adjusted,
            curved,
            Tonemap::scene_curve_decode(local_curve_floor(mask_index, 0u)),
            black_luminance,
            max(local_scene_curve_zero_slope(mask_index, 0u), 0.0),
        );
    }
    if (state.z & 2u) != 0u {
        adjusted.r = apply_local_scene_channel_curve(mask_index, 1u, adjusted.r);
    }
    if (state.z & 4u) != 0u {
        adjusted.g = apply_local_scene_channel_curve(mask_index, 2u, adjusted.g);
    }
    if (state.z & 8u) != 0u {
        adjusted.b = apply_local_scene_channel_curve(mask_index, 3u, adjusted.b);
    }
    return adjusted;
}

fn apply_local_scene_tone_nodes(pos: vec2<i32>, input_rgb: vec3<f32>) -> vec3<f32> {
    var rgb = input_rgb;
    // The pixel's tone guide, sampled for the first mask whose tone controls
    // need it and shared by the rest.
    var guide: Tonemap::ToneGuide;
    var guide_sampled = false;
    let count = Common::mask_slot_count();
    for (var index = 0u; index < count; index = index + 1u) {
        let state = Common::mask_metadata(index);
        if !Common::mask_slot_applies(state, 0u) { continue; }
        let weight = local_mask_weight(pos, index);
        if weight <= 1e-5 { continue; }

        let legacy_shadows = (state.w & Common::LEGACY_SHADOWS) != 0u;
        let low_controls = Tonemap::local_basic_tone_controls(
            0.0,
            Common::mask_adjust_0_field(index).w,
            0.0,
            weight,
            legacy_shadows,
        );
        if Tonemap::local_basic_tone_active(low_controls) {
            if !guide_sampled {
                guide = Tonemap::tone_guide_at(pos);
                guide_sampled = true;
            }
            rgb = Tonemap::apply_local_basic_tone_controls(rgb, pos, guide, low_controls, state.w);
        }

        var adjusted = rgb;
        let controls = Tonemap::local_basic_tone_controls(
            Common::mask_adjust_0_field(index).z,
            0.0,
            Common::mask_adjust_1_field(index).x,
            1.0,
            false,
        );
        if Tonemap::local_basic_tone_active(controls) {
            if !guide_sampled {
                guide = Tonemap::tone_guide_at(pos);
                guide_sampled = true;
            }
            adjusted = Tonemap::apply_local_basic_tone_controls(rgb, pos, guide, controls, state.w);
        }
        // migration: remove in v2.0.0, with LEGACY_LUMINANCE_CONTRAST.
        let legacy_contrast = (state.w & Common::LEGACY_LUMINANCE_CONTRAST) != 0u;
        adjusted = Tonemap::apply_mask_contrast_value(
            adjusted,
            Common::mask_adjust_0_field(index).y,
            legacy_contrast,
        );
        adjusted = BasicAdjustments::apply_temperature_tint_values(
            adjusted,
            Common::mask_adjust_1_field(index).z,
            Common::mask_adjust_1_field(index).w,
        );
        adjusted = apply_local_curves_for_mask(index, adjusted);
        rgb = mix(rgb, adjusted, weight);
    }
    return rgb;
}

// The Detail card's legacy capture sharpening, which pack_effect_params leaves
// at Amount 0 unless the edit keeps SharpenMethod::Legacy (migration: remove
// in v2.0.0, with that branch), then every Sharpen effect slot. The
// slots' gains, each weighted by its mask, are summed and limited once, so
// overlapping slots cannot compound their halos. Without active sharpening
// `rgb` is returned unchanged, negative channels included.
fn apply_capture_sharpening_at(pos: vec2<i32>, input_rgb: vec3<f32>) -> vec3<f32> {
    var rgb = input_rgb;
    let global = DetailCapture::global_capture_sharpening();
    if global.amount >= 1e-6 {
        let capture_ev = DetailCapture::capture_sharpening_ev(pos, input_rgb, global);
        rgb = DetailCapture::apply_capture_sharpening_ev(pos, input_rgb, capture_ev);
    }
    var effect_ev = 0.0;
    var halo_ev = 0.0;
    var sharpened = false;
    let count = Common::mask_slot_count();
    for (var index = 0u; index < count; index = index + 1u) {
        let state = Common::mask_metadata(index);
        if state.x == 0u || state.y == 0u
            || Common::mask_effect_id(state) != DetailCapture::MASK_EFFECT_SHARPEN_ID {
            continue;
        }
        let settings = DetailCapture::capture_sharpening(Common::mask_adjust_0_field(index));
        if settings.amount < 1e-6 { continue; }
        let weight = local_mask_weight(pos, index);
        if weight <= 1e-5 { continue; }
        effect_ev = effect_ev + weight * DetailCapture::sharpen_effect_ev(pos, input_rgb, settings);
        halo_ev = max(halo_ev, weight * DetailCapture::sharpen_effect_halo_ev(settings));
        sharpened = true;
    }
    if !sharpened { return rgb; }
    return DetailCapture::apply_sharpen_effect_ev(pos, rgb, effect_ev, halo_ev);
}

@compute @workgroup_size(8, 8, 1)
fn prepare_scene_node(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));

    var rgb = SceneSource::profiled_scene_at(pos);
    // Dehaze precedes exposure: the haze grid measures this same signal.
    rgb = Haze::apply_dehaze(pos, rgb, dehaze_amount_at(pos));
    // Stands in for the camera white balance, so it precedes exposure and every
    // tone and colour edit. Zero, as on other photos, leaves the colour untouched.
    rgb = BasicAdjustments::apply_temperature_tint_values(
        rgb,
        Common::scene_tone_uniforms.raster_temperature.x,
        0.0,
    );
    rgb = BasicAdjustments::apply_exposure(rgb);
    rgb = apply_local_exposure_nodes(pos, rgb);
    // The profile's look table follows exposure and precedes every user tone
    // and colour edit, in the DNG SDK's order. Tone analysis and the haze grid
    // measure the profiled scene before it.
    rgb = Profile::apply_optional_profile_look(rgb);
    textureStore(adjustment_base_out, pos, vec4<f32>(rgb, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn apply_scene_tone_node(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    var rgb = adjustment_base_at(pos);

    rgb = apply_capture_sharpening_at(pos, rgb);
    rgb = Tonemap::apply_basic_tone(rgb, pos);
    textureStore(local_effects_out, pos, vec4<f32>(rgb, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn apply_local_scene_tone_node(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    var rgb = adjustment_base_at(pos);
    rgb = apply_local_scene_tone_nodes(pos, rgb);
    textureStore(local_effects_out, pos, vec4<f32>(rgb, 1.0));
}
