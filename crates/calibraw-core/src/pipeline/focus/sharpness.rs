//! How sharp each small cell of a picture is.
//!
//! The measure follows the no-reference blur metric of Crété, Dolmiere,
//! Ladret and Nicolas, "The blur effect: perception and estimation with a new
//! no-reference perceptual blur quality metric", Proc. SPIE 6492 (2007),
//! doi:10.1117/12.702790: blurring a sharp picture removes much of the
//! difference between neighbouring pixels, blurring a soft one very little.
//! As there, each axis is blurred along itself with a 9-tap box. Unlike there,
//! differences count by their own size, so a cell is judged by its edges
//! rather than by its flat parts, and a cell with little more detail than the
//! photo's quietest parts scores low, since noise looks sharp too.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Edge of a cell in pixels of the measured picture.
const CELL_EDGE: usize = 16;
/// The metric's box blur averages the pixel and this many on each side.
pub(super) const BLUR_RADIUS: usize = 4;
pub(super) const BLUR_TAPS: i32 = 2 * BLUR_RADIUS as i32 + 1;
/// How far a cell's detail must exceed the quietest cells' to count fully;
/// at `NOISE_WEIGHT` times theirs it counts half.
const NOISE_WEIGHT: f32 = 2.0;
/// The share of the cells taken to be the quietest.
const QUIET_SHARE: f32 = 0.10;
/// The share of the cells sharper than [`SharpnessMap::overall`].
const SHARPEST_SHARE: f32 = 0.01;
/// Edge of the part [`SharpnessMap::around`] looks at, as a fraction of the
/// photo's short edge.
const AROUND_EDGE: f32 = 0.12;

/// A picture's luma: rows of gamma-encoded 8-bit samples.
pub(super) struct LumaPlane {
    pub(super) width: usize,
    pub(super) height: usize,
    /// `width * height` samples.
    pub(super) samples: Vec<u8>,
}

/// The sharpness of a picture's cells, from 0 (soft, or nothing to judge) to
/// 1. The cells divide the picture evenly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharpnessMap {
    columns: u16,
    rows: u16,
    /// Rows of cells; 255 stands for 1.
    cells: Vec<u8>,
}

impl SharpnessMap {
    pub(super) fn measure(plane: &LumaPlane) -> Self {
        let columns = cell_count(plane.width);
        let rows = cell_count(plane.height);
        // Per cell: how much of its detail a blur removes, and its detail.
        let mut cells = vec![[0.0_f32; 2]; columns * rows];
        cells
            .par_chunks_exact_mut(columns)
            .enumerate()
            .for_each(|(row, cells)| measure_cell_row(plane, [columns, rows], row, cells));
        let cells = mean_of_neighbours(&cells, columns, rows);
        let quiet = share_value(cells.iter().map(|cell| cell[1]).collect(), QUIET_SHARE);
        // One code value squared keeps rounding in a noiseless picture quiet.
        let noise = NOISE_WEIGHT * (quiet + 1.0);
        let cells = cells
            .iter()
            .map(|&[removed, detail]| {
                let sharpness = if detail > 0.0 { removed / detail } else { 0.0 };
                (sharpness * detail / (detail + noise) * 255.0).round() as u8
            })
            .collect();
        Self {
            columns: columns as u16,
            rows: rows as u16,
            cells,
        }
    }

    fn columns(&self) -> usize {
        usize::from(self.columns)
    }

    fn rows(&self) -> usize {
        usize::from(self.rows)
    }

    /// Whether the map holds as many cells as its size says, which a map read
    /// from a file may not.
    pub(crate) fn is_consistent(&self) -> bool {
        !self.cells.is_empty() && self.cells.len() == self.columns() * self.rows()
    }

    /// The sharpness that one percent of the photo exceeds.
    pub(super) fn overall(&self) -> f32 {
        let cells = self.cells.iter().map(|&cell| f32::from(cell)).collect();
        share_value(cells, 1.0 - SHARPEST_SHARE) / 255.0
    }

    /// The mean sharpness around `point`, given in fractions of the photo, from
    /// 0 to 1.
    pub(super) fn around(&self, point: [f32; 2]) -> f32 {
        let short_edge = self.columns().min(self.rows()) as f32;
        let radius = ((short_edge * AROUND_EDGE / 2.0) as usize).max(1);
        let span = |share: f32, cells: usize| {
            let middle = ((share.max(0.0) * cells as f32) as usize).min(cells - 1);
            middle.saturating_sub(radius)..(middle + radius + 1).min(cells)
        };
        self.mean_of(span(point[0], self.columns()), span(point[1], self.rows())) / 255.0
    }

    /// The sharpness at `point`, given in fractions of the photo, from 0 to 1,
    /// interpolated between the cells' middles.
    pub(super) fn at(&self, point: [f32; 2]) -> f32 {
        let along = |share: f32, cells: usize| {
            let place = (share * cells as f32 - 0.5).clamp(0.0, (cells - 1) as f32);
            let first = place as usize;
            (first, (first + 1).min(cells - 1), place.fract())
        };
        let (left, right, x) = along(point[0], self.columns());
        let (top, bottom, y) = along(point[1], self.rows());
        let row = |row: usize| {
            let cell = |column: usize| f32::from(self.cells[row * self.columns() + column]);
            cell(left) * (1.0 - x) + cell(right) * x
        };
        (row(top) * (1.0 - y) + row(bottom) * y) / 255.0
    }

    /// The mean cell, 0 to 255, of a part of the map that is not empty.
    fn mean_of(&self, columns: Range<usize>, rows: Range<usize>) -> f32 {
        let count = columns.len() * rows.len();
        let sum: u64 = rows
            .flat_map(|row| &self.cells[row * self.columns()..][columns.clone()])
            .map(|&cell| u64::from(cell))
            .sum();
        sum as f32 / count as f32
    }

    /// The map with its cells averaged down to `long_edge` along the longer
    /// edge, for storing and comparing; itself when it is no larger.
    pub(crate) fn reduced(&self, long_edge: usize) -> Self {
        let longest = self.columns().max(self.rows());
        if longest <= long_edge || long_edge == 0 {
            return self.clone();
        }
        let scaled = |cells: usize| (cells * long_edge).div_ceil(longest).max(1);
        let (columns, rows) = (scaled(self.columns()), scaled(self.rows()));
        let span = |index: usize, count: usize, cells: usize| {
            index * cells / count..((index + 1) * cells / count)
        };
        let cells = (0..rows)
            .flat_map(|row| (0..columns).map(move |column| (column, row)))
            .map(|(column, row)| {
                self.mean_of(
                    span(column, columns, self.columns()),
                    span(row, rows, self.rows()),
                )
                .round() as u8
            })
            .collect();
        Self {
            columns: columns as u16,
            rows: rows as u16,
            cells,
        }
    }
}

fn cell_count(pixels: usize) -> usize {
    (pixels / CELL_EDGE).clamp(1, usize::from(u16::MAX))
}

/// Sums the cells of `row` over both axes. Pixels whose blur would reach past
/// the picture's edge are left out.
fn measure_cell_row(
    plane: &LumaPlane,
    [columns, rows]: [usize; 2],
    row: usize,
    cells: &mut [[f32; 2]],
) {
    const AHEAD: usize = BLUR_RADIUS + 1;
    let line = |y: usize| &plane.samples[y * plane.width..][..plane.width];
    let lines = row * plane.height / rows..(row + 1) * plane.height / rows;
    let line_count = lines.len();
    let mut sums = vec![[0_u32; 2]; columns];
    for y in lines {
        let current = line(y);
        let vertical = (y >= BLUR_RADIUS && y + AHEAD < plane.height)
            .then(|| [line(y + 1), line(y + AHEAD), line(y - BLUR_RADIUS)]);
        for (column, sums) in sums.iter_mut().enumerate() {
            let start = column * plane.width / columns;
            let end = (column + 1) * plane.width / columns;
            let inner = start.max(BLUR_RADIUS)..end.min(plane.width.saturating_sub(AHEAD));
            if !inner.is_empty() {
                let span = |offset: usize| &current[inner.start + offset..inner.end + offset];
                let behind = &current[inner.start - BLUR_RADIUS..inner.end - BLUR_RADIUS];
                add_differences(sums, span(0), span(1), span(AHEAD), behind);
            }
            if let Some([next, ahead, behind]) = vertical {
                add_differences(
                    sums,
                    &current[start..end],
                    &next[start..end],
                    &ahead[start..end],
                    &behind[start..end],
                );
            }
        }
    }
    for (column, (cell, [removed, detail])) in cells.iter_mut().zip(sums).enumerate() {
        let width = (column + 1) * plane.width / columns - column * plane.width / columns;
        let pixels = (width * line_count).max(1) as f32;
        *cell = [
            removed as f32 / (BLUR_TAPS as f32 * pixels),
            detail as f32 / pixels,
        ];
    }
}

/// Adds the differences between `current` and the `next` pixels along an axis:
/// `sums[1]` gets their squares and `sums[0]`, times [`BLUR_TAPS`], the part
/// that the box blur removes. The blurred difference needs only the two
/// samples by which neighbouring boxes differ, `ahead` and `behind`.
///
/// A cell of 31 pixels squared, the largest, stays below 2^32: each pixel adds
/// at most 9 * 255^2 per axis.
#[inline]
fn add_differences(sums: &mut [u32; 2], current: &[u8], next: &[u8], ahead: &[u8], behind: &[u8]) {
    let pixels = current.iter().zip(next).zip(ahead.iter().zip(behind));
    let (mut removed, mut detail) = (0_u32, 0_u32);
    for ((&current, &next), (&ahead, &behind)) in pixels {
        let difference = i32::from(current.abs_diff(next));
        removed += (removed_by_blur(difference, ahead, behind) * difference) as u32;
        detail += (difference * difference) as u32;
    }
    sums[0] += removed;
    sums[1] += detail;
}

/// How much of the `difference` between neighbouring pixels the box blur
/// removes, times [`BLUR_TAPS`].
#[inline]
pub(super) fn removed_by_blur(difference: i32, ahead: u8, behind: u8) -> i32 {
    (BLUR_TAPS * difference - i32::from(ahead.abs_diff(behind))).max(0)
}

/// Each cell averaged with the cells around it.
fn mean_of_neighbours(cells: &[[f32; 2]], columns: usize, rows: usize) -> Vec<[f32; 2]> {
    let mut means = Vec::with_capacity(cells.len());
    for row in 0..rows {
        for column in 0..columns {
            let mut sum = [0.0; 2];
            let mut count = 0.0;
            for y in row.saturating_sub(1)..(row + 2).min(rows) {
                for x in column.saturating_sub(1)..(column + 2).min(columns) {
                    let cell = cells[y * columns + x];
                    sum = [sum[0] + cell[0], sum[1] + cell[1]];
                    count += 1.0;
                }
            }
            means.push(sum.map(|value| value / count));
        }
    }
    means
}

/// The value that `share` of `values` do not exceed.
pub(super) fn share_value(mut values: Vec<f32>, share: f32) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let index = ((values.len() - 1) as f32 * share).round() as usize;
    *values.select_nth_unstable_by(index, f32::total_cmp).1
}
