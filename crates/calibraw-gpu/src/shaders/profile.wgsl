#import calibraw::common as Common
#import calibraw::color as Color

@group(0) @binding(20) var<storage, read> profile_data: array<vec4<f32>>;

// Linear Rec.2020 (D65) to the DNG SDK's ProPhoto RGB, Bradford-adapted to
// the DNG PCS white (x = 0.3457, y = 0.3585). White maps to white exactly.
const REC2020_TO_PROPHOTO: mat3x3<f32> = mat3x3<f32>(
    vec3<f32>( 0.83515571,  0.05412894, -0.00234204),
    vec3<f32>( 0.04884459,  0.92884833,  0.03633215),
    vec3<f32>( 0.11599970,  0.01702272,  0.96600989),
);

const PROPHOTO_TO_REC2020: mat3x3<f32> = mat3x3<f32>(
    vec3<f32>( 1.20070939, -0.07007339,  0.00554655),
    vec3<f32>(-0.05754065,  1.08070269, -0.04078532),
    vec3<f32>(-0.14316875, -0.01062930,  1.03523876),
);

// Rec.2020 luminance expressed on ProPhoto components.
const PROPHOTO_LUMA: vec3<f32> = vec3<f32>(0.26824590, 0.71517979, 0.01657431);

fn profile_srgb_encode_value(value: f32) -> f32 {
    let magnitude = abs(value);
    if magnitude >= 1.0 {
        return sign(value);
    }
    let encoded = select(
        12.92 * magnitude,
        1.055 * pow(magnitude, 1.0 / 2.4) - 0.055,
        magnitude > 0.0031308,
    );
    return sign(value) * encoded;
}

fn profile_srgb_decode_value(value: f32) -> f32 {
    let magnitude = abs(value);
    let decoded = select(
        magnitude / 12.92,
        pow((magnitude + 0.055) / 1.055, 2.4),
        magnitude > 0.04045,
    );
    return sign(value) * decoded;
}

fn profile_rgb_to_hsv(rgb: vec3<f32>) -> vec3<f32> {
    let hi = max(rgb.r, max(rgb.g, rgb.b));
    let lo = min(rgb.r, min(rgb.g, rgb.b));
    let delta = hi - lo;
    var hue = 0.0;
    if delta > 1e-10 {
        if hi == rgb.r {
            hue = (rgb.g - rgb.b) / delta;
        } else if hi == rgb.g {
            hue = 2.0 + (rgb.b - rgb.r) / delta;
        } else {
            hue = 4.0 + (rgb.r - rgb.g) / delta;
        }
        hue = fract(hue / 6.0 + 1.0);
    }
    let saturation = select(0.0, delta / hi, hi > 1e-10);
    return vec3<f32>(hue, saturation, hi);
}

fn profile_hsv_to_rgb(hsv: vec3<f32>) -> vec3<f32> {
    let h = fract(hsv.x) * 6.0;
    let sector = i32(floor(h));
    let f = h - floor(h);
    let p = hsv.z * (1.0 - hsv.y);
    let q = hsv.z * (1.0 - hsv.y * f);
    let t = hsv.z * (1.0 - hsv.y * (1.0 - f));
    // Comparisons, not `switch` (see common.wgsl).
    if sector == 0 { return vec3<f32>(hsv.z, t, p); }
    if sector == 1 { return vec3<f32>(q, hsv.z, p); }
    if sector == 2 { return vec3<f32>(p, hsv.z, t); }
    if sector == 3 { return vec3<f32>(p, q, hsv.z); }
    if sector == 4 { return vec3<f32>(t, p, hsv.z); }
    return vec3<f32>(hsv.z, p, q);
}

fn profile_map_index(map_info: vec4<u32>, h: u32, s: u32, v: u32) -> u32 {
    return map_info.w + (v * map_info.x + h) * map_info.y + s;
}

fn profile_map_fetch(map_info: vec4<u32>, h: u32, s: u32, v: u32) -> vec3<f32> {
    return profile_data[profile_map_index(map_info, h, s, v)].xyz;
}

// Bilinearly samples the residual log-chroma `(u, v) = (ln(L_R/L_G), ln(L_B/L_G))`
// in linear sRGB from the spatial white-balance grid stored at the tail of
// `profile_data` (`Common::camera_uniforms.local_wb_map = (w, h, offset, 0)`).
// `full_uv` is in [0, 1]^2 over the whole image; cell centers sit at (i + 0.5)/N.
fn sample_local_wb_uv(full_uv: vec2<f32>) -> vec2<f32> {
    let info = Common::camera_uniforms.local_wb_map;
    let width = info.x;
    let height = info.y;
    let offset = info.z;
    let grid_pos = full_uv * vec2<f32>(f32(width), f32(height)) - vec2<f32>(0.5);
    let max_coord = vec2<f32>(f32(width - 1u), f32(height - 1u));
    let clamped = clamp(grid_pos, vec2<f32>(0.0), max_coord);
    let base = vec2<u32>(floor(clamped));
    let next = min(base + vec2<u32>(1u), vec2<u32>(width - 1u, height - 1u));
    let frac = clamped - vec2<f32>(base);
    let c00 = profile_data[offset + base.y * width + base.x].xy;
    let c10 = profile_data[offset + base.y * width + next.x].xy;
    let c01 = profile_data[offset + next.y * width + base.x].xy;
    let c11 = profile_data[offset + next.y * width + next.x].xy;
    return mix(mix(c00, c10, frac.x), mix(c01, c11, frac.x), frac.y);
}

fn profile_map_sample(map_info: vec4<u32>, hsv: vec3<f32>) -> vec3<f32> {
    let hue_count = max(map_info.x, 1u);
    let saturation_count = max(map_info.y, 2u);
    let value_count = max(map_info.z, 1u);

    let hue_position = fract(hsv.x) * f32(hue_count);
    let hue_floor = floor(hue_position);
    let h0 = u32(hue_floor) % hue_count;
    let h1 = (h0 + 1u) % hue_count;
    let hf = hue_position - hue_floor;

    let saturation_position = clamp(hsv.y, 0.0, 1.0) * f32(saturation_count - 1u);
    let s0 = u32(floor(saturation_position));
    let s1 = min(s0 + 1u, saturation_count - 1u);
    let sf = saturation_position - f32(s0);

    let value_position = clamp(hsv.z, 0.0, 1.0) * f32(value_count - 1u);
    let v0 = u32(floor(value_position));
    let v1 = min(v0 + 1u, value_count - 1u);
    let vf = value_position - f32(v0);

    let c000 = profile_map_fetch(map_info, h0, s0, v0);
    let c100 = profile_map_fetch(map_info, h1, s0, v0);
    let c010 = profile_map_fetch(map_info, h0, s1, v0);
    let c110 = profile_map_fetch(map_info, h1, s1, v0);
    let c001 = profile_map_fetch(map_info, h0, s0, v1);
    let c101 = profile_map_fetch(map_info, h1, s0, v1);
    let c011 = profile_map_fetch(map_info, h0, s1, v1);
    let c111 = profile_map_fetch(map_info, h1, s1, v1);

    let low_s0 = mix(c000, c100, hf);
    let low_s1 = mix(c010, c110, hf);
    let high_s0 = mix(c001, c101, hf);
    let high_s1 = mix(c011, c111, hf);
    return mix(mix(low_s0, low_s1, sf), mix(high_s0, high_s1, sf), vf);
}

fn apply_profile_hsv_map(rgb_rec2020: vec3<f32>, map_info: vec4<u32>, encoding: u32) -> vec3<f32> {
    if map_info.x == 0u || map_info.y == 0u || map_info.z == 0u {
        return rgb_rec2020;
    }
    let profile_signed = REC2020_TO_PROPHOTO * rgb_rec2020;
    let profile_linear = Color::gamut_project_nonnegative(profile_signed, dot(profile_signed, PROPHOTO_LUMA));
    let profile_headroom = max(
        1.0,
        max(profile_linear.r, max(profile_linear.g, profile_linear.b)),
    );
    let profile_rgb = profile_linear / profile_headroom;
    var hsv = profile_rgb_to_hsv(profile_rgb);

    let encode_value = encoding == 1u && map_info.z > 1u;
    if encode_value {
        hsv.z = profile_srgb_encode_value(hsv.z);
    }
    let adjustment = profile_map_sample(map_info, hsv);
    hsv.x = fract(hsv.x + adjustment.x / 360.0 + 1.0);
    hsv.y = clamp(hsv.y * adjustment.y, 0.0, 1.0);
    hsv.z = clamp(hsv.z * adjustment.z, 0.0, 1.0);
    if encode_value {
        hsv.z = profile_srgb_decode_value(hsv.z);
    }
    return PROPHOTO_TO_REC2020 * profile_hsv_to_rgb(hsv) * profile_headroom;
}

fn apply_profile_hue_sat(rgb: vec3<f32>) -> vec3<f32> {
    let second = bitcast<vec4<u32>>(profile_data[0]);
    if second.x == 0u || second.y == 0u || second.z == 0u {
        return apply_profile_hsv_map(rgb, Common::camera_uniforms.profile_hue_sat, Common::camera_uniforms.profile_flags.x);
    }

    let profile_signed = REC2020_TO_PROPHOTO * rgb;
    let profile_linear = Color::gamut_project_nonnegative(profile_signed, dot(profile_signed, PROPHOTO_LUMA));
    let profile_headroom = max(
        1.0,
        max(profile_linear.r, max(profile_linear.g, profile_linear.b)),
    );
    let profile_rgb = profile_linear / profile_headroom;
    var hsv = profile_rgb_to_hsv(profile_rgb);
    let encode_value = Common::camera_uniforms.profile_flags.x == 1u
        && (Common::camera_uniforms.profile_hue_sat.z > 1u || second.z > 1u);
    if encode_value {
        hsv.z = profile_srgb_encode_value(hsv.z);
    }
    let weight = clamp(bitcast<f32>(Common::camera_uniforms.profile_flags.w), 0.0, 1.0);
    let adjustment = mix(
        profile_map_sample(Common::camera_uniforms.profile_hue_sat, hsv),
        profile_map_sample(second, hsv),
        weight,
    );
    hsv.x = fract(hsv.x + adjustment.x / 360.0 + 1.0);
    hsv.y = clamp(hsv.y * adjustment.y, 0.0, 1.0);
    hsv.z = clamp(hsv.z * adjustment.z, 0.0, 1.0);
    if encode_value {
        hsv.z = profile_srgb_decode_value(hsv.z);
    }
    return PROPHOTO_TO_REC2020 * profile_hsv_to_rgb(hsv) * profile_headroom;
}

fn apply_camera_characterization(rgb: vec3<f32>) -> vec3<f32> {
    return apply_profile_hue_sat(rgb);
}

fn apply_optional_profile_look(rgb: vec3<f32>) -> vec3<f32> {
    return apply_profile_hsv_map(rgb, Common::camera_uniforms.profile_look, Common::camera_uniforms.profile_flags.y);
}

// The camera profile's tone curve (the DCP's ProfileToneCurve) at `x`: linear
// ProPhoto values in [0, 1] to linear display values in [0, 1]. Rust samples
// the curve's cubic spline at `profile_tone.x` evenly spaced inputs from 0 to
// 1, stored from `profile_tone.y` in `profile_data` (ProfileGpuData), and a
// value between samples is interpolated linearly. Inputs outside [0, 1] take
// the end samples. Without a curve it is the identity.
fn profile_tone_curve_value(x: f32) -> f32 {
    let size = Common::camera_uniforms.profile_tone.x;
    if size < 2u {
        return x;
    }
    let offset = Common::camera_uniforms.profile_tone.y;
    let last = size - 1u;
    let position = clamp(x, 0.0, 1.0) * f32(last);
    let low = min(u32(position), last - 1u);
    return mix(
        profile_data[offset + low].x,
        profile_data[offset + low + 1u].x,
        position - f32(low),
    );
}

// The scene value where the profile tone's shoulder begins. Scene value 1 is
// the RAW's white point at the profile's exposure, the end of the curve's
// domain; exposure and highlight reconstruction lift highlights above it.
const PROFILE_TONE_SHOULDER_START: f32 = 0.8;

// Compresses a non-negative scene value into the curve's domain: the identity
// up to PROFILE_TONE_SHOULDER_START, then an exponential approach to 1 that
// leaves the start at slope 1, so highlights above the white point roll into
// the top of the curve instead of clipping at it.
fn profile_tone_shoulder(value: f32) -> f32 {
    if value <= PROFILE_TONE_SHOULDER_START {
        return value;
    }
    let room = 1.0 - PROFILE_TONE_SHOULDER_START;
    return 1.0 - room * exp(-(value - PROFILE_TONE_SHOULDER_START) / room);
}

// The display value of a scene value through the shoulder and the profile's
// tone curve. Values at or below 0 take the curve's value at 0.
fn profile_tone_value(value: f32) -> f32 {
    return profile_tone_curve_value(profile_tone_shoulder(max(value, 0.0)));
}

// Display-linear Rec.2020 to sRGB, matching OutputTransform::transform_rgb.
// The standalone export finisher has no camera uniforms, so its caller
// supplies the same source classification as the preview.
fn apply_output_encoding(rgb: vec3<f32>, developed: bool) -> vec3<f32> {
    let output_linear = Common::REC2020_TO_SRGB * rgb;
    var mapped: vec3<f32>;
    if developed {
        mapped = Color::compress_developed_srgb(output_linear);
    } else {
        mapped = Color::compress_display_gamut_srgb(output_linear);
    }
    return clamp(Color::srgb_oetf(mapped), vec3<f32>(0.0), vec3<f32>(1.0));
}
