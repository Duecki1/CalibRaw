#import calibraw::common as Common

fn cam_to_working(rgb: vec3<f32>) -> vec3<f32> {
    let r = dot(Common::camera_uniforms.cam_to_srgb_0_field.xyz, rgb);
    let g = dot(Common::camera_uniforms.cam_to_srgb_1_field.xyz, rgb);
    let b = dot(Common::camera_uniforms.cam_to_srgb_2_field.xyz, rgb);
    return vec3<f32>(r, g, b);
}

// Scene gamut compression, after ACES Reference Gamut Compression. Camera
// matrices put narrow-band light (LEDs, neon, lasers) outside Rec.2020, with
// negative channels and sometimes negative luminance. The OKLab compression
// used by later stages keeps lightness, so such pixels would turn black, and
// noise around zero lightness would flip their hue.
//
// Each channel's distance from the largest channel, d = (max - c) / max, is 0
// on the neutral axis, 1 on the Rec.2020 boundary and above 1 outside it.
// A colour whose distances all lie within SCENE_GAMUT_THRESHOLD is kept
// bit-exact. A larger distance follows t + s·x / (1 + x³)^(1/3) with s = 1 - t
// and x = (d - t) / s: the slope is 1 at the threshold and the curve approaches
// the boundary without reaching it. The smallest channel, which has the largest
// distance, takes the curve's value, so any pixel with a positive channel leaves
// with no negative channel. The largest channel is kept, which preserves
// brightness, and the mapping is scale invariant, so HDR values above 1 compress
// the same way.
//
// The middle channel sets the hue. On its own curve, as ACES moves it, it stays
// behind while the smallest channel rises, which turns violet LED light blue.
// Scaled by the smallest channel's ratio, which moves the colour straight
// towards the grey of its largest channel as compress_display_distances_srgb
// does, it turns the same light purple. SCENE_GAMUT_STRAIGHT_SHARE is how far
// it goes from the first to the second. Measured (2026-12) on the out-of-gamut
// pixels of 16 photos of four LED-lit scenes (Canon) against the cameras' own
// JPEGs: the median CIELAB hue error, averaged over the scenes, is 2.6° at 0,
// 1.8° at 0.3 and 5.0° at 1, and the mean CIELAB distance is lowest at 0.3.
const SCENE_GAMUT_THRESHOLD: f32 = 0.8;
const SCENE_GAMUT_STRAIGHT_SHARE: f32 = 0.3;
// Distances this far past the threshold already map to the boundary in f32;
// the cap keeps x³ finite for pixels whose largest channel is nearly zero.
const SCENE_GAMUT_MAX_EXCESS: f32 = 1.0e4;

fn compress_scene_gamut(rgb: vec3<f32>) -> vec3<f32> {
    let achromatic = max(rgb.r, max(rgb.g, rgb.b));
    // Without a positive channel there is no light to keep; leave sensor
    // noise below black as it was.
    if achromatic <= 0.0 {
        return rgb;
    }
    let distance_from_neutral = (achromatic - rgb) / achromatic;
    let farthest = max(
        distance_from_neutral.r,
        max(distance_from_neutral.g, distance_from_neutral.b),
    );
    if farthest <= SCENE_GAMUT_THRESHOLD {
        return rgb;
    }
    let span = 1.0 - SCENE_GAMUT_THRESHOLD;
    let excess = clamp(
        (distance_from_neutral - SCENE_GAMUT_THRESHOLD) / span,
        vec3<f32>(0.0),
        vec3<f32>(SCENE_GAMUT_MAX_EXCESS),
    );
    let curved = SCENE_GAMUT_THRESHOLD
        + span * excess / pow(1.0 + excess * excess * excess, vec3<f32>(1.0 / 3.0));
    let own = select(
        distance_from_neutral,
        curved,
        distance_from_neutral > vec3<f32>(SCENE_GAMUT_THRESHOLD),
    );
    // The farthest channel's curve value over its distance, above the threshold.
    let ratio = max(own.r, max(own.g, own.b)) / farthest;
    // Rounding must not carry the farthest channel past the boundary.
    let compressed = min(
        mix(own, ratio * distance_from_neutral, SCENE_GAMUT_STRAIGHT_SHARE),
        vec3<f32>(1.0),
    );
    return achromatic - compressed * achromatic;
}

/// Distance between two hues in turns ([0, 1)), wrapping around 1.
fn circular_hue_distance(a: f32, b: f32) -> f32 {
    let d = abs(a - b);
    return min(d, 1.0 - d);
}

fn signed_cuberoot(value: f32) -> f32 {
    return sign(value) * pow(abs(value), 1.0 / 3.0);
}

fn linear_srgb_to_oklab(rgb: vec3<f32>) -> vec3<f32> {
    let lms = mat3x3<f32>(
        vec3<f32>(0.41222147, 0.21190350, 0.08830246),
        vec3<f32>(0.53633254, 0.68069955, 0.28171884),
        vec3<f32>(0.05144599, 0.10739696, 0.62997870),
    ) * rgb;
    let root = vec3<f32>(
        signed_cuberoot(lms.x),
        signed_cuberoot(lms.y),
        signed_cuberoot(lms.z),
    );
    return mat3x3<f32>(
        vec3<f32>( 0.21045426,  1.97799850,  0.02590404),
        vec3<f32>( 0.79361779, -2.42859221,  0.78277177),
        vec3<f32>(-0.00407205,  0.45059371, -0.80867577),
    ) * root;
}

fn oklab_to_linear_srgb(lab: vec3<f32>) -> vec3<f32> {
    let root = mat3x3<f32>(
        vec3<f32>(1.0, 1.0, 1.0),
        vec3<f32>(0.39633778, -0.10556135, -0.08948418),
        vec3<f32>(0.21580376, -0.06385417, -1.29148555),
    ) * lab;
    let lms = root * root * root;
    return mat3x3<f32>(
        vec3<f32>( 4.07674166, -1.26843800, -0.00419609),
        vec3<f32>(-3.30771159,  2.60975740, -0.70341861),
        vec3<f32>( 0.23096993, -0.34131940,  1.70761470),
    ) * lms;
}

fn rec2020_from_oklab(lab: vec3<f32>) -> vec3<f32> {
    return Common::SRGB_TO_REC2020 * oklab_to_linear_srgb(lab);
}

fn rec2020_to_oklab(rgb: vec3<f32>) -> vec3<f32> {
    return linear_srgb_to_oklab(Common::REC2020_TO_SRGB * rgb);
}

fn rgb_is_nonnegative(rgb: vec3<f32>) -> bool {
    return min(rgb.r, min(rgb.g, rgb.b)) >= -1e-7;
}

fn perceptual_soft_chroma(requested: f32, boundary: f32) -> f32 {
    if boundary <= 1e-8 {
        return 0.0;
    }
    let chroma = max(requested, 0.0);
    let knee = boundary * 0.90;
    if chroma <= knee {
        return chroma;
    }
    let span = max(boundary - knee, 1e-8);
    return min(knee + span * (1.0 - exp(-(chroma - knee) / span)), boundary * 0.99995);
}

fn rec2020_nonnegative_boundary(lightness: f32, hue: vec2<f32>, requested: f32) -> f32 {
    var low = 0.0;
    var high = max(requested, 0.04);
    for (var iteration = 0; iteration < 8; iteration = iteration + 1) {
        let probe = rec2020_from_oklab(vec3<f32>(max(lightness, 0.0), hue * high));
        if rgb_is_nonnegative(probe) {
            low = high;
            high = high * 2.0;
        }
    }
    for (var iteration = 0; iteration < 11; iteration = iteration + 1) {
        let middle = 0.5 * (low + high);
        let probe = rec2020_from_oklab(vec3<f32>(max(lightness, 0.0), hue * middle));
        if rgb_is_nonnegative(probe) {
            low = middle;
        } else {
            high = middle;
        }
    }
    return low;
}

fn perceptual_rec2020_from_oklab_nonnegative(
    lightness: f32,
    hue: vec2<f32>,
    requested_chroma: f32,
) -> vec3<f32> {
    let l = max(lightness, 0.0);
    let hue_length = length(hue);
    if requested_chroma <= 1e-9 || hue_length <= 1e-9 {
        return rec2020_from_oklab(vec3<f32>(l, vec2<f32>(0.0)));
    }
    let direction = hue / hue_length;
    let candidate = rec2020_from_oklab(vec3<f32>(l, direction * requested_chroma));

    let knee_probe = rec2020_from_oklab(
        vec3<f32>(l, direction * (requested_chroma / 0.90)),
    );
    if rgb_is_nonnegative(candidate) && rgb_is_nonnegative(knee_probe) {
        return candidate;
    }

    let boundary = rec2020_nonnegative_boundary(l, direction, requested_chroma);
    let chroma = perceptual_soft_chroma(requested_chroma, boundary);
    return rec2020_from_oklab(vec3<f32>(l, direction * chroma));
}

fn perceptual_gamut_compress_nonnegative_rec2020(rgb: vec3<f32>) -> vec3<f32> {
    let lab = rec2020_to_oklab(rgb);
    let chroma = length(lab.yz);
    if chroma <= 1e-9 {
        return rec2020_from_oklab(vec3<f32>(max(lab.x, 0.0), vec2<f32>(0.0)));
    }
    let l = max(lab.x, 0.0);
    let hue = lab.yz / chroma;
    let knee_probe = rec2020_from_oklab(vec3<f32>(l, hue * (chroma / 0.90)));
    if lab.x >= 0.0 && rgb_is_nonnegative(rgb) && rgb_is_nonnegative(knee_probe) {
        return rgb;
    }
    return perceptual_rec2020_from_oklab_nonnegative(l, hue, chroma);
}

// Display gamut compression of linear sRGB into the sRGB cube, for encoding
// display-linear colour (Profile::apply_output_encoding). Mirrors
// display_linear_rec2020_to_srgb in color_profile.rs.
//
// Colours brighter than the cube first keep their OKLab lightness and hue
// while chroma rolls off towards it (compress_display_brightness_srgb). Their
// out-of-gamut chroma then follows the curve of ACES Reference Gamut
// Compression: each channel's distance from the largest, d = (max - c) / max,
// is 0 on the neutral axis and 1 on the boundary. Distances up to
// DISPLAY_GAMUT_THRESHOLD are kept exactly; larger ones follow
// t + s·x / (1 + x³)^(1/3) with x = (d - t) / s, where s takes the channel's
// SRGB_GAMUT_REACH to 1. Every distance is then scaled by the smallest ratio
// any channel's curve asks for, so the colour moves straight towards the grey
// of its largest channel, as when white light is added, and keeps its
// dominant wavelength; all of Rec.2020 lands inside sRGB in saturation order.
// Moving each channel by its own curve, as ACES does, turns cyan, azure and
// green by up to 23° of OKLab hue. A map at constant OKLab hue is
// ill-conditioned at the cube's corners: next to sRGB blue its largest chroma
// at a given lightness halves within 5° of hue, so noise around a neon blue's
// hue flips pixels between saturated blue and dull teal. Lines to the grey
// meet the cube's faces without corners, and Rec.2020 blue renders at sRGB
// blue's hue. Brightness comes first because it reads the lightness, which
// lifting a negative channel would raise, whitening bright saturated light;
// the distance compression never raises the largest channel.
const DISPLAY_GAMUT_THRESHOLD: f32 = 0.9;
// How far non-negative Rec.2020 reaches outside sRGB in each channel: the
// largest distance any Rec.2020 colour has there (gamut_reach in
// color_profile.rs, for Rec.2020 to linear sRGB).
const SRGB_GAMUT_REACH: vec3<f32> = vec3<f32>(1.5938696, 1.0874998, 1.1165758);
// Distances this far past the threshold already map to the limit in f32; the
// cap keeps x³ finite for pixels whose largest channel is nearly zero.
const DISPLAY_GAMUT_MAX_EXCESS: f32 = 1.0e4;

fn compress_display_distances_srgb(rgb: vec3<f32>) -> vec3<f32> {
    let achromatic = max(rgb.r, max(rgb.g, rgb.b));
    // Without a positive channel there is no colour to keep.
    if achromatic <= 0.0 {
        return rgb;
    }
    let distance = (achromatic - rgb) / achromatic;
    let threshold = DISPLAY_GAMUT_THRESHOLD;
    // Solving t + span / (1 + (span / s)³)^(1/3) = 1 for s, span = reach - t.
    let span = SRGB_GAMUT_REACH - threshold;
    let scale = span / pow(pow(span / (1.0 - threshold), vec3<f32>(3.0)) - 1.0, vec3<f32>(1.0 / 3.0));
    let excess = clamp(
        (distance - threshold) / scale,
        vec3<f32>(0.0),
        vec3<f32>(DISPLAY_GAMUT_MAX_EXCESS),
    );
    let compressed = threshold + scale * excess / pow(1.0 + excess * excess * excess, vec3<f32>(1.0 / 3.0));
    // Distances above the threshold are above 0, so the ratio is finite.
    let ratio = select(vec3<f32>(1.0), compressed / distance, distance > vec3<f32>(threshold));
    let factor = min(ratio.r, min(ratio.g, ratio.b));
    if factor >= 1.0 {
        return rgb;
    }
    return vec3<f32>(achromatic) - factor * distance * achromatic;
}

// Whether no channel exceeds 1. Negative channels are
// compress_display_distances_srgb's concern; the encoder clamps what is left.
fn rgb_fits_display(rgb: vec3<f32>) -> bool {
    return max(rgb.r, max(rgb.g, rgb.b)) <= 1.0000001;
}

// The chroma at `lightness` and `hue` where a colour stops fitting the cube,
// by bisection below `knee_chroma`: only colours whose knee probe does not fit
// are compressed, so the boundary lies below it. The grey always fits.
fn display_brightness_boundary_srgb(lightness: f32, hue: vec2<f32>, knee_chroma: f32) -> f32 {
    var low = 0.0;
    var high = knee_chroma;
    for (var iteration = 0; iteration < 12; iteration = iteration + 1) {
        let middle = 0.5 * (low + high);
        let probe = oklab_to_linear_srgb(vec3<f32>(lightness, hue * middle));
        if rgb_fits_display(probe) {
            low = middle;
        } else {
            high = middle;
        }
    }
    return low;
}

// Colours brighter than the cube (a channel above 1) keep their OKLab
// lightness (clamped to [0, 1]) and hue while their chroma rolls off softly
// towards it from a knee at 0.90 of the boundary; colours that fit with room
// to spare up to the knee are returned unchanged. Negative channels are left
// to compress_display_distances_srgb.
fn compress_display_brightness_srgb(rgb: vec3<f32>) -> vec3<f32> {
    let lab = linear_srgb_to_oklab(rgb);
    let l = clamp(lab.x, 0.0, 1.0);
    let chroma = length(lab.yz);
    if chroma <= 1e-9 {
        return oklab_to_linear_srgb(vec3<f32>(l, vec2<f32>(0.0)));
    }
    let hue = lab.yz / chroma;
    let knee_chroma = chroma / 0.90;
    let knee_probe = oklab_to_linear_srgb(vec3<f32>(l, hue * knee_chroma));
    if abs(l - lab.x) <= 1e-7 && rgb_fits_display(rgb) && rgb_fits_display(knee_probe) {
        return rgb;
    }
    let boundary = display_brightness_boundary_srgb(l, hue, knee_chroma);
    let compressed = perceptual_soft_chroma(chroma, boundary);
    return oklab_to_linear_srgb(vec3<f32>(l, hue * compressed));
}

fn compress_display_gamut_srgb(rgb: vec3<f32>) -> vec3<f32> {
    return compress_display_distances_srgb(compress_display_brightness_srgb(rgb));
}

// Match map_developed_rgb in output_color.rs. Already-developed pixels
// keep the full sRGB cube. Across the next 10% outside each boundary,
// blend in the scene mapping in linear light to avoid a jump at the edge.
fn compress_developed_srgb(rgb: vec3<f32>) -> vec3<f32> {
    let peak = max(rgb.r, max(rgb.g, rgb.b));
    let low = min(rgb.r, min(rgb.g, rgb.b));
    if peak <= 0.0 || (low >= 0.0 && peak <= 1.0) {
        return rgb;
    }
    let excess = max(peak - 1.0, -low / peak);
    let mapped = compress_display_gamut_srgb(rgb);
    if excess >= 0.1 {
        return mapped;
    }
    let clipped = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    return mix(clipped, mapped, smoothstep(0.0, 0.1, excess));
}

fn gamut_project_nonnegative(rgb: vec3<f32>, lightness: f32) -> vec3<f32> {
    let neutral_value = max(lightness, 0.0);
    let neutral = vec3<f32>(neutral_value);
    let chroma = rgb - neutral;
    var scale = 1.0;
    if chroma.r < 0.0 { scale = min(scale, neutral_value / max(-chroma.r, 1e-20)); }
    if chroma.g < 0.0 { scale = min(scale, neutral_value / max(-chroma.g, 1e-20)); }
    if chroma.b < 0.0 { scale = min(scale, neutral_value / max(-chroma.b, 1e-20)); }
    return neutral + chroma * clamp(scale, 0.0, 1.0);
}

fn gamut_project_nonnegative_rec2020(rgb: vec3<f32>) -> vec3<f32> {
    if rgb_is_nonnegative(rgb) {
        return rgb;
    }
    return perceptual_gamut_compress_nonnegative_rec2020(rgb);
}

fn map_negative_gamut(rgb: vec3<f32>) -> vec3<f32> {
    return gamut_project_nonnegative_rec2020(rgb);
}

fn srgb_oetf(c: vec3<f32>) -> vec3<f32> {
    let magnitude = abs(c);
    let lo = c * 12.92;
    let hi = sign(c) * (1.055 * pow(magnitude, vec3<f32>(1.0 / 2.4)) - 0.055);
    let cutoff = step(vec3<f32>(0.0031308), magnitude);
    return mix(lo, hi, cutoff);
}

// Inverse of srgb_oetf, odd-extended to negative values the same way.
fn srgb_eotf(c: vec3<f32>) -> vec3<f32> {
    let magnitude = abs(c);
    let lo = c / 12.92;
    let hi = sign(c) * pow((magnitude + 0.055) / 1.055, vec3<f32>(2.4));
    let cutoff = step(vec3<f32>(0.04045), magnitude);
    return mix(lo, hi, cutoff);
}
