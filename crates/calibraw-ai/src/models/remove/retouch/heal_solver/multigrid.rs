// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 CalibRaw contributors.

//! Full multigrid solver for Heal's Laplace equation on large dabs.
//!
//! GIMP's red-black SOR needs a number of iterations that grows with the
//! dab's diameter, and stops on the total squared update of the dab, a
//! threshold that a large dab reaches only after many more iterations than a
//! small one. Past a few hundred pixels it ends at its iteration limit,
//! unconverged. The author of GIMP's solver notes in `gimpheal.c` that it
//! "could benefit from a multi-grid evaluation of an initial solution before
//! the main iteration loop"; this is that, carried to a full multigrid solve
//! (Numerical Recipes, §19.6, which Georgiev's Healing Brush paper cites for
//! faster methods).
//!
//! It solves the same discrete equation as GIMP's loop: each unknown pixel
//! equals the mean of its neighbours inside the dab, with the pixels outside
//! the mask as fixed boundary values. Only the iteration differs, so the
//! result approaches the same solution, more closely than the SOR loop does
//! on the dabs it is used for.
//!
//! - Levels halve the dab until an edge is `COARSEST_EDGE` pixels. A coarse
//!   pixel is unknown only when its 2×2 children all are, and its value is
//!   the mean of its fixed children where it has any.
//! - The coarsest level is solved first and each finer level starts from
//!   the bilinear interpolation of the coarser solution and takes one
//!   V-cycle. The finest level then repeats V-cycles until its RMS update
//!   falls below `TOLERANCE`.
//! - A V-cycle smooths with red-black Gauss-Seidel, restricts the residual
//!   by summing children, solves the error on the coarser levels, and adds
//!   its bilinear interpolation.

use crate::models::remove::ensure_not_cancelled;
use anyhow::Result;
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

/// Over-relaxation of the red-black Gauss-Seidel smoother.
const SMOOTHING_RELAXATION: f32 = 1.35;
/// Smoothing sweeps before and after each coarse-grid correction.
const SMOOTHING_SWEEPS: usize = 2;
/// Levels stop halving at this edge; the coarsest is solved by smoothing.
const COARSEST_EDGE: usize = 8;
/// The finest level stops once the RMS of the update a Gauss-Seidel step
/// would make, over every unknown value, is below this: about 2.5e-5 of an
/// 8-bit code value. The heal result then lies within a few hundredths of a
/// code value of the exact solution.
const TOLERANCE: f64 = 1e-7;
/// V-cycles on the finest level, at most, after the first.
const MAX_CYCLES: usize = 16;
/// Values per rayon task, so small levels run on few threads.
const TASK_VALUES: usize = 16_384;

/// Solves the Laplace equation inside `mask`, in place, with the pixels
/// outside it as fixed boundary values.
///
/// `pixels` holds `width × height` interleaved RGB values; `mask` holds one
/// entry per pixel.
pub(super) fn solve(
    pixels: &mut [f32],
    width: usize,
    height: usize,
    mask: &[bool],
    cancellation: &AtomicBool,
) -> Result<()> {
    let unknowns = mask.iter().filter(|value| **value).count() * 3;
    if unknowns == 0 {
        return Ok(());
    }
    let mut levels = vec![Level::from_interleaved(pixels, width, height, mask)];
    while let Some(last) = levels.last() {
        if last.width.min(last.height) <= COARSEST_EDGE || !last.mask.contains(&true) {
            break;
        }
        let coarser = last.coarsen();
        levels.push(coarser);
    }

    let coarsest = levels.len() - 1;
    v_cycle(&mut levels[coarsest..]);
    for top in (0..coarsest).rev() {
        ensure_not_cancelled(cancellation)?;
        let (fine, coarser) = levels[top..].split_at_mut(1);
        fine[0].prolongate(&coarser[0], Prolongation::Replace);
        v_cycle(&mut levels[top..]);
    }
    for _ in 0..MAX_CYCLES {
        ensure_not_cancelled(cancellation)?;
        let rms = (levels[0].residual() / unknowns as f64).sqrt();
        if rms < TOLERANCE {
            break;
        }
        v_cycle(&mut levels);
    }
    levels[0].write_unknowns(pixels);
    Ok(())
}

/// One grid of the hierarchy, in three channel planes of `width × height`.
struct Level {
    width: usize,
    height: usize,
    /// Unknown pixels; the others hold fixed boundary values.
    mask: Vec<bool>,
    values: Vec<f32>,
    /// Right-hand side of the error equation; zero on the finest level.
    rhs: Vec<f32>,
    /// Half-sweep output and residual.
    scratch: Vec<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prolongation {
    /// Store the coarse solution as a starting guess.
    Replace,
    /// Add the coarse error as a correction.
    Add,
}

impl Level {
    fn new(width: usize, height: usize, mask: Vec<bool>) -> Self {
        let len = 3 * width * height;
        Self {
            width,
            height,
            mask,
            values: vec![0.0; len],
            rhs: vec![0.0; len],
            scratch: vec![0.0; len],
        }
    }

    fn from_interleaved(pixels: &[f32], width: usize, height: usize, mask: &[bool]) -> Self {
        let mut level = Self::new(width, height, mask.to_vec());
        let plane = level.plane_len();
        level
            .values
            .par_chunks_mut(plane)
            .enumerate()
            .for_each(|(channel, values)| {
                for (index, value) in values.iter_mut().enumerate() {
                    *value = pixels[index * 3 + channel];
                }
            });
        level
    }

    fn write_unknowns(&self, pixels: &mut [f32]) {
        let (width, plane) = (self.width, self.plane_len());
        pixels[..3 * plane]
            .par_chunks_mut(3 * width)
            .enumerate()
            .for_each(|(y, row)| {
                for x in 0..width {
                    let index = y * width + x;
                    if self.mask[index] {
                        for channel in 0..3 {
                            row[x * 3 + channel] = self.values[channel * plane + index];
                        }
                    }
                }
            });
    }

    fn plane_len(&self) -> usize {
        self.width * self.height
    }

    /// The level with half the resolution.
    fn coarsen(&self) -> Self {
        let (fine_width, fine_height, fine_plane) = (self.width, self.height, self.plane_len());
        let (width, height) = (fine_width.div_ceil(2), fine_height.div_ceil(2));
        let mut mask = vec![false; width * height];
        mask.par_chunks_mut(width)
            .with_min_len(rows_per_task(width))
            .enumerate()
            .for_each(|(y, row)| {
                for (x, unknown) in row.iter_mut().enumerate() {
                    *unknown = children(x, y, fine_width, fine_height)
                        .all(|(cx, cy)| self.mask[cy * fine_width + cx]);
                }
            });
        let mut coarse = Self::new(width, height, mask);
        let mask = &coarse.mask;
        coarse
            .values
            .par_chunks_mut(width)
            .with_min_len(rows_per_task(width))
            .enumerate()
            .for_each(|(row, out)| {
                let (channel, y) = (row / height, row % height);
                let fine = &self.values[channel * fine_plane..][..fine_plane];
                for (x, value) in out.iter_mut().enumerate() {
                    let unknown = mask[y * width + x];
                    let (mut sum, mut count) = (0.0, 0.0);
                    for (cx, cy) in children(x, y, fine_width, fine_height) {
                        let index = cy * fine_width + cx;
                        if unknown || !self.mask[index] {
                            sum += fine[index];
                            count += 1.0;
                        }
                    }
                    *value = sum / count;
                }
            });
        coarse
    }

    /// One red-black half-sweep over the unknown pixels of `colour`. It
    /// writes into `scratch` and swaps, so rows update in parallel: a pixel
    /// reads only the other colour, which the half-sweep leaves unchanged.
    fn half_sweep(&mut self, colour: usize) {
        let (width, height, plane) = (self.width, self.height, self.plane_len());
        let (values, mask, rhs) = (&self.values, &self.mask, &self.rhs);
        self.scratch
            .par_chunks_mut(width)
            .with_min_len(rows_per_task(width))
            .enumerate()
            .for_each(|(row, out)| {
                let (channel, y) = (row / height, row % height);
                let values = &values[channel * plane..][..plane];
                let rhs = &rhs[channel * plane..][..plane];
                out.copy_from_slice(&values[y * width..][..width]);
                for x in (((y & 1) ^ colour)..width).step_by(2) {
                    let index = y * width + x;
                    if !mask[index] {
                        continue;
                    }
                    let target = (neighbour_sum(values, x, y, width, height) - rhs[index])
                        / degree(x, y, width, height);
                    out[x] = values[index] + SMOOTHING_RELAXATION * (target - values[index]);
                }
            });
        std::mem::swap(&mut self.values, &mut self.scratch);
    }

    fn smooth(&mut self, sweeps: usize) {
        for _ in 0..sweeps {
            self.half_sweep(0);
            self.half_sweep(1);
        }
    }

    /// Stores the residual `rhs − L·values` in `scratch`, zero at fixed
    /// pixels, and returns the sum of its squares as Gauss-Seidel updates
    /// (each divided by its pixel's degree).
    fn residual(&mut self) -> f64 {
        let (width, height, plane) = (self.width, self.height, self.plane_len());
        let (values, mask, rhs) = (&self.values, &self.mask, &self.rhs);
        self.scratch
            .par_chunks_mut(width)
            .with_min_len(rows_per_task(width))
            .enumerate()
            .map(|(row, out)| {
                let (channel, y) = (row / height, row % height);
                let values = &values[channel * plane..][..plane];
                let rhs = &rhs[channel * plane..][..plane];
                let mut squared = 0.0f64;
                for (x, out) in out.iter_mut().enumerate() {
                    let index = y * width + x;
                    if !mask[index] {
                        *out = 0.0;
                        continue;
                    }
                    let degree = degree(x, y, width, height);
                    let residual = rhs[index]
                        - (neighbour_sum(values, x, y, width, height) - degree * values[index]);
                    *out = residual;
                    squared += f64::from(residual / degree).powi(2);
                }
                squared
            })
            .sum()
    }

    /// Sums the residual in `scratch` over each unknown coarse pixel's
    /// children into `coarse`'s right-hand side. The stencils are unscaled,
    /// so the coarse operator is four times the fine one per unit area,
    /// which the sum of four children matches.
    fn restrict_residual(&self, coarse: &mut Level) {
        let (fine_width, fine_height, fine_plane) = (self.width, self.height, self.plane_len());
        let (width, height) = (coarse.width, coarse.height);
        let mask = &coarse.mask;
        coarse
            .rhs
            .par_chunks_mut(width)
            .with_min_len(rows_per_task(width))
            .enumerate()
            .for_each(|(row, out)| {
                let (channel, y) = (row / height, row % height);
                let residual = &self.scratch[channel * fine_plane..][..fine_plane];
                for (x, out) in out.iter_mut().enumerate() {
                    *out = if mask[y * width + x] {
                        children(x, y, fine_width, fine_height)
                            .map(|(cx, cy)| residual[cy * fine_width + cx])
                            .sum()
                    } else {
                        0.0
                    };
                }
            });
    }

    /// Interpolates `coarse`'s values bilinearly into the unknown pixels.
    fn prolongate(&mut self, coarse: &Level, mode: Prolongation) {
        let (width, height) = (self.width, self.height);
        let (coarse_width, coarse_height, coarse_plane) =
            (coarse.width, coarse.height, coarse.plane_len());
        let mask = &self.mask;
        self.values
            .par_chunks_mut(width)
            .with_min_len(rows_per_task(width))
            .enumerate()
            .for_each(|(row, out)| {
                let (channel, y) = (row / height, row % height);
                let source = &coarse.values[channel * coarse_plane..][..coarse_plane];
                let (y0, y1, ty) = coarse_taps(y, coarse_height);
                for (x, out) in out.iter_mut().enumerate() {
                    if !mask[y * width + x] {
                        continue;
                    }
                    let (x0, x1, tx) = coarse_taps(x, coarse_width);
                    let sample = |cx: usize, cy: usize| source[cy * coarse_width + cx];
                    let top = sample(x0, y0) + (sample(x1, y0) - sample(x0, y0)) * tx;
                    let bottom = sample(x0, y1) + (sample(x1, y1) - sample(x0, y1)) * tx;
                    let value = top + (bottom - top) * ty;
                    *out = match mode {
                        Prolongation::Replace => value,
                        Prolongation::Add => *out + value,
                    };
                }
            });
    }
}

/// A V-cycle on `levels[0]`, the coarser levels solving its error.
fn v_cycle(levels: &mut [Level]) {
    let Some((fine, coarser)) = levels.split_first_mut() else {
        return;
    };
    let Some(coarse) = coarser.first_mut() else {
        // At most `COARSEST_EDGE` pixels on one edge: Gauss-Seidel converges
        // within a few multiples of the longer edge.
        fine.smooth(2 * fine.width.max(fine.height));
        return;
    };
    fine.smooth(SMOOTHING_SWEEPS);
    fine.residual();
    fine.restrict_residual(coarse);
    coarse.values.fill(0.0);
    v_cycle(coarser);
    fine.prolongate(&coarser[0], Prolongation::Add);
    fine.smooth(SMOOTHING_SWEEPS);
}

fn rows_per_task(width: usize) -> usize {
    (TASK_VALUES / width.max(1)).max(1)
}

/// Neighbours of pixel `(x, y)` inside the grid, as in GIMP's loop: an edge
/// of the dab is not a boundary value, it removes the neighbour.
fn degree(x: usize, y: usize, width: usize, height: usize) -> f32 {
    (4 - usize::from(x == 0)
        - usize::from(x + 1 == width)
        - usize::from(y == 0)
        - usize::from(y + 1 == height)) as f32
}

fn neighbour_sum(plane: &[f32], x: usize, y: usize, width: usize, height: usize) -> f32 {
    let index = y * width + x;
    let mut sum = 0.0;
    if x > 0 {
        sum += plane[index - 1];
    }
    if x + 1 < width {
        sum += plane[index + 1];
    }
    if y > 0 {
        sum += plane[index - width];
    }
    if y + 1 < height {
        sum += plane[index + width];
    }
    sum
}

/// The fine pixels inside the grid that coarse pixel `(x, y)` covers.
fn children(
    x: usize,
    y: usize,
    fine_width: usize,
    fine_height: usize,
) -> impl Iterator<Item = (usize, usize)> {
    (2 * y..(2 * y + 2).min(fine_height))
        .flat_map(move |cy| (2 * x..(2 * x + 2).min(fine_width)).map(move |cx| (cx, cy)))
}

/// The two coarse samples around fine coordinate `fine`, and the weight of
/// the second. Pixel centres align: fine `x` lies at coarse `(x + ½)/2 − ½`.
fn coarse_taps(fine: usize, coarse_len: usize) -> (usize, usize, f32) {
    let position = ((fine as f32 + 0.5) * 0.5 - 0.5).clamp(0.0, (coarse_len - 1) as f32);
    let first = position.floor() as usize;
    (
        first,
        (first + 1).min(coarse_len - 1),
        position - first as f32,
    )
}
