// Surface: the look of a material from the contrast of the photo's detail
// (surface.rs in calibraw-core, which names the model and its source). The
// photo's log luminance is split into detail sizes, and each size into
//
//   Shine:         strong detail brighter than its surroundings;
//   Pores & Lines: strong detail darker than its surroundings;
//   Blotches:      the weak detail of either sign.
//
// Differences from the paper's band-sifting: the sizes come from an à-trous
// cascade over the levels of the detail pyramid (detail_scale_space.wgsl)
// instead of iterated guided filters; the threshold between weak and strong is
// a constant instead of each size's standard deviation, so that a crop or an
// export tile is sifted as the whole photo is; and the gains are smoothed once
// for all sizes instead of size by size.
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
// Everything is read at `detail_pyramid_tap_pos`, so the halo that an export
// tile has beyond the photo holds the edge pixels' result, as the preview's
// clamped reads do.

// Detail sizes the split takes, each twice as wide as the one before.
const SURFACE_SIZES: u32 = 5u;
// Gaussian sigma of the widest size's base, in pixels per reference scale:
// about 2% of the short edge. The cascade's last level reaches it at the
// largest scale.
const SURFACE_WIDEST_SIGMA: f32 = 24.0;
// Gaussian sigma in pixels per reference scale below which detail counts as
// weak however strong it is. At a large photo's own resolution such detail is
// mostly noise, and sifting that by its sign would brighten or darken.
const SURFACE_FINEST_SIGMA: f32 = 1.0 / 3.0;
// Contrast in stops at which a tap counts half in the cascade: the second
// conductance of Perona and Malik, "Scale-Space and Edge Detection Using
// Anisotropic Diffusion", IEEE TPAMI 12(7), 1990, doi:10.1109/34.56205. Its
// long tail lets a small highlight several stops above its surroundings count
// as detail, less so the stronger it is, while the outline of an object, which
// has taps of its own brightness beside it, stays in the base.
const SURFACE_EDGE_EV: f32 = 0.5;
// Contrast in stops at which detail counts half as strong. Of the constants
// tried, this one agreed best with the photos the paper's authors published.
const SURFACE_STRONG_EV: f32 = 0.08;
// Largest step of the kernel that smooths the gains, in native pixels; the
// export tile halo reserves it (SURFACE_SUPPORT in tiles.rs).
const SURFACE_GAIN_MAX_STEP: i32 = 3;

// How much of its part each control (Shine, Pores & Lines, Blotches) adds at
// 100: as much change as the authors' published photos of objects have at the
// strength where the paper's viewers were split between natural and unnatural
// (Table I, whose strengths count the steps of section 4.1). Photos of faces
// have that much at 44 to 50.
const SURFACE_GAINS: vec3<f32> = vec3<f32>(2.3, 2.2, 3.4);
// Most stops a control adds, which keeps a glint that already stands several
// stops above its surroundings from gaining several times as many.
const SURFACE_MAX_GAIN_EV: f32 = 2.5;
// Log2 luminance relative to scene middle grey below which nothing is added,
// as detail there is mostly noise, and above which all of it is.
const SURFACE_DARKEST_GAIN_EV: f32 = -8.0;
const SURFACE_FULL_GAIN_EV: f32 = -4.0;
// Share of Shine's light that is neutral, as a highlight has the colour of
// the light source rather than of the surface; the rest keeps the pixel's
// colour. All of it neutral would bleach metals, whose highlights are
// coloured, and colour dull surfaces when removed. A third gives highlights
// about the saturation of the paper's results, which hold Lab's a and b.
const SURFACE_NEUTRAL_SHINE: f32 = 1.0 / 3.0;

// Target variance in pixels² of a base of `sigma` pixels per reference scale.
fn surface_variance(sigma: f32) -> f32 {
    let scaled = sigma * DetailUtils::presence_reference_scale();
    return scaled * scaled;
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
        let finest = DetailScaleSpace::detail_level_blend(0u, surface_variance(SURFACE_FINEST_SIGMA));
        stored = vec4<f32>(filtered, finest * (filtered - center), 0.0, 0.0);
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

// What the three controls change at `pos`, in stops: its strong bright, strong
// dark and weak detail. The share of strong detail is averaged over the pixel's
// neighbours, as the paper smooths its gains, so that a control does not jump
// where detail crosses the threshold.
fn surface_parts(pos: vec2<i32>) -> vec3<f32> {
    let radius = DetailScaleSpace::DETAIL_PYRAMID_KERNEL_RADIUS;
    let step = SceneAdjustments::presence_step(1.0, SURFACE_GAIN_MAX_STEP);
    // Of bright and of dark detail.
    var strong_sum = vec2<f32>(0.0);
    var weak_sum = vec2<f32>(0.0);
    for (var ky = -radius; ky <= radius; ky = ky + 1) {
        for (var kx = -radius; kx <= radius; kx = kx + 1) {
            let tap = DetailScaleSpace::detail_pyramid_tap_pos(pos + vec2<i32>(kx, ky) * step);
            let split = textureLoad(DetailScaleSpace::detail_pyramid_tex, tap, 0);
            let weak = -split.y - split.z - split.w;
            let weight = Common::binomial5_weight(kx) * Common::binomial5_weight(ky);
            strong_sum = strong_sum + weight * vec2<f32>(split.z, -split.w);
            weak_sum = weak_sum + weight * max(vec2<f32>(weak, -weak), vec2<f32>(0.0));
        }
    }
    let share = strong_sum / max(strong_sum + weak_sum, vec2<f32>(1e-4));
    let split = textureLoad(DetailScaleSpace::detail_pyramid_tex, pos, 0);
    let weak = -split.y - split.z - split.w;
    let strong = share * (split.zw + vec2<f32>(max(weak, 0.0), min(weak, 0.0)));
    return vec3<f32>(strong, -split.y - strong.x - strong.y);
}

// The change in stops that `amounts`, each -1 to 1, make to `parts`: each
// removes up to all of its part or adds up to `gains` times it.
fn surface_change(amounts: vec3<f32>, parts: vec3<f32>, gains: vec3<f32>) -> vec3<f32> {
    let added = SURFACE_MAX_GAIN_EV * tanh(amounts * gains * parts / SURFACE_MAX_GAIN_EV);
    return select(added, amounts * parts, amounts <= vec3<f32>(0.0));
}

// Changes the luminance of `rgb` by `shine_ev` stops of partly neutral light.
fn surface_shine(rgb: vec3<f32>, shine_ev: f32) -> vec3<f32> {
    let luma = Common::safe_luma(rgb);
    let scaled = rgb * exp2(shine_ev);
    let light = luma * (exp2(shine_ev) - 1.0);
    // Taking more than half of the smallest channel would leave a colour far
    // stronger than the surface's.
    let removable = 0.5 * max(min(scaled.r, min(scaled.g, scaled.b)), 0.0);
    let neutral = max(SURFACE_NEUTRAL_SHINE * light, -removable);
    return scaled + neutral * (vec3<f32>(1.0) - rgb / luma);
}

@compute @workgroup_size(8, 8, 1)
fn apply_surface_node(@builtin(global_invocation_id) dispatch_gid: vec3<u32>) {
    let gid = Common::dispatch_id(dispatch_gid);
    if gid.x >= Common::camera_uniforms.width || gid.y >= Common::camera_uniforms.height { return; }
    let texel = vec2<i32>(i32(gid.x), i32(gid.y));
    let pos = DetailScaleSpace::detail_pyramid_tap_pos(texel);
    var rgb = SceneAdjustments::adjustment_base_at(pos);
    let parts = surface_parts(pos);
    let gains = SURFACE_GAINS * smoothstep(
        SURFACE_DARKEST_GAIN_EV,
        SURFACE_FULL_GAIN_EV,
        Common::log_luminance(rgb) - log2(ToneCommon::SCENE_MIDDLE_GREY),
    );
    let count = Common::mask_slot_count();
    for (var index = 0u; index < count; index = index + 1u) {
        let state = Common::mask_metadata(index);
        if !Common::mask_slot_applies(state, MASK_EFFECT_SURFACE_ID) { continue; }
        let weight = SceneAdjustments::local_mask_weight(pos, index);
        if weight <= 1e-5 { continue; }
        let params = mask_effect_params(index);
        let amounts = vec3<f32>(
            mask_effect_lane(params, SURFACE_SHINE_LANE),
            mask_effect_lane(params, SURFACE_PORES_LANE),
            mask_effect_lane(params, SURFACE_BLOTCHES_LANE),
        );
        let change = surface_change(amounts, parts, gains);
        rgb = mix(rgb, surface_shine(rgb * exp2(change.y + change.z), change.x), weight);
    }
    textureStore(
        SceneAdjustments::local_effects_out,
        texel,
        vec4<f32>(Common::finite_light(rgb), 1.0),
    );
}
