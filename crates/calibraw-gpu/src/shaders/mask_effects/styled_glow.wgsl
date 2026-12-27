// Glow with styles: Bloom, Diffusion, Halation, Motion, Streak, Star and
// Shape (styled_glow.rs in calibraw-core sets what the controls mean and packs
// them).
//
// Colour: everything is scene-linear Rec.2020, the creative pass's input, in
// which the glow's energy adds up physically.
//
// Source. A slot emits S = C · knee(Y) · mask, where C is the creative pass's
// input with negatives cut, Y its luminance and knee a smoothstep two stops
// wide around the Range threshold, in log2 luminance. The mask weighs the
// emitters only: the spread light reaches past it.
//
// Spread (Bloom, Diffusion, Halation). The glow's point spread function K is
// a sum of Gaussians whose energy per octave of deviation follows
// 2^(slope · (u − REACH)) for u = log2 σ between FINEST and REACH, the
// widest (σ in shorter edges), normalized; the slope is 1 for Diffusion and
// 0 otherwise (`styled_glow_profile_slope`).
// It is evaluated on two pyramids of S, one layer per Glow slot in slot order:
// - near: built in this tile from its own pixels at half, quarter, eighth and
//   sixteenth resolution (`styled_glow_near_*`), each level's texel grid
//   aligned to the full image so every export tile reads the same values. Its
//   reach is 71 pixels at most with the wide sum's read below, within the
//   export halo (GLOW_SUPPORT in calibraw-core tiles.rs).
// - far: the full-image map, S averaged over a coarse grid of the whole image
//   (`styled_glow_map_*`), then halved level by level. The pipeline that renders
//   the whole image builds it from its own creative input; an export builds it
//   in a prepass over its tiles, and zoomed views share the full frame's.
// Every level is read with a cubic B-spline, so its footprint is smooth; its
// deviation follows from the filters that built it (`styled_glow_*_deviation`).
// A pixel reads only level 1 and the wide sum: `build_styled_glow_wide` adds up
// every wider level, weighed, once per texel of level 2. That sum is read with
// a cubic B-spline too, which adds h^2 / 3 to a level's variance, h its texel's
// edge, so the pass reads the levels that much narrower and each keeps its
// deviation (`styled_glow_narrow_taps`).
// Each level stands for the octaves of the profile closest to its deviation
// (`styled_glow_profile_mass`), so K keeps its shape and its unit energy at
// every resolution. Without the map (a spread the near pyramid covers at this
// resolution), the widest near level takes the rest.
//
// Streaks (Motion, Streak, Star). Built from the full-image map alone, so
// every export tile and zoomed view reads the same streaks; they are as thin
// as one cell of it. The map texture holds them in its second half of layers,
// mip 0 (`styled_glow_streak_layer`). Kawase's streak filter (DOUBLE-S.T.E.A.L,
// GDC 2003; Blender's Streaks glare) spreads the map along the direction d:
// pass n gathers 4 taps 4^n cells apart, weighted a^(j·4^n) and normalized,
// so six passes give the one-sided kernel ∝ a^t over t < 4096 cells, with
// a = e^(−cell/λ), λ the REACH lane. Motion runs them once, light trailing
// toward d. Streak runs them again toward −d; the two one-sided exponentials
// convolve to exactly the two-sided e^(−|t|/λ). A Gaussian across d
// (Softness) runs first. A pass's taps are bilinear, which adds a little
// width off the grid's axes.
// Star runs Streak's filter along each of its AXES lines in turn, line k
// turned k·π / AXES from d, and adds them up (`add_styled_glow_streak`).
// The pass across scales a line by 1 / AXES, so the lines share the light.
// A slot takes part in the passes of its own lines only; the sum carries
// the others' streaks through.
//
// Shapes (Shape). `build_styled_glow_shape` spreads the full-image map into
// a shape around each light (the FINEST lane: heart, star, sparkle, polygon,
// ring or circle) and writes it, per map cell, into the slot's streak layer,
// which a Shape does not otherwise use. Kernel: in shape space, unit
// circumradius around the light with y up, a cell's offset δ from a light
// (full-image pixels, y down) turned by −DIRECTION (clockwise-positive, as
// the streaks), y negated and divided by REACH · the shorter edge. d(u), the signed
// distance to the shape in shape radii (`styled_glow_shape_distance`), gives
// the weight K = 1 − smoothstep(−h − fade, h, d): h half a gather tap, so the rim
// is anti-aliased, fade the SOFTNESS lane, over which the shape brightens
// from its rim inward. Every shape is mirror-symmetric about its up axis.
// Each primary's kernel is the shape scaled by Dispersion's factor.
// Gather: at the map mip m where the radius is 16 to 32 texels, every mip-m
// texel within the shape's square; work per cell is bounded whatever the
// image's resolution. The Draft tier gathers at mip m + 1, as Lens Blur's
// does, so its rims are twice as wide; what counts as a light and how bright
// its shape is do not depend on the gather's mip, so both tiers draw the same
// shapes.
// Brightness (`styled_glow_shape_light`). The map's alpha holds each cell's
// squared luminance, so at every level V = mean(Y^2) / mean(Y) is the level of
// the cells the light comes from and mean(Y) / V the share of them it fills.
// Read around a tap with a deviation of STYLED_GLOW_SHAPE_SURROUND radii, a
// small fill means a light, a large one a lit area. A lit area spreads by a unit-energy
// kernel (sum K S / sum K), as Bloom does. A light's S, each cell weighted by its
// luminance, is divided by the sum of Y^2 around it and scaled to
// L V / (V + L), L = STYLED_GLOW_SHAPE_LEVEL, so it draws its shape once at
// that level, in its own colour, however many cells it fills. The weight
// gives a lamp its shape rather than its halo; lights crowded within one
// surround share one shape's level. Overlapping shapes add up and roll off
// (`styled_glow_shape_overlap`). This is
// the shape's one exception to unit energy; each primary's shape keeps its
// energy
// under Dispersion. DIRECTION is the shape's rotation turned into the source
// frame for the output's geometry (`with_vignette_geometry` in params.rs),
// so a shape stays upright after the photo is turned or flipped.
//
// Dispersion. Each primary's kernel is scaled by (λ / λ_green)^DISPERSION,
// λ the primary's wavelength, as diffraction scales a pattern by the
// wavelength: Bloom, Diffusion and Halation shift its profile by
// DISPERSION · log2(λ / λ_green) octaves, streaks lengthen λ by that factor.
// Each kernel keeps unit energy. The working space is Rec.2020, whose
// primaries are the spectral lines at 630, 532 and 467 nm.
//
// Split. The spread light's red is read from p − D, its blue from p + D and
// its green at p, so red moves by D and blue by −D while the photo stays; D
// points along SPLIT_DIRECTION (Shift), or away from the full image's centre
// and grows with the distance to it, SPLIT shorter edges at the corners
// (Lens), as Color Fringe's D. D may reach farther than an export tile's
// halo, so a split glow reads the full-image map alone, at every channel's
// position. Streaks are the map's anyway. For Bloom, Diffusion and Halation
// `build_styled_glow_split` spreads the map once on its own grid, each
// channel by its primary's kernel from the map's mips (the first taking the
// profile's octaves finer than its own), into the slot's streak layer, which
// it does not otherwise use; a pixel then reads that layer at each channel's
// position. Its B-spline read adds about 0.6 of a cell's deviation to the
// finest octaves. Without the map the glow is not split.
//
// Edges. Levels clamp at the tile and image edges: light beyond the frame
// continues the edge, so Diffusion does not darken the borders and streaks
// do not fade toward them. Shapes take no light from beyond the frame, which
// a clamp would smear into shapes along the edge; the kernel's sum still
// counts the taps there, so an even area keeps its level up to the edge only
// where it fills the kernel.
//
// Composite, with K*S the spread light and a the STRENGTH lane:
// - Bloom:     C + a · tint · K*S
// - Diffusion: C + a · (tint · K*S − S), which moves light without adding it
//              (tint has luminance 1 until Amount passes 100, whose boost
//              styled_glow.rs packs into the tint);
// - Halation:  C + a · tint · max(Y(K*S) − Y(S), 0), the halo beyond bright
//              edges, so a flat bright area takes no cast;
// - Motion, Streak, Star: C + a · tint · streaks;
// - Shape:     C + a · tint · shapes.
// With Dispersion, K*S and Y(K*S) of each channel take that primary's kernel.
//
// Core (`styled_glow_core`). Below 1, the light a slot adds (a · tint · K*S,
// the halo, the streaks; for Diffusion before S is taken away) rolls off
// below a limit L = c · 2^(CORE / (1 − CORE)): c at CORE 0, twice it at 0.5,
// eight times at 0.75, without bound at 1. Its brightest channel m past the
// knee k = STYLED_GLOW_CORE_KNEE · L becomes L − (L − k)·e^(−(m − k)/(L − k)),
// which leaves the knee with slope 1 and never reaches L. c is the scene value
// the edit's sigmoid maps to the start of its path to white
// (Tonemap::sigmoid_path_to_white), the display value of that start for the
// other view transforms, so at CORE 0 a glow keeps its colour however bright.
// All channels scale alike, so the hue holds. The sigmoid sees the photo
// under the glow too, so where both are bright the sum may still roll off to
// white.

const STYLED_GLOW_BLOOM: f32 = 0.0;
const STYLED_GLOW_DIFFUSION: f32 = 1.0;
const STYLED_GLOW_HALATION: f32 = 2.0;
const STYLED_GLOW_MOTION: f32 = 3.0;
const STYLED_GLOW_STREAK: f32 = 4.0;
const STYLED_GLOW_STAR: f32 = 5.0;
const STYLED_GLOW_SHAPE: f32 = 6.0;
// A Shape's FINEST values (GlowShape in styled_glow.rs).
const STYLED_GLOW_SHAPE_HEART: f32 = 0.0;
const STYLED_GLOW_SHAPE_STAR: f32 = 1.0;
const STYLED_GLOW_SHAPE_SPARKLE: f32 = 2.0;
const STYLED_GLOW_SHAPE_POLYGON: f32 = 3.0;
const STYLED_GLOW_SHAPE_RING: f32 = 4.0;
// The fall-through of styled_glow_shape_distance.
const STYLED_GLOW_SHAPE_CIRCLE: f32 = 5.0;
// The inner radius of a Ring (Lens Blur's `DEFOCUS_RING_INNER`), and of a
// Star's and a Sparkle's notches between their tips, in shape radii; a
// Star's is the regular pentagram's.
const STYLED_GLOW_RING_INNER: f32 = 0.55;
const STYLED_GLOW_STAR_INNER: f32 = 0.382;
const STYLED_GLOW_SPARKLE_INNER: f32 = 0.2;
// The heart's square turned 45°, as half its diagonal in shape radii, and
// how far its centre lies below the light. Discs on the midpoints of its
// upper edges, of half the edge's length, make the lobes. Its bounding box
// then spans 1.2071 half-diagonals up and across from the square's centre
// and 1 down; the light sits at the box's centre, 0.10355 above the
// square's, and the lobes' far rims, sqrt(0.25 + 0.39645²) + sqrt(0.5) =
// 1.34521 half-diagonals from it, lie on the unit circle.
const STYLED_GLOW_HEART_HALF_DIAGONAL: f32 = 0.74338;
const STYLED_GLOW_HEART_DROP: f32 = 0.076979;
// The radius in gather texels a shape's mip is chosen for (16 to 32).
const STYLED_GLOW_SHAPE_TAPS: f32 = 32.0;
// Half the steps per axis of the quadrature over a shape's square.
const STYLED_GLOW_SHAPE_AREA_STEPS: i32 = 8;
// The shape pass's `styled_glow_level.x` in the Draft tier
// (`STYLED_GLOW_SHAPE_DRAFT` in styled_glow.rs).
const STYLED_GLOW_SHAPE_DRAFT: u32 = 1u;
// The deviation of a light's surroundings, in shape radii.
const STYLED_GLOW_SHAPE_SURROUND: f32 = 0.35;
// The share of its surroundings a light fills up to which it draws its shape,
// and from which it glows as a lit area instead. A disc of radius r fills
// 1 - e^(-r^2 / 2 sigma^2): 0.22 at a quarter of the shape's radius, and the
// edge of a large area fills half.
const STYLED_GLOW_SHAPE_FILL: vec2<f32> = vec2<f32>(0.2, 0.45);
// The scene luminance a light's shape nears as the light brightens.
const STYLED_GLOW_SHAPE_LEVEL: f32 = 2.0;
// The scene luminance over which overlapping shapes roll off, to at most
// twice it.
const STYLED_GLOW_SHAPE_OVERLAP: f32 = 1.0;
// Diffusion's profile gives each octave half the energy of the next wider
// one, a wide, soft veil; the others give every octave the same, which falls
// off as 1/r² like lens glare and film halation.
const STYLED_GLOW_DIFFUSION_SLOPE: f32 = 1.0;
// log2(λ / λ_green) of the Rec.2020 primaries, 630, 532 and 467 nm.
const STYLED_GLOW_PRIMARY_OCTAVES: vec3<f32> = vec3<f32>(0.24392558, 0.0, -0.18800370);
const STYLED_GLOW_PI: f32 = 3.141592653589793;
// SPLIT_MODE values (GlowSplitMode in styled_glow.rs).
const STYLED_GLOW_SPLIT_LENS: f32 = 1.0;
// Where Core's roll-off begins, as a share of the level it stays below: the
// glow's outer half keeps its falloff, as Oniric counts the inner half of a
// glow's falloff as its core.
const STYLED_GLOW_CORE_KNEE: f32 = 0.5;
// Most taps on either side of the Gaussian across a streak; Softness 100
// needs about 3 deviations of 20 cells on a 3:2 photo.
const STYLED_GLOW_ACROSS_TAPS: i32 = 64;
// Stops of the Range knee on either side of its threshold.
const STYLED_GLOW_KNEE_STOPS: f32 = 1.0;
// A profile bound past every level (log2 shorter edges).
const STYLED_GLOW_UNBOUNDED: f32 = 64.0;

// The near pyramid's level 1 (mip 0) and the wide sum on level 2's grid
// (mip 1), and the full-image map with its mips; one layer per Glow slot.
@group(0) @binding(118) var styled_glow_near_tex: texture_2d_array<f32>;
@group(0) @binding(119) var styled_glow_map_tex: texture_2d_array<f32>;
// The level a pyramid pass writes, the finer level it reads (the wide sum's
// pass: near levels 2 to 4, one mip each), and that level's number (x: 1 to 4
// for the near pyramid). For a streak pass, the level it
// writes and reads are streak layers and z is the line it filters (Star's,
// 0 for the others); along d, x is the taps' spacing in cells and y 1 when it
// gathers toward −d. For the shape pass, x is STYLED_GLOW_SHAPE_DRAFT in the
// Draft tier, 0 in Final.
@group(0) @binding(120) var styled_glow_level_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(121) var styled_glow_parent_tex: texture_2d_array<f32>;
@group(0) @binding(123) var<uniform> styled_glow_level: vec4<u32>;
// The streaks of the lines before this one, which `add_styled_glow_streak`
// adds this line's to.
@group(0) @binding(136) var styled_glow_sum_tex: texture_2d_array<f32>;
// The map's sums while tiles add to it: per layer and cell, the summed S and
// the pixel count.
@group(0) @binding(122) var<storage, read_write> styled_glow_cells: array<vec4<f32>>;

// --- Slots ---

// Whether the pyramids are built for this render (`effects_for_upload` in
// params.rs); until they are allocated placeholders are bound.
fn styled_glow_near_ready() -> bool {
    return Common::effects_uniforms.glow_diffusion.y > 0.5;
}

// Whether the full-image map is built and the spread reaches it.
fn styled_glow_map_ready() -> bool {
    return Common::effects_uniforms.glow_diffusion.z > 0.5;
}

// Layers the pyramids hold: the Glow slots, up to the textures' layers.
fn styled_glow_layer_count(capacity: u32) -> u32 {
    var layers = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            layers = layers + 1u;
        }
    }
    return min(layers, capacity);
}

// What slot `index` emits at tile pixel `pos` whose creative input is `rgb`.
fn styled_glow_source(rgb: vec3<f32>, pos: vec2<i32>, index: u32, params: MaskEffectParams) -> vec3<f32> {
    let positive = max(rgb, vec3<f32>(0.0));
    let threshold = mask_effect_lane(params, STYLED_GLOW_THRESHOLD_LANE);
    let knee = smoothstep(
        threshold - STYLED_GLOW_KNEE_STOPS,
        threshold + STYLED_GLOW_KNEE_STOPS,
        Common::log_luminance(positive),
    );
    if knee <= 0.0 { return vec3<f32>(0.0); }
    return positive * (knee * SceneAdjustments::local_mask_weight(pos, index));
}

fn styled_glow_source_at(pos: vec2<i32>, index: u32, params: MaskEffectParams) -> vec3<f32> {
    let clamped = Common::clamp_pos(pos);
    return styled_glow_source(SceneAdjustments::local_effects_at(clamped), clamped, index, params);
}

// --- Near pyramid ---

// The first texel of near level `level` in this tile, on the full image's grid
// of that level.
fn styled_glow_near_origin(level: u32) -> vec2<i32> {
    let origin = Common::tile_origin();
    return vec2<i32>(floor(vec2<f32>(origin) / f32(1u << level)));
}

// Level 1 from the creative input: per texel, the 4 × 4 pixels around its
// centre weighted 1 3 3 1 on each axis.
@compute @workgroup_size(8, 8, 1)
fn build_styled_glow_near_first(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let capacity = textureNumLayers(styled_glow_level_out);
    // Global texel g covers pixels 2g and 2g + 1; its taps are 2g - 1 to 2g + 2.
    let global = vec2<i32>(gid.xy) + styled_glow_near_origin(1u);
    let first = 2 * global - vec2<i32>(1) - Common::tile_origin();
    let weights = vec4<f32>(1.0, 3.0, 3.0, 1.0) / 8.0;
    // Emit layers in mask order in one traversal, as every pass here does.
    // Looking up each layer by scanning the slots again nests two dynamic
    // loops around the tap filter.
    var layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let params = mask_effect_params(index);
        var sum = vec3<f32>(0.0);
        for (var y = 0; y < 4; y = y + 1) {
            for (var x = 0; x < 4; x = x + 1) {
                let source = styled_glow_source_at(first + vec2<i32>(x, y), index, params);
                sum += source * (weights[x] * weights[y]);
            }
        }
        textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, vec4<f32>(sum, 0.0));
        layer = layer + 1u;
    }
}

// The average of the four bilinear taps ±0.75 texels around `centre` (in
// `parent`'s texel space, centres at integers), which weighs the 4 × 4 parent
// texels around it 1 3 3 1 on each axis when the centre lies between two.
fn styled_glow_halve(centre: vec2<f32>, layer: u32) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(styled_glow_parent_tex));
    var sum = vec4<f32>(0.0);
    for (var y = -1; y <= 1; y = y + 2) {
        for (var x = -1; x <= 1; x = x + 2) {
            let uv = (centre + 0.75 * vec2<f32>(f32(x), f32(y)) + vec2<f32>(0.5)) / size;
            sum += textureSampleLevel(
                styled_glow_parent_tex,
                SceneAdjustments::local_mask_sampler,
                uv,
                layer,
                0.0,
            );
        }
    }
    return 0.25 * sum;
}

// Near level `styled_glow_level.x` (2 to 4) from the one before.
@compute @workgroup_size(8, 8, 1)
fn build_styled_glow_near_level(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let level = styled_glow_level.x;
    let layers = styled_glow_layer_count(textureNumLayers(styled_glow_level_out));
    let global = vec2<i32>(gid.xy) + styled_glow_near_origin(level);
    // The centre of global texel g lies between parent texels 2g and 2g + 1.
    let centre = vec2<f32>(2 * global - styled_glow_near_origin(level - 1u)) + vec2<f32>(0.5);
    for (var layer = 0u; layer < layers; layer = layer + 1u) {
        textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, styled_glow_halve(centre, layer));
    }
}

// --- Full-image map ---

// The most cells of the map along the full image's longer edge
// (styled_glow.rs).
const STYLED_GLOW_MAP_LONG: u32 = 768u;

// No more cells than the image has pixels: a cell no pixel falls in would hold
// no light and draw a grid into the glow of a small preview.
fn styled_glow_map_grid() -> vec2<u32> {
    let long = max(Common::camera_uniforms.full_width, Common::camera_uniforms.full_height);
    return Common::full_image_grid(clamp(long, 1u, STYLED_GLOW_MAP_LONG));
}

fn styled_glow_cell_index(cell: vec2<u32>, layer: u32, size: vec2<u32>) -> u32 {
    return (layer * size.y + cell.y) * size.x + cell.x;
}

// The pixels whose centres cell `cell` covers in this tile's core, first in xy
// and past the last in zw, in the full image; empty unless every zw > xy.
fn styled_glow_cell_pixels(cell: vec2<u32>, grid: vec2<u32>) -> vec4<i32> {
    // Keep the pixel spans on the full-image sampling grid, including at odd
    // aspect ratios.
    let span_x = Common::full_image_grid_pixel_span(cell.x, grid.x, Common::camera_uniforms.full_width);
    let span_y = Common::full_image_grid_pixel_span(cell.y, grid.y, Common::camera_uniforms.full_height);
    // Only this tile's core counts, so overlapping tile halos add nothing twice.
    let bounds = vec4<i32>(Common::camera_uniforms.tone_histogram_bounds);
    let origin = Common::tile_origin();
    let tile_end = origin + vec2<i32>(
        i32(Common::camera_uniforms.width),
        i32(Common::camera_uniforms.height),
    );
    return vec4<i32>(
        max(max(vec2<i32>(span_x.x, span_y.x), bounds.xy), origin),
        min(min(vec2<i32>(span_x.y, span_y.y), bounds.zw), tile_end),
    );
}

// The summed S of slot `index` over `pixels` (`styled_glow_cell_pixels`).
fn styled_glow_cell_light(pixels: vec4<i32>, index: u32, params: MaskEffectParams) -> vec3<f32> {
    let origin = Common::tile_origin();
    var sum = vec3<f32>(0.0);
    for (var y = pixels.y; y < pixels.w; y = y + 1) {
        for (var x = pixels.x; x < pixels.z; x = x + 1) {
            sum += styled_glow_source_at(vec2<i32>(x, y) - origin, index, params);
        }
    }
    return sum;
}

// A cell of the map's first level from its mean S: in alpha its luminance
// squared, from which Shape tells lights from lit areas at the levels after it
// (`styled_glow_shape_light`).
fn styled_glow_map_cell(mean: vec3<f32>) -> vec4<f32> {
    // Squared below the f16 range's root.
    let luma = min(dot(mean, Common::LUMA), 255.0);
    return vec4<f32>(mean, luma * luma);
}

// The map's first level in one pass, for a render of the whole image: what
// `accumulate_styled_glow_map` and `resolve_styled_glow_map` give an export's
// tiles.
@compute @workgroup_size(8, 8, 1)
fn average_styled_glow_map(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let pixels = styled_glow_cell_pixels(gid.xy, size);
    let count = f32(max((pixels.z - pixels.x) * (pixels.w - pixels.y), 1));
    let capacity = textureNumLayers(styled_glow_level_out);
    var next_layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if next_layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let layer = next_layer;
        next_layer = next_layer + 1u;
        let light = styled_glow_cell_light(pixels, index, mask_effect_params(index));
        textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, styled_glow_map_cell(light / count));
    }
}

// Adds this tile's core to the map's sums: per cell, the S of the pixels
// whose centres it covers. Export tiles add only their cores, one tile after
// another, so the sums equal the whole image's in any tiling.
@compute @workgroup_size(8, 8, 1)
fn accumulate_styled_glow_map(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    // Index the allocation by its actual extent.
    let size = textureDimensions(styled_glow_parent_tex);
    let grid = styled_glow_map_grid();
    if any(gid.xy >= min(size, grid)) { return; }
    let pixels = styled_glow_cell_pixels(gid.xy, grid);
    if any(pixels.zw <= pixels.xy) { return; }
    let count = f32((pixels.z - pixels.x) * (pixels.w - pixels.y));
    let capacity = arrayLength(&styled_glow_cells) / (size.x * size.y);
    var next_layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if next_layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let layer = next_layer;
        next_layer = next_layer + 1u;
        let light = styled_glow_cell_light(pixels, index, mask_effect_params(index));
        let cell = styled_glow_cell_index(gid.xy, layer, size);
        styled_glow_cells[cell] = styled_glow_cells[cell] + vec4<f32>(light, count);
    }
}

// The map's first level from the sums: each cell's mean S.
@compute @workgroup_size(8, 8, 1)
fn resolve_styled_glow_map(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let layers = styled_glow_layer_count(textureNumLayers(styled_glow_level_out));
    for (var layer = 0u; layer < layers; layer = layer + 1u) {
        let sums = styled_glow_cells[styled_glow_cell_index(gid.xy, layer, size)];
        let mean = select(vec3<f32>(0.0), sums.xyz / sums.w, sums.w > 0.0);
        textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, styled_glow_map_cell(mean));
    }
}

// Map level `styled_glow_level.x` from the one before. Sizes halve and round
// down, so texel centres are placed through the levels' common uv.
@compute @workgroup_size(8, 8, 1)
fn build_styled_glow_map_level(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let parent = vec2<f32>(textureDimensions(styled_glow_parent_tex));
    let uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(size);
    let centre = uv * parent - vec2<f32>(0.5);
    let layers = styled_glow_layer_count(textureNumLayers(styled_glow_level_out));
    for (var layer = 0u; layer < layers; layer = layer + 1u) {
        textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, styled_glow_halve(centre, layer));
    }
}

// --- Streaks ---

fn styled_glow_streaks(params: MaskEffectParams) -> bool {
    let style = mask_effect_lane(params, STYLED_GLOW_STYLE_LANE);
    return style == STYLED_GLOW_MOTION || style == STYLED_GLOW_STREAK || style == STYLED_GLOW_STAR;
}

// Whether a streak slot has the line the current streak pass filters.
fn styled_glow_streak_has_line(params: MaskEffectParams) -> bool {
    return f32(styled_glow_level.z) < mask_effect_lane(params, STYLED_GLOW_AXES_LANE);
}

// The map layer that holds the streaks of Glow layer `layer`: the map holds
// as many streak layers as map layers, after them.
fn styled_glow_streak_layer(layer: u32) -> u32 {
    return textureNumLayers(styled_glow_map_tex) / 2u + layer;
}

// One cell of the map along `pixels`, a direction in full-image pixels, as a
// vector in cells, and its length in full-image pixels in z. Cells are
// nearly square; this keeps directions exact where they are not.
fn styled_glow_cell_step(pixels: vec2<f32>, grid: vec2<f32>) -> vec3<f32> {
    let cell = vec2<f32>(
        f32(max(Common::camera_uniforms.full_width, 1u)),
        f32(max(Common::camera_uniforms.full_height, 1u)),
    ) / grid;
    let unit = normalize(pixels / cell);
    return vec3<f32>(unit, length(unit * cell));
}

// The direction of the line the current streak pass filters.
fn styled_glow_streak_direction(params: MaskEffectParams) -> vec2<f32> {
    let turn = STYLED_GLOW_PI / mask_effect_lane(params, STYLED_GLOW_AXES_LANE);
    let angle = mask_effect_lane(params, STYLED_GLOW_DIRECTION_LANE) + f32(styled_glow_level.z) * turn;
    return vec2<f32>(cos(angle), sin(angle));
}

// Each primary's scale under Dispersion, (λ / λ_green)^DISPERSION; exactly 1
// without it.
fn styled_glow_dispersion_scale(params: MaskEffectParams) -> vec3<f32> {
    let dispersion = mask_effect_lane(params, STYLED_GLOW_DISPERSION_LANE);
    if dispersion == 0.0 { return vec3<f32>(1.0); }
    return exp2(dispersion * STYLED_GLOW_PRIMARY_OCTAVES);
}

// `parent` at cell `cell` (centres at integers), bilinear.
fn styled_glow_parent_at(cell: vec2<f32>, layer: u32) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(styled_glow_parent_tex));
    return textureSampleLevel(
        styled_glow_parent_tex,
        SceneAdjustments::local_mask_sampler,
        (cell + vec2<f32>(0.5)) / size,
        layer,
        0.0,
    );
}

// The first streak pass of a line: the map's first level blurred across the
// line by a Gaussian of the SOFTNESS deviation and scaled by the line's
// share of the light, into the streak layers, one per Glow slot.
@compute @workgroup_size(8, 8, 1)
fn blur_styled_glow_streak_across(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let grid = vec2<f32>(size);
    let short_edge = f32(max(
        min(Common::camera_uniforms.full_width, Common::camera_uniforms.full_height),
        1u,
    ));
    let centre = vec2<f32>(gid.xy);
    let capacity = textureNumLayers(styled_glow_level_out);
    var next_layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if next_layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let layer = next_layer;
        next_layer = next_layer + 1u;
        let params = mask_effect_params(index);
        if !styled_glow_streaks(params) || !styled_glow_streak_has_line(params) { continue; }
        let along = styled_glow_streak_direction(params);
        let cell_step = styled_glow_cell_step(vec2<f32>(-along.y, along.x), grid);
        let deviation = mask_effect_lane(params, STYLED_GLOW_SOFTNESS_LANE) * short_edge / cell_step.z;
        var sum = vec4<f32>(0.0);
        if deviation < 0.25 {
            sum = styled_glow_parent_at(centre, layer);
        } else {
            let reach = min(i32(ceil(3.0 * deviation)), STYLED_GLOW_ACROSS_TAPS);
            var total = 0.0;
            for (var tap = -reach; tap <= reach; tap = tap + 1) {
                let offset = f32(tap);
                let weight = exp(-0.5 * offset * offset / (deviation * deviation));
                sum += weight * styled_glow_parent_at(centre + offset * cell_step.xy, layer);
                total += weight;
            }
            sum /= total;
        }
        let share = 1.0 / mask_effect_lane(params, STYLED_GLOW_AXES_LANE);
        textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, sum * share);
    }
}

// One pass of the streak filter along a line: per streak slot that has it, 4
// taps `styled_glow_level.x` cells apart from each cell, back along d (light
// trails toward d) or, when `styled_glow_level.y` is 1, forward along it,
// weighted a^(j·spacing) per channel, a primary's λ scaled by Dispersion, and
// normalized. Motion slots take no pass toward −d and are copied.
@compute @workgroup_size(8, 8, 1)
fn build_styled_glow_streak(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let grid = vec2<f32>(size);
    let short_edge = f32(max(
        min(Common::camera_uniforms.full_width, Common::camera_uniforms.full_height),
        1u,
    ));
    let spacing = f32(styled_glow_level.x);
    let backward = styled_glow_level.y == 1u;
    let centre = vec2<f32>(gid.xy);
    let capacity = textureNumLayers(styled_glow_level_out);
    var next_layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if next_layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let layer = next_layer;
        next_layer = next_layer + 1u;
        let params = mask_effect_params(index);
        if !styled_glow_streaks(params) || !styled_glow_streak_has_line(params) { continue; }
        let style = mask_effect_lane(params, STYLED_GLOW_STYLE_LANE);
        if backward && style == STYLED_GLOW_MOTION {
            textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, styled_glow_parent_at(centre, layer));
            continue;
        }
        let cell_step = styled_glow_cell_step(styled_glow_streak_direction(params), grid);
        let streak_length = mask_effect_lane(params, STYLED_GLOW_REACH_LANE) * short_edge;
        // ln a per tap and channel: the pixels between taps over the length λ.
        let decay = -spacing * cell_step.z / max(streak_length * styled_glow_dispersion_scale(params), vec3<f32>(1e-3));
        let toward = select(-cell_step.xy, cell_step.xy, backward) * spacing;
        var sum = vec3<f32>(0.0);
        var total = vec3<f32>(0.0);
        for (var tap = 0; tap < 4; tap = tap + 1) {
            let weight = exp(decay * f32(tap));
            sum += weight * styled_glow_parent_at(centre + f32(tap) * toward, layer).rgb;
            total += weight;
        }
        textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, vec4<f32>(sum / total, 0.0));
    }
}

// Adds the streaks of the line the passes before filtered (`parent`) to those
// of the lines before it (`styled_glow_sum_tex`), for Star. A slot without
// that line keeps its sum, so its streaks reach the streak layers whichever
// texture holds the sum.
@compute @workgroup_size(8, 8, 1)
fn add_styled_glow_streak(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let cell = vec2<i32>(gid.xy);
    let capacity = textureNumLayers(styled_glow_level_out);
    var next_layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if next_layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let layer = next_layer;
        next_layer = next_layer + 1u;
        let params = mask_effect_params(index);
        if !styled_glow_streaks(params) { continue; }
        var sum = textureLoad(styled_glow_sum_tex, cell, layer, 0);
        if styled_glow_streak_has_line(params) {
            sum += textureLoad(styled_glow_parent_tex, cell, layer, 0);
        }
        textureStore(styled_glow_level_out, cell, layer, sum);
    }
}

// --- Reading the levels ---

// A cubic B-spline read as four bilinear taps (Sigg and Hadwiger): the taps'
// uv corners and the weights of their columns and rows. Textures are read
// where they are declared, never passed to a function (`no_handle_arguments`).
struct StyledGlowTaps {
    low: vec2<f32>,
    high: vec2<f32>,
    low_weight: vec2<f32>,
    high_weight: vec2<f32>,
}

// The taps at `coord` of a level `size` texels large, in its texel space with
// centres at integers.
fn styled_glow_bspline_taps(coord: vec2<f32>, size: vec2<f32>) -> StyledGlowTaps {
    return styled_glow_narrow_taps(coord, size, vec2<f32>(0.0));
}

// The same taps from the B-spline less `narrower` of its second derivative,
// which takes 2 `narrower` square texels from its variance of 1 / 3 and keeps
// its mean. Up to 1 / 96 (the levels `build_styled_glow_wide` reads so) the
// outer weights stay above -0.002, which a bilinear tap gives to the texel next
// to it instead.
fn styled_glow_narrow_taps(coord: vec2<f32>, size: vec2<f32>, narrower: vec2<f32>) -> StyledGlowTaps {
    let base = floor(coord);
    let f = coord - base;
    let f2 = f * f;
    let f3 = f2 * f;
    let w0 = (1.0 - 3.0 * f + 3.0 * f2 - f3) / 6.0 - narrower * (1.0 - f);
    let w1 = (4.0 - 6.0 * f2 + 3.0 * f3) / 6.0 - narrower * (3.0 * f - 2.0);
    let w2 = (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3) / 6.0 - narrower * (1.0 - 3.0 * f);
    let w3 = f3 / 6.0 - narrower * f;
    let g0 = w0 + w1;
    let g1 = w2 + w3;
    return StyledGlowTaps(
        (base - vec2<f32>(1.0) + w1 / g0 + vec2<f32>(0.5)) / size,
        (base + vec2<f32>(1.0) + w3 / g1 + vec2<f32>(0.5)) / size,
        g0,
        g1,
    );
}

// The taps of a quadratic B-spline at `coord`, whose variance is 1 / 4 of a
// square texel.
fn styled_glow_quadratic_taps(coord: vec2<f32>, size: vec2<f32>) -> StyledGlowTaps {
    let base = round(coord);
    let t = coord - base;
    let before = 0.5 * (vec2<f32>(0.5) - t) * (vec2<f32>(0.5) - t);
    let after = 0.5 * (vec2<f32>(0.5) + t) * (vec2<f32>(0.5) + t);
    let rest = vec2<f32>(1.0) - before;
    return StyledGlowTaps(
        (base - vec2<f32>(0.5)) / size,
        (base + after / rest + vec2<f32>(0.5)) / size,
        before,
        rest,
    );
}

// Near level 1, or with `level` 2 the wide sum, at tile pixel `pos`.
fn styled_glow_near_at(pos: vec2<i32>, layer: u32, level: u32) -> vec3<f32> {
    let mip = level - 1u;
    let global = vec2<f32>(pos + Common::tile_origin()) + vec2<f32>(0.5);
    let coord = global / f32(1u << level) - vec2<f32>(0.5)
        - vec2<f32>(styled_glow_near_origin(level));
    let taps = styled_glow_bspline_taps(coord, vec2<f32>(textureDimensions(styled_glow_near_tex, mip)));
    let sampler_ = SceneAdjustments::local_mask_sampler;
    let lod = f32(mip);
    let low_row = textureSampleLevel(styled_glow_near_tex, sampler_, taps.low, layer, lod).rgb * taps.low_weight.x
        + textureSampleLevel(styled_glow_near_tex, sampler_, vec2<f32>(taps.high.x, taps.low.y), layer, lod).rgb * taps.high_weight.x;
    let high_row = textureSampleLevel(styled_glow_near_tex, sampler_, vec2<f32>(taps.low.x, taps.high.y), layer, lod).rgb * taps.low_weight.x
        + textureSampleLevel(styled_glow_near_tex, sampler_, taps.high, layer, lod).rgb * taps.high_weight.x;
    return low_row * taps.low_weight.y + high_row * taps.high_weight.y;
}

// Map mip `mip` at tile pixel `pos`.
fn styled_glow_map_at(pos: vec2<i32>, layer: u32, mip: u32) -> vec3<f32> {
    return styled_glow_map_at_uv(full_image_uv(pos), layer, mip);
}

// Map mip `mip` at the full image's `uv`.
fn styled_glow_map_at_uv(uv: vec2<f32>, layer: u32, mip: u32) -> vec3<f32> {
    return styled_glow_map_narrow_at_uv(uv, layer, mip, vec2<f32>(0.0));
}

// The same less `variance`, in square uv, of the read's footprint.
fn styled_glow_map_narrow_at_uv(uv: vec2<f32>, layer: u32, mip: u32, variance: vec2<f32>) -> vec3<f32> {
    let size = vec2<f32>(textureDimensions(styled_glow_map_tex, mip));
    let taps = styled_glow_narrow_taps(uv * size - vec2<f32>(0.5), size, 0.5 * variance * size * size);
    let sampler_ = SceneAdjustments::local_mask_sampler;
    let lod = f32(mip);
    let low_row = textureSampleLevel(styled_glow_map_tex, sampler_, taps.low, layer, lod).rgb * taps.low_weight.x
        + textureSampleLevel(styled_glow_map_tex, sampler_, vec2<f32>(taps.high.x, taps.low.y), layer, lod).rgb * taps.high_weight.x;
    let high_row = textureSampleLevel(styled_glow_map_tex, sampler_, vec2<f32>(taps.low.x, taps.high.y), layer, lod).rgb * taps.low_weight.x
        + textureSampleLevel(styled_glow_map_tex, sampler_, taps.high, layer, lod).rgb * taps.high_weight.x;
    return low_row * taps.low_weight.y + high_row * taps.high_weight.y;
}

// log2 of the deviation of near level `level` in shorter edges: the levels'
// filters and the B-spline read (`styled_glow_near_top` in styled_glow.rs).
fn styled_glow_near_deviation(level: u32) -> f32 {
    let texels = f32(1u << (2u * level));
    return 0.5 * log2(0.25 * (texels - 1.0) + texels / 3.0) - log2(Common::processing_short_edge());
}

// log2 of the deviation of map mip `mip`, in shorter edges: the cell's box
// (1/12 of a cell), the levels' filters and the B-spline read.
fn styled_glow_map_deviation(mip: u32) -> f32 {
    let cells = f32(1u << (2u * mip));
    let variance = 1.0 / 12.0 + 0.25 * (cells - 1.0) + cells / 3.0;
    let grid = vec2<f32>(textureDimensions(styled_glow_map_tex));
    return 0.5 * log2(variance) - log2(min(grid.x, grid.y));
}

// The profile's energy below `u`, unnormalized: 2^(slope (u − widest)) per
// octave from `finest` to `widest`.
fn styled_glow_profile_below(u: f32, finest: f32, widest: f32, slope: f32) -> f32 {
    let clamped = clamp(u, finest, widest);
    if slope < 1e-4 { return clamped - finest; }
    return (exp2(slope * (clamped - widest)) - exp2(slope * (finest - widest))) / (slope * log(2.0));
}

fn styled_glow_profile_slope(params: MaskEffectParams) -> f32 {
    let style = mask_effect_lane(params, STYLED_GLOW_STYLE_LANE);
    return select(0.0, STYLED_GLOW_DIFFUSION_SLOPE, style == STYLED_GLOW_DIFFUSION);
}

// The share of each primary's profile between log2 deviations `lower` and
// `upper`; Dispersion moves a primary's profile by its `shift` octaves
// (`styled_glow_profile_shift`).
fn styled_glow_profile_share(lower: f32, upper: f32, shift: vec3<f32>, params: MaskEffectParams) -> vec3<f32> {
    let finest = mask_effect_lane(params, STYLED_GLOW_FINEST_LANE);
    let widest = mask_effect_lane(params, STYLED_GLOW_REACH_LANE);
    let slope = styled_glow_profile_slope(params);
    let total = styled_glow_profile_below(widest, finest, widest, slope);
    if total <= 0.0 { return vec3<f32>(0.0); }
    // A profile moved up by its shift holds between the bounds what the
    // unmoved one holds between the bounds moved down by it.
    let green = styled_glow_profile_below(upper - shift.g, finest, widest, slope)
        - styled_glow_profile_below(lower - shift.g, finest, widest, slope);
    var share = vec3<f32>(green);
    if any(shift != vec3<f32>(0.0)) {
        share.r = styled_glow_profile_below(upper - shift.r, finest, widest, slope)
            - styled_glow_profile_below(lower - shift.r, finest, widest, slope);
        share.b = styled_glow_profile_below(upper - shift.b, finest, widest, slope)
            - styled_glow_profile_below(lower - shift.b, finest, widest, slope);
    }
    return max(share, vec3<f32>(0.0)) / total;
}

// How many octaves Dispersion moves each primary's profile.
fn styled_glow_profile_shift(params: MaskEffectParams) -> vec3<f32> {
    return mask_effect_lane(params, STYLED_GLOW_DISPERSION_LANE) * STYLED_GLOW_PRIMARY_OCTAVES;
}

// Whether a level's share is worth reading it.
fn styled_glow_share_counts(share: vec3<f32>) -> bool {
    return any(share > vec3<f32>(1e-5));
}

// What a level of S with colour `level` adds to a slot's spread light with the
// `share` of each primary's kernel: each channel spread by its own primary's
// kernel, or for Halation the luminance each kernel spreads.
fn styled_glow_share_of(level: vec3<f32>, share: vec3<f32>, params: MaskEffectParams) -> vec3<f32> {
    if mask_effect_lane(params, STYLED_GLOW_STYLE_LANE) == STYLED_GLOW_HALATION {
        return share * dot(level, Common::LUMA);
    }
    return share * level;
}

// The bound between the levels of log2 deviations `finer` and `wider`: each
// level stands for the octaves nearest its own deviation.
fn styled_glow_level_bound(finer: f32, wider: f32) -> f32 {
    return 0.5 * (finer + wider);
}

// The bound between near level 1 and the levels the wide sum holds.
fn styled_glow_wide_bound() -> f32 {
    return styled_glow_level_bound(styled_glow_near_deviation(1u), styled_glow_near_deviation(2u));
}

// K*S of `layer` at tile pixel `pos` (`styled_glow_share_of`): near level 1 and
// the wide sum.
fn styled_glow_spread_at(pos: vec2<i32>, layer: u32, params: MaskEffectParams) -> vec3<f32> {
    var spread = styled_glow_near_at(pos, layer, 2u);
    let share = styled_glow_profile_share(
        -STYLED_GLOW_UNBOUNDED,
        styled_glow_wide_bound(),
        styled_glow_profile_shift(params),
        params,
    );
    if styled_glow_share_counts(share) {
        spread += styled_glow_share_of(styled_glow_near_at(pos, layer, 1u), share, params);
    }
    return spread;
}

// Near level `level` (2 to 4) of `styled_glow_parent_tex` at the point `global`
// of the full image, in pixels, as the wide sum reads it: with the B-spline's
// variance less that of the sum's own read, whose texels are level 2's.
fn styled_glow_wide_level_at(global: vec2<f32>, layer: u32, level: u32) -> vec3<f32> {
    let coord = global / f32(1u << level) - vec2<f32>(0.5) - vec2<f32>(styled_glow_near_origin(level));
    let mip = level - 2u;
    if level == 2u {
        return textureLoad(styled_glow_parent_tex, vec2<i32>(round(coord)), layer, 0).rgb;
    }
    let size = vec2<f32>(textureDimensions(styled_glow_parent_tex, mip));
    // Level 3's texels are twice the sum's: 1 / 3 - 1 / 12 is the quadratic
    // B-spline's 1 / 4. Level 4's are four times as wide, 1 / 3 - 1 / 48.
    var taps = styled_glow_quadratic_taps(coord, size);
    if level == 4u {
        taps = styled_glow_narrow_taps(coord, size, vec2<f32>(1.0 / 96.0));
    }
    let sampler_ = SceneAdjustments::local_mask_sampler;
    let lod = f32(mip);
    let low_row = textureSampleLevel(styled_glow_parent_tex, sampler_, taps.low, layer, lod).rgb * taps.low_weight.x
        + textureSampleLevel(styled_glow_parent_tex, sampler_, vec2<f32>(taps.high.x, taps.low.y), layer, lod).rgb * taps.high_weight.x;
    let high_row = textureSampleLevel(styled_glow_parent_tex, sampler_, vec2<f32>(taps.low.x, taps.high.y), layer, lod).rgb * taps.low_weight.x
        + textureSampleLevel(styled_glow_parent_tex, sampler_, taps.high, layer, lod).rgb * taps.high_weight.x;
    return low_row * taps.low_weight.y + high_row * taps.high_weight.y;
}

// The wide sum of the slots that spread all around and do not split: K*S
// without near level 1, per texel of near level 2. Every level is weighed by
// the profile's energy over the octaves nearest its deviation: near levels 2
// to 4, then the map's mips wider than those. Without the map level 4 takes
// the rest.
@compute @workgroup_size(8, 8, 1)
fn build_styled_glow_wide(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let global = 4.0 * (vec2<f32>(vec2<i32>(gid.xy) + styled_glow_near_origin(2u)) + vec2<f32>(0.5));
    let full_size = max(
        vec2<f32>(f32(Common::camera_uniforms.full_width), f32(Common::camera_uniforms.full_height)),
        vec2<f32>(1.0),
    );
    // The sum's read adds a third of its texel of 4 x 4 pixels.
    let sum_variance = (16.0 / 3.0) / (full_size * full_size);
    let near_top = styled_glow_near_deviation(4u);
    let map_levels = select(0u, textureNumLevels(styled_glow_map_tex), styled_glow_map_ready());
    var first_mip = 0u;
    while first_mip < map_levels && styled_glow_map_deviation(first_mip) <= near_top {
        first_mip = first_mip + 1u;
    }
    let capacity = textureNumLayers(styled_glow_level_out);
    var next_layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if next_layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let layer = next_layer;
        next_layer = next_layer + 1u;
        let params = mask_effect_params(index);
        if styled_glow_reads_streak_layer(params) || styled_glow_split_active(params) { continue; }
        let shift = styled_glow_profile_shift(params);
        var sum = vec3<f32>(0.0);
        var lower = styled_glow_wide_bound();
        for (var level = 2u; level <= 4u; level = level + 1u) {
            var upper = STYLED_GLOW_UNBOUNDED;
            if level < 4u {
                upper = styled_glow_level_bound(
                    styled_glow_near_deviation(level),
                    styled_glow_near_deviation(level + 1u),
                );
            } else if first_mip < map_levels {
                upper = styled_glow_level_bound(near_top, styled_glow_map_deviation(first_mip));
            }
            let share = styled_glow_profile_share(lower, upper, shift, params);
            if styled_glow_share_counts(share) {
                sum += styled_glow_share_of(styled_glow_wide_level_at(global, layer, level), share, params);
            }
            lower = upper;
        }
        for (var mip = first_mip; mip < map_levels; mip = mip + 1u) {
            var upper = STYLED_GLOW_UNBOUNDED;
            if mip + 1u < map_levels {
                upper = styled_glow_level_bound(
                    styled_glow_map_deviation(mip),
                    styled_glow_map_deviation(mip + 1u),
                );
            }
            let share = styled_glow_profile_share(lower, upper, shift, params);
            if styled_glow_share_counts(share) {
                let level = styled_glow_map_narrow_at_uv(global / full_size, layer, mip, sum_variance);
                sum += styled_glow_share_of(level, share, params);
            }
            lower = upper;
        }
        textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, vec4<f32>(sum, 0.0));
    }
}

// K*S of `layer` at the full image's `uv` from the map alone
// (`styled_glow_share_of`): each mip weighed by the profile's energy over the
// octaves nearest its deviation, the first taking all finer ones.
fn styled_glow_map_spread_at(uv: vec2<f32>, layer: u32, params: MaskEffectParams) -> vec3<f32> {
    let shift = styled_glow_profile_shift(params);
    let map_levels = textureNumLevels(styled_glow_map_tex);
    var spread = vec3<f32>(0.0);
    var lower = -STYLED_GLOW_UNBOUNDED;
    for (var mip = 0u; mip < map_levels; mip = mip + 1u) {
        var upper = STYLED_GLOW_UNBOUNDED;
        if mip + 1u < map_levels {
            upper = styled_glow_level_bound(styled_glow_map_deviation(mip), styled_glow_map_deviation(mip + 1u));
        }
        let share = styled_glow_profile_share(lower, upper, shift, params);
        if styled_glow_share_counts(share) {
            spread += styled_glow_share_of(styled_glow_map_at_uv(uv, layer, mip), share, params);
        }
        lower = upper;
    }
    return spread;
}

fn styled_glow_shape(params: MaskEffectParams) -> bool {
    return mask_effect_lane(params, STYLED_GLOW_STYLE_LANE) == STYLED_GLOW_SHAPE;
}

// Whether the composite reads a slot's light from its streak layer: the
// streaks, or the shapes.
fn styled_glow_reads_streak_layer(params: MaskEffectParams) -> bool {
    return styled_glow_streaks(params) || styled_glow_shape(params);
}

// Whether a slot spreads all around (Bloom, Diffusion, Halation) and splits,
// so `build_styled_glow_split` fills its streak layer.
fn styled_glow_splits_spread(params: MaskEffectParams) -> bool {
    return !styled_glow_reads_streak_layer(params) && mask_effect_lane(params, STYLED_GLOW_SPLIT_LANE) > 0.0;
}

// The split spread of the Bloom, Diffusion and Halation slots that split,
// per map cell, into their streak layers (`styled_glow_map_spread_at`). Reads
// the map's layers at every mip; writes the streak layers at mip 0.
@compute @workgroup_size(8, 8, 1)
fn build_styled_glow_split(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(size);
    let capacity = textureNumLayers(styled_glow_level_out);
    var next_layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if next_layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let layer = next_layer;
        next_layer = next_layer + 1u;
        let params = mask_effect_params(index);
        if !styled_glow_splits_spread(params) { continue; }
        let value = styled_glow_map_spread_at(uv, layer, params);
        textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, vec4<f32>(value, 0.0));
    }
}

// --- Shapes ---

// Signed distance from `u` to the Heart outline, avoiding redundant `sqrt`s.
fn styled_glow_heart_distance(u: vec2<f32>) -> f32 {
    // From the square's centre, folded onto the right half.
    let v = vec2<f32>(abs(u.x), u.y + STYLED_GLOW_HEART_DROP);
    let h = STYLED_GLOW_HEART_HALF_DIAGONAL;
    let side = vec2<f32>(h, 0.0);
    let along = clamp(dot(side - v, vec2<f32>(0.5 / h)), 0.0, 1.0);
    let edge_vec = v - side + vec2<f32>(h * along);
    let edge_sq = dot(edge_vec, edge_vec);
    let from_lobe = v - vec2<f32>(0.5 * h);
    let from_lobe_sq = dot(from_lobe, from_lobe);
    let r_lobe = h * 0.70710678;
    if from_lobe.x + from_lobe.y >= 0.0 {
        let lobe = sqrt(from_lobe_sq) - r_lobe;
        let arc = abs(lobe);
        let inside = lobe <= 0.0 || v.x + abs(v.y) <= h;
        let dist = select(sqrt(edge_sq), arc, arc * arc <= edge_sq);
        return select(dist, -dist, inside);
    }
    let inside = from_lobe_sq <= r_lobe * r_lobe || v.x + abs(v.y) <= h;
    let d_side = v - side;
    let d_top = v - vec2<f32>(0.0, h);
    let dist = sqrt(min(edge_sq, min(dot(d_side, d_side), dot(d_top, d_top))));
    return select(dist, -dist, inside);
}

// Loop-invariant shape parameters precomputed once per Glow slot in
// `build_styled_glow_shape`, so the per-tap inner loop shares one polar angle
// across dispersed RGB channels and avoids per-tap trig and divisions.
struct StyledGlowShapeKernel {
    shape: f32,
    fade: f32,
    dispersed: bool,
    inv_scale: vec3<f32>,
    half_scaled: vec3<f32>,
    sector: f32,
    inv_sector: f32,
    cos_half_sector: f32,
    edge: vec2<f32>,
    edge_div_len_sq: vec2<f32>,
}

fn styled_glow_shape_kernel(
    shape: f32,
    points: f32,
    scale: vec3<f32>,
    half: f32,
    fade: f32,
) -> StyledGlowShapeKernel {
    let inv_scale = vec3<f32>(1.0) / scale;
    let dispersed = any(scale != vec3<f32>(1.0));
    var sector = 0.0;
    var inv_sector = 0.0;
    var cos_half_sector = 0.0;
    var edge = vec2<f32>(0.0);
    var edge_div_len_sq = vec2<f32>(0.0);
    if shape == STYLED_GLOW_SHAPE_POLYGON {
        sector = 2.0 * STYLED_GLOW_PI / points;
        inv_sector = 1.0 / sector;
        cos_half_sector = cos(0.5 * sector);
    } else if shape == STYLED_GLOW_SHAPE_STAR || shape == STYLED_GLOW_SHAPE_SPARKLE {
        let tips = select(points, 4.0, shape == STYLED_GLOW_SHAPE_SPARKLE);
        let inner = select(STYLED_GLOW_STAR_INNER, STYLED_GLOW_SPARKLE_INNER, shape == STYLED_GLOW_SHAPE_SPARKLE);
        let half_sector = STYLED_GLOW_PI / tips;
        sector = 2.0 * half_sector;
        inv_sector = 1.0 / sector;
        edge = inner * vec2<f32>(cos(half_sector), sin(half_sector)) - vec2<f32>(1.0, 0.0);
        edge_div_len_sq = edge / dot(edge, edge);
    }
    return StyledGlowShapeKernel(
        shape,
        fade,
        dispersed,
        inv_scale,
        half * inv_scale,
        sector,
        inv_sector,
        cos_half_sector,
        edge,
        edge_div_len_sq,
    );
}

// The signed distance from `u` (shape space: unit circumradius, y up) to
// the edge of `shape`, in shape radii, negative inside. `points` is a Star's
// tips or a Polygon's corners. Exact outside the shapes but near a Polygon's
// corners, where it underestimates; enough for an anti-aliased rim and a
// fade inward.
fn styled_glow_shape_distance(u: vec2<f32>, shape: f32, points: f32) -> f32 {
    if shape == STYLED_GLOW_SHAPE_HEART {
        return styled_glow_heart_distance(u);
    }
    let r = length(u);
    if shape == STYLED_GLOW_SHAPE_RING {
        return abs(r - 0.5 * (1.0 + STYLED_GLOW_RING_INNER)) - 0.5 * (1.0 - STYLED_GLOW_RING_INNER);
    }
    if shape == STYLED_GLOW_SHAPE_POLYGON {
        // The angle from the normal of the side nearest, the first corner
        // straight up, half a sector from the normals either side of it.
        let sector = 2.0 * STYLED_GLOW_PI / points;
        let theta = atan2(u.x, u.y) + 0.5 * sector;
        let within = theta - sector * round(theta / sector);
        return r * cos(within) - cos(0.5 * sector);
    }
    if shape == STYLED_GLOW_SHAPE_STAR || shape == STYLED_GLOW_SHAPE_SPARKLE {
        let tips = select(points, 4.0, shape == STYLED_GLOW_SHAPE_SPARKLE);
        let inner = select(STYLED_GLOW_STAR_INNER, STYLED_GLOW_SPARKLE_INNER, shape == STYLED_GLOW_SHAPE_SPARKLE);
        // Folded into the half sector from a tip (along x) to the notch
        // after it, the edge is the segment between them.
        let half_sector = STYLED_GLOW_PI / tips;
        let theta = atan2(u.x, u.y);
        let within = abs(theta - 2.0 * half_sector * round(theta / (2.0 * half_sector)));
        let p = r * vec2<f32>(cos(within), sin(within));
        let edge = inner * vec2<f32>(cos(half_sector), sin(half_sector)) - vec2<f32>(1.0, 0.0);
        let w = p - vec2<f32>(1.0, 0.0);
        let along = clamp(dot(w, edge) / dot(edge, edge), 0.0, 1.0);
        let gap = length(w - edge * along);
        // The light's side of the edge is inside.
        return select(gap, -gap, edge.x * w.y - edge.y * w.x > 0.0);
    }
    // STYLED_GLOW_SHAPE_CIRCLE, the only value left: pack writes FINEST
    // from GlowShape alone.
    return r - 1.0;
}

// A shape's weight at signed distance `d`: 1 deeper inside than `fade`, 0
// outside, its rim anti-aliased over ±`half` (above 0). Not a smoothstep with
// its edges swapped, which SPIR-V leaves undefined (GLSL.std.450 SmoothStep:
// "poison if edge0 ≥ edge1").
fn styled_glow_shape_weight(d: f32, half: f32, fade: f32) -> f32 {
    return 1.0 - smoothstep(-half - fade, half, d);
}

fn styled_glow_star_distance_dir(r: f32, dir: vec2<f32>, edge: vec2<f32>, edge_div_len_sq: vec2<f32>) -> f32 {
    let w = r * dir - vec2<f32>(1.0, 0.0);
    let along = clamp(dot(w, edge_div_len_sq), 0.0, 1.0);
    let gap = length(w - edge * along);
    return select(gap, -gap, edge.x * w.y - edge.y * w.x > 0.0);
}

// Each channel's weight at `u` (with precomputed `r2 = dot(u, u)`), sharing a
// single polar evaluation across dispersed RGB channels.
fn styled_glow_shape_weights_fast(u: vec2<f32>, r2: f32, k: StyledGlowShapeKernel) -> vec3<f32> {
    if k.shape == STYLED_GLOW_SHAPE_HEART {
        if k.dispersed {
            return vec3<f32>(
                styled_glow_shape_weight(styled_glow_heart_distance(u * k.inv_scale.r), k.half_scaled.r, k.fade),
                styled_glow_shape_weight(styled_glow_heart_distance(u * k.inv_scale.g), k.half_scaled.g, k.fade),
                styled_glow_shape_weight(styled_glow_heart_distance(u * k.inv_scale.b), k.half_scaled.b, k.fade),
            );
        }
        return vec3<f32>(styled_glow_shape_weight(styled_glow_heart_distance(u), k.half_scaled.r, k.fade));
    }
    let r = sqrt(r2);
    if k.shape == STYLED_GLOW_SHAPE_RING {
        let mid = 0.5 * (1.0 + STYLED_GLOW_RING_INNER);
        let rim = 0.5 * (1.0 - STYLED_GLOW_RING_INNER);
        if k.dispersed {
            let d = abs(r * k.inv_scale - vec3<f32>(mid)) - vec3<f32>(rim);
            return 1.0 - smoothstep(-k.half_scaled - vec3<f32>(k.fade), k.half_scaled, d);
        }
        return vec3<f32>(styled_glow_shape_weight(abs(r - mid) - rim, k.half_scaled.r, k.fade));
    }
    if k.shape == STYLED_GLOW_SHAPE_POLYGON {
        let theta = atan2(u.x, u.y) + 0.5 * k.sector;
        let within = theta - k.sector * round(theta * k.inv_sector);
        let proj = r * cos(within);
        if k.dispersed {
            let d = proj * k.inv_scale - vec3<f32>(k.cos_half_sector);
            return 1.0 - smoothstep(-k.half_scaled - vec3<f32>(k.fade), k.half_scaled, d);
        }
        return vec3<f32>(styled_glow_shape_weight(proj - k.cos_half_sector, k.half_scaled.r, k.fade));
    }
    if k.shape == STYLED_GLOW_SHAPE_STAR || k.shape == STYLED_GLOW_SHAPE_SPARKLE {
        let theta = atan2(u.x, u.y);
        let within = abs(theta - k.sector * round(theta * k.inv_sector));
        let dir = vec2<f32>(cos(within), sin(within));
        if k.dispersed {
            return vec3<f32>(
                styled_glow_shape_weight(styled_glow_star_distance_dir(r * k.inv_scale.r, dir, k.edge, k.edge_div_len_sq), k.half_scaled.r, k.fade),
                styled_glow_shape_weight(styled_glow_star_distance_dir(r * k.inv_scale.g, dir, k.edge, k.edge_div_len_sq), k.half_scaled.g, k.fade),
                styled_glow_shape_weight(styled_glow_star_distance_dir(r * k.inv_scale.b, dir, k.edge, k.edge_div_len_sq), k.half_scaled.b, k.fade),
            );
        }
        return vec3<f32>(styled_glow_shape_weight(
            styled_glow_star_distance_dir(r, dir, k.edge, k.edge_div_len_sq),
            k.half_scaled.r,
            k.fade,
        ));
    }
    if k.dispersed {
        let d = r * k.inv_scale - vec3<f32>(1.0);
        return 1.0 - smoothstep(-k.half_scaled - vec3<f32>(k.fade), k.half_scaled, d);
    }
    return vec3<f32>(styled_glow_shape_weight(r - 1.0, k.half_scaled.r, k.fade));
}

// From a light at the full image's `light_uv` to the cell at `uv`, in
// shape space: in full-image pixels, turned by −DIRECTION (`turn` its cosine
// and sine), y up, divided by the shape's `radius` in pixels.
fn styled_glow_shape_offset(uv: vec2<f32>, light_uv: vec2<f32>, full_size: vec2<f32>, turn: vec2<f32>, radius: f32) -> vec2<f32> {
    let offset = (uv - light_uv) * full_size;
    return vec2<f32>(
        turn.x * offset.x + turn.y * offset.y,
        turn.y * offset.x - turn.x * offset.y,
    ) / radius;
}

// The area under a shape's kernel, in square shape radii: the midpoint rule
// over its right half, as every shape is mirror-symmetric.
fn styled_glow_shape_area(shape: f32, points: f32, half: f32, fade: f32) -> f32 {
    let step = 1.0 / f32(STYLED_GLOW_SHAPE_AREA_STEPS);
    var sum = 0.0;
    for (var y = -STYLED_GLOW_SHAPE_AREA_STEPS; y < STYLED_GLOW_SHAPE_AREA_STEPS; y = y + 1) {
        for (var x = 0; x < STYLED_GLOW_SHAPE_AREA_STEPS; x = x + 1) {
            let u = (vec2<f32>(f32(x), f32(y)) + vec2<f32>(0.5)) * step;
            sum += styled_glow_shape_weight(styled_glow_shape_distance(u, shape, points), max(half, 0.5 * step), fade);
        }
    }
    return 2.0 * sum * step * step;
}

// The variance of map level `mip` read bilinearly, in square cells: as
// `styled_glow_map_deviation`, with a bilinear read's 1 / 6 of a texel's for a
// B-spline's 1 / 3.
fn styled_glow_shape_variance(mip: u32) -> f32 {
    let cells = f32(1u << (2u * mip));
    return 1.0 / 12.0 + 0.25 * (cells - 1.0) + cells / 6.0;
}

// How the light at `uv` is drawn, from its surroundings at the fractional map
// level `lod`: x its share that draws the shape, y the gain that brings the
// light there, each cell weighted by its luminance, however many cells it
// fills, to one cell of its shape's level.
fn styled_glow_shape_light(uv: vec2<f32>, layer: u32, lod: f32) -> vec2<f32> {
    let lower = u32(lod);
    let upper = min(lower + 1u, textureNumLevels(styled_glow_map_tex) - 1u);
    let blend = lod - f32(lower);
    let sampler_ = SceneAdjustments::local_mask_sampler;
    let low = textureSampleLevel(styled_glow_map_tex, sampler_, uv, layer, f32(lower));
    let high = textureSampleLevel(styled_glow_map_tex, sampler_, uv, layer, f32(upper));
    let luma = vec2<f32>(dot(low.rgb, Common::LUMA), dot(high.rgb, Common::LUMA));
    // The light's level, the mean cell luminance its light comes from.
    let level = max(mix(low.a, high.a, blend) / max(mix(luma.x, luma.y, blend), 1e-6), 1e-6);
    let fill = mix(luma.x, luma.y, blend) / level;
    // The sum of the squared cell luminances around: a Gaussian's value at
    // its centre is its sum over 2 pi sigma^2.
    let energy = 2.0 * STYLED_GLOW_PI * mix(
        low.a * styled_glow_shape_variance(lower),
        high.a * styled_glow_shape_variance(upper),
        blend,
    );
    let shown = level * STYLED_GLOW_SHAPE_LEVEL / (level + STYLED_GLOW_SHAPE_LEVEL);
    return vec2<f32>(
        1.0 - smoothstep(STYLED_GLOW_SHAPE_FILL.x, STYLED_GLOW_SHAPE_FILL.y, fill),
        shown / max(energy, level * level),
    );
}

// The shapes' summed light `light`, its luminance past STYLED_GLOW_SHAPE_OVERLAP
// rolled off below twice that, so crowded lights keep their colour.
fn styled_glow_shape_overlap(light: vec3<f32>) -> vec3<f32> {
    let luma = dot(light, Common::LUMA);
    let level = STYLED_GLOW_SHAPE_OVERLAP;
    if luma <= level { return light; }
    return light * ((2.0 * level - level * exp(-(luma - level) / level)) / luma);
}

// Precomputes per-tap shape light weights (`1 - drawn.x`, `(light.a / luma) *
// drawn.x * drawn.y * cells_per_texel`) once per texel of each Shape slot's
// gather mip into `styled_glow_level_out` (the map's scratch texture), instead
// of calling `styled_glow_shape_light` thousands of times per pixel inside
// `build_styled_glow_shape`.
@compute @workgroup_size(8, 8, 1)
fn prepare_styled_glow_shape(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let grid = vec2<f32>(textureDimensions(styled_glow_map_tex, 0));
    let levels = textureNumLevels(styled_glow_map_tex);
    let coarser = select(0.0, 1.0, styled_glow_level.x == STYLED_GLOW_SHAPE_DRAFT);
    let capacity = textureNumLayers(styled_glow_level_out);
    var next_layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if next_layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let layer = next_layer;
        next_layer = next_layer + 1u;
        let params = mask_effect_params(index);
        if !styled_glow_shape(params) { continue; }
        let reach_lane = mask_effect_lane(params, STYLED_GLOW_REACH_LANE);
        let scale = styled_glow_dispersion_scale(params);
        let widest = max(scale.r, max(scale.g, scale.b));
        let radius_cells = max(reach_lane * min(grid.x, grid.y), 1e-3);
        let mip = u32(clamp(
            ceil(log2(max(radius_cells * widest, 1.0) / STYLED_GLOW_SHAPE_TAPS)) + coarser,
            0.0,
            f32(levels - 1u),
        ));
        let mip_size_u = textureDimensions(styled_glow_map_tex, mip);
        if any(gid.xy >= mip_size_u) { continue; }
        let at = vec2<i32>(gid.xy);
        let light = textureLoad(styled_glow_map_tex, at, layer, i32(mip));
        let luma = dot(light.rgb, Common::LUMA);
        if luma <= 0.0 {
            textureStore(styled_glow_level_out, at, layer, vec4<f32>(0.0));
            continue;
        }
        let mip_size = vec2<f32>(mip_size_u);
        let cells_per_texel = (grid.x * grid.y) / (mip_size.x * mip_size.y);
        let surround_lod = clamp(
            log2(STYLED_GLOW_SHAPE_SURROUND * radius_cells / 0.64549722),
            0.0,
            f32(levels - 1u),
        );
        let tap_uv = (vec2<f32>(at) + vec2<f32>(0.5)) / mip_size;
        let drawn = styled_glow_shape_light(tap_uv, layer, surround_lod);
        let even_scale = 1.0 - drawn.x;
        let stamp_scale = (light.a / luma) * drawn.x * drawn.y * cells_per_texel;
        textureStore(
            styled_glow_level_out,
            at,
            layer,
            vec4<f32>(even_scale, stamp_scale, 0.0, 0.0),
        );
    }
}

// The shapes of the Shape slots, per map cell, into their streak layers:
// each light's shape, each channel by its primary's kernel, gathered from
// the map's mip where the shape is 16 to 32 texels in radius, or in the Draft
// tier (`styled_glow_level.x` STYLED_GLOW_SHAPE_DRAFT) the mip after it.
// Reads the map's layers at every mip and the precomputed tap scales in
// `styled_glow_sum_tex`; writes the streak layers at mip 0.
@compute @workgroup_size(8, 8, 1)
fn build_styled_glow_shape(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    let size = textureDimensions(styled_glow_level_out);
    if any(gid.xy >= size) { return; }
    let grid = vec2<f32>(size);
    let uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / grid;
    let full_size = max(
        vec2<f32>(f32(Common::camera_uniforms.full_width), f32(Common::camera_uniforms.full_height)),
        vec2<f32>(1.0),
    );
    let short_edge = min(full_size.x, full_size.y);
    let levels = textureNumLevels(styled_glow_map_tex);
    let coarser = select(0.0, 1.0, styled_glow_level.x == STYLED_GLOW_SHAPE_DRAFT);
    let capacity = textureNumLayers(styled_glow_level_out);
    var next_layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if next_layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let layer = next_layer;
        next_layer = next_layer + 1u;
        let params = mask_effect_params(index);
        if !styled_glow_shape(params) { continue; }
        let shape = mask_effect_lane(params, STYLED_GLOW_FINEST_LANE);
        let points = mask_effect_lane(params, STYLED_GLOW_AXES_LANE);
        let fade = mask_effect_lane(params, STYLED_GLOW_SOFTNESS_LANE);
        let angle = mask_effect_lane(params, STYLED_GLOW_DIRECTION_LANE);
        let reach_lane = mask_effect_lane(params, STYLED_GLOW_REACH_LANE);
        let radius = max(reach_lane * short_edge, 1e-3);
        let inv_radius = 1.0 / radius;
        let scale = styled_glow_dispersion_scale(params);
        let widest = max(scale.r, max(scale.g, scale.b));
        let radius_cells = max(reach_lane * min(grid.x, grid.y), 1e-3);
        // The gather mip and its texels' size in full-image pixels.
        let mip = u32(clamp(
            ceil(log2(max(radius_cells * widest, 1.0) / STYLED_GLOW_SHAPE_TAPS)) + coarser,
            0.0,
            f32(levels - 1u),
        ));
        let mip_size = vec2<f32>(textureDimensions(styled_glow_map_tex, mip));
        let inv_mip_size = 1.0 / mip_size;
        let texel = full_size * inv_mip_size;
        let turn = vec2<f32>(cos(angle), sin(angle));
        // Half a tap in shape radii, before each primary's scale.
        let half = 0.5 * max(texel.x, texel.y) * inv_radius;
        let reach = vec2<i32>(min(
            ceil(widest * radius / texel) + vec2<f32>(1.0),
            vec2<f32>(STYLED_GLOW_SHAPE_TAPS + 2.0),
        ));
        let centre = vec2<i32>(round(uv * mip_size - vec2<f32>(0.5)));
        // Light beyond the frame counts as none.
        let low = max(centre - reach, vec2<i32>(0));
        let high = min(centre + reach, vec2<i32>(mip_size) - vec2<i32>(1));
        // Taps go block by block of 4 × 4. A block outside the shape's circle
        // or without light is skipped whole: the mip two levels on averages 10
        // texels on each axis (`styled_glow_halve` twice), so the texel of it a
        // block's centre lies in covers the block, also where odd sizes shift
        // the levels. Every other block reads all its taps, so neighbouring
        // cells run the same loop.
        let block_mip = mip + 2u;
        let blocks_known = block_mip < levels;
        let block_size = vec2<f32>(textureDimensions(styled_glow_map_tex, min(block_mip, levels - 1u)));
        let widest_reach = widest * (1.0 + half);
        let widest_reach_sq = widest_reach * widest_reach;
        // From a block's centre to its farthest tap, in shape radii.
        let block_reach = 1.51 * length(texel) * inv_radius;
        let block_limit_sq = (widest_reach + block_reach) * (widest_reach + block_reach);
        // Linear offset from `uv` in shape space: `u(at) = u_origin - at.x * step_x - at.y * step_y`.
        let uv_px = uv * full_size;
        let origin_px = uv_px - 0.5 * texel;
        let u_origin = vec2<f32>(
            turn.x * origin_px.x + turn.y * origin_px.y,
            turn.y * origin_px.x - turn.x * origin_px.y,
        ) * inv_radius;
        let step_x = vec2<f32>(turn.x, turn.y) * (texel.x * inv_radius);
        let step_y = vec2<f32>(turn.y, -turn.x) * (texel.y * inv_radius);
        let kernel = styled_glow_shape_kernel(shape, points, scale, half, fade);
        var even = vec3<f32>(0.0);
        var stamp = vec3<f32>(0.0);
        for (var block_y = low.y >> 2u; block_y <= (high.y >> 2u); block_y = block_y + 1) {
            for (var block_x = low.x >> 2u; block_x <= (high.x >> 2u); block_x = block_x + 1) {
                let first = 4 * vec2<i32>(block_x, block_y);
                let block_uv = (vec2<f32>(first) + vec2<f32>(2.0)) * inv_mip_size;
                let block_delta = (uv - block_uv) * full_size * inv_radius;
                if dot(block_delta, block_delta) > block_limit_sq { continue; }
                if blocks_known {
                    let block = vec2<i32>(min(floor(block_uv * block_size), block_size - vec2<f32>(1.0)));
                    let around = textureLoad(styled_glow_map_tex, block, layer, i32(block_mip));
                    if dot(around.rgb, Common::LUMA) <= 0.0 { continue; }
                }
                for (var tap = 0; tap < 16; tap = tap + 1) {
                    let at = first + vec2<i32>(tap & 3, tap >> 2u);
                    if any(at < low) || any(at > high) { continue; }
                    let u = u_origin - f32(at.x) * step_x - f32(at.y) * step_y;
                    let r2 = dot(u, u);
                    if r2 > widest_reach_sq { continue; }
                    let light = textureLoad(styled_glow_map_tex, at, layer, i32(mip));
                    if dot(light.rgb, Common::LUMA) <= 0.0 { continue; }
                    let weight = styled_glow_shape_weights_fast(u, r2, kernel);
                    if all(weight <= vec3<f32>(0.0)) { continue; }
                    let scales = textureLoad(styled_glow_sum_tex, at, layer, 0).xy;
                    let weighted = weight * light.rgb;
                    even += weighted * scales.x;
                    stamp += weighted * scales.y;
                }
            }
        }
        // The kernel's sum over the taps, unbounded by the frame.
        if any(even > vec3<f32>(0.0)) {
            let taps_per_area = radius * radius / (texel.x * texel.y);
            let total = styled_glow_shape_area(shape, points, half, fade) * taps_per_area;
            even = even / max(total, 1e-6);
        }
        let value = (even + styled_glow_shape_overlap(stamp)) / (scale * scale);
        textureStore(styled_glow_level_out, vec2<i32>(gid.xy), layer, vec4<f32>(value, 0.0));
    }
}

// The streak layer of `layer` at the full image's `uv` for red, `uv` − D,
// and for blue, `uv` + D: each channel where its light comes from.
fn styled_glow_split_read(uv: vec2<f32>, split: vec2<f32>, layer: u32) -> vec3<f32> {
    let streak_layer = styled_glow_streak_layer(layer);
    return vec3<f32>(
        styled_glow_map_at_uv(uv - split, streak_layer, 0u).r,
        styled_glow_map_at_uv(uv, streak_layer, 0u).g,
        styled_glow_map_at_uv(uv + split, streak_layer, 0u).b,
    );
}

// Whether a slot's light is read split, from the map: `reads_near` in
// styled_glow.rs leaves the near pyramid unbuilt where every slot does.
fn styled_glow_split_active(params: MaskEffectParams) -> bool {
    return mask_effect_lane(params, STYLED_GLOW_SPLIT_LANE) > 0.0 && styled_glow_map_ready();
}

// Split's D at tile pixel `pos`, in the full image's uv; zero without Split
// or without the map it reads.
fn styled_glow_split(pos: vec2<i32>, params: MaskEffectParams) -> vec2<f32> {
    if !styled_glow_split_active(params) { return vec2<f32>(0.0); }
    let split = mask_effect_lane(params, STYLED_GLOW_SPLIT_LANE);
    let full_size = max(
        vec2<f32>(f32(Common::camera_uniforms.full_width), f32(Common::camera_uniforms.full_height)),
        vec2<f32>(1.0),
    );
    let distance = split * min(full_size.x, full_size.y);
    if mask_effect_lane(params, STYLED_GLOW_SPLIT_MODE_LANE) == STYLED_GLOW_SPLIT_LENS {
        let from_center = full_image_uv(pos) * full_size - 0.5 * full_size;
        let half_diagonal = max(0.5 * length(full_size), 1.0);
        return from_center * (distance / half_diagonal) / full_size;
    }
    let angle = mask_effect_lane(params, STYLED_GLOW_SPLIT_DIRECTION_LANE);
    return vec2<f32>(cos(angle), sin(angle)) * distance / full_size;
}

// --- Core ---

// Whether Core rolls off the slot's light.
fn styled_glow_core_active(params: MaskEffectParams) -> bool {
    return mask_effect_lane(params, STYLED_GLOW_CORE_LANE) < 1.0;
}

// The level Core keeps the glow below: the scene value at which the view
// transform's path to white begins, the profile tone's shoulder for the
// camera profile's tone curve.
fn styled_glow_core_ceiling() -> f32 {
    let mode = Common::camera_uniforms.view_transform_mode;
    if mode == Common::VIEW_TRANSFORM_PROFILE_TONE
        || mode == Common::VIEW_TRANSFORM_PROFILE_TONE_RETONE
    {
        return Profile::PROFILE_TONE_SHOULDER_START;
    }
    if mode == Common::VIEW_TRANSFORM_SCENE_SIGMOID {
        let curve = Tonemap::edit_sigmoid_curve();
        if Tonemap::sigmoid_curve_is_valid(curve) {
            return Tonemap::inverse_loglogistic_curve(
                Tonemap::SIGMOID_PATH_TO_WHITE_START * curve.white_target,
                curve,
            );
        }
    }
    return Tonemap::SIGMOID_PATH_TO_WHITE_START;
}

// The light `light` (non-negative) a slot adds, its core rolled off below
// the limit CORE sets.
fn styled_glow_core(light: vec3<f32>, params: MaskEffectParams) -> vec3<f32> {
    if !styled_glow_core_active(params) { return light; }
    let core = max(mask_effect_lane(params, STYLED_GLOW_CORE_LANE), 0.0);
    // Infinite as CORE nears 1, which leaves the light as it is.
    let limit = styled_glow_core_ceiling() * exp2(core / (1.0 - core));
    let knee = STYLED_GLOW_CORE_KNEE * limit;
    let brightest = max(light.r, max(light.g, light.b));
    if !(limit > 0.0) || brightest <= knee { return light; }
    let room = limit - knee;
    let kept = limit - room * exp(-(brightest - knee) / room);
    return light * (kept / brightest);
}

// --- Composite ---

// Adds the light of every Glow slot to `rgb` at tile pixel `pos`. Runs after
// the per-slot creative effects and reads their common input, so its result
// does not depend on the order of the cards.
fn apply_styled_glow(pos: vec2<i32>, rgb: vec3<f32>) -> vec3<f32> {
    if !styled_glow_near_ready() { return rgb; }
    let capacity = textureNumLayers(styled_glow_near_tex);
    let input = SceneAdjustments::local_effects_at(pos);
    var result = rgb;
    var next_layer = 0u;
    for (var index = 0u; index < Common::mask_slot_count(); index = index + 1u) {
        if next_layer >= capacity { break; }
        if !Common::mask_slot_applies(Common::mask_metadata(index), MASK_EFFECT_STYLED_GLOW_ID) {
            continue;
        }
        let layer = next_layer;
        next_layer = next_layer + 1u;
        let params = mask_effect_params(index);
        let strength = mask_effect_lane(params, STYLED_GLOW_STRENGTH_LANE);
        if strength <= 0.0 { continue; }
        let tint = mask_effect_color(params, STYLED_GLOW_TINT_LANE);
        let split_active = styled_glow_split_active(params);
        let split = styled_glow_split(pos, params);
        if styled_glow_reads_streak_layer(params) {
            if styled_glow_map_ready() {
                var streaks = styled_glow_map_at(pos, styled_glow_streak_layer(layer), 0u);
                if split_active {
                    streaks = styled_glow_split_read(full_image_uv(pos), split, layer);
                }
                if styled_glow_core_active(params) {
                    result += styled_glow_core(strength * tint * streaks, params);
                } else {
                    result += strength * tint * streaks;
                }
            }
            continue;
        }
        // The light K spreads, or for Halation the luminance.
        var spread: vec3<f32>;
        if split_active {
            spread = styled_glow_split_read(full_image_uv(pos), split, layer);
        } else {
            spread = styled_glow_spread_at(pos, layer, params);
        }
        let style = mask_effect_lane(params, STYLED_GLOW_STYLE_LANE);
        // Without Core each style adds its light as one expression, which the
        // compiler may fuse into the sum (old edits render bit-identically).
        let core = styled_glow_core_active(params);
        if style == STYLED_GLOW_BLOOM {
            if core {
                result += styled_glow_core(strength * tint * spread, params);
            } else {
                result += strength * tint * spread;
            }
        } else if style == STYLED_GLOW_DIFFUSION {
            let source = styled_glow_source(input, pos, index, params);
            if core {
                result += styled_glow_core(strength * tint * spread, params) - strength * source;
            } else {
                result += strength * (tint * spread - source);
            }
        } else {
            let source = styled_glow_source(input, pos, index, params);
            let halo = max(spread - vec3<f32>(dot(source, Common::LUMA)), vec3<f32>(0.0));
            if core {
                result += styled_glow_core(strength * halo * tint, params);
            } else {
                result += strength * halo * tint;
            }
        }
    }
    return result;
}
