// Text and Image: blocks of text and images drawn over the finished photo,
// after the view transform, grain and vignette (film_finish.wgsl), in card
// order. Image packs Text's lanes (TEXT_*_LANE), so one function draws both.
//
// Coordinates: a block is placed in the developed output (effect_output_uv),
// its center in percent of the output frame and the extent of what it draws in
// percent of the frame's shorter side, turned by its rotation (degrees,
// clockwise on screen) around its center. What it draws lies in the middle of
// the block, or SHIFT to the right along its width. The atlas
// (graphics_atlas.rs) holds each block rasterized at about the size this
// render draws it, never smaller: ATLAS_X/Y is the raster's top-left texel and
// ATLAS_W/H the texels the block's extent maps to. A one-texel transparent
// gutter surrounds each raster, so the bilinear filter below fades a block's
// edges instead of reading its neighbours.
//
// Colour: the atlas is Rgba8UnormSrgb and holds premultiplied linear sRGB,
// whose loads return linear values. Text keeps only its coverage in alpha and
// takes its colour, sRGB as picked, from its slot. Blending is
// `colour + rgb * (1 - alpha)` in display-linear Rec.2020, the working space
// of this stage, so values the blocks do not cover stay bit-identical. In a
// blend mode other than Normal the colour is first combined with the photo's
// under it (blend_colors), on sRGB-encoded values as in other editors, but of
// Rec.2020 primaries, so saturated colours can differ from one that blends sRGB.
//
// Filtering is a bilinear blend of four textureLoad texels, not a sampler,
// so the result does not depend on a GPU's filtering precision.

@group(0) @binding(62) var graphics_atlas_tex: texture_2d<f32>;

// The atlas texel at `texel`, or transparent outside the raster's region
// `low`..=`high` (its gutter included).
fn graphics_atlas_texel(texel: vec2<i32>, low: vec2<i32>, high: vec2<i32>) -> vec4<f32> {
    if any(texel < low) || any(texel > high) {
        return vec4<f32>(0.0);
    }
    return textureLoad(graphics_atlas_tex, texel, 0);
}

// What the Text or Image slot `params` draws at `pos`: premultiplied colour in
// display-linear Rec.2020 and its alpha, its opacity applied; transparent
// outside the block.
fn graphic_at(pos: vec2<i32>, params: MaskEffectParams, is_text: bool) -> vec4<f32> {
    let extent = vec2<f32>(
        mask_effect_lane(params, TEXT_EXTENT_W_LANE),
        mask_effect_lane(params, TEXT_EXTENT_H_LANE),
    );
    let box_texels = vec2<f32>(
        mask_effect_lane(params, TEXT_ATLAS_W_LANE),
        mask_effect_lane(params, TEXT_ATLAS_H_LANE),
    );
    let opacity = mask_effect_percent(params, TEXT_OPACITY_LANE);
    if any(extent <= vec2<f32>(0.0)) || any(box_texels <= vec2<f32>(0.0)) || opacity <= 1e-6 {
        return vec4<f32>(0.0);
    }
    let frame = effect_output_size();
    let short_edge = min(frame.x, frame.y);
    let center = mask_effect_lane_pair(params, TEXT_CENTER_X_LANE) / 100.0 * frame;
    let offset = effect_output_uv(pos) * frame - center;
    let angle = radians(mask_effect_lane(params, TEXT_ROTATION_LANE));
    let cosine = cos(angle);
    let sine = sin(angle);
    // The inverse of a clockwise turn on screen, whose y points down.
    let local = vec2<f32>(
        offset.x * cosine + offset.y * sine
            - mask_effect_lane(params, TEXT_SHIFT_LANE) / 100.0 * short_edge,
        -offset.x * sine + offset.y * cosine,
    );
    let block = extent / 100.0 * short_edge;
    let texel = (local / block + vec2<f32>(0.5)) * box_texels;
    // Beyond the gutter nothing is drawn.
    if any(texel < vec2<f32>(-1.0)) || any(texel > box_texels + vec2<f32>(1.0)) {
        return vec4<f32>(0.0);
    }
    let origin = vec2<i32>(
        i32(mask_effect_lane(params, TEXT_ATLAS_X_LANE)),
        i32(mask_effect_lane(params, TEXT_ATLAS_Y_LANE)),
    );
    let low = origin - vec2<i32>(1);
    let high = origin + vec2<i32>(ceil(box_texels));
    let position = texel - vec2<f32>(0.5);
    let base = floor(position);
    let blend = position - base;
    let corner = origin + vec2<i32>(base);
    let top = mix(
        graphics_atlas_texel(corner, low, high),
        graphics_atlas_texel(corner + vec2<i32>(1, 0), low, high),
        blend.x,
    );
    let bottom = mix(
        graphics_atlas_texel(corner + vec2<i32>(0, 1), low, high),
        graphics_atlas_texel(corner + vec2<i32>(1, 1), low, high),
        blend.x,
    );
    let sampled = mix(top, bottom, blend.y);
    let alpha = clamp(sampled.a, 0.0, 1.0);
    var color: vec3<f32>;
    if is_text {
        color = mask_effect_picker_color_to_working(mask_effect_color(params, TEXT_COLOR_LANE)) * alpha;
    } else {
        color = max(Common::SRGB_TO_REC2020 * min(sampled.rgb, vec3<f32>(alpha)), vec3<f32>(0.0));
    }
    return vec4<f32>(color, alpha) * opacity;
}

// `source` over an opaque `backdrop` in blend mode `mode`, for each component,
// 0–1: the separable modes of W3C Compositing and Blending Level 1, 10.1
// (https://www.w3.org/TR/compositing-1/#blendingseparable). Hard light and
// Overlay choose between Multiply(a, 2b) = 2ab and
// Screen(a, 2b - 1) = 2 Screen(a, b) - 1.
fn blend_colors(mode: u32, backdrop: vec3<f32>, source: vec3<f32>) -> vec3<f32> {
    let multiplied = backdrop * source;
    let screened = backdrop + source - multiplied;
    let half = vec3<f32>(0.5);
    // Keeps the divisions of Color burn and Color dodge finite; both still
    // reach the limits the specification gives them.
    let least = vec3<f32>(1e-6);
    if mode == BLEND_DARKEN_ID { return min(backdrop, source); }
    if mode == BLEND_MULTIPLY_ID { return multiplied; }
    if mode == BLEND_COLORBURN_ID {
        return 1.0 - min((1.0 - backdrop) / max(source, least), vec3<f32>(1.0));
    }
    if mode == BLEND_LIGHTEN_ID { return max(backdrop, source); }
    if mode == BLEND_SCREEN_ID { return screened; }
    if mode == BLEND_COLORDODGE_ID {
        return min(backdrop / max(1.0 - source, least), vec3<f32>(1.0));
    }
    if mode == BLEND_OVERLAY_ID {
        return select(2.0 * screened - 1.0, 2.0 * multiplied, backdrop <= half);
    }
    if mode == BLEND_SOFTLIGHT_ID {
        let lifted = select(
            sqrt(backdrop),
            ((16.0 * backdrop - 12.0) * backdrop + 4.0) * backdrop,
            backdrop <= vec3<f32>(0.25),
        );
        return backdrop + (2.0 * source - 1.0)
            * select(lifted - backdrop, backdrop - backdrop * backdrop, source <= half);
    }
    if mode == BLEND_HARDLIGHT_ID {
        return select(2.0 * screened - 1.0, 2.0 * multiplied, source <= half);
    }
    if mode == BLEND_DIFFERENCE_ID { return abs(backdrop - source); }
    if mode == BLEND_EXCLUSION_ID { return screened - multiplied; }
    return source;
}

// Display-linear `rgb` as the blend modes read it.
fn blend_encoded(rgb: vec3<f32>) -> vec3<f32> {
    return Color::srgb_oetf(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)));
}

// Draws every Text and Image slot over `input_rgb`, in card order, each where
// its mask lets it show.
fn apply_graphics(pos: vec2<i32>, input_rgb: vec3<f32>) -> vec3<f32> {
    // The effect inputs bind a one-texel placeholder when there are no rasters.
    if textureDimensions(graphics_atlas_tex).x == 1u { return input_rgb; }
    var rgb = input_rgb;
    let count = Common::mask_slot_count();
    for (var index = 0u; index < count; index += 1u) {
        let state = Common::mask_metadata(index);
        let is_text = Common::mask_slot_applies(state, MASK_EFFECT_TEXT_ID);
        if !is_text && !Common::mask_slot_applies(state, MASK_EFFECT_IMAGE_ID) { continue; }
        let params = mask_effect_params(index);
        let graphic = graphic_at(pos, params, is_text);
        if graphic.a <= 0.0 { continue; }
        let weight = SceneAdjustments::local_mask_weight(pos, index);
        if weight <= 1e-6 { continue; }
        let blend = u32(mask_effect_lane(params, TEXT_BLEND_LANE));
        if blend == BLEND_NORMAL_ID {
            rgb = graphic.rgb * weight + rgb * (1.0 - graphic.a * weight);
        } else {
            let source = blend_encoded(graphic.rgb / graphic.a);
            let blended = blend_colors(blend, blend_encoded(rgb), source);
            rgb = mix(rgb, Color::srgb_eotf(blended), graphic.a * weight);
        }
    }
    return rgb;
}
