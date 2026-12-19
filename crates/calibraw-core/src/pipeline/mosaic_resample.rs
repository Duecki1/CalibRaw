//! Resampling a sensor mosaic's CFA colours at per-colour source positions,
//! as a lens correction moves red and blue onto green (lateral chromatic
//! aberration) before demosaicing. Lensfun's TCA correction and a DNG's
//! built-in correction ([`super::lens_correction`]) share it.

mod cfa_sampling;

use super::{CompactPixelMap, LoadedRaw};
use cfa_sampling::{CfaFootprint, CfaSample};
use rayon::prelude::*;

/// Image rows per coordinate batch. Batches are independent, so they run in
/// parallel; each rayon worker reuses one scratch buffer for its batches.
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
    outputs.enumerate().for_each_init(
        || vec![0.0f32; row_len.saturating_mul(ROW_BATCH)],
        |scratch, (index, output)| {
            let batch = RowBatch::nth(index, height);
            let coordinates = &mut scratch[..batch.rows * row_len];
            fill(batch, coordinates);
            process(output, batch, coordinates);
        },
    );
}

/// The R, G or B source position (0, 1 or 2) that CFA colour `cfa_index`
/// takes: both greens follow green.
pub(crate) fn rgb_channel(cfa_index: u8) -> usize {
    match cfa_index {
        0 => 0,
        2 => 2,
        _ => 1,
    }
}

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
    // The source samples of the corrected sample at `local_index` of `batch`.
    let locate = |batch: RowBatch, coordinates: &[f32], local_index: usize| {
        let local_y = local_index / width;
        let x = local_index % width;
        let y = batch.y + local_y;
        let output_index = y * width + x;
        let cfa_index = raw.color_indices[output_index];
        let channel = rgb_channel(cfa_index);
        let coordinate_index = local_y * width * 6 + x * 6 + channel * 2;
        CfaFootprint::locate(
            raw,
            CfaSample {
                position: [
                    coordinates[coordinate_index],
                    coordinates[coordinate_index + 1],
                ],
                channel: cfa_index,
                output: [x, y],
            },
        )
    };
    let batch_len = ROW_BATCH * width.max(1);
    if let Some(output_black_map) = black_levels_per_pixel.as_mut() {
        for_each_coordinate_batch(
            raw_pixels
                .par_chunks_mut(batch_len)
                .zip(output_black_map.par_chunks_mut(batch_len)),
            &fill,
            [width, height],
            |(samples, blacks), batch, coordinates| {
                for (local_index, (sample, black)) in
                    samples.iter_mut().zip(blacks.iter_mut()).enumerate()
                {
                    let footprint = locate(batch, coordinates, local_index);
                    *sample = stored_sample(footprint.value(raw));
                    *black = footprint.black_level(raw);
                }
            },
        );
    } else {
        // A uniform black level stays as it is, so only the values are resampled.
        for_each_coordinate_batch(
            raw_pixels.par_chunks_mut(batch_len),
            &fill,
            [width, height],
            |samples, batch, coordinates| {
                for (local_index, sample) in samples.iter_mut().enumerate() {
                    *sample = stored_sample(locate(batch, coordinates, local_index).value(raw));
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
