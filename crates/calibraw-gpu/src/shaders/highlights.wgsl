// SPDX-License-Identifier: GPL-3.0-or-later
// The LCh reconstruction and the opposed estimate of the guided one are
// adapted from darktable 5.6.0.
// Copyright (C) 2010-2026 darktable developers.
// Copyright (C) 2026 CalibRaw contributors (WGSL adaptation, guided reconstruction).

#import calibraw::common as Common
#import calibraw::raw_sampling as RawSampling

@group(0) @binding(3) var reconstructed_raw_write: texture_storage_2d<r32float, write>;
// Lens vignetting gains (LensShadingMap in Rust): linear gains per CFA
// channel (R, G1, B, G2 in r, g, b, a) on a square grid whose nodes span the
// full image's pixel centres corner to corner. All 1 without lens shading.
@group(0) @binding(13) var lens_shading_tex: texture_2d<f32>;
// A binned source (BinnedSensor in Rust) instead of a mosaic: normalized
// sensor RGB, the AI-denoised RGB binned alike (a 1x1 placeholder without
// one), and where its reconstructed camera RGB goes. A camera-linear raster
// takes the same bindings (raster_highlight_reconstruct).
@group(0) @binding(11) var binned_sensor_tex: texture_2d<f32>;
@group(0) @binding(12) var binned_ai_tex: texture_2d<f32>;
@group(0) @binding(10) var binned_camera_write: texture_storage_2d<rgba16float /* CALIBRAW_WORK_FORMAT */, write>;
// Where the photosites behind a binned source, or the pixels behind a reduced
// camera-linear raster proxy, clipped (BinnedClipping in Rust): per pixel, the
// share of red, green and blue photosites at or above 0.987 of the sensor's
// saturation in rgb, and the mean normalized sensor value of those
// photosites, at black point 0, in a. Its content applies only while
// camera_uniforms.highlight_options.w is 1; a 1x1 placeholder for other
// sources.
@group(0) @binding(15) var binned_clipping_tex: texture_2d<f32>;

// The highlight model (HighlightModel in Rust) on a grid of
// camera_uniforms.highlight_options.yz cells over the full image, cell (i, j)
// centred at ((i + 0.5) / cells.x, (j + 0.5) / cells.y) of it. Texel (i, j)
// holds the cell's chroma in rgb; texel (i + cells.x, j) its entry colour
// multiplied by its support in rgb and the support in a. Colours are
// white-balanced camera RGB, the units of RawSampling::raw_camera_at. The
// texture's content is undefined while the cell counts are 0.
@group(0) @binding(14) var highlight_model_tex: texture_2d<f32>;

const DARKTABLE_SQRT3: f32 = 1.7320508075688772;
const DARKTABLE_SQRT12: f32 = 3.4641016151377544;

// The white-balanced level every channel of a clipped LCh block is limited to,
// as darktable's clip * processed_minimum. One level for all channels keeps a
// fully clipped block neutral; per-channel levels (clip * wb[channel]) would
// keep the white-balance ratio and leave blown areas tinted. Detection stays in
// sensor space (RawSampling::is_raw_clipped).
fn lch_chroma_clip() -> f32 {
    let wb = Common::camera_uniforms.wb;
    let lowest_wb = min(min(wb.r, wb.g), min(wb.b, wb.a));
    return RawSampling::shared_highlight_sensor_clip() * max(lowest_wb, 1e-6);
}

// darktable's LCh reconstruction of a clipped block of white-balanced camera
// RGB, `g_min` and `g_max` being its darkest and brightest green: lightness
// from the recorded values, chroma scaled down to what the values limited to
// `lch_chroma_clip` keep.
fn lch_recovered_rgb(r: f32, g_min: f32, g_max: f32, b: f32) -> vec3<f32> {
    let clip = lch_chroma_clip();
    let ro = min(r, clip);
    let go = min(g_min, clip);
    let bo = min(b, clip);
    let lightness = (r + g_max + b) / 3.0;
    var chroma = DARKTABLE_SQRT3 * (r - g_max);
    var hue_axis = 2.0 * b - g_max - r;
    let clipped_chroma = DARKTABLE_SQRT3 * (ro - go);
    let clipped_hue_axis = 2.0 * bo - go - ro;

    // Two equal channels can still carry chroma on the other axis.
    // Only the squared norm decides whether the ratio is defined.
    let denominator = chroma * chroma + hue_axis * hue_axis;
    if denominator > 1e-12 {
        let numerator = max(
            clipped_chroma * clipped_chroma + clipped_hue_axis * clipped_hue_axis,
            0.0,
        );
        let ratio = sqrt(numerator / denominator);
        chroma = chroma * ratio;
        hue_axis = hue_axis * ratio;
    }

    return vec3<f32>(
        lightness - hue_axis / 6.0 + chroma / DARKTABLE_SQRT12,
        lightness - hue_axis / 6.0 - chroma / DARKTABLE_SQRT12,
        lightness + hue_axis / 3.0,
    );
}

fn lch_reconstructed_cfa_at(pos: vec2<i32>) -> f32 {
    let center = Common::clamp_pos(pos);
    let center_color = RawSampling::color_at(center);
    let original = RawSampling::raw_camera_at(center);
    let clip = lch_chroma_clip();
    let strength = clamp(Common::camera_uniforms.highlight_reconstruction, 0.0, 1.0);

    if center.x >= i32(Common::camera_uniforms.width) - 1 || center.y >= i32(Common::camera_uniforms.height) - 1 {
        let limited = select(original, min(original, clip), RawSampling::is_raw_clipped(center));
        return mix(original, limited, strength);
    }

    var r = 0.0;
    var b = 0.0;
    var g_min = 1e20;
    var g_max = -1e20;
    var have_r = false;
    var have_b = false;
    var greens = 0u;
    var clipped = false;

    for (var dy = 0; dy <= 1; dy = dy + 1) {
        for (var dx = 0; dx <= 1; dx = dx + 1) {
            let p = center + vec2<i32>(dx, dy);
            let channel = RawSampling::color_at(p);
            let value = RawSampling::raw_camera_at(p);
            clipped = clipped || RawSampling::is_raw_clipped(p);
            if channel == 0u {
                r = value;
                have_r = true;
            } else if channel == 1u {
                g_min = min(g_min, value);
                g_max = max(g_max, value);
                greens = greens + 1u;
            } else {
                b = value;
                have_b = true;
            }
        }
    }

    if !have_r || !have_b || greens < 2u || !clipped {
        return original;
    }

    let rgb = lch_recovered_rgb(r, g_min, g_max, b);
    let recovered = select(select(rgb.r, rgb.g, center_color == 1u), rgb.b, center_color == 2u);
    return mix(original, max(recovered, 0.0), strength);
}

// Guided reconstruction (highlight_model.rs describes the model). A clipped
// colour is rebuilt from the colours beside it that did not clip, the "known"
// ones:
// - two known colours a and b: darktable's opposed estimate with the cell's
//   chroma, (cbrt(a) / 2 + cbrt(b) / 2 + chroma)^3;
// - one known colour: a mix of the entry colour and blown white that reaches
//   white as the known colour nears its own clip level;
// - none: blown white, every colour at the highest clip level.
// A recorded clipped value is a lower bound of its colour and the estimate
// grows with both colours, so the estimate from the recorded values
// (highlight_floor) is a floor of every case.

struct HighlightCell {
    // Chroma of red, green and blue: a colour's cube root less the mean cube
    // root of the other two where it did not clip.
    chroma: vec3<f32>,
    // Entry colour multiplied by `support`.
    entry: vec3<f32>,
    // 0 where no reconstructed or bright unclipped colour is near, up to 1.
    support: f32,
}

// The model at tile-local `pos`, interpolated bilinearly between cells.
// Positions outside the full image, such as tile halos, take its edge cells.
// Without a model the chroma and the support are 0, which rebuilds clipped
// colours as neutral.
fn highlight_cell_at(pos: vec2<i32>) -> HighlightCell {
    let cells = vec2<i32>(Common::camera_uniforms.highlight_options.yz);
    if cells.x <= 0 || cells.y <= 0 {
        return HighlightCell(vec3<f32>(0.0), vec3<f32>(0.0), 0.0);
    }
    let full = vec2<f32>(Common::full_image_max() + vec2<i32>(1));
    let uv = (vec2<f32>(pos + Common::tile_origin()) + vec2<f32>(0.5)) / max(full, vec2<f32>(1.0));
    let last = cells - vec2<i32>(1);
    let grid = clamp(uv * vec2<f32>(cells) - vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(last));
    let p0 = min(vec2<i32>(floor(grid)), last);
    let p1 = min(p0 + vec2<i32>(1), last);
    let f = grid - vec2<f32>(p0);
    let entry_column = vec2<i32>(cells.x, 0);
    let chroma = mix(
        mix(textureLoad(highlight_model_tex, p0, 0), textureLoad(highlight_model_tex, vec2<i32>(p1.x, p0.y), 0), f.x),
        mix(textureLoad(highlight_model_tex, vec2<i32>(p0.x, p1.y), 0), textureLoad(highlight_model_tex, p1, 0), f.x),
        f.y,
    );
    let entry = mix(
        mix(
            textureLoad(highlight_model_tex, p0 + entry_column, 0),
            textureLoad(highlight_model_tex, vec2<i32>(p1.x, p0.y) + entry_column, 0),
            f.x,
        ),
        mix(
            textureLoad(highlight_model_tex, vec2<i32>(p0.x, p1.y) + entry_column, 0),
            textureLoad(highlight_model_tex, p1 + entry_column, 0),
            f.x,
        ),
        f.y,
    );
    return HighlightCell(chroma.rgb, entry.rgb, clamp(entry.a, 0.0, 1.0));
}

// The white-balanced level each colour (R, G, B) clips at. Green takes the
// mean multiplier of both greens when the sensor has a second one.
fn highlight_clip_levels() -> vec3<f32> {
    let wb = Common::camera_uniforms.wb;
    let green = select(wb.g, 0.5 * (wb.g + wb.a), wb.a > 0.0);
    return max(Common::camera_uniforms.highlight_clip, 0.01) * vec3<f32>(wb.r, green, wb.b);
}

// The two colours a clipped `color` is rebuilt from (other_channels in
// highlight_model.rs).
fn highlight_other_colors(color: u32) -> vec2<u32> {
    if color == 0u { return vec2<u32>(1u, 2u); }
    if color == 1u { return vec2<u32>(0u, 2u); }
    return vec2<u32>(0u, 1u);
}

// Cube root of `value`, 0 at or below 0, where pow is undefined.
fn highlight_cube_root(value: f32) -> f32 {
    return select(0.0, pow(max(value, 1e-30), 1.0 / 3.0), value > 0.0);
}

// darktable's opposed estimate of a colour from the other two, `a` and `b`,
// and the colour's `chroma`, in cube-root space as its segmentation method
// keeps chroma. Negative inputs count as 0.
fn highlight_two_known(a: f32, b: f32, chroma: f32) -> f32 {
    let root = 0.5 * (highlight_cube_root(a) + highlight_cube_root(b)) + chroma;
    return root * root * root;
}

// The floor from the recorded values `a` and `b` of the other two colours,
// which have clipped samples as `a_clipped` and `b_clipped` say. A clipped
// value only bounds its colour from below, so where either has clipped
// samples the floor stays at or below their cube-root mean: a positive chroma
// is dropped, or the chroma of the colours beside a blown area would tint it
// past white. Where both are known it is the estimate itself.
fn highlight_floor(a: f32, b: f32, chroma: f32, a_clipped: bool, b_clipped: bool) -> f32 {
    return highlight_two_known(a, b, select(chroma, min(chroma, 0.0), a_clipped || b_clipped));
}

// Clipped `color` from the one known colour `known_color` at level `known`.
// Below the level the entry colour has there it keeps that colour's ratio;
// above, it moves to `white` as `known` nears its clip level. Without support
// the entry colour is neutral at `known`.
fn highlight_one_known(
    known: f32,
    known_color: u32,
    color: u32,
    cell: HighlightCell,
    clip_levels: vec3<f32>,
    white: f32,
) -> f32 {
    let entry = cell.entry + vec3<f32>((1.0 - cell.support) * known);
    let entry_known = entry[known_color];
    let entry_color = entry[color];
    if known <= entry_known {
        return entry_color * known / max(entry_known, 1e-6);
    }
    let clip = clip_levels[known_color];
    let entry_share = clamp((clip - known) / max(clip - entry_known, 1e-6), 0.0, 1.0);
    return mix(white, entry_color, entry_share);
}

// Guided reconstruction of a photosite. The known colours are the means of
// the unclipped samples of the other two colours in the 3x3 window around
// it; a colour with clipped samples there counts as known by its share of
// unclipped ones, which blends the cases.
fn guided_cfa_at(pos: vec2<i32>) -> f32 {
    let center = Common::clamp_pos(pos);
    let original = RawSampling::raw_camera_at(center);
    if !RawSampling::is_raw_clipped(center) {
        return original;
    }
    let color = RawSampling::color_at(center);
    var known_sum = vec3<f32>(0.0);
    var known_count = vec3<f32>(0.0);
    var recorded_sum = vec3<f32>(0.0);
    var recorded_count = vec3<f32>(0.0);
    let image_max = vec2<i32>(
        i32(Common::camera_uniforms.width) - 1,
        i32(Common::camera_uniforms.height) - 1,
    );
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let sample_pos = center + vec2<i32>(dx, dy);
            if any(sample_pos < vec2<i32>(0)) || any(sample_pos > image_max) {
                continue;
            }
            let sample_color = RawSampling::color_at(sample_pos);
            let value = max(RawSampling::raw_camera_at(sample_pos), 0.0);
            recorded_sum[sample_color] = recorded_sum[sample_color] + value;
            recorded_count[sample_color] = recorded_count[sample_color] + 1.0;
            if !RawSampling::is_raw_clipped(sample_pos) {
                known_sum[sample_color] = known_sum[sample_color] + value;
                known_count[sample_color] = known_count[sample_color] + 1.0;
            }
        }
    }
    let recorded = recorded_sum / max(recorded_count, vec3<f32>(1.0));
    let known = select(recorded, known_sum / max(known_count, vec3<f32>(1.0)), known_count > vec3<f32>(0.0));
    let known_share = known_count / max(recorded_count, vec3<f32>(1.0));

    let others = highlight_other_colors(color);
    let cell = highlight_cell_at(center);
    let chroma = cell.chroma[color];
    let clip_levels = highlight_clip_levels();
    let white = max(clip_levels.r, max(clip_levels.g, clip_levels.b));
    let share_a = known_share[others.x];
    let share_b = known_share[others.y];
    let estimate = share_a * share_b * highlight_two_known(known[others.x], known[others.y], chroma)
        + share_a * (1.0 - share_b) * highlight_one_known(known[others.x], others.x, color, cell, clip_levels, white)
        + (1.0 - share_a) * share_b * highlight_one_known(known[others.y], others.y, color, cell, clip_levels, white)
        + (1.0 - share_a) * (1.0 - share_b) * white;
    let lower_bound = highlight_floor(
        recorded[others.x],
        recorded[others.y],
        chroma,
        share_a < 1.0,
        share_b < 1.0,
    );
    return max(original, max(estimate, lower_bound));
}

// The lens shading gains of every CFA channel (R, G1, B, G2) at tile-local
// `pos`, interpolated bilinearly between grid nodes. Positions outside the
// full image, such as tile halos, take the gains at its edge.
fn lens_shading_gains(pos: vec2<i32>) -> vec4<f32> {
    let last_node = vec2<i32>(textureDimensions(lens_shading_tex)) - vec2<i32>(1);
    let full_extent = max(vec2<f32>(Common::full_image_max()), vec2<f32>(1.0));
    let global = clamp(vec2<f32>(pos + Common::tile_origin()), vec2<f32>(0.0), full_extent);
    let grid = global / full_extent * vec2<f32>(last_node);
    let p0 = clamp(vec2<i32>(floor(grid)), vec2<i32>(0), max(last_node - vec2<i32>(1), vec2<i32>(0)));
    let p1 = min(p0 + vec2<i32>(1), last_node);
    let f = clamp(grid - vec2<f32>(p0), vec2<f32>(0.0), vec2<f32>(1.0));
    let a = textureLoad(lens_shading_tex, p0, 0);
    let b = textureLoad(lens_shading_tex, vec2<i32>(p1.x, p0.y), 0);
    let c = textureLoad(lens_shading_tex, vec2<i32>(p0.x, p1.y), 0);
    let d = textureLoad(lens_shading_tex, p1, 0);
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

// Reconstructs clipped highlights on the recorded mosaic, then applies the
// lens shading gain. Clip detection and the highlight model thus see the
// sensor values: a corner brightened by vignetting correction is not clipped.
@compute @workgroup_size(8, 8, 1)
fn highlight_reconstruct(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    let method = Common::camera_uniforms.highlight_options.x;
    var output = RawSampling::raw_camera_at(pos);
    if method >= 0.5 && method < 1.5 {
        output = lch_reconstructed_cfa_at(pos);
    } else if method >= 1.5 {
        output = guided_cfa_at(pos);
    }
    let shading = lens_shading_gains(pos)[RawSampling::cfa_channel_at(pos)];
    textureStore(
        reconstructed_raw_write,
        pos,
        vec4<f32>(output * shading, 0.0, 0.0, 1.0),
    );
}

// The RAW stage of a monochrome sensor (CfaKind::Monochrome), whose every
// photosite records luminance, so it needs neither highlight reconstruction
// nor demosaicing. Each photosite is normalized as RawSampling::raw_camera_at
// (its black level, the white level, the black point; white balance 1, no AI
// samples) with values below black kept negative and above white kept as
// recorded, takes the lens shading gain of its channel and is written to red,
// green and blue alike: the white-balanced camera RGB with sensor white 1 that
// the binned highlight pass writes to the same texture, which the raster
// finish program then takes into the scene with sensor denoise. Pixel
// centres map one to one; tile halos read the tile's own clamped edge like
// every RAW pass.
@compute @workgroup_size(8, 8, 1)
fn monochrome_passthrough(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    let shading = lens_shading_gains(pos)[RawSampling::cfa_channel_at(pos)];
    let value = RawSampling::raw_camera_at(pos) * shading;
    textureStore(binned_camera_write, pos, vec4<f32>(vec3<f32>(value), 1.0));
}

// The sensor RGB of a binned source at tile-local `pos`, normalized as
// RawSampling::raw_sensor_at normalizes a photosite: the AI-denoised samples
// blended in and the black point applied. The source is normalized at black
// point 0, where raising the black by a fraction `o` of the range takes a
// value v to (v - o) / (1 - o); raw_sensor_at keeps that black between 0 and
// one below white, which bounds `o` per channel. Green uses the first green's
// levels.
fn binned_sensor_at(pos: vec2<i32>) -> vec3<f32> {
    let p = Common::clamp_pos(pos);
    var samples = textureLoad(binned_sensor_tex, p, 0).rgb;
    let ai_weight = Common::camera_uniforms.ai_cfa_weight;
    if ai_weight >= 1.0 {
        samples = textureLoad(binned_ai_tex, p, 0).rgb;
    } else if ai_weight > 0.0 {
        samples = mix(samples, textureLoad(binned_ai_tex, p, 0).rgb, ai_weight);
    }
    return binned_apply_black_point(samples);
}

// Normalized sensor values of a binned source, at black point 0, with the
// black point applied as binned_sensor_at applies it.
fn binned_apply_black_point(samples: vec3<f32>) -> vec3<f32> {
    let black = Common::camera_uniforms.black_levels.rgb;
    let white = max(Common::camera_uniforms.white_levels.rgb, black + 1.0);
    let range = white - black;
    let offset = clamp(
        vec3<f32>(clamp(Common::camera_uniforms.black_point, -0.25, 0.25)),
        -black / range,
        (range - 1.0) / range,
    );
    return clamp((samples - offset) / (1.0 - offset), vec3<f32>(-1.0), vec3<f32>(4.0));
}

// A binned pixel's colours split by clipping, in normalized sensor units
// with the black point applied: a `share` of each colour's photosites
// clipped, at mean `clipped`; the others average `unclipped`.
struct BinnedSplit {
    share: vec3<f32>,
    clipped: vec3<f32>,
    unclipped: vec3<f32>,
}

// The split of the binned pixel at `p`, whose colours are `sensor`
// (binned_sensor_at), for reconstruction that treats a photosite at or above
// `level` as clipped.
//
// The clipping texture was measured at 0.987 of the sensor's saturation, the
// guided level at the default black point and highlight clip. Other levels
// are approximated: clipped photosites whose mean lies below `level` count as
// unclipped, and a colour whose unclipped photosites average `level` or more
// counts as clipped throughout. Without the texture every colour is either
// unclipped or clipped throughout, by its mean.
fn binned_split(p: vec2<i32>, sensor: vec3<f32>, level: f32) -> BinnedSplit {
    var share = vec3<f32>(0.0);
    var clipped = sensor;
    if Common::camera_uniforms.highlight_options.w >= 0.5 {
        let texel = textureLoad(binned_clipping_tex, p, 0);
        clipped = binned_apply_black_point(vec3<f32>(texel.a));
        share = select(vec3<f32>(0.0), clamp(texel.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), clipped >= vec3<f32>(level));
    }
    let kept = 1.0 - share;
    var unclipped = select(clipped, (sensor - share * clipped) / max(kept, vec3<f32>(1e-6)), kept > vec3<f32>(1e-3));
    let whole = unclipped >= vec3<f32>(level);
    share = select(share, vec3<f32>(1.0), whole);
    clipped = select(clipped, sensor, whole);
    unclipped = select(unclipped, sensor, whole);
    return BinnedSplit(share, clipped, unclipped);
}

// White-balanced camera RGB of a binned source, the units of
// RawSampling::raw_camera_at. The Rust side gives wb.g the mean multiplier of
// the greens a binned green averages.
fn binned_camera_at(pos: vec2<i32>) -> vec3<f32> {
    return binned_sensor_at(pos) * Common::camera_uniforms.wb.rgb;
}

// LCh reconstruction of a binned pixel: lch_reconstructed_cfa_at over the
// pixel's 2x2 blocks, of which a block holding a clipped photosite is
// rebuilt. The largest clipped share is taken as the share of such blocks.
// A colour clipped in a share of them holds its clipped mean there and its
// unclipped mean in the rest; the other blocks keep their colour.
fn binned_lch_rgb(pos: vec2<i32>, sensor: vec3<f32>, camera: vec3<f32>) -> vec3<f32> {
    let split = binned_split(Common::clamp_pos(pos), sensor, RawSampling::shared_highlight_sensor_clip());
    let affected = max(split.share.r, max(split.share.g, split.share.b));
    if affected <= 0.0 {
        return camera;
    }
    let wb = Common::camera_uniforms.wb.rgb;
    let block = (split.share * split.clipped * wb + (affected - split.share) * split.unclipped * wb) / affected;
    let recovered = lch_recovered_rgb(block.r, block.g, block.g, block.b);
    let strength = clamp(Common::camera_uniforms.highlight_reconstruction, 0.0, 1.0);
    let rebuilt = mix(block, max(recovered, vec3<f32>(0.0)), strength);
    // With every block rebuilt the pixel is the rebuilt block, without the
    // rounding of adding a difference.
    return select(camera + affected * (rebuilt - block), rebuilt, affected >= 1.0);
}

// Guided reconstruction of a binned pixel: guided_cfa_at over the pixel's
// photosites. Only the clipped share of a colour is rebuilt, from the means
// of the other colours' unclipped photosites where they did not clip there
// too (binned_guided_color); the unclipped share keeps its recorded mean.
fn binned_guided_rgb(pos: vec2<i32>, sensor: vec3<f32>, camera: vec3<f32>) -> vec3<f32> {
    let p = Common::clamp_pos(pos);
    let split = binned_split(p, sensor, 0.987 * max(Common::camera_uniforms.highlight_clip, 0.01));
    if !any(split.share > vec3<f32>(0.0)) {
        return camera;
    }
    let wb = Common::camera_uniforms.wb.rgb;
    let cell = highlight_cell_at(p);
    let clip_levels = highlight_clip_levels();
    let white = max(clip_levels.r, max(clip_levels.g, clip_levels.b));
    let recorded = max(camera, vec3<f32>(0.0));
    let known = max(split.unclipped * wb, vec3<f32>(0.0));
    let clipped = split.clipped * wb;
    // One call per colour with the shares as floats: the Adreno 830 Vulkan
    // compiler crashes on a bool vector indexed at run time.
    var output = camera;
    if split.share.r > 0.0 {
        output.r = binned_guided_color(0u, camera.r, clipped.r, split.share, known, recorded, cell, clip_levels, white);
    }
    if split.share.g > 0.0 {
        output.g = binned_guided_color(1u, camera.g, clipped.g, split.share, known, recorded, cell, clip_levels, white);
    }
    if split.share.b > 0.0 {
        output.b = binned_guided_color(2u, camera.b, clipped.b, split.share, known, recorded, cell, clip_levels, white);
    }
    return output;
}

// `color` of a binned pixel whose mean is `camera_value`, with a `share` of
// each colour's photosites clipped, those of `color` at mean `clipped_value`.
// `known` holds the colours' unclipped means and `recorded` their means over
// all photosites, the floor's inputs as in guided_cfa_at.
//
// The estimate blends the cases of guided_cfa_at by how often the other
// colours clipped where `color` did. Clipped areas are taken as nested, as
// light falling off from a bright spot clips the colour with the least
// headroom over the widest area and the others inside it: of the photosites
// where `color` clipped, a share min(1, share_a / share_color) also clipped
// in colour a, and the colour clipped in the smaller share clipped only where
// the other did. Shares of 0 or 1 select one case exactly.
fn binned_guided_color(
    color: u32,
    camera_value: f32,
    clipped_value: f32,
    share: vec3<f32>,
    known: vec3<f32>,
    recorded: vec3<f32>,
    cell: HighlightCell,
    clip_levels: vec3<f32>,
    white: f32,
) -> f32 {
    let others = highlight_other_colors(color);
    let share_a = share[others.x];
    let share_b = share[others.y];
    let own_share = share[color];
    let with_a = min(share_a / own_share, 1.0);
    let with_b = min(share_b / own_share, 1.0);
    let with_both = min(with_a, with_b);
    let chroma = cell.chroma[color];
    let estimate = (1.0 - max(with_a, with_b)) * highlight_two_known(known[others.x], known[others.y], chroma)
        + (with_b - with_both) * highlight_one_known(known[others.x], others.x, color, cell, clip_levels, white)
        + (with_a - with_both) * highlight_one_known(known[others.y], others.y, color, cell, clip_levels, white)
        + with_both * white;
    let lower_bound = highlight_floor(recorded[others.x], recorded[others.y], chroma, share_a > 0.0, share_b > 0.0);
    let rebuilt = max(clipped_value, max(estimate, lower_bound));
    // A fully clipped colour takes the rebuilt value as it is, without the
    // rounding of adding a difference.
    return select(camera_value + own_share * (rebuilt - clipped_value), rebuilt, own_share >= 1.0);
}

// highlight_reconstruct for a binned source, which holds every colour at
// every pixel: reconstructs the clipped colours, applies the lens shading
// gains and writes white-balanced camera RGB with sensor white 1, what the
// demosaic finish passes write. The raster finish program then adds sensor
// denoise on the way into the scene.
@compute @workgroup_size(8, 8, 1)
fn binned_highlight_reconstruct(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    let method = Common::camera_uniforms.highlight_options.x;
    let sensor = binned_sensor_at(pos);
    var output = sensor * Common::camera_uniforms.wb.rgb;
    if method >= 0.5 && method < 1.5 {
        output = binned_lch_rgb(pos, sensor, output);
    } else if method >= 1.5 {
        output = binned_guided_rgb(pos, sensor, output);
    }
    let shading = lens_shading_gains(pos);
    output *= vec3<f32>(shading.r, 0.5 * (shading.g + shading.a), shading.b);
    textureStore(binned_camera_write, pos, vec4<f32>(output, 1.0));
}

// highlight_reconstruct for a camera-linear raster (a LinearRaw DNG), which
// takes the binned bindings: binned_sensor_tex holds its RGB, demosaiced
// already, in camera RGB before white balance with black 0 and the white
// level 1 (LoadedRaw::scene_linear_raster), and binned_clipping_tex the record
// of a reduced proxy (RasterClipping::Averaged in Rust). Such a raster has no
// room to move its black (binned_apply_black_point) and no AI-denoised
// samples, so its values are read as they are.
//
// Clipped channels are rebuilt as a binned pixel's, in white-balanced camera
// RGB: white balance would otherwise lift the channels that did not clip
// above them and tint blown areas (magenta where green clipped). The result
// returns to camera RGB before white balance, which the camera transform of
// such a raster applies, and takes the lens shading gains; a channel left as
// it was keeps its recorded value exactly. The raster finish program then
// reads it from highlight work A.
@compute @workgroup_size(8, 8, 1)
fn raster_highlight_reconstruct(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let pos = vec2<i32>(i32(gid.x), i32(gid.y));
    let method = Common::camera_uniforms.highlight_options.x;
    let sensor = textureLoad(binned_sensor_tex, pos, 0).rgb;
    let wb = Common::camera_uniforms.wb.rgb;
    let camera = sensor * wb;
    var rebuilt = camera;
    if method >= 0.5 && method < 1.5 {
        rebuilt = binned_lch_rgb(pos, sensor, camera);
    } else if method >= 1.5 {
        rebuilt = binned_guided_rgb(pos, sensor, camera);
    }
    var output = select(rebuilt / max(wb, vec3<f32>(1e-6)), sensor, rebuilt == camera);
    let shading = lens_shading_gains(pos);
    output *= vec3<f32>(shading.r, 0.5 * (shading.g + shading.a), shading.b);
    textureStore(binned_camera_write, pos, vec4<f32>(output, 1.0));
}
