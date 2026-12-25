//! Resampling a sensor mosaic's CFA colours at per-colour source positions,
//! as a lens correction moves red and blue onto green (lateral chromatic
//! aberration) before demosaicing. Lensfun's TCA correction and a DNG's
//! built-in correction ([`super::lens_correction`]) share it, and both move a
//! demosaiced raster's red and blue with [`resample_raster`].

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
fn for_each_coordinate_batch<T: Send>(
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

/// Resamples each channel of `source`, interleaved RGB of a `width`×`height`
/// raster, at the source positions `fill` gives
/// ([`for_each_coordinate_batch`]), bilinearly.
pub(crate) fn resample_raster(
    source: &[f32],
    [width, height]: [usize; 2],
    fill: impl Fn(RowBatch, &mut [f32]) + Sync + Send,
) -> Vec<f32> {
    let mut output = vec![0.0f32; source.len()];
    for_each_coordinate_batch(
        output.par_chunks_mut(ROW_BATCH * width.max(1) * 3),
        fill,
        [width, height],
        |pixels, batch, coordinates| {
            for (local_index, pixel) in pixels.chunks_exact_mut(3).enumerate() {
                let local_y = local_index / width;
                let x = local_index % width;
                let coordinate_base = local_y * width * 6 + x * 6;
                for (channel, value) in pixel.iter_mut().enumerate() {
                    let coordinate_index = coordinate_base + channel * 2;
                    *value = sample_raster_channel_bilinear(
                        source,
                        [width, height],
                        RasterChannelSample {
                            position: [
                                coordinates[coordinate_index],
                                coordinates[coordinate_index + 1],
                            ],
                            fallback: [x, batch.y + local_y],
                            channel,
                        },
                    );
                }
            }
        },
    );
    output
}

#[derive(Clone, Copy)]
struct RasterChannelSample {
    position: [f32; 2],
    fallback: [usize; 2],
    channel: usize,
}

fn sample_raster_channel_bilinear(
    source: &[f32],
    dimensions: [usize; 2],
    sample: RasterChannelSample,
) -> f32 {
    let [width, height] = dimensions;
    let RasterChannelSample {
        position: [x, y],
        fallback: [fallback_x, fallback_y],
        channel,
    } = sample;
    if !x.is_finite() || !y.is_finite() || width == 0 || height == 0 {
        return source[(fallback_y * width + fallback_x) * 3 + channel];
    }
    let x = x.clamp(0.0, width.saturating_sub(1) as f32);
    let y = y.clamp(0.0, height.saturating_sub(1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;
    let sample = |sx: usize, sy: usize| source[(sy * width + sx) * 3 + channel];
    let top = sample(x0, y0) * (1.0 - tx) + sample(x1, y0) * tx;
    let bottom = sample(x0, y1) * (1.0 - tx) + sample(x1, y1) * tx;
    top * (1.0 - ty) + bottom * ty
}
