// Surface: the look of a material from the contrast of the photo's detail
// (surface.rs in calibraw-core, which names the model and its source). The
// photo's log luminance is split into detail sizes, and each size into
//
//   Shine:         strong detail brighter than its surroundings;
//   Glow:          broad light brighter than its surroundings;
//   Pores & Lines: strong detail darker than its surroundings;
//   Blotches:      the weak detail of either sign.
//
// What differs from the paper's band-sifting:
//   - the sizes come from an à-trous cascade over the levels of the detail
//     pyramid (detail_scale_space.wgsl) instead of iterated guided filters;
//   - the threshold between weak and strong is a constant instead of each size's
//     standard deviation, so that a crop or an export tile is sifted as the whole
//     photo is, and its transition is wider;
//   - the gains are smoothed once for all sizes instead of size by size, and
//     limited, and fade out in the darkest shadows;
//   - Glow is one size from a bilateral grid instead of the wider half of the
//     paper's sizes, so that outlines of three stops and more keep next to no
//     halo of it, and takes only light brighter than its surroundings, where the
//     paper changes both signs;
//   - Pores & Lines and Blotches scale the light, which keeps its colour, where
//     the paper changes Lab's L alone.
//
// The cascade measures the input of the scene effects pass, as Texture and
// Clarity do, and the change is applied to that pass's output. The levels
// ping-pong between the detail pyramid's textures, which the scene effects
// pass has finished with. Channels, in log2 luminance relative to scene middle
// grey:
//   x: the chain;
//   y: the base of the widest size split off so far, minus the pixel's value;
//   z: the strong bright detail so far;
//   w: the strong dark detail so far.
//
// Glow continues the split where the cascade ends, in one size wider than an
// export tile's halo. It comes from a map of the whole photo before its exposure
// (tone_analysis.wgsl), read at the pixel's brightness in the tone guide.
//
// Everything is read at `detail_pyramid_tap_pos`, so the halo that an export
// tile has beyond the photo holds the edge pixels' result, as the preview's
// clamped reads do.

// Detail sizes the split takes, each twice as wide as the one before.
const SURFACE_SIZES: u32 = 5u;
// Gaussian sigma of the widest size's base, in pixels per reference scale:
// about 2% of the short edge. The cascade's last level reaches it at the
// largest scale.
const SURFACE_WIDEST_SIGMA: f32 = 24.0;
// Gaussian sigma in pixels per reference scale below which detail stays as it
// is: at a large photo's own resolution it is mostly noise.
const SURFACE_FINEST_SIGMA: f32 = 1.0 / 3.0;
// Contrast in stops at which a tap counts half in the cascade: the second
// conductance of Perona and Malik, "Scale-Space and Edge Detection Using
// Anisotropic Diffusion", IEEE TPAMI 12(7), 1990, doi:10.1109/34.56205. Its
// long tail lets a small highlight count as detail in full up to about two
// stops above its surroundings, and in part beyond. A softer edge stop would
// take in more of it, but widen the halo that Blotches draws along outlines.
const SURFACE_EDGE_EV: f32 = 0.5;
// Contrast in stops at which detail counts half as strong.
const SURFACE_STRONG_EV: f32 = 0.08;
// Largest step of the kernel that smooths the gains, in native pixels; the
// export tile halo reserves it (SURFACE_SUPPORT in tiles.rs).
const SURFACE_GAIN_MAX_STEP: i32 = 3;

// How much of its part each control (Shine, Glow, Pores & Lines, Blotches) adds
// at 100: about as much change (RMS CIELab difference in the subject, median over
// the photos; single ones differ much more) as the authors' published photos of
// objects have at the strength where the paper's viewers were split between natural
// and unnatural (Table I, whose strengths count the steps of section 4.1). Photos of
// faces have that much at about 50, for Blotches at about 35. For Glow the limit was
// the strongest change the viewers were shown, on faces the one before it, at about 60.
const SURFACE_GAINS: vec4<f32> = vec4<f32>(2.3, 2.4, 2.2, 3.4);
// Most stops a control adds, which keeps a glint that already stands several
// stops above its surroundings from gaining several times as many.
const SURFACE_MAX_GAIN_EV: f32 = 2.5;
// Log2 luminance relative to scene middle grey below which nothing is added,
// as detail there is mostly noise, and above which all of it is.
const SURFACE_DARKEST_GAIN_EV: f32 = -8.0;
const SURFACE_FULL_GAIN_EV: f32 = -4.0;
// Share of Shine's and Glow's light that is neutral, as a highlight has the
// colour of the light source rather than of the surface; the rest keeps the
// pixel's colour. All of it neutral would bleach metals, whose highlights are
// coloured, and colour dull surfaces when removed. A third gives highlights
// about the saturation of the paper's results, which hold Lab's a and b.
const SURFACE_NEUTRAL_SHINE: f32 = 1.0 / 3.0;

// Along an outline a pixel passes through brightnesses between those of its two
// sides, which hardly anything around it has, and Glow would draw it as a thin
// bright line. So of the cell's light that is as bright as the pixel's or brighter,
// the share about as bright decides: none of it counts below the first of these,
// all of it from the second. A share of the whole cell would depend on how much of
// it a sheen covers, and the place of the cells would show.
const SURFACE_OUTLINE_SHARE: vec2<f32> = vec2<f32>(0.3, 0.8);
// Most stops that the light around a pixel counts as brighter than the pixel. Beside
// an outline more than that comes from its brighter side; without any, the darker
// parts of a pattern would get less Glow than its brighter ones.
const SURFACE_BRIGHTER_AROUND_EV: f32 = 0.1;

// The light in and around each cell of the photo by brightness (`broad_light_out`
// in tone_analysis.wgsl).
@group(0) @binding(143) var broad_light_tex: texture_3d<f32>;

// Target variance in pixels² of a base of `sigma` pixels per reference scale.
fn surface_variance(sigma: f32) -> f32 {
    let scaled = sigma * DetailUtils::presence_reference_scale();
    return scaled * scaled;
}

// How far the first level is blended in to reach `SURFACE_FINEST_SIGMA`.
fn surface_finest_blend() -> f32 {
    return DetailScaleSpace::detail_level_blend(0u, surface_variance(SURFACE_FINEST_SIGMA));
}

// The cascade's `level` at `pos`, where the level before it is `previous`.
fn surface_chain(pos: vec2<i32>, level: u32, pivot_ev: f32, previous: f32) -> f32 {
    let radius = DetailScaleSpace::DETAIL_PYRAMID_KERNEL_RADIUS;
    var sum = 0.0;
    var total = 0.0;
    for (var ky = -radius; ky <= radius; ky = ky + 1) {
        for (var kx = -radius; kx <= radius; kx = kx + 1) {
            let tap = DetailScaleSpace::detail_pyramid_input_at(
                pos + vec2<i32>(kx, ky) * (1 << level),
                level,
                pivot_ev,
            ).x;
            let edge = (tap - previous) / SURFACE_EDGE_EV;
            let weight = Common::binomial5_weight(kx) * Common::binomial5_weight(ky)
                / (1.0 + edge * edge);
            sum = sum + tap * weight;
            total = total + weight;
        }
    }
    return sum / total;
}

fn store_surface_level(gid: vec3<u32>, level: u32) {
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let texel = vec2<i32>(i32(gid.x), i32(gid.y));
    let pos = DetailScaleSpace::detail_pyramid_tap_pos(texel);
    let pivot_ev = log2(ToneCommon::SCENE_MIDDLE_GREY);
    let previous = DetailScaleSpace::detail_pyramid_input_at(pos, level, pivot_ev);
    let filtered = surface_chain(pos, level, pivot_ev, previous.x);
    var stored = vec4<f32>(filtered, previous.yzw);
    var center = previous.x;
    if level == 0u {
        // `surface_detail` leaves out what is finer than this base.
        stored = vec4<f32>(filtered, surface_finest_blend() * (filtered - center), 0.0, 0.0);
    } else {
        center = Common::log_luminance(SceneAdjustments::adjustment_base_at(pos)) - pivot_ev;
    }

    for (var index = 0u; index < SURFACE_SIZES; index = index + 1u) {
        let variance = surface_variance(
            SURFACE_WIDEST_SIGMA * exp2(-f32(SURFACE_SIZES - 1u - index)),
        );
        if !DetailScaleSpace::detail_base_completes_at(
            level,
            DetailScaleSpace::DETAIL_PYRAMID_LEVEL_COUNT,
            variance,
        ) { continue; }
        let blend = DetailScaleSpace::detail_level_blend(level, variance);
        let base = mix(previous.x, filtered, blend) - center;
        let detail = stored.y - base;
        let strong = detail * smoothstep(0.0, 2.0 * SURFACE_STRONG_EV, abs(detail));
        stored.y = base;
        stored.z = stored.z + max(strong, 0.0);
        stored.w = stored.w + min(strong, 0.0);
    }
    textureStore(DetailScaleSpace::detail_pyramid_out, texel, stored);
}

@compute @workgroup_size(8, 8, 1)
fn build_surface_level_0(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    store_surface_level(Common::dispatch_id(dispatch_gid), 0u);
}

@compute @workgroup_size(8, 8, 1)
fn build_surface_level_1(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    store_surface_level(Common::dispatch_id(dispatch_gid), 1u);
}

@compute @workgroup_size(8, 8, 1)
fn build_surface_level_2(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    store_surface_level(Common::dispatch_id(dispatch_gid), 2u);
}

@compute @workgroup_size(8, 8, 1)
fn build_surface_level_3(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    store_surface_level(Common::dispatch_id(dispatch_gid), 3u);
}

@compute @workgroup_size(8, 8, 1)
fn build_surface_level_4(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    store_surface_level(Common::dispatch_id(dispatch_gid), 4u);
}

@compute @workgroup_size(8, 8, 1)
fn build_surface_level_5(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    store_surface_level(Common::dispatch_id(dispatch_gid), 5u);
}

@compute @workgroup_size(8, 8, 1)
fn build_surface_level_6(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    store_surface_level(Common::dispatch_id(dispatch_gid), 6u);
}

// The detail around `pos`, averaged over taps `step` pixels apart: strong
// bright, strong dark, weak bright and weak dark, all positive.
fn surface_detail_average(pos: vec2<i32>, step: i32) -> vec4<f32> {
    let radius = DetailScaleSpace::DETAIL_PYRAMID_KERNEL_RADIUS;
    var sum = vec4<f32>(0.0);
    for (var ky = -radius; ky <= radius; ky = ky + 1) {
        for (var kx = -radius; kx <= radius; kx = kx + 1) {
            let tap = DetailScaleSpace::detail_pyramid_tap_pos(pos + vec2<i32>(kx, ky) * step);
            let split = textureLoad(DetailScaleSpace::detail_pyramid_tex, tap, 0);
            let weak = -split.y - split.z - split.w;
            sum = sum + Common::binomial5_weight(kx) * Common::binomial5_weight(ky)
                * vec4<f32>(split.z, -split.w, max(weak, 0.0), max(-weak, 0.0));
        }
    }
    return sum / 256.0;
}

// The detail at `pos` in stops: strong bright, strong dark and weak. The share
// of strong detail is averaged over the pixel's neighbours, as the paper smooths
// its gains, so that a control does not jump where detail crosses the threshold.
fn surface_detail(pos: vec2<i32>) -> vec3<f32> {
    let step = SceneAdjustments::presence_step(1.0, SURFACE_GAIN_MAX_STEP);
    let near = surface_detail_average(pos, 1);
    var wide = near;
    if step > 1 { wide = surface_detail_average(pos, step); }
    let share = wide.xy / max(wide.xy + wide.zw, vec2<f32>(1e-4));

    let split = textureLoad(DetailScaleSpace::detail_pyramid_tex, pos, 0);
    // The strong detail holds nothing finer than the finest base already.
    let weak = mix(-split.y - split.z - split.w, near.z - near.w, surface_finest_blend());
    let detail = split.zw + vec2<f32>(max(weak, 0.0), min(weak, 0.0));
    let strong = share * detail;
    return vec3<f32>(strong, detail.x + detail.y - strong.x - strong.y);
}

// The broad light at `pos`: how many stops the light around it is brighter than
// that of its wider surroundings; none on an outline.
fn surface_glow(pos: vec2<i32>) -> f32 {
    let grid = vec2<f32>(Common::broad_light_grid());
    let cell = clamp(full_image_uv(pos) * grid, vec2<f32>(0.5), grid - vec2<f32>(0.5));
    let guide_ev = Tonemap::sample_tone_guide_ev(pos) - Tonemap::adaptive_tone_user_exposure_ev();
    let layer = (guide_ev - ToneCommon::TONE_EV_MIN) / ToneCommon::TONE_EV_RANGE;
    let light = textureSampleLevel(
        broad_light_tex,
        SceneAdjustments::local_mask_sampler,
        vec3<f32>(cell / f32(Common::BROAD_LIGHT_GRID_LONG), layer),
        0.0,
    );
    let around = min(light.x / max(light.y, 1e-4), SURFACE_BRIGHTER_AROUND_EV);
    let share = light.y / max(light.w, 1e-4);
    return smoothstep(SURFACE_OUTLINE_SHARE.x, SURFACE_OUTLINE_SHARE.y, share)
        * max(around - light.z, 0.0);
}

// The change in stops that `amounts` make to `parts` of a pixel of luminance
// `luma`: each at -1 removes its part, and at 1 adds `gains` times it. Glow adds
// no light above diffuse white, so that light walls and clothes keep their colour,
// while a highlight that Shine raises may be brighter.
fn surface_change(
    amounts: vec4<f32>,
    parts: vec4<f32>,
    gains: vec4<f32>,
    luma: f32,
) -> vec4<f32> {
    var limits = vec4<f32>(SURFACE_MAX_GAIN_EV);
    limits.y = clamp(-log2(luma), 1e-3, SURFACE_MAX_GAIN_EV);
    // tanh rounds to +/-1 in f32 beyond +/-10; bounding its argument avoids overflow
    // in backends that evaluate it through exponentials.
    let bounded = clamp(amounts * gains * parts / limits, vec4<f32>(-10.0), vec4<f32>(10.0));
    let added = limits * tanh(bounded);
    return select(added, amounts * parts, amounts <= vec4<f32>(0.0));
}

// Changes the luminance of `rgb` by `light_ev` stops of partly neutral light.
fn surface_light(rgb: vec3<f32>, light_ev: f32) -> vec3<f32> {
    let luma = Common::safe_luma(rgb);
    let scaled = rgb * exp2(light_ev);
    let light = luma * (exp2(light_ev) - 1.0);
    // Taking more than half of the smallest channel would leave a colour far
    // stronger than the surface's.
    let removable = 0.5 * max(min(scaled.r, min(scaled.g, scaled.b)), 0.0);
    let neutral = max(SURFACE_NEUTRAL_SHINE * light, -removable);
    return scaled + neutral * (vec3<f32>(1.0) - rgb / luma);
}

// The amounts of every Surface effect at `pos`, each -1 to 1, added up: effects
// that overlap change the same detail, so one after the other would change what
// the first one left as if it were still there.
fn surface_amounts(pos: vec2<i32>) -> vec4<f32> {
    var amounts = vec4<f32>(0.0);
    let count = Common::mask_slot_count();
    for (var index = 0u; index < count; index = index + 1u) {
        let state = Common::mask_metadata(index);
        if !Common::mask_slot_applies(state, MASK_EFFECT_SURFACE_ID) { continue; }
        let params = mask_effect_params(index);
        amounts = amounts + SceneAdjustments::local_mask_weight(pos, index) * vec4<f32>(
            mask_effect_lane(params, SURFACE_SHINE_LANE),
            mask_effect_lane(params, SURFACE_GLOW_LANE),
            mask_effect_lane(params, SURFACE_PORES_LANE),
            mask_effect_lane(params, SURFACE_BLOTCHES_LANE),
        );
    }
    return max(amounts, vec4<f32>(-1.0));
}

@compute @workgroup_size(8, 8, 1)
fn apply_surface_node(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let texel = vec2<i32>(i32(gid.x), i32(gid.y));
    let pos = DetailScaleSpace::detail_pyramid_tap_pos(texel);
    var rgb = SceneAdjustments::adjustment_base_at(pos);
    let amounts = surface_amounts(pos);
    if any(amounts != vec4<f32>(0.0)) {
        // The cascade and the broad light are built only for the controls set.
        var parts = vec4<f32>(0.0);
        if amounts.y != 0.0 { parts.y = surface_glow(pos); }
        if any(amounts.xzw != vec3<f32>(0.0)) {
            let detail = surface_detail(pos);
            parts = vec4<f32>(detail.x, parts.y, detail.yz);
        }
        let luma = Common::safe_luma(rgb);
        let gains = SURFACE_GAINS * smoothstep(
            SURFACE_DARKEST_GAIN_EV,
            SURFACE_FULL_GAIN_EV,
            log2(luma / ToneCommon::SCENE_MIDDLE_GREY),
        );
        let change = surface_change(amounts, parts, gains, luma);
        rgb = surface_light(rgb * exp2(change.z + change.w), change.x + change.y);
    }
    textureStore(
        SceneAdjustments::local_effects_out,
        texel,
        vec4<f32>(Common::finite_light(rgb), 1.0),
    );
}
