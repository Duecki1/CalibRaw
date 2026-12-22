// SPDX-License-Identifier: GPL-3.0-or-later
// The radius measurement is adapted from darktable 5.6
// (src/iop/demosaicing/capture.c), which ports RawTherapee's
// (rtengine/capturesharpening.cc, Ingo Weyrich).
// Copyright (C) 2025-2026 darktable developers.
// Copyright (C) 2026 CalibRaw contributors (Rust adaptation).

//! Capture sharpening by deconvolution ([`SharpenMethod::Deconvolution`]):
//! the settings the RAW stage's Richardson-Lucy passes run with
//! (`capture_deconvolution.wgsl` in calibraw-gpu) and the photo's blur
//! radius measured from its mosaic.
//!
//! The method is darktable's capture sharpening (darktable 5.6,
//! `src/iop/demosaicing/capture.c`), which ports RawTherapee's
//! (`rtengine/capturesharpening.cc`, Ingo Weyrich): the demosaiced
//! luminance is deconvolved with a Gaussian blur of the photo's radius where
//! its local contrast clears a noise threshold, and every channel is scaled
//! by the luminance's change.

use super::scratch_pool::ScratchPool;
use super::{CfaKind, ExposureParams, LoadedRaw, SharpenMethod};
use rayon::prelude::*;

/// Largest blur sigma in sensor pixels, as darktable's radius slider.
pub const MAX_CAPTURE_RADIUS: f32 = 1.5;
/// Smallest blur sigma in sensor pixels a Radius sets: a narrower one does
/// not sharpen visibly even at full size ([`MIN_PROCESSING_SIGMA`]). Radius 0
/// takes the photo's own instead.
pub const MIN_CAPTURE_RADIUS: f32 = MIN_PROCESSING_SIGMA;
/// The radius darktable falls back to when it cannot measure one: "almost all
/// tested sensor/lens combinations have a radius of at least 0.5".
pub const FALLBACK_CAPTURE_RADIUS: f32 = 0.5;
/// Amount per Richardson-Lucy iteration: Amount 40 runs darktable's default
/// 8 iterations, the default Amount 30 runs 6 and Amount 150 runs 30. The
/// default is lower than darktable's because darktable 5.6 measures a smaller
/// radius than [`measure_capture_radius`] (its measured area is not aligned to
/// the CFA); with the radius it measures, Amount 30 sharpens about as much as
/// darktable 5.6's default.
const AMOUNT_PER_ITERATION: f32 = 5.0;
/// Largest iteration count, at Amount 150.
pub const MAX_CAPTURE_ITERATIONS: u32 = 30;
/// Sigmas below this blur with darktable's 5x5 kernel, others with its 9x9
/// one (`CAPTURE_SMALL_SIGMA` in capture_deconvolution.wgsl).
pub const CAPTURE_SMALL_KERNEL_SIGMA: f32 = 0.66;
/// Pixels `capture_prepare` reads around a pixel for its 21-pixel contrast
/// window and clipping dilation (`capture_deconvolution.wgsl`).
pub const CAPTURE_PREPARE_REACH: u32 = 2;
/// Pixels each axis of the mask's Gaussian blur reads on each side
/// (`CAPTURE_MASK_TAPS` in capture_deconvolution.wgsl, 3 sigma at sigma 2).
pub const CAPTURE_MASK_BLUR_REACH: u32 = 6;
/// Pixels `capture_edge_mask` reads around a pixel for its central log-luminance
/// gradient when Masking is active (`capture_deconvolution.wgsl`).
pub const CAPTURE_EDGE_MASK_REACH: u32 = 1;
/// Pixels the mask reads around a pixel: the 21 pixels of the contrast
/// measure and of the clipping dilation, then the mask's Gaussian blur.
const MASK_SUPPORT: u32 = CAPTURE_PREPARE_REACH + CAPTURE_MASK_BLUR_REACH;
/// Pixels past a tile core the deconvolution reads at most: the mask, then
/// each iteration's two blurs of the 9x9 kernel.
pub const CAPTURE_DECONVOLUTION_MAX_SUPPORT: u32 =
    MASK_SUPPORT + MAX_CAPTURE_ITERATIONS * 2 * capture_kernel_radius(MAX_CAPTURE_RADIUS);

/// The Detail value at which the contrast threshold is the photo's own
/// ([`auto_contrast_threshold`]); Detail 100 sharpens every contrast.
const NEUTRAL_DETAIL: f32 = 25.0;

/// Pixels the blur kernel of `sigma` reaches from its centre
/// (`capture_deconvolution.wgsl`: 5x5 below [`CAPTURE_SMALL_KERNEL_SIGMA`],
/// 9x9 at or above it).
pub const fn capture_kernel_radius(sigma: f32) -> u32 {
    if sigma < CAPTURE_SMALL_KERNEL_SIGMA {
        2
    } else {
        4
    }
}

/// Sigmas below this, in processing pixels, give a pixel's nearest
/// neighbours under exp(-1 / (2 * 0.2²)) ≈ 4e-6 of its weight in the blur:
/// even 30 iterations then change a pixel by under 0.1%, less than an 8-bit
/// level, so a render skips the passes ([`CaptureDeconvolution::at_processing_scale`]).
/// A fit-to-screen preview of a large photo reaches it.
const MIN_PROCESSING_SIGMA: f32 = 0.2;

/// The settings of one render's deconvolution, in the units the shader reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaptureDeconvolution {
    /// Richardson-Lucy iterations, fractional: the last runs in part.
    iterations: f32,
    /// Gaussian sigma of the blur: in sensor pixels from [`Self::of`], in
    /// processing pixels from [`Self::at_processing_scale`].
    sigma: f32,
    /// darktable's contrast sensitivity (`cs_thrs`), 0 to 1.
    contrast_threshold: f32,
    /// Restriction to strong edges, 0 to 1 (Masking / 100).
    masking: f32,
}

impl CaptureDeconvolution {
    /// The deconvolution `exposure` asks of `raw`, or None when it sharpens
    /// with [`SharpenMethod::Legacy`] or not at all.
    pub fn of(exposure: &ExposureParams, raw: &LoadedRaw) -> Option<Self> {
        let iterations = iterations(exposure)?;
        let detail = finite_or(exposure.sharpen_detail, NEUTRAL_DETAIL).clamp(0.0, 100.0);
        let white = raw.white_levels[..3].iter().copied().fold(0.0, f32::max);
        let auto = auto_contrast_threshold(raw.capture_metadata.iso_speed, white);
        Some(Self {
            iterations,
            sigma: chosen_sigma(exposure).unwrap_or(raw.capture_radius),
            contrast_threshold: (auto * (100.0 - detail) / (100.0 - NEUTRAL_DETAIL))
                .clamp(0.0, 1.0),
            masking: finite_or(exposure.sharpen_masking, 0.0).clamp(0.0, 100.0) / 100.0,
        })
    }

    /// `self` rendered at `processing_per_source` processing pixels per
    /// sensor pixel (below 1 for a reduced preview or a binned view), its
    /// sigma in processing pixels. None where that sigma is below
    /// [`MIN_PROCESSING_SIGMA`], too narrow to sharpen visibly.
    pub fn at_processing_scale(self, processing_per_source: f32) -> Option<Self> {
        let sigma = self.sigma * processing_per_source;
        (sigma >= MIN_PROCESSING_SIGMA).then_some(Self { sigma, ..self })
    }

    /// Full iterations the passes run; the last of them counts by
    /// [`Self::last_fraction`].
    pub fn passes(self) -> u32 {
        passes(self.iterations)
    }

    /// The share of the last iteration's change kept, in (0, 1].
    pub fn last_fraction(self) -> f32 {
        (self.iterations - (self.passes() - 1) as f32).clamp(0.0, 1.0)
    }

    pub fn sigma(self) -> f32 {
        self.sigma
    }

    pub fn contrast_threshold(self) -> f32 {
        self.contrast_threshold
    }

    pub fn masking(self) -> f32 {
        self.masking
    }
}

/// Richardson-Lucy iterations of `exposure`, or None without deconvolution.
fn iterations(exposure: &ExposureParams) -> Option<f32> {
    if exposure.sharpen_method != SharpenMethod::Deconvolution {
        return None;
    }
    let amount = finite_or(exposure.sharpen_amount, 0.0).clamp(0.0, 150.0);
    let iterations = amount / AMOUNT_PER_ITERATION;
    (iterations > 1e-4).then_some(iterations)
}

/// The passes that run `iterations`, the last of them in part.
fn passes(iterations: f32) -> u32 {
    (iterations.ceil() as u32).clamp(1, MAX_CAPTURE_ITERATIONS)
}

/// The sigma, in sensor pixels, that `exposure`'s Radius sets, or None for
/// the photo's own ([`LoadedRaw::capture_radius`]) at Radius 0.
fn chosen_sigma(exposure: &ExposureParams) -> Option<f32> {
    let radius = exposure.sharpen_radius;
    (radius.is_finite() && radius > 0.0)
        .then(|| radius.clamp(MIN_CAPTURE_RADIUS, MAX_CAPTURE_RADIUS))
}

/// Pixels past a tile core the deconvolution of `exposure` reads, 0 without
/// one. A radius taken from the photo counts with the larger kernel, and the
/// sigma in sensor pixels, which no render's processing sigma exceeds.
pub fn capture_deconvolution_support(exposure: &ExposureParams) -> u32 {
    let Some(iterations) = iterations(exposure) else {
        return 0;
    };
    let sigma = chosen_sigma(exposure).unwrap_or(MAX_CAPTURE_RADIUS);
    MASK_SUPPORT + passes(iterations) * 2 * capture_kernel_radius(sigma)
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

/// darktable 5.6's automatic contrast sensitivity (`_get_variance_threshold`
/// and `_capture_noise`): 0.4, lowered for sensors of more than 12 bits and
/// for low ISO, raised for high ISO, then truncated to hundredths.
/// `white_level` is the raw code sensors saturate at.
pub fn auto_contrast_threshold(iso_speed: f32, white_level: f32) -> f32 {
    let mut threshold = 0.4;
    if white_level > 4096.0 {
        threshold -= 0.07;
    }
    let iso = if iso_speed.is_finite() {
        iso_speed.clamp(100.0, 1000.0)
    } else {
        100.0
    };
    threshold -= 0.012 * (600.0 - iso.round()) / 100.0;
    (100.0 * threshold).trunc() / 100.0
}

/// Normalized sensor values below this are not compared (`RAWEPS`).
const RADIUS_RAW_EPSILON: f32 = 0.005;
/// A pair is compared only when its brighter sample exceeds this.
const RADIUS_LOWER_LIMIT: f32 = 0.01;
/// Samples at or above this count as clipped.
const RADIUS_UPPER_LIMIT: f32 = 0.9;

/// The blur radius of the photo in `raw`, measured from its mosaic as
/// darktable measures it (`_calc_auto_radius`, after darktable 5.6 aligned
/// the measured area to the CFA): the steepest ratio between two
/// diagonally adjacent green photosites in the centre 60% of the photo,
/// where no sample nearby clipped, is the steepest edge the lens and sensor
/// image, and a Gaussian of sigma `sqrt(1 / ln(ratio))` blurs a step into
/// that ratio. X-Trans adds 0.2. [`FALLBACK_CAPTURE_RADIUS`] for a photo
/// without a mosaic or under 1000 pixels a side, and for one without a pair
/// to compare (nearly black or clipped throughout), whose ratio of 1 would
/// read as an infinite radius.
pub fn measure_capture_radius(raw: &LoadedRaw) -> f32 {
    let width = raw.width as usize;
    let height = raw.height as usize;
    if raw.raw_pixels.len() != width * height || width < 1000 || height < 1000 {
        return FALLBACK_CAPTURE_RADIUS;
    }
    // The centre 60%, its origin on a multiple of 6 so that the CFA phase
    // of both Bayer and X-Trans stays that of the full mosaic.
    let x0 = ((0.2 * width as f32) as usize / 6) * 6;
    let y0 = ((0.2 * height as f32) as usize / 6) * 6;
    let area_width = (0.8 * width as f32) as usize - x0;
    let area_height = (0.8 * height as f32) as usize - y0;
    let samples = NormalizedMosaic { raw, width, x0, y0 };
    let (ratio, offset) = match raw.cfa_kind {
        // Bayer greens are compared with their diagonal neighbours, which
        // every photosite of an unfiltered sensor has too.
        CfaKind::Bayer | CfaKind::Monochrome => {
            (bayer_ratio(&samples, area_width, area_height), 0.0)
        }
        CfaKind::XTrans => (xtrans_ratio(&samples, area_width, area_height), 0.2),
    };
    if !(ratio > 1.0 && ratio.is_finite()) {
        return FALLBACK_CAPTURE_RADIUS;
    }
    (offset + radius_of_ratio(ratio)).clamp(0.0, MAX_CAPTURE_RADIUS)
}

/// The mosaic's samples normalized to its black and white levels, addressed
/// relative to the measured area's origin.
struct NormalizedMosaic<'a> {
    raw: &'a LoadedRaw,
    width: usize,
    x0: usize,
    y0: usize,
}

impl NormalizedMosaic<'_> {
    #[inline]
    fn coords(&self, row: usize, col: usize, dy: isize, dx: isize) -> (usize, usize) {
        let y = (self.y0 + row).wrapping_add_signed(dy);
        let x = (self.x0 + col).wrapping_add_signed(dx);
        (x, y)
    }

    /// The sample `(dy, dx)` from area pixel `(row, col)`.
    #[inline]
    fn at(&self, row: usize, col: usize, dy: isize, dx: isize) -> f32 {
        let (x, y) = self.coords(row, col, dy, dx);
        let index = y * self.width + x;
        let raw = self.raw;
        let channel = (*raw.color_indices.at(x, y)).min(3) as usize;
        let black = *raw.black_levels_per_pixel.at(x, y);
        let white = raw.white_levels[channel].max(black + 1.0);
        (f32::from(raw.raw_pixels[index]) - black) / (white - black)
    }

    /// Normalizes columns `0..width` of area row `row` into `halves`.
    fn normalize_row(&self, row: usize, width: usize, halves: &mut HalfRows) {
        let raw = self.raw;
        let y = self.y0 + row;
        let samples = &raw.raw_pixels[y * self.width + self.x0..][..width];
        let colors = raw.color_indices.row_pattern(y);
        let blacks = raw.black_levels_per_pixel.row_pattern(y);
        for (parity, half) in halves.0.iter_mut().enumerate() {
            half.clear();
            if colors.len() > 2 || blacks.len() > 2 {
                half.extend(
                    (parity..width)
                        .step_by(2)
                        .map(|col| self.at(row, col, 0, 0)),
                );
                continue;
            }
            // Every second column has the same levels.
            let x = self.x0 + parity;
            let black = blacks[x % blacks.len()];
            let channel = colors[x % colors.len()].min(3) as usize;
            let white = raw.white_levels[channel].max(black + 1.0);
            let normalized = |sample: u16| (f32::from(sample) - black) / (white - black);
            let (pairs, last) = samples.as_chunks::<2>();
            half.extend(pairs.iter().map(|pair| normalized(pair[parity])));
            half.extend(last.get(parity).map(|sample| normalized(*sample)));
        }
    }

    /// Whether area pixel `(row, col)` is green.
    #[inline]
    fn is_green(&self, row: usize, col: usize, dy: isize, dx: isize) -> bool {
        let (x, y) = self.coords(row, col, dy, dx);
        let channel = *self.raw.color_indices.at(x, y);
        channel == 1 || channel == 3
    }
}

/// `max / min` of a pair whose brighter sample clears the lower limit.
fn pair_ratio(a: f32, b: f32) -> f32 {
    let max = a.max(b);
    if max > RADIUS_LOWER_LIMIT {
        max / a.min(b)
    } else {
        1.0
    }
}

/// Radius of the steepest ratio, as `sqrt(1 / ln(ratio))`.
fn radius_of_ratio(ratio: f32) -> f32 {
    (1.0 / ratio.ln()).sqrt()
}

/// darktable's `_calcRadiusBayer`: the steepest ratio of every green
/// photosite against the greens diagonally below it.
fn bayer_ratio(m: &NormalizedMosaic<'_>, width: usize, height: usize) -> f32 {
    let rows: Vec<usize> = (4..height.saturating_sub(4)).collect();
    let scratch = ScratchPool::<Vec<HalfRows>>::new();
    rows.par_chunks(RATIO_BATCH_ROWS)
        .map(|batch| {
            scratch.with(Vec::new, |normalized| {
                // The batch's rows, one above and two below them.
                let above = batch[0] - 1;
                normalized.resize_with(batch.len() + 3, HalfRows::default);
                for (row, halves) in (above..).zip(normalized.iter_mut()) {
                    m.normalize_row(row, width, halves);
                }
                batch.iter().fold(1.0f32, |steepest, &row| {
                    let start = if m.is_green(row, 0, 0, 0) { 6 } else { 5 };
                    let end = width.saturating_sub(4);
                    let near = &normalized[row - 1 - above..row + 3 - above];
                    larger(steepest, steepest_row_ratio(near, start, end))
                })
            })
        })
        .reduce(|| 1.0, f32::max)
}

/// Rows [`bayer_ratio`] normalizes at a time, each once per batch.
const RATIO_BATCH_ROWS: usize = 32;

/// A normalized row of the measured area: its even and its odd columns.
#[derive(Default)]
struct HalfRows([Vec<f32>; 2]);

impl HalfRows {
    /// The samples at `first`, `first + 2` and so on, `count` of them.
    fn columns(&self, first: usize, count: usize) -> &[f32] {
        &self.0[first % 2][first / 2..][..count]
    }
}

/// The steepest ratio of the photosites at columns `start`, `start + 2` and
/// so on before `end` against the ones diagonally below them, 1 without a
/// pair to compare. `near` holds the row above theirs, theirs and the two
/// below.
fn steepest_row_ratio(near: &[HalfRows], start: usize, end: usize) -> f32 {
    const LANES: usize = 8;
    let [above, own, below, below_2] = near else {
        return 1.0;
    };
    let count = end.saturating_sub(start).div_ceil(2);
    let near = [
        own.columns(start, count),
        above.columns(start - 1, count),
        above.columns(start + 1, count),
        own.columns(start - 2, count),
        own.columns(start + 2, count),
        below.columns(start - 1, count),
        below.columns(start + 1, count),
        below_2.columns(start - 2, count),
        below_2.columns(start, count),
        below_2.columns(start + 2, count),
    ];
    let whole = near.map(|samples| samples.as_chunks::<LANES>());
    let mut steepest = [1.0f32; LANES];
    for index in 0..count / LANES {
        let ratios = green_ratios(whole.map(|(chunks, _)| &chunks[index]));
        for (steepest, ratio) in steepest.iter_mut().zip(ratios) {
            *steepest = larger(*steepest, ratio);
        }
    }
    let rest = (0..count % LANES).map(|index| {
        let [ratio] = green_ratios(whole.map(|(_, rest)| std::array::from_ref(&rest[index])));
        ratio
    });
    steepest.into_iter().chain(rest).fold(1.0, larger)
}

/// For each of `N` green photosites, the steeper of its ratios against the
/// greens below left and below right that are not near a clipped sample, 1
/// without one. The samples are the photosites', then those around them as
/// [`steepest_row_ratio`] lists them. Free of branches, so it vectorizes.
#[inline(always)]
fn green_ratios<const N: usize>(near: [&[f32; N]; 10]) -> [f32; N] {
    let [own, above_left, above_right, left, right, below_left, below_right, below_2_left, below_2, below_2_right] =
        near;
    std::array::from_fn(|lane| {
        let green = own[lane];
        let (lower_left, lower_right) = (below_left[lane], below_right[lane]);
        let above = larger(above_left[lane], above_right[lane]);
        let beside = larger(green, below_2[lane]);
        // Around the brighter sample of each pair.
        let around_left = if green >= lower_left {
            larger(above, lower_right)
        } else {
            larger(beside, larger(left[lane], below_2_left[lane]))
        };
        let around_right = if green >= lower_right {
            larger(above, lower_right)
        } else {
            larger(beside, larger(right[lane], below_2_right[lane]))
        };
        let ratio = |other: f32, around: f32| {
            let brighter = larger(green, other);
            let darker = if green < other { green } else { other };
            let compared = (green > RADIUS_RAW_EPSILON)
                & (other > RADIUS_RAW_EPSILON)
                & (around < RADIUS_UPPER_LIMIT)
                & (brighter > RADIUS_LOWER_LIMIT);
            if compared {
                brighter / darker
            } else {
                1.0
            }
        };
        larger(
            ratio(lower_left, around_left),
            ratio(lower_right, around_right),
        )
    })
}

/// `f32::max` of numbers, in the form that vectorizes.
#[inline(always)]
fn larger(a: f32, b: f32) -> f32 {
    if a > b {
        a
    } else {
        b
    }
}

/// darktable's `_xtrans_radius_start`: the column of the first green
/// photosite of the 6x6 pattern whose left and right neighbours differ and
/// which has no green above or to its left, and the row below it. Both
/// darktable and RawTherapee leave the row counter one past the match (their
/// outer loop increments it after the inner `break`), and the sampling
/// pattern of [`xtrans_ratio`] is laid out from there.
fn xtrans_start(m: &NormalizedMosaic<'_>) -> (usize, usize) {
    let color = |row: usize, col: usize| {
        let (x, y) = m.coords(row, col, 0, 0);
        match *m.raw.color_indices.at(x, y) {
            3 => 1,
            channel => channel,
        }
    };
    for row in 6..12 {
        for col in 6..12 {
            if color(row, col) == 1
                && color(row, col - 1) != color(row, col + 1)
                && color(row - 1, col) != 1
                && color(row, col - 1) != 1
            {
                return (col, row + 1);
            }
        }
    }
    // Neither loop matched: both counters end at 12.
    (12, 12)
}

/// darktable's `_calcRadiusXtrans`: the steepest ratio of the solitary
/// greens against their diagonal greens and of the greens of each 2x2 green
/// square against each other, every third row and column.
fn xtrans_ratio(m: &NormalizedMosaic<'_>, width: usize, height: usize) -> f32 {
    let (start_x, start_y) = xtrans_start(m);
    let upper = RADIUS_UPPER_LIMIT;
    let eps = RADIUS_RAW_EPSILON;
    (start_y + 2..height.saturating_sub(4))
        .into_par_iter()
        .step_by(3)
        .map(|row| {
            let mut max_ratio = 1.0f32;
            for col in (start_x + 2..width.saturating_sub(4)).step_by(3) {
                let at = |dy, dx| m.at(row, col, dy, dx);
                let valp1p1 = at(1, 1);
                let square_clipped = valp1p1.max(at(1, 2)).max(at(2, 1)).max(at(2, 2)) >= upper;
                let green_solitary = at(0, 0);
                if green_solitary > eps
                    && at(-1, -1).max(at(-1, 1)) < upper
                    && green_solitary < upper
                {
                    let valp1m1 = at(1, -1);
                    if valp1m1 > eps && at(1, -2).max(valp1m1).max(at(2, -2)).max(at(1, -1)) < upper
                    {
                        max_ratio = max_ratio.max(pair_ratio(green_solitary, valp1m1));
                    }
                    if valp1p1 > eps && !square_clipped {
                        max_ratio = max_ratio.max(pair_ratio(green_solitary, valp1p1));
                    }
                }
                if !square_clipped {
                    let valp2p2 = at(2, 2);
                    if valp2p2 > eps {
                        if valp1p1 > eps {
                            max_ratio = max_ratio.max(pair_ratio(valp1p1, valp2p2));
                        }
                        let green_solitary_right = at(3, 3);
                        if green_solitary_right.max(at(4, 2)).max(at(4, 4)) < upper
                            && green_solitary_right > eps
                        {
                            max_ratio = max_ratio.max(pair_ratio(green_solitary_right, valp2p2));
                        }
                    }
                    let valp1p2 = at(1, 2);
                    let valp2p1 = at(2, 1);
                    if valp2p1 > eps {
                        if valp1p2 > eps {
                            max_ratio = max_ratio.max(pair_ratio(valp1p2, valp2p1));
                        }
                        let green_solitary_left = at(3, 0);
                        if green_solitary_left.max(at(4, -1)).max(at(4, 1)) < upper
                            && green_solitary_left > eps
                        {
                            max_ratio = max_ratio.max(pair_ratio(green_solitary_left, valp2p1));
                        }
                    }
                }
            }
            max_ratio
        })
        .reduce(|| 1.0, f32::max)
}
