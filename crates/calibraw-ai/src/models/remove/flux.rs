//! FLUX.2 Klein 4B with fal's removal adapter, exported by RapidOne.
//! Apache-2.0, see THIRD_PARTY_NOTICES.md. The pass's own pixels condition
//! four flow-matching steps that generate an image of the same size, so the
//! reference and the result line up token for token. Only the selected
//! sensor sites become a patch.

use super::{ensure_not_cancelled, RemoveProgress, RemoveQuality};
use crate::jobs::{JobContext, ModelFiles};
use crate::pipeline::{NativeRect, RemoveStroke};
use crate::placement::{fit_together_on_dedicated_gpu, FallbackSession, SessionOptions};
use crate::registry::artifact::artifact_is_present;
use crate::registry::{AiModel, FLUX_PROMPT, FLUX_TRANSFORMER_1024_GPU_MEMORY, FLUX_WEIGHTS};
use crate::slot::{acquire_model_session, with_model_session, ModelSessionGuard};
use anyhow::{Context, Result};
use image::Rgb32FImage;
use ort::session::SessionOutputs;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const MODELS: [AiModel; 3] = [
    AiModel::FluxEncoder,
    AiModel::FluxTransformer,
    AiModel::FluxDecoder,
];
const FOLDER: &str = "flux-remove-1";
/// Pixels per latent cell along each axis.
const STRIDE: usize = 16;
const CHANNELS: usize = 128;
const PROMPT_TOKENS: usize = 512;
const PROMPT_WIDTH: usize = 7680;
const STEPS: usize = 4;
/// Latent cells along each side of a VAE tile: 512 pixels. Larger inputs
/// exceed WebGPU's storage buffer limits in one pass, so the VAE runs on
/// tiles that share half their width with each neighbour.
const VAE_TILE: usize = 512 / STRIDE;
/// The input edge the registry's transformer memory is measured at.
const MEASURED_EDGE: u32 = 512;

pub(super) fn present(root: &Path) -> bool {
    let dir = root.join(FOLDER);
    MODELS
        .map(|model| model.spec().artifact)
        .into_iter()
        .chain([FLUX_PROMPT.artifact, FLUX_WEIGHTS.artifact])
        .all(|a| artifact_is_present(&dir.join(a.cache_filename), a))
}

pub(super) fn download_bytes() -> u64 {
    MODELS
        .iter()
        .map(|model| model.spec().artifact.bytes)
        .sum::<u64>()
        + FLUX_WEIGHTS.artifact.bytes
        + FLUX_PROMPT.artifact.bytes
}

pub(super) struct Flux<'a> {
    /// The longest input side, in pixels: larger crops are scaled to fit.
    max_edge: u32,
    prompt: Tensor<f32>,
    sessions: Sessions,
    cancel: &'a AtomicBool,
}

impl<'a> Flux<'a> {
    pub(super) fn prepare(
        root: &Path,
        quality: RemoveQuality,
        files: ModelFiles,
        job: &'a JobContext<RemoveStroke, RemoveProgress>,
    ) -> Result<Self> {
        let dir = root.join(FOLDER);
        std::fs::create_dir_all(&dir).context("create FLUX model directory")?;
        for model in MODELS {
            let spec = model.spec();
            job.install(spec, &dir.join(spec.artifact.cache_filename), files)?;
        }
        // Verify external data too, before ORT resolves it beside the graph.
        for file in [FLUX_PROMPT, FLUX_WEIGHTS] {
            job.install_package(&file, &dir.join(file.artifact.cache_filename), files)?;
        }
        let bytes = std::fs::read(dir.join(FLUX_PROMPT.artifact.cache_filename))
            .context("read FLUX instruction")?;
        let values = bytes
            .chunks_exact(4)
            .map(|p| f32::from_le_bytes([p[0], p[1], p[2], p[3]]))
            .collect::<Vec<_>>();
        let prompt = Tensor::from_array(([1usize, PROMPT_TOKENS, PROMPT_WIDTH], values))
            .context("create FLUX instruction tensor")?;
        let max_edge = quality.pass_edge();
        let together = fit_together_on_dedicated_gpu(&[
            AiModel::FluxEncoder.session_options(),
            transformer_options(max_edge),
            AiModel::FluxDecoder.session_options(),
        ]);
        calibraw_core::diagnostics::record(format!(
            "FLUX Remove loads its models {}",
            if together {
                "together for the whole job"
            } else {
                "one at a time"
            }
        ));
        Ok(Self {
            max_edge,
            prompt,
            sessions: Sessions {
                dir,
                max_edge,
                input_edge: max_edge,
                held: together.then_some(None),
            },
            cancel: job.cancellation(),
        })
    }

    /// The model input for `crop`: the crop's own size where its longer side
    /// fits `max_edge`, otherwise scaled to fit it, with each side rounded to
    /// whole latent cells. Native passes have such sizes already, so they
    /// run without resampling.
    pub(super) fn input_size(&self, crop: NativeRect) -> [u32; 2] {
        let longest = crop.width.max(crop.height).max(1);
        let scale = (f64::from(self.max_edge) / f64::from(longest)).min(1.0);
        [crop.width, crop.height].map(|side| {
            let cells = (f64::from(side) * scale / STRIDE as f64).round().max(1.0);
            cells as u32 * STRIDE as u32
        })
    }

    /// Fills the masked pixels of `image`, planar sRGB in [0, 1] of `size`,
    /// returning a whole generated image of the same size.
    pub(super) fn fill(
        &mut self,
        image: &[f32],
        mask: &[bool],
        size: [u32; 2],
    ) -> Result<Rgb32FImage> {
        let grid = Grid::of(size)?;
        anyhow::ensure!(
            mask.len() == grid.pixels() && image.len() == 3 * mask.len(),
            "FLUX input does not match its {}x{} size",
            size[0],
            size[1]
        );
        self.sessions.input_edge = size[0].max(size[1]);
        let reference = encode(&mut self.sessions, image, mask, grid, self.cancel)?;
        ensure_not_cancelled(self.cancel)?;
        let latents = transform(
            &mut self.sessions,
            &self.prompt,
            &reference,
            grid,
            self.cancel,
        )?;
        ensure_not_cancelled(self.cancel)?;
        decode(&mut self.sessions, &latents, grid, self.cancel)
    }
}

/// The transformer's session options for inputs up to `edge` pixels a side.
fn transformer_options(edge: u32) -> SessionOptions {
    let options = AiModel::FluxTransformer.session_options();
    if edge > MEASURED_EDGE {
        options.with_gpu_memory(FLUX_TRANSFORMER_1024_GPU_MEMORY)
    } else {
        options
    }
}

/// How a Remove job holds FLUX's three sessions.
struct Sessions {
    dir: PathBuf,
    /// The longest input side of the job and of the current pass. A
    /// transformer loaded for one pass is placed for that pass's input, one
    /// kept for the job for the job's largest.
    max_edge: u32,
    input_edge: u32,
    /// `None` where each stage loads its model alone, which unloads after it.
    /// Otherwise the lease that keeps all three loaded for the whole job, on
    /// a discrete GPU with room for them, so its passes load nothing again.
    /// Holding it keeps other AI jobs waiting until the Remove job ends.
    held: Option<Option<ModelSessionGuard>>,
}

impl Sessions {
    fn run<T>(
        &mut self,
        model: AiModel,
        run: impl FnOnce(&mut FallbackSession) -> Result<T>,
    ) -> Result<T> {
        let source = self.dir.join(model.spec().artifact.cache_filename);
        let options = match (model, &self.held) {
            (AiModel::FluxTransformer, Some(_)) => transformer_options(self.max_edge),
            (AiModel::FluxTransformer, None) => transformer_options(self.input_edge),
            _ => model.session_options(),
        };
        let retention = model.spec().retention;
        let Some(held) = &mut self.held else {
            return with_model_session(model, source, options, retention, run);
        };
        let lease = match held.take() {
            Some(mut lease) => {
                lease.switch_to(model, &source, options, retention)?;
                lease
            }
            None => acquire_model_session(model, &source, options, retention)?,
        };
        run(held.insert(lease))
    }
}

/// An input's size in latent cells.
#[derive(Clone, Copy)]
struct Grid {
    width: usize,
    height: usize,
}

impl Grid {
    fn of(size: [u32; 2]) -> Result<Self> {
        let [width, height] = size.map(|side| side as usize);
        anyhow::ensure!(
            width > 0 && height > 0 && width % STRIDE == 0 && height % STRIDE == 0,
            "FLUX input {width}x{height} is not whole latent cells"
        );
        Ok(Self {
            width: width / STRIDE,
            height: height / STRIDE,
        })
    }

    fn cells(self) -> usize {
        self.width * self.height
    }

    fn pixels(self) -> usize {
        self.cells() * STRIDE * STRIDE
    }

    /// VAE tiles as `(x, width, y, height)` in latent cells, row by row.
    fn tiles(self) -> Vec<(usize, usize, usize, usize)> {
        let columns = tile_spans(self.width);
        tile_spans(self.height)
            .into_iter()
            .flat_map(|(y, height)| columns.iter().map(move |&(x, width)| (x, width, y, height)))
            .collect()
    }
}

/// Spans of at most `VAE_TILE` cells covering `length`, each sharing at least
/// half of itself with the next.
fn tile_spans(length: usize) -> Vec<(usize, usize)> {
    let tile = VAE_TILE.min(length);
    let last = length - tile;
    let mut starts = (0..=last).step_by(tile / 2).collect::<Vec<_>>();
    if starts.last() != Some(&last) {
        starts.push(last);
    }
    starts.into_iter().map(|start| (start, tile)).collect()
}

/// Blend weight of position `index` in a tile spanning `start..start + tile`
/// of `length`: a linear ramp over the half that overlaps a neighbour, 1 at
/// the image's edges and wherever no neighbour overlaps. Callers divide by
/// the summed weights, which is exactly 1 under a single tile.
fn weight(index: usize, start: usize, tile: usize, length: usize) -> f32 {
    let half = tile / 2;
    if start > 0 && index < half {
        index as f32 / (half - 1) as f32
    } else if start + tile < length && index >= half {
        (tile - 1 - index) as f32 / (half - 1) as f32
    } else {
        1.0
    }
}

/// The reference latents as row-major tokens of `CHANNELS`. The hole is mid
/// grey, as in RapidOne; `image` is planar and `mask` one plane.
fn encode(
    sessions: &mut Sessions,
    image: &[f32],
    mask: &[bool],
    grid: Grid,
    cancel: &AtomicBool,
) -> Result<Vec<f32>> {
    let input = image
        .chunks_exact(mask.len())
        .flat_map(|plane| plane.iter().zip(mask))
        .map(|(&value, &masked)| {
            let value = if masked { 128.0 / 255.0 } else { value };
            value * 2.0 - 1.0
        })
        .collect::<Vec<_>>();
    let width = grid.width * STRIDE;
    let plane = mask.len();
    let tiles = grid.tiles();
    // One tile's latents are the result as they are.
    let single = tiles.len() == 1;
    let mut tokens = vec![0.0f32; grid.cells() * CHANNELS];
    let mut weights = vec![0.0f32; grid.cells()];
    sessions.run(AiModel::FluxEncoder, |session| {
        for &(x0, tile_width, y0, tile_height) in &tiles {
            ensure_not_cancelled(cancel)?;
            let (pixel_width, pixel_height) = (tile_width * STRIDE, tile_height * STRIDE);
            let mut tile = Vec::with_capacity(3 * pixel_width * pixel_height);
            for channel in 0..3 {
                for y in 0..pixel_height {
                    let start = channel * plane + (y0 * STRIDE + y) * width + x0 * STRIDE;
                    tile.extend_from_slice(&input[start..start + pixel_width]);
                }
            }
            let tensor = Tensor::from_array(([1usize, 3, pixel_height, pixel_width], tile))
                .context("create FLUX reference tensor")?;
            let shape = [1, CHANNELS, tile_height, tile_width];
            let latents = session.run_with_fallback("encode FLUX reference", |ort, _| {
                let result = ort.run(ort::inputs![&tensor])?;
                Ok(output(&result, &shape)?.to_vec())
            })?;
            let cells = tile_width * tile_height;
            for y in 0..tile_height {
                let wy = weight(y, y0, tile_height, grid.height);
                for x in 0..tile_width {
                    let cell = (y0 + y) * grid.width + x0 + x;
                    let token = &mut tokens[cell * CHANNELS..][..CHANNELS];
                    // NCHW latent planes to row-major tokens.
                    let values = (0..CHANNELS).map(|c| latents[c * cells + y * tile_width + x]);
                    if single {
                        token.iter_mut().zip(values).for_each(|(t, v)| *t = v);
                        continue;
                    }
                    let w = wy * weight(x, x0, tile_width, grid.width);
                    weights[cell] += w;
                    token.iter_mut().zip(values).for_each(|(t, v)| *t += w * v);
                }
            }
        }
        Ok(())
    })?;
    if !single {
        for (token, total) in tokens.chunks_exact_mut(CHANNELS).zip(&weights) {
            token.iter_mut().for_each(|value| *value /= total);
        }
    }
    Ok(tokens)
}

/// Four Euler steps from deterministic noise to the result's latent tokens.
/// The reference tokens take the result's positions on their own plane.
fn transform(
    sessions: &mut Sessions,
    prompt: &Tensor<f32>,
    reference: &[f32],
    grid: Grid,
    cancel: &AtomicBool,
) -> Result<Vec<f32>> {
    let count = grid.cells();
    let tokens = 2 * count;
    let mut positions = Vec::with_capacity(tokens * 4);
    for plane in [0, 10] {
        for y in 0..grid.height {
            for x in 0..grid.width {
                positions.extend_from_slice(&[plane, y as i64, x as i64, 0]);
            }
        }
    }
    let image_ids = Tensor::from_array(([1usize, tokens, 4], positions))
        .context("create FLUX image positions")?;
    let text_ids = Tensor::from_array((
        [1usize, PROMPT_TOKENS, 4],
        (0..PROMPT_TOKENS as i64)
            .flat_map(|i| [0, 0, 0, i])
            .collect::<Vec<_>>(),
    ))
    .context("create FLUX text positions")?;
    let sigma = schedule(count);
    let mut latent = initial_noise(count * CHANNELS);
    sessions.run(AiModel::FluxTransformer, |session| {
        for step in 0..STEPS {
            ensure_not_cancelled(cancel)?;
            let time = Tensor::from_array(([1usize], vec![sigma[step]]))?;
            let input = Tensor::from_array((
                [1usize, tokens, CHANNELS],
                [latent.as_slice(), reference].concat(),
            ))?;
            // Commit an Euler update only after the provider succeeds.
            // A failed GPU step can then retry on CPU with identical inputs.
            let velocity = session.run_with_fallback("FLUX removal step", |ort, _| {
                let result = ort.run(ort::inputs![
                    "hidden_states" => &input,
                    "encoder_hidden_states" => prompt,
                    "timestep" => &time,
                    "img_ids" => &image_ids,
                    "txt_ids" => &text_ids
                ])?;
                let values = output(&result, &[1, tokens, CHANNELS])?;
                Ok(values[..latent.len()].to_vec())
            })?;
            let dt = sigma[step + 1] - sigma[step];
            for (value, v) in latent.iter_mut().zip(velocity) {
                *value += dt * v;
            }
        }
        Ok(())
    })?;
    Ok(latent)
}

/// The result image from its latent tokens, in [0, 1].
fn decode(
    sessions: &mut Sessions,
    latents: &[f32],
    grid: Grid,
    cancel: &AtomicBool,
) -> Result<Rgb32FImage> {
    let (width, height) = (grid.width * STRIDE, grid.height * STRIDE);
    let mut rgb = Rgb32FImage::new(width as u32, height as u32);
    let mut weights = vec![0.0f32; width * height];
    sessions.run(AiModel::FluxDecoder, |session| {
        for (x0, tile_width, y0, tile_height) in grid.tiles() {
            ensure_not_cancelled(cancel)?;
            let mut planar = vec![0.0; CHANNELS * tile_width * tile_height];
            for j in 0..tile_height {
                for i in 0..tile_width {
                    let p = ((y0 + j) * grid.width + x0 + i) * CHANNELS;
                    for c in 0..CHANNELS {
                        planar[(c * tile_height + j) * tile_width + i] = latents[p + c];
                    }
                }
            }
            let tensor = Tensor::from_array(([1usize, CHANNELS, tile_height, tile_width], planar))
                .context("create FLUX latent tensor")?;
            let (pixel_width, pixel_height) = (tile_width * STRIDE, tile_height * STRIDE);
            let decoded = session.run_with_fallback("decode FLUX removal", |ort, _| {
                let result = ort.run(ort::inputs![&tensor])?;
                Ok(output(&result, &[1, 3, pixel_height, pixel_width])?.to_vec())
            })?;
            let (left, top) = (x0 * STRIDE, y0 * STRIDE);
            for j in 0..pixel_height {
                let wy = weight(j, top, pixel_height, height);
                for i in 0..pixel_width {
                    let w = wy * weight(i, left, pixel_width, width);
                    weights[(top + j) * width + left + i] += w;
                    let out = rgb.get_pixel_mut((left + i) as u32, (top + j) as u32);
                    for c in 0..3 {
                        out[c] +=
                            w * (decoded[(c * pixel_height + j) * pixel_width + i] + 1.0) * 0.5;
                    }
                }
            }
        }
        Ok(())
    })?;
    for (pixel, total) in rgb.pixels_mut().zip(&weights) {
        pixel.0.iter_mut().for_each(|value| *value /= total);
    }
    Ok(rgb)
}

fn output<'a>(outputs: &'a SessionOutputs<'_>, shape: &[usize]) -> Result<&'a [f32]> {
    anyhow::ensure!(outputs.len() == 1, "expected one FLUX output");
    let (dims, values) = outputs[0].try_extract_tensor::<f32>()?;
    anyhow::ensure!(
        dims.iter().copied().eq(shape.iter().map(|&v| v as i64)),
        "unexpected FLUX tensor {dims:?}"
    );
    anyhow::ensure!(
        values.iter().all(|v| v.is_finite()),
        "FLUX returned invalid pixels"
    );
    Ok(values)
}

// FLUX.2 Klein's empirical shift for image sequences up to 4300 tokens.
// Reference tokens do not contribute to the shift.
fn schedule(tokens: usize) -> [f32; STEPS + 1] {
    let n = tokens as f64;
    let low = 8.73809524e-5 * n + 1.89833333;
    let high = 0.00016927 * n + 0.45666666;
    let shift = (low + (high - low) * (STEPS as f64 - 10.0) / 190.0).exp();
    std::array::from_fn(|i| {
        if i == STEPS {
            return 0.0;
        }
        let s = 1.0 - i as f64 / STEPS as f64;
        (shift / (shift + 1.0 / s - 1.0)) as f32
    })
}

// Deterministic SplitMix64 uniforms and Box-Muller pairs give a repeatable
// Gaussian starting point without saving a random seed in every stroke.
fn initial_noise(len: usize) -> Vec<f32> {
    let mut state = 42u64;
    let mut uniform = || {
        state = state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        (((z ^ (z >> 31)) >> 40) as f64 + 0.5) / 16777216.0
    };
    let mut result = Vec::with_capacity(len);
    for _ in 0..len / 2 {
        let r = (-2.0 * uniform().ln()).sqrt();
        let (sin, cos) = (std::f64::consts::TAU * uniform()).sin_cos();
        result.extend_from_slice(&[(r * cos) as f32, (r * sin) as f32]);
    }
    result
}
