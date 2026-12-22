//! Whole rows of a Bayer mosaic resampled at corrected positions.
//!
//! The same samples as [`CfaFootprint`](super::cfa_sampling::CfaFootprint) takes one by one, to
//! the bit, in short passes over [`LANES`] photosites of one colour: positions to samples and
//! weights, the samples read, then their mix. The passes that compute are free of branches and
//! calls, so the compiler vectorizes them; a sensor's worth of samples takes about a quarter of
//! the time.

use crate::pipeline::{cfa_rgb_channel, LoadedRaw};

/// Photosites per pass.
const LANES: usize = 64;

/// The mosaic of a RAW whose CFA repeats every two photosites both ways, so the photosites two
/// apart along either axis share their colour.
pub(super) struct BayerRows<'a> {
    pixels: &'a [u16],
    width: usize,
    /// The colour channel, in RGB, of the photosites at `[y & 1][x & 1]`.
    channels: [[usize; 2]; 2],
    columns: [Lattice; 2],
    rows: [Lattice; 2],
}

/// The photosites of one colour along an axis: every second one from `first`, 0 or 1.
#[derive(Clone, Copy)]
struct Lattice {
    first: f32,
    /// Steps of two photosites from the first to the last.
    steps: i32,
}

impl Lattice {
    fn new(first: usize, extent: usize) -> Self {
        Self {
            first: first as f32,
            steps: ((extent - 1 - first) / 2) as i32,
        }
    }

    /// The step at or below `coordinate`, whether there is one above it (1, or 0 at the end),
    /// and the weight of that one.
    #[inline(always)]
    fn locate(self, coordinate: f32) -> (i32, i32, f32) {
        // The coordinate is finite and clamped to the lattice, so truncating rounds down.
        let step = ((coordinate - self.first) * 0.5).clamp(0.0, self.steps as f32) as i32;
        let above = i32::from(step < self.steps);
        let lower = self.first + (step * 2) as f32;
        let mix = ((coordinate - lower) * 0.5).clamp(0.0, 1.0) * above as f32;
        (step, above, mix)
    }
}

impl<'a> BayerRows<'a> {
    /// `None` for a mosaic narrower or lower than one repeat of the CFA.
    pub(super) fn new(raw: &'a LoadedRaw) -> Option<Self> {
        let [width, height] = [raw.width as usize, raw.height as usize];
        let pixels = &raw.raw_pixels[..];
        // `resample_phase` counts samples in `i32`, which vectorizes better.
        let fits = i32::try_from(pixels.len()).is_ok() && pixels.len() == width * height;
        (fits && width >= 2 && height >= 2).then(|| Self {
            pixels,
            width,
            channels: [0, 1].map(|y| [0, 1].map(|x| cfa_rgb_channel(*raw.color_indices.at(x, y)))),
            columns: [0, 1].map(|first| Lattice::new(first, width)),
            rows: [0, 1].map(|first| Lattice::new(first, height)),
        })
    }

    /// Resamples row `y` into `output` at `coordinates`, `[x, y]` pairs of R, G and B per
    /// photosite. Returns false, with the row unfinished, when a position is not finite.
    pub(super) fn resample(&self, y: usize, coordinates: &[f32], output: &mut [u16]) -> bool {
        (0..2).all(|phase| self.resample_phase(y, phase, coordinates, output))
    }

    /// The photosites of row `y` at columns `phase`, `phase + 2` and so on.
    fn resample_phase(
        &self,
        y: usize,
        phase: usize,
        coordinates: &[f32],
        output: &mut [u16],
    ) -> bool {
        let pair = self.channels[y & 1][phase] * 2 + phase * 6;
        let (columns, rows) = (self.columns[phase], self.rows[y & 1]);
        let width = self.width as i32;
        let first = (y & 1) as i32 * width + phase as i32;
        for (coordinates, output) in coordinates
            .chunks(LANES * 12)
            .zip(output.chunks_mut(LANES * 2))
        {
            let len = (output.len() - phase).div_ceil(2);
            let (mut xs, mut ys) = ([0.0f32; LANES], [0.0f32; LANES]);
            // A row of odd width ends in a pass that may lack the second phase.
            let positions = coordinates.get(pair..).unwrap_or_default().chunks(12);
            for (at, (x, y)) in positions.zip(xs.iter_mut().zip(&mut ys)) {
                [*x, *y] = [at[0], at[1]];
            }
            // Infinity or NaN times zero is NaN, which nothing equals.
            let finite = xs.iter().zip(&ys).fold(true, |all, (x, y)| {
                all & (x * 0.0 == 0.0) & (y * 0.0 == 0.0)
            });
            if !finite {
                return false;
            }

            let mut corner = [0i32; LANES];
            let (mut right, mut below) = ([0i32; LANES], [0i32; LANES]);
            let (mut across, mut down) = ([0.0f32; LANES], [0.0f32; LANES]);
            for lane in 0..LANES {
                let (column, one_right, mix) = columns.locate(xs[lane]);
                right[lane] = one_right * 2;
                across[lane] = mix;
                let (row, one_below, mix) = rows.locate(ys[lane]);
                below[lane] = one_below * 2 * width;
                down[lane] = mix;
                corner[lane] = first + row * 2 * width + column * 2;
            }

            let mut taps = [[0.0f32; LANES]; 4];
            for lane in 0..len {
                let corner = corner[lane] as usize;
                let (right, below) = (right[lane] as usize, below[lane] as usize);
                for (tap, index) in taps.iter_mut().zip([
                    corner,
                    corner + right,
                    corner + below,
                    corner + below + right,
                ]) {
                    tap[lane] = f32::from(self.pixels[index]);
                }
            }

            let mut mixed = [0i32; LANES];
            let [a, b, c, d] = &taps;
            for lane in 0..LANES {
                let upper = a[lane] + (b[lane] - a[lane]) * across[lane];
                let lower = c[lane] + (d[lane] - c[lane]) * across[lane];
                let value = upper + (lower - upper) * down[lane];
                // Rounds to nearest, halves up, as `f32::round` does for the samples, none
                // of which is negative.
                let whole = value as i32;
                mixed[lane] = whole + i32::from(value - whole as f32 >= 0.5);
            }
            for (output, mixed) in output[phase..].iter_mut().step_by(2).zip(&mixed[..len]) {
                *output = (*mixed).clamp(0, i32::from(u16::MAX)) as u16;
            }
        }
        true
    }
}
