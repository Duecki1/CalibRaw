//! Greycard inference on the sensor mosaic. The variance stabilizer and
//! CFA packing follow Jess Olmstead’s Greycard (GPL-3.0-or-later).
//! See THIRD_PARTY_NOTICES.md for the model and source revisions.

use super::{ensure_not_cancelled, tiling::SensorGrid, AiDenoiseProgress};
use crate::pipeline::{AiDenoisedImage, CfaKind, LoadedRaw};
use crate::placement::FallbackSession;
use crate::registry::{AiModel, InputShape};
use crate::slot::acquire_model_session;
use anyhow::{Context, Result};
use calibraw_core::pipeline::LensShadingMap;
use ort::value::Tensor;
use rayon::prelude::*;
use std::{path::Path, sync::atomic::AtomicBool};

fn run_model_tile(
    session: &mut FallbackSession,
    channels: usize,
    values: Vec<f32>,
    input_edge: usize,
    output_edge: usize,
) -> Result<Vec<f32>> {
    anyhow::ensure!(
        values.len() == channels * input_edge * input_edge,
        "AI denoise input tensor has the wrong length"
    );
    let input = Tensor::from_array(([1usize, channels, input_edge, input_edge], values))
        .context("create AI denoise input tensor")?;
    session.run_with_fallback(
        "AI denoise ONNX tile inference",
        |ort_session, _accelerated| {
            let outputs = ort_session
                .run(ort::inputs![&input])
                .context("run AI denoise ONNX inference")?;
            let output = outputs
                .values()
                .next()
                .context("AI denoise returned no output tensor")?;
            let (shape, values) = output
                .try_extract_tensor::<f32>()
                .context("read AI denoise output tensor")?;
            anyhow::ensure!(
                shape.as_ref() == [1, 3, output_edge as i64, output_edge as i64],
                "unexpected AI denoise output shape {shape:?}"
            );
            let non_finite = values.iter().filter(|value| !value.is_finite()).count();
            anyhow::ensure!(
                non_finite == 0,
                "AI denoise produced {non_finite} non-finite output values"
            );
            Ok(values.to_vec())
        },
    )
}

fn finish_bayer(raw: &LoadedRaw, normalized_cfa: &[f32]) -> Result<AiDenoisedImage> {
    let output_elements = normalized_cfa.len();
    const CLIP_THRESHOLD: f32 = 0.98;
    const HIGH_SNR_SHOULDER_START: f32 = 0.72;
    const CLIP_CORE_RADIUS: u8 = 4;
    const CLIP_FEATHER_RADIUS: u8 = 32;
    let width = raw.width as usize;
    let height = raw.height as usize;
    // City-block (L1) distance to the nearest clipped site, saturating at 255.
    // L1 distance with saturating addition is separable into independent
    // horizontal row sweeps (parallel across rows) followed by vertical column
    // sweeps (contiguous row-slice operations that auto-vectorize).
    let mut clip_distance = (0..output_elements)
        .into_par_iter()
        .map(|index| {
            if normalized_sensor_site(raw, index) >= CLIP_THRESHOLD {
                0
            } else {
                u8::MAX
            }
        })
        .collect::<Vec<_>>();
    if width > 0 && height > 0 {
        clip_distance.par_chunks_mut(width).for_each(|row| {
            for x in 1..width {
                let left = row[x - 1].saturating_add(1);
                if left < row[x] {
                    row[x] = left;
                }
            }
            for x in (0..width - 1).rev() {
                let right = row[x + 1].saturating_add(1);
                if right < row[x] {
                    row[x] = right;
                }
            }
        });
        for y in 1..height {
            let (prev_rows, cur_rows) = clip_distance.split_at_mut(y * width);
            let prev = &prev_rows[(y - 1) * width..];
            let cur = &mut cur_rows[..width];
            for (dst, &above) in cur.iter_mut().zip(prev) {
                *dst = (*dst).min(above.saturating_add(1));
            }
        }
        for y in (0..height - 1).rev() {
            let (cur_rows, next_rows) = clip_distance.split_at_mut((y + 1) * width);
            let cur = &mut cur_rows[y * width..];
            let next = &next_rows[..width];
            for (dst, &below) in cur.iter_mut().zip(next) {
                *dst = (*dst).min(below.saturating_add(1));
            }
        }
    }
    let mut stored = vec![0u16; output_elements];
    stored
        .par_iter_mut()
        .enumerate()
        .for_each(|(index, destination)| {
            let cfa = raw.color_indices[index] as usize;
            let black = raw.black_levels_per_pixel[index];
            let white = raw.white_levels[cfa].max(black + 1.0);
            // Not limited to the white level: a sensor can saturate above it
            // (`SensorSaturation`), and highlight reconstruction finds clipped
            // samples at that level in this mosaic. Above `CLIP_THRESHOLD` the
            // source weight is 1, so such samples keep their recorded code.
            let original = ((f32::from(raw.raw_pixels[index]) - black) / (white - black)).max(0.0);
            let distance = clip_distance[index];
            let proximity = if distance <= CLIP_CORE_RADIUS {
                1.0
            } else if distance < CLIP_FEATHER_RADIUS {
                let t = f32::from(CLIP_FEATHER_RADIUS - distance)
                    / f32::from(CLIP_FEATHER_RADIUS - CLIP_CORE_RADIUS);
                t * t * (3.0 - 2.0 * t)
            } else {
                0.0
            };
            let shoulder_t = ((original - HIGH_SNR_SHOULDER_START)
                / (CLIP_THRESHOLD - HIGH_SNR_SHOULDER_START))
                .clamp(0.0, 1.0);
            let shoulder = shoulder_t * shoulder_t * (3.0 - 2.0 * shoulder_t);
            let source_weight = proximity.max(shoulder);
            let normalized = normalized_cfa[index].clamp(0.0, 1.0) * (1.0 - source_weight)
                + original * source_weight;
            let code = black + normalized * (white - black);
            *destination = code.round().clamp(0.0, f32::from(u16::MAX)) as u16;
        });
    AiDenoisedImage::new_bayer_cfa(raw.width, raw.height, stored)
}

/// Greycard's variance stabilizer for normalized, black-subtracted
/// sensor values. A gain g multiplies shot by g and read variance by g²,
/// so white balance cancels in the forward transform. Apply it only
/// after inversion, where the output format requires it.
#[derive(Clone, Copy)]
struct Stabilizer {
    shot: f32,
    shift: f32,
}

impl Stabilizer {
    fn for_photo(raw: &LoadedRaw) -> [Self; 3] {
        let noise = &raw.noise_profile;
        std::array::from_fn(|c| {
            let channel = |values: [f32; 4]| {
                if c == 1 && noise.green2_present {
                    (values[1] + values[3]) * 0.5
                } else {
                    values[c]
                }
            };
            let shot = channel(noise.shot);
            let mut read = channel(noise.read);
            if shot == 0.0 && read == 0.0 {
                read = 1e-8;
            }
            Self {
                shot,
                shift: (0.375 * shot * shot + read).sqrt(),
            }
        })
    }

    fn forward(self, x: f32) -> f32 {
        2.0 * x / ((self.shot * x + self.shift * self.shift).sqrt() + self.shift)
    }

    fn inverse_clean(self, d: f32) -> f32 {
        self.shot * d * d * 0.25 + d * self.shift
    }
}

fn normalized_sensor_site(raw: &LoadedRaw, i: usize) -> f32 {
    let black = raw.black_levels_per_pixel[i];
    let white = raw.white_levels[usize::from(raw.color_indices[i])];
    ((f32::from(raw.raw_pixels[i]) - black) / (white - black).max(1.0)).max(0.0)
}

// Match highlights.wgsl at full-image pixel centres. The X-Trans result
// enters the pipeline after this correction, while Bayer goes through it.
fn shading(map: &LensShadingMap, x: usize, y: usize, w: usize, h: usize) -> [f32; 3] {
    let edge = LensShadingMap::EDGE as usize;
    let axis = |p: usize, n: usize| {
        let f = p as f32 / (n - 1) as f32 * (edge - 1) as f32;
        let i = (f as usize).min(edge - 2);
        (i, f - i as f32)
    };
    let (u, fx) = axis(x, w);
    let (v, fy) = axis(y, h);
    let gains = map.gains();
    std::array::from_fn(|c| {
        let row = |i: usize| gains[i][c] * (1.0 - fx) + gains[i + 1][c] * fx;
        row(v * edge + u) * (1.0 - fy) + row((v + 1) * edge + u) * fy
    })
}

enum Output {
    Bayer(Vec<f32>),
    XTrans(Vec<u16>),
}

pub(super) fn infer(
    model: AiModel,
    path: &Path,
    raw: &LoadedRaw,
    progress: &dyn Fn(AiDenoiseProgress),
    cancellation: &AtomicBool,
) -> Result<AiDenoisedImage> {
    let (w, h) = (raw.width as usize, raw.height as usize);
    let len = w.checked_mul(h).context("AI denoise dimensions overflow")?;
    anyhow::ensure!(
        !raw.is_pre_demosaiced_raster()
            && raw.raw_pixels.len() == len
            && raw.color_indices.len() == len
            && raw.black_levels_per_pixel.len() == len,
        "AI denoise requires a sensor mosaic"
    );
    let grid = SensorGrid::new(raw)?;
    let vst = Stabilizer::for_photo(raw);
    let InputShape::Tiled { tile, overlap } = model.spec().input else {
        anyhow::bail!("Expected a tiled denoise model")
    };
    let side = tile as usize;
    let margin = overlap as usize;
    let core = side - 2 * margin;
    let (nx, ny) = (grid.x.tiles(core), grid.y.tiles(core));
    let bayer = raw.cfa_kind == CfaKind::Bayer;
    let (channels, input_edge, mut output) = if bayer {
        (4, side / 2, Output::Bayer(vec![0.0; len]))
    } else {
        (
            1,
            side,
            Output::XTrans(vec![
                0;
                len.checked_mul(3)
                    .context("AI denoise RGB dimensions overflow")?
            ]),
        )
    };
    let mut session =
        acquire_model_session(model, path, model.session_options(), model.spec().retention)?;
    for ty in 0..ny {
        let ys = grid.y.samples(ty, core, margin);
        let (j_start, y_start, y_count) = grid.y.output_span(ty, core, margin);
        for tx in 0..nx {
            ensure_not_cancelled(cancellation)?;
            let xs = grid.x.samples(tx, core, margin);
            let mut input = vec![0.0f32; side * side];
            if bayer {
                // Pack the 4 Bayer sub-planes in parallel (disjoint slices).
                let plane_len = input_edge * input_edge;
                input
                    .par_chunks_mut(plane_len)
                    .enumerate()
                    .for_each(|(plane, dst)| {
                        let dy = plane / 2;
                        let dx = plane % 2;
                        for row in 0..input_edge {
                            let y_off = ys[row * 2 + dy] * w;
                            let dst_row = &mut dst[row * input_edge..(row + 1) * input_edge];
                            for (col, out) in dst_row.iter_mut().enumerate() {
                                let p = y_off + xs[col * 2 + dx];
                                let channel = super::tiling::rgb_channel(raw, p);
                                *out = vst[channel].forward(normalized_sensor_site(raw, p));
                            }
                        }
                    });
            } else {
                input
                    .par_chunks_mut(side)
                    .enumerate()
                    .for_each(|(j, dst_row)| {
                        let y_off = ys[j] * w;
                        for (i, out) in dst_row.iter_mut().enumerate() {
                            let p = y_off + xs[i];
                            let channel = super::tiling::rgb_channel(raw, p);
                            *out = vst[channel].forward(normalized_sensor_site(raw, p));
                        }
                    });
            }
            let rgb = run_model_tile(&mut session, channels, input, input_edge, side)?;
            ensure_not_cancelled(cancellation)?;
            let (i_start, x_start, x_count) = grid.x.output_span(tx, core, margin);
            if y_count > 0 && x_count > 0 {
                let plane_pixels = side * side;
                match &mut output {
                    // Keep the actual CFA site so the existing highlight
                    // recovery and demosaic stages still see sensor codes.
                    Output::Bayer(cfa) => {
                        cfa[y_start * w..(y_start + y_count) * w]
                            .par_chunks_mut(w)
                            .enumerate()
                            .for_each(|(dy, row)| {
                                let j = j_start + dy;
                                let y = y_start + dy;
                                let tile_row_off = j * side + i_start;
                                let row_p_off = y * w + x_start;
                                for dx in 0..x_count {
                                    let c = super::tiling::rgb_channel(raw, row_p_off + dx);
                                    row[x_start + dx] = vst[c]
                                        .inverse_clean(rgb[c * plane_pixels + tile_row_off + dx]);
                                }
                            });
                    }
                    Output::XTrans(pixels) => {
                        pixels[y_start * w * 3..(y_start + y_count) * w * 3]
                            .par_chunks_mut(w * 3)
                            .enumerate()
                            .try_for_each(|(dy, row)| -> Result<()> {
                                let j = j_start + dy;
                                let y = y_start + dy;
                                let tile_row_off = j * side + i_start;
                                for dx in 0..x_count {
                                    let x = x_start + dx;
                                    let gains = raw
                                        .lens_shading
                                        .as_ref()
                                        .map_or([1.0; 3], |map| shading(map, x, y, w, h));
                                    let dst = &mut row[x * 3..x * 3 + 3];
                                    for c in 0..3 {
                                        let sample = vst[c].inverse_clean(
                                            rgb[c * plane_pixels + tile_row_off + dx],
                                        );
                                        let value = sample * raw.wb_coeffs[c] * gains[c];
                                        anyhow::ensure!(
                                            value.abs() <= half::f16::MAX.to_f32(),
                                            "AI denoise camera RGB overflowed"
                                        );
                                        dst[c] = half::f16::from_f32(value).to_bits();
                                    }
                                }
                                Ok(())
                            })?;
                    }
                }
            }
            progress(AiDenoiseProgress::Phase {
                phase: "Denoising RAW",
                completed: ty * nx + tx + 1,
                total: nx * ny,
            });
        }
    }
    match output {
        Output::Bayer(cfa) => finish_bayer(raw, &cfa),
        Output::XTrans(rgb) => AiDenoisedImage::new(raw.width, raw.height, rgb),
    }
}
