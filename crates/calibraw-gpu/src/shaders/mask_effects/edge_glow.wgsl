
fn luminous_edge_sample(pos: vec2<f32>) -> f32 {
    let rgb = mask_effect_source_linear_at(pos);
    // A soft black floor rejects shadow noise without singular log(black) edges.
    return log2(1.0 + max(Common::safe_luma(rgb), 0.0) / 0.08);
}

fn luminous_edge_row(pos: vec2<f32>, width: f32) -> ContourRow {
    let step = vec2<f32>(width, 0.0);
    return contour_row(
        vec2<f32>(luminous_edge_sample(pos - 2.0 * step), luminous_edge_sample(pos + 2.0 * step)),
        vec3<f32>(luminous_edge_sample(pos - step), luminous_edge_sample(pos), luminous_edge_sample(pos + step)),
    );
}

// The contour at tile pixel `pos` (contours in effect_api.wgsl).
fn luminous_edge_profile(pos: vec2<i32>, params: MaskEffectParams) -> vec2<f32> {
    let edge_width = clamp(mask_effect_lane(params, EDGE_GLOW_EDGE_WIDTH_LANE), 0.5, 8.0);
    let width = mask_focus_blur_radius(edge_width, 24.0);
    let detail = mask_effect_percent(params, EDGE_GLOW_DETAIL_LANE);
    let threshold = mix(0.16, 0.012, detail);
    let p = vec2<f32>(pos);
    let down = vec2<f32>(0.0, width);
    let row_0 = luminous_edge_row(p - 2.0 * down, width);
    let row_1 = luminous_edge_row(p - down, width);
    let row_2 = luminous_edge_row(p, width);
    let row_3 = luminous_edge_row(p + down, width);
    let row_4 = luminous_edge_row(p + 2.0 * down, width);
    return contour_profile(
        contour_cores(row_0, row_1, row_2, threshold),
        contour_cores(row_1, row_2, row_3, threshold),
        contour_cores(row_2, row_3, row_4, threshold),
    );
}

fn apply_edge_glow(pos: vec2<i32>, source_rgb: vec3<f32>, params: MaskEffectParams) -> vec3<f32> {
    let amount = mask_effect_percent(params, EDGE_GLOW_AMOUNT_LANE);
    if amount <= 1e-6 { return source_rgb; }
    let profile = luminous_edge_profile(pos, params);
    let glow = mask_effect_percent(params, EDGE_GLOW_GLOW_LANE);
    let color = mask_effect_picker_color_to_working(mask_effect_color(params, EDGE_GLOW_COLOR_LANE));
    let emission = profile.x * 0.36 + profile.y * glow * 0.22;
    // Scene-linear addition retains detail without a whole-image exposure lift.
    return source_rgb + color * emission * amount;
}
