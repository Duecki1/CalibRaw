#import calibraw::common as Common
#import calibraw::color as Color
#import calibraw::scene_source as SceneSource
#import calibraw::scene_adjustments as SceneAdjustments
#import calibraw::scene::camera as Camera
#import calibraw::scene::bake_common as Bake
#import calibraw::scene::lights_common as Lights

// The scene's geometry at a pixel, as depth effects read it
// (docs/rework/DEPTH_EFFECTS_PLAN.md §4.2 and §4.5): up to two surfaces, each
// with its own depth, normal and colour, and how much of the pixel the near
// one covers. Effects shade each surface on its own (`shade(surface, …)`) and
// blend the two by coverage (`scene_blend`), so no pixel is ever shaded at a
// depth between two surfaces.
//
// It reads the scene bake (bake_common.wgsl) through one texture array and
// the light bake's visibility (visibility.wgsl) through another, both in the
// full-image frame at the working size, so every crop and export tile reads
// the same values at the same full-image position. A pixel reads the four
// working texels around its centre:
// - Coverage: their coverage coefficients, interpolated bilinearly and
//   evaluated with the pixel's own guide (He and Sun's fast guided filter),
//   so edges land on the photo's own edges, less its noise
//   (`scene_pixel_guide`).
// - Each surface: only from those texels that hold it (a texel at no edge
//   holds one surface, on the side of the edge its coverage says), with the
//   bilinear weights renormalized, so the near surface never takes the far
//   one's depth and the other way round.
//
// Positions are in the shading frame at the effect's relief scale E
// (camera.wgsl), normals in that frame facing the camera, colours the
// unedited scene (scene-linear Rec.2020 before exposure).

// The bake's layers (bake_common.wgsl SCENE_LAYER_*) and the visibility
// array, two layers per group of four lights: near, then far.
@group(0) @binding(113) var scene_bake_layers: texture_2d_array<f32>;
@group(0) @binding(112) var scene_visibility_layers: texture_2d_array<f32>;

struct SceneSurface {
    // In the shading frame at the effect's relief scale.
    position: vec3<f32>,
    normal: vec3<f32>,
    // The unedited scene's colour of this surface.
    color: vec3<f32>,
    // Linear depth d.
    d: f32,
    // How much of it is sky, which receives no light.
    sky: f32,
    // Which of the pixel's surfaces it is: 0 near, 1 far. Its visibility and
    // other per-surface bakes are read on that side.
    side: u32,
}

struct ScenePixel {
    // How much of the pixel the near surface covers.
    coverage: f32,
    near: SceneSurface,
    far: SceneSurface,
    // Both surfaces show: shade both and blend.
    in_band: bool,
    // The top-left of the four texels read, and per surface their weights.
    base: vec2<i32>,
    near_weights: vec4<f32>,
    far_weights: vec4<f32>,
}

// The unedited scene at tile pixel `pos`, as the bake's working image holds it
// (bake_accumulate.wgsl): what coverage is evaluated with and the surfaces'
// colours are split from.
fn scene_unedited_at(pos: vec2<i32>) -> vec3<f32> {
    return max(Color::map_negative_gamut(SceneSource::profiled_scene_at(pos)), vec3<f32>(0.0));
}

// Whether the scene bake holds a depth result's geometry: its uniforms hold the
// disparity's size.
fn scene_geometry_present() -> bool {
    return Bake::scene_bake.size.z > 0u;
}

// The working image: the unedited scene, scene-linear Rec.2020 before exposure,
// at the working size.
@group(0) @binding(117) var scene_working_image: texture_2d<f32>;

// The image's width and height in shorter edges, from the working size,
// which has the full image's aspect.
fn scene_aspect() -> vec2<f32> {
    let working = vec2<f32>(Bake::scene_bake_size());
    return working / min(working.x, working.y);
}

fn scene_layer(texel: vec2<i32>, layer: u32) -> vec4<f32> {
    return textureLoad(scene_bake_layers, Bake::scene_bake_clamp(texel), layer, 0);
}

// The texel offset of corner `corner` of the four read.
fn scene_corner(corner: u32) -> vec2<i32> {
    return vec2<i32>(i32(corner % 2u), i32(corner / 2u));
}

// 1 in the lane of corner `corner` of the four read: mobile GPUs keep a vector
// with a computed component index in memory.
fn scene_corner_lane(corner: u32) -> vec4<f32> {
    return select(vec4<f32>(0.0), vec4<f32>(1.0), vec4<u32>(corner) == vec4<u32>(0u, 1u, 2u, 3u));
}

// How far a pixel's guide differs from its working texels', as a share of
// theirs, before the difference counts as the photo's detail rather than its
// noise: at this much, half of it does.
const SCENE_GUIDE_NOISE: f32 = 0.12;

// The guide that coverage is evaluated with at full-image `uv`, where the
// unedited scene is `scene_rgb`. The coefficients were fitted to the working
// image, which averages the photo's noise away. With the noise of a single
// pixel they scatter coverage, so an edge of little contrast breaks into
// specks. The pixel's difference from the working image is therefore shrunk as
// a Wiener filter would, P / (P + N): small ones vanish, while a strand of hair
// or a crisp outline keeps its own.
fn scene_pixel_guide(uv: vec2<f32>, scene_rgb: vec3<f32>) -> vec3<f32> {
    let working = textureSampleLevel(scene_working_image, SceneAdjustments::local_mask_sampler, uv, 0.0);
    let mean = Bake::scene_bake_guide(working.rgb);
    let detail = Bake::scene_bake_guide(scene_rgb) - mean;
    let power = dot(detail, detail);
    let noise = SCENE_GUIDE_NOISE * SCENE_GUIDE_NOISE * dot(mean, mean) + 1e-9;
    return mean + detail * (power / (power + noise));
}

// The geometry at full-image `uv` of a pixel whose unedited scene colour is
// `scene_rgb`, at relief scale `relief_scale`.
fn scene_pixel(uv: vec2<f32>, scene_rgb: vec3<f32>, relief_scale: f32) -> ScenePixel {
    let size = Bake::scene_bake_size();
    let position = uv * vec2<f32>(size) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(position));
    let t = position - vec2<f32>(base);
    let bilinear = vec4<f32>((1.0 - t.x) * (1.0 - t.y), t.x * (1.0 - t.y), (1.0 - t.x) * t.y, t.x * t.y);

    var coefficients = vec4<f32>(0.0);
    var near_weights = vec4<f32>(0.0);
    var far_weights = vec4<f32>(0.0);
    var edge = false;
    // Sums over the texels by their weights: depth (x) and sky (y).
    var near_sum = vec2<f32>(0.0);
    var far_sum = vec2<f32>(0.0);
    var near_normal = vec3<f32>(0.0);
    var far_normal = vec3<f32>(0.0);
    for (var corner = 0u; corner < 4u; corner = corner + 1u) {
        let here = scene_corner_lane(corner);
        let weight = dot(bilinear, here);
        let texel = base + scene_corner(corner);
        let k = scene_layer(texel, Bake::SCENE_LAYER_COVERAGE);
        let g = scene_layer(texel, Bake::SCENE_LAYER_GEOMETRY);
        let n = scene_layer(texel, Bake::SCENE_LAYER_NORMALS);
        coefficients += weight * k;
        var near_weight = weight;
        var far_weight = weight;
        var sky = vec2<f32>(0.0, g.y);
        if Bake::scene_coverage_constant(k) {
            // One surface, the texel's own, on the side its coverage says.
            sky = vec2<f32>(select(0.0, 1.0, g.y >= 0.5));
            if k.w > 0.5 {
                far_weight = 0.0;
            } else {
                near_weight = 0.0;
            }
        } else {
            edge = true;
        }
        if near_weight > 0.0 {
            near_weights += near_weight * here;
            near_sum += near_weight * vec2<f32>(g.z, sky.x);
            near_normal += near_weight * Bake::scene_from_octahedral(n.xy);
        }
        if far_weight > 0.0 {
            far_weights += far_weight * here;
            far_sum += far_weight * vec2<f32>(g.w, sky.y);
            far_normal += far_weight * Bake::scene_from_octahedral(n.zw);
        }
    }
    let near_total = dot(near_weights, vec4<f32>(1.0));
    let far_total = dot(far_weights, vec4<f32>(1.0));
    // Away from edges coverage is constant and needs no guide.
    var guide = vec3<f32>(0.0);
    if edge {
        guide = scene_pixel_guide(uv, scene_rgb);
    }
    var coverage = Bake::scene_coverage_of(coefficients, guide);
    if near_total <= 0.0 {
        coverage = 0.0;
    } else if far_total <= 0.0 {
        coverage = 1.0;
    }
    let near_scale = 1.0 / max(near_total, 1e-6);
    let far_scale = 1.0 / max(far_total, 1e-6);
    near_weights *= near_scale;
    far_weights *= far_scale;
    near_sum *= near_scale;
    far_sum *= far_scale;

    var near = SceneSurface(vec3<f32>(0.0), vec3<f32>(0.0), scene_rgb, near_sum.x, near_sum.y, 0u);
    var far = SceneSurface(vec3<f32>(0.0), vec3<f32>(0.0), scene_rgb, far_sum.x, far_sum.y, 1u);
    let point = Camera::scene_image_point(uv, scene_aspect());
    if !(coverage > 0.0 && coverage < 1.0 && near_total > 0.0 && far_total > 0.0) {
        // One surface: the one that covers the pixel, which keeps its side.
        var normal = near_normal * near_scale;
        if coverage < 0.5 {
            near = far;
            normal = far_normal * far_scale;
        }
        near = scene_surface_at(near, normal, point, relief_scale);
        return ScenePixel(coverage, near, near, false, base, near_weights, far_weights);
    }
    if edge {
        near.color = vec3<f32>(0.0);
        far.color = vec3<f32>(0.0);
        for (var corner = 0u; corner < 4u; corner = corner + 1u) {
            let here = scene_corner_lane(corner);
            let texel = base + scene_corner(corner);
            near.color += dot(near_weights, here) * scene_layer(texel, Bake::SCENE_LAYER_NEAR).rgb;
            far.color += dot(far_weights, here) * scene_layer(texel, Bake::SCENE_LAYER_FAR).rgb;
        }
    }
    near = scene_surface_at(near, near_normal * near_scale, point, relief_scale);
    far = scene_surface_at(far, far_normal * far_scale, point, relief_scale);
    return ScenePixel(coverage, near, far, true, base, near_weights, far_weights);
}

// A surface's position and frame normal from its depth and summed normal.
fn scene_surface_at(surface: SceneSurface, normal_sum: vec3<f32>, point: vec2<f32>, relief_scale: f32) -> SceneSurface {
    let camera = Bake::scene_bake.camera;
    var result = surface;
    let z = Camera::scene_frame_depth(camera, surface.d, relief_scale);
    result.position = Camera::scene_frame_position(camera, point, z);
    var normal = vec3<f32>(0.0, 0.0, -1.0);
    if dot(normal_sum, normal_sum) > 1e-8 {
        normal = normalize(normal_sum);
    }
    result.normal = Camera::scene_frame_normal(camera, normal, point, z, relief_scale);
    return result;
}

// The pixel's colours of its two surfaces in the domain of `rgb`, the colour
// an effect receives, which may be edited: (near, far). They blend back to
// `rgb` exactly. The split is made on the unedited scene, where the bake's
// layer colours live: the near and far colours F and B are scaled per channel
// by the ratio of the pixel's colour to their blend, k = scene / (α F +
// (1 − α) B), so they keep the pixel's detail (§4.2) and stay non-negative.
// (Adding the residual scene − (α F + (1 − α) B) to both instead turns the
// darker surface negative wherever coverage is a little off at a high
// contrast, as a tree line against a bright sky.) Where the blend is nearly
// black the residual is added. Then both follow the edit by the ratio of
// luminance between `rgb` and the scene, with what that ratio does not
// explain added to both.
fn scene_split(pixel: ScenePixel, scene_rgb: vec3<f32>, rgb: vec3<f32>) -> array<vec3<f32>, 2> {
    if !pixel.in_band {
        return array<vec3<f32>, 2>(rgb, rgb);
    }
    let alpha = pixel.coverage;
    let blend = alpha * pixel.near.color + (1.0 - alpha) * pixel.far.color;
    let ratio = scene_rgb / max(blend, vec3<f32>(SCENE_SPLIT_LEAST_BLEND));
    let scaled = blend > vec3<f32>(SCENE_SPLIT_LEAST_BLEND);
    let residual = scene_rgb - blend;
    let near = select(pixel.near.color + residual, pixel.near.color * ratio, scaled);
    let far = select(pixel.far.color + residual, pixel.far.color * ratio, scaled);
    let gain = clamp(
        Common::safe_luma(max(rgb, vec3<f32>(0.0))) / max(Common::safe_luma(max(scene_rgb, vec3<f32>(0.0))), 1e-6),
        0.0,
        SCENE_SPLIT_MAX_GAIN,
    );
    let unexplained = rgb - gain * scene_rgb;
    return array<vec3<f32>, 2>(gain * near + unexplained, gain * far + unexplained);
}

// The largest edit gain the split follows: beyond it the edited colour is
// split as is.
const SCENE_SPLIT_MAX_GAIN: f32 = 256.0;
// A blend of the layer colours below this (scene-linear, about −16 EV from
// mid grey) is split by adding the residual: a ratio there is noise.
const SCENE_SPLIT_LEAST_BLEND: f32 = 3e-6;

// The two surfaces' results blended by coverage.
fn scene_blend(pixel: ScenePixel, near_rgb: vec3<f32>, far_rgb: vec3<f32>) -> vec3<f32> {
    if !pixel.in_band {
        return near_rgb;
    }
    return mix(far_rgb, near_rgb, pixel.coverage);
}

// How much of the light in light bake channel `channel` reaches `surface`, one
// of the pixel's, from the four texels the pixel read.
fn scene_visibility(pixel: ScenePixel, surface: SceneSurface, channel: u32) -> f32 {
    let layer = 2u * (channel / 4u) + surface.side;
    let weights = select(pixel.near_weights, pixel.far_weights, surface.side == 1u);
    var visibility = 0.0;
    for (var corner = 0u; corner < 4u; corner = corner + 1u) {
        if weights[corner] <= 0.0 {
            continue;
        }
        let texel = Bake::scene_bake_clamp(pixel.base + scene_corner(corner));
        visibility += weights[corner] * textureLoad(scene_visibility_layers, texel, layer, 0)[channel % 4u];
    }
    return visibility;
}

// A surface's normal averaged over a disc of `radius` shorter edges around
// full-image `uv`, as a light of that size integrates the surface. Taps whose
// surface leaves the tangent plane of `surface` by more than about the disc's
// size, such as a background beside a silhouette, are rejected, so a nearby
// surface does not tilt this one. Each tap reads one working texel and takes
// whichever of its surfaces lies closer to the plane.
fn scene_soft_normal(surface: SceneSurface, uv: vec2<f32>, radius: f32, relief_scale: f32) -> vec3<f32> {
    let size = vec2<f32>(Bake::scene_bake_size());
    let aspect = scene_aspect();
    let short = min(size.x, size.y);
    if radius * short < 1.0 {
        return surface.normal;
    }
    let camera = Bake::scene_bake.camera;
    // Plane distance relative to depth that still counts as the surface.
    let tolerance = 0.01 + 2.0 * Camera::scene_frame_position(camera, vec2<f32>(radius), 1.0).x;
    var sum = surface.normal;
    // Each tap lies the golden angle, 2.39996323, further around than the last.
    let turn = vec2<f32>(-0.73736888, 0.67549029);
    var direction = vec2<f32>(1.0, 0.0);
    for (var tap = 0u; tap < SCENE_SOFT_NORMAL_TAPS; tap = tap + 1u) {
        let distance = radius * sqrt((f32(tap) + 0.5) / f32(SCENE_SOFT_NORMAL_TAPS));
        let tap_uv = uv + distance * direction / aspect;
        direction = vec2<f32>(
            direction.x * turn.x - direction.y * turn.y,
            direction.x * turn.y + direction.y * turn.x,
        );
        let texel = vec2<i32>(floor(tap_uv * size));
        let g = scene_layer(texel, Bake::SCENE_LAYER_GEOMETRY);
        let n = scene_layer(texel, Bake::SCENE_LAYER_NORMALS);
        let point = Camera::scene_image_point(tap_uv, aspect);
        let near_z = Camera::scene_frame_depth(camera, g.z, relief_scale);
        let far_z = Camera::scene_frame_depth(camera, g.w, relief_scale);
        let near_offset = dot(surface.normal, Camera::scene_frame_position(camera, point, near_z) - surface.position);
        let far_offset = dot(surface.normal, Camera::scene_frame_position(camera, point, far_z) - surface.position);
        let use_far = abs(far_offset) < abs(near_offset);
        let best = min(abs(near_offset), abs(far_offset)) / surface.position.z;
        let best_normal = Camera::scene_frame_normal(
            camera, Bake::scene_from_octahedral(select(n.xy, n.zw, use_far)), point,
            select(near_z, far_z, use_far), relief_scale,
        );
        let residual = best / tolerance;
        sum += best_normal * exp(-residual * residual);
    }
    return normalize(sum);
}

const SCENE_SOFT_NORMAL_TAPS: u32 = 8u;

// The air light (L3, air_light.wgsl): its texture, with the grid and region
// it holds in Lights::scene_air.
@group(0) @binding(114) var scene_air_tex: texture_2d_array<f32>;

// Depth difference, as a share of frame depth, over which a grid texel's
// share stops counting for a surface: the rays of the texels around a pixel
// that met another surface do not shade it.
const SCENE_AIR_DEPTH_TOLERANCE: f32 = 0.05;

// The share of the light in light bake channel `channel` that a view ray at
// full-image `uv` receives in the air on its way to `surface`, which the
// scene does not shadow (1 when no air light is built). A joint bilateral
// upsample of the air light's grid (Kopf et al., "Joint Bilateral
// Upsampling", 2007): the four grid texels around the pixel, each read on the
// side (near or far surface) whose depth lies closer to the surface's, by
// their bilinear weight times how alike that depth is. So shafts end on the
// photo's own outlines, at the pixel's resolution.
fn scene_air_light(uv: vec2<f32>, surface: SceneSurface, channel: u32) -> f32 {
    let air = Lights::scene_air;
    if air.march.x == 0u || channel >= 4u * air.march.w {
        return 1.0;
    }
    let camera = Bake::scene_bake.camera;
    let position = uv * vec2<f32>(air.image.xy) / f32(air.march.x) - vec2<f32>(0.5) - vec2<f32>(air.region.xy);
    let base = vec2<i32>(floor(position));
    let t = position - vec2<f32>(base);
    let last = air.region.zw - vec2<i32>(1);
    let own = log(Camera::scene_frame_depth(camera, surface.d, 1.0));
    let layer = 1u + 2u * (channel / 4u);
    var total = 0.0;
    var share = 0.0;
    var closest = 1e9;
    var closest_share = 1.0;
    for (var corner = 0u; corner < 4u; corner = corner + 1u) {
        let offset = scene_corner(corner);
        let texel = clamp(base + offset, vec2<i32>(0), last);
        let depths = textureLoad(scene_air_tex, texel, 0, 0).xy;
        let differences = abs(vec2<f32>(
            log(Camera::scene_frame_depth(camera, depths.x, 1.0)),
            log(Camera::scene_frame_depth(camera, depths.y, 1.0)),
        ) - vec2<f32>(own));
        let side = select(0u, 1u, differences.y < differences.x);
        let difference = min(differences.x, differences.y) / SCENE_AIR_DEPTH_TOLERANCE;
        let value = textureLoad(scene_air_tex, texel, layer + side, 0)[channel % 4u];
        let bilinear = select(1.0 - t.x, t.x, offset.x == 1) * select(1.0 - t.y, t.y, offset.y == 1);
        let weight = bilinear * exp(-difference * difference);
        total += weight;
        share += weight * value;
        if difference < closest {
            closest = difference;
            closest_share = value;
        }
    }
    if total < 1e-4 {
        return closest_share;
    }
    return share / total;
}
