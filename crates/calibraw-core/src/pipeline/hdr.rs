//! HDR merge of an exposure bracket in linear, unbalanced camera RGB. Never tone maps or
//! clamps radiance.
//!
//! Frame weights follow darktable's RAW HDR merge (`src/control/jobs/control_jobs.c`,
//! release 5.6.0, GPL-3.0-or-later): a frame contributes in proportion to the light it
//! collected, times a smooth envelope of the brightest sensor sample its pixel was
//! demosaiced from. A frame therefore fades out before it clips instead of switching off
//! at a threshold, and a clipped measurement only counts where no frame measured the
//! pixel.
//!
//! As in HDRMerge, the exposure ratio of every frame to the reference is measured from the
//! pixels both expose well, so imprecise shutter and aperture metadata cannot leave a
//! brightness step where one frame takes over from another.
//!
//! Motion between shots (flames, leaves, people) is rejected against the reference frame
//! block by block, after the robust temporal merge of HDR+ (Hasinoff et al., "Burst
//! photography for high dynamic range and low-light imaging on mobile cameras", 2016,
//! equation 6): where a frame's local brightness disagrees with the reference, its
//! measurement is interpolated towards the reference's and keeps its weight. Lowering the
//! weight instead would not fade the frame out where the reference clipped: with no other
//! weight in the sum, any remainder normalizes back to a full contribution, and the
//! frame switches off at the edge of a block.
//!
//! A clipped reference pixel only tells that the scene was at least as bright as the clip.
//! A frame that measured the pixel counts there unless it is darker than that. Rejecting
//! it then replaces its brightness but keeps its color, which the reference did not
//! measure.
//!
//! A burst of equal exposures merges the same way to reduce noise
//! ([`FrameSet::Burst`]), with each photo's own noise telling it from motion.

use super::alignment::{warp, Alignment, Registration, Warped};
use super::noise::NoiseProfile;
use super::raw_loader::validate_raw_dimensions;
use anyhow::{ensure, Result};
use rayon::prelude::*;

pub fn exposure_scale(shutter_seconds: f32, iso: f32, aperture: f32) -> Result<f32> {
    let light = collected_light(shutter_seconds, aperture)?;
    ensure!(
        iso.is_finite() && iso > 0.0,
        "HDR merge needs valid shutter speed, ISO and aperture metadata in every source"
    );
    let scale = light * iso;
    ensure!(
        scale.is_finite() && scale > 0.0,
        "Invalid HDR exposure scale"
    );
    Ok(scale)
}

/// Light reaching the sensor, shutter time × relative aperture area, in s/f².
pub fn collected_light(shutter_seconds: f32, aperture: f32) -> Result<f32> {
    ensure!(
        [shutter_seconds, aperture]
            .iter()
            .all(|v| v.is_finite() && *v > 0.0),
        "HDR merge needs valid shutter speed, ISO and aperture metadata in every source"
    );
    let light = shutter_seconds / aperture.powi(2);
    ensure!(
        light.is_finite() && light > 0.0,
        "Invalid HDR exposure scale"
    );
    Ok(light)
}

/// The exposure settings a photo records; 0 where it records none.
#[derive(Clone, Copy, Debug)]
pub struct ExposureSettings {
    pub shutter_seconds: f32,
    pub iso: f32,
    pub aperture: f32,
}

/// A photo's exposure, in units it shares with the photos it is compared to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhotoExposure {
    /// Exposure: light × sensor gain.
    pub exposure: f32,
    /// Light collected: shutter time × aperture area.
    pub light: f32,
}

impl PhotoExposure {
    /// Any photo's exposure relative to one exposed the same.
    pub const EQUAL: Self = Self {
        exposure: 1.0,
        light: 1.0,
    };

    pub fn relative_to(self, reference: Self) -> Self {
        Self {
            exposure: self.exposure / reference.exposure,
            light: self.light / reference.light,
        }
    }
}

impl ExposureSettings {
    /// This exposure relative to `reference`. A setting that either photo does not record
    /// counts as equal in both, such as the aperture of a lens without contacts.
    pub fn relative_to(self, reference: Self) -> PhotoExposure {
        let ratio = |own: f32, reference: f32| {
            let ratio = own / reference;
            if own > 0.0 && reference > 0.0 && ratio.is_finite() && ratio > 0.0 {
                ratio
            } else {
                1.0
            }
        };
        let light = ratio(self.shutter_seconds, reference.shutter_seconds)
            / ratio(self.aperture, reference.aperture).powi(2);
        PhotoExposure {
            exposure: light * ratio(self.iso, reference.iso),
            light,
        }
    }
}

/// darktable's safety margin below sensor saturation for demosaic interpolation and
/// quantization: a pixel whose footprint peak reaches `1 − ENVELOPE_OFFSET` is saturated.
const ENVELOPE_OFFSET: f32 = 3000.0 / 65535.0;
/// How strongly the fallback for pixels no frame measured prefers the shortest exposure:
/// a frame one stop shorter weighs 2^8 = 256 times as much.
const FALLBACK_SELECTIVITY: i32 = 8;
/// Weight of the fallback relative to the smallest frame weight, so pixels change over to
/// it continuously as the last measuring frame fades out near its clip.
const FALLBACK_WEIGHT: f32 = 1e-4;
/// Footprint peaks (saturation = 1) treated as well exposed when measuring exposure ratios:
/// above sensor noise and safely below saturation, where RAW data is linear.
const GAIN_SAMPLE_RANGE: std::ops::Range<f32> = 0.01..0.9;
/// Exposure-ratio histogram: ln(ratio) in ±`GAIN_LOG_RANGE`, binned at about 0.05 %.
const GAIN_LOG_RANGE: f32 = 1.0;
const GAIN_BINS: usize = 4096;
const MIN_GAIN_SAMPLES: usize = 256;
/// Edge of the square cells motion is judged on, in pixels.
const CELL: usize = 8;
/// Samples a cell needs for a comparison to count.
const MIN_CELL_SAMPLES: usize = 16;
/// Standard deviations of the noise in a cell's mean that do not read as motion.
const NOISE_SIGMAS: f32 = 4.0;
/// Brightness difference between a frame and the reference that is still accepted as
/// residual vignetting or flicker; a frame fades out between one and two times this. Where
/// the reference clipped, it applies to how far the frame stays below the clip.
const RELATIVE_TOLERANCE: f32 = 0.1;

/// The noise of a frame in normalized sensor units (white = 1): the mean luminance of `n`
/// photosites that see signal `x` varies by `(shot·x + read) / n`.
#[derive(Clone, Copy, Debug)]
pub struct FrameNoise {
    shot: f32,
    read: f32,
}

impl FrameNoise {
    /// Assumed for every frame of a bracket. Pessimistic for low ISO, so only differences
    /// well above noise read as motion.
    const GENERIC: Self = Self {
        shot: 1e-3,
        read: 1e-6,
    };

    /// The noise a photo's profile gives its luminance.
    ///
    /// A quarter of a Bayer cell's `n` photosites are red, a quarter blue and half green,
    /// so the green-weighted mean `(R + 2G + B) / 4` varies by
    /// `(4·var R + 4·2·var G + 4·var B) / 16n`: the green-weighted mean of the channels'
    /// own variances. X-Trans, with more green, varies a little less in green and more in
    /// the others, and a sensor without filters has one variance for all. The profile
    /// describes the mosaic: a vignetting correction raises the noise of the corners above
    /// it, and noise reduction lowers it.
    pub fn of_photo(profile: &NoiseProfile) -> Self {
        let weighted = |[red, green, blue, green2]: [f32; 4]| 0.25 * (red + green + green2 + blue);
        Self {
            shot: weighted(profile.shot),
            read: weighted(profile.read),
        }
    }

    /// The variance of one photosite at `signal`, both in reference units; `exposure`
    /// converts those to this frame's.
    fn variance(self, signal: f32, exposure: f32) -> f32 {
        (self.shot * signal.max(0.0) * exposure + self.read) / (exposure * exposure)
    }
}

/// What the frames of a merge are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameSet {
    /// Different exposures of one scene. Each counts most where it used the middle of the
    /// sensor's range ([`envelope`]), and is assumed to have [`FrameNoise::GENERIC`].
    Bracket,
    /// Equal exposures in quick succession, with the noise each was measured to have.
    Burst,
}

impl FrameSet {
    /// The weight of a pixel whose footprint peaks at `peak`, besides the frame's light.
    fn weight(self, peak: f32) -> f32 {
        match self {
            Self::Bracket => envelope(peak),
            // Equal up to the middle of the range, where the envelope falls. Its rise in
            // the shadows would favour the samples that noise made brighter on sensors
            // without filters, where a pixel's footprint is its own photosite.
            Self::Burst => envelope(peak.max(0.5 - ENVELOPE_OFFSET)),
        }
    }
}

/// darktable's envelope, applied to `peak + ENVELOPE_OFFSET`: a quadratic rise to one at
/// half range, then a smoothstep fall to zero at saturation.
fn envelope(peak: f32) -> f32 {
    let x = (peak + ENVELOPE_OFFSET).clamp(0.0, 1.0);
    if x < 0.5 {
        let t = (x / 0.5 - 1.0).abs();
        1.0 - t * t
    } else {
        let t = (1.0 - x) / 0.5;
        t * t * (3.0 - 2.0 * t)
    }
}

/// Whether `envelope(peak)` is zero; `peak` is finite.
fn saturated(peak: f32) -> bool {
    peak + ENVELOPE_OFFSET >= 1.0
}

/// Green-weighted camera luminance, the same estimate alignment registers on.
pub(super) fn luminance(rgb: [f32; 3]) -> f32 {
    (rgb[0] + 2.0 * rgb[1] + rgb[2]) * 0.25
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `a` at 0, `b` at 1.
pub(super) fn mix(a: [f32; 3], b: [f32; 3], amount: f32) -> [f32; 3] {
    std::array::from_fn(|c| (1.0 - amount) * a[c] + amount * b[c])
}

/// One developed bracket frame.
pub struct HdrFrame<'a> {
    /// Black-subtracted, white-normalized camera RGB without white balance, row-major.
    /// Clipped highlights may be reconstructed: they only count as a fallback.
    pub rgb: &'a [f32],
    /// Per pixel, the brightest normalized sensor sample (saturation = 1) of the footprint the
    /// demosaicer interpolated it from.
    pub peak: &'a [f32],
    /// Exposure (light × sensor gain) relative to the reference, from metadata.
    pub exposure: f32,
    /// Light collected (shutter × aperture area) relative to the reference. Shot noise,
    /// and so the weight of a measurement, depends on light, not on sensor gain.
    pub light: f32,
    /// Maps the reference grid onto this frame. Its gain is used only when too few pixels
    /// are exposed well in both frames to measure the exposure ratio directly.
    pub registration: Registration,
    /// Used in a [`FrameSet::Burst`].
    pub noise: FrameNoise,
}

/// A streaming accumulator: only one decoded bracket needs to be resident at a time. The
/// first frame added is the reference that the others are aligned and compared to.
/// RGB channels share a weight so a clipped channel cannot contaminate the merged hue.
pub struct HdrAccumulator {
    width: usize,
    height: usize,
    /// Replace frames that disagree with the reference by it ([`Reference::agreement`]).
    /// Without it every frame counts wherever it measured the pixel, which suits a
    /// static scene whose brightness differences are not motion.
    reject_motion: bool,
    frames: FrameSet,
    reference: Option<Reference>,
    pixels: Vec<MergePixel>,
    min_light: f32,
}

/// What the reference measured, in reference units.
struct Reference {
    /// Camera RGB.
    rgb: Vec<[f32; 3]>,
    peak: Vec<f32>,
    noise: FrameNoise,
}

#[derive(Clone, Copy, Default)]
struct MergePixel {
    sum: [f32; 3],
    weight: f32,
    fallback: [f32; 3],
    fallback_weight: f32,
}

impl HdrAccumulator {
    /// `reject_motion` deghosts: the reference replaces frames where they disagree with it.
    pub fn new(width: u32, height: u32, reject_motion: bool, frames: FrameSet) -> Result<Self> {
        let count = validate_raw_dimensions(width, height)?;
        Ok(Self {
            width: width as usize,
            height: height as usize,
            reject_motion,
            frames,
            reference: None,
            pixels: vec![MergePixel::default(); count],
            min_light: f32::INFINITY,
        })
    }

    pub fn add(&mut self, frame: HdrFrame) -> Result<()> {
        let pixels = self.pixels.len();
        ensure!(
            frame.rgb.len() == pixels * 3 && frame.peak.len() == pixels,
            "HDR frame dimensions do not match"
        );
        ensure!(
            [frame.exposure, frame.light, frame.registration.gain]
                .iter()
                .all(|v| v.is_finite() && *v > 0.0),
            "Invalid HDR relative exposure"
        );
        ensure!(
            frame.registration.alignment.is_finite(),
            "Invalid HDR alignment"
        );
        ensure!(
            self.reference.is_some() || frame.registration.alignment == Alignment::default(),
            "The HDR reference frame cannot be warped"
        );
        ensure!(
            frame
                .rgb
                .par_iter()
                .chain(frame.peak)
                .all(|v| v.is_finite()),
            "HDR source contains NaN or infinity"
        );
        let warped = warp(
            self.width,
            self.height,
            frame.rgb,
            frame.registration.alignment,
            Some(frame.peak),
        );
        let gain = match &self.reference {
            Some(reference) => reference
                .relative_gain(&warped, frame.exposure)
                .unwrap_or(frame.registration.gain),
            None => 1.0,
        };
        // Converts reference units to the frame's normalized sensor units.
        let exposure = frame.exposure * gain;
        let noise = match self.frames {
            FrameSet::Bracket => FrameNoise::GENERIC,
            FrameSet::Burst => frame.noise,
        };
        let agreement = self
            .reference
            .as_ref()
            .filter(|_| self.reject_motion)
            .map(|reference| {
                reference.agreement([self.width, self.height], &warped, exposure, noise)
            });
        let scale = 1.0 / exposure;
        let frames = self.frames;
        let fallback_preference = frame.exposure.powi(-FALLBACK_SELECTIVITY);
        self.pixels
            .par_iter_mut()
            .enumerate()
            .filter(|(i, _)| warped.covered[*i])
            .for_each(|(i, merged)| {
                let mut value = warped.rgb[i].map(|v| v * scale);
                if let Some(agreement) = &agreement {
                    value = agreement.apply(i, value);
                }
                let weight = frame.light * frames.weight(warped.peak[i]);
                for (c, value) in value.into_iter().enumerate() {
                    merged.sum[c] += weight * value;
                    merged.fallback[c] += fallback_preference * value;
                }
                merged.weight += weight;
                merged.fallback_weight += fallback_preference;
            });
        self.min_light = self.min_light.min(frame.light);
        if self.reference.is_none() {
            self.reference = Some(Reference {
                rgb: warped.rgb,
                peak: warped.peak,
                noise,
            });
        }
        Ok(())
    }

    /// Returns merged camera RGB in reference units. Pixels no frame measured unclipped
    /// take the shortest exposure, whose highlights the caller reconstructed.
    pub fn finish(self) -> Result<Vec<f32>> {
        ensure!(
            self.pixels.par_iter().all(|p| p.fallback_weight > 0.0),
            "HDR merge has uncovered pixels"
        );
        let epsilon = FALLBACK_WEIGHT * self.min_light;
        let rgb: Vec<f32> = self
            .pixels
            .par_iter()
            .flat_map_iter(|p| {
                std::array::from_fn::<f32, 3, _>(|c| {
                    (p.sum[c] + epsilon * p.fallback[c] / p.fallback_weight) / (p.weight + epsilon)
                })
            })
            .collect();
        ensure!(
            rgb.par_iter().all(|v| v.is_finite()),
            "HDR radiance exceeded floating-point range"
        );
        Ok(rgb)
    }
}

impl Reference {
    /// The frame's brightness relative to the reference after exposure normalization: the
    /// median luminance ratio over pixels both frames expose well, or `None` when too few
    /// do. The median ignores moving subjects.
    fn relative_gain(&self, frame: &Warped, exposure: f32) -> Option<f32> {
        let usable = |peak: f32| GAIN_SAMPLE_RANGE.contains(&peak);
        let bin_width = 2.0 * GAIN_LOG_RANGE / GAIN_BINS as f32;
        let histogram = (0..self.rgb.len())
            .into_par_iter()
            .filter(|&i| frame.covered[i] && usable(frame.peak[i]) && usable(self.peak[i]))
            .filter_map(|i| {
                let ratio = (luminance(frame.rgb[i]) / exposure / luminance(self.rgb[i])).ln();
                // Bins are centered on multiples of the bin width, so equal frames
                // measure a ratio of exactly one.
                (ratio.abs() < GAIN_LOG_RANGE).then(|| {
                    (((ratio + GAIN_LOG_RANGE) / bin_width).round() as usize).min(GAIN_BINS)
                })
            })
            .fold(
                || vec![0usize; GAIN_BINS + 1],
                |mut bins, bin| {
                    bins[bin] += 1;
                    bins
                },
            )
            .reduce(
                || vec![0usize; GAIN_BINS + 1],
                |mut a, b| {
                    a.iter_mut().zip(b).for_each(|(a, b)| *a += b);
                    a
                },
            );
        let count: usize = histogram.iter().sum();
        if count < MIN_GAIN_SAMPLES {
            return None;
        }
        // The median, interpolated within its bin.
        let half = count as f32 * 0.5;
        let mut below = 0;
        let bin = histogram.iter().position(|&n| {
            below += n;
            below as f32 >= half
        })?;
        let inside = histogram[bin] as f32;
        let fraction = (half - (below as f32 - inside)) / inside;
        Some(((bin as f32 - 0.5 + fraction) * bin_width - GAIN_LOG_RANGE).exp())
    }

    /// How well the frame agrees with the reference, compared cell by cell. `exposure`
    /// converts reference units to the frame's normalized sensor units.
    fn agreement(
        &self,
        [width, height]: [usize; 2],
        frame: &Warped,
        exposure: f32,
        noise: FrameNoise,
    ) -> Agreement<'_> {
        let (cells_x, cells_y) = (width.div_ceil(CELL), height.div_ceil(CELL));
        let cells: Vec<f32> = (0..cells_x * cells_y)
            .into_par_iter()
            .map(|cell| {
                let (cx, cy) = (cell % cells_x, cell / cells_x);
                let mut both = 0usize;
                let (mut frame_sum, mut reference_sum) = (0.0f32, 0.0f32);
                for y in cy * CELL..((cy + 1) * CELL).min(height) {
                    for x in cx * CELL..((cx + 1) * CELL).min(width) {
                        let i = y * width + x;
                        if frame.covered[i] && !saturated(frame.peak[i]) && !saturated(self.peak[i])
                        {
                            both += 1;
                            frame_sum += luminance(frame.rgb[i]) / exposure;
                            reference_sum += luminance(self.rgb[i]);
                        }
                    }
                }
                let mut agreement = 1.0f32;
                if both >= MIN_CELL_SAMPLES {
                    let n = both as f32;
                    let (frame_mean, reference_mean) = (frame_sum / n, reference_sum / n);
                    let variance = noise.variance(frame_mean, exposure)
                        + self.noise.variance(reference_mean, 1.0);
                    let tolerance = NOISE_SIGMAS * (variance / n).sqrt()
                        + RELATIVE_TOLERANCE * frame_mean.max(reference_mean).max(0.0);
                    agreement = 1.0
                        - smoothstep(
                            tolerance,
                            2.0 * tolerance,
                            (frame_mean - reference_mean).abs(),
                        );
                }
                agreement
            })
            .collect();
        // Motion rarely stops at a cell edge: spread a rejection into the neighbors, then
        // interpolate between cell centers so the frame fades instead of switching.
        let cells = (0..cells.len())
            .into_par_iter()
            .map(|cell| {
                let (cx, cy) = (cell % cells_x, cell / cells_x);
                let mut minimum = 1.0f32;
                for y in cy.saturating_sub(1)..=(cy + 1).min(cells_y - 1) {
                    for x in cx.saturating_sub(1)..=(cx + 1).min(cells_x - 1) {
                        minimum = minimum.min(cells[y * cells_x + x]);
                    }
                }
                minimum
            })
            .collect();
        Agreement {
            reference: self,
            width,
            cells_x,
            cells_y,
            cells,
        }
    }
}

/// Where a frame agrees with the reference ([`Reference::agreement`]).
struct Agreement<'a> {
    reference: &'a Reference,
    width: usize,
    cells_x: usize,
    cells_y: usize,
    /// Per cell, from 1 (consistent) to 0 (motion).
    cells: Vec<f32>,
}

impl Agreement<'_> {
    /// The frame's camera RGB `value` at pixel `i`, in reference units, interpolated
    /// towards the reference as far as they disagree.
    fn apply(&self, i: usize, value: [f32; 3]) -> [f32; 3] {
        let reference = self.reference.rgb[i];
        let clipped = smoothstep(
            GAIN_SAMPLE_RANGE.end,
            1.0 - ENVELOPE_OFFSET,
            self.reference.peak[i],
        );
        let ratio = luminance(value) / luminance(reference);
        if clipped == 0.0 || !ratio.is_finite() {
            return mix(reference, value, self.cell(i));
        }
        // A clipped reference tells how bright the scene was at least, but not its color.
        // The frame's own color stands in for it, as far as the frame's light reaches.
        let measured = if ratio > 1.0 {
            value.map(|v| v / ratio)
        } else {
            let missing = 1.0 - ratio.max(0.0);
            std::array::from_fn(|c| value[c] + missing * reference[c])
        };
        let darker = smoothstep(RELATIVE_TOLERANCE, 2.0 * RELATIVE_TOLERANCE, 1.0 - ratio);
        mix(
            mix(reference, measured, clipped),
            value,
            self.cell(i) * (1.0 - clipped * darker),
        )
    }

    /// The agreement at pixel `i`, interpolated between the centers of the cells around it.
    fn cell(&self, i: usize) -> f32 {
        let center = |pixel: usize, cells: usize| {
            let position =
                ((pixel as f32 + 0.5) / CELL as f32 - 0.5).clamp(0.0, (cells - 1) as f32);
            let low = position.floor() as usize;
            (low, (low + 1).min(cells - 1), position - low as f32)
        };
        let (x0, x1, fx) = center(i % self.width, self.cells_x);
        let (y0, y1, fy) = center(i / self.width, self.cells_y);
        let at = |x: usize, y: usize| self.cells[y * self.cells_x + x];
        (1.0 - fy) * ((1.0 - fx) * at(x0, y0) + fx * at(x1, y0))
            + fy * ((1.0 - fx) * at(x0, y1) + fx * at(x1, y1))
    }
}
