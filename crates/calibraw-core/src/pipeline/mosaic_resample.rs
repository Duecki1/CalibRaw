//! Resampling a sensor mosaic's CFA colours at per-colour source positions,
//! as a lens correction moves red and blue onto green (lateral chromatic
//! aberration) before demosaicing. Lensfun's TCA correction and a DNG's
//! built-in correction ([`super::lens_correction`]) share it.

mod bayer_rows;
mod cfa_sampling;

use super::{CompactPixelMap, LoadedRaw};
use bayer_rows::BayerRows;
use cfa_sampling::{CfaFootprint, CfaSample};
use rayon::prelude::*;

/// Image rows per coordinate batch. Batches are independent, so they run in
/// parallel, and their scratch buffers are reused ([`ScratchPool`]).
pub(crate) const ROW_BATCH: usize = 32;

/// `rows` consecutive image rows starting at row `y`.
#[derive(Clone, Copy)]
pub(crate) struct RowBatch {
    pub(crate) y: usize,
    pub(crate) rows: usize,
}

impl RowBatch {
    /// The `index`-th batch of an image `height` rows tall.
    pub(crate) fn nth(index: usize, height: usize) -> Self {
        let y = index * ROW_BATCH;
        Self {
            y,
            rows: height.saturating_sub(y).min(ROW_BATCH),
        }
    }
}

/// Runs `process(output, batch, coordinates)` in parallel for every
/// `ROW_BATCH`-row batch of a `width`×`height` image. `outputs` yields one item
/// per batch, in row order. `fill(batch, coordinates)` writes the batch's
/// per-channel source positions: per pixel, `[x, y]` pairs for R, G and B
/// (6 floats), in source pixel coordinates.
pub(crate) fn for_each_coordinate_batch<T: Send>(
    outputs: impl IndexedParallelIterator<Item = T>,
    fill: impl Fn(RowBatch, &mut [f32]) + Sync + Send,
    [width, height]: [usize; 2],
    process: impl Fn(T, RowBatch, &[f32]) + Sync + Send,
) {
    let row_len = width.saturating_mul(6);
    let scratch = ScratchPool::new();
    outputs.enumerate().for_each(|(index, output)| {
        scratch.with(
            || vec![0.0f32; row_len.saturating_mul(ROW_BATCH)],
            |scratch| {
                let batch = RowBatch::nth(index, height);
                let coordinates = &mut scratch[..batch.rows * row_len];
                fill(batch, coordinates);
                process(output, batch, coordinates);
            },
        );
    });
}

use super::cfa_rgb_channel;
use super::scratch_pool::ScratchPool;

/// Resamples each CFA colour of `raw`'s mosaic at the source positions `fill`
/// gives ([`for_each_coordinate_batch`]), interpolating only samples of that
/// colour. `label` names the correction in diagnostics. The result replaces
/// the source as the full-sensor reference.
pub(crate) fn resample_mosaic(
    raw: &LoadedRaw,
    fill: impl Fn(RowBatch, &mut [f32]) + Sync + Send,
    label: &str,
) -> LoadedRaw {
    let width = raw.width as usize;
    let height = raw.height as usize;
    let mut raw_pixels = vec![0u16; raw.raw_pixels.len()];
    let uniform_black = raw
        .black_levels_per_pixel
        .storage_slice()
        .first()
        .copied()
        .filter(|first| {
            raw.black_levels_per_pixel
                .storage_slice()
                .iter()
                .all(|value| value == first)
        });
    let mut black_levels_per_pixel = uniform_black
        .is_none()
        .then(|| vec![0.0f32; raw.black_levels_per_pixel.len()]);

    let warp_started = std::time::Instant::now();
    let bayer_repeats_2 = raw.cfa_kind == super::CfaKind::Bayer
        && raw.color_indices.storage_width() <= 2
        && raw.color_indices.storage_height() <= 2;
    let batch_len = ROW_BATCH * width.max(1);
    if let Some(output_black_map) = black_levels_per_pixel.as_mut() {
        for_each_coordinate_batch(
            raw_pixels
                .par_chunks_mut(batch_len)
                .zip(output_black_map.par_chunks_mut(batch_len)),
            &fill,
            [width, height],
            |(samples, blacks), batch, coordinates| {
                for local_y in 0..batch.rows {
                    let y = batch.y + local_y;
                    let y_f32 = y as f32;
                    let row_start = y * width;
                    let local_start = local_y * width;
                    let coord_row = &coordinates[local_start * 6..(local_start + width) * 6];
                    let color_pat = raw.color_indices.row_pattern(y);
                    let clen = color_pat.len();
                    let cpow2 = clen.is_power_of_two();
                    let sample_row = &mut samples[local_start..local_start + width];
                    let black_row = &mut blacks[local_start..local_start + width];
                    for x in 0..width {
                        let cfa_index = color_pat[if cpow2 { x & (clen - 1) } else { x % clen }];
                        let channel = cfa_rgb_channel(cfa_index);
                        let ci = x * 6 + channel * 2;
                        let sx = coord_row[ci];
                        let sy = coord_row[ci + 1];
                        if sx == x as f32 && sy == y_f32 {
                            sample_row[x] = raw.raw_pixels[row_start + x];
                            black_row[x] = *raw.black_levels_per_pixel.at(x, y);
                        } else {
                            let footprint = CfaFootprint::locate(
                                raw,
                                CfaSample {
                                    position: [sx, sy],
                                    channel: cfa_index,
                                    output: [x, y],
                                },
                                bayer_repeats_2,
                            );
                            sample_row[x] = stored_sample(footprint.value(raw));
                            black_row[x] = footprint.black_level(raw);
                        }
                    }
                }
            },
        );
    } else {
        // A uniform black level stays as it is, so only the values are resampled.
        let bayer_rows = bayer_repeats_2.then(|| BayerRows::new(raw)).flatten();
        for_each_coordinate_batch(
            raw_pixels.par_chunks_mut(batch_len),
            &fill,
            [width, height],
            |samples, batch, coordinates| {
                for local_y in 0..batch.rows {
                    let y = batch.y + local_y;
                    let y_f32 = y as f32;
                    let row_start = y * width;
                    let local_start = local_y * width;
                    let coord_row = &coordinates[local_start * 6..(local_start + width) * 6];
                    let color_pat = raw.color_indices.row_pattern(y);
                    let clen = color_pat.len();
                    let cpow2 = clen.is_power_of_two();
                    let sample_row = &mut samples[local_start..local_start + width];
                    if bayer_rows
                        .as_ref()
                        .is_some_and(|rows| rows.resample(y, coord_row, sample_row))
                    {
                        continue;
                    }
                    for x in 0..width {
                        let cfa_index = color_pat[if cpow2 { x & (clen - 1) } else { x % clen }];
                        let channel = cfa_rgb_channel(cfa_index);
                        let ci = x * 6 + channel * 2;
                        let sx = coord_row[ci];
                        let sy = coord_row[ci + 1];
                        if sx == x as f32 && sy == y_f32 {
                            sample_row[x] = raw.raw_pixels[row_start + x];
                        } else {
                            let footprint = CfaFootprint::locate(
                                raw,
                                CfaSample {
                                    position: [sx, sy],
                                    channel: cfa_index,
                                    output: [x, y],
                                },
                                bayer_repeats_2,
                            );
                            sample_row[x] = stored_sample(footprint.value(raw));
                        }
                    }
                }
            },
        );
    }
    crate::diagnostics::record(format!(
        "{label} CFA TCA correction finished in {:.3}s",
        warp_started.elapsed().as_secs_f64()
    ));

    let black_levels_per_pixel = match (uniform_black, black_levels_per_pixel) {
        (Some(black), _) => CompactPixelMap::repeating(raw.width, raw.height, 1, 1, vec![black]),
        (None, Some(dense)) => {
            CompactPixelMap::compact_from_dense(raw.width, raw.height, dense, 64)
        }
        // `black_levels_per_pixel` is materialized exactly when the black
        // level is not uniform.
        (None, None) => unreachable!("a non-uniform black map is materialized"),
    };
    // The corrected mosaic replaces the source as the full-sensor reference, so it starts its
    // own highlight-model cache and source identity instead of sharing the uncorrected ones.
    LoadedRaw {
        highlight_model_cache: Default::default(),
        highlight_source_identity: Default::default(),
        highlight_reference_source: true,
        ..raw.derive_with(
            raw.width,
            raw.height,
            raw_pixels,
            raw.color_indices.clone(),
            black_levels_per_pixel,
        )
    }
}

/// A resampled mosaic value as the mosaic stores it: rounded and clamped to u16.
fn stored_sample(value: f32) -> u16 {
    value.round().clamp(0.0, f32::from(u16::MAX)) as u16
}
