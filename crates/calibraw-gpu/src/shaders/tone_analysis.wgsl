#import calibraw::common as Common
#import calibraw::color as Color
#import calibraw::tone_common as ToneCommon
#import calibraw::scene_source as SceneSource


struct ToneHistogram {
    bins: array<atomic<u32>, 256>,
}

@group(0) @binding(15) var<storage, read_write> tone_histogram: ToneHistogram;
@group(0) @binding(16) var<storage, read_write> tone_stats_out: ToneCommon::ToneStats;
@group(0) @binding(17) var tone_guide_read: texture_2d<f32>;
@group(0) @binding(18) var tone_guide_write: texture_storage_2d<r32float, write>;

fn tone_unexposed_working_at(pos: vec2<i32>) -> vec3<f32> {
    return Color::map_negative_gamut(SceneSource::profiled_scene_at(pos));
}

// The photo at `pos` in stops from scene middle grey, before exposure.
fn tone_ev_at(pos: vec2<i32>) -> f32 {
    return clamp(
        log2(Common::safe_luma(tone_unexposed_working_at(pos)) / ToneCommon::SCENE_MIDDLE_GREY),
        ToneCommon::TONE_EV_MIN,
        ToneCommon::TONE_EV_MAX,
    );
}

fn tone_guide_cell_size() -> i32 {
    return max(i32(round(Common::camera_uniforms.tone_analysis_scale)), 1);
}

fn tone_guide_origin_cell() -> vec2<i32> {
    let scale = f32(tone_guide_cell_size());
    return vec2<i32>(floor(vec2<f32>(Common::tile_origin()) / scale));
}

@compute @workgroup_size(8, 8, 1)
fn tone_guide_prepare(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let guide_size = textureDimensions(tone_guide_write);
    if gid.x >= guide_size.x || gid.y >= guide_size.y { return; }

    let source_size = vec2<i32>(
        i32(Common::camera_uniforms.width),
        i32(Common::camera_uniforms.height),
    );
    let cell_size = tone_guide_cell_size();
    let tile_origin = Common::tile_origin();
    let global_cell = tone_guide_origin_cell() + vec2<i32>(gid.xy);
    let global_cell_min = global_cell * cell_size;
    let global_cell_max = global_cell_min + vec2<i32>(cell_size);
    let cell_min = clamp(global_cell_min - tile_origin, vec2<i32>(0), source_size);
    let cell_max = clamp(global_cell_max - tile_origin, vec2<i32>(0), source_size);

    var log_sum = 0.0;
    var count = 0.0;
    var brightest = vec4<f32>(ToneCommon::TONE_EV_MIN);
    var y = cell_min.y;
    loop {
        if y >= cell_max.y { break; }
        var x = cell_min.x;
        loop {
            if x >= cell_max.x { break; }
            let local_pos = vec2<i32>(x, y);
            let ev = tone_ev_at(local_pos);
            log_sum = log_sum + ev;
            if ev > brightest.x {
                brightest = vec4<f32>(ev, brightest.x, brightest.y, brightest.z);
            } else if ev > brightest.y {
                brightest = vec4<f32>(brightest.x, ev, brightest.y, brightest.z);
            } else if ev > brightest.z {
                brightest = vec4<f32>(brightest.x, brightest.y, ev, brightest.z);
            } else if ev > brightest.w {
                brightest = vec4<f32>(brightest.x, brightest.y, brightest.z, ev);
            }
            count = count + 1.0;

            let global_pos = local_pos + tile_origin;
            let histogram_min = vec2<i32>(Common::camera_uniforms.tone_histogram_bounds.xy);
            let histogram_max = vec2<i32>(Common::camera_uniforms.tone_histogram_bounds.zw);
            if all(global_pos >= histogram_min) && all(global_pos < histogram_max) {
                atomicAdd(&tone_histogram.bins[ToneCommon::tone_ev_to_bin(ev)], 1u);
            }
            x = x + 1;
        }
        y = y + 1;
    }

    let average_ev = log_sum / max(count, 1.0);

    let bright_count = min(count, 4.0);
    var bright_sum = brightest.x;
    if bright_count > 1.0 { bright_sum = bright_sum + brightest.y; }
    if bright_count > 2.0 { bright_sum = bright_sum + brightest.z; }
    if bright_count > 3.0 { bright_sum = bright_sum + brightest.w; }
    let robust_bright_ev = bright_sum / max(bright_count, 1.0);
    let guide_ev = max(average_ev, robust_bright_ev - 1.5);
    textureStore(tone_guide_write, vec2<i32>(gid.xy), vec4<f32>(guide_ev, 0.0, 0.0, 1.0));
}

// Widest guide blur in cells on each side: TONE_GUIDE_RADIUS_CELLS (Rust) at
// the largest resolution scale, 3. TONE_GUIDE_SUPPORT in tiles.rs reserves it.
const TONE_GUIDE_MAX_RADIUS_CELLS: i32 = 16;

fn tone_bilateral_guide(pos: vec2<i32>, axis: vec2<i32>) -> f32 {
    let guide_max = vec2<i32>(textureDimensions(tone_guide_read)) - vec2<i32>(1);
    let center_pos = clamp(pos, vec2<i32>(0), guide_max);
    let center = textureLoad(tone_guide_read, center_pos, 0).x;
    // The radius covers the same share of the photo at every processing
    // resolution, so Highlights and Shadows adapt over the same neighbourhood
    // in a reduced preview as in a full-size export. Cells are a fixed number
    // of pixels, so the radius is fractional; the outermost tap fades in.
    let radius = clamp(
        Common::camera_uniforms.tone_guide_radius * Common::resolution_scale(0.55, 3.0),
        1.0,
        f32(TONE_GUIDE_MAX_RADIUS_CELLS),
    );
    let sigma = radius * 0.65;
    let taps = i32(ceil(radius));

    var weighted_sum = 0.0;
    var weight_sum = 0.0;
    for (var offset = -TONE_GUIDE_MAX_RADIUS_CELLS; offset <= TONE_GUIDE_MAX_RADIUS_CELLS; offset = offset + 1) {
        if abs(offset) > taps { continue; }
        let sample_pos = clamp(center_pos + axis * offset, vec2<i32>(0), guide_max);
        let sample_ev = textureLoad(tone_guide_read, sample_pos, 0).x;
        let distance = f32(offset);
        let edge = clamp(radius + 1.0 - abs(distance), 0.0, 1.0);
        let spatial_weight = edge * exp(-0.5 * distance * distance / (sigma * sigma));
        let range_weight = exp(-1.35 * abs(sample_ev - center));
        let weight = spatial_weight * range_weight;
        weighted_sum = weighted_sum + sample_ev * weight;
        weight_sum = weight_sum + weight;
    }

    return weighted_sum / max(weight_sum, 1e-6);
}

@compute @workgroup_size(8, 8, 1)
fn tone_guide_horizontal(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let guide_size = textureDimensions(tone_guide_write);
    if gid.x >= guide_size.x || gid.y >= guide_size.y { return; }
    let pos = vec2<i32>(gid.xy);
    let value = tone_bilateral_guide(pos, vec2<i32>(1, 0));
    textureStore(tone_guide_write, pos, vec4<f32>(value, 0.0, 0.0, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn tone_guide_vertical(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let guide_size = textureDimensions(tone_guide_write);
    if gid.x >= guide_size.x || gid.y >= guide_size.y { return; }
    let pos = vec2<i32>(gid.xy);
    let value = tone_bilateral_guide(pos, vec2<i32>(0, 1));
    textureStore(tone_guide_write, pos, vec4<f32>(value, 0.0, 0.0, 1.0));
}

@compute @workgroup_size(1, 1, 1)
fn tone_reduce_histogram(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if any(gid != vec3<u32>(0u)) { return; }

    var total = 0u;
    for (var index = 0u; index < ToneCommon::TONE_HISTOGRAM_BIN_COUNT; index = index + 1u) {
        total = total + atomicLoad(&tone_histogram.bins[index]);
    }

    if total == 0u {
        tone_stats_out.percentiles_0_field = vec4<f32>(-8.0, -5.0, 0.0, 2.5);
        tone_stats_out.percentiles_1_field = vec4<f32>(4.0, 12.0, 0.0, 0.0);
        return;
    }

    let target_005 = max(1u, u32(ceil(f32(total) * 0.005)));
    let target_05 = max(1u, u32(ceil(f32(total) * 0.05)));
    let target_50 = max(1u, u32(ceil(f32(total) * 0.50)));
    let target_95 = max(1u, u32(ceil(f32(total) * 0.95)));
    let target_995 = max(1u, u32(ceil(f32(total) * 0.995)));

    var cumulative = 0u;
    var p005_field = ToneCommon::TONE_EV_MIN;
    var p05_field = ToneCommon::TONE_EV_MIN;
    var p50_field = 0.0;
    var p95_field = ToneCommon::TONE_EV_MAX;
    var p995_field = ToneCommon::TONE_EV_MAX;
    var found_005 = false;
    var found_05 = false;
    var found_50 = false;
    var found_95 = false;
    var found_995 = false;

    for (var index = 0u; index < ToneCommon::TONE_HISTOGRAM_BIN_COUNT; index = index + 1u) {
        cumulative = cumulative + atomicLoad(&tone_histogram.bins[index]);
        let ev = ToneCommon::tone_bin_to_ev(index);
        if !found_005 && cumulative >= target_005 { p005_field = ev; found_005 = true; }
        if !found_05 && cumulative >= target_05 { p05_field = ev; found_05 = true; }
        if !found_50 && cumulative >= target_50 { p50_field = ev; found_50 = true; }
        if !found_95 && cumulative >= target_95 { p95_field = ev; found_95 = true; }
        if !found_995 && cumulative >= target_995 { p995_field = ev; found_995 = true; }
    }

    tone_stats_out.percentiles_0_field = vec4<f32>(p005_field, p05_field, p50_field, p95_field);
    tone_stats_out.percentiles_1_field = vec4<f32>(p995_field, max(p995_field - p005_field, 1.0), f32(total), 0.0);
}

// Image lights: light sources in the photograph (lamps, lit windows, signs)
// for effects that scatter light, such as Fog's Image lights.
//
// `accumulate_image_lights` sums each cell of a coarse full-image grid
// (Common::image_light_grid) in one-stop brightness bands of unexposed
// scene-linear Rec.2020, measured by the strongest channel so saturated neon
// counts as fully as white light. Export tiles add their cores to the same
// grid during the tone prepass, so every tile later sees the lights of the
// whole image. Once the tone statistics are reduced, `resolve_image_lights`
// keeps the light of bands well above both the scene's median and the median
// of the cell's surroundings: a lamp outshines its neighbourhood, while a
// bright sky, fog or white wall does not. What counts as a light therefore
// depends on the scene, not on exposure, which the receiving effect applies.
// Two separable Gaussians then spread it into a halo with a tight core and a
// wide tail.

const IMAGE_LIGHT_BANDS: u32 = 16u;
// Band b holds EVs in [IMAGE_LIGHT_BAND_MIN_EV + b, ... + b + 1); brighter and
// darker pixels join the top and bottom bands.
const IMAGE_LIGHT_BAND_MIN_EV: f32 = -6.0;
// A light is at least this far above the scene's median ...
const IMAGE_LIGHT_ABOVE_MEDIAN_EV: f32 = 2.5;
// ... and this far above the median of the surrounding cells.
const IMAGE_LIGHT_ABOVE_SURROUNDINGS_EV: f32 = 3.0;
// Surrounding cells on each side of a cell.
const IMAGE_LIGHT_SURROUNDINGS: i32 = 3;
// Width of the ramp from no light to full light, in stops.
const IMAGE_LIGHT_RAMP_EV: f32 = 2.0;
// Halo core and tail: standard deviations as fractions of the grid's longer
// edge, and the tail's share of the light.
const IMAGE_LIGHT_CORE_SIGMA: f32 = 0.012;
const IMAGE_LIGHT_TAIL_SIGMA: f32 = 0.06;
const IMAGE_LIGHT_TAIL_SHARE: f32 = 0.45;

// Each cell stores IMAGE_LIGHT_BANDS consecutive sums of colour (xyz) and pixel count (w).
@group(0) @binding(38) var<storage, read_write> image_light_bands: array<vec4<f32>>;
@group(0) @binding(39) var image_light_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(40) var image_light_in: texture_2d<f32>;
@group(0) @binding(41) var image_light_core_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(42) var image_light_tail_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(43) var image_light_core_in: texture_2d<f32>;
@group(0) @binding(44) var image_light_tail_in: texture_2d<f32>;

fn image_light_band_offset(cell: vec2<u32>) -> u32 {
    return (cell.y * Common::IMAGE_LIGHT_GRID_LONG + cell.x) * IMAGE_LIGHT_BANDS;
}

@compute @workgroup_size(8, 8, 1)
fn accumulate_image_lights(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let grid = Common::image_light_grid();
    if gid.x >= grid.x || gid.y >= grid.y { return; }
    let span_x = Common::full_image_grid_pixel_span(
        gid.x,
        grid.x,
        Common::camera_uniforms.full_width,
    );
    let span_y = Common::full_image_grid_pixel_span(
        gid.y,
        grid.y,
        Common::camera_uniforms.full_height,
    );
    // Only this tile's core counts, so overlapping tile halos add nothing twice.
    let bounds = vec4<i32>(Common::camera_uniforms.tone_histogram_bounds);
    let origin = Common::tile_origin();
    let tile_end = origin + vec2<i32>(
        i32(Common::camera_uniforms.width),
        i32(Common::camera_uniforms.height),
    );
    let lo = max(max(vec2<i32>(span_x.x, span_y.x), bounds.xy), origin);
    let hi = min(min(vec2<i32>(span_x.y, span_y.y), bounds.zw), tile_end);
    if any(hi <= lo) { return; }

    var bands: array<vec4<f32>, IMAGE_LIGHT_BANDS>;
    for (var y = lo.y; y < hi.y; y = y + 1) {
        for (var x = lo.x; x < hi.x; x = x + 1) {
            let rgb = max(tone_unexposed_working_at(vec2<i32>(x, y) - origin), vec3<f32>(0.0));
            let strongest = max(rgb.r, max(rgb.g, rgb.b));
            let ev = log2(max(strongest, 1e-9) / ToneCommon::SCENE_MIDDLE_GREY);
            let band = u32(clamp(ev - IMAGE_LIGHT_BAND_MIN_EV, 0.0, f32(IMAGE_LIGHT_BANDS - 1u)));
            bands[band] = bands[band] + vec4<f32>(rgb, 1.0);
        }
    }
    // Tiles are dispatched one after another, so each cell has one writer.
    let offset = image_light_band_offset(gid.xy);
    for (var band = 0u; band < IMAGE_LIGHT_BANDS; band = band + 1u) {
        image_light_bands[offset + band] += bands[band];
    }
}

// Median EV of the cells around `cell`, from their band counts.
fn image_light_surroundings_ev(cell: vec2<i32>, grid: vec2<i32>) -> f32 {
    var counts: array<f32, IMAGE_LIGHT_BANDS>;
    var total = 0.0;
    for (var dy = -IMAGE_LIGHT_SURROUNDINGS; dy <= IMAGE_LIGHT_SURROUNDINGS; dy = dy + 1) {
        for (var dx = -IMAGE_LIGHT_SURROUNDINGS; dx <= IMAGE_LIGHT_SURROUNDINGS; dx = dx + 1) {
            let neighbour = cell + vec2<i32>(dx, dy);
            if any(neighbour < vec2<i32>(0)) || any(neighbour >= grid) { continue; }
            let offset = image_light_band_offset(vec2<u32>(neighbour));
            for (var band = 0u; band < IMAGE_LIGHT_BANDS; band = band + 1u) {
                let count = image_light_bands[offset + band].w;
                counts[band] = counts[band] + count;
                total = total + count;
            }
        }
    }
    var cumulative = 0.0;
    for (var band = 0u; band < IMAGE_LIGHT_BANDS; band = band + 1u) {
        cumulative = cumulative + counts[band];
        if cumulative >= 0.5 * total {
            return IMAGE_LIGHT_BAND_MIN_EV + f32(band) + 0.5;
        }
    }
    return IMAGE_LIGHT_BAND_MIN_EV + f32(IMAGE_LIGHT_BANDS) - 0.5;
}

@compute @workgroup_size(8, 8, 1)
fn resolve_image_lights(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let grid = Common::image_light_grid();
    if gid.x >= grid.x || gid.y >= grid.y { return; }
    let median = tone_stats_out.percentiles_0_field.z;
    let surroundings = image_light_surroundings_ev(vec2<i32>(gid.xy), vec2<i32>(grid));
    let threshold = max(
        median + IMAGE_LIGHT_ABOVE_MEDIAN_EV,
        surroundings + IMAGE_LIGHT_ABOVE_SURROUNDINGS_EV,
    );
    let offset = image_light_band_offset(gid.xy);
    var light = vec3<f32>(0.0);
    var count = 0.0;
    for (var band = 0u; band < IMAGE_LIGHT_BANDS; band = band + 1u) {
        let ev = IMAGE_LIGHT_BAND_MIN_EV + f32(band) + 0.5;
        let share = smoothstep(threshold, threshold + IMAGE_LIGHT_RAMP_EV, ev);
        let sums = image_light_bands[offset + band];
        light += sums.xyz * share;
        count += sums.w;
    }
    // Mean emitted light over the cell.
    textureStore(image_light_out, vec2<i32>(gid.xy), vec4<f32>(light / max(count, 1.0), 1.0));
}

fn image_light_gaussian(offset: f32, sigma: f32) -> f32 {
    return exp(-0.5 * offset * offset / (sigma * sigma)) / (sigma * 2.5066282746);
}

// One axis of both Gaussians, in two helpers that each read only the textures
// bound to their pass: a texture passed to a function crashes the Mali-G710
// shader compiler (`no_handle_arguments` test). No light comes from beyond
// the frame, so taps outside the grid add nothing and the kernels keep their
// full weight.
fn image_light_blur_reach(sigma: f32) -> i32 {
    return i32(ceil(3.0 * sigma));
}

fn image_light_tap_inside(tap: vec2<i32>, axis: vec2<i32>, cells: i32) -> bool {
    let along = dot(tap, axis);
    return along >= 0 && along < cells;
}

// The horizontal pass: blurs the resolved map.
fn image_light_blur_resolved(pos: vec2<i32>, axis: vec2<i32>, cells: i32, sigma: f32) -> vec3<f32> {
    let reach = image_light_blur_reach(sigma);
    var sum = vec3<f32>(0.0);
    for (var offset = -reach; offset <= reach; offset = offset + 1) {
        let tap = pos + axis * offset;
        if !image_light_tap_inside(tap, axis, cells) { continue; }
        sum += textureLoad(image_light_in, tap, 0).xyz * image_light_gaussian(f32(offset), sigma);
    }
    return sum;
}

// The vertical pass: blurs the tail map when `tail`, otherwise the core map.
fn image_light_blur_split(
    tail: bool,
    pos: vec2<i32>,
    axis: vec2<i32>,
    cells: i32,
    sigma: f32,
) -> vec3<f32> {
    let reach = image_light_blur_reach(sigma);
    var sum = vec3<f32>(0.0);
    for (var offset = -reach; offset <= reach; offset = offset + 1) {
        let tap = pos + axis * offset;
        if !image_light_tap_inside(tap, axis, cells) { continue; }
        var texel: vec3<f32>;
        if tail {
            texel = textureLoad(image_light_tail_in, tap, 0).xyz;
        } else {
            texel = textureLoad(image_light_core_in, tap, 0).xyz;
        }
        sum += texel * image_light_gaussian(f32(offset), sigma);
    }
    return sum;
}

fn image_light_sigmas() -> vec2<f32> {
    let long = f32(Common::IMAGE_LIGHT_GRID_LONG);
    return vec2<f32>(IMAGE_LIGHT_CORE_SIGMA, IMAGE_LIGHT_TAIL_SIGMA) * long;
}

@compute @workgroup_size(8, 8, 1)
fn blur_image_lights_horizontal(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let grid = Common::image_light_grid();
    if gid.x >= grid.x || gid.y >= grid.y { return; }
    let pos = vec2<i32>(gid.xy);
    let sigmas = image_light_sigmas();
    let axis = vec2<i32>(1, 0);
    let cells = i32(grid.x);
    textureStore(image_light_core_out, pos,
        vec4<f32>(image_light_blur_resolved(pos, axis, cells, sigmas.x), 1.0));
    textureStore(image_light_tail_out, pos,
        vec4<f32>(image_light_blur_resolved(pos, axis, cells, sigmas.y), 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn blur_image_lights_vertical(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let grid = Common::image_light_grid();
    if gid.x >= grid.x || gid.y >= grid.y { return; }
    let pos = vec2<i32>(gid.xy);
    let sigmas = image_light_sigmas();
    let axis = vec2<i32>(0, 1);
    let cells = i32(grid.y);
    let core = image_light_blur_split(false, pos, axis, cells, sigmas.x);
    let tail = image_light_blur_split(true, pos, axis, cells, sigmas.y);
    textureStore(image_light_out, pos,
        vec4<f32>(mix(core, tail, IMAGE_LIGHT_TAIL_SHARE), 1.0));
}

// Samples along each edge of a cell of a full-image grid whose cells need not
// read every pixel.
const CELL_SAMPLES_PER_EDGE: i32 = 16;

// The samples this tile takes in a cell of a full-image grid, in global pixels:
// every `step` from `first`, before `end`. They lie on a lattice anchored at the
// cell's first pixel, so every tile and the preview take the same ones. Only the
// tile's core counts, so overlapping tile halos add nothing twice.
struct CellSamples {
    first: vec2<i32>,
    end: vec2<i32>,
    step: vec2<i32>,
}

fn tile_cell_samples(cell: vec2<u32>, grid: vec2<u32>) -> CellSamples {
    let span_x = Common::full_image_grid_pixel_span(
        cell.x,
        grid.x,
        Common::camera_uniforms.full_width,
    );
    let span_y = Common::full_image_grid_pixel_span(
        cell.y,
        grid.y,
        Common::camera_uniforms.full_height,
    );
    let start = vec2<i32>(span_x.x, span_y.x);
    let end = vec2<i32>(span_x.y, span_y.y);
    let step = max((end - start) / CELL_SAMPLES_PER_EDGE, vec2<i32>(1));
    let core = vec4<i32>(Common::camera_uniforms.tone_histogram_bounds);
    let origin = Common::tile_origin();
    let tile_end = origin + vec2<i32>(
        i32(Common::camera_uniforms.width),
        i32(Common::camera_uniforms.height),
    );
    let lo = max(max(start, core.xy), origin);
    let hi = min(min(end, core.zw), tile_end);
    // The first lattice sample at or after `lo`.
    let first = start + (lo - start + step - vec2<i32>(1)) / step * step;
    return CellSamples(first, hi, step);
}

// Contours (Common::ContourCell): every export tile adds the samples of its core
// to the shared grid during the tone prepass, as the image lights do, so emitters
// tracing the photo's contours light the scene from the whole image. Contrast is
// measured in unexposed luminance; Neon's soft black floor depends on exposure,
// which the reader applies per bin.
@group(0) @binding(78) var<storage, read_write> contour_cells: array<Common::ContourCell>;

fn contour_luminance_at(pos: vec2<i32>) -> f32 {
    let rgb = max(tone_unexposed_working_at(Common::clamp_pos(pos)), vec3<f32>(0.0));
    return Common::safe_luma(rgb);
}

@compute @workgroup_size(8, 8, 1)
fn accumulate_contours(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let grid = Common::contour_grid();
    if gid.x >= grid.x || gid.y >= grid.y { return; }
    let samples = tile_cell_samples(gid.xy, grid);
    if any(samples.end <= samples.first) { return; }
    let r = Common::contour_radius();

    var counts: array<f32, Common::CONTOUR_BINS>;
    var total = 0.0;
    for (var y = samples.first.y; y < samples.end.y; y = y + samples.step.y) {
        for (var x = samples.first.x; x < samples.end.x; x = x + samples.step.x) {
            let p = vec2<i32>(x, y) - Common::tile_origin();
            let tl = contour_luminance_at(p + vec2<i32>(-r, -r));
            let tc = contour_luminance_at(p + vec2<i32>(0, -r));
            let tr = contour_luminance_at(p + vec2<i32>(r, -r));
            let ml = contour_luminance_at(p + vec2<i32>(-r, 0));
            let mc = contour_luminance_at(p);
            let mr = contour_luminance_at(p + vec2<i32>(r, 0));
            let bl = contour_luminance_at(p + vec2<i32>(-r, r));
            let bc = contour_luminance_at(p + vec2<i32>(0, r));
            let br = contour_luminance_at(p + vec2<i32>(r, r));
            // Neon's Sobel (`contour_cores`) on log2 luminance.
            let gradient = vec2<f32>(
                (log2(tr) - log2(tl)) + 2.0 * (log2(mr) - log2(ml)) + (log2(br) - log2(bl)),
                (log2(bl) - log2(tl)) + 2.0 * (log2(bc) - log2(tc)) + (log2(br) - log2(tr)),
            ) * 0.125;
            total += 1.0;
            let contrast_bin = Common::contour_contrast_bin(length(gradient));
            if contrast_bin < 0 { continue; }
            let brighter = max(
                max(max(tl, tc), max(tr, ml)),
                max(max(mc, mr), max(max(bl, bc), br)),
            );
            let bin = u32(contrast_bin) * Common::CONTOUR_BRIGHTNESS_BINS
                + Common::contour_brightness_bin(brighter);
            counts[bin] += 1.0;
        }
    }
    // Tiles are dispatched one after another, so each cell has one writer.
    let index = gid.y * Common::CONTOUR_GRID_LONG + gid.x;
    for (var bin = 0u; bin < Common::CONTOUR_BINS; bin = bin + 1u) {
        contour_cells[index].bins[bin / 4u][bin % 4u] += counts[bin];
    }
    contour_cells[index].bins[Common::CONTOUR_CELL_VECTORS - 1u].x += total;
    // The tap spacing in reference pixels, the same for every tile, so a reader
    // at another resolution scales the lines' width correctly.
    contour_cells[index].bins[Common::CONTOUR_CELL_VECTORS - 1u].y =
        f32(r) / Common::resolution_scale(0.55, 3.0);
}

// Surroundings (Common::surroundings_grid): the base that Surface's Glow measures
// broad light against, too wide for an export tile's halo. Every tile adds the
// samples of its core as the tone guide measures them, in unexposed stops from
// scene middle grey, and the resolve blurs them with the edge stop of a guided
// filter (He, Sun and Tang, "Guided Image Filtering", IEEE TPAMI 35(6), 2013,
// doi:10.1109/TPAMI.2012.213): where the surroundings vary by more than
// SURROUNDINGS_EPSILON, a brighter area is an object of its own rather than a
// sheen on one, and less of its difference counts.

// Standard deviation of the blur in cells, about 6% of the longer edge.
const SURROUNDINGS_SIGMA: f32 = 2.0;
const SURROUNDINGS_REACH: i32 = 5;
// Variance in stops² at which half of a difference counts.
const SURROUNDINGS_EPSILON: f32 = 0.2;

// Each cell's sum in stops (x) and sample count (y).
@group(0) @binding(141) var<storage, read_write> surroundings_cells: array<vec2<f32>>;
// The mean in stops (x) and the share of a difference from it that counts (y).
@group(0) @binding(142) var surroundings_out: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn accumulate_surroundings(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let grid = Common::surroundings_grid();
    if gid.x >= grid.x || gid.y >= grid.y { return; }
    let samples = tile_cell_samples(gid.xy, grid);
    var sum = vec2<f32>(0.0);
    for (var y = samples.first.y; y < samples.end.y; y = y + samples.step.y) {
        for (var x = samples.first.x; x < samples.end.x; x = x + samples.step.x) {
            sum = sum + vec2<f32>(tone_ev_at(vec2<i32>(x, y) - Common::tile_origin()), 1.0);
        }
    }
    // Tiles are dispatched one after another, so each cell has one writer.
    surroundings_cells[gid.y * Common::SURROUNDINGS_GRID_LONG + gid.x] += sum;
}

@compute @workgroup_size(8, 8, 1)
fn resolve_surroundings(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let grid = Common::surroundings_grid();
    if gid.x >= grid.x || gid.y >= grid.y { return; }
    let cell = vec2<i32>(gid.xy);
    // Weighted sums of the cells' means and squared means, and the weights.
    var sums = vec3<f32>(0.0);
    for (var dy = -SURROUNDINGS_REACH; dy <= SURROUNDINGS_REACH; dy = dy + 1) {
        for (var dx = -SURROUNDINGS_REACH; dx <= SURROUNDINGS_REACH; dx = dx + 1) {
            let tap = cell + vec2<i32>(dx, dy);
            if any(tap < vec2<i32>(0)) || any(tap >= vec2<i32>(grid)) { continue; }
            let data = surroundings_cells[u32(tap.y) * Common::SURROUNDINGS_GRID_LONG + u32(tap.x)];
            if data.y <= 0.0 { continue; }
            let mean = data.x / data.y;
            let distance = f32(dx * dx + dy * dy) / (SURROUNDINGS_SIGMA * SURROUNDINGS_SIGMA);
            sums = sums + exp(-0.5 * distance) * vec3<f32>(mean, mean * mean, 1.0);
        }
    }
    let mean = sums.x / max(sums.z, 1e-6);
    let variance = max(sums.y / max(sums.z, 1e-6) - mean * mean, 0.0);
    let share = SURROUNDINGS_EPSILON / (variance + SURROUNDINGS_EPSILON);
    textureStore(surroundings_out, cell, vec4<f32>(mean, share, 0.0, 1.0));
}
