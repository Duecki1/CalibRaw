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

use super::bilinear::Bilinear;
use super::box_filter::box_mean;
use super::guided_filter::{guided_filter, Lanes};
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
        let mut values: Vec<f32> = lab.par_iter().map(|color| color[channel]).collect();
        for _ in 0..passes {
            values = box_mean(&values, width, height, radius);
        }
        lab.par_iter_mut()
            .zip(values)
            .for_each(|(color, value)| color[channel] = value);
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
pub(super) fn refine_coverage(coverage: &mut [f32], guide: &[f32], width: usize, edge: f32) {
    let radius = raster_radius(GUIDED_RADIUS, edge);
    if radius == 0 {
        return;
    }
    let guide_row = |y: usize| &guide[y * width..][..width];
    guided_filter(
        coverage,
        width,
        radius,
        || {
            |y: usize, coverage: &[f32], products: &mut [[f32; 4]]| {
                for ((products, &guide), &coverage) in
                    products.iter_mut().zip(guide_row(y)).zip(coverage)
                {
                    *products = [guide, coverage, guide * guide, guide * coverage];
                }
            }
        },
        |[guide, coverage, guide_squared, product]: &[Lanes; 4]| {
            let slope: Lanes = std::array::from_fn(|i| {
                let variance = (guide_squared[i] - guide[i].powi(2)).max(0.0);
                let covariance = product[i] - guide[i] * coverage[i];
                covariance / (variance + GUIDED_EPSILON)
            });
            [
                slope,
                std::array::from_fn(|i| coverage[i] - slope[i] * guide[i]),
            ]
        },
        || {
            |y: usize, terms: &[[f32; 2]], coverage: &mut [f32]| {
                for ((coverage, guide), [slope, offset]) in
                    coverage.iter_mut().zip(guide_row(y)).zip(terms)
                {
                    *coverage = (slope * guide + offset).clamp(0.0, 1.0);
                }
            }
        },
    );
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
/// (He, Sun & Tang, "Guided Image Filtering", 2010, §3.5) against `guide`
/// (display-encoded sRGB in `[0, 1]`): within each window, coverage becomes
/// the best linear function `a · I + b` of the photo's colour, so depth mask
/// edges snap smoothly onto photo silhouettes at raster resolution without
/// stair-steps while flat interiors and textured gradients stay untouched.
pub(super) fn refine_depth_coverage<L: Fn(usize) -> [f32; 3] + Sync>(
    coverage: &mut [f32],
    guide: &Bilinear<3, L>,
    width: usize,
    edge: f32,
    depth_short_edge: u32,
) {
    let radius = raster_radius(depth_guided_radius_fraction(depth_short_edge), edge);
    if radius == 0 {
        return;
    }
    guided_filter(
        coverage,
        width,
        radius,
        || {
            let mut reader = guide.reader();
            let mut colors = vec![[0.0f32; 3]; width];
            move |y: usize, coverage: &[f32], products: &mut [[f32; 13]]| {
                reader.read(y, &mut colors);
                for ((products, &[r, g, b]), &p) in products.iter_mut().zip(&colors).zip(coverage) {
                    *products = [
                        p,
                        r,
                        g,
                        b,
                        r * p,
                        g * p,
                        b * p,
                        r * r,
                        r * g,
                        r * b,
                        g * g,
                        g * b,
                        b * b,
                    ];
                }
            }
        },
        |means| fit_rgb_coverage(means, DEPTH_GUIDED_REL_EPSILON, DEPTH_GUIDED_FLOOR_EPSILON),
        || {
            let mut reader = guide.reader();
            let mut colors = vec![[0.0f32; 3]; width];
            move |y: usize, terms: &[[f32; 4]], coverage: &mut [f32]| {
                reader.read(y, &mut colors);
                for ((value, [r, g, b]), [ar, ag, ab, offset]) in
                    coverage.iter_mut().zip(&colors).zip(terms)
                {
                    *value = (ar * r + ag * g + ab * b + offset).clamp(0.0, 1.0);
                }
            }
        },
    );
}

/// Refines `coverage` (`width` × `height`, in `[0, 1]`) against 8-bit sRGB
/// `rgba` pixels using a 3-channel RGB guided filter (He, Sun & Tang, "Guided
/// Image Filtering", ECCV 2010 / TPAMI 2013, §3.5) with contrast-scaled
/// regularization `eps = (rel_eps * mean_level)^2 + floor_eps`.
///
/// Uses the streaming row-band box-filter implementation in `guided_filter`,
/// keeping peak temporary memory proportional to one row band rather than 13
/// full-frame float planes. No-op if `radius == 0` or dimensions mismatch.
pub fn guided_filter_rgb_rgba(
    rgba: &[u8],
    coverage: &mut [f32],
    width: usize,
    height: usize,
    radius: usize,
    rel_eps: f32,
    floor_eps: f32,
) {
    let pixels = width.saturating_mul(height);
    if radius == 0 || pixels == 0 || coverage.len() != pixels || rgba.len() != pixels * 4 {
        return;
    }
    let rel_eps = rel_eps.max(0.0);
    let floor_eps = floor_eps.max(1e-8);
    guided_filter(
        coverage,
        width,
        radius,
        || {
            move |y: usize, coverage: &[f32], products: &mut [[f32; 13]]| {
                let row = &rgba[y * width * 4..(y + 1) * width * 4];
                for ((products, pixel), &p) in
                    products.iter_mut().zip(row.chunks_exact(4)).zip(coverage)
                {
                    let r = pixel[0] as f32 * (1.0 / 255.0);
                    let g = pixel[1] as f32 * (1.0 / 255.0);
                    let b = pixel[2] as f32 * (1.0 / 255.0);
                    *products = [
                        p,
                        r,
                        g,
                        b,
                        r * p,
                        g * p,
                        b * p,
                        r * r,
                        r * g,
                        r * b,
                        g * g,
                        g * b,
                        b * b,
                    ];
                }
            }
        },
        |means| fit_rgb_coverage(means, rel_eps, floor_eps),
        || {
            move |y: usize, terms: &[[f32; 4]], coverage: &mut [f32]| {
                let row = &rgba[y * width * 4..(y + 1) * width * 4];
                for ((value, pixel), [ar, ag, ab, offset]) in
                    coverage.iter_mut().zip(row.chunks_exact(4)).zip(terms)
                {
                    let r = pixel[0] as f32 * (1.0 / 255.0);
                    let g = pixel[1] as f32 * (1.0 / 255.0);
                    let b = pixel[2] as f32 * (1.0 / 255.0);
                    *value = (ar * r + ag * g + ab * b + offset).clamp(0.0, 1.0);
                }
            }
        },
    );
}

/// The terms `a` (red, green, blue) and `b` of 3-channel RGB guided filtering
/// from a window's means: of coverage `p` and the colour channels, of each
/// channel times `p`, and of the products of the channels.
fn fit_rgb_coverage(
    [p, r, g, b, rp, gp, bp, rr, rg, rb, gg, gb, bb]: &[Lanes; 13],
    rel_eps: f32,
    floor_eps: f32,
) -> [Lanes; 4] {
    let mut terms = [[0.0f32; _]; 4];
    let [out_r, out_g, out_b, out_offset] = &mut terms;
    for i in 0..p.len() {
        let (mr, mg, mb, mp) = (r[i], g[i], b[i], p[i]);

        let level = (mr + mg + mb) * (1.0 / 3.0);
        let eps = (rel_eps * level).powi(2) + floor_eps;

        let srr = (rr[i] - mr * mr).max(0.0) + eps;
        let srg = rg[i] - mr * mg;
        let srb = rb[i] - mr * mb;
        let sgg = (gg[i] - mg * mg).max(0.0) + eps;
        let sgb = gb[i] - mg * mb;
        let sbb = (bb[i] - mb * mb).max(0.0) + eps;

        let crp = rp[i] - mr * mp;
        let cgp = gp[i] - mg * mp;
        let cbp = bp[i] - mb * mp;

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
        out_r[i] = r_val;
        out_g[i] = g_val;
        out_b[i] = b_val;
        out_offset[i] = mp - r_val * mr - g_val * mg - b_val * mb;
    }
    terms
}
