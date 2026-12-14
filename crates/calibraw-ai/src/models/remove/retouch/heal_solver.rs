// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from GIMP 3.0.4 app/paint/gimpheal.c.
// Copyright the GIMP contributors.
// Copyright (C) 2026 CalibRaw contributors (Rust adaptation).

//! Heal's Laplace solver. Dabs under `MULTIGRID_MIN_EDGE` pixels use GIMP
//! 3.0.4 `app/paint/gimpheal.c`'s red-black successive over-relaxation,
//! reorganised so a dab solves in parallel and in SIMD lanes; larger dabs
//! use [`multigrid`], which reaches the same solution in far fewer sweeps.
//!
//! The SOR result is bit-identical to running GIMP's loop pixel by pixel:
//!
//! - A half-sweep updates the pixels of one checkerboard colour from the
//!   other colour's values only, so the order it visits them in changes
//!   nothing. Each colour is stored compacted, which lets a half-sweep run
//!   row bands in parallel and whole rows in SIMD lanes.
//! - Each pixel keeps GIMP's arithmetic and operation order: the neighbour
//!   sum starts at `+0.0` and adds left, right, up and down, and the
//!   residual is `degree · w · value − w · sum`. A neighbour outside the dab
//!   reads a padding `+0.0`, which leaves the sum unchanged: a sum that
//!   starts at `+0.0` is never `-0.0`.
//! - GIMP stops once the sequential `f32` sum of squared residuals falls
//!   below its threshold. That sum is estimated in parallel in `f64`, and
//!   the sequential sum is replayed only when the estimate lies within its
//!   rounding error bound of the threshold.

use crate::models::remove::ensure_not_cancelled;
use anyhow::Result;
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

mod multigrid;

/// Tolerated total deviation from smoothness: 0.1 code values at 8 bits.
const EPSILON: f32 = 0.1 / 255.0;
const MAX_ITERATIONS: usize = 500;
/// Dabs smaller than this many pixels solve on the calling thread, where a
/// parallel half-sweep costs more to dispatch than it saves.
const PARALLEL_MIN_PIXELS: usize = 112 * 112;
/// Row bands per worker thread in a parallel half-sweep.
const BANDS_PER_THREAD: usize = 4;

/// Dabs whose shorter edge reaches this many pixels solve with
/// [`multigrid`]: from there it is faster than the SOR loop, which on such
/// dabs also stops short of convergence. Smaller dabs keep GIMP's loop and
/// its exact results.
const MULTIGRID_MIN_EDGE: usize = 256;

/// Solves the Laplace equation inside `mask`, in place, with the pixels
/// outside it as fixed boundary values.
///
/// `pixels` holds `width × height` interleaved RGB values; `mask` holds one
/// entry per pixel.
pub(in crate::models::remove) fn solve_heal_laplace(
    pixels: &mut [f32],
    width: usize,
    height: usize,
    mask: &[bool],
    cancellation: &AtomicBool,
) -> Result<()> {
    anyhow::ensure!(
        pixels.len() >= width * height * 3 && mask.len() == width * height,
        "Heal solver buffers do not match the dab"
    );
    if width.min(height) >= MULTIGRID_MIN_EDGE {
        multigrid::solve(pixels, width, height, mask, cancellation)
    } else {
        gimp_heal_laplace_loop(pixels, width, height, mask, cancellation)
    }
}

/// GIMP's red-black SOR, run to its own stopping rule.
fn gimp_heal_laplace_loop(
    pixels: &mut [f32],
    width: usize,
    height: usize,
    mask: &[bool],
    cancellation: &AtomicBool,
) -> Result<()> {
    let nmask = mask.iter().filter(|value| **value).count();
    if nmask == 0 {
        return Ok(());
    }
    let relaxation = 2.0 - 1.0 / (0.1575 * (nmask as f32).sqrt() + 0.8);
    let w = relaxation * 0.25;
    let threshold = EPSILON * EPSILON * w * w;
    let mut grid = Checkerboard::new(pixels, width, height, mask, w);
    let parallel = width * height >= PARALLEL_MIN_PIXELS;
    for iteration in 0..MAX_ITERATIONS {
        if iteration % 8 == 0 {
            ensure_not_cancelled(cancellation)?;
        }
        let estimate = grid.relax(Colour::Even, w, parallel) + grid.relax(Colour::Odd, w, parallel);
        if grid.converged(estimate, threshold) {
            break;
        }
    }
    grid.write_back(pixels);
    Ok(())
}

/// A checkerboard colour: the pixels with `(x + y) % 2` equal to it, which
/// GIMP's loop relaxes in this order.
#[derive(Clone, Copy)]
enum Colour {
    Even = 0,
    Odd = 1,
}

/// One colour's pixels, compacted along rows: element `k` of row `y` is
/// pixel `x = 2k + ((y + colour) % 2)`. Rows and columns are padded by one
/// zero on every side, and slots past a row's last pixel stay zero.
struct ColourPlane {
    /// RGB values in padded rows of three channel planes: row `r`, channel
    /// `c`, slot `j` at `(r · 3 + c) · padded_width + j`.
    values: Vec<f32>,
    /// All ones where the pixel is relaxed, zero elsewhere; a bitwise select
    /// keeps the row loop free of branches. Padded like one channel plane.
    keep: Vec<u32>,
    /// `degree · w` for each pixel, where degree counts its neighbours inside
    /// the dab. Padded like one channel plane.
    degree_w: Vec<f32>,
    /// Squared residuals of the latest half-sweep, unpadded: row `y`,
    /// channel `c`, element `k` at `(y · 3 + c) · half_width + k`. Zero where
    /// a pixel is not relaxed.
    squared: Vec<f32>,
}

struct Checkerboard {
    width: usize,
    height: usize,
    /// Slots per compacted row, `⌈width / 2⌉`.
    half_width: usize,
    /// `half_width` plus a padding slot on each side.
    padded_width: usize,
    planes: [ColourPlane; 2],
}

/// The slices one compacted row is relaxed from.
struct RowInputs<'a> {
    keep: &'a [u32],
    degree_w: &'a [f32],
    left: &'a [f32],
    right: &'a [f32],
    up: &'a [f32],
    down: &'a [f32],
}

impl Checkerboard {
    fn new(pixels: &[f32], width: usize, height: usize, mask: &[bool], w: f32) -> Self {
        let half_width = width.div_ceil(2);
        let padded_width = half_width + 2;
        let plane = |colour: usize| {
            let mut plane = ColourPlane {
                values: vec![0.0; (height + 2) * 3 * padded_width],
                keep: vec![0; (height + 2) * padded_width],
                degree_w: vec![0.0; (height + 2) * padded_width],
                squared: vec![0.0; height * 3 * half_width],
            };
            for y in 0..height {
                let first_x = (y & 1) ^ colour;
                for (k, x) in (first_x..width).step_by(2).enumerate() {
                    let pixel = y * width + x;
                    let slot = (y + 1) * padded_width + k + 1;
                    for channel in 0..3 {
                        plane.values[((y + 1) * 3 + channel) * padded_width + k + 1] =
                            pixels[pixel * 3 + channel];
                    }
                    plane.keep[slot] = if mask[pixel] { u32::MAX } else { 0 };
                    let degree = 4
                        - usize::from(x == 0)
                        - usize::from(x + 1 == width)
                        - usize::from(y == 0)
                        - usize::from(y + 1 == height);
                    plane.degree_w[slot] = degree as f32 * w;
                }
            }
            plane
        };
        Self {
            width,
            height,
            half_width,
            padded_width,
            planes: [plane(0), plane(1)],
        }
    }

    /// Relaxes every pixel of `colour` once and returns the sum of its
    /// squared residuals, accurate to `f64` rounding.
    fn relax(&mut self, colour: Colour, w: f32, parallel: bool) -> f64 {
        let (height, half_width, padded_width) = (self.height, self.half_width, self.padded_width);
        let row_stride = 3 * padded_width;
        let [even, odd] = &mut self.planes;
        let (current, other) = match colour {
            Colour::Even => (even, &*odd),
            Colour::Odd => (odd, &*even),
        };
        let ColourPlane {
            values,
            keep,
            degree_w,
            squared,
        } = current;
        let (keep, degree_w, other) = (&*keep, &*degree_w, &other.values);
        let band_rows = if parallel {
            (height / (BANDS_PER_THREAD * rayon::current_num_threads())).max(4)
        } else {
            height
        };
        let relax_band = |(band, (rows, squared)): (usize, (&mut [f32], &mut [f32]))| {
            let mut sum = 0.0;
            let rows = rows.chunks_exact_mut(row_stride);
            for (offset, (row, squared)) in rows
                .zip(squared.chunks_exact_mut(3 * half_width))
                .enumerate()
            {
                let y = band * band_rows + offset;
                // Offset of the first pixel's left neighbour among the other
                // colour's padded slots, 0 or 1.
                let shift = (y & 1) ^ colour as usize;
                let slot = (y + 1) * padded_width + 1;
                let keep = &keep[slot..slot + half_width];
                let degree_w = &degree_w[slot..slot + half_width];
                let channels = row.chunks_exact_mut(padded_width);
                for (channel, (values, squared)) in channels
                    .zip(squared.chunks_exact_mut(half_width))
                    .enumerate()
                {
                    let other_row = |r: usize, first: usize| {
                        let start = (r * 3 + channel) * padded_width + first;
                        &other[start..start + half_width]
                    };
                    let inputs = RowInputs {
                        keep,
                        degree_w,
                        left: other_row(y + 1, shift),
                        right: other_row(y + 1, shift + 1),
                        up: other_row(y, 1),
                        down: other_row(y + 2, 1),
                    };
                    relax_row(&mut values[1..=half_width], squared, &inputs, w);
                    sum += lane_sum(squared);
                }
            }
            sum
        };
        let rows = &mut values[row_stride..(height + 1) * row_stride];
        let (band_values, band_squared) = (band_rows * row_stride, band_rows * 3 * half_width);
        if parallel {
            rows.par_chunks_mut(band_values)
                .zip(squared.par_chunks_mut(band_squared))
                .enumerate()
                .map(relax_band)
                .sum()
        } else {
            rows.chunks_mut(band_values)
                .zip(squared.chunks_mut(band_squared))
                .enumerate()
                .map(relax_band)
                .sum()
        }
    }

    /// GIMP's stop test, `sequential f32 sum < threshold`, decided from the
    /// `f64` estimate of the sum where its error bound allows.
    fn converged(&self, estimate: f64, threshold: f32) -> bool {
        // A sequential f32 sum of n non-negative terms lies within
        // γ = n·u / (1 − n·u) of the exact sum (u = 2⁻²⁴). The slack covers
        // the f64 estimate's own rounding.
        let terms = (2 * self.height * 3 * self.half_width) as f64;
        let nu = terms * f64::from(f32::EPSILON) / 2.0;
        if nu < 0.5 {
            let margin = nu / (1.0 - nu) + 2e-6;
            let threshold = f64::from(threshold);
            if estimate * (1.0 - margin) >= threshold {
                return false;
            }
            if estimate * (1.0 + margin) < threshold {
                return true;
            }
        }
        // GIMP's order: colour, row, pixel, channel. Pixels that are not
        // relaxed hold +0.0, which leaves the sum unchanged.
        let mut error = 0.0f32;
        for plane in &self.planes {
            for row in plane.squared.chunks_exact(3 * self.half_width) {
                for k in 0..self.half_width {
                    for channel in 0..3 {
                        error += row[channel * self.half_width + k];
                    }
                }
            }
        }
        error < threshold
    }

    fn write_back(&self, pixels: &mut [f32]) {
        for (colour, plane) in self.planes.iter().enumerate() {
            for y in 0..self.height {
                let first_x = (y & 1) ^ colour;
                for (k, x) in (first_x..self.width).step_by(2).enumerate() {
                    for channel in 0..3 {
                        pixels[(y * self.width + x) * 3 + channel] =
                            plane.values[((y + 1) * 3 + channel) * self.padded_width + k + 1];
                    }
                }
            }
        }
    }
}

/// Relaxes one channel of one compacted row. Every slice has `values`'
/// length, which lets the loop run in SIMD lanes without bounds checks.
fn relax_row(values: &mut [f32], squared: &mut [f32], inputs: &RowInputs<'_>, w: f32) {
    let len = values.len();
    let squared = &mut squared[..len];
    let keep = &inputs.keep[..len];
    let degree_w = &inputs.degree_w[..len];
    let (left, right) = (&inputs.left[..len], &inputs.right[..len]);
    let (up, down) = (&inputs.up[..len], &inputs.down[..len]);
    for i in 0..len {
        let mut neighbors = 0.0f32;
        neighbors += left[i];
        neighbors += right[i];
        neighbors += up[i];
        neighbors += down[i];
        let value = values[i];
        let residual = degree_w[i] * value - w * neighbors;
        let keep = keep[i];
        values[i] =
            f32::from_bits(((value - residual).to_bits() & keep) | (value.to_bits() & !keep));
        squared[i] = f32::from_bits((residual * residual).to_bits() & keep);
    }
}

/// Sum of `values` in independent `f64` lanes, so the additions do not wait
/// on one another.
fn lane_sum(values: &[f32]) -> f64 {
    let mut lanes = [0.0f64; 8];
    let chunks = values.chunks_exact(lanes.len());
    let rest: f64 = chunks
        .remainder()
        .iter()
        .map(|value| f64::from(*value))
        .sum();
    for chunk in chunks {
        for (lane, value) in lanes.iter_mut().zip(chunk) {
            *lane += f64::from(*value);
        }
    }
    lanes.iter().sum::<f64>() + rest
}
