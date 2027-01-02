#import calibraw::common as Common
#import calibraw::color as Color
#import calibraw::profile as Profile

// The demosaiced scene in camera RGB, shared by tone analysis and the scene
// adjustment passes. Some Mali Vulkan compilers crash when image operands are
// function parameters, so the binding lives here instead of being passed in.
@group(0) @binding(11) var scene_tex: texture_2d<f32>;

// Camera RGB at a tile-local pixel: the scene itself, or the positive of a
// scanned film negative (film_positive). Every scene stage reads it here, so
// tone analysis, adjustments and Dehaze all see the positive.
fn source_scene_at(pos: vec2<i32>) -> vec3<f32> {
    return film_positive(textureLoad(scene_tex, Common::clamp_pos(pos), 0).xyz);
}

// CameraUniforms::film_base.w; FILM_MODE_* in params.rs. FILM_MODE_COLOR,
// any other value, inverts each channel on its own.
const FILM_MODE_POSITIVE: u32 = 0u;
const FILM_MODE_MONOCHROME: u32 = 2u;
// FILM_MIN_TRANSMITTANCE and MONOCHROME_DENSITY_WEIGHTS in film_negative.rs.
const FILM_MIN_TRANSMITTANCE: f32 = 1.0 / 16384.0;
const FILM_MONOCHROME_WEIGHTS: vec3<f32> = vec3<f32>(0.25, 0.5, 0.25);

// The positive of a scanned film negative in camera RGB, as
// FilmNegative::positive (film_negative.rs) computes it before white
// balance; the model is documented there. `camera_rgb` is the scene
// texture's linear camera RGB, which film_base shares. The base's light
// (unexposed film) is density 0, black in the positive; denser film is stops
// of density above it, raised by each channel's exponent. Light below
// 1/16384 of the base, such as an opaque film holder or noise below black,
// counts as 14 stops, so the result stays finite; film brighter than the
// base goes below black. A black-and-white negative inverts one density, the
// weighted mean of the channels'. The white balance follows as gains, and
// the camera transform then treats the positive like any camera RGB.
fn film_positive(camera_rgb: vec3<f32>) -> vec3<f32> {
    let base = Common::camera_uniforms.film_base;
    let mode = u32(round(base.w));
    if mode == FILM_MODE_POSITIVE {
        return camera_rgb;
    }
    let transmittance = max(
        camera_rgb / max(base.xyz, vec3<f32>(1e-6)),
        vec3<f32>(FILM_MIN_TRANSMITTANCE),
    );
    var density = -log2(transmittance);
    if mode == FILM_MODE_MONOCHROME {
        density = vec3<f32>(dot(density, FILM_MONOCHROME_WEIGHTS));
    }
    let exponents = Common::camera_uniforms.film_exponents;
    let positive = exp2(exponents.w) * (exp2(exponents.xyz * density) - vec3<f32>(1.0));
    return positive * Common::camera_uniforms.film_gains.xyz;
}

// Scene radiance (RAWs, camera-linear and float rasters) rather than a
// developed photo. Rust's ViewTransformMode::select makes this decision and
// gives exactly these sources a scene view transform: the sigmoid or the
// camera profile's tone curve.
fn source_is_scene_referred() -> bool {
    return Common::view_transform_renders_scene();
}

// Full-image normalized coordinates of a tile-local pixel center, matching
// `local_mask_uv` so previews, detail crops and export tiles sample the same
// position of the local white-balance grid.
fn full_image_uv_at(pos: vec2<i32>) -> vec2<f32> {
    let full_size = vec2<f32>(
        f32(max(Common::camera_uniforms.full_width, 1u)),
        f32(max(Common::camera_uniforms.full_height, 1u)),
    );
    let global_pos = vec2<f32>(pos + Common::tile_origin()) + vec2<f32>(0.5);
    return clamp(global_pos / full_size, vec2<f32>(0.0), vec2<f32>(1.0));
}

// Applies the spatial mixed-light residual `(u, v)` in linear sRGB inside
// linear Rec.2020, normalized by Rec.709/sRGB luminance so neutral surfaces
// keep uniform brightness across warm and cool zones. Bit-identical fast path
// when no local map is uploaded.
fn apply_local_white_balance(working: vec3<f32>, pos: vec2<i32>) -> vec3<f32> {
    let info = Common::camera_uniforms.local_wb_map;
    if info.x == 0u || info.y == 0u {
        return working;
    }
    let uv = Profile::sample_local_wb_uv(full_image_uv_at(pos));
    let inv_r = exp(-uv.x);
    let inv_b = exp(-uv.y);
    let luma_norm = 0.2126 * inv_r + 0.7152 + 0.0722 * inv_b;
    let gains = vec3<f32>(inv_r, 1.0, inv_b) / max(luma_norm, 1e-6);
    let srgb = Common::REC2020_TO_SRGB * working;
    return Common::SRGB_TO_REC2020 * (srgb * gains);
}

// Camera RGB `camera_rgb` in linear working RGB at tile-local pixel `pos`,
// before camera characterization. Global white balance reaches only sources
// with a camera white-balance model, through the CFA multipliers or the camera
// transform; developed photos have none and keep their colours. Scene-referred
// sources leave inside Rec.2020, so no later stage sees the negative channels a
// camera matrix gives narrow-band light.
fn working_from_camera_at(camera_rgb: vec3<f32>, pos: vec2<i32>) -> vec3<f32> {
    var working = Color::cam_to_working(camera_rgb);
    working = apply_local_white_balance(working, pos);

    if source_is_scene_referred() {
        // migration: remove in v2.0.0, with SCENE_RENDERING_HUE_PRESERVING.
        if Common::camera_uniforms.scene_rendering == Common::SCENE_RENDERING_HUE_PRESERVING {
            working = Color::compress_scene_gamut(working);
        } else {
            working = Color::desaturate_negative_values(working);
        }
    }
    return working;
}

// The squared distance of tile-local pixel `pos` from the centre of the whole
// photo, 0 there and 1 at the corners: the falloff of a manual lens
// correction's vignetting (Rust `ManualLensModel::vignetting_stops`). Positions
// outside the photo, such as tile halos, take the value at its edge.
fn corner_share_at(pos: vec2<i32>) -> f32 {
    let extent = max(vec2<f32>(Common::full_image_max()), vec2<f32>(1.0));
    let global = clamp(vec2<f32>(pos + Common::tile_origin()), vec2<f32>(0.0), extent);
    let offset = 2.0 * global - extent;
    return dot(offset, offset) / dot(extent, extent);
}

// Camera RGB `camera_rgb` at tile-local pixel `pos` after camera
// characterization at the profile's exposure and a camera look's corner
// exposure, before the edit's own exposure.
fn profiled_from_camera_at(camera_rgb: vec3<f32>, pos: vec2<i32>) -> vec3<f32> {
    let characterized = Profile::apply_camera_characterization(
        working_from_camera_at(camera_rgb, pos),
    );
    let profile_exposure_ev = bitcast<f32>(Common::camera_uniforms.profile_flags.z);
    let corner_ev = Common::camera_uniforms.corner_exposure_ev * corner_share_at(pos);
    return characterized * exp2(profile_exposure_ev + corner_ev);
}

// The profiled scene at a tile-local pixel (`profiled_from_camera_at`). The
// scene preparation starts from it; tone analysis and Dehaze measure it, so
// their statistics do not follow the exposure slider.
fn profiled_scene_at(pos: vec2<i32>) -> vec3<f32> {
    return profiled_from_camera_at(source_scene_at(pos), pos);
}
