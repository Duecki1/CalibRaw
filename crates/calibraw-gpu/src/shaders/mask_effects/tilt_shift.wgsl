
const MASK_TILT_SHIFT_PI: f32 = 3.14159265;

fn mask_tilt_shift_weight(pos: vec2<i32>, params: MaskEffectParams) -> f32 {
    let full_size = vec2<f32>(
        f32(max(Common::camera_uniforms.full_width, 1u)),
        f32(max(Common::camera_uniforms.full_height, 1u)),
    );
    let short_edge = max(min(full_size.x, full_size.y), 1.0);
    let center = mask_effect_lane_pair(params, TILT_SHIFT_CENTER_X_LANE) / 100.0 * full_size;
    let global_pos = vec2<f32>(pos + Common::tile_origin()) + vec2<f32>(0.5);
    let angle = mask_effect_lane(params, TILT_SHIFT_ANGLE_LANE) * MASK_TILT_SHIFT_PI / 180.0;
    let normal = vec2<f32>(-sin(angle), cos(angle));
    let distance_percent = abs(dot(global_pos - center, normal)) / short_edge * 100.0;
    let sharp_half_width = mask_effect_lane(params, TILT_SHIFT_FOCUS_WIDTH_LANE) * 0.5;
    let feather = max(mask_effect_lane(params, TILT_SHIFT_FEATHER_LANE), 0.1);
    return smoothstep(sharp_half_width, sharp_half_width + feather, distance_percent);
}

// `defocused_radius`, in reference pixels, is the Radius scaled by the caller by
// distance from the focus band (`mask_tilt_shift_weight`).
// A Gaussian falloff gives a soft defocus shoulder, avoiding a sharp/blurred
// double image in the transition. The support remains bounded by 144 pixels.
fn mask_tilt_shift_at(pos: vec2<i32>, defocused_radius: f32, mask: MaskBlurCoverage) -> vec3<f32> {
    let radius = mask_focus_blur_radius(defocused_radius, 144.0);
    let center = SceneAdjustments::local_effects_at(pos);
    if radius <= 1e-6 { return center; }
    let rings = u32(clamp(ceil(radius), 2.0, 12.0));
    var sum = vec3<f32>(0.0);
    var total_weight = 0.0;
    var kernel_weight = 0.0;
    for (var ring = 0u; ring < 12u; ring += 1u) {
        if ring >= rings { break; }
        let radial = (f32(ring) + 0.5) / f32(rings);
        let pairs = 2u * ring + 2u;
        let weight = radial * exp(-3.5 * radial * radial) / f32(pairs);
        let step_angle = MASK_TILT_SHIFT_PI / f32(pairs);
        let start_angle = fract(f32(ring) * 0.381966) * step_angle;
        let ring_r = radius * radial;
        let dc = cos(step_angle);
        let ds = sin(step_angle);
        var dir = vec2<f32>(cos(start_angle), sin(start_angle)) * ring_r;
        for (var pair = 0u; pair < 24u; pair += 1u) {
            if pair >= pairs { break; }
            let ahead = vec2<f32>(pos) + dir;
            let behind = vec2<f32>(pos) - dir;
            let ahead_weight = weight * mask_blur_tap_weight(mask, ahead);
            let behind_weight = weight * mask_blur_tap_weight(mask, behind);
            sum += mask_effect_source_linear_at(ahead) * ahead_weight
                + mask_effect_source_linear_at(behind) * behind_weight;
            total_weight += ahead_weight + behind_weight;
            kernel_weight += 2.0 * weight;
            dir = vec2<f32>(dir.x * dc - dir.y * ds, dir.x * ds + dir.y * dc);
        }
    }
    return mask_blur_masked_mean(sum, total_weight, kernel_weight, center);
}
