//! Noise-robust cleanup for luminance- and colour-range masks. Both classify
//! each pixel of the mask source on its own, so sensor noise there would turn
//! into speckles and stair-stepped edges. Chroma is smoothed before colour
//! classification, and coverage is refined afterwards with a guided filter
//! that follows the image's own edges.
//!
//! Radii are fractions of the image's shorter edge, like mask grow and
//! feather, so the preview atlas, zoomed detail rasters and every device's
//! mask source filter the same image area. Edges replicate their outermost
//! pixel; region rasters carry enough margin ([`range_filter_reach`]) that
//! tile seams never see it.

use super::box_filter::box_mean;
use rayon::prelude::*;

/// Radius of the chroma smoothing before colour classification, applied
/// twice for a soft, roughly Gaussian kernel: 3 pixels of a 4096 × 2732
/// mask source.
const CHROMA_SMOOTHING_RADIUS: f32 = 0.0011;
/// Radius of the lighter lightness smoothing before classification. The
/// guided refinement restores sharp edges.
const LIGHTNESS_SMOOTHING_RADIUS: f32 = 0.00055;
/// Radius of the guided coverage refinement.
const GUIDED_RADIUS: f32 = 0.0018;
/// Guided-filter regularization, as a variance of OKLab lightness. Lightness
/// varying less than about its square root within the window is treated as
/// noise and the coverage there is averaged; stronger edges are kept.
const GUIDED_EPSILON: f32 = 0.005;

/// How far range-mask filtering reaches from a pixel, as a fraction of the
/// image's shorter edge: two passes of the chroma smoothing (the widest
/// classification smoothing) and the guided filter's two box passes.
pub(super) const fn range_filter_reach() -> f32 {
    2.0 * CHROMA_SMOOTHING_RADIUS + 2.0 * GUIDED_RADIUS
}

/// Raster-pixel radius of `radius` (a fraction of the image's shorter edge)
/// for a raster with `edge` pixels per shorter image edge. Zero means no
/// filtering: below one raster pixel, raster sampling already averages the
/// source.
fn raster_radius(radius: f32, edge: f32) -> usize {
    (radius * edge).round().max(0.0) as usize
}

/// Smooths OKLab `lab` in place for classification: chroma strongly,
/// lightness lightly.
pub(super) fn smooth_for_classification(
    lab: &mut [[f32; 3]],
    width: usize,
    height: usize,
    edge: f32,
) {
    for (channel, radius, passes) in [
        (0, LIGHTNESS_SMOOTHING_RADIUS, 1),
        (1, CHROMA_SMOOTHING_RADIUS, 2),
        (2, CHROMA_SMOOTHING_RADIUS, 2),
    ] {
        let radius = raster_radius(radius, edge);
        if radius == 0 {
            continue;
        }
        let mut values: Vec<f32> = lab.iter().map(|color| color[channel]).collect();
        for _ in 0..passes {
            values = box_mean(&values, width, height, radius);
        }
        for (color, value) in lab.iter_mut().zip(values) {
            color[channel] = value;
        }
    }
}

/// Smooths lightness in place for classification, like
/// [`smooth_for_classification`] does.
pub(super) fn smooth_lightness(lightness: &mut Vec<f32>, width: usize, height: usize, edge: f32) {
    let radius = raster_radius(LIGHTNESS_SMOOTHING_RADIUS, edge);
    if radius > 0 {
        *lightness = box_mean(lightness, width, height, radius);
    }
}

/// Refines `coverage` (0–1) with a guided filter on `guide` (lightness) for a
/// raster with `edge` pixels per shorter image edge (He, Sun and Tang, 2010):
/// within
/// each window, coverage becomes the best linear function of lightness, so
/// mask edges snap to lightness edges while isolated noise averages away.
pub(super) fn refine_coverage(
    coverage: &mut [f32],
    guide: &[f32],
    width: usize,
    height: usize,
    edge: f32,
) {
    let radius = raster_radius(GUIDED_RADIUS, edge);
    if radius == 0 {
        return;
    }
    let mean_guide = box_mean(guide, width, height, radius);
    let mean_coverage = box_mean(coverage, width, height, radius);
    let guide_squared: Vec<f32> = guide.par_iter().map(|value| value * value).collect();
    let mean_guide_squared = box_mean(&guide_squared, width, height, radius);
    drop(guide_squared);
    let product: Vec<f32> = guide
        .par_iter()
        .zip(coverage.par_iter())
        .map(|(guide, coverage)| guide * coverage)
        .collect();
    let mean_product = box_mean(&product, width, height, radius);
    drop(product);
    let (slope, offset): (Vec<f32>, Vec<f32>) = (0..coverage.len())
        .into_par_iter()
        .map(|index| {
            let variance = (mean_guide_squared[index] - mean_guide[index].powi(2)).max(0.0);
            let covariance = mean_product[index] - mean_guide[index] * mean_coverage[index];
            let slope = covariance / (variance + GUIDED_EPSILON);
            (slope, mean_coverage[index] - slope * mean_guide[index])
        })
        .unzip();
    let mean_slope = box_mean(&slope, width, height, radius);
    let mean_offset = box_mean(&offset, width, height, radius);
    coverage
        .par_iter_mut()
        .zip(guide.par_iter())
        .enumerate()
        .for_each(|(index, (coverage, guide))| {
            *coverage = (mean_slope[index] * guide + mean_offset[index]).clamp(0.0, 1.0);
        });
}

/// Relative contrast floor for Depth Range RGB guided filtering: guide
/// differences smaller than about this fraction of the window's mean colour
/// count as surface texture rather than a silhouette edge, matching the
/// scene bake's contrast-scaled regularization (`bake_coverage.wgsl`).
const DEPTH_GUIDED_REL_EPSILON: f32 = 0.05;
/// Absolute variance floor in deep shadows where `level` approaches zero.
const DEPTH_GUIDED_FLOOR_EPSILON: f32 = 5e-5;

/// Radius of the RGB guided filter for Depth Range masks, as a fraction of the
/// image's shorter edge: 1.5 depth texels so the window spans the depth
/// model's silhouette transition, clamped so both Low (504 px) and High
/// (1008 px) depth maps stay local and keep export tile margins modest.
pub(super) fn depth_guided_radius_fraction(depth_short_edge: u32) -> f32 {
    (1.5 / depth_short_edge.max(1) as f32).clamp(0.0015, 0.005)
}

/// How far Depth Range guided filtering reaches from a pixel, as a fraction of
/// the image's shorter edge: two box passes of
/// [`depth_guided_radius_fraction`].
pub(super) fn depth_filter_reach(depth_short_edge: u32) -> f32 {
    2.0 * depth_guided_radius_fraction(depth_short_edge)
}

/// Refines Depth Range `coverage` (0–1) with a 3-channel RGB guided filter
/// (He, Sun & Tang, "Guided Image Filtering", 2010, §3.5) against `guide_rgb`
/// (display-encoded sRGB in `[0, 1]`): within each window, coverage becomes
/// the best linear function `a · I + b` of the photo's colour, so depth mask
/// edges snap smoothly onto photo silhouettes at raster resolution without
/// stair-steps while flat interiors and textured gradients stay untouched.
pub(super) fn refine_depth_coverage(
    coverage: &mut [f32],
    guide_rgb: &[[f32; 3]],
    width: usize,
    height: usize,
    edge: f32,
    depth_short_edge: u32,
) {
    let radius = raster_radius(depth_guided_radius_fraction(depth_short_edge), edge);
    if radius == 0 || coverage.len() != guide_rgb.len() || coverage.is_empty() {
        return;
    }
    let pixels = coverage.len();
    let r_ch: Vec<f32> = guide_rgb.iter().map(|rgb| rgb[0]).collect();
    let g_ch: Vec<f32> = guide_rgb.iter().map(|rgb| rgb[1]).collect();
    let b_ch: Vec<f32> = guide_rgb.iter().map(|rgb| rgb[2]).collect();

    let mean_p = box_mean(coverage, width, height, radius);
    let mean_r = box_mean(&r_ch, width, height, radius);
    let mean_g = box_mean(&g_ch, width, height, radius);
    let mean_b = box_mean(&b_ch, width, height, radius);

    let prod_mean = |a: &[f32], b: &[f32]| -> Vec<f32> {
        let product: Vec<f32> = a
            .par_iter()
            .zip(b.par_iter())
            .map(|(&x, &y)| x * y)
            .collect();
        box_mean(&product, width, height, radius)
    };

    let mean_rp = prod_mean(&r_ch, coverage);
    let mean_gp = prod_mean(&g_ch, coverage);
    let mean_bp = prod_mean(&b_ch, coverage);

    let mean_rr = prod_mean(&r_ch, &r_ch);
    let mean_rg = prod_mean(&r_ch, &g_ch);
    let mean_rb = prod_mean(&r_ch, &b_ch);
    let mean_gg = prod_mean(&g_ch, &g_ch);
    let mean_gb = prod_mean(&g_ch, &b_ch);
    let mean_bb = prod_mean(&b_ch, &b_ch);

    let mut a_r = vec![0.0f32; pixels];
    let mut a_g = vec![0.0f32; pixels];
    let mut a_b = vec![0.0f32; pixels];
    let mut b_coef = vec![0.0f32; pixels];

    a_r.par_iter_mut()
        .zip(a_g.par_iter_mut())
        .zip(a_b.par_iter_mut())
        .zip(b_coef.par_iter_mut())
        .enumerate()
        .for_each(|(i, (((ar, ag), ab), bc))| {
            let mr = mean_r[i];
            let mg = mean_g[i];
            let mb = mean_b[i];
            let mp = mean_p[i];

            let level = (mr + mg + mb) * (1.0 / 3.0);
            let eps = (DEPTH_GUIDED_REL_EPSILON * level).powi(2) + DEPTH_GUIDED_FLOOR_EPSILON;

            let srr = (mean_rr[i] - mr * mr).max(0.0) + eps;
            let srg = mean_rg[i] - mr * mg;
            let srb = mean_rb[i] - mr * mb;
            let sgg = (mean_gg[i] - mg * mg).max(0.0) + eps;
            let sgb = mean_gb[i] - mg * mb;
            let sbb = (mean_bb[i] - mb * mb).max(0.0) + eps;

            let crp = mean_rp[i] - mr * mp;
            let cgp = mean_gp[i] - mg * mp;
            let cbp = mean_bp[i] - mb * mp;

            let c00 = sgg * sbb - sgb * sgb;
            let c01 = srb * sgb - srg * sbb;
            let c02 = srg * sgb - srb * sgg;
            let c11 = srr * sbb - srb * srb;
            let c12 = srg * srb - srr * sgb;
            let c22 = srr * sgg - srg * srg;
            let det = (srr * c00 + srg * c01 + srb * c02).max(1e-12);

            let r_val = (c00 * crp + c01 * cgp + c02 * cbp) / det;
            let g_val = (c01 * crp + c11 * cgp + c12 * cbp) / det;
            let b_val = (c02 * crp + c12 * cgp + c22 * cbp) / det;
            *ar = r_val;
            *ag = g_val;
            *ab = b_val;
            *bc = mp - r_val * mr - g_val * mg - b_val * mb;
        });

    drop((mean_p, mean_r, mean_g, mean_b, mean_rp, mean_gp, mean_bp));
    drop((mean_rr, mean_rg, mean_rb, mean_gg, mean_gb, mean_bb));

    let mean_ar = box_mean(&a_r, width, height, radius);
    drop(a_r);
    let mean_ag = box_mean(&a_g, width, height, radius);
    drop(a_g);
    let mean_ab = box_mean(&a_b, width, height, radius);
    drop(a_b);
    let mean_b_coef = box_mean(&b_coef, width, height, radius);
    drop(b_coef);

    coverage.par_iter_mut().enumerate().for_each(|(i, value)| {
        *value =
            (mean_ar[i] * r_ch[i] + mean_ag[i] * g_ch[i] + mean_ab[i] * b_ch[i] + mean_b_coef[i])
                .clamp(0.0, 1.0);
    });
}
