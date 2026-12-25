//! Object masks from SAM 2.1: the encoder runs once per crop, the decoder
//! once per prompt change. The quality picks Hiera Tiny or HQ-SAM 2, and for
//! High refines the edges with CascadePSP.

use super::masks::mask_model_retention;
use super::normalized_rgb_input;
use crate::config::{AiCapabilities, MemoryClass, CAPABILITIES};
use crate::jobs::{spawn_job, AiDownloads, AiJobEvent, JobKind};
use crate::registry::install::ModelPresence;
use crate::registry::{AiModel, InputShape};
use crate::run_times;
use crate::runtime::initialize_runtime;
use crate::suitability::QualityChoice;
use anyhow::{Context, Result};
use image::{imageops::FilterType, ImageBuffer, Rgba};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, mpsc, Arc},
};

mod candidates;
mod cascade;
mod cleanup;
mod prompts;
mod sam;
use candidates::*;
use cascade::refine_object_edges;
use cleanup::*;
use prompts::*;
use sam::*;

/// Every quality's SAM shares the Tiny files' input frame and mask size.
const SAM21_MODEL_SIZE: u32 = AiModel::SamEncoder.spec().input.edge();
const SAM21_MASK_INPUT_SIZE: u32 = prompted_mask_edge(AiModel::SamDecoder);
const _: () = assert!(
    AiModel::SamHqEncoder.spec().input.edge() == SAM21_MODEL_SIZE
        && prompted_mask_edge(AiModel::SamHqDecoder) == SAM21_MASK_INPUT_SIZE,
    "HQ-SAM 2 must take the Tiny files' inputs"
);
const SAM21_MAX_PROMPTS: usize = 32;
const MAX_OBJECT_MASK_PIXELS: u64 = 17_000_000;

const fn prompted_mask_edge(decoder: AiModel) -> u32 {
    match decoder.spec().input {
        InputShape::Prompted { mask_edge, .. } => mask_edge,
        InputShape::Square { .. }
        | InputShape::Tiled { .. }
        | InputShape::Stretched { .. }
        | InputShape::Fitted { .. } => {
            panic!("the SAM 2.1 decoder takes prompts and a previous mask")
        }
    }
}

/// How much work an object mask may take. Serialized in the performance
/// settings; keep the names stable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectMaskQuality {
    /// SAM 2.1 Hiera Tiny.
    #[default]
    Low,
    /// HQ-SAM 2: SAM 2.1 Hiera Large with the HQ mask decoder, whose masks
    /// follow fine edges more closely; an 870 MB download and about five
    /// times Tiny's encoder time. Needs `AiCapabilities::hq_object_masks`.
    Medium,
    /// `Medium`, then CascadePSP refines the edges on the box around the
    /// object; 271 MB more, and seconds more per mask without a GPU.
    /// Also needs `MemoryClass::Standard`.
    High,
}

impl ObjectMaskQuality {
    /// The qualities this device offers.
    pub const AVAILABLE: &'static [Self] = Self::available(CAPABILITIES);

    const fn available(capabilities: AiCapabilities) -> &'static [Self] {
        match (capabilities.hq_object_masks, capabilities.memory) {
            (false, _) => &[Self::Low],
            (true, MemoryClass::Constrained) => &[Self::Low, Self::Medium],
            (true, MemoryClass::Standard) => &[Self::Low, Self::Medium, Self::High],
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }

    /// Bytes of every model this quality downloads.
    pub fn download_bytes(self) -> u64 {
        self.models()
            .iter()
            .map(|model| model.spec().artifact.bytes)
            .sum()
    }

    /// Every model a new selection of this quality runs, in order.
    pub(crate) fn models(self) -> Vec<AiModel> {
        let mut models = vec![self.encoder(), self.decoder()];
        models.extend(self.refiner());
        models
    }

    const fn encoder(self) -> AiModel {
        match self {
            Self::Low => AiModel::SamEncoder,
            Self::Medium | Self::High => AiModel::SamHqEncoder,
        }
    }

    const fn decoder(self) -> AiModel {
        match self {
            Self::Low => AiModel::SamDecoder,
            Self::Medium | Self::High => AiModel::SamHqDecoder,
        }
    }

    const fn refiner(self) -> Option<AiModel> {
        match self {
            Self::Low | Self::Medium => None,
            Self::High => Some(AiModel::CascadePsp),
        }
    }
}

/// The models an object job of one quality runs, and where they are.
#[derive(Clone, Debug)]
pub struct ObjectModels {
    quality: ObjectMaskQuality,
    encoder: PathBuf,
    decoder: PathBuf,
    refiner: Option<PathBuf>,
}

impl ObjectModels {
    /// `quality`'s models in the model folder `root`.
    pub fn new(quality: ObjectMaskQuality, root: &Path) -> Self {
        let path = |model: AiModel| root.join(model.spec().artifact.cache_filename);
        Self {
            quality,
            encoder: path(quality.encoder()),
            decoder: path(quality.decoder()),
            refiner: quality.refiner().map(path),
        }
    }

    pub fn quality(&self) -> ObjectMaskQuality {
        self.quality
    }

    /// Whether a job that starts from `cache` runs the decoder alone, which
    /// takes little memory beside the encoder and the refiner.
    pub fn only_decode(&self, cache: &ObjectInferenceCache) -> bool {
        cache.quality == self.quality && self.refiner.is_none()
    }

    /// Which of the models' files are on disk, without hashing them
    /// (`ModelSpec::is_present`).
    pub fn presence(&self) -> ModelPresence {
        let refiner = self
            .quality
            .refiner()
            .zip(self.refiner.as_deref())
            .map_or(ModelPresence::Current, |(model, path)| {
                model.spec().presence(path)
            });
        self.quality
            .encoder()
            .spec()
            .presence(&self.encoder)
            .max(self.quality.decoder().spec().presence(&self.decoder))
            .max(refiner)
    }
}

const OBJECT_JOB: JobKind = JobKind {
    thread: "calibraw-onnx-object",
    worker: "SAM 2.1 worker",
    panicked: "ONNX Runtime terminated object-mask inference",
    cancelled: "background task cancelled",
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectCropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug)]
pub struct SamTensorData {
    pub shape: Vec<usize>,
    pub values: std::sync::Arc<[f32]>,
}

#[derive(Clone, Debug)]
pub struct ObjectInferenceCache {
    /// The quality whose encoder made the features.
    pub quality: ObjectMaskQuality,
    pub source_width: u32,
    pub source_height: u32,
    pub crop: ObjectCropRect,
    pub high_res_feats_0: SamTensorData,
    pub high_res_feats_1: SamTensorData,
    pub image_embedding: SamTensorData,
    pub low_res_logits: std::sync::Arc<[f32]>,
    pub prompt_strokes: Vec<crate::pipeline::ObjectStroke>,
    pub prompt_brush_size: f32,
}

#[derive(Clone, Debug)]
pub struct ObjectMaskRequest {
    pub source_width: u32,
    pub source_height: u32,
    pub source_rgba: Vec<u8>,
    pub strokes: Vec<crate::pipeline::ObjectStroke>,
    pub brush_size: f32,
    pub edge_refine: f32,
    pub cache: Option<ObjectInferenceCache>,
}

#[derive(Debug)]
pub struct ObjectMaskResult {
    pub width: u32,
    pub height: u32,
    pub mask: Vec<u8>,
    pub cache: ObjectInferenceCache,
}

#[derive(Debug)]
pub enum ObjectMaskProgress {
    /// `decoder_only` when the request's cache spares the encoder.
    Inferencing { decoder_only: bool },
}

pub type ObjectMaskEvent = AiJobEvent<ObjectMaskResult, ObjectMaskProgress>;

pub struct ObjectMaskWorkerRequest {
    pub models: ObjectModels,
    pub downloads: AiDownloads,
    pub inference: ObjectMaskRequest,
    pub cancellation: Arc<AtomicBool>,
}

pub fn spawn_object_mask(worker: ObjectMaskWorkerRequest) -> mpsc::Receiver<ObjectMaskEvent> {
    let ObjectMaskWorkerRequest {
        models,
        downloads,
        inference,
        cancellation,
    } = worker;
    spawn_job(&OBJECT_JOB, cancellation, move |job| {
        let quality = models.quality;
        run_times::declare_quality(QualityChoice::Object(quality));
        job.install(quality.encoder().spec(), &models.encoder, downloads.models)?;
        job.install(quality.decoder().spec(), &models.decoder, downloads.models)?;
        if let Some((model, path)) = quality.refiner().zip(models.refiner.as_deref()) {
            job.install(model.spec(), path, downloads.models)?;
        }
        job.ensure_not_cancelled()?;
        let decoder_only = inference
            .cache
            .as_ref()
            .is_some_and(|cache| cache.quality == quality);
        job.progress(ObjectMaskProgress::Inferencing { decoder_only });
        infer_object_mask(&models, inference, downloads.runtime)
    })
}

/// `allow_runtime_download` as [`AiDownloads::runtime`].
fn infer_object_mask(
    models: &ObjectModels,
    request: ObjectMaskRequest,
    allow_runtime_download: bool,
) -> Result<ObjectMaskResult> {
    anyhow::ensure!(
        request.source_width > 0 && request.source_height > 0,
        "object-mask source is empty"
    );
    let pixels = u64::from(request.source_width)
        .checked_mul(u64::from(request.source_height))
        .context("object-mask input dimensions overflow")?;
    anyhow::ensure!(
        pixels <= MAX_OBJECT_MASK_PIXELS,
        "object-mask input {}x{} exceeds the {MAX_OBJECT_MASK_PIXELS}-pixel limit",
        request.source_width,
        request.source_height
    );
    let expected = pixels
        .checked_mul(4)
        .and_then(|bytes| usize::try_from(bytes).ok())
        .context("object-mask input byte count overflow")?;
    anyhow::ensure!(
        request.source_rgba.len() == expected,
        "object-mask RGBA buffer has {}, expected {expected}",
        request.source_rgba.len()
    );
    anyhow::ensure!(
        request
            .strokes
            .iter()
            .any(|stroke| stroke.positive && !stroke.points.is_empty()),
        "paint inside an object before running selection"
    );
    initialize_runtime(allow_runtime_download)?;

    let source = ImageBuffer::<Rgba<u8>, _>::from_raw(
        request.source_width,
        request.source_height,
        request.source_rgba,
    )
    .context("invalid canonical image for object selection")?;

    let prompt_set = sampled_object_prompts(
        &request.strokes,
        request.brush_size,
        request.source_width,
        request.source_height,
        SAM21_MAX_PROMPTS,
    );
    let prompts = &prompt_set.prompts;
    let supplied_cache = request.cache;
    let mut sessions = SamSessions::new(models);
    let mut last_result = None;

    for expansion in 0..3 {
        let crop = object_crop_for_prompts(
            request.source_width,
            request.source_height,
            prompt_set.focus,
            expansion,
        );
        let cached = supplied_cache
            .as_ref()
            .filter(|cache| {
                cache.quality == models.quality
                    && cache.source_width == request.source_width
                    && cache.source_height == request.source_height
                    && cache.crop == crop
            })
            .cloned();
        let (resized, features, previous_logits) = if let Some(cache) = cached {
            let can_reuse_logits = strokes_extend(&cache.prompt_strokes, &request.strokes)
                && (cache.prompt_brush_size - request.brush_size).abs() <= f32::EPSILON;
            (None, cache, can_reuse_logits)
        } else {
            let crop_view =
                image::imageops::crop_imm(&source, crop.x, crop.y, crop.width, crop.height);
            let resized = image::imageops::resize(
                &*crop_view,
                SAM21_MODEL_SIZE,
                SAM21_MODEL_SIZE,
                FilterType::Lanczos3,
            );
            let encoded = encode_sam_image(
                &mut sessions,
                &resized,
                request.source_width,
                request.source_height,
                crop,
            )?;
            (Some(resized), encoded, false)
        };
        let decoded = decode_sam_mask(&mut sessions, &features, &prompt_set, previous_logits)?;
        let touches_border =
            mask_touches_crop_border(&decoded.probabilities, decoded.width, decoded.height);
        last_result = Some((crop, resized, features, decoded));
        if !touches_border
            || expansion == 2
            || crop_is_full(crop, request.source_width, request.source_height)
        {
            break;
        }
    }
    drop(sessions);

    let (crop, resized_guidance, mut cache, decoded) =
        last_result.context("SAM 2.1 produced no object-mask candidate")?;
    let selected = keep_prompt_connected_component(
        decoded.probabilities,
        decoded.width,
        decoded.height,
        prompts,
        request.source_width,
        request.source_height,
        crop,
    );
    let refined = if request.edge_refine.clamp(0.0, 1.0) <= 0.001 {
        selected
    } else {
        let resized_guidance = resized_guidance.unwrap_or_else(|| {
            let crop_view =
                image::imageops::crop_imm(&source, crop.x, crop.y, crop.width, crop.height);
            image::imageops::resize(
                &*crop_view,
                SAM21_MODEL_SIZE,
                SAM21_MODEL_SIZE,
                FilterType::Lanczos3,
            )
        });
        let refine_guidance = if decoded.width == resized_guidance.width()
            && decoded.height == resized_guidance.height()
        {
            resized_guidance
        } else {
            image::imageops::resize(
                &resized_guidance,
                decoded.width,
                decoded.height,
                FilterType::Lanczos3,
            )
        };
        edge_aware_refine(
            selected,
            decoded.width,
            decoded.height,
            refine_guidance.as_raw(),
            request.edge_refine,
        )
    };
    let crop_mask = resize_probability_u8(
        &refined,
        decoded.width,
        decoded.height,
        crop.width,
        crop.height,
    );
    let mut full_mask = vec![0u8; request.source_width as usize * request.source_height as usize];
    for y in 0..crop.height as usize {
        let source_start = y * crop.width as usize;
        let target_start = (crop.y as usize + y) * request.source_width as usize + crop.x as usize;
        full_mask[target_start..target_start + crop.width as usize]
            .copy_from_slice(&crop_mask[source_start..source_start + crop.width as usize]);
    }
    if let Some(refiner) = &models.refiner {
        refine_object_edges(refiner, &source, &mut full_mask)?;
    }
    cache.low_res_logits = resize_f32(
        &decoded.selected_logits,
        decoded.width,
        decoded.height,
        SAM21_MASK_INPUT_SIZE,
        SAM21_MASK_INPUT_SIZE,
    )
    .into();
    cache.prompt_strokes = request.strokes.clone();
    cache.prompt_brush_size = request.brush_size;

    Ok(ObjectMaskResult {
        width: request.source_width,
        height: request.source_height,
        mask: full_mask,
        cache,
    })
}
