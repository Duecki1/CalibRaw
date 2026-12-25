//! Sensor coordinates for Greycard. Each input must start at the phase
//! used in training, even on a cropped or non-RGGB mosaic.

use crate::pipeline::{reflect_index, CfaKind, LoadedRaw};
use anyhow::Result;

const RGGB: [[u8; 2]; 2] = [[0, 1], [1, 2]];
// Greycard tools/denoise/xtrans.py, GPL-3.0-or-later.
const XTRANS: [[u8; 6]; 6] = [
    [1, 2, 1, 1, 0, 1],
    [0, 1, 0, 2, 1, 2],
    [1, 2, 1, 1, 0, 1],
    [1, 0, 1, 1, 2, 1],
    [2, 1, 2, 0, 1, 0],
    [1, 0, 1, 1, 2, 1],
];

pub(super) fn rgb_channel(raw: &LoadedRaw, index: usize) -> usize {
    match raw.color_indices[index] {
        3 => 1,
        c => usize::from(c),
    }
}

pub(super) struct SensorGrid {
    pub(super) x: Axis,
    pub(super) y: Axis,
}

impl SensorGrid {
    pub(super) fn new(raw: &LoadedRaw) -> Result<Self> {
        match raw.cfa_kind {
            CfaKind::Bayer => Self::matching(raw, RGGB),
            CfaKind::XTrans => Self::matching(raw, XTRANS),
            CfaKind::Monochrome => anyhow::bail!("AI denoise requires a colour mosaic"),
        }
    }

    fn matching<const N: usize>(raw: &LoadedRaw, pattern: [[u8; N]; N]) -> Result<Self> {
        let (w, h) = (raw.width as usize, raw.height as usize);
        anyhow::ensure!(w >= N && h >= N, "RAW too small for AI denoise");
        for dy in 0..N {
            for dx in 0..N {
                if (0..N).all(|y| {
                    (0..N).all(|x| {
                        let i = (y + dy) % N * w + (x + dx) % N;
                        rgb_channel(raw, i) == usize::from(pattern[y][x])
                    })
                }) {
                    return Ok(Self {
                        x: Axis::new(w, dx, N),
                        y: Axis::new(h, dy, N),
                    });
                }
            }
        }
        anyhow::bail!("Unsupported sensor colour pattern for AI denoise")
    }
}

pub(super) struct Axis {
    length: usize,
    padding: usize,
    low: usize,
    high: usize,
}

impl Axis {
    fn new(length: usize, phase: usize, period: usize) -> Self {
        // Every Bayer site is a reflection axis. X-Trans is symmetric
        // only about the centres of its 3x3 blocks.
        let stride = period / 2;
        let low = (phase + stride / 2) % stride;
        let high = length - 1 - (length - 1 - low) % stride;
        Self {
            length,
            padding: (period - phase) % period,
            low,
            high,
        }
    }

    pub(super) fn tiles(&self, core: usize) -> usize {
        (self.length + self.padding).div_ceil(core)
    }

    pub(super) fn samples(&self, tile: usize, core: usize, margin: usize) -> Vec<usize> {
        let start = (tile * core) as i64 - (self.padding + margin) as i64;
        (0..core + 2 * margin)
            .map(|pos| {
                let at = start + pos as i64;
                if (0..self.length as i64).contains(&at) {
                    at as usize
                } else {
                    self.low + reflect_index(at - self.low as i64, self.high - self.low + 1)
                }
            })
            .collect()
    }

    /// The non-overlapping, real sensor sites in a tile's output:
    /// `(tile_start, image_start, count)` where tile coordinate `tile_start + k`
    /// maps to image coordinate `image_start + k` for `0 <= k < count`.
    pub(super) fn output_span(
        &self,
        tile: usize,
        core: usize,
        margin: usize,
    ) -> (usize, usize, usize) {
        let start = tile * core;
        let pad = self.padding;
        let p_start = start.max(pad);
        let p_end = (start + core).min(self.length + pad);
        if p_end <= p_start {
            return (0, 0, 0);
        }
        (p_start - start + margin, p_start - pad, p_end - p_start)
    }
}
