//! Shared Remove pass, including the Big-LaMa inference path. A pass maps its
//! native crop onto the model's input size: Big-LaMa's fixed square, or for
//! FLUX the crop's own size ([`FillModel::input_size`]).
//!
//! The Big-LaMa ONNX export takes a fixed 512x512 image in [0, 1] with a binary mask,
//! masks the image itself, and returns `mask * prediction + (1 - mask) *
//! image` scaled to [0, 255]. A pass maps its native crop onto that input, so
//! a 512px crop runs without any resampling.
//!
//! Sensor noise is handled outside the model: given a noisy context, LaMa's
//! Fourier convolutions turn the grain into a periodic pattern. The model
//! therefore sees a denoised context and fills structure only, and the
//! photo's own grain is copied back in from the surroundings at native
//! resolution.

use super::*;
use rayon::prelude::*;

mod blend;
mod grain;
use grain::*;

/// Extra context hidden from inference, never added to patch coverage.
const MIN_PADDING: f32 = 2.0;
const PADDING_PER_MODEL_PIXEL: f32 = 1.5;
/// The view gain is metered on context pixels only; with fewer than this many
/// the whole crop is used.
const MIN_METERED_PIXELS: usize = 64;
/// Native ring around a pass whose grain is copied into the fill.
const GRAIN_RING: u32 = 96;
/// Grain is copied in blocks of this edge; sensor noise decorrelates within a
/// few pixels, so block seams are invisible.
const GRAIN_BLOCK: u32 = 16;
/// Gaussian that separates grain (the residual) from image structure.
const GRAIN_LOWPASS_SIGMA: f32 = 2.5;
/// Native pixels kept between grain sources and the object being removed.
const GRAIN_EXCLUSION: usize = 4;
/// Blocks with more high-frequency energy than this multiple of the median
/// contain edges or texture rather than grain and are not copied.
const GRAIN_MAX_ENERGY_RATIO: f32 = 1.5;
/// Blocks with any pixel further than this many noise deviations from the
/// local mean hold a feature (a hair, a crease, an edge) rather than grain.
/// Thin or curved features barely raise a block's average energy or its
/// orientation, so this catches what the other limits miss; pure Gaussian
/// grain exceeds it in about one block in ten, which leaves plenty to copy.
const GRAIN_MAX_PEAK_DEVIATIONS: f32 = 3.5;
/// Blocks whose gradients point this consistently one way hold a line (a
/// crease, a hair, an edge fragment); grain has no preferred direction.
/// Measured as structure-tensor coherence in [0, 1]: pure grain blocks score
/// 0.007 at the median and 0.04 at the 95th percentile, so this keeps most
/// grain while rejecting any line visible above it.
const GRAIN_MAX_COHERENCE: f32 = 0.05;
/// Grain is only taken from blocks this much brighter or darker than the
/// area right around the hole at most. Other materials (a dark strap next to
/// skin) carry different texture, and grain scaled up from a much darker
/// block turns faint structure into bright scratches.
const GRAIN_MAX_BRIGHTNESS_RATIO: f32 = 1.5;
/// Native distance from the hole that defines "right around the hole".
const GRAIN_NEAR_DISTANCE: u32 = 48;
/// Only the nearest qualifying blocks are used: they share the fill's focus,
/// lighting and material.
const GRAIN_MAX_SOURCES: usize = 64;
/// Edge-preserving denoise of the model input: spatial radius and sigma in
/// model pixels, range sigma as a multiple of the estimated noise.
const DENOISE_RADIUS: usize = 3;
const DENOISE_SPATIAL_SIGMA: f32 = 1.5;
const DENOISE_RANGE_PER_NOISE: f32 = 2.0;

/// Native pixels around a pass, rendered like the model's context, that the
/// photo's grain is sampled from.
pub(super) struct NativeSurroundings<'a> {
    /// Native selection still to fill, without model padding.
    pub pending: &'a RemoveMask,
    pub cancellation: &'a AtomicBool,
    pub bounds: NativeRect,
    /// Interleaved pipeline-scene RGB.
    pub scene: Vec<f32>,
}

/// The native region to render as [`NativeSurroundings`] for `pass`, whose
/// model input is `input_size` pixels.
pub(super) fn surroundings_region(
    pass: &RemovePass,
    input_size: [u32; 2],
    image_width: u32,
    image_height: u32,
) -> NativeRect {
    let margin = PassGeometry::new(pass.crop, input_size).padding().ceil() as u32 + 1 + GRAIN_RING;
    let bounds = pass.target.bounds;
    let x = bounds.x.saturating_sub(margin);
    let y = bounds.y.saturating_sub(margin);
    NativeRect {
        x,
        y,
        width: (bounds.right() + margin).min(image_width) - x,
        height: (bounds.bottom() + margin).min(image_height) - y,
    }
}

/// Fills `pass.target` from `scene`, a render of `pass.crop` fitting the
/// model's input size. `unfilled` holds every stroke pixel not filled yet;
/// all of them inside the crop stay masked, so the model never sees the
/// object it removes.
pub(super) fn infer_pass(
    model: &mut FillModel<'_>,
    pass: &RemovePass,
    unfilled: &RemoveMask,
    raw: &LoadedRaw,
    exposure: &ExposureParams,
    scene: &ResizedRemoveSceneCrop,
    surroundings: &NativeSurroundings<'_>,
) -> Result<RemovePatch> {
    let input_size = model.input_size(pass.crop);
    let geometry = PassGeometry::new(pass.crop, input_size);
    let model_mask = geometry.model_mask(unfilled);
    anyhow::ensure!(
        model_mask.iter().any(|masked| *masked),
        "Remove mask vanished at the model resolution"
    );
    let scene = scene_at_model_resolution(scene, input_size)?;
    let view_gain = metered_view_gain(raw, &scene, &model_mask);

    let plane = geometry.size[0] * geometry.size[1];
    let mut image_values = vec![0.0f32; plane * 3];
    {
        let raw_pixels = scene.as_raw();
        let (plane_r, rest) = image_values.split_at_mut(plane);
        let (plane_g, plane_b) = rest.split_at_mut(plane);
        plane_r
            .par_iter_mut()
            .zip(plane_g.par_iter_mut())
            .zip(plane_b.par_iter_mut())
            .zip(raw_pixels.par_chunks_exact(3))
            .for_each(|(((r, g), b), pixel)| {
                let srgb =
                    remove_scene_to_model_srgb(raw, [pixel[0], pixel[1], pixel[2]], view_gain);
                *r = srgb[0].clamp(0.0, 1.0);
                *g = srgb[1].clamp(0.0, 1.0);
                *b = srgb[2].clamp(0.0, 1.0);
            });
    }
    denoise_model_input(&mut image_values, &model_mask, geometry.size);
    let output = match model {
        FillModel::BigLama(path) => {
            let mask_values = model_mask
                .iter()
                .map(|&masked| f32::from(u8::from(masked)))
                .collect();
            run_big_lama(path, image_values, mask_values)?
        }
        FillModel::Flux(flux) => flux.fill(&image_values, &model_mask, input_size)?,
    };
    anyhow::ensure!(
        [output.width(), output.height()] == input_size,
        "Remove model output does not match its input size"
    );

    let bounds = pass.target.bounds;
    let grain = Grain::sample(surroundings, unfilled, raw, exposure, bounds);
    // Interleaved canonical-scene RGB over the target's bounds.
    let mut generated_scene = vec![0.0f32; pass.target.pixels.len() * 3];
    let prediction = |x, y| {
        let [mx, my] = geometry.native_to_model(x, y);
        sample_catmull_rom(&output, mx, my).map(|v| v.clamp(0.0, 1.0))
    };
    let context = |x, y| {
        let rect = surroundings.bounds;
        let i = ((y - rect.y) as usize * rect.width as usize + (x - rect.x) as usize) * 3;
        let rgb = std::array::from_fn(|c| surroundings.scene[i + c]);
        remove_scene_to_model_srgb(raw, rgb, view_gain).map(|v| v.clamp(0.0, 1.0))
    };
    blend::fill(
        &pass.target,
        surroundings,
        prediction,
        context,
        |x, y, srgb| {
            let mut generated =
                remove_model_srgb_to_canonical_scene(raw, exposure, srgb, view_gain);
            if let Some(grain) = &grain {
                grain.add(x, y, &mut generated);
            }
            let i = ((y - bounds.y) as usize * bounds.width as usize + (x - bounds.x) as usize) * 3;
            generated_scene[i..i + 3].copy_from_slice(&generated);
        },
    )?;
    rimmed_patch(&pass.target, &generated_scene, raw.width, raw.height)
}

/// The patch covering exactly `target`, with `scene` its interleaved
/// canonical-scene RGB over the target's bounds. It reaches one transparent
/// pixel beyond the target, within the image, coloured like the target
/// pixels beside it. The renderer samples a patch bilinearly where its
/// rounded pixel is covered and clamps to the patch's bounds
/// (`calibraw-gpu`, `remove_scene.rs`): the colour keeps an uncovered
/// neighbour from darkening the edge, and the transparent rim keeps a
/// preview pixel whose centre lies outside the target from being covered.
/// Older patches already had both, so they render as they always have.
fn rimmed_patch(
    target: &RemoveMask,
    scene: &[f32],
    image_width: u32,
    image_height: u32,
) -> Result<RemovePatch> {
    let inner = target.bounds;
    let x0 = inner.x.saturating_sub(1);
    let y0 = inner.y.saturating_sub(1);
    let bounds = NativeRect {
        x: x0,
        y: y0,
        width: (inner.right() + 1).min(image_width) - x0,
        height: (inner.bottom() + 1).min(image_height) - y0,
    };
    let (width, height) = (bounds.width as usize, bounds.height as usize);
    let mut alpha = vec![0u8; width * height];
    let mut covered = vec![0.0f32; alpha.len() * 3];
    for (row, y) in (inner.y..inner.bottom()).enumerate() {
        for (column, x) in (inner.x..inner.right()).enumerate() {
            let source = row * inner.width as usize + column;
            if target.pixels[source] == 0 {
                continue;
            }
            let index = (y - y0) as usize * width + (x - x0) as usize;
            alpha[index] = target.pixels[source];
            covered[index * 3..][..3].copy_from_slice(&scene[source * 3..][..3]);
        }
    }
    let mut rgb16f = vec![0u16; covered.len()];
    rgb16f
        .par_chunks_mut(width * 3)
        .enumerate()
        .for_each(|(y, out_row)| {
            for x in 0..width {
                let index = y * width + x;
                let rgb: [f32; 3] = if alpha[index] != 0 {
                    std::array::from_fn(|c| covered[index * 3 + c])
                } else {
                    // The mean of the covered pixels among its eight neighbours.
                    let mut sum = [0.0f32; 3];
                    let mut count = 0.0f32;
                    for ny in y.saturating_sub(1)..(y + 2).min(height) {
                        for nx in x.saturating_sub(1)..(x + 2).min(width) {
                            let neighbour = ny * width + nx;
                            if alpha[neighbour] != 0 {
                                for (total, value) in sum.iter_mut().zip(&covered[neighbour * 3..])
                                {
                                    *total += value;
                                }
                                count += 1.0;
                            }
                        }
                    }
                    if count == 0.0 {
                        continue;
                    }
                    sum.map(|total| total / count)
                };
                for (bits, value) in out_row[x * 3..x * 3 + 3].iter_mut().zip(rgb) {
                    let finite = if value.is_finite() { value } else { 0.0 };
                    *bits = half::f16::from_f32(finite.clamp(-65_504.0, 65_504.0)).to_bits();
                }
            }
        });
    RemovePatch::new_scene(bounds, rgb16f, alpha).map_err(anyhow::Error::msg)
}

/// Maps a native crop onto the model input.
#[derive(Clone, Copy, Debug)]
struct PassGeometry {
    crop: NativeRect,
    /// Model input width and height in pixels.
    size: [usize; 2],
    /// Native pixels per model pixel along each axis.
    scale: [f32; 2],
}

impl PassGeometry {
    fn new(crop: NativeRect, size: [u32; 2]) -> Self {
        Self {
            crop,
            size: size.map(|side| side.max(1) as usize),
            scale: [
                crop.width.max(1) as f32 / size[0].max(1) as f32,
                crop.height.max(1) as f32 / size[1].max(1) as f32,
            ],
        }
    }

    /// Input padding in native pixels, scaled for a downsampled crop.
    fn padding(self) -> f32 {
        (PADDING_PER_MODEL_PIXEL * self.scale[0].max(self.scale[1])).max(MIN_PADDING)
    }

    /// Continuous model coordinates of a native pixel centre.
    fn native_to_model(self, x: u32, y: u32) -> [f32; 2] {
        [
            ((x - self.crop.x) as f32 + 0.5) / self.scale[0] - 0.5,
            ((y - self.crop.y) as f32 + 0.5) / self.scale[1] - 0.5,
        ]
    }

    fn model_index(self, x: u32, y: u32) -> usize {
        let [width, height] = self.size;
        let model_x = (((x - self.crop.x) as f32 / self.scale[0]) as usize).min(width - 1);
        let model_y = (((y - self.crop.y) as f32 / self.scale[1]) as usize).min(height - 1);
        model_y * width + model_x
    }

    /// Model-resolution mask: a model pixel is masked when any native pixel
    /// it covers is unfilled, so no fragment of the object stays visible.
    /// Grow the input mask to hide downsampling bleed at the edge.
    fn model_mask(self, unfilled: &RemoveMask) -> Vec<bool> {
        let [width, height] = self.size;
        let mut mask = vec![false; width * height];
        if let Some(overlap) = unfilled.bounds.intersect(self.crop) {
            for y in overlap.y..overlap.bottom() {
                for x in overlap.x..overlap.right() {
                    if unfilled.contains_global(x, y) {
                        mask[self.model_index(x, y)] = true;
                    }
                }
            }
        }
        let radius = (self.padding() / self.scale[0].min(self.scale[1]))
            .ceil()
            .max(1.0) as usize;
        dilate_square(&mask, width, height, radius)
    }
}

/// Separable Gaussian blur of interleaved RGB with clamped edges.
fn gaussian_blur_rgb(rgb: &[f32], width: usize, height: usize, sigma: f32) -> Vec<f32> {
    let radius = (sigma * 3.0).ceil() as isize;
    let kernel = (-radius..=radius)
        .map(|offset| (-(offset * offset) as f32 / (2.0 * sigma * sigma)).exp())
        .collect::<Vec<_>>();
    let total = kernel.iter().sum::<f32>();
    let kernel = kernel
        .iter()
        .map(|weight| weight / total)
        .collect::<Vec<_>>();
    let pass = |source: &[f32], horizontal: bool| {
        let mut out = vec![0.0f32; source.len()];
        out.par_chunks_mut(width * 3)
            .enumerate()
            .for_each(|(y, out_row)| {
                for x in 0..width {
                    let mut sum = [0.0f32; 3];
                    for (tap, weight) in kernel.iter().enumerate() {
                        let offset = tap as isize - radius;
                        let (sample_x, sample_y) = if horizontal {
                            (
                                (x as isize + offset).clamp(0, width as isize - 1) as usize,
                                y,
                            )
                        } else {
                            (
                                x,
                                (y as isize + offset).clamp(0, height as isize - 1) as usize,
                            )
                        };
                        let index = (sample_y * width + sample_x) * 3;
                        for channel in 0..3 {
                            sum[channel] += source[index + channel] * weight;
                        }
                    }
                    out_row[x * 3..x * 3 + 3].copy_from_slice(&sum);
                }
            });
        out
    };
    pass(&pass(rgb, true), false)
}

/// Edge-preserving bilateral denoise of the planar model input of `size`,
/// over context pixels only. The range sigma follows the measured noise, so
/// clean images are left nearly untouched while grain is removed without
/// softening edges.
fn denoise_model_input(planar: &mut [f32], model_mask: &[bool], size: [usize; 2]) {
    let [width, height] = size;
    let plane = width * height;
    let luma_at = |values: &[f32], index: usize| {
        luma([
            values[index],
            values[plane + index],
            values[2 * plane + index],
        ])
    };
    // Robust noise estimate: median absolute deviation from the 3x3 mean.
    let lumas: Vec<f32> = (0..plane)
        .into_par_iter()
        .map(|index| luma_at(planar, index))
        .collect();
    let mut deviations = Vec::with_capacity(plane);
    for y in 1..height.saturating_sub(1) {
        for x in 1..width.saturating_sub(1) {
            let index = y * width + x;
            if model_mask[index] {
                continue;
            }
            let mean = (0..9)
                .map(|tap| lumas[(y + tap / 3 - 1) * width + x + tap % 3 - 1])
                .sum::<f32>()
                / 9.0;
            deviations.push((lumas[index] - mean).abs());
        }
    }
    if deviations.is_empty() {
        return;
    }
    let middle = deviations.len() / 2;
    let median = *deviations.select_nth_unstable_by(middle, f32::total_cmp).1;
    // 1.4826 turns a MAD into a standard deviation; 1.06 undoes the 3x3 mean.
    let noise = median * 1.4826 * 1.06;
    let range_sigma = (noise * DENOISE_RANGE_PER_NOISE).max(1e-3);

    let source = planar.to_vec();
    let spatial = (0..=2 * DENOISE_RADIUS)
        .map(|offset| {
            let distance = offset as f32 - DENOISE_RADIUS as f32;
            (-(distance * distance) / (2.0 * DENOISE_SPATIAL_SIGMA * DENOISE_SPATIAL_SIGMA)).exp()
        })
        .collect::<Vec<_>>();
    let spatial_span = 2 * DENOISE_RADIUS + 1;
    let mut spatial_2d = vec![0.0f32; spatial_span * spatial_span];
    for dy in 0..spatial_span {
        for dx in 0..spatial_span {
            spatial_2d[dy * spatial_span + dx] = spatial[dx] * spatial[dy];
        }
    }
    let (plane_r, rest) = planar.split_at_mut(plane);
    let (plane_g, plane_b) = rest.split_at_mut(plane);
    let inv_two_range_sq = 1.0 / (2.0 * range_sigma * range_sigma);
    plane_r
        .par_chunks_mut(width)
        .zip(plane_g.par_chunks_mut(width))
        .zip(plane_b.par_chunks_mut(width))
        .enumerate()
        .for_each(|(y, ((row_r, row_g), row_b))| {
            let y_min = y.saturating_sub(DENOISE_RADIUS);
            let y_max = (y + DENOISE_RADIUS + 1).min(height);
            for x in 0..width {
                let index = y * width + x;
                if model_mask[index] {
                    continue;
                }
                let center = [
                    source[index],
                    source[plane + index],
                    source[2 * plane + index],
                ];
                let mut sum = [0.0f32; 3];
                let mut total = 0.0f32;
                let x_min = x.saturating_sub(DENOISE_RADIUS);
                let x_max = (x + DENOISE_RADIUS + 1).min(width);
                for neighbor_y in y_min..y_max {
                    let wy_row = &spatial_2d[(neighbor_y + DENOISE_RADIUS - y) * spatial_span..];
                    for neighbor_x in x_min..x_max {
                        let neighbor = neighbor_y * width + neighbor_x;
                        if model_mask[neighbor] {
                            continue;
                        }
                        let value = [
                            source[neighbor],
                            source[plane + neighbor],
                            source[2 * plane + neighbor],
                        ];
                        // Mean over channels, comparable to the per-channel noise.
                        let difference = ((value[0] - center[0]).powi(2)
                            + (value[1] - center[1]).powi(2)
                            + (value[2] - center[2]).powi(2))
                            / 3.0;
                        let weight = wy_row[neighbor_x + DENOISE_RADIUS - x]
                            * (-difference * inv_two_range_sq).exp();
                        sum[0] += value[0] * weight;
                        sum[1] += value[1] * weight;
                        sum[2] += value[2] * weight;
                        total += weight;
                    }
                }
                row_r[x] = sum[0] / total;
                row_g[x] = sum[1] / total;
                row_b[x] = sum[2] / total;
            }
        });
}

/// Grows a binary mask by `radius` pixels in every direction (square
/// structuring element, applied separably in O(width * height) time).
fn dilate_square(mask: &[bool], width: usize, height: usize, radius: usize) -> Vec<bool> {
    if width == 0 || height == 0 || radius == 0 {
        return mask.to_vec();
    }
    let mut rows = vec![false; mask.len()];
    rows.par_chunks_mut(width)
        .zip(mask.par_chunks(width))
        .for_each(|(dst, src)| {
            let init_end = (radius + 1).min(width);
            let mut count: usize = src[..init_end].iter().map(|&v| usize::from(v)).sum();
            for x in 0..width {
                dst[x] = count > 0;
                if x >= radius {
                    count -= usize::from(src[x - radius]);
                }
                if x + radius + 1 < width {
                    count += usize::from(src[x + radius + 1]);
                }
            }
        });
    let mut out = vec![false; mask.len()];
    const VERTICAL_BAND_ROWS: usize = 128;
    let band_rows = VERTICAL_BAND_ROWS.max(radius.saturating_mul(2).saturating_add(1));
    out.par_chunks_mut(band_rows * width)
        .enumerate()
        .for_each(|(band_index, band_out)| {
            let y_start = band_index * band_rows;
            let y_end = y_start + band_out.len() / width;
            let mut counts = vec![0u32; width];
            let init_top = y_start.saturating_sub(radius);
            let init_bottom = (y_start + radius).min(height - 1);
            for y in init_top..=init_bottom {
                let row = &rows[y * width..(y + 1) * width];
                for (count, &value) in counts.iter_mut().zip(row) {
                    *count += u32::from(value);
                }
            }
            for (local_y, y) in (y_start..y_end).enumerate() {
                let dst = &mut band_out[local_y * width..(local_y + 1) * width];
                for (cell, &count) in dst.iter_mut().zip(&counts) {
                    *cell = count > 0;
                }
                if y >= radius {
                    let leaving = &rows[(y - radius) * width..(y - radius + 1) * width];
                    for (count, &value) in counts.iter_mut().zip(leaving) {
                        *count -= u32::from(value);
                    }
                }
                if y + radius + 1 < height {
                    let entering = &rows[(y + radius + 1) * width..(y + radius + 2) * width];
                    for (count, &value) in counts.iter_mut().zip(entering) {
                        *count += u32::from(value);
                    }
                }
            }
        });
    out
}

/// The rendered crop as a linear scene image of the model input's `size`.
/// The render fits the longer side, so only Big-LaMa's square stretches it.
fn scene_at_model_resolution(
    scene: &ResizedRemoveSceneCrop,
    size: [u32; 2],
) -> Result<Rgb32FImage> {
    let longest = size[0].max(size[1]);
    anyhow::ensure!(
        scene.width <= longest
            && scene.height <= longest
            && scene.pixels.len() == scene.width as usize * scene.height as usize * 3,
        "Remove working scene {}x{} is invalid",
        scene.width,
        scene.height,
    );
    let image: Rgb32FImage = ImageBuffer::from_raw(scene.width, scene.height, scene.pixels.clone())
        .context("construct Remove working scene")?;
    if [scene.width, scene.height] == size {
        return Ok(image);
    }
    Ok(image::imageops::resize(
        &image,
        size[0],
        size[1],
        FilterType::Lanczos3,
    ))
}

/// Exposure for the model's view, metered on the context the model keeps so
/// the brightness of the removed object does not shift it.
fn metered_view_gain(raw: &LoadedRaw, scene: &Rgb32FImage, model_mask: &[bool]) -> f32 {
    let context = scene
        .pixels()
        .zip(model_mask)
        .filter(|(_, masked)| !**masked)
        .flat_map(|(pixel, _)| pixel.0)
        .collect::<Vec<_>>();
    if context.len() / 3 >= MIN_METERED_PIXELS {
        remove_model_view_gain(raw, &context)
    } else {
        remove_model_view_gain(raw, scene.as_raw())
    }
}

fn run_big_lama(
    model_path: &Path,
    image_values: Vec<f32>,
    mask_values: Vec<f32>,
) -> Result<Rgb32FImage> {
    let edge = BIG_LAMA_INPUT_EDGE as usize;
    let plane = edge * edge;
    let image_tensor = Tensor::from_array(([1usize, 3, edge, edge], image_values))
        .context("create Big-LaMa image tensor")?;
    let mask_tensor = Tensor::from_array(([1usize, 1, edge, edge], mask_values))
        .context("create Big-LaMa mask tensor")?;
    let values = with_model_session(
        AiModel::BigLama,
        model_path,
        AiModel::BigLama.spec().session,
        AiModel::BigLama.spec().retention,
        |session| {
            session.run_with_fallback(
                "Big-LaMa Remove ONNX inference",
                |ort_session, _accelerated| {
                    let outputs = ort_session
                        .run(ort::inputs![&image_tensor, &mask_tensor])
                        .context("run Big-LaMa ONNX inference")?;
                    let output = outputs
                        .values()
                        .next()
                        .context("Big-LaMa returned no output tensor")?;
                    let (shape, values) = output
                        .try_extract_tensor::<f32>()
                        .context("read Big-LaMa output tensor")?;
                    anyhow::ensure!(
                        shape.as_ref() == [1, 3, edge as i64, edge as i64],
                        "unexpected Big-LaMa output shape {shape:?}"
                    );
                    anyhow::ensure!(
                        values.len() == plane * 3 && values.iter().all(|value| value.is_finite()),
                        "Big-LaMa output tensor is invalid"
                    );
                    Ok(values.to_vec())
                },
            )
        },
    )?;
    let mut interleaved = vec![0.0f32; plane * 3];
    interleaved
        .par_chunks_mut(3)
        .enumerate()
        .for_each(|(index, pixel)| {
            pixel[0] = (values[index] / 255.0).clamp(0.0, 1.0);
            pixel[1] = (values[plane + index] / 255.0).clamp(0.0, 1.0);
            pixel[2] = (values[2 * plane + index] / 255.0).clamp(0.0, 1.0);
        });
    ImageBuffer::from_raw(BIG_LAMA_INPUT_EDGE, BIG_LAMA_INPUT_EDGE, interleaved)
        .context("construct Big-LaMa output image")
}

/// Bicubic (Catmull-Rom) sample at continuous pixel coordinates, where pixel
/// `i` is centred on `i`. Sharper than bilinear when the model ran downscaled.
fn sample_catmull_rom(image: &Rgb32FImage, x: f32, y: f32) -> [f32; 3] {
    fn weights(t: f32) -> [f32; 4] {
        let t2 = t * t;
        let t3 = t2 * t;
        [
            0.5 * (-t3 + 2.0 * t2 - t),
            0.5 * (3.0 * t3 - 5.0 * t2 + 2.0),
            0.5 * (-3.0 * t3 + 4.0 * t2 + t),
            0.5 * (t3 - t2),
        ]
    }
    let (width, height) = (image.width() as i64, image.height() as i64);
    let (base_x, base_y) = (x.floor(), y.floor());
    let weights_x = weights(x - base_x);
    let weights_y = weights(y - base_y);
    let mut sum = [0.0f32; 3];
    for (row, weight_y) in weights_y.iter().enumerate() {
        let sample_y = (base_y as i64 + row as i64 - 1).clamp(0, height - 1) as u32;
        for (column, weight_x) in weights_x.iter().enumerate() {
            let sample_x = (base_x as i64 + column as i64 - 1).clamp(0, width - 1) as u32;
            let pixel = image.get_pixel(sample_x, sample_y);
            for channel in 0..3 {
                sum[channel] += pixel[channel] * weight_x * weight_y;
            }
        }
    }
    sum
}
