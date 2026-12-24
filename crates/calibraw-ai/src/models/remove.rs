// SPDX-License-Identifier: GPL-3.0-or-later
// The heal solver includes an adaptation of GIMP 3.0.4 app/paint/gimpheal.c.
// Copyright the GIMP contributors.
// Copyright (C) 2026 CalibRaw contributors (Rust adaptation).

use crate::jobs::{spawn_job, AiDownloads, AiJobEvent, JobContext, JobKind};
use crate::pipeline::{
    pipeline_scene_to_canonical_remove_scene, pipeline_scene_to_working_rec2020,
    plan_remove_passes, remove_model_srgb_to_canonical_scene, remove_model_view_gain,
    remove_scene_to_model_srgb, render_remove_scene_crop, render_remove_scene_crop_resized,
    working_rec2020_to_canonical_remove_scene, DevelopedCropJob, ExposureParams, GeometryTransform,
    GpuProgramPrewarm, GpuWait, LoadedRaw, MaskStack, NativeRect, RemoveArea, RemoveBrushStroke,
    RemoveEditState, RemoveMask, RemovePass, RemovePatch, RemoveSelection, RemoveStroke,
    ResizedRemoveSceneCrop, RetouchAlignment, RetouchStroke, RetouchTool, BIG_LAMA_INPUT_EDGE,
};
use crate::registry::install::ModelPresence;
use crate::registry::{AiModel, ModelInfo};
use crate::runtime::initialize_runtime;
use crate::slot::with_model_session;

mod flux;
mod lama;
use anyhow::{Context, Result};
use calibraw_core::color_math::{srgb_decode_signed, srgb_encode_signed};
use image::{imageops::FilterType, ImageBuffer, Rgb32FImage};
use ort::value::Tensor;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
};

mod retouch;
use retouch::*;

pub const MODEL: ModelInfo = AiModel::BigLama.spec().info();
pub const MODEL_LICENSE: &str = "Apache-2.0";
pub const MODEL_PROVENANCE: &str =
    "Carve/LaMa-ONNX port of the original PyTorch big-lama inpainting model";

const REMOVE_JOB: JobKind = JobKind {
    thread: "calibraw-ai-remove",
    worker: "Remove worker",
    panicked: "Remove stopped unexpectedly",
    cancelled: "Remove operation cancelled",
};
const RETOUCH_JOB: JobKind = JobKind {
    thread: "calibraw-retouch-brush",
    worker: "retouch worker",
    panicked: "Retouch stopped unexpectedly",
    cancelled: "Remove operation cancelled",
};

#[derive(Clone)]
pub struct RemoveRequest {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub raw: Arc<LoadedRaw>,
    pub geometry: GeometryTransform,
    pub exposure: ExposureParams,
    pub masks: MaskStack,
    pub existing: RemoveEditState,
    /// What to fill, in native pixels or native normalized coordinates.
    pub selection: RemoveSelection,
    pub opacity: f32,
    pub model_root: PathBuf,
    pub quality: RemoveQuality,
    pub downloads: AiDownloads,
    pub program_prewarm: Option<Arc<GpuProgramPrewarm>>,
    pub cancellation: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct RetouchRequest {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub raw: Arc<LoadedRaw>,
    pub geometry: GeometryTransform,
    pub exposure: ExposureParams,
    pub masks: MaskStack,
    pub existing: RemoveEditState,
    pub brush: RemoveBrushStroke,
    pub retouch: RetouchStroke,
    pub source: RetouchSource,
    pub program_prewarm: Option<Arc<GpuProgramPrewarm>>,
    pub cancellation: Arc<AtomicBool>,
}

/// Where a retouch stroke copies from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetouchSource {
    /// `RetouchStroke::source`, which the user placed.
    Placed,
    /// The area near the stroke whose surroundings best match the stroke's
    /// own. The job replaces `RetouchStroke::source`, and copies with
    /// `RetouchAlignment::None`: one offset for the whole stroke.
    Find,
}

/// A finished retouch stroke, with the sources found for it.
#[derive(Clone, Debug)]
pub struct RetouchOutcome {
    pub stroke: RemoveStroke,
    /// For `RetouchSource::Find`: every source found, in native pixels and
    /// best first; the stroke copies from the first. Empty for a placed
    /// source.
    pub found_sources: Vec<[f32; 2]>,
}

/// Remove fills a stroke in one or more passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemoveProgress {
    pub completed: usize,
    pub total: usize,
}

pub type RemoveEvent = AiJobEvent<RemoveStroke, RemoveProgress>;

/// Events of a retouch job, which reports no progress.
pub type RetouchEvent = AiJobEvent<RetouchOutcome, ()>;

/// The model that fills new strokes. The FLUX sizes share their weights and
/// take crops up to their edge at native resolution. Saved strokes contain
/// the finished pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoveQuality {
    #[default]
    BigLama,
    Flux512,
    Flux1024,
}

impl RemoveQuality {
    pub const fn available() -> &'static [Self] {
        match crate::config::CAPABILITIES.memory {
            crate::config::MemoryClass::Standard => &[Self::BigLama, Self::Flux512, Self::Flux1024],
            crate::config::MemoryClass::Constrained => &[Self::BigLama],
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::BigLama => "Big-LaMa",
            Self::Flux512 => "FLUX 512",
            Self::Flux1024 => "FLUX 1024",
        }
    }

    /// Which of this quality's files the model folder `root` holds, without
    /// hashing them (`ModelSpec::is_present`).
    pub fn model_presence(self, root: &Path) -> ModelPresence {
        match self {
            Self::BigLama => AiModel::BigLama
                .spec()
                .presence(&root.join(MODEL.cache_filename)),
            Self::Flux512 | Self::Flux1024 => ModelPresence::current_if(flux::present(root)),
        }
    }

    pub fn download_bytes(self) -> u64 {
        match self {
            Self::BigLama => MODEL.download_bytes,
            Self::Flux512 | Self::Flux1024 => flux::download_bytes(),
        }
    }

    /// The longest native crop a pass sends to the model unscaled.
    const fn pass_edge(self) -> u32 {
        match self {
            Self::BigLama | Self::Flux512 => BIG_LAMA_INPUT_EDGE,
            Self::Flux1024 => 1024,
        }
    }
}

enum FillModel<'a> {
    BigLama(PathBuf),
    Flux(flux::Flux<'a>),
}

impl FillModel<'_> {
    /// The model input a pass over `crop` renders, in pixels: Big-LaMa's
    /// fixed square, or for FLUX the crop's own size.
    fn input_size(&self, crop: NativeRect) -> [u32; 2] {
        match self {
            Self::BigLama(_) => [BIG_LAMA_INPUT_EDGE; 2],
            Self::Flux(flux) => flux.input_size(crop),
        }
    }
}

pub fn spawn_remove(request: RemoveRequest) -> mpsc::Receiver<RemoveEvent> {
    let cancellation = Arc::clone(&request.cancellation);
    spawn_job(&REMOVE_JOB, cancellation, move |job| {
        run_remove(request, job)
    })
}

/// Local clone/heal path; never initializes or downloads an ONNX model.
pub fn spawn_retouch(request: RetouchRequest) -> mpsc::Receiver<RetouchEvent> {
    let cancellation = Arc::clone(&request.cancellation);
    spawn_job(&RETOUCH_JOB, cancellation, move |_| run_retouch(request))
}

fn ensure_not_cancelled(cancellation: &AtomicBool) -> Result<()> {
    anyhow::ensure!(
        !cancellation.load(Ordering::Acquire),
        "Remove operation cancelled"
    );
    Ok(())
}

fn run_remove(
    request: RemoveRequest,
    job: &JobContext<RemoveStroke, RemoveProgress>,
) -> Result<RemoveStroke> {
    job.ensure_not_cancelled()?;
    initialize_runtime(request.downloads.runtime)?;
    let mut model = match request.quality {
        RemoveQuality::BigLama => {
            let path = request.model_root.join(MODEL.cache_filename);
            job.install(AiModel::BigLama.spec(), &path, request.downloads.models)?;
            FillModel::BigLama(path)
        }
        quality => {
            anyhow::ensure!(
                RemoveQuality::available().contains(&quality),
                "FLUX Remove requires a desktop runtime"
            );
            FillModel::Flux(flux::Flux::prepare(
                &request.model_root,
                quality,
                request.downloads.models,
                job,
            )?)
        }
    };
    job.ensure_not_cancelled()?;

    let (area, mut mask) = request
        .selection
        .into_target(request.raw.width, request.raw.height)
        .context("Remove selection produced no native image mask")?;
    let passes = plan_remove_passes(
        request.raw.width,
        request.raw.height,
        &mask,
        request.quality.pass_edge(),
    );
    anyhow::ensure!(!passes.is_empty(), "Remove mask produced no inference pass");
    // Replaces any finished download progress before the first pass runs.
    job.progress(RemoveProgress {
        completed: 0,
        total: passes.len(),
    });

    // Passes run in order: each one sees earlier fills as real context, while
    // the stroke pixels still to fill stay masked.
    let mut unfilled = mask.inference_context(&area, request.raw.width, request.raw.height);

    let mut patches = Vec::with_capacity(passes.len());
    for (index, pass) in passes.iter().enumerate() {
        ensure_not_cancelled(&request.cancellation)?;
        let mut context = request.existing.clone();
        if !patches.is_empty() {
            context.strokes.push(RemoveStroke {
                area: RemoveArea::default(),
                patches: patches.clone(),
                retouch: None,
                opacity: 1.0,
            });
        }
        let crop = pass.crop;
        let input_size = model.input_size(crop);
        let surroundings_bounds =
            lama::surroundings_region(pass, input_size, request.raw.width, request.raw.height);
        let surroundings = render_remove_scene_crop(
            DevelopedCropJob {
                device: request.device.clone(),
                queue: request.queue.clone(),
                raw: Arc::clone(&request.raw),
                geometry: request.geometry,
                exposure: request.exposure,
                masks: request.masks.clone(),
                remove: context.clone(),
                crop: surroundings_bounds,
                program_prewarm: request.program_prewarm.clone(),
            },
            GpuWait::Limited,
        )
        .context("render native surroundings for Remove grain")?;
        let scene = render_remove_scene_crop_resized(
            DevelopedCropJob {
                device: request.device.clone(),
                queue: request.queue.clone(),
                raw: Arc::clone(&request.raw),
                geometry: request.geometry,
                exposure: request.exposure,
                masks: request.masks.clone(),
                remove: context,
                crop,
                program_prewarm: request.program_prewarm.clone(),
            },
            input_size[0].max(input_size[1]),
        )
        .with_context(|| {
            format!(
                "render Remove context {}x{} at {},{}",
                crop.width, crop.height, crop.x, crop.y,
            )
        })?;
        ensure_not_cancelled(&request.cancellation)?;
        patches.push(lama::infer_pass(
            &mut model,
            pass,
            &unfilled,
            &request.raw,
            &request.exposure,
            &scene,
            &lama::NativeSurroundings {
                bounds: surroundings_bounds,
                pending: &mask,
                cancellation: &request.cancellation,
                scene: surroundings,
            },
        )?);
        mask.subtract(&pass.target);
        unfilled.subtract(&pass.target);
        job.progress(RemoveProgress {
            completed: index + 1,
            total: passes.len(),
        });
    }

    Ok(RemoveStroke {
        area,
        patches,
        retouch: None,
        opacity: request.opacity,
    })
}
