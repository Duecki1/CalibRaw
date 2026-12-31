// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from darktable 5.6.0 sigmoid code.
// Copyright (C) 2020-2026 darktable developers.
// Copyright (C) 2026 CalibRaw contributors (WGSL adaptation).

#import calibraw::common as Common
#import calibraw::tone_common as ToneCommon

@group(0) @binding(16) var<storage, read> tone_stats: ToneCommon::ToneStats;
@group(0) @binding(17) var tone_guide_tex: texture_2d<f32>;


fn adaptive_tone_user_exposure_ev() -> f32 {
    return clamp(bitcast<f32>(Common::camera_uniforms.user_exposure_bits), -5.0, 5.0);
}

fn sample_tone_guide_ev(pos: vec2<i32>) -> f32 {
    let guide_size_i = vec2<i32>(textureDimensions(tone_guide_tex));
    let guide_max = guide_size_i - vec2<i32>(1);
    let cell_size = max(Common::camera_uniforms.tone_analysis_scale, 1.0);
    let tile_origin = Common::tile_origin();
    let guide_origin = floor(vec2<f32>(tile_origin) / cell_size);
    let global_pos = vec2<f32>(pos + tile_origin) + vec2<f32>(0.5);
    let coordinate = global_pos / cell_size - vec2<f32>(0.5) - guide_origin;
    let base = vec2<i32>(floor(coordinate));
    let fraction = coordinate - vec2<f32>(base);

    let p00 = clamp(base, vec2<i32>(0), guide_max);
    let p10 = clamp(base + vec2<i32>(1, 0), vec2<i32>(0), guide_max);
    let p01 = clamp(base + vec2<i32>(0, 1), vec2<i32>(0), guide_max);
    let p11 = clamp(base + vec2<i32>(1, 1), vec2<i32>(0), guide_max);

    let a = mix(textureLoad(tone_guide_tex, p00, 0).x,
                textureLoad(tone_guide_tex, p10, 0).x, fraction.x);
    let b = mix(textureLoad(tone_guide_tex, p01, 0).x,
                textureLoad(tone_guide_tex, p11, 0).x, fraction.x);
    return mix(a, b, fraction.y) + adaptive_tone_user_exposure_ev();
}

fn tone_percentiles() -> ToneCommon::TonePercentiles {
    let p0 = tone_stats.percentiles_0_field;
    let p1 = tone_stats.percentiles_1_field;
    // Histogram percentiles are measured before user exposure, so move them by the full user EV.
    let exposure_offset = adaptive_tone_user_exposure_ev();
    return ToneCommon::TonePercentiles(
        p0.x + exposure_offset,
        p0.y + exposure_offset,
        p0.z + exposure_offset,
        p0.w + exposure_offset,
        p1.x + exposure_offset,
    );
}


fn basic_low_tone_control(value: f32) -> f32 {
    let normalized = clamp(value / 100.0, -1.0, 1.0);
    let magnitude = abs(normalized);
    let shaped = magnitude * (1.45 - 0.45 * magnitude);
    return sign(normalized) * shaped;
}

fn adaptive_low_tone_ev(rgb: vec3<f32>, pos: vec2<i32>, guide_ev: f32) -> f32 {
    let pixel_ev = clamp(
        log2(Common::safe_luma(rgb) / ToneCommon::SCENE_MIDDLE_GREY),
        ToneCommon::TONE_EV_MIN,
        ToneCommon::TONE_EV_MAX,
    );
    let mismatch = abs(pixel_ev - guide_ev);
    let bounded_guide_ev = pixel_ev + clamp(guide_ev - pixel_ev, -1.25, 0.75);
    let guide_weight = mix(0.42, 0.22, smoothstep(0.50, 3.00, mismatch));
    return mix(pixel_ev, bounded_guide_ev, guide_weight);
}

fn adaptive_tone_masks(
    low_ev: f32,
    high_ev: f32,
    percentiles: ToneCommon::TonePercentiles,
) -> vec4<f32> {
    let black_fade_end = min(percentiles.p50_field - 0.55, percentiles.p05_field + 3.35);
    let black_mask = 1.0 - ToneCommon::tone_smoothstep(
        percentiles.p005_field - 0.75,
        max(black_fade_end, percentiles.p05_field + 0.90),
        low_ev,
    );
    let shadow_mask = 1.0 - ToneCommon::tone_smoothstep(
        percentiles.p05_field - 0.90,
        percentiles.p50_field + 1.35,
        low_ev,
    );
    let highlight_mask = ToneCommon::tone_smoothstep(
        percentiles.p005_field - 0.40,
        percentiles.p50_field - 0.30,
        high_ev,
    );
    let white_mask = ToneCommon::tone_smoothstep(
        percentiles.p05_field - 0.10,
        percentiles.p50_field + 0.50,
        high_ev,
    );
    return vec4<f32>(black_mask, shadow_mask, highlight_mask, white_mask);
}

fn basic_shadow_offset_ev(
    shadows: f32,
    mask: f32,
    percentiles: ToneCommon::TonePercentiles,
) -> f32 {
    if abs(shadows) < 1e-7 || mask <= 0.0 {
        return 0.0;
    }

    let lower = percentiles.p05_field - 0.90;
    let upper = percentiles.p50_field + 1.35;
    let monotone_limit = 0.64 * max(upper - lower, 0.25);
    let requested = abs(shadows) * 2.20;
    return sign(shadows) * min(requested, monotone_limit) * mask;
}

// migration: remove in v2.0.0, with LEGACY_WHITES.
fn basic_positive_whites_offset_ev(
    whites: f32,
    low_ev: f32,
    percentiles: ToneCommon::TonePercentiles,
) -> f32 {
    if whites <= 0.0 {
        return 0.0;
    }

    let rise = ToneCommon::tone_smoothstep(
        percentiles.p05_field - 0.15,
        percentiles.p50_field + 0.55,
        low_ev,
    );
    let fall_start = percentiles.p50_field + 0.10;
    let fall_end = percentiles.p995_field + 0.60;
    let fall = 1.0 - 0.35 * ToneCommon::tone_smoothstep(fall_start, fall_end, low_ev);
    let mask = (0.025 + 0.975 * rise) * fall;
    let monotone_limit = 0.90 * max(fall_end - fall_start, 0.25) / (1.5 * 0.35);
    return min(whites * 0.95, monotone_limit) * mask;
}

fn signed_tone_range(value: f32, negative_ev: f32, positive_ev: f32) -> f32 {
    return select(value * negative_ev, value * positive_ev, value >= 0.0);
}

// What the local tone controls read of the photo at a pixel: the tone
// guide's EV there and the scene's percentiles, both moved by the user
// exposure. It is the same for every mask at the pixel, so a loop over the
// masks samples it once.
struct ToneGuide {
    ev: f32,
    percentiles: ToneCommon::TonePercentiles,
}

fn tone_guide_at(pos: vec2<i32>) -> ToneGuide {
    return ToneGuide(sample_tone_guide_ev(pos), tone_percentiles());
}

// Highlights, Shadows and Whites (-100 to 100) as the local tone applies
// them, each -1 to 1. Shadows is shaped and weighted by `low_tone_strength`.
fn local_basic_tone_controls(
    highlights_value: f32,
    shadows_value: f32,
    whites_value: f32,
    low_tone_strength: f32,
    legacy_shadows: bool,
) -> vec3<f32> {
    let shadows = select(clamp(shadows_value / 100.0, -1.0, 1.0), basic_low_tone_control(shadows_value), legacy_shadows);
    return vec3<f32>(
        clamp(highlights_value / 100.0, -1.0, 1.0),
        shadows * clamp(low_tone_strength, 0.0, 1.0),
        clamp(whites_value / 100.0, -1.0, 1.0),
    );
}

// Whether `controls` (`local_basic_tone_controls`) change the image. A NaN
// control counts as a change.
fn local_basic_tone_active(controls: vec3<f32>) -> bool {
    return !(max(max(abs(controls.x), abs(controls.y)), abs(controls.z)) < 1e-6);
}

// Applies active `controls` (`local_basic_tone_active`) at `pos`, whose tone
// guide is `guide`.
fn apply_local_basic_tone_controls(
    rgb: vec3<f32>,
    pos: vec2<i32>,
    guide: ToneGuide,
    controls: vec3<f32>,
    legacy_flags: u32,
) -> vec3<f32> {
    let highlights = controls.x;
    let shadows = controls.y;
    let whites = controls.z;
    let percentiles = guide.percentiles;
    let guide_ev = guide.ev;
    let low_ev = adaptive_low_tone_ev(rgb, pos, guide_ev);
    let masks = adaptive_tone_masks(low_ev, guide_ev, percentiles);

    var shadow_ev = 0.0;
    if (legacy_flags & Common::LEGACY_SHADOWS) != 0u {
        // migration: remove in v2.0.0, with basic_shadow_offset_ev.
        shadow_ev = basic_shadow_offset_ev(shadows, masks.y, percentiles);
    } else if shadows != 0.0 {
        // Protect both middle grey and the scene median. A dark neighbour
        // must not pull a midtone into the mask. EV is relative to scene grey.
        let upper = min(percentiles.p50_field - 0.125, 0.0);
        let lower = min(percentiles.p05_field - 0.90, upper - 1.0);
        let pixel_ev = log2(Common::safe_luma(rgb) / ToneCommon::SCENE_MIDDLE_GREY);
        let weight = 1.0 - ToneCommon::tone_smoothstep(lower, upper, max(pixel_ev, low_ev));
        // smoothstep has maximum slope 1.5 / width. Limiting the gain
        // before scaling by the slider keeps the ramp ordered and avoids
        // exhausting slider travel on a low-contrast scene.
        shadow_ev = shadows * min(2.2, 0.54 * (upper - lower)) * weight;
    }
    var lower_ev = percentiles.p50_field - 0.60;
    var upper_ev = percentiles.p95_field + 0.45;
    var highlight_guide = guide_ev;
    let pixel_ev = log2(Common::safe_luma(rgb) / ToneCommon::SCENE_MIDDLE_GREY);
    if (legacy_flags & (Common::LEGACY_HIGHLIGHTS | Common::BROAD_HIGHLIGHTS)) == 0u {
        // EV relative to 18% grey. Keep the end at least one stop above
        // grey on low-key photos. At grey the smoothstep is at most 20%
        // through its domain, limiting even -100 to 1.35 * 0.104 EV.
        upper_ev = max(upper_ev, 1.0);
        lower_ev = max(lower_ev, -0.25 * upper_ev);
        // A bright neighbour must not lift a darker pixel into Highlights.
        highlight_guide = min(guide_ev, pixel_ev);
    }
    // Negative Highlights must follow the pixel's own EV. A filtered guide
    // can lag a bright edge and put a rim above the brighter plateau.
    // Smoothstep's maximum slope is 1.5 / width. As for Shadows, cap the
    // range before scaling by the slider, leaving at least 0.19 EV per EV.
    var highlight_ev = 0.0;
    var highlight_fall = 0.0;
    if highlights < 0.0 && (legacy_flags & Common::LEGACY_HIGHLIGHTS) == 0u {
        let range_ev = min(1.35, 0.54 * (upper_ev - lower_ev));
        highlight_fall = -highlights * range_ev * 1.5 / (upper_ev - lower_ev);
        highlight_ev = highlights * range_ev * ToneCommon::tone_smoothstep(lower_ev, upper_ev, pixel_ev);
    } else {
        // migration: remove in v2.0.0, leaving only positive Highlights here.
        let mask = ToneCommon::tone_smoothstep(lower_ev, upper_ev, highlight_guide);
        highlight_ev = signed_tone_range(highlights, 1.35, 1.00) * mask;
    }
    var white_ev = 0.0;
    if (legacy_flags & Common::LEGACY_WHITES) != 0u {
        // migration: remove in v2.0.0, with basic_positive_whites_offset_ev.
        white_ev = select(
            signed_tone_range(whites, 0.30, 1.40) * masks.w,
            basic_positive_whites_offset_ev(whites, low_ev, percentiles),
            whites >= 0.0,
        );
    } else if whites != 0.0 {
        // Fade in over the two stops below scene white. A few HDR lights
        // cannot push the transition above diffuse white. On dark scenes
        // the floor limits middle grey to 0.95 * smoothstep(0,1,0.2) EV.
        let white = clamp(percentiles.p995_field, 1.60, log2(1.0 / ToneCommon::SCENE_MIDDLE_GREY));
        let weight = ToneCommon::tone_smoothstep(white - 2.0, white, pixel_ev);
        // Two negative gains add in EV. Reserve 0.05 EV per EV of slope
        // even where the Highlights and Whites transitions coincide.
        let negative_range = min(0.30, (0.95 - highlight_fall) * 2.0 / 1.5);
        white_ev = signed_tone_range(whites, negative_range, 0.95) * weight;
    }
    return rgb * exp2(clamp(shadow_ev + highlight_ev + white_ev, -6.5, 6.5));
}

fn apply_local_basic_tone(rgb: vec3<f32>, pos: vec2<i32>) -> vec3<f32> {
    let flags = Common::scene_tone_uniforms.legacy_luminance_tone;
    let controls = local_basic_tone_controls(
        Common::scene_tone_uniforms.basic_tone.x,
        Common::scene_tone_uniforms.basic_tone.y,
        Common::scene_tone_uniforms.basic_tone.z,
        1.0,
        (flags & Common::LEGACY_SHADOWS) != 0u,
    );
    if !local_basic_tone_active(controls) {
        return rgb;
    }
    return apply_local_basic_tone_controls(rgb, pos, tone_guide_at(pos), controls, flags);
}

// The gain a mask's Contrast `amount` (-1 to 1) gives a scene-linear
// `luminance` (or channel) of at least 1e-6: an EV curve around the photo's
// median, which protects the toe and the shoulder.
fn mask_contrast_gain(luminance: f32, amount: f32) -> f32 {
    let scene_ev = log2(luminance / ToneCommon::SCENE_MIDDLE_GREY);
    let contrast_pivot_ev = tone_percentiles().p50_field + 0.12;
    let relative_ev = scene_ev - contrast_pivot_ev;

    let toe_distance_ev = max(-relative_ev, 0.0);
    let shoulder_distance_ev = max(relative_ev, 0.0);
    let toe_midtone_width_ev = 1.65;
    let shoulder_midtone_width_ev = 1.85;
    let toe_response = 1.0 - exp2(-toe_distance_ev / toe_midtone_width_ev);
    let shoulder_response = 1.0 - exp2(-shoulder_distance_ev / shoulder_midtone_width_ev);
    let toe_endpoint = select(1.70, 5.80, amount >= 0.0);
    let shoulder_endpoint = select(0.95, 0.85, amount >= 0.0);
    let signed_protected_shape =
        shoulder_response * shoulder_endpoint - toe_response * toe_endpoint;

    let adjusted_ev = scene_ev + amount * signed_protected_shape;
    let adjusted_luminance = ToneCommon::SCENE_MIDDLE_GREY * exp2(adjusted_ev);
    return clamp(adjusted_luminance / luminance, 0.0, 64.0);
}

// A mask's Contrast, -100 to 100, on scene-linear Rec.2020: the gain goes to
// the largest and the smallest channel (`hue_locked_tone`), so
// contrast moves saturation with it as the global Contrast's per-channel
// sigmoid does. Channels at or below 0 take the gain at 1e-6.
fn apply_mask_contrast_value(rgb: vec3<f32>, value: f32, legacy_luminance: bool) -> vec3<f32> {
    let amount = clamp(value / 100.0, -1.0, 1.0);
    if abs(amount) < 1e-6 {
        return rgb;
    }
    // migration: remove in v2.0.0, with LEGACY_LUMINANCE_CONTRAST. The
    // luminance's gain scales every channel, keeping chromaticity.
    if legacy_luminance {
        return rgb * mask_contrast_gain(Common::safe_luma(rgb), amount);
    }

    let range = channel_range(rgb);
    let gains = vec2<f32>(
        mask_contrast_gain(max(range.x, 1e-6), amount),
        mask_contrast_gain(max(range.y, 1e-6), amount),
    );
    return hue_locked_tone(rgb, range, range * gains);
}

// `curve` selects master (0), red (1), green (2), blue (3) or parametric (4);
// callers pass constants. Point indices stay below the clamped count of at most 16.
fn tone_curve_block(curve: u32, block: u32) -> vec4<f32> {
    return Common::scene_tone_uniforms.tone_curves[curve][block];
}

fn tone_curve_point(curve: u32, index: u32) -> vec2<f32> {
    let packed = tone_curve_block(curve, index / 2u);
    return select(packed.xy, packed.zw, (index & 1u) != 0u);
}

fn tone_curve_count(curve: u32) -> u32 {
    return u32(clamp(tone_curve_block(curve, 8u).x, 2.0, 16.0));
}

fn tone_curve_is_identity(curve: u32) -> bool {
    return tone_curve_block(curve, 8u).y > 0.5;
}

// The curve's lowest output, curve-encoded: its lowest point, since each
// segment stays within its end points' range (tone_curve_hermite).
fn tone_curve_floor(curve: u32) -> f32 {
    let count = tone_curve_count(curve);
    var lowest = tone_curve_point(curve, 0u).y;
    for (var index = 1u; index < count; index = index + 1u) {
        lowest = min(lowest, tone_curve_point(curve, index).y);
    }
    return lowest;
}

// Monotone cubic Hermite pieces shared by the global curves here and the
// mask curves in scene_adjustments.wgsl, which only fetch points differently.
fn tone_curve_secant(a: vec2<f32>, b: vec2<f32>) -> f32 {
    return (b.y - a.y) / max(b.x - a.x, 1e-5);
}

// Harmonic-mean tangent at an interior point; zero at local extrema.
fn tone_curve_interior_tangent(previous: f32, next: f32) -> f32 {
    if previous * next <= 0.0 {
        return 0.0;
    }
    return 2.0 * previous * next / max(abs(previous + next), 1e-6) * sign(previous + next);
}

// Evaluates segment p0..p1 at `x` from per-unit-x endpoint tangents and
// clamps the result to the segment's y range.
fn tone_curve_hermite(
    x: f32,
    p0: vec2<f32>,
    p1: vec2<f32>,
    tangent0: f32,
    tangent1: f32,
) -> f32 {
    let width = max(p1.x - p0.x, 1e-5);
    let t = clamp((x - p0.x) / width, 0.0, 1.0);
    let t2 = t * t;
    let t3 = t2 * t;
    let m0 = tangent0 * width;
    let m1 = tangent1 * width;
    let hermite = (2.0 * t3 - 3.0 * t2 + 1.0) * p0.y
        + (t3 - 2.0 * t2 + t) * m0
        + (-2.0 * t3 + 3.0 * t2) * p1.y
        + (t3 - t2) * m1;
    return clamp(hermite, min(p0.y, p1.y), max(p0.y, p1.y));
}

fn tone_curve_tangent(curve: u32, index: u32, count: u32) -> f32 {
    if index == 0u {
        let endpoint = tone_curve_point(curve, 0u);
        let raw_slope = tone_curve_secant(endpoint, tone_curve_point(curve, 1u));
        return limit_scene_curve_endpoint_tangent(endpoint.y, raw_slope);
    }
    if index + 1u >= count {
        return tone_curve_secant(
            tone_curve_point(curve, count - 2u),
            tone_curve_point(curve, count - 1u),
        );
    }

    let previous = tone_curve_secant(
        tone_curve_point(curve, index - 1u),
        tone_curve_point(curve, index),
    );
    let next = tone_curve_secant(
        tone_curve_point(curve, index),
        tone_curve_point(curve, index + 1u),
    );
    return tone_curve_interior_tangent(previous, next);
}

fn point_curve_value(curve: u32, input: f32) -> f32 {
    let count = tone_curve_count(curve);
    let x = clamp(input, 0.0, 1.0);
    var segment = count - 2u;
    for (var index = 0u; index + 1u < count; index = index + 1u) {
        if x <= tone_curve_point(curve, index + 1u).x {
            segment = index;
            break;
        }
    }

    return tone_curve_hermite(
        x,
        tone_curve_point(curve, segment),
        tone_curve_point(curve, segment + 1u),
        tone_curve_tangent(curve, segment, count),
        tone_curve_tangent(curve, segment + 1u, count),
    );
}

const SCENE_CURVE_DECODE_MAX: f32 = 32768.0;
const SCENE_CURVE_WORK_MAX: f32 = 60000.0;
const SCENE_CURVE_ZERO_SLOPE_MAX: f32 = 1048576.0;
const SCENE_CURVE_SHOULDER_ENCODE_START: f32 = 0.9999915361404419;
const SCENE_CURVE_SHOULDER_WIDTH: f32 =
    1.0 - SCENE_CURVE_SHOULDER_ENCODE_START;
const SCENE_CURVE_SHOULDER_START: f32 =
    ToneCommon::SCENE_MIDDLE_GREY * SCENE_CURVE_SHOULDER_ENCODE_START
        / SCENE_CURVE_SHOULDER_WIDTH;
const SCENE_CURVE_SHOULDER_TANGENT: f32 =
    ToneCommon::SCENE_MIDDLE_GREY / SCENE_CURVE_SHOULDER_WIDTH;

fn scene_curve_shoulder_decode(t: f32) -> f32 {
    let bounded_t = clamp(t, 0.0, 1.0);
    let t2 = bounded_t * bounded_t;
    let t3 = t2 * bounded_t;
    return (2.0 * t3 - 3.0 * t2 + 1.0) * SCENE_CURVE_SHOULDER_START
        + (t3 - 2.0 * t2 + bounded_t) * SCENE_CURVE_SHOULDER_TANGENT
        + (-2.0 * t3 + 3.0 * t2) * SCENE_CURVE_DECODE_MAX;
}

fn scene_curve_shoulder_derivative(t: f32) -> f32 {
    let bounded_t = clamp(t, 0.0, 1.0);
    let t2 = bounded_t * bounded_t;
    return (6.0 * t2 - 6.0 * bounded_t) * SCENE_CURVE_SHOULDER_START
        + (3.0 * t2 - 4.0 * bounded_t + 1.0)
            * SCENE_CURVE_SHOULDER_TANGENT
        + (-6.0 * t2 + 6.0 * bounded_t) * SCENE_CURVE_DECODE_MAX;
}

fn scene_curve_decode(value: f32) -> f32 {
    let bounded = clamp(value, 0.0, 1.0);
    if bounded <= SCENE_CURVE_SHOULDER_ENCODE_START {
        return ToneCommon::SCENE_MIDDLE_GREY * bounded / max(1.0 - bounded, 1e-6);
    }
    let t = (bounded - SCENE_CURVE_SHOULDER_ENCODE_START)
        / SCENE_CURVE_SHOULDER_WIDTH;
    return clamp(scene_curve_shoulder_decode(t), 0.0, SCENE_CURVE_DECODE_MAX);
}

fn scene_curve_encode(value: f32) -> f32 {
    let positive = clamp(value, 0.0, SCENE_CURVE_DECODE_MAX);
    if positive <= SCENE_CURVE_SHOULDER_START {
        return min(
            positive / (positive + ToneCommon::SCENE_MIDDLE_GREY),
            SCENE_CURVE_SHOULDER_ENCODE_START,
        );
    }

    var low = 0.0;
    var high = 1.0;
    for (var iteration = 0u; iteration < 8u; iteration = iteration + 1u) {
        let middle = 0.5 * (low + high);
        if scene_curve_shoulder_decode(middle) < positive {
            low = middle;
        } else {
            high = middle;
        }
    }
    let low_encoded = SCENE_CURVE_SHOULDER_ENCODE_START
        + SCENE_CURVE_SHOULDER_WIDTH * low;
    let high_encoded = SCENE_CURVE_SHOULDER_ENCODE_START
        + SCENE_CURVE_SHOULDER_WIDTH * high;
    let low_error = abs(scene_curve_decode(low_encoded) - positive);
    let high_error = abs(scene_curve_decode(high_encoded) - positive);
    return select(low_encoded, high_encoded, high_error < low_error);
}

fn scene_curve_decode_slope_scale(encoded_endpoint: f32) -> f32 {
    let bounded = clamp(encoded_endpoint, 0.0, 1.0);
    if bounded != encoded_endpoint {
        return 0.0;
    }
    if bounded <= SCENE_CURVE_SHOULDER_ENCODE_START {
        let denominator = max(1.0 - bounded, 1e-6);
        return 1.0 / (denominator * denominator);
    }

    let t = (bounded - SCENE_CURVE_SHOULDER_ENCODE_START)
        / SCENE_CURVE_SHOULDER_WIDTH;
    let decoded_derivative = scene_curve_shoulder_derivative(t)
        / SCENE_CURVE_SHOULDER_WIDTH;
    return max(decoded_derivative / ToneCommon::SCENE_MIDDLE_GREY, 0.0);
}

fn limit_scene_curve_endpoint_tangent(encoded_endpoint: f32, encoded_slope: f32) -> f32 {
    let slope_scale = scene_curve_decode_slope_scale(encoded_endpoint);
    if slope_scale <= 1e-12 {
        return 0.0;
    }
    let encoded_limit = SCENE_CURVE_ZERO_SLOPE_MAX / slope_scale;
    return clamp(encoded_slope, -encoded_limit, encoded_limit);
}

fn decoded_scene_curve_zero_slope(encoded_black: f32, encoded_slope: f32) -> f32 {
    let slope_scale = scene_curve_decode_slope_scale(encoded_black);
    let limited_encoded_slope =
        limit_scene_curve_endpoint_tangent(encoded_black, encoded_slope);
    return clamp(
        limited_encoded_slope * slope_scale,
        -SCENE_CURVE_ZERO_SLOPE_MAX,
        SCENE_CURVE_ZERO_SLOPE_MAX,
    );
}

fn clamp_scene_curve_value(value: f32) -> f32 {
    return clamp(value, -SCENE_CURVE_WORK_MAX, SCENE_CURVE_WORK_MAX);
}

fn limit_scene_curve_rgb_ratio_preserving(value: vec3<f32>) -> vec3<f32> {
    let peak = max(max(abs(value.r), abs(value.g)), abs(value.b));
    if peak <= SCENE_CURVE_WORK_MAX {
        return value;
    }
    let scale = SCENE_CURVE_WORK_MAX / max(peak, 1e-12);
    return clamp(
        value * scale,
        vec3<f32>(-SCENE_CURVE_WORK_MAX),
        vec3<f32>(SCENE_CURVE_WORK_MAX),
    );
}

// Gives `rgb` the luminance a master curve maps it to, `adjusted_luminance`.
// The curve's lowest output, `floor_luminance`, is added as neutral grey and
// the rest scales the colour, so a lifted black stays neutral. A rising
// curve is lowest at 0; a falling one, such as an inverted curve, reaches its
// floor at the bright end and leaves colours their hue. Luminance at or below
// 0 continues the curve from its value there, `zero_luminance`, at
// `zero_slope`.
fn remap_scene_luminance(
    rgb: vec3<f32>,
    adjusted_luminance: f32,
    floor_luminance: f32,
    zero_luminance: f32,
    zero_slope: f32,
) -> vec3<f32> {
    let luminance = dot(rgb, Common::LUMA);
    if luminance <= 0.0 {
        return limit_scene_curve_rgb_ratio_preserving(
            vec3<f32>(max(zero_luminance, 0.0)) + rgb * zero_slope,
        );
    }
    let lowest = max(floor_luminance, 0.0);
    let mapped_luminance = max(adjusted_luminance, lowest);
    let chromatic_luminance = mapped_luminance - lowest;
    return limit_scene_curve_rgb_ratio_preserving(
        vec3<f32>(lowest) + rgb * (chromatic_luminance / luminance),
    );
}

fn scene_curve_zero_slope(curve: u32) -> f32 {
    let count = tone_curve_count(curve);
    let first = tone_curve_point(curve, 0u);
    let encoded_black = point_curve_value(curve, 0.0);
    if first.x > 0.0 {
        return 0.0;
    }
    let encoded_slope = tone_curve_tangent(curve, 0u, count);
    return decoded_scene_curve_zero_slope(encoded_black, encoded_slope);
}

// Below scene value 0 the curve continues from its black at its zero slope.
// Only that path evaluates them: per pixel they would repeat the same work.
fn apply_scene_channel_curve(curve: u32, value: f32) -> f32 {
    if value < 0.0 {
        let encoded_black = point_curve_value(curve, 0.0);
        let black = scene_curve_decode(encoded_black);
        return clamp_scene_curve_value(
            black + value * scene_curve_zero_slope(curve),
        );
    }
    return scene_curve_decode(
        point_curve_value(curve, scene_curve_encode(value)),
    );
}

// The smallest and the largest channel of `rgb`.
fn channel_range(rgb: vec3<f32>) -> vec2<f32> {
    return vec2<f32>(min(rgb.r, min(rgb.g, rgb.b)), max(rgb.r, max(rgb.g, rgb.b)));
}

// Hue-locked RGB tone (DNG SDK, RefBaselineRGBTone in dng_reference.cpp).
// In linear RGB (Rec.2020 for the edit's controls, ProPhoto for the camera
// profile's tone curve), the smallest and largest channels take the mapped
// endpoints. Interpolating the middle channel at its original fraction of
// that range preserves RGB hue. A neutral pixel takes one value on all
// three channels.
fn hue_locked_tone(rgb: vec3<f32>, range: vec2<f32>, toned_range: vec2<f32>) -> vec3<f32> {
    let extent = range.y - range.x;
    if extent <= 0.0 {
        return vec3<f32>(toned_range.y);
    }
    // In [0, 1]: each channel's share of the extent, 1 for the largest.
    let share = (rgb - vec3<f32>(range.x)) / extent;
    return vec3<f32>(toned_range.x) + share * (toned_range.y - toned_range.x);
}

// The master or parametric curve on scene-linear Rec.2020: its largest and
// smallest channel go through the curve as a channel curve does
// (`apply_scene_channel_curve`), and the middle one follows
// (`hue_locked_tone`). A lifted black lifts every channel, so it stays
// neutral; an inverted curve inverts the colours.
fn apply_rgb_curve(curve: u32, rgb: vec3<f32>) -> vec3<f32> {
    let range = channel_range(rgb);
    let toned_range = vec2<f32>(
        apply_scene_channel_curve(curve, range.x),
        apply_scene_channel_curve(curve, range.y),
    );
    return limit_scene_curve_rgb_ratio_preserving(hue_locked_tone(rgb, range, toned_range));
}

fn apply_parametric_curve(rgb: vec3<f32>) -> vec3<f32> {
    if tone_curve_is_identity(4u) {
        return rgb;
    }
    return apply_rgb_curve(4u, rgb);
}

fn apply_point_tone_curve(rgb: vec3<f32>) -> vec3<f32> {
    if tone_curve_is_identity(0u) {
        return rgb;
    }
    if (Common::scene_tone_uniforms.legacy_luminance_tone & Common::LEGACY_LUMINANCE_TONE_CURVE) == 0u {
        return apply_rgb_curve(0u, rgb);
    }
    // migration: remove in v2.0.0, with LEGACY_LUMINANCE_TONE_CURVE: the
    // curve maps the luminance and scales the colour (`remap_scene_luminance`).
    let luminance = max(dot(rgb, Common::LUMA), 0.0);
    let encoded_black = point_curve_value(0u, 0.0);
    let black_luminance = scene_curve_decode(encoded_black);
    let adjusted_luminance = scene_curve_decode(
        point_curve_value(0u, scene_curve_encode(luminance)),
    );
    return remap_scene_luminance(
        rgb,
        adjusted_luminance,
        scene_curve_decode(tone_curve_floor(0u)),
        black_luminance,
        max(scene_curve_zero_slope(0u), 0.0),
    );
}

fn apply_rgb_point_curves(rgb: vec3<f32>) -> vec3<f32> {
    var result = rgb;
    if !tone_curve_is_identity(1u) {
        result.r = apply_scene_channel_curve(1u, result.r);
    }
    if !tone_curve_is_identity(2u) {
        result.g = apply_scene_channel_curve(2u, result.g);
    }
    if !tone_curve_is_identity(3u) {
        result.b = apply_scene_channel_curve(3u, result.b);
    }
    return result;
}

const DISPLAY_BLACKS_LIFT_EV: f32 = 1.75;
const DISPLAY_BLACKS_LIFT_DECAY: f32 = 0.035;
const DISPLAY_BLACKS_ENCODING_GAMMA: f32 = 2.4;
const DISPLAY_BLACKS_CRUSH_END_LUMA: f32 = 0.9;
const DISPLAY_BLACKS_CRUSH_BLACK_FRACTION: f32 = 0.80;
const DISPLAY_BLACKS_CRUSH_STRETCH: f32 = 0.20;
const DISPLAY_BLACKS_CRUSH_JOIN: f32 = 0.05;

// Blacks is a gain of display-linear levels (`display_blacks_gain`), which
// goes to the largest and the smallest channel of a colour
// (`hue_locked_tone`), so crushing the blacks raises their saturation and
// lifting them lowers it, as the global Contrast's per-channel sigmoid moves
// saturation with contrast. Below, Y is the level the gain is taken at.
//
// Positive Blacks lifts by amount * 1.75 EV at black, decaying with
// exp2(-Y / 0.035); the decay is slow enough to keep the remap monotonic. It
// moves display middle grey (Y = 0.1845) by less than 0.07 EV at +100.
//
// Negative Blacks works in a display-gamma encoding p = Y^(1/2.4), where noise
// and banding visibility are close to uniform, and lowers p by
// -amount * soft_min(0.80 * p, 0.20 * ramp(p_end - p)) below Y = 0.9, with
// the quadratic soft minimum soft_min(a, b) = a * b / sqrt(a^2 + b^2). The
// first term sets a finite gain at black (0.2^2.4, about -5.6 EV at -100);
// the second is a line to the toe end. At -100 the toe darkens middle grey by
// about 0.63 EV and Y = 0.01 by about 3.5 EV, matching the overall strength of
// the earlier rational toe. The encoded slope stays within
// [1 + 0.80 * amount, 1 - 0.20 * amount], so the toe neither clips nor expands
// shadow noise into speckles, without spatial denoising.
//
// `luminance` is a display-linear level at or above 0; a level of 0 takes
// the limit of the gain, so a channel at black moves as the darkest ones do.
fn display_blacks_gain(luminance: f32, amount: f32) -> f32 {
    if amount >= 0.0 {
        let hdr_guard = 1.0 - ToneCommon::tone_smoothstep(0.35, 1.0, luminance);
        if hdr_guard <= 0.0 {
            return 1.0;
        }
        let weight = exp2(-luminance / DISPLAY_BLACKS_LIFT_DECAY);
        return exp2(amount * DISPLAY_BLACKS_LIFT_EV * weight * hdr_guard);
    }

    let encoded = select(0.0, pow(luminance, 1.0 / DISPLAY_BLACKS_ENCODING_GAMMA), luminance > 0.0);
    let end = pow(DISPLAY_BLACKS_CRUSH_END_LUMA, 1.0 / DISPLAY_BLACKS_ENCODING_GAMMA);
    if encoded >= end {
        return 1.0;
    }
    // Approaches below_end - join for deep values and has zero slope at the
    // toe end, so the remap joins the identity smoothly.
    let below_end = end - encoded;
    let ramp = below_end * below_end / (below_end + DISPLAY_BLACKS_CRUSH_JOIN * end);
    let toe = DISPLAY_BLACKS_CRUSH_BLACK_FRACTION * encoded;
    let line = DISPLAY_BLACKS_CRUSH_STRETCH * ramp;
    // soft_min(toe, line) / encoded, written without dividing by `encoded`;
    // line > 0 here, so the denominator is positive.
    let darkening_fraction = DISPLAY_BLACKS_CRUSH_BLACK_FRACTION * line / length(vec2<f32>(toe, line));
    let encoded_ratio = 1.0 + amount * darkening_fraction;
    return pow(encoded_ratio, DISPLAY_BLACKS_ENCODING_GAMMA);
}

// Blacks of `amount` (-1 to 1) on display-linear Rec.2020. Channels at or
// below 0 take the gain at black.
fn apply_display_blacks_toe_amount(rgb: vec3<f32>, amount: f32, legacy_luminance: bool) -> vec3<f32> {
    if abs(amount) < 1e-7 {
        return rgb;
    }
    // migration: remove in v2.0.0, with LEGACY_LUMINANCE_BLACKS. The
    // luminance's gain scales every channel, keeping chromaticity.
    if legacy_luminance {
        let luminance = dot(rgb, Common::LUMA);
        if luminance <= 0.0 {
            return rgb;
        }
        return rgb * display_blacks_gain(luminance, amount);
    }

    let range = channel_range(rgb);
    let gains = vec2<f32>(
        display_blacks_gain(max(range.x, 0.0), amount),
        display_blacks_gain(max(range.y, 0.0), amount),
    );
    return hue_locked_tone(rgb, range, range * gains);
}

// The edit's Blacks, -100 to 100.
fn apply_display_blacks_toe_value(rgb: vec3<f32>, value: f32) -> vec3<f32> {
    let legacy_luminance =
        (Common::scene_tone_uniforms.legacy_luminance_tone & Common::LEGACY_LUMINANCE_BLACKS) != 0u;
    return apply_display_blacks_toe_amount(rgb, basic_low_tone_control(value), legacy_luminance);
}

// Brightness: the odds of the lightness are multiplied by
// exp2(DISPLAY_BRIGHTNESS_STRENGTH * amount), amount being the slider / 100.
const DISPLAY_BRIGHTNESS_STRENGTH: f32 = 1.22;
// Bounds the summed global and mask amounts, which keeps the curve finite.
const DISPLAY_BRIGHTNESS_LIMIT: f32 = 3.0;
// Share of the headroom to white above which a brightened colour's extent is
// compressed.
const DISPLAY_BRIGHTNESS_CHROMA_KNEE: f32 = 0.8;

// CIE L* / 100 of a luminance relative to white, `relative` in [0, 1]. The
// linear segment below L* 8 keeps the slope at black finite.
fn display_lightness(relative: f32) -> f32 {
    if relative <= 216.0 / 24389.0 {
        return relative * (24389.0 / 27.0) / 100.0;
    }
    return (116.0 * pow(relative, 1.0 / 3.0) - 16.0) / 100.0;
}

// The relative luminance of CIE L* / 100, inverting display_lightness.
fn display_lightness_luminance(lightness: f32) -> f32 {
    if lightness <= 0.08 {
        return lightness * 100.0 * (27.0 / 24389.0);
    }
    let cube_root = (100.0 * lightness + 16.0) / 116.0;
    return cube_root * cube_root * cube_root;
}

// Brightness raises (positive `amount`) or lowers the midtones of
// display-linear Rec.2020 RGB while black and the sigmoid's white target stay
// fixed. On the CIE lightness L of the luminance relative to the white target,
// scaled to [0, 1], it multiplies the odds L / (1 - L) by 1 / k:
//   L' = L / (L + (1 - L) * k),  k = exp2(-DISPLAY_BRIGHTNESS_STRENGTH * amount),
// the rational curve of RapidRAW's Brightness on the lightness ART's Brightness
// uses. Its slopes stay finite, 1 / k at black and k at white, so shadows lift
// by about as many EV as the midtones and noise no more. -amount inverts
// +amount exactly, and amounts add up (the k multiply), so the global amount
// and every mask's are applied in one call. At +1, L* 50 (middle grey) becomes
// L* 70, +1.14 EV; Y = 0.05 rises by 1.6 EV, Y = 0.5 by 0.5 EV, Y = 0.9 by 0.1 EV.
// Luminance at or above the white target is left as it is.
//
// RGB is scaled by the luminance ratio, keeping channel ratios as Blacks does.
// Brightening can take the brightest channel past the white target, so the
// colour's extent above the grey of the new luminance, as a share of the
// headroom from that grey to white, is compressed with a soft knee, at the same
// luminance and RGB hue. The knee starts at the larger of
// DISPLAY_BRIGHTNESS_CHROMA_KNEE and the share the colour had before, so the
// adjustment starts smoothly from 0, no colour clips, and darkened colours
// (whose share shrinks) keep their ratios exactly.
fn apply_display_brightness_amount(rgb: vec3<f32>, amount: f32) -> vec3<f32> {
    let bounded = clamp(amount, -DISPLAY_BRIGHTNESS_LIMIT, DISPLAY_BRIGHTNESS_LIMIT);
    if abs(bounded) < 1e-7 {
        return rgb;
    }
    let white = Common::scene_tone_uniforms.sigmoid_curve.x;
    let luminance = dot(rgb, Common::LUMA);
    if !(white > 0.0) || luminance <= 0.0 || luminance >= white {
        return rgb;
    }

    let lightness = display_lightness(luminance / white);
    let k = exp2(-DISPLAY_BRIGHTNESS_STRENGTH * bounded);
    let adjusted_lightness = lightness / (lightness + (1.0 - lightness) * k);
    let target_luminance = white * display_lightness_luminance(adjusted_lightness);
    let scaled = rgb * (target_luminance / luminance);
    if target_luminance <= luminance {
        return scaled;
    }

    let headroom = white - target_luminance;
    if headroom <= 1e-6 * white {
        return vec3<f32>(target_luminance);
    }
    let extent = max(scaled.r, max(scaled.g, scaled.b)) - target_luminance;
    let share = extent / headroom;
    let share_before = (max(rgb.r, max(rgb.g, rgb.b)) - luminance) / (white - luminance);
    let knee = max(DISPLAY_BRIGHTNESS_CHROMA_KNEE, share_before);
    if share <= knee {
        return scaled;
    }
    // Slope 1 at the knee, approaching a share of 1 (the white target); a
    // colour already past white is held at the share it had.
    let room = max(1.0 - knee, 1e-6);
    let over = (share - knee) / room;
    let compressed = knee + room * over / (1.0 + over);
    return vec3<f32>(target_luminance) + (scaled - vec3<f32>(target_luminance)) * (compressed / share);
}

fn apply_basic_tone(rgb: vec3<f32>, pos: vec2<i32>) -> vec3<f32> {
    let basic = apply_local_basic_tone(rgb, pos);
    return apply_rgb_point_curves(apply_point_tone_curve(apply_parametric_curve(basic)));
}

fn finite_scalar(value: f32) -> bool {
    return value == value && abs(value) < 3.0e38;
}

// One generalized log-logistic tone curve, mapping linear scene values to
// display-linear values below `white_target`:
//   display = white_target * logistic2(film_power * log2(film_fog + scene) - log2_paper_exposure)^paper_power
// with logistic2(x) = 1 / (1 + 2^-x).
struct SigmoidCurve {
    white_target: f32,
    log2_paper_exposure: f32,
    film_fog: f32,
    film_power: f32,
    paper_power: f32,
}

// Reads the `sigmoid_curve` / `sigmoid_power` lane packing of a curve.
fn unpack_sigmoid_curve(curve: vec4<f32>, power: vec4<f32>) -> SigmoidCurve {
    return SigmoidCurve(curve.x, curve.z, curve.w, power.x, power.y);
}

fn edit_sigmoid_curve() -> SigmoidCurve {
    return unpack_sigmoid_curve(
        Common::scene_tone_uniforms.sigmoid_curve,
        Common::scene_tone_uniforms.sigmoid_power,
    );
}

fn reference_sigmoid_curve() -> SigmoidCurve {
    return unpack_sigmoid_curve(
        Common::scene_tone_uniforms.reference_sigmoid_curve,
        Common::scene_tone_uniforms.reference_sigmoid_power,
    );
}

fn sigmoid_curve_is_valid(curve: SigmoidCurve) -> bool {
    return finite_scalar(curve.white_target) && curve.white_target > 0.0
        && finite_scalar(curve.log2_paper_exposure)
        && finite_scalar(curve.film_fog) && curve.film_fog >= 0.0
        && finite_scalar(curve.film_power) && curve.film_power > 0.0
        && finite_scalar(curve.paper_power) && curve.paper_power > 0.0;
}

fn loglogistic_curve(value: f32, curve: SigmoidCurve) -> f32 {
    let fallback = clamp(max(value, 0.0), 0.0, 1.0);

    if !sigmoid_curve_is_valid(curve) {
        return fallback;
    }

    let film_base = curve.film_fog + max(value, 0.0);
    if !finite_scalar(film_base) || film_base < 0.0 {
        return fallback;
    }
    if film_base == 0.0 {
        return 0.0;
    }

    let log2_film_response = curve.film_power * log2(film_base);
    let log2_ratio = log2_film_response - curve.log2_paper_exposure;
    var ratio = 0.0;
    if log2_ratio >= 0.0 {
        ratio = 1.0 / (1.0 + exp2(-log2_ratio));
    } else {
        let scaled = exp2(log2_ratio);
        ratio = scaled / (1.0 + scaled);
    }
    let paper_response = curve.white_target
        * pow(clamp(ratio, 0.0, 1.0), curve.paper_power);
    return select(fallback, paper_response, finite_scalar(paper_response));
}

fn generalized_loglogistic_sigmoid(value: f32) -> f32 {
    return loglogistic_curve(value, edit_sigmoid_curve());
}

// The scene value that a valid `curve` maps to `display`, for `display` strictly
// between the curve's response to 0 and its white target.
fn inverse_loglogistic_curve(display: f32, curve: SigmoidCurve) -> f32 {
    let ratio = pow(display / curve.white_target, 1.0 / curve.paper_power);
    // logistic2(x) = ratio  <=>  x = log2(ratio / (1 - ratio)).
    let log2_ratio = log2(ratio) - log2(1.0 - ratio);
    let log2_film_response = log2_ratio + curve.log2_paper_exposure;
    return max(exp2(log2_film_response / curve.film_power) - curve.film_fog, 0.0);
}

// Maps display values rendered with `reference` to the values `edit` would give.
struct DisplayRetone {
    edit: SigmoidCurve,
    reference: SigmoidCurve,
    // Each curve's response to scene black.
    edit_black: f32,
    reference_black: f32,
}

// Retones one non-negative display-linear channel. Inside the reference curve's
// range the value goes back through `reference` and forward through `edit`.
// Below its black and above its white the map scales linearly, which keeps it
// continuous, keeps 0 at 0 and lets values above white clip downstream as they do
// in passthrough. With `edit` equal to `reference` it is the identity.
fn retone_display_value(value: f32, retone: DisplayRetone) -> f32 {
    if value <= retone.reference_black {
        return select(
            0.0,
            value * (retone.edit_black / retone.reference_black),
            retone.reference_black > 0.0,
        );
    }
    if value >= retone.reference.white_target {
        return value * (retone.edit.white_target / retone.reference.white_target);
    }
    return loglogistic_curve(inverse_loglogistic_curve(value, retone.reference), retone.edit);
}

// VIEW_TRANSFORM_DISPLAY_RETONE: tone edits of a developed raster, relative to the
// reference sigmoid it is taken to be rendered with. Input and output are
// display-linear Rec.2020. RGB ratio retones the channel mean and keeps channel
// ratios. Per channel keeps the RGB hue by the edit's hue preservation and does
// not take the scene transform's primaries: the raster's own rendering has
// already set how its bright colours turn towards white.
fn apply_display_retone(rgb: vec3<f32>) -> vec3<f32> {
    let edit = edit_sigmoid_curve();
    let reference = reference_sigmoid_curve();
    if !sigmoid_curve_is_valid(edit) || !sigmoid_curve_is_valid(reference) {
        return rgb;
    }
    let retone = DisplayRetone(
        edit,
        reference,
        loglogistic_curve(0.0, edit),
        loglogistic_curve(0.0, reference),
    );
    let positive = desaturate_negative_values(rgb);
    if Common::scene_tone_uniforms.sigmoid_power.w >= 0.5 {
        let mean = (positive.r + positive.g + positive.b) / 3.0;
        if mean <= 1e-9 {
            return positive;
        }
        return positive * (retone_display_value(mean, retone) / mean);
    }
    let per_channel = vec3<f32>(
        retone_display_value(positive.r, retone),
        retone_display_value(positive.g, retone),
        retone_display_value(positive.b, retone),
    );
    return preserve_hue_and_energy(
        positive,
        per_channel,
        pixel_channel_order(positive),
        clamp(Common::scene_tone_uniforms.sigmoid_power.z, 0.0, 1.0),
    );
}

fn desaturate_negative_values(rgb: vec3<f32>) -> vec3<f32> {
    let pixel_average = max((rgb.r + rgb.g + rgb.b) / 3.0, 0.0);
    let minimum = min(rgb.r, min(rgb.g, rgb.b));
    let saturation_factor = select(
        1.0,
        -pixel_average / (minimum - pixel_average),
        minimum < 0.0,
    );
    return vec3<f32>(pixel_average)
        + saturation_factor * (rgb - vec3<f32>(pixel_average));
}

fn pixel_channel_order(rgb: vec3<f32>) -> vec3<u32> {
    if rgb.r >= rgb.g {
        if rgb.g > rgb.b {
            return vec3<u32>(2u, 1u, 0u);
        }
        if rgb.b > rgb.r {
            return vec3<u32>(1u, 0u, 2u);
        }
        if rgb.b > rgb.g {
            return vec3<u32>(1u, 2u, 0u);
        }
        return vec3<u32>(2u, 1u, 0u);
    }
    if rgb.r >= rgb.b {
        return vec3<u32>(2u, 0u, 1u);
    }
    if rgb.b > rgb.g {
        return vec3<u32>(0u, 1u, 2u);
    }
    return vec3<u32>(0u, 2u, 1u);
}

fn preserve_hue_and_energy(
    pix_in: vec3<f32>,
    per_channel: vec3<f32>,
    order: vec3<u32>,
    hue_preservation: f32,
) -> vec3<f32> {
    let min_index = order.x;
    let mid_index = order.y;
    let max_index = order.z;
    let chroma = pix_in[max_index] - pix_in[min_index];
    let midscale = select(
        0.0,
        (pix_in[mid_index] - pix_in[min_index]) / chroma,
        chroma != 0.0,
    );
    let full_hue_correction = per_channel[min_index]
        + (per_channel[max_index] - per_channel[min_index]) * midscale;
    let naive_hue_mid = (1.0 - hue_preservation) * per_channel[mid_index]
        + hue_preservation * full_hue_correction;
    let per_channel_energy = per_channel.r + per_channel.g + per_channel.b;
    let naive_hue_energy = per_channel[min_index] + naive_hue_mid + per_channel[max_index];
    let pix_in_min_plus_mid = pix_in[min_index] + pix_in[mid_index];
    let blend_factor = select(
        0.0,
        2.0 * pix_in[min_index] / pix_in_min_plus_mid,
        pix_in_min_plus_mid != 0.0,
    );
    let energy_target = blend_factor * per_channel_energy
        + (1.0 - blend_factor) * naive_hue_energy;

    var result = per_channel;
    if naive_hue_mid <= per_channel[mid_index] {
        let corrected_mid = ((1.0 - hue_preservation) * per_channel[mid_index]
            + hue_preservation
                * (midscale * per_channel[max_index]
                    + (1.0 - midscale) * (energy_target - per_channel[max_index])))
            / (1.0 + hue_preservation * (1.0 - midscale));
        result[min_index] = energy_target - per_channel[max_index] - corrected_mid;
        result[mid_index] = corrected_mid;
        result[max_index] = per_channel[max_index];
    } else {
        let corrected_mid = ((1.0 - hue_preservation) * per_channel[mid_index]
            + hue_preservation
                * (per_channel[min_index] * (1.0 - midscale)
                    + midscale * (energy_target - per_channel[min_index])))
            / (1.0 + hue_preservation * midscale);
        result[min_index] = per_channel[min_index];
        result[mid_index] = corrected_mid;
        result[max_index] = energy_target - per_channel[min_index] - corrected_mid;
    }
    return result;
}

// migration: remove in v2.0.0, with SCENE_RENDERING_HUE_PRESERVING.
// The share of the white target where the per-channel curve's shoulder begins
// for sigmoid_path_to_white.
const SIGMOID_PATH_TO_WHITE_START: f32 = 0.8;

// migration: remove in v2.0.0, with SCENE_RENDERING_HUE_PRESERVING.
// Per-channel compression caps a colour's brightest channel at the white target
// and leaves the others, so a bright saturated colour, such as the reflection of
// a blue neon tube, stops brightening once that channel reaches the shoulder: it
// renders darker than a grey of the same scene luminance, and as one flat patch
// however bright it was. Where the brightest display channel lies in the
// shoulder, white is added until the display luminance reaches the curve's
// response to the scene luminance, so such colours roll off towards white, the
// path a camera rendering takes. Adding white keeps the RGB hue. The weight rises
// smoothly from the start of the shoulder, and colours below it keep darktable's
// per-channel rendering exactly. `scene` is the curve's non-negative input and
// `display` its per-channel output, both linear Rec.2020.
fn sigmoid_path_to_white(scene: vec3<f32>, display: vec3<f32>) -> vec3<f32> {
    let white_target = Common::scene_tone_uniforms.sigmoid_curve.x;
    let brightest = max(display.r, max(display.g, display.b));
    let weight = smoothstep(SIGMOID_PATH_TO_WHITE_START * white_target, white_target, brightest);
    if weight <= 0.0 {
        return display;
    }
    let target_luminance = generalized_loglogistic_sigmoid(dot(scene, Common::LUMA));
    let luminance = dot(display, Common::LUMA);
    let headroom = white_target - luminance;
    if target_luminance <= luminance || headroom <= 0.0 {
        return display;
    }
    let amount = clamp(weight * (target_luminance - luminance) / headroom, 0.0, 1.0);
    return display + amount * (vec3<f32>(white_target) - display);
}

// Rec.2020 to the rendering primaries of darktable's sigmoid and back, computed
// as `_calculate_adjusted_primaries` (src/iop/sigmoid.c) and
// `dt_rotate_and_scale_primary` (src/common/custom_primaries.c) do from the
// "smooth" preset: red, green and blue moved 10, 10 and 15% of the way from the
// gamut's edge to D65 and turned by 2, -1 and -3 degrees. The way back restores
// the purity in full ("recover purity" 100%), so colours the curve does not
// compress stay as they are; the two matrices are each other's inverse. The
// method is Troy Sobotka's AgX. Columns first; greys map to themselves.
const REC2020_TO_RENDERING_PRIMARIES: mat3x3<f32> = mat3x3<f32>(
    vec3<f32>(0.88902602, 0.05659377, 0.02913365),
    vec3<f32>(0.04235268, 0.81464028, 0.02511881),
    vec3<f32>(0.06862130, 0.12876595, 0.94574753),
);
const RENDERING_PRIMARIES_TO_REC2020: mat3x3<f32> = mat3x3<f32>(
    vec3<f32>(1.13085996, -0.07336347, -0.03288751),
    vec3<f32>(-0.05649993, 1.23637616, -0.03109736),
    vec3<f32>(-0.07436003, -0.16301269, 1.06398487),
);

// darktable's per-channel sigmoid with the primaries above and hue preservation
// 0, as its "smooth" preset has it. A pure colour reaches the curve with a share
// of every channel, so however bright and pure it is, it blends into white:
// blue LED light passes through violet, as in camera renderings, where the curve
// in Rec.2020 would hold one channel at its limit and leave a flat patch. Pure
// bright colours can leave with a channel slightly below 0 or above the white
// target, as in darktable; the output's gamut compression brings them in.
fn sigmoid_per_channel(rgb: vec3<f32>) -> vec3<f32> {
    let scene = REC2020_TO_RENDERING_PRIMARIES * desaturate_negative_values(rgb);
    let per_channel = vec3<f32>(
        generalized_loglogistic_sigmoid(scene.r),
        generalized_loglogistic_sigmoid(scene.g),
        generalized_loglogistic_sigmoid(scene.b),
    );
    return RENDERING_PRIMARIES_TO_REC2020 * per_channel;
}

// migration: remove in v2.0.0, with SCENE_RENDERING_HUE_PRESERVING. The
// per-channel sigmoid of v1.6.1 and earlier.
fn hue_preserving_sigmoid(rgb: vec3<f32>) -> vec3<f32> {
    let positive = desaturate_negative_values(rgb);
    let per_channel = vec3<f32>(
        generalized_loglogistic_sigmoid(positive.r),
        generalized_loglogistic_sigmoid(positive.g),
        generalized_loglogistic_sigmoid(positive.b),
    );
    let order = pixel_channel_order(positive);
    let hue_preserved = preserve_hue_and_energy(
        positive,
        per_channel,
        order,
        clamp(Common::scene_tone_uniforms.sigmoid_power.z, 0.0, 1.0),
    );
    return sigmoid_path_to_white(positive, hue_preserved);
}

fn sigmoid_rgb_ratio(rgb: vec3<f32>) -> vec3<f32> {
    let white_target = Common::scene_tone_uniforms.sigmoid_curve.x;
    let black_target = Common::scene_tone_uniforms.sigmoid_curve.y;
    let positive = desaturate_negative_values(rgb);
    let luma = (positive.r + positive.g + positive.b) / 3.0;
    let mapped_luma = generalized_loglogistic_sigmoid(luma);

    var pre_out = vec3<f32>(mapped_luma);
    if luma > 1e-9 {
        pre_out = positive * (mapped_luma / luma);
    }

    let pixel_min = min(pre_out.r, min(pre_out.g, pre_out.b));
    let pixel_max = max(pre_out.r, max(pre_out.g, pre_out.b));
    let epsilon = 1e-6;
    let display_border_vs_chroma_white =
        (white_target - mapped_luma) / (pixel_max - mapped_luma + epsilon);
    let display_border_vs_chroma_black =
        (black_target - mapped_luma) / (pixel_min - mapped_luma - epsilon);
    let display_border_vs_chroma = min(
        display_border_vs_chroma_white,
        display_border_vs_chroma_black,
    );
    let chroma_vs_mapping_border =
        (mapped_luma - pixel_min) / (mapped_luma + epsilon);
    let pixel_chroma_adjustment = 1.0
        / (chroma_vs_mapping_border * display_border_vs_chroma + epsilon);
    let hyperbolic_chroma = 2.0 * chroma_vs_mapping_border
        / (1.0 - chroma_vs_mapping_border * chroma_vs_mapping_border + epsilon)
        * pixel_chroma_adjustment;
    let hyperbolic_z = sqrt(hyperbolic_chroma * hyperbolic_chroma + 1.0);
    let chroma_factor = hyperbolic_chroma / (1.0 + hyperbolic_z)
        * display_border_vs_chroma;
    return vec3<f32>(mapped_luma)
        + chroma_factor * (pre_out - vec3<f32>(mapped_luma));
}

fn darktable_sigmoid(rgb: vec3<f32>) -> vec3<f32> {
    if Common::scene_tone_uniforms.sigmoid_power.w >= 0.5 {
        return sigmoid_rgb_ratio(rgb);
    }
    // migration: remove in v2.0.0, with SCENE_RENDERING_HUE_PRESERVING.
    if Common::camera_uniforms.scene_rendering == Common::SCENE_RENDERING_HUE_PRESERVING {
        return hue_preserving_sigmoid(rgb);
    }
    return sigmoid_per_channel(rgb);
}

fn apply_sigmoid_view_transform(scene_rgb: vec3<f32>) -> vec3<f32> {
    return darktable_sigmoid(scene_rgb);
}
