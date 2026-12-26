//! The job behind generated masks: subject, sky and scene depth.

use super::false_sky::DoubtfulSky;
use super::{depth, sky, subject};
use crate::config::CAPABILITIES;
use crate::jobs::{spawn_job, AiDownloads, AiJobEvent, JobKind};
use crate::pipeline::{MaskImage, SceneDepth};
use crate::registry::AiModel;
use crate::run_times;
use crate::runtime::initialize_runtime;
use crate::slot::ModelRetention;
use crate::suitability::QualityChoice;
use anyhow::{Context, Result};
use image::{ImageBuffer, Rgba};
use std::{
    path::PathBuf,
    sync::{atomic::AtomicBool, mpsc, Arc},
};

const MASK_JOB: JobKind = JobKind {
    thread: "calibraw-onnx-mask",
    worker: "AI mask worker",
    panicked: "ONNX Runtime terminated inference",
    cancelled: "background task cancelled",
};

/// How long a mask model's session stays loaded: models unload after each
/// job unless `cache_supported` and the device keeps mask sessions warm.
pub(super) fn mask_model_retention(cache_supported: bool) -> ModelRetention {
    if cache_supported && CAPABILITIES.keep_mask_sessions_warm {
        ModelRetention::WhileWarm
    } else {
        ModelRetention::OneShot
    }
}

#[derive(Debug)]
pub enum AiMaskProgress {
    Inferencing,
}

pub type AiMaskEvent = AiJobEvent<AiMaskResult, AiMaskProgress>;

#[derive(Debug)]
pub enum AiMaskResult {
    /// `AiMaskModel::Subject`: the probability of each pixel of the input, 0
    /// to 255.
    Probability(MaskImage),
    /// `AiMaskModel::Sky`: the same of the sky, and the photo's scene depth
    /// where the scene depth model ran for the mask (`SkyMaskQuality::High`),
    /// so that nothing else needs to run it again.
    Sky {
        mask: MaskImage,
        depth: Option<SceneDepth>,
    },
    /// `AiMaskModel::Depth`.
    SceneDepth(SceneDepth),
}

pub struct AiMaskWorkerRequest {
    pub model: AiMaskModel,
    /// Used by `AiMaskModel::Subject` only.
    pub subject_quality: subject::SubjectMaskQuality,
    /// Used by `AiMaskModel::Subject` only.
    pub subject_precision: subject::SubjectModelPrecision,
    /// Used by `AiMaskModel::Sky` only.
    pub sky_quality: sky::SkyMaskQuality,
    /// Used by `AiMaskModel::Sky` only: the sky the photo's scene depth
    /// already holds (`SkyMaskQuality::sky_of`), which then only gets the
    /// photo's edges. A model runs only to tell whether areas below the sky
    /// are false, and where it is not on disk they stay.
    pub known_sky: Option<MaskImage>,
    /// Used by `AiMaskModel::Depth`: inference resolution quality.
    pub scene_depth_quality: depth::SceneDepthQuality,
    /// Used by `AiMaskModel::Depth` and `AiMaskModel::Sky`, for the scene
    /// depth: the photo's 35 mm-equivalent focal length, when known.
    pub focal_length_35mm: Option<f32>,
    pub model_path: PathBuf,
    pub downloads: AiDownloads,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiMaskModel {
    Subject,
    Sky,
    Depth,
}

impl AiMaskModel {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Subject => "Subject",
            Self::Sky => "Sky",
            Self::Depth => "Depth",
        }
    }

    pub const fn noun(self) -> &'static str {
        match self {
            Self::Subject => "subject",
            Self::Sky => "sky",
            Self::Depth => "depth",
        }
    }
}

pub fn spawn_ai_mask(
    request: AiMaskWorkerRequest,
    cancellation: Arc<AtomicBool>,
) -> mpsc::Receiver<AiMaskEvent> {
    spawn_job(&MASK_JOB, cancellation, move |job| {
        job.ensure_not_cancelled()?;
        if let (AiMaskModel::Sky, Some(known)) = (request.model, &request.known_sky) {
            let image = photo(request.width, request.height, request.rgba)?;
            let quality = request.sky_quality;
            let settled = match DoubtfulSky::find(known) {
                Some(doubtful) if quality.model_is_present(&request.model_path) => {
                    let model = quality.ai_model().spec();
                    job.install(model, &request.model_path, request.downloads.models)?;
                    job.ensure_not_cancelled()?;
                    job.progress(AiMaskProgress::Inferencing);
                    initialize_runtime(request.downloads.runtime)?;
                    Some(sky::settled_sky(
                        &request.model_path,
                        doubtful,
                        known,
                        &image,
                    )?)
                }
                _ => None,
            };
            job.ensure_not_cancelled()?;
            let mask = sky::at_photo_edges(settled.as_ref().unwrap_or(known), &image)?;
            return Ok(AiMaskResult::Sky {
                mask: mask_image(&image, mask)?,
                depth: None,
            });
        }
        match request.model {
            AiMaskModel::Subject => {
                run_times::declare_quality(QualityChoice::Subject(request.subject_quality));
            }
            AiMaskModel::Depth => {
                run_times::declare_quality(QualityChoice::SceneDepth(request.scene_depth_quality));
            }
            AiMaskModel::Sky => run_times::declare_quality(request.sky_quality.into()),
        }
        let model = match request.model {
            AiMaskModel::Subject => request.subject_quality.ai_model(request.subject_precision),
            AiMaskModel::Sky => request.sky_quality.ai_model(),
            AiMaskModel::Depth => AiModel::Depth,
        };
        job.install(model.spec(), &request.model_path, request.downloads.models)?;
        job.ensure_not_cancelled()?;
        job.progress(AiMaskProgress::Inferencing);
        infer_ai_mask(request, || job.ensure_not_cancelled())
    })
}

/// The photo a mask is made of, from the request's pixels.
fn photo(width: u32, height: u32, rgba: Vec<u8>) -> Result<ImageBuffer<Rgba<u8>, Vec<u8>>> {
    const MAX_AI_MASK_PIXELS: u64 = 17_000_000;
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .context("AI-mask input dimensions overflow")?;
    anyhow::ensure!(
        pixels > 0 && pixels <= MAX_AI_MASK_PIXELS,
        "AI-mask input {width}x{height} exceeds the {MAX_AI_MASK_PIXELS}-pixel limit"
    );
    let expected_bytes = pixels
        .checked_mul(4)
        .and_then(|value| usize::try_from(value).ok())
        .context("AI-mask input byte count overflow")?;
    anyhow::ensure!(
        rgba.len() == expected_bytes,
        "AI-mask RGBA buffer has {} bytes, expected {expected_bytes}",
        rgba.len()
    );
    ImageBuffer::from_raw(width, height, rgba).context("invalid preview image for AI mask")
}

/// `mask`, one probability per pixel of `image`.
fn mask_image(image: &ImageBuffer<Rgba<u8>, Vec<u8>>, mask: Vec<u8>) -> Result<MaskImage> {
    MaskImage::new(image.width(), image.height(), mask).context("invalid mask image")
}

fn infer_ai_mask(
    request: AiMaskWorkerRequest,
    check_cancelled: impl Fn() -> Result<()>,
) -> Result<AiMaskResult> {
    let AiMaskWorkerRequest {
        model,
        subject_quality,
        subject_precision,
        sky_quality,
        known_sky: _,
        scene_depth_quality,
        focal_length_35mm,
        model_path,
        downloads,
        width,
        height,
        rgba,
    } = request;
    let image = photo(width, height, rgba)?;
    calibraw_core::diagnostics::record(format!("AI {} mask: preparing ONNX Runtime", model.noun()));
    initialize_runtime(downloads.runtime)?;
    let started = std::time::Instant::now();
    let result = match model {
        AiMaskModel::Depth => AiMaskResult::SceneDepth(depth::scene_depth(
            &model_path,
            scene_depth_quality,
            &image,
            focal_length_35mm,
            check_cancelled,
        )?),
        AiMaskModel::Sky => {
            let (mask, scene) = sky::sky_mask(&model_path, sky_quality, &image, &check_cancelled)?;
            check_cancelled()?;
            AiMaskResult::Sky {
                mask: mask_image(&image, mask)?,
                // The mask stands without it: a photo of nothing but sky may
                // give no depth.
                depth: scene.and_then(|scene| {
                    scene
                        .depth(focal_length_35mm)
                        .inspect_err(|error| {
                            calibraw_core::diagnostics::record(format!(
                                "AI sky mask: no scene depth from its model: {error:#}"
                            ));
                        })
                        .ok()
                }),
            }
        }
        AiMaskModel::Subject => {
            let (mask_w, mask_h, mask) =
                subject::subject_mask(&model_path, &image, subject_quality, subject_precision)?;
            AiMaskResult::Probability(
                MaskImage::new(mask_w, mask_h, mask).context("invalid subject mask image")?,
            )
        }
    };
    calibraw_core::diagnostics::record(format!(
        "AI {} mask finished in {:.3}s",
        model.noun(),
        started.elapsed().as_secs_f64()
    ));
    Ok(result)
}
