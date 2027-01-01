//! Stacks a burst or a tripod sequence into one exposure, in linear, unbalanced camera RGB:
//! the average, which smooths what moves as one long exposure does, or the brightest value,
//! which keeps what shines only for a moment, such as star trails and passing lights.
//!
//! Frames are weighed by the light they collected, so the average is what one exposure as
//! long as all of them records, at the brightness of the first frame.
//!
//! The brightest of many noisy samples is brighter than the scene: by 1.5 standard
//! deviations on average for 10 frames and by 2.5 for 100. So the average is kept where the
//! brightest value lies no further above it than noise takes it, and gives way to it from
//! there on ([`shrink`]). One pixel does not decide that alone: noise differs from pixel to
//! pixel, and a trail or a light is wider than one. The noise is measured from the frames
//! themselves ([`MeasuredNoise`]), so it includes what the develop, its noise reduction and the
//! vignetting correction made of the sensor's.

use super::alignment::{warp, Alignment};
use super::hdr::{luminance, mix, PhotoExposure};
use super::noise::coprime_stride;
use super::raw_loader::validate_raw_dimensions;
use anyhow::{ensure, Result};
use rayon::prelude::*;

/// What a stack shows of its frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StackBlend {
    /// The light-weighted average.
    #[default]
    Average,
    /// The brightest value, and the average where noise explains the difference.
    Brightest,
}

/// One developed frame of a stack.
pub struct StackFrame<'a> {
    /// Black-subtracted, white-normalized camera RGB without white balance, row-major.
    pub rgb: &'a [f32],
    /// Relative to the reference.
    pub exposure: PhotoExposure,
    /// Maps the reference grid onto this frame.
    pub alignment: Alignment,
}

/// A streaming accumulator: one frame is resident at a time, and memory does not grow with
/// their number. The first frame is the reference the others are aligned to and must cover
/// the whole grid.
pub struct ExposureStack {
    width: usize,
    height: usize,
    average: Vec<WeightedSum>,
    /// What [`StackBlend::Brightest`] keeps besides the average.
    brightest: Option<Brightest>,
    frames: usize,
}

#[derive(Clone, Copy, Default)]
struct WeightedSum {
    /// Camera RGB in reference units, weighted by light.
    sum: [f32; 3],
    light: f32,
}

struct Brightest {
    /// Per pixel, the camera RGB of the frame with the highest luminance, in reference
    /// units. All three channels come from one frame, so colours stay as shot.
    rgb: Vec<[f32; 3]>,
    noise: MeasuredNoise,
}

impl ExposureStack {
    pub fn new(width: u32, height: u32, blend: StackBlend) -> Result<Self> {
        let count = validate_raw_dimensions(width, height)?;
        let (width, height) = (width as usize, height as usize);
        Ok(Self {
            width,
            height,
            average: vec![WeightedSum::default(); count],
            brightest: (blend == StackBlend::Brightest).then(|| Brightest {
                rgb: vec![[f32::NEG_INFINITY; 3]; count],
                noise: MeasuredNoise::new(width, height),
            }),
            frames: 0,
        })
    }

    pub fn add(&mut self, frame: StackFrame) -> Result<()> {
        ensure!(
            frame.rgb.len() == self.average.len() * 3,
            "Stack frame dimensions do not match"
        );
        let PhotoExposure { exposure, light } = frame.exposure;
        ensure!(
            [exposure, light].iter().all(|v| v.is_finite() && *v > 0.0),
            "Invalid relative exposure in a stack"
        );
        ensure!(frame.alignment.is_finite(), "Invalid stack alignment");
        ensure!(
            self.frames > 0 || frame.alignment == Alignment::default(),
            "The reference frame of a stack cannot be warped"
        );
        ensure!(
            frame.rgb.par_iter().all(|v| v.is_finite()),
            "Stack source contains NaN or infinity"
        );
        // Frames from a tripod are read in place.
        let warped = (frame.alignment != Alignment::default())
            .then(|| warp(self.width, self.height, frame.rgb, frame.alignment, None));
        let scale = 1.0 / exposure;
        // The frame's pixel `i` in reference units, `None` outside the frame.
        let value = |i: usize| -> Option<[f32; 3]> {
            let rgb = match &warped {
                Some(warped) => warped.covered[i].then(|| warped.rgb[i])?,
                None => [frame.rgb[i * 3], frame.rgb[i * 3 + 1], frame.rgb[i * 3 + 2]],
            };
            Some(rgb.map(|v| v * scale))
        };
        self.average
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, average)| {
                if let Some(value) = value(i) {
                    for (sum, value) in average.sum.iter_mut().zip(value) {
                        *sum += light * value;
                    }
                    average.light += light;
                }
            });
        if let Some(brightest) = &mut self.brightest {
            brightest
                .rgb
                .par_iter_mut()
                .enumerate()
                .for_each(|(i, brightest)| {
                    if let Some(value) = value(i) {
                        if luminance(value) > luminance(*brightest) {
                            *brightest = value;
                        }
                    }
                });
            brightest
                .noise
                .add(|i| value(i).map_or(f32::NAN, luminance));
        }
        self.frames += 1;
        Ok(())
    }

    /// The stack's camera RGB in reference units.
    pub fn finish(self) -> Result<Vec<f32>> {
        ensure!(self.frames > 0, "The stack is empty");
        let average = |i: usize| {
            let WeightedSum { sum, light } = self.average[i];
            sum.map(|sum| sum / light)
        };
        let rgb: Vec<f32> = match &self.brightest {
            None => (0..self.average.len())
                .into_par_iter()
                .flat_map_iter(&average)
                .collect(),
            Some(Brightest { rgb, noise }) => {
                let noise = noise.deviations();
                let reach = noise_reach(self.frames);
                // How far the brightest value lies above the average, in standard deviations
                // of the noise.
                let excess: Vec<f32> = rgb
                    .par_iter()
                    .enumerate()
                    .map(|(i, &brightest)| {
                        let level = luminance(average(i));
                        let deviation = noise.at(level).max(f32::MIN_POSITIVE);
                        ((luminance(brightest) - level) / deviation).min(f32::MAX)
                    })
                    .collect();
                rgb.par_iter()
                    .enumerate()
                    .flat_map_iter(|(i, &brightest)| {
                        let own = excess[i];
                        let shared = own.min(third_highest_around(&excess, self.width, i));
                        let kept = shrink(shared, reach);
                        let share = if kept > 0.0 { kept / own } else { 0.0 };
                        mix(average(i), brightest, share)
                    })
                    .collect()
            }
        };
        ensure!(
            rgb.par_iter().all(|v| v.is_finite()),
            "The stack exceeded floating-point range"
        );
        Ok(rgb)
    }
}

/// The third highest of the 3×3 pixels around pixel `i` of an image `width` pixels wide:
/// high on a line or an edge, where its neighbours are too, and not on a single outlier.
fn third_highest_around(image: &[f32], width: usize, i: usize) -> f32 {
    let (x, y) = (i % width, i / width);
    let columns = x.saturating_sub(1)..(x + 2).min(width);
    let mut highest = [f32::NEG_INFINITY; 3];
    for row in y.saturating_sub(1)..(y + 2).min(image.len() / width) {
        for &value in &image[row * width..][columns.clone()] {
            if value > highest[2] {
                highest[2] = value;
                highest.sort_unstable_by(|a, b| b.total_cmp(a));
            }
        }
    }
    highest[2]
}

/// From this many times the noise's reach on, an excess counts in full.
const FULL_EXCESS: f32 = 3.0;

/// What an excess over the average keeps (firm shrinkage, Gao and Bruce, "WaveShrink with
/// firm shrinkage", Statistica Sinica 7, 1997): nothing up to `reach`, everything from
/// [`FULL_EXCESS`] times that, and a linear rise between them, which is gentle enough not
/// to turn noise into blotches where a stack changes from the average to the brightest.
///
/// In a simulation of demosaiced Bayer noise with one outlier in 1000 photosites, the
/// excess over the average of a dark sky varies by 0.15 standard deviations instead of 0.69
/// for 10 frames and by 0.25 instead of 0.84 for 30, and trails of three standard
/// deviations stand out from it as they did (2.5 for 2.7, and 2.8 for 2.8).
fn shrink(excess: f32, reach: f32) -> f32 {
    if excess >= FULL_EXCESS * reach {
        excess
    } else {
        (excess - reach).max(0.0) * FULL_EXCESS / (FULL_EXCESS - 1.0)
    }
}

/// How many standard deviations noise lifts the brightest of `frames` samples of one normal
/// distribution above its mean, or further, in one pixel of ten: the `t` with
/// `1 − Φ(t)^frames = 0.1`.
fn noise_reach(frames: usize) -> f32 {
    const SHARE: f64 = 0.1;
    const STEP: f64 = 1e-3;
    let tail = 1.0 - (1.0 - SHARE).powf(1.0 / frames as f64);
    let density = |t: f64| (-0.5 * t * t).exp() / std::f64::consts::TAU.sqrt();
    // The normal distribution's upper tail, summed inwards until it holds `tail`.
    let (mut t, mut area) = (10.0, 0.0);
    while area < tail && t > 0.0 {
        area += STEP * density(t - 0.5 * STEP);
        t -= STEP;
    }
    t as f32
}

/// The noise of a frame's luminance by brightness, measured from how frames that follow
/// each other differ. What a static scene shows cancels out. Motion and changing light
/// touch few of the places of one brightness, or few of the frames, and medians over both
/// leave them out.
struct MeasuredNoise {
    /// The places the frames are compared at, by pixel index.
    places: Vec<usize>,
    /// The frame before, in luminance at each place and [`PAIR_DISTANCE`] to its right; NaN
    /// where it has none.
    previous: Vec<[f32; 2]>,
    /// By [`level_of`], the standard deviation every pair of frames measured.
    measured: Vec<Vec<f32>>,
}

/// Places the frames are compared at, at most about.
const NOISE_PLACES: usize = 1 << 20;
/// Pixels between the two whose change is compared, so light that changes smoothly, as
/// under a passing cloud, does not read as noise. Two apart, demosaiced pixels are nearly
/// independent.
const PAIR_DISTANCE: usize = 2;
/// Places of one brightness a measurement needs.
const MIN_LEVEL_PLACES: usize = 500;
/// Brightness is told apart in half stops, from 2⁻¹⁶ of white to twice white.
const LEVELS: usize = 2 * 17 + 1;
/// The median distance of a normal distribution from its mean, in standard deviations.
const MEDIAN_DEVIATION: f32 = 0.674_49;

/// `luminance` in half stops above 2⁻¹⁶ of white, limited to the [`LEVELS`].
fn level_of(luminance: f32) -> f32 {
    let level = 2.0 * (luminance.max(f32::MIN_POSITIVE).log2() + 16.0);
    level.clamp(0.0, (LEVELS - 1) as f32)
}

impl MeasuredNoise {
    fn new(width: usize, height: usize) -> Self {
        // Demosaicing leaves each colour of photosites its own noise, so the places take
        // turns on all of them: a Bayer pattern repeats every 2 pixels, X-Trans every 6.
        let stride = (width * height / NOISE_PLACES).isqrt().max(1);
        let stride = coprime_stride(stride as u32, 6) as usize;
        let places = (0..height)
            .step_by(stride)
            .flat_map(|y| {
                (0..width.saturating_sub(PAIR_DISTANCE))
                    .step_by(stride)
                    .map(move |x| y * width + x)
            })
            .collect();
        Self {
            places,
            previous: Vec::new(),
            measured: vec![Vec::new(); LEVELS],
        }
    }

    /// Compares the next frame, whose pixel `i` has `luminance(i)`, NaN outside the frame.
    fn add(&mut self, luminance: impl Fn(usize) -> f32 + Sync) {
        let current: Vec<[f32; 2]> = self
            .places
            .par_iter()
            .map(|&i| [luminance(i), luminance(i + PAIR_DISTANCE)])
            .collect();
        let mut changes = vec![Vec::new(); LEVELS];
        for (before, now) in self.previous.iter().zip(&current) {
            let change = (now[0] - before[0]) - (now[1] - before[1]);
            if change.is_finite() {
                let mean = 0.25 * (now[0] + before[0] + now[1] + before[1]);
                changes[level_of(mean).round() as usize].push(change.abs());
            }
        }
        for (measured, mut changes) in self.measured.iter_mut().zip(changes) {
            if changes.len() >= MIN_LEVEL_PLACES {
                // A change sums the noise of four samples.
                measured.push(median(&mut changes) / (MEDIAN_DEVIATION * 2.0));
            }
        }
        self.previous = current;
    }

    fn deviations(&self) -> NoiseLevels {
        let mut deviations: Vec<Option<f32>> = self
            .measured
            .iter()
            .map(|pairs| (!pairs.is_empty()).then(|| median(&mut pairs.clone())))
            .collect();
        // Brighter than any measured level, shot noise grows with the square root of the
        // light; darker, the noise is at most that of the darkest measured one.
        for level in 1..LEVELS {
            if deviations[level].is_none() {
                deviations[level] = deviations[level - 1].map(|below| below * 2f32.powf(0.25));
            }
        }
        for level in (0..LEVELS - 1).rev() {
            deviations[level] = deviations[level].or(deviations[level + 1]);
        }
        NoiseLevels(
            deviations
                .into_iter()
                .map(|deviation| deviation.unwrap_or(0.0))
                .collect(),
        )
    }
}

/// The standard deviation of a frame's luminance by [`level_of`]; 0 where the frames were
/// too few or too small to measure it.
struct NoiseLevels(Vec<f32>);

impl NoiseLevels {
    fn at(&self, luminance: f32) -> f32 {
        let level = level_of(luminance);
        let below = level.floor() as usize;
        let above = (below + 1).min(LEVELS - 1);
        let share = level - below as f32;
        (1.0 - share) * self.0[below] + share * self.0[above]
    }
}

/// The median of `values`, which it reorders; they are finite and not empty.
fn median(values: &mut [f32]) -> f32 {
    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f32::total_cmp).1
}
