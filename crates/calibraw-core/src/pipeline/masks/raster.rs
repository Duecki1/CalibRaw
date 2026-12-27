//! Rasterizing mask components into coverage at a target resolution.

use super::bilinear::{Bilinear, UNIT_LEVELS};
use super::*;

pub(super) fn uses_corrected_uv(geometry: &MaskGeometry) -> bool {
    matches!(
        geometry,
        MaskGeometry::Radial {
            initialized: true,
            ..
        } | MaskGeometry::Linear {
            initialized: true,
            ..
        }
    )
}

/// Share the lens inverse across every analytic shape in a layer. UVs may lie
/// outside the crop: corrected geometry must not be clipped to native crop bounds.
pub(super) fn corrected_region_uv(
    extent: [u32; 2],
    region: [u32; 4],
    full_size: [u32; 2],
    lens: &LensGeometryMap,
) -> Vec<[f32; 2]> {
    let full = full_size.map(|value| value.max(1));
    let origin = [
        region[0] as f32 / full[0] as f32,
        region[1] as f32 / full[1] as f32,
    ];
    let scale = [
        region[2].max(1) as f32 / full[0] as f32,
        region[3].max(1) as f32 / full[1] as f32,
    ];
    let last = full.map(|value| value.saturating_sub(1) as f32);
    let corrected_positions = lens.corrected_positions(full[0], full[1]);
    let [width, height] = extent.map(|value| value as usize);
    if width == 0 || height == 0 {
        return Vec::new();
    }
    // A pixel's native coordinate on each axis depends on that axis alone, so
    // each column and row is placed on the grid once.
    let columns: Vec<_> = (0..width)
        .map(|x| {
            let u = (region[0] as f32
                + (x as f32 + 0.5) * region[2].max(1) as f32 / extent[0] as f32)
                / full[0] as f32;
            // Match the UI's UV-to-lens convention, which uses the last pixel
            // coordinate rather than full extent or a half-pixel offset.
            (u, corrected_positions.column(u * last[0]))
        })
        .collect();
    let rows: Vec<_> = (0..height)
        .map(|y| {
            let v = (region[1] as f32
                + (y as f32 + 0.5) * region[3].max(1) as f32 / extent[1] as f32)
                / full[1] as f32;
            (v, corrected_positions.row(v * last[1]))
        })
        .collect();
    let mut uv = vec![[0.0f32; 2]; width * height];
    uv.par_chunks_mut(width)
        .zip(rows.par_iter())
        .for_each(|(line, &(v, row))| {
            for (out, &(u, column)) in line.iter_mut().zip(&columns) {
                let native_uv = [u, v];
                let corrected = corrected_positions.at(column, row);
                *out = std::array::from_fn(|axis| {
                    let uv = if last[axis] > 0.0 {
                        corrected[axis] / last[axis]
                    } else {
                        native_uv[axis]
                    };
                    (uv - origin[axis]) / scale[axis].max(f32::EPSILON)
                });
            }
        });
    uv
}

pub(super) fn crop_mask_image(source: &MaskImage, u0: f32, v0: f32, du: f32, dv: f32) -> MaskImage {
    let mut cropped = source.clone();
    cropped.sampling_rect = crop_sampling_rect(source.sampling_rect, u0, v0, du, dv);
    cropped
}

pub(super) fn crop_depth_selection_map(
    source: &crate::pipeline::DepthSelectionMap,
    u0: f32,
    v0: f32,
    du: f32,
    dv: f32,
) -> crate::pipeline::DepthSelectionMap {
    let mut cropped = source.clone();
    cropped.sampling_rect = crop_sampling_rect(source.sampling_rect, u0, v0, du, dv);
    cropped
}

pub(super) fn crop_rgb_image(
    source: &MaskRgbImage,
    u0: f32,
    v0: f32,
    du: f32,
    dv: f32,
) -> MaskRgbImage {
    let mut cropped = source.clone();
    cropped.sampling_rect = crop_sampling_rect(source.sampling_rect, u0, v0, du, dv);
    cropped
}

fn crop_sampling_rect(source: [f32; 4], u0: f32, v0: f32, du: f32, dv: f32) -> [f32; 4] {
    let source_width = source[2] - source[0];
    let source_height = source[3] - source[1];
    [
        source[0] + u0 * source_width,
        source[1] + v0 * source_height,
        source[0] + (u0 + du) * source_width,
        source[1] + (v0 + dv) * source_height,
    ]
}

pub(super) fn rasterize_component(
    component: &MaskComponent,
    width: u32,
    height: u32,
    image: RasterImage,
    subject_refinement: &SubjectRefinement,
    corrected_uv: Option<&[[f32; 2]]>,
) -> Vec<f32> {
    // Square preview atlases and aspect-preserving detail rasters must measure
    // grow/feather in the same image space. Shape on an image-aspect grid, then
    // map coverage to the requested atlas. Keep that grid even at zero sliders
    // so starting a drag does not change the generated matte or path sampling.
    let needs_isotropic_grid = match &component.geometry {
        MaskGeometry::Ai { mask: Some(_), .. }
        | MaskGeometry::Object { mask: Some(_), .. }
        | MaskGeometry::Person { mask: Some(_), .. } => true,
        MaskGeometry::Path { points, .. } => points.len() >= 3,
        MaskGeometry::LuminanceRange {
            source: Some(_), ..
        }
        | MaskGeometry::ColorRange {
            source: Some(_),
            sampled: true,
            ..
        }
        | MaskGeometry::DepthRange {
            depth: Some(_),
            source: Some(_),
            ..
        } => true,
        _ => false,
    };
    if needs_isotropic_grid {
        let space = MaskRasterSpace::new(width, height, image);
        if let Some([internal_width, internal_height]) = space.isotropic_extent() {
            let coverage = rasterize_component_internal(
                component,
                internal_width,
                internal_height,
                image,
                subject_refinement,
                None,
            );
            return resample_coverage(&coverage, internal_width, internal_height, width, height);
        }
    }
    rasterize_component_internal(
        component,
        width,
        height,
        image,
        subject_refinement,
        corrected_uv,
    )
}

fn resample_coverage(
    source: &[f32],
    source_width: u32,
    source_height: u32,
    width: u32,
    height: u32,
) -> Vec<f32> {
    let sample_axis = |index: u32, target_extent: u32, source_extent: u32| {
        // Match raster sampling at pixel centers and extend the edge pixels.
        let position = ((index as f64 + 0.5) * source_extent as f64 / target_extent as f64 - 0.5)
            .clamp(0.0, (source_extent - 1) as f64);
        let lower = position.floor() as usize;
        let upper = (lower + 1).min(source_extent as usize - 1);
        (lower, upper, (position - lower as f64) as f32)
    };
    let columns: Vec<_> = (0..width)
        .map(|x| sample_axis(x, width, source_width))
        .collect();
    let mut output = vec![0.0; width as usize * height as usize];
    output
        .par_chunks_mut(width as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let (y0, y1, wy) = sample_axis(y as u32, height, source_height);
            let row0 = &source[y0 * source_width as usize..][..source_width as usize];
            let row1 = &source[y1 * source_width as usize..][..source_width as usize];
            for (value, &(x0, x1, wx)) in row.iter_mut().zip(&columns) {
                let top = row0[x0] + (row0[x1] - row0[x0]) * wx;
                let bottom = row1[x0] + (row1[x1] - row1[x0]) * wx;
                *value = (top + (bottom - top) * wy).clamp(0.0, 1.0);
            }
        });
    output
}

fn rasterize_component_internal(
    component: &MaskComponent,
    width: u32,
    height: u32,
    image: RasterImage,
    subject_refinement: &SubjectRefinement,
    corrected_uv: Option<&[[f32; 2]]>,
) -> Vec<f32> {
    let mut space = MaskRasterSpace::new(width, height, image);
    space.corrected_uv = corrected_uv;
    match &component.geometry {
        MaskGeometry::Fullscreen => {
            raster_buffers::coverage_buffer(width as usize * height as usize, 1.0)
        }
        MaskGeometry::Brush {
            overlap_enabled,
            stroke_starts,
            dabs,
            ..
        } => rasterize_recorded_brush(space, dabs, *overlap_enabled, stroke_starts),
        MaskGeometry::Radial {
            center,
            radius,
            rotation,
            feather,
            initialized: true,
        } => rasterize_radial(space, *center, *radius, *rotation, *feather),
        MaskGeometry::Linear {
            start,
            end,
            feather,
            initialized: true,
        } => rasterize_linear(space, *start, *end, *feather),
        MaskGeometry::Path {
            points,
            grow,
            feather,
        } if points.len() >= 3 => rasterize_path(space, points, *grow, *feather),
        MaskGeometry::Ai {
            mask: Some(mask),
            grow,
            feather,
        } => {
            let mut coverage = rasterize_mask_image(width, height, mask);
            if matches!(component.kind, MaskKind::Subject | MaskKind::Background)
                && !subject_refinement.is_empty()
            {
                refine_subject_probability(space, subject_refinement, &mut coverage);
            }
            let grow = if component.kind == MaskKind::Background {
                -*grow
            } else {
                *grow
            };
            shape_generated_coverage(&mut coverage, width, height, grow, *feather, mask);
            if component.kind == MaskKind::Background {
                coverage
                    .par_iter_mut()
                    .for_each(|value| *value = 1.0 - *value);
            }
            coverage
        }
        MaskGeometry::Object {
            mask: Some(mask),
            grow,
            feather,
            ..
        }
        | MaskGeometry::Person {
            mask: Some(mask),
            grow,
            feather,
            ..
        } => {
            let mut coverage = rasterize_mask_image(width, height, mask);
            shape_generated_coverage(&mut coverage, width, height, *grow, *feather, mask);
            coverage
        }
        MaskGeometry::Object {
            mask: None,
            brush_size,
            strokes,
            ..
        } => {
            let dabs = object_prompt_dabs(strokes, *brush_size);
            rasterize_brush(space, &dabs)
        }
        MaskGeometry::LuminanceRange {
            source: Some(source),
            low,
            high,
            grow,
            feather,
            high_feather,
        } => {
            let mut coverage = rasterize_luminance_range(
                width,
                height,
                source,
                *low,
                *high,
                [*feather, high_feather.unwrap_or(*feather)],
            );
            grow_soft_coverage(&mut coverage, width, height, *grow);
            coverage
        }
        MaskGeometry::ColorRange {
            source: Some(source),
            sample,
            tolerance,
            grow,
            sampled: true,
        } => {
            let mut coverage = rasterize_color_range(width, height, source, *sample, *tolerance);
            grow_soft_coverage(&mut coverage, width, height, *grow);
            coverage
        }
        MaskGeometry::DepthRange {
            depth: Some(depth),
            source,
            range,
        } => {
            let mut coverage =
                rasterize_depth_selection_map(width, height, depth, |depth| range.weight(depth));
            if let Some((source, guide)) = source
                .as_ref()
                .and_then(|source| Some((source, rgb_samples(width, height, source)?)))
            {
                refine_depth_coverage(
                    &mut coverage,
                    &guide,
                    width as usize,
                    raster_edge(width, source),
                    depth.width().min(depth.height()),
                );
            }
            coverage
        }
        _ => vec![0.0; width as usize * height as usize],
    }
}

/// `map` of the selection depth of every raster pixel, 0 (nearest) to 1.
fn rasterize_depth_selection_map(
    width: u32,
    height: u32,
    depth: &crate::pipeline::DepthSelectionMap,
    map: impl Fn(f32) -> f32 + Sync,
) -> Vec<f32> {
    let values = depth.values();
    let inv_max = 1.0 / f32::from(crate::pipeline::DepthSelectionMap::FARTHEST);
    Bilinear::new(
        [width, height],
        [depth.width(), depth.height()],
        depth.sampling_rect,
        |index| [f32::from(values[index]) * inv_max],
    )
    .map_or_else(
        || vec![map(0.0); width as usize * height as usize],
        |image| image.map(|[depth]| map(depth)),
    )
}

pub(super) fn rasterize_mask_image(width: u32, height: u32, mask: &MaskImage) -> Vec<f32> {
    Bilinear::new(
        [width, height],
        [mask.width, mask.height],
        mask.sampling_rect,
        |index| [UNIT_LEVELS[usize::from(mask.pixels[index])]],
    )
    .map_or_else(
        || vec![0.0; width as usize * height as usize],
        |image| image.map(|[level]| level),
    )
}

pub(super) fn component_shape_margin_pixels(component: &MaskComponent, image_edge: f32) -> f32 {
    match &component.geometry {
        MaskGeometry::Ai { grow, feather, .. }
        | MaskGeometry::Object { grow, feather, .. }
        | MaskGeometry::Person { grow, feather, .. } => {
            soft_shape_margin_pixels(image_edge, *grow, *feather)
        }
        MaskGeometry::LuminanceRange { grow, .. } | MaskGeometry::ColorRange { grow, .. } => {
            soft_shape_margin_pixels(image_edge, *grow, 0.0) + range_filter_reach() * image_edge
        }
        MaskGeometry::DepthRange {
            depth: Some(depth),
            source: Some(_),
            ..
        } => depth_filter_reach(depth.width().min(depth.height())) * image_edge,
        MaskGeometry::Path { grow, feather, .. } => {
            mask_grow_radius(image_edge, grow.abs())
                + mask_feather_radius(image_edge, *feather)
                + 2.0
        }
        _ => 2.0,
    }
}

/// 1024-step piecewise-linear LUT for sRGB EOTF on `[0, 1]` (max error < 4e-7),
/// avoiding 3M+ `powf(2.4)` calls per 1024px luminance/color range mask.
const SRGB_LUT_STEPS: usize = 1024;

fn srgb_decode_lut() -> &'static [f32; SRGB_LUT_STEPS + 2] {
    static LUT: std::sync::OnceLock<[f32; SRGB_LUT_STEPS + 2]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let x = (i as f32 / SRGB_LUT_STEPS as f32).min(1.0);
            srgb_decode_signed(x)
        })
    })
}

#[inline]
fn srgb_decode_unit_fast(lut: &[f32; SRGB_LUT_STEPS + 2], value: f32) -> f32 {
    let clamped = value.clamp(0.0, 1.0);
    let pos = clamped * SRGB_LUT_STEPS as f32;
    let idx = pos as usize;
    let frac = pos - idx as f32;
    lut[idx] + (lut[idx + 1] - lut[idx]) * frac
}

/// Fast cube root for non-negative `f32` via IEEE-754 bit seed + 2 Halley
/// iterations (max relative error 1.96e-7; exact to f32 precision).
#[inline]
fn fast_cbrt_nonneg(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut y = f32::from_bits(x.to_bits() / 3 + 0x2a51_7d47);
    let y3 = y * y * y;
    y *= (y3 + 2.0 * x) / (2.0 * y3 + x);
    let y3 = y * y * y;
    y * (y3 + 2.0 * x) / (2.0 * y3 + x)
}

#[inline]
fn fast_luminance_to_lightness(luminance: f32) -> f32 {
    let luminance = luminance.clamp(0.0, 1.0);
    if luminance > CIE_EPSILON {
        1.16 * fast_cbrt_nonneg(luminance) - 0.16
    } else {
        CIE_KAPPA * luminance / 100.0
    }
}

#[inline]
fn fast_srgb_to_oklab(lut: &[f32; SRGB_LUT_STEPS + 2], srgb: [f32; 3]) -> [f32; 3] {
    let r = srgb_decode_unit_fast(lut, srgb[0]);
    let g = srgb_decode_unit_fast(lut, srgb[1]);
    let b = srgb_decode_unit_fast(lut, srgb[2]);
    let l = fast_cbrt_nonneg(0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_99 * b);
    let m = fast_cbrt_nonneg(0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b);
    let s = fast_cbrt_nonneg(0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b);
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_05 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_04 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

pub(super) fn rasterize_luminance_range(
    width: u32,
    height: u32,
    source: &MaskRgbImage,
    low: f32,
    high: f32,
    feathers: [f32; 2],
) -> Vec<f32> {
    let lut = srgb_decode_lut();
    let lightness = sample_rgb(width, height, source, |rgb| {
        let r = srgb_decode_unit_fast(lut, rgb[0]);
        let g = srgb_decode_unit_fast(lut, rgb[1]);
        let b = srgb_decode_unit_fast(lut, rgb[2]);
        fast_luminance_to_lightness(0.2126 * r + 0.7152 * g + 0.0722 * b)
    });
    let edge = raster_edge(width, source);
    let mut smoothed = lightness.clone();
    smooth_lightness(&mut smoothed, width as usize, height as usize, edge);
    let low_l = luminance_to_lightness(low.min(high));
    let high_l = luminance_to_lightness(high).max(low_l);
    let [below, above] =
        feathers.map(|feather| feather.clamp(0.0, LUMINANCE_FEATHER_MAX) * LUMINANCE_FEATHER_WIDTH);
    let mut coverage: Vec<f32> = smoothed
        .par_iter()
        .map(|&l| {
            let l = l.clamp(0.0, 1.0);
            let enter = smoothstep(low_l - below, low_l, l);
            let leave = 1.0 - smoothstep(high_l, high_l + above, l);
            enter * leave
        })
        .collect();
    refine_coverage(&mut coverage, &lightness, width as usize, edge);
    coverage
}

/// Lightness ramp width of a luminance feather of 1.
pub const LUMINANCE_FEATHER_WIDTH: f32 = 0.35;
/// Largest luminance feather: a ramp across the whole 0–1 lightness range.
pub const LUMINANCE_FEATHER_MAX: f32 = 1.0 / LUMINANCE_FEATHER_WIDTH;

/// CIE luminance below which lightness is linear: (6/29)³.
const CIE_EPSILON: f32 = 216.0 / 24_389.0;
/// Slope of the linear part of the CIE lightness: L* = `CIE_KAPPA` · Y.
const CIE_KAPPA: f32 = 24_389.0 / 27.0;
/// Lightness (0–1) at `CIE_EPSILON`, where the linear and cube-root parts meet:
/// `CIE_KAPPA * CIE_EPSILON / 100`, that is L* = 8.
const CIE_LINEAR_LIGHTNESS_LIMIT: f32 = 0.08;

/// CIE lightness L*/100 (0–1) of linear luminance `luminance` (0–1). Range
/// masks place and soften their bounds on this perceptual scale, where
/// shadows get as much room as highlights.
pub fn luminance_to_lightness(luminance: f32) -> f32 {
    let luminance = luminance.clamp(0.0, 1.0);
    if luminance > CIE_EPSILON {
        1.16 * luminance.cbrt() - 0.16
    } else {
        CIE_KAPPA * luminance / 100.0
    }
}

/// Inverse of [`luminance_to_lightness`].
pub fn lightness_to_luminance(lightness: f32) -> f32 {
    let lightness = lightness.clamp(0.0, 1.0);
    if lightness > CIE_LINEAR_LIGHTNESS_LIMIT {
        ((lightness + 0.16) / 1.16).powi(3)
    } else {
        lightness * 100.0 / CIE_KAPPA
    }
}

/// Selection weight (0–1) of linear `luminance` in a luminance-range mask:
/// full between the linear-luminance bounds `low` and `high`, with a smooth
/// ramp of `feather × LUMINANCE_FEATHER_WIDTH` in lightness
/// ([`luminance_to_lightness`]) below `low` (`feathers[0]`) and above `high`
/// (`feathers[1]`). The UI draws its range curve with this function.
pub fn luminance_range_weight(luminance: f32, low: f32, high: f32, feathers: [f32; 2]) -> f32 {
    let low = luminance_to_lightness(low.min(high));
    let high = luminance_to_lightness(high).max(low);
    let lightness = luminance_to_lightness(luminance);
    let [below, above] =
        feathers.map(|feather| feather.clamp(0.0, LUMINANCE_FEATHER_MAX) * LUMINANCE_FEATHER_WIDTH);
    let enter = smoothstep(low - below, low, lightness);
    let leave = 1.0 - smoothstep(high, high + above, lightness);
    enter * leave
}

pub(super) fn rasterize_color_range(
    width: u32,
    height: u32,
    source: &MaskRgbImage,
    sample: [f32; 3],
    tolerance: f32,
) -> Vec<f32> {
    let target = RangeColor::from_oklab(srgb_to_oklab(sample));
    let reach = tolerance.clamp(0.005, 1.0) / COLOR_RANGE_UNIT_TOLERANCE;
    let [full, none] = [1.0 - COLOR_RANGE_SOFTNESS, 1.0 + COLOR_RANGE_SOFTNESS].map(|f| f * reach);
    let none_sq = none * none;
    let target_hue_conf = smoothstep(0.02, 0.08, target.saturation);
    let inv_target_sat = 1.0 / (target.saturation + COLOR_RANGE_SATURATION_OFFSET);
    let inv_l_unit = 1.0 / COLOR_RANGE_LIGHTNESS_UNIT;
    let inv_s_unit = 1.0 / COLOR_RANGE_SATURATION_UNIT;
    let inv_h_unit = 1.0 / COLOR_RANGE_HUE_UNIT;
    let edge = raster_edge(width, source);
    let lut = srgb_decode_lut();
    let mut lab = sample_rgb(width, height, source, |rgb| fast_srgb_to_oklab(lut, rgb));
    let lightness: Vec<f32> = lab.par_iter().map(|color| color[0]).collect();
    smooth_for_classification(&mut lab, width as usize, height as usize, edge);
    let mut coverage: Vec<f32> = lab
        .par_iter()
        .map(|&[l, a, b]| {
            let dl = (l - target.lightness) * inv_l_unit;
            let dl2 = dl * dl;
            if dl2 >= none_sq {
                return 0.0;
            }
            let chroma = (a * a + b * b).sqrt();
            let saturation = chroma / l.max(COLOR_RANGE_LIGHTNESS_FLOOR);
            let ds =
                ((saturation + COLOR_RANGE_SATURATION_OFFSET) * inv_target_sat).ln() * inv_s_unit;
            let ls2 = dl2 + ds * ds;
            if ls2 >= none_sq {
                return 0.0;
            }
            let hue_conf = target_hue_conf * smoothstep(0.0, 0.06, saturation);
            let dh = if hue_conf > 0.0 && chroma > 1e-6 {
                let inv_c = 1.0 / chroma;
                let hx = a * inv_c;
                let hy = b * inv_c;
                let angle = (target.hue[0] * hy - target.hue[1] * hx)
                    .atan2(target.hue[0] * hx + target.hue[1] * hy)
                    .abs();
                angle * inv_h_unit * hue_conf
            } else {
                0.0
            };
            let dist_sq = ls2 + dh * dh;
            if dist_sq >= none_sq {
                return 0.0;
            }
            1.0 - smoothstep(full, none, dist_sq.sqrt())
        })
        .collect();
    drop(lab);
    refine_coverage(&mut coverage, &lightness, width as usize, edge);
    coverage
}

/// OKLab of display-encoded sRGB.
fn srgb_to_oklab(srgb: [f32; 3]) -> [f32; 3] {
    linear_srgb_to_oklab(srgb.map(srgb_decode_signed))
}

/// Raster pixels per shorter image edge, for a raster `width` pixels wide
/// over the source's sampling rectangle. The source has the image's aspect.
fn raster_edge(width: u32, source: &MaskRgbImage) -> f32 {
    let span = (source.sampling_rect[2] - source.sampling_rect[0]) * source.width as f32;
    width as f32 / span.max(f32::EPSILON) * source.width.min(source.height) as f32
}

/// Tolerance of a new colour-range mask: a sampled colour across light and
/// shade, without neighbouring hues or nearby neutrals.
pub const DEFAULT_COLOR_TOLERANCE: f32 = 0.35;
/// Colour-range tolerance whose selection is half strength at distance 1.
/// The full tolerance of 1 reaches about 2.2, where most of a photo's
/// related colours are selected.
const COLOR_RANGE_UNIT_TOLERANCE: f32 = 0.45;
/// Half-width of the colour-range fade, relative to the tolerance's reach:
/// colours are fully selected below `1 − this` of the reach and not at all
/// beyond `1 + this`.
const COLOR_RANGE_SOFTNESS: f32 = 0.4;
/// Hue difference (radians, 26°) that counts as distance 1.
const COLOR_RANGE_HUE_UNIT: f32 = 0.454;
/// Saturation log-ratio that counts as distance 1: a factor of 2.2.
const COLOR_RANGE_SATURATION_UNIT: f32 = 0.788;
/// OKLab lightness difference that counts as distance 1.
const COLOR_RANGE_LIGHTNESS_UNIT: f32 = 0.35;
/// Saturation is chroma over at least this lightness, so the chroma noise of
/// near-black pixels does not read as a saturated colour.
const COLOR_RANGE_LIGHTNESS_FLOOR: f32 = 0.15;
/// Added to both saturations before their ratio, so neutrals compare as
/// similar rather than by the ratio of their noise.
const COLOR_RANGE_SATURATION_OFFSET: f32 = 0.04;

/// A colour as the colour-range mask compares it: OKLab lightness, plus
/// saturation (chroma relative to lightness) and hue. Darkening a colour
/// scales OKLab lightness and chroma by the same factor, so saturation and
/// hue identify a colour across light and shade, and black, with no
/// saturation, is far from every saturated colour.
struct RangeColor {
    lightness: f32,
    saturation: f32,
    /// Unit hue direction in the OKLab a–b plane; zero for exact neutrals.
    hue: [f32; 2],
}

impl RangeColor {
    fn from_oklab([lightness, a, b]: [f32; 3]) -> Self {
        let chroma = a.hypot(b);
        let hue = if chroma > 1e-6 {
            [a / chroma, b / chroma]
        } else {
            [0.0; 2]
        };
        Self {
            lightness,
            saturation: chroma / lightness.max(COLOR_RANGE_LIGHTNESS_FLOOR),
            hue,
        }
    }
}

/// `source`'s display-encoded sRGB sampled over a raster that spans its sampling rectangle;
/// `None` when either is empty.
fn rgb_samples(
    width: u32,
    height: u32,
    source: &MaskRgbImage,
) -> Option<Bilinear<3, impl Fn(usize) -> [f32; 3] + Sync + '_>> {
    Bilinear::new(
        [width, height],
        [source.width, source.height],
        source.sampling_rect,
        |index| {
            let texel = &source.rgba[index * 4..][..3];
            std::array::from_fn(|channel| UNIT_LEVELS[usize::from(texel[channel])])
        },
    )
}

/// `map` of the display-encoded sRGB of every raster pixel ([`rgb_samples`]).
fn sample_rgb<T: Copy + Default + Send>(
    width: u32,
    height: u32,
    source: &MaskRgbImage,
    map: impl Fn([f32; 3]) -> T + Sync,
) -> Vec<T> {
    rgb_samples(width, height, source).map_or_else(
        || vec![T::default(); width as usize * height as usize],
        |image| image.map(map),
    )
}

/// The image a raster covers: a whole photo, or the region of it that the
/// mask geometry was cropped to ([`RegionCrop`]).
#[derive(Clone, Copy)]
pub(super) struct RasterImage {
    pub(super) size: [u32; 2],
    /// The whole photo's size.
    pub(super) full: [u32; 2],
    crop: Option<RegionCrop>,
}

impl RasterImage {
    pub(super) const fn whole(width: u32, height: u32) -> Self {
        Self {
            size: [width, height],
            full: [width, height],
            crop: None,
        }
    }

    /// The native region `[x, y, width, height]` of an image of `full` pixels.
    pub(super) fn region(region: [u32; 4], full: [u32; 2]) -> Self {
        Self {
            size: [region[2].max(1), region[3].max(1)],
            full,
            crop: (region != [0, 0, full[0], full[1]]).then(|| RegionCrop::new(region, full)),
        }
    }

    /// The crop that made a region of the photo; `None` for the whole photo.
    pub(super) fn crop(self) -> Option<RegionCrop> {
        self.crop
    }

    /// How much the crop enlarged sizes measured against the shorter edge
    /// ([`RegionCrop::image_scale`]); 1 for a whole photo. A limit on such a
    /// size grows by it too.
    pub(super) fn crop_scale(self) -> f32 {
        self.crop.map_or(1.0, RegionCrop::image_scale)
    }
}

#[derive(Clone, Copy)]
pub(super) struct MaskRasterSpace<'a> {
    pub(super) raster: [u32; 2],
    pub(super) image: RasterImage,
    corrected_uv: Option<&'a [[f32; 2]]>,
}

impl MaskRasterSpace<'_> {
    pub(super) const fn new(width: u32, height: u32, image: RasterImage) -> Self {
        Self {
            raster: [width, height],
            image,
            corrected_uv: None,
        }
    }

    pub(super) fn shape_uv(self, x: usize, y: usize) -> [f32; 2] {
        self.corrected_uv.map_or_else(
            || {
                [
                    (x as f32 + 0.5) / self.raster[0] as f32,
                    (y as f32 + 0.5) / self.raster[1] as f32,
                ]
            },
            |uv| uv[y * self.raster[0] as usize + x],
        )
    }

    /// The raster columns and rows whose pixel centres can have a
    /// [`Self::shape_uv`] inside `u` by `v` (closed UV intervals), with two
    /// pixels to spare for rounding; every other pixel's UV lies outside.
    /// `None` when corrected UVs place each pixel on its own, or for a
    /// non-finite interval.
    pub(super) fn pixels_within_uv(
        self,
        u: [f32; 2],
        v: [f32; 2],
    ) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
        if self.corrected_uv.is_some() || !u.iter().chain(&v).all(|value| value.is_finite()) {
            return None;
        }
        // `shape_uv` puts pixel `i` at `(i + 0.5) / extent`.
        let axis = |interval: [f32; 2], extent: u32| {
            let extent_f = extent as f64;
            let first = (f64::from(interval[0]) * extent_f - 0.5).floor() - 2.0;
            let last = (f64::from(interval[1]) * extent_f - 0.5).ceil() + 2.0;
            let start = first.clamp(0.0, extent_f) as usize;
            let end = (last + 1.0).clamp(0.0, extent_f) as usize;
            start..end.max(start)
        };
        Some((axis(u, self.raster[0]), axis(v, self.raster[1])))
    }

    fn isotropic_extent(self) -> Option<[u32; 2]> {
        let [width, height] = self.raster;
        let [image_width, image_height] = self.image.size;
        if width == 0 || height == 0 || image_width == 0 || image_height == 0 {
            return None;
        }
        // Fit the image aspect into the requested bounds, rounding once.
        let extent = if width as u64 * image_height as u64 <= height as u64 * image_width as u64 {
            let fitted_height =
                (width as u64 * image_height as u64 + image_width as u64 / 2) / image_width as u64;
            [width, fitted_height.clamp(1, height as u64) as u32]
        } else {
            let fitted_width = (height as u64 * image_width as u64 + image_height as u64 / 2)
                / image_height as u64;
            [fitted_width.clamp(1, width as u64) as u32, height]
        };
        (extent != self.raster).then_some(extent)
    }
}
