// Noise reduction of masks (the Luminance and Color sliders of a mask's Detail
// card), on top of the photo's own, which the RAW stage applied to the scene.
//
// Four à-trous levels at steps 1, 2, 4 and 8 run before the scene preparation,
// which then reads their result in place of the scene:
//
//   scene -> work B -> output scratch -> work B -> output scratch
//
// Each level smooths its input with an edge-preserving 5x5 binomial kernel and
// removes at most a threshold of the difference from the pixel, so what stands
// out of the noise keeps its contrast. The widths of the kernel and the
// thresholds are multiples of the photo's own noise (`noise.wgsl`), as in the
// à-trous wavelet denoise of darktable's denoiseprofile module, whose approach
// this shares but whose code it does not use. The multiples fall with the
// level like the noise left in it: for white noise the detail of the binomial
// à-trous levels has a deviation of 0.89, 0.20, 0.086 and 0.042 times the
// noise (the norm of their filters), and for noise that bilinear demosaicing
// correlated 0.54, 0.26, 0.13 and 0.067, measured. The multiples were tuned on
// photographs with synthetic sensor noise.
//
// Colour space: the scene texture's camera RGB, read white balanced
// (`Common::scene_neutral_gains`), the units of the noise uniforms, and written
// unbalanced again. Negative and HDR values pass through: the filter only
// averages.
// Coordinates are tile-local pixels and neighbours clamp to the tile, whose
// export halo covers all four levels (MASK_DENOISE_SUPPORT).

#import calibraw::common as Common
#import calibraw::noise as Noise
#import calibraw::scene_adjustments as SceneAdjustments

@group(0) @binding(11) var mask_denoise_read: texture_2d<f32>;
@group(0) @binding(10) var mask_denoise_write: texture_storage_2d<rgba16float /* CALIBRAW_WORK_FORMAT */, write>;

// Octaves of the photo's native resolution the levels cover. A reduced preview
// starts further up, as its pixels average the finest ones; a level past the
// last octave has nothing left to do. Rust runs only the levels before it
// (`GpuParams::mask_denoise_levels`).
const MASK_DENOISE_OCTAVES: f32 = 4.0;

// The most of an outlier the finest level removes, in the photo's noise.
const MASK_DENOISE_OUTLIER: f32 = 8.0;

const LOG2_E: f32 = 1.44269504;

fn mask_denoise_at(pos: vec2<i32>) -> vec3<f32> {
    return textureLoad(mask_denoise_read, Common::clamp_pos(pos), 0).rgb;
}

// The signal and the two colour opponents of a white-balanced colour.
fn mask_denoise_parts(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(Noise::nr_signal(rgb), Noise::nr_opponents(rgb));
}

// (luminance, colour) strength at a pixel in 0..1: the sliders of every
// adjustment mask weighted by its coverage, added up and limited.
fn mask_denoise_strength(pos: vec2<i32>) -> vec2<f32> {
    var strength = vec2<f32>(0.0);
    let count = Common::mask_slot_count();
    for (var index = 0u; index < count; index = index + 1u) {
        if !Common::mask_slot_applies(Common::mask_metadata(index), 0u) { continue; }
        let sliders = Common::mask_adjust_3_field(index).yz;
        if max(sliders.x, sliders.y) <= 1e-6 { continue; }
        strength = strength + SceneAdjustments::local_mask_weight(pos, index) * sliders / 100.0;
    }
    return min(strength, vec2<f32>(1.0));
}

// `extent` is the taps on each side of the pixel: 2 (5x5) in the Final tier, 1
// (3x3) in Draft, a third of the samples, which leaves a little more coarse
// noise.
fn mask_denoise_level(pos: vec2<i32>, step: i32, level: f32, extent: i32) -> vec3<f32> {
    let center_raw = mask_denoise_at(pos);
    let native_per_pixel = 1.0 / max(Common::processing_per_source_pixel(), 1e-4);
    // The level's octave at native resolution.
    let octave = level + log2(max(native_per_pixel, 1.0));
    let gain = clamp(MASK_DENOISE_OCTAVES - octave, 0.0, 1.0);
    if gain <= 0.0 { return center_raw; }
    let strength = mask_denoise_strength(pos) * gain;
    if max(strength.x, strength.y) <= 1e-5 { return center_raw; }

    let gains = Common::scene_neutral_gains();
    let center_rgb = center_raw * gains;
    // The 3x3 surroundings: their mean gives the noise, which one outlier
    // would misjudge from its own value, and their range finds outliers.
    var mean_rgb = center_rgb * 4.0;
    var lowest = vec3<f32>(1e30);
    var highest = vec3<f32>(-1e30);
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            if x == 0 && y == 0 { continue; }
            let tap = mask_denoise_at(pos + vec2<i32>(x, y) * step) * gains;
            mean_rgb += tap * select(1.0, 2.0, x == 0 || y == 0);
            let parts = mask_denoise_parts(tap);
            lowest = min(lowest, parts);
            highest = max(highest, parts);
        }
    }
    // The noise uniforms hold a reduced preview's own variance, lower by the
    // photosites each pixel averages; the multiples are of the native noise.
    let native_variance = max(native_per_pixel, 1.0) * max(native_per_pixel, 1.0);
    let variance = Noise::nr_signal_and_opponent_variance(mean_rgb / 16.0) * native_variance;
    let deviation = sqrt(variance);

    // The noise of demosaiced pixels has a longer tail than the kernel's
    // widths expect: a lone outlier resembles none of its neighbours, so the
    // kernel would keep it. Bring it back into their range first.
    var center = mask_denoise_parts(center_rgb);
    let outlier = center - clamp(center, lowest, highest);
    let outlier_limit = MASK_DENOISE_OUTLIER * clamp(1.0 - octave, 0.0, 1.0) * deviation;
    center -= strength.xyy * clamp(outlier, -outlier_limit, outlier_limit);
    let center_signal = center.x;
    let center_opponents = center.yz;

    // Widths of the kernel in the noise of a difference between two pixels.
    let signal_width = 2.0 * exp2(-0.75 * octave);
    let color_width = 4.0 * exp2(-0.33 * octave);
    let color_signal_width = 6.0 * exp2(-0.33 * octave);
    let signal_scale = -0.5 * LOG2_E / (signal_width * signal_width);
    let color_scale = -0.5 * LOG2_E / (color_width * color_width);
    let color_signal_scale = -0.5 * LOG2_E / (color_signal_width * color_signal_width);

    // Two pixels differ by the noise of both.
    let inverse_variance = 0.5 / variance;
    // The binomial kernel, (1, 4, 6, 4, 1) or (1, 2, 1) along each axis.
    let small = extent == 1;
    let middle = select(6.0, 2.0, small);
    let beside = select(4.0, 1.0, small);
    var signal_sum = center_signal * middle * middle;
    var signal_weight = middle * middle;
    var opponent_sum = center_opponents * middle * middle;
    var opponent_weight = middle * middle;
    for (var y = -extent; y <= extent; y = y + 1) {
        let wy = select(select(1.0, beside, abs(y) == 1), middle, y == 0);
        for (var x = -extent; x <= extent; x = x + 1) {
            if x == 0 && y == 0 { continue; }
            let wx = select(select(1.0, beside, abs(x) == 1), middle, x == 0);
            let tap = mask_denoise_at(pos + vec2<i32>(x, y) * step) * gains;
            let parts = mask_denoise_parts(tap);
            let delta = parts - center;
            let distance = delta * delta * inverse_variance;
            let signal_distance = distance.x;
            let opponent_distance = distance.y + distance.z;
            let signal_tap = wx * wy * exp2(signal_scale * signal_distance);
            let opponent_tap = wx * wy
                * exp2(color_signal_scale * signal_distance + color_scale * opponent_distance);
            signal_sum += parts.x * signal_tap;
            signal_weight += signal_tap;
            opponent_sum += parts.yz * opponent_tap;
            opponent_weight += opponent_tap;
        }
    }

    let signal_detail = center_signal - signal_sum / signal_weight;
    let signal_threshold = strength.x * 2.2 * exp2(-1.2 * octave) * deviation.x;
    let signal = center_signal - clamp(signal_detail, -signal_threshold, signal_threshold);

    let opponent_detail = center_opponents - opponent_sum / opponent_weight;
    let opponent_magnitude = length(opponent_detail / deviation.yz);
    let opponent_threshold = strength.y * 2.5 * exp2(-1.05 * octave);
    let removed = min(opponent_threshold / max(opponent_magnitude, 1e-6), 1.0);
    let opponents = center_opponents - opponent_detail * removed;

    return Noise::nr_from_signal_opponents(signal, opponents) / gains;
}

// The Final tier.

@compute @workgroup_size(8, 8, 1)
fn mask_denoise_step_1(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    textureStore(mask_denoise_write, pos, vec4<f32>(mask_denoise_level(pos, 1, 0.0, 2), 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn mask_denoise_step_2(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    textureStore(mask_denoise_write, pos, vec4<f32>(mask_denoise_level(pos, 2, 1.0, 2), 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn mask_denoise_step_4(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    textureStore(mask_denoise_write, pos, vec4<f32>(mask_denoise_level(pos, 4, 2.0, 2), 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn mask_denoise_step_8(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    textureStore(mask_denoise_write, pos, vec4<f32>(mask_denoise_level(pos, 8, 3.0, 2), 1.0));
}

// The Draft tier, while a control is dragged.

@compute @workgroup_size(8, 8, 1)
fn mask_denoise_draft_step_1(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    textureStore(mask_denoise_write, pos, vec4<f32>(mask_denoise_level(pos, 1, 0.0, 1), 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn mask_denoise_draft_step_2(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    textureStore(mask_denoise_write, pos, vec4<f32>(mask_denoise_level(pos, 2, 1.0, 1), 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn mask_denoise_draft_step_4(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    textureStore(mask_denoise_write, pos, vec4<f32>(mask_denoise_level(pos, 4, 2.0, 1), 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn mask_denoise_draft_step_8(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    textureStore(mask_denoise_write, pos, vec4<f32>(mask_denoise_level(pos, 8, 3.0, 1), 1.0));
}
