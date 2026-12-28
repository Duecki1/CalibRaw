#import calibraw::profile as Profile

// Export output finishing: the final-size sharpening, which leaves the pixels of the Text and
// Image effects alone, the watermark and the sRGB encoding of
// display-linear rows, packed into 8- or 16-bit samples (pipeline/gpu/output_finish.rs drives
// the pass). It mirrors `output_sharpen_linear_row` (export/resize.rs),
// `PreparedWatermark::blend_row` (export/watermark.rs) and `encode_output_row` with an sRGB
// `OutputTransform` (export/rows.rs), which finish the rows of other output spaces on the CPU.
//
// Colour: display-linear Rec.2020 RGB in, as the export tiles and geometry render it; out,
// sRGB-encoded samples through Profile::apply_output_encoding, the preview's encoding.
// Coordinates: image rows and columns of the output window. Row y is sharpened with rows
// y - 1 and y + 1 and columns x - 1 and x + 1, each clamped to the image, as the CPU does.
// Rows arrive in bands; the two rows above a band are kept in `history_rgb`.
// Precision: f32. exp, log2 and pow differ from the CPU's by a few ULP, so a sample can differ
// by one level from the CPU's encoding.

struct OutputFinishParams {
    // Width and height of the output window, in pixels.
    size: vec2<u32>,
    // First image row of the band in `band_rgb` and its row count. The two rows above it are
    // in `history_rgb` when the band does not start the image.
    band: vec2<u32>,
    // First image row this pass finishes and its row count; `finished` row 0 is the first.
    rows: vec2<u32>,
    // First column of this dispatch and its width.
    region: vec2<u32>,
    // FinalSizeOutputSharpen's strength.
    strength: f32,
    // FINISH_OVERLAY | FINISH_SIXTEEN_BIT | FINISH_DEVELOPED.
    flags: u32,
    padding: vec2<u32>,
}

// `overlay` holds the watermark over the rows this pass finishes.
const FINISH_OVERLAY: u32 = 1u;
// Two 16-bit samples per word, two words a pixel; otherwise four 8-bit samples, one word.
const FINISH_SIXTEEN_BIT: u32 = 2u;
// The source has already been developed.
const FINISH_DEVELOPED: u32 = 4u;
// `protect` holds how much of each pixel of the finished rows the sharpening leaves alone.
const FINISH_PROTECT: u32 = 8u;

@group(0) @binding(0) var<uniform> params: OutputFinishParams;
// Interleaved RGB of the band, `size.x` pixels a row.
@group(0) @binding(1) var<storage, read> band_rgb: array<f32>;
// Interleaved RGB of the two image rows above the band.
@group(0) @binding(2) var<storage, read> history_rgb: array<f32>;
// Per pixel of the finished rows: the watermark's premultiplied linear Rec.2020 colour and
// its alpha, which the blend scales the pixel under it by.
@group(0) @binding(3) var<storage, read> overlay: array<vec4<f32>>;
// The finished rows' packed samples, alpha opaque, row by row.
@group(0) @binding(4) var<storage, read_write> finished: array<u32>;
// Set to 1 when a finished pixel is not finite; the CPU then finishes the rows from this
// band on (`render_geometry_output`).
@group(0) @binding(5) var<storage, read_write> status: atomic<u32>;
// Per pixel of the finished rows: how much of it the sharpening leaves alone, 0 to 1
// (`GraphicsProtection` in export/graphics_protection.rs).
@group(0) @binding(6) var<storage, read> protect: array<f32>;

// Image row y, column x of the band or of the history above it.
fn input_rgb(x: u32, y: u32) -> vec3<f32> {
    let width = params.size.x;
    if (y < params.band.x) {
        let index = ((y + 2u - params.band.x) * width + x) * 3u;
        return vec3<f32>(history_rgb[index], history_rgb[index + 1u], history_rgb[index + 2u]);
    }
    let index = ((y - params.band.x) * width + x) * 3u;
    return vec3<f32>(band_rgb[index], band_rgb[index + 1u], band_rgb[index + 2u]);
}

// `rec2020_luminance` in export/resize.rs.
fn luminance(rgb: vec3<f32>) -> f32 {
    return max(rgb.x * 0.2627 + rgb.y * 0.6780 + rgb.z * 0.0593, 1e-8);
}

// A neighbour's luminance times its weight, the weight, and how far it lies from the
// centre's exposure `center_ev`, in stops.
fn neighbour_terms(neighbour: f32, center_ev: f32) -> vec3<f32> {
    let delta = log2(neighbour) - center_ev;
    let weight = exp(-4.2 * delta * delta);
    return vec3<f32>(neighbour * weight, weight, abs(delta));
}

// The gain `output_sharpen_linear_row` gives a pixel of luminance `c` with neighbours
// `l`, `r` (left, right), `u` and `d` (up, down). Sums are added in its order.
fn sharpen_gain(c: f32, l: f32, r: f32, u: f32, d: f32) -> f32 {
    let center_ev = log2(c);
    let left = neighbour_terms(l, center_ev);
    let right = neighbour_terms(r, center_ev);
    let up = neighbour_terms(u, center_ev);
    let down = neighbour_terms(d, center_ev);
    let weighted = c * 4.0 + left.x + right.x + up.x + down.x;
    let weight_sum = 4.0 + left.y + right.y + up.y + down.y;
    let edge = max(max(left.z, right.z), max(up.z, down.z));
    let base = max(weighted / max(weight_sum, 1e-6), 1e-8);
    let detail_ev = center_ev - log2(base);

    let shadow = clamp(1.0 - clamp((center_ev + 7.5) / 4.5, 0.0, 1.0), 0.0, 1.0);
    let threshold = 0.0065 + 0.012 * shadow;
    let thresholded = sign(detail_ev) * max(abs(detail_ev) - threshold, 0.0);
    let edge_select = clamp(0.30 + 0.70 * clamp((edge - 0.008) / 0.16, 0.0, 1.0), 0.0, 1.0);
    let delta_ev = clamp(thresholded * params.strength * edge_select, -0.16, 0.18);
    let proposed = c * exp2(delta_ev);

    let local_min = min(c, min(min(l, r), min(u, d)));
    let local_max = max(c, max(max(l, r), max(u, d)));
    let target_luma = clamp(proposed, local_min * 0.985, local_max * 1.015);
    return clamp(target_luma / c, 0.78, 1.28);
}

// Rust's f32::round, which `encode_output_row` quantizes with: halves away from zero
// (WGSL's round() takes halves to even).
fn round_half_away(value: f32) -> f32 {
    let whole = trunc(value);
    if (abs(value - whole) >= 0.5) {
        return whole + sign(value);
    }
    return whole;
}

// Whether `value` is infinite or NaN, read from its bits: a comparison such as
// `value != value` may be folded away by a driver's compiler.
fn is_not_finite(value: f32) -> bool {
    return (bitcast<u32>(value) & 0x7f800000u) == 0x7f800000u;
}

@compute @workgroup_size(8, 8)
fn finish_rows(@builtin(global_invocation_id) id: vec3<u32>) {
    let width = params.size.x;
    let x = params.region.x + id.x;
    if (id.x >= params.region.y || x >= width || id.y >= params.rows.y) {
        return;
    }
    let y = params.rows.x + id.y;
    let last_column = width - 1u;
    let last_row = params.size.y - 1u;
    let center = input_rgb(x, y);
    var rgb = max(center, vec3<f32>(0.0));
    if params.strength > 0.0 {
        let gain = sharpen_gain(
            luminance(center),
            luminance(input_rgb(max(x, 1u) - 1u, y)),
            luminance(input_rgb(min(x + 1u, last_column), y)),
            luminance(input_rgb(x, max(y, 1u) - 1u)),
            luminance(input_rgb(x, min(y + 1u, last_row))),
        );
        rgb = max(center * gain, vec3<f32>(0.0));
    }

    let pixel = id.y * width + x;
    // `protect_sharpened_row` in export/resize.rs.
    if ((params.flags & FINISH_PROTECT) != 0u) {
        let amount = protect[pixel];
        if (amount > 0.0) {
            rgb += (max(center, vec3<f32>(0.0)) - rgb) * amount;
        }
    }
    if ((params.flags & FINISH_OVERLAY) != 0u) {
        let watermark = overlay[pixel];
        if (watermark.w > 0.0) {
            rgb = watermark.xyz + rgb * (1.0 - watermark.w);
        }
    }
    if (is_not_finite(rgb.x) || is_not_finite(rgb.y) || is_not_finite(rgb.z)) {
        atomicStore(&status, 1u);
    }

    let encoded = Profile::apply_output_encoding(rgb, (params.flags & FINISH_DEVELOPED) != 0u);
    if ((params.flags & FINISH_SIXTEEN_BIT) != 0u) {
        let samples = vec3<u32>(
            u32(round_half_away(encoded.x * 65535.0)),
            u32(round_half_away(encoded.y * 65535.0)),
            u32(round_half_away(encoded.z * 65535.0)),
        );
        finished[pixel * 2u] = samples.x | (samples.y << 16u);
        finished[pixel * 2u + 1u] = samples.z | (0xffffu << 16u);
    } else {
        let samples = vec3<u32>(
            u32(round_half_away(encoded.x * 255.0)),
            u32(round_half_away(encoded.y * 255.0)),
            u32(round_half_away(encoded.z * 255.0)),
        );
        finished[pixel] = samples.x | (samples.y << 8u) | (samples.z << 16u) | (0xffu << 24u);
    }
}
