//! Subject masks from BiRefNet General-Lite.

use super::mask_refine::{self, MaskCrop};
use super::masks::mask_model_retention;
use super::{normalized_rgb_input, sigmoid_probability};
use crate::config::{MemoryClass, CAPABILITIES};
use crate::placement::FallbackSession;
use crate::registry::install::ModelPresence;
use crate::registry::{AiModel, ModelInfo};
use crate::slot::with_model_session;
use anyhow::{Context, Result};
use image::{imageops::FilterType, ImageBuffer, Luma, Rgba};
use ort::value::Tensor;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Numeric format of the subject model file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SubjectModelPrecision {
    #[default]
    Float32,
    /// For GPU sessions. CPU providers have few float16 kernels and run it
    /// about 30% slower than `Float32`.
    Float16,
}

impl SubjectModelPrecision {
    /// The precision for `quality`'s masks with the current settings:
    /// float16 where the parity harness confirmed it on the GPU provider
    /// (`SubjectMaskQuality::float16_on_gpu`) and sessions are expected on
    /// it, i.e. with GPU acceleration enabled and Automatic mode's runtime
    /// built with a GPU provider. A manually selected runtime is not known
    /// before it loads, so it keeps float32, as do devices without
    /// `AiCapabilities::float16_gpu_models`.
    pub fn for_current_sessions(quality: SubjectMaskQuality, manual_runtime: bool) -> Self {
        let gpu = quality.float16_on_gpu()
            && CAPABILITIES.float16_gpu_models
            && !manual_runtime
            && crate::runtime::ai_sessions_may_use_gpu(false);
        if gpu {
            Self::Float16
        } else {
            Self::Float32
        }
    }
}

/// How much work a subject mask may take. Serialized in the performance
/// settings; keep the names stable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectMaskQuality {
    /// The 768 x 768 model or its float16 conversion, one pass, plus the
    /// crop pass for a small subject.
    Low,
    /// The 1024 x 1024 model or its float16 conversion, one pass, plus the
    /// crop pass for a small subject.
    #[default]
    Medium,
    /// `Medium`'s model, always with the crop pass. Needs
    /// `MemoryClass::Standard`.
    High,
}

impl SubjectMaskQuality {
    /// The qualities this device offers.
    pub const AVAILABLE: &'static [Self] = Self::available(CAPABILITIES.memory);

    const fn available(memory: MemoryClass) -> &'static [Self] {
        match memory {
            MemoryClass::Constrained => &[Self::Low, Self::Medium],
            MemoryClass::Standard => &[Self::Low, Self::Medium, Self::High],
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }

    pub const fn model(self, precision: SubjectModelPrecision) -> ModelInfo {
        self.ai_model(precision).spec().info()
    }

    pub(crate) const fn ai_model(self, precision: SubjectModelPrecision) -> AiModel {
        match (self, precision) {
            (Self::Low, SubjectModelPrecision::Float32) => AiModel::BiRefNetLow,
            (Self::Low, SubjectModelPrecision::Float16) => AiModel::BiRefNetLowFp16,
            (Self::Medium | Self::High, SubjectModelPrecision::Float32) => AiModel::BiRefNet,
            (Self::Medium | Self::High, SubjectModelPrecision::Float16) => AiModel::BiRefNetFp16,
        }
    }

    /// Whether this quality's masks use the float16 conversion when they are
    /// expected on the GPU: where the parity harness confirmed it on the GPU
    /// provider. On the WebGPU provider of `registry::measured_peak`'s
    /// machine, Low's masks reached an IoU of 0.995 against the float32 CPU
    /// goldens and Medium's 0.984, where the harness asks for 0.995. Float16
    /// takes 60% of the GPU memory and is about as fast.
    const fn float16_on_gpu(self) -> bool {
        matches!(self, Self::Low)
    }

    const fn crop_refinement(self) -> bool {
        matches!(self, Self::High)
    }
}

/// Which of the model's files is on disk, without hashing it
/// (`ModelSpec::is_present`).
pub fn birefnet_model_presence(
    quality: SubjectMaskQuality,
    precision: SubjectModelPrecision,
    path: &Path,
) -> ModelPresence {
    quality.ai_model(precision).spec().presence(path)
}

/// Runs BiRefNet over the full frame, then once more over the subject's
/// bounding crop for finer boundary detail: for `High` with standard memory
/// when the crop magnifies the subject, and at every quality when the subject
/// is small in the frame.
///
/// The returned mask keeps at least the model's native resolution (`edge` on
/// the longer side, preserving aspect ratio) so a small fallback preview source
/// never discards BiRefNet's native boundary sharpness.
pub(super) fn subject_mask(
    model_path: &Path,
    image: &ImageBuffer<Rgba<u8>, Vec<u8>>,
    quality: SubjectMaskQuality,
    precision: SubjectModelPrecision,
) -> Result<(u32, u32, Vec<u8>)> {
    let (img_w, img_h) = image.dimensions();
    let model = quality.ai_model(precision);
    let spec = model.spec();
    let edge = spec.input.edge();
    let (out_w, out_h) = subject_output_dimensions(img_w, img_h, edge);
    let crop_refinement =
        subject_crop_refinement_enabled(quality.crop_refinement(), CAPABILITIES.memory);
    // Both passes share one session, so a one-shot session loads only once.
    let mask = with_model_session(
        model,
        model_path,
        spec.session,
        mask_model_retention(true),
        |session| {
            let mut mask = infer_birefnet(session, image, edge, (out_w, out_h))?;
            let crop =
                mask_refine::mask_crop_above(&mask, out_w, out_h, 32, 0.20).filter(|&crop| {
                    let small = is_small_subject(crop, out_w, out_h);
                    small || (crop_refinement && crop_magnifies(crop, out_w, out_h))
                });
            if let Some(crop) = crop {
                let src_crop = map_crop_to_source(crop, (out_w, out_h), (img_w, img_h));
                let crop_image = image::imageops::crop_imm(
                    image,
                    src_crop.x,
                    src_crop.y,
                    src_crop.width,
                    src_crop.height,
                )
                .to_image();
                let crop_alpha =
                    infer_birefnet(session, &crop_image, edge, (crop.width, crop.height))?;
                let feather = ((crop.width.min(crop.height) as f32) * 0.015)
                    .round()
                    .clamp(4.0, 24.0) as u32;
                if is_small_subject(crop, out_w, out_h) {
                    // Guard against an empty crop collapse when the full-frame pass had foreground.
                    if crop_alpha.iter().any(|&a| a >= 128) {
                        mask_refine::merge_crop_pass(
                            &mut mask,
                            out_w,
                            out_h,
                            crop,
                            &crop_alpha,
                            feather,
                        );
                    }
                } else {
                    let band_radius = ((crop.width.min(crop.height) as f32) * 0.03)
                        .round()
                        .clamp(8.0, 32.0) as u16;
                    mask_refine::merge_crop_boundary_band(
                        &mut mask,
                        out_w,
                        out_h,
                        crop,
                        &crop_alpha,
                        band_radius,
                        feather,
                        0.65,
                    );
                }
            }
            Ok(mask)
        },
    )?;
    Ok((out_w, out_h, mask))
}

/// Output mask dimensions for BiRefNet: `image`'s dimensions when its long edge
/// is already at least `edge`, otherwise scaled up to `edge` on the long side
/// (preserving aspect ratio) so BiRefNet's native output is never downsampled.
fn subject_output_dimensions(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let long = width.max(height);
    if long == 0 || long >= edge {
        return (width, height);
    }
    let scale = edge as f32 / long as f32;
    (
        (width as f32 * scale).round().max(1.0) as u32,
        (height as f32 * scale).round().max(1.0) as u32,
    )
}

/// Maps `crop` from mask coordinates `mask_size` into source image coordinates
/// `source_size` (identity when the two sizes match).
fn map_crop_to_source(crop: MaskCrop, mask_size: (u32, u32), source_size: (u32, u32)) -> MaskCrop {
    if mask_size == source_size {
        return crop;
    }
    let sx = source_size.0 as f32 / mask_size.0.max(1) as f32;
    let sy = source_size.1 as f32 / mask_size.1.max(1) as f32;
    let x0 = ((crop.x as f32 * sx).floor() as u32).min(source_size.0.saturating_sub(1));
    let y0 = ((crop.y as f32 * sy).floor() as u32).min(source_size.1.saturating_sub(1));
    let x1 = (((crop.x + crop.width) as f32 * sx).ceil() as u32).clamp(x0 + 1, source_size.0);
    let y1 = (((crop.y + crop.height) as f32 * sy).ceil() as u32).clamp(y0 + 1, source_size.1);
    MaskCrop {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

/// Whether running a second BiRefNet pass over `crop` yields at least 1.5x
/// linear magnification on at least one axis; avoids a redundant second pass
/// on full-frame subjects where cropping drops scene context without adding
/// resolution.
fn crop_magnifies(crop: MaskCrop, width: u32, height: u32) -> bool {
    u64::from(crop.width) * 3 <= u64::from(width) * 2
        || u64::from(crop.height) * 3 <= u64::from(height) * 2
}

const fn subject_crop_refinement_enabled(requested: bool, memory: MemoryClass) -> bool {
    requested && matches!(memory, MemoryClass::Standard)
}

/// The full-frame pass squeezes the frame to the model's input edge, so a
/// subject that spans little of it gets few model pixels and a coarse
/// outline. A subject crop at most `1 / SMALL_SUBJECT_MAGNIFICATION` of the
/// frame on both axes gets the crop pass, which enlarges it at least this
/// many times. The crop is small then, so the pass costs little memory.
const SMALL_SUBJECT_MAGNIFICATION: u64 = 3;

fn is_small_subject(crop: MaskCrop, width: u32, height: u32) -> bool {
    u64::from(crop.width) * SMALL_SUBJECT_MAGNIFICATION <= u64::from(width)
        && u64::from(crop.height) * SMALL_SUBJECT_MAGNIFICATION <= u64::from(height)
}

/// One BiRefNet pass over `image`, resized to the model's square `edge`. The
/// returned probabilities, by row, are `output` (width, height) pixels
/// stretched over `image`.
pub(super) fn infer_birefnet(
    session: &mut FallbackSession,
    image: &ImageBuffer<Rgba<u8>, Vec<u8>>,
    edge: u32,
    output: (u32, u32),
) -> Result<Vec<u8>> {
    let resized = image::imageops::resize(image, edge, edge, FilterType::Lanczos3);
    let input = normalized_rgb_input(&resized)?;
    let input = Tensor::from_array(([1usize, 3, edge as usize, edge as usize], input))
        .context("create BiRefNet input tensor")?;

    let (output_width, output_height, logits) = run_subject_session(session, input, edge, edge)?;

    restore_birefnet_output(&logits, output_width, output_height, output.0, output.1)
}

fn run_subject_session(
    session: &mut FallbackSession,
    input: Tensor<f32>,
    input_width: u32,
    input_height: u32,
) -> Result<(u32, u32, Vec<f32>)> {
    session.run_with_fallback("BiRefNet ONNX inference", |ort_session, _accelerated| {
        let outputs = ort_session
            .run(ort::inputs![&input])
            .context("run BiRefNet ONNX inference")?;
        let output = outputs
            .values()
            .next()
            .context("BiRefNet returned no output tensors")?;
        let (shape, logits) = output
            .try_extract_tensor::<f32>()
            .context("read BiRefNet output tensor")?;
        let (output_width, output_height, output_elements) =
            validate_birefnet_output_shape(shape, logits.len(), input_width, input_height)?;
        anyhow::ensure!(
            logits.iter().all(|value| value.is_finite()),
            "BiRefNet output contains non-finite logits"
        );
        let mut owned_logits = Vec::new();
        owned_logits
            .try_reserve_exact(output_elements)
            .context("reserve BiRefNet output logits")?;
        owned_logits.extend_from_slice(logits);
        Ok((output_width, output_height, owned_logits))
    })
}
fn validate_birefnet_output_shape(
    shape: &[i64],
    logits_len: usize,
    input_width: u32,
    input_height: u32,
) -> Result<(u32, u32, usize)> {
    anyhow::ensure!(
        shape.len() == 4 && shape[0] == 1 && shape[1] == 1,
        "unexpected BiRefNet output shape {shape:?}; expected [1, 1, H, W]"
    );
    let output_height =
        usize::try_from(shape[2]).context("BiRefNet output height is negative or too large")?;
    let output_width =
        usize::try_from(shape[3]).context("BiRefNet output width is negative or too large")?;
    anyhow::ensure!(
        output_width > 0 && output_height > 0,
        "BiRefNet output dimensions must be positive: {shape:?}"
    );
    let output_elements = output_width
        .checked_mul(output_height)
        .context("BiRefNet output dimensions overflow")?;
    anyhow::ensure!(
        output_elements <= input_width as usize * input_height as usize * 4,
        "BiRefNet output is implausibly large: {shape:?}"
    );
    anyhow::ensure!(
        logits_len == output_elements,
        "BiRefNet output shape {shape:?} describes {output_elements} values, but the tensor contains {logits_len}"
    );
    Ok((
        u32::try_from(output_width).context("BiRefNet output width exceeds u32")?,
        u32::try_from(output_height).context("BiRefNet output height exceeds u32")?,
        output_elements,
    ))
}

fn restore_birefnet_output(
    logits: &[f32],
    output_width: u32,
    output_height: u32,
    target_width: u32,
    target_height: u32,
) -> Result<Vec<u8>> {
    let output_elements = usize::try_from(output_width)
        .ok()
        .and_then(|width| {
            usize::try_from(output_height)
                .ok()
                .and_then(|height| width.checked_mul(height))
        })
        .context("BiRefNet output dimensions overflow")?;
    anyhow::ensure!(
        logits.len() == output_elements,
        "BiRefNet logits do not match the declared output dimensions"
    );
    anyhow::ensure!(
        logits.par_iter().all(|value| value.is_finite()),
        "BiRefNet output contains a non-finite logit"
    );
    let probabilities: Vec<f32> = logits
        .par_iter()
        .map(|&logit| sigmoid_probability(logit))
        .collect();
    let output =
        ImageBuffer::<Luma<f32>, Vec<f32>>::from_raw(output_width, output_height, probabilities)
            .context("invalid BiRefNet output buffer")?;
    // Triangle (bilinear) avoids Lanczos3 ringing on sharp 0->1 mask transitions.
    let resized =
        image::imageops::resize(&output, target_width, target_height, FilterType::Triangle);
    Ok(resized
        .into_raw()
        .par_iter()
        .map(|&probability| (probability.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
        .collect())
}
