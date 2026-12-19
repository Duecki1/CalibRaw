//! Rasterizing mask components into coverage at a target resolution.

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
    image_width: u32,
    image_height: u32,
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
        let space = MaskRasterSpace::new(width, height, image_width, image_height);
        if let Some([internal_width, internal_height]) = space.isotropic_extent() {
            let coverage = rasterize_component_internal(
                component,
                internal_width,
                internal_height,
                image_width,
                image_height,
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
        image_width,
        image_height,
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
    image_width: u32,
    image_height: u32,
    subject_refinement: &SubjectRefinement,
    corrected_uv: Option<&[[f32; 2]]>,
) -> Vec<f32> {
    let mut space = MaskRasterSpace::new(width, height, image_width, image_height);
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
            let mut coverage = rasterize_depth_selection_map(width, height, depth);
            coverage
                .par_iter_mut()
                .for_each(|value| *value = range.weight(*value));
            if let Some(source) = source {
                let guide_rgb = sample_rgb(width, height, source, |rgb| rgb);
                let edge = raster_edge(width, source);
                refine_depth_coverage(
                    &mut coverage,
                    &guide_rgb,
                    width as usize,
                    height as usize,
                    edge,
                    depth.width().min(depth.height()),
                );
            }
            coverage
        }
        _ => vec![0.0; width as usize * height as usize],
    }
}

pub(super) fn rasterize_depth_selection_map(
    width: u32,
    height: u32,
    map: &crate::pipeline::DepthSelectionMap,
) -> Vec<f32> {
    if width == 0 || height == 0 || map.width() == 0 || map.height() == 0 {
        return vec![0.0; width as usize * height as usize];
    }
    let map_width = map.width();
    let map_height = map.height();
    let values = map.values();
    let inv_max = 1.0 / f32::from(crate::pipeline::DepthSelectionMap::FARTHEST);
    let row_stride = width as usize;
    let mut out = vec![0.0; row_stride * height as usize];
    out.par_chunks_mut(row_stride)
        .enumerate()
        .for_each(|(y, row)| {
            let sample_v = map.sampling_rect[1]
                + (y as f32 + 0.5) / height as f32 * (map.sampling_rect[3] - map.sampling_rect[1]);
            let source_y = (sample_v * map_height as f32 - 0.5)
                .clamp(0.0, map_height.saturating_sub(1) as f32);
            let y0 = source_y.floor() as usize;
            let y1 = (y0 + 1).min(map_height as usize - 1);
            let fy = source_y - y0 as f32;
            for (x, value) in row.iter_mut().enumerate() {
                let sample_u = map.sampling_rect[0]
                    + (x as f32 + 0.5) / width as f32
                        * (map.sampling_rect[2] - map.sampling_rect[0]);
                let source_x = (sample_u * map_width as f32 - 0.5)
                    .clamp(0.0, map_width.saturating_sub(1) as f32);
                let x0 = source_x.floor() as usize;
                let x1 = (x0 + 1).min(map_width as usize - 1);
                let fx = source_x - x0 as f32;
                let top_left = f32::from(values[y0 * map_width as usize + x0]) * inv_max;
                let top_right = f32::from(values[y0 * map_width as usize + x1]) * inv_max;
                let bottom_left = f32::from(values[y1 * map_width as usize + x0]) * inv_max;
                let bottom_right = f32::from(values[y1 * map_width as usize + x1]) * inv_max;
                let top = top_left + (top_right - top_left) * fx;
                let bottom = bottom_left + (bottom_right - bottom_left) * fx;
                *value = top + (bottom - top) * fy;
            }
        });
    out
}

pub(super) fn rasterize_mask_image(width: u32, height: u32, mask: &MaskImage) -> Vec<f32> {
    if width == 0 || height == 0 || mask.width == 0 || mask.height == 0 {
        return vec![0.0; width as usize * height as usize];
    }
    let row_stride = width as usize;
    let mut out = vec![0.0; row_stride * height as usize];
    out.par_chunks_mut(row_stride)
        .enumerate()
        .for_each(|(y, row)| {
            let sample_v = mask.sampling_rect[1]
                + (y as f32 + 0.5) / height as f32
                    * (mask.sampling_rect[3] - mask.sampling_rect[1]);
            let source_y = (sample_v * mask.height as f32 - 0.5)
                .clamp(0.0, mask.height.saturating_sub(1) as f32);
            let y0 = source_y.floor() as usize;
            let y1 = (y0 + 1).min(mask.height as usize - 1);
            let fy = source_y - y0 as f32;
            for (x, value) in row.iter_mut().enumerate() {
                let sample_u = mask.sampling_rect[0]
                    + (x as f32 + 0.5) / width as f32
                        * (mask.sampling_rect[2] - mask.sampling_rect[0]);
                let source_x = (sample_u * mask.width as f32 - 0.5)
                    .clamp(0.0, mask.width.saturating_sub(1) as f32);
                let x0 = source_x.floor() as usize;
                let x1 = (x0 + 1).min(mask.width as usize - 1);
                let fx = source_x - x0 as f32;
                let top_left = mask.pixels[y0 * mask.width as usize + x0] as f32 / 255.0;
                let top_right = mask.pixels[y0 * mask.width as usize + x1] as f32 / 255.0;
                let bottom_left = mask.pixels[y1 * mask.width as usize + x0] as f32 / 255.0;
                let bottom_right = mask.pixels[y1 * mask.width as usize + x1] as f32 / 255.0;
                let top = top_left + (top_right - top_left) * fx;
                let bottom = bottom_left + (bottom_right - bottom_left) * fx;
                *value = top + (bottom - top) * fy;
            }
        });
    out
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

pub(super) fn rasterize_luminance_range(
    width: u32,
    height: u32,
    source: &MaskRgbImage,
    low: f32,
    high: f32,
    feathers: [f32; 2],
) -> Vec<f32> {
    let lightness = sample_rgb(width, height, source, |rgb| {
        let linear = rgb.map(srgb_decode_signed);
        luminance_to_lightness(0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2])
    });
    let edge = raster_edge(width, source);
    let mut smoothed = lightness.clone();
    smooth_lightness(&mut smoothed, width as usize, height as usize, edge);
    let mut coverage: Vec<f32> = smoothed
        .par_iter()
        .map(|&lightness| {
            luminance_range_weight(lightness_to_luminance(lightness), low, high, feathers)
        })
        .collect();
    refine_coverage(
        &mut coverage,
        &lightness,
        width as usize,
        height as usize,
        edge,
    );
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
    let edge = raster_edge(width, source);
    let mut lab = sample_rgb(width, height, source, srgb_to_oklab);
    let lightness: Vec<f32> = lab.iter().map(|color| color[0]).collect();
    smooth_for_classification(&mut lab, width as usize, height as usize, edge);
    let mut coverage: Vec<f32> = lab
        .par_iter()
        .map(|&color| {
            let distance = target.distance(&RangeColor::from_oklab(color));
            1.0 - smoothstep(full, none, distance)
        })
        .collect();
    drop(lab);
    refine_coverage(
        &mut coverage,
        &lightness,
        width as usize,
        height as usize,
        edge,
    );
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

    /// Distance of `other` from this sampled colour; distance 1 is half
    /// selected at [`COLOR_RANGE_UNIT_TOLERANCE`]. Hue counts only where both
    /// colours have one: a nearly neutral colour is told apart by its
    /// saturation instead.
    fn distance(&self, other: &Self) -> f32 {
        let hue_angle = (self.hue[0] * other.hue[1] - self.hue[1] * other.hue[0])
            .atan2(self.hue[0] * other.hue[0] + self.hue[1] * other.hue[1])
            .abs();
        let hue_confidence =
            smoothstep(0.02, 0.08, self.saturation) * smoothstep(0.0, 0.06, other.saturation);
        let hue = hue_angle / COLOR_RANGE_HUE_UNIT * hue_confidence;
        let saturation = ((other.saturation + COLOR_RANGE_SATURATION_OFFSET)
            / (self.saturation + COLOR_RANGE_SATURATION_OFFSET))
            .ln()
            / COLOR_RANGE_SATURATION_UNIT;
        let lightness = (other.lightness - self.lightness) / COLOR_RANGE_LIGHTNESS_UNIT;
        (hue * hue + saturation * saturation + lightness * lightness).sqrt()
    }
}

/// Maps the bilinearly sampled display-encoded sRGB of every raster pixel
/// through `map`; the raster spans the source's sampling rectangle.
fn sample_rgb<T: Copy + Default + Send>(
    width: u32,
    height: u32,
    source: &MaskRgbImage,
    map: impl Fn([f32; 3]) -> T + Sync,
) -> Vec<T> {
    if width == 0 || height == 0 || source.width == 0 || source.height == 0 {
        return vec![T::default(); width as usize * height as usize];
    }
    let row_stride = width as usize;
    let mut out = vec![T::default(); row_stride * height as usize];
    out.par_chunks_mut(row_stride)
        .enumerate()
        .for_each(|(y, row)| {
            let sample_v = source.sampling_rect[1]
                + (y as f32 + 0.5) / height.max(1) as f32
                    * (source.sampling_rect[3] - source.sampling_rect[1]);
            let source_y = (sample_v * source.height as f32 - 0.5)
                .clamp(0.0, source.height.saturating_sub(1) as f32);
            let y0 = source_y.floor() as usize;
            let y1 = (y0 + 1).min(source.height as usize - 1);
            let fy = source_y - y0 as f32;
            for (x, value) in row.iter_mut().enumerate() {
                let sample_u = source.sampling_rect[0]
                    + (x as f32 + 0.5) / width.max(1) as f32
                        * (source.sampling_rect[2] - source.sampling_rect[0]);
                let source_x = (sample_u * source.width as f32 - 0.5)
                    .clamp(0.0, source.width.saturating_sub(1) as f32);
                let x0 = source_x.floor() as usize;
                let x1 = (x0 + 1).min(source.width as usize - 1);
                let fx = source_x - x0 as f32;
                let top_left_index = (y0 * source.width as usize + x0) * 4;
                let top_right_index = (y0 * source.width as usize + x1) * 4;
                let bottom_left_index = (y1 * source.width as usize + x0) * 4;
                let bottom_right_index = (y1 * source.width as usize + x1) * 4;
                let rgb = std::array::from_fn(|channel| {
                    let top_left = source.rgba[top_left_index + channel] as f32 / 255.0;
                    let top_right = source.rgba[top_right_index + channel] as f32 / 255.0;
                    let bottom_left = source.rgba[bottom_left_index + channel] as f32 / 255.0;
                    let bottom_right = source.rgba[bottom_right_index + channel] as f32 / 255.0;
                    let top = top_left + (top_right - top_left) * fx;
                    let bottom = bottom_left + (bottom_right - bottom_left) * fx;
                    top + (bottom - top) * fy
                });
                *value = map(rgb);
            }
        });
    out
}

#[derive(Clone, Copy)]
pub(super) struct MaskRasterSpace<'a> {
    pub(super) raster: [u32; 2],
    pub(super) image: [u32; 2],
    corrected_uv: Option<&'a [[f32; 2]]>,
}

impl MaskRasterSpace<'_> {
    pub(super) const fn new(width: u32, height: u32, image_width: u32, image_height: u32) -> Self {
        Self {
            raster: [width, height],
            image: [image_width, image_height],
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
        let [image_width, image_height] = self.image;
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
