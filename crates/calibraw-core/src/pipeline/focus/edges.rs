//! The sharp edges of a picture, to be drawn over it as lines, which cameras
//! call focus peaking.
//!
//! An edge is as strong as the part of the difference between two neighbouring
//! pixels that a blur removes, which is what [`SharpnessMap`] sums per cell. So a
//! soft edge is weak however high its contrast. Noise is strong too, so an edge
//! counts by how far it exceeds the noise of parts as bright as it is.

use super::sharpness::{removed_by_blur, share_value, LumaPlane, BLUR_RADIUS, BLUR_TAPS};
use super::SharpnessMap;
use rayon::prelude::*;
use std::ops::Range;

/// The sharpness of a cell from which on its edges show, and at which they show
/// fully. Half the cells of a sharply focused subject lie above the second,
/// and what is out of focus lies below the first.
const SHARP_FROM: f32 = 0.30;
const SHARP_FULL: f32 = 0.55;
/// The least strength of an edge that is drawn, in luma code values.
const LEAST_STRENGTH: f32 = 10.0;
/// A photo full of detail shows its strongest edges only, which cover this
/// share of it, or nothing of it would be left to see.
const COVERED_SHARE: f32 = 0.06;
/// The share of the limit at which a line begins to show; it shows fully at
/// twice that. The ramp between smooths it.
const FAINTEST: f32 = 0.75;
/// How far a line one pixel wide is kept from fading as the picture is
/// reduced, as a factor of the reduction.
const KEPT_REDUCTION: f32 = 4.0;
/// One pixel in this many is looked at to find the strongest.
const SAMPLE_STRIDE: usize = 97;
/// How many times the mean square of the noise around it an edge must exceed.
/// The squares of the differences along both axes, added, exceed their mean ten
/// times once in e^10, about 20,000, pixels of Gaussian noise: their sum is
/// distributed exponentially where the two are independent.
const NOISE_MARGIN: f32 = 10.0;
/// Levels of brightness whose noise is told apart: a sensor's noise, and what
/// the encoding makes of it, depends on the brightness.
const NOISE_LEVELS: usize = 16;
/// Edge of the blocks the noise is measured in, in pixels of the largest size.
const NOISE_BLOCK: usize = 8;
/// The share of the blocks of a level taken to show nothing but noise, and the
/// least number of blocks that tells.
const QUIET_SHARE: f32 = 0.05;
const LEAST_BLOCKS: usize = 40;
/// No smaller size is made than the one with this long edge.
const LEAST_EDGE: usize = 512;

/// How much of each pixel of a picture its sharp edges cover.
pub struct SharpEdges {
    width: usize,
    height: usize,
    /// Rows of pixels; 255 is all of it.
    coverage: Vec<u8>,
}

impl SharpEdges {
    /// The edges of `plane`, whose cells `map` holds, for drawing at any size:
    /// first with a long edge of `maximum_edge` or that of the plane if that is
    /// shorter, then at half the size each.
    pub(super) fn trace(plane: &LumaPlane, map: &SharpnessMap, maximum_edge: usize) -> Vec<Self> {
        let mut strength = Strength::measure(plane, maximum_edge.max(1));
        let noise = strength.noise();
        let mut sizes = vec![strength.edges(map, &noise)];
        while strength.width.max(strength.height) >= 2 * LEAST_EDGE {
            strength = strength.halved();
            sizes.push(strength.edges(map, &noise));
        }
        sizes
    }

    pub fn size(&self) -> [usize; 2] {
        [self.width, self.height]
    }

    /// Rows of pixels, 255 where an edge covers all of one.
    pub fn coverage(&self) -> &[u8] {
        &self.coverage
    }
}

/// The strength of the edges in a picture reduced from a plane.
struct Strength {
    width: usize,
    height: usize,
    /// Pixels of the plane per pixel along an axis.
    reduction: f32,
    pixels: Vec<Pixel>,
}

/// Means over the pixels of the plane that a pixel of [`Strength`] is reduced
/// from.
#[derive(Clone, Copy, Default)]
struct Pixel {
    /// The square of the strength, both axes together, in code values.
    square: f32,
    luma: f32,
}

impl Pixel {
    fn mean(pixels: impl Iterator<Item = Self>) -> Self {
        let mut sum = Self::default();
        let mut count = 0.0_f32;
        for pixel in pixels {
            sum.square += pixel.square;
            sum.luma += pixel.luma;
            count += 1.0;
        }
        Self {
            square: sum.square / count.max(1.0),
            luma: sum.luma / count.max(1.0),
        }
    }
}

/// The mean square that noise alone gives at each of [`NOISE_LEVELS`] levels of
/// brightness.
struct Noise([f32; NOISE_LEVELS]);

impl Noise {
    /// Interpolated between the middles of the levels.
    fn at(&self, luma: f32) -> f32 {
        let place = luma / 256.0 * NOISE_LEVELS as f32 - 0.5;
        let place = place.clamp(0.0, (NOISE_LEVELS - 1) as f32);
        let level = place as usize;
        let next = (level + 1).min(NOISE_LEVELS - 1);
        self.0[level] + (self.0[next] - self.0[level]) * place.fract()
    }
}

impl Strength {
    fn measure(plane: &LumaPlane, maximum_edge: usize) -> Self {
        let long_edge = plane.width.max(plane.height);
        let edge = maximum_edge.min(long_edge);
        let scaled = |pixels: usize| (pixels * edge / long_edge).max(1);
        let (width, height) = (scaled(plane.width), scaled(plane.height));
        let mut pixels = vec![Pixel::default(); width * height];
        pixels
            .par_chunks_exact_mut(width)
            .enumerate()
            .for_each_init(
                || vec![0.0_f32; plane.width],
                |line, (row, pixels)| {
                    let lines = part(row, height, plane.height);
                    line.fill(0.0);
                    for y in lines.clone() {
                        add_squares(plane, y, line);
                    }
                    for (column, pixel) in pixels.iter_mut().enumerate() {
                        let columns = part(column, width, plane.width);
                        let count = (columns.len() * lines.len()) as f32;
                        let luma: u32 = lines
                            .clone()
                            .flat_map(|y| &plane.samples[y * plane.width..][columns.clone()])
                            .map(|&sample| u32::from(sample))
                            .sum();
                        *pixel = Pixel {
                            square: line[columns].iter().sum::<f32>() / count,
                            luma: luma as f32 / count,
                        };
                    }
                },
            );
        Self {
            width,
            height,
            reduction: plane.width as f32 / width as f32,
            pixels,
        }
    }

    /// The same at half the size.
    fn halved(&self) -> Self {
        let (width, height) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let pixels = (0..width * height)
            .into_par_iter()
            .map(|index| self.mean_of_part([index % width, index / width], [width, height]))
            .collect();
        Self {
            width,
            height,
            reduction: self.reduction * self.width as f32 / width as f32,
            pixels,
        }
    }

    /// The mean over the part at `place` of `count` columns and rows.
    fn mean_of_part(&self, place: [usize; 2], count: [usize; 2]) -> Pixel {
        let columns = part(place[0], count[0], self.width);
        let rows = part(place[1], count[1], self.height);
        Pixel::mean(rows.flat_map(|row| {
            self.pixels[row * self.width..][columns.clone()]
                .iter()
                .copied()
        }))
    }

    /// The noise, from the quietest blocks of each level of brightness. A level
    /// with few blocks takes the noise of the one below it, or above.
    fn noise(&self) -> Noise {
        let count = [self.width, self.height].map(|edge| edge.div_ceil(NOISE_BLOCK));
        let mut levels: [Vec<f32>; NOISE_LEVELS] = Default::default();
        for index in 0..count[0] * count[1] {
            let block = self.mean_of_part([index % count[0], index / count[0]], count);
            let level = (block.luma / 256.0 * NOISE_LEVELS as f32) as usize;
            levels[level.min(NOISE_LEVELS - 1)].push(block.square);
        }
        let mut noise = levels.map(|squares| {
            (squares.len() >= LEAST_BLOCKS).then(|| share_value(squares, QUIET_SHARE))
        });
        let mut known = noise.iter().flatten().next().copied().unwrap_or(0.0);
        Noise(noise.each_mut().map(|level| {
            known = level.unwrap_or(known);
            known
        }))
    }

    fn edges(&self, map: &SharpnessMap, noise: &Noise) -> SharpEdges {
        // A line one pixel wide covers one part in `reduction` of the pixels
        // it is reduced to.
        let kept = self.reduction.clamp(1.0, KEPT_REDUCTION);
        let strength = |index: usize| {
            let middle = [index % self.width, index / self.width].map(|place| place as f32 + 0.5);
            let sharp = map.at([
                middle[0] / self.width as f32,
                middle[1] / self.height as f32,
            ]);
            let share = ((sharp - SHARP_FROM) / (SHARP_FULL - SHARP_FROM)).clamp(0.0, 1.0);
            let pixel = self.pixels[index];
            let square = pixel.square * kept - NOISE_MARGIN * noise.at(pixel.luma);
            square.max(0.0).sqrt() * share
        };
        let samples = (0..self.pixels.len()).step_by(SAMPLE_STRIDE);
        let strongest = share_value(samples.map(strength).collect(), 1.0 - COVERED_SHARE);
        let faintest = strongest.max(LEAST_STRENGTH) * FAINTEST;
        let coverage: Vec<u8> = (0..self.pixels.len())
            .into_par_iter()
            .map(|index| ((strength(index) / faintest - 1.0).clamp(0.0, 1.0) * 255.0) as u8)
            .collect();
        SharpEdges {
            width: self.width,
            height: self.height,
            coverage: without_specks(&coverage, self.width),
        }
    }
}

/// `coverage` without the pixels that no line goes through: those with fewer
/// than two covered ones around them, as noise leaves them.
fn without_specks(coverage: &[u8], width: usize) -> Vec<u8> {
    let height = coverage.len() / width;
    let goes_on = |index: usize| {
        let (x, y) = (index % width, index / width);
        let rows = y.saturating_sub(1)..(y + 2).min(height);
        let columns = x.saturating_sub(1)..(x + 2).min(width);
        // The pixel itself is one of them.
        rows.flat_map(|row| &coverage[row * width..][columns.clone()])
            .filter(|covered| **covered > 0)
            .nth(2)
            .is_some()
    };
    coverage
        .par_iter()
        .enumerate()
        .map(|(index, &covered)| {
            if covered > 0 && goes_on(index) {
                covered
            } else {
                0
            }
        })
        .collect()
}

/// The part of `length` that the place `index` of `count` takes.
fn part(index: usize, count: usize, length: usize) -> Range<usize> {
    index * length / count..(index + 1) * length / count
}

/// Adds the squared strength of the edges of the row `y` of `plane`, along
/// both axes, to `line`. Pixels whose blur would reach past the picture's edge
/// have none.
fn add_squares(plane: &LumaPlane, y: usize, line: &mut [f32]) {
    const AHEAD: usize = BLUR_RADIUS + 1;
    let row = |y: usize| &plane.samples[y * plane.width..][..plane.width];
    let current = row(y);
    if let Some(end) = plane
        .width
        .checked_sub(AHEAD)
        .filter(|end| *end > BLUR_RADIUS)
    {
        add_axis(
            &mut line[BLUR_RADIUS..end],
            &current[BLUR_RADIUS..end],
            &current[BLUR_RADIUS + 1..end + 1],
            &current[BLUR_RADIUS + AHEAD..],
            current,
        );
    }
    if y >= BLUR_RADIUS && y + AHEAD < plane.height {
        add_axis(
            line,
            current,
            row(y + 1),
            row(y + AHEAD),
            row(y - BLUR_RADIUS),
        );
    }
}

#[inline]
fn add_axis(line: &mut [f32], current: &[u8], next: &[u8], ahead: &[u8], behind: &[u8]) {
    let pixels = current.iter().zip(next).zip(ahead.iter().zip(behind));
    for (square, ((&current, &next), (&ahead, &behind))) in line.iter_mut().zip(pixels) {
        let difference = i32::from(current.abs_diff(next));
        let removed = removed_by_blur(difference, ahead, behind) as f32 / BLUR_TAPS as f32;
        *square += removed * removed;
    }
}
