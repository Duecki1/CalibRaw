//! Rendering the reduced drag preview (`interactive_preview`) on a worker.
//!
//! The reduced graph has a quarter of the pixels, but an edit with a scene
//! light or Lens Blur still takes a GPU that shares the system's memory
//! hundreds of milliseconds, and the UI thread waits once too much of it is
//! queued. A slow GPU takes that long for any edit, and the UI's frames wait
//! behind it. Such an edit (`pace_heavy_edit`, or one measured to be slow,
//! `PreviewDispatchGate::holds_up_frames`) is therefore rendered as the sharp
//! previews render it (`fitted_render`, `detail_render`): the worker owns the
//! graph meanwhile and the canvas paints a copy of its last completed render.
//! Every other edit is encoded on the UI thread, which follows a drag with
//! less delay.

use super::detail_render::{self, CropGraph, DetailRenderJob};
use super::*;
use crate::i18n::tr;

/// The graph of a reduced preview, or what is shown of it while a worker has
/// the graph.
pub(in crate::app) enum ReducedGraph {
    /// The whole photo, in the fitted preview's place.
    Whole {
        graph: FittedPipeline,
        raw: Arc<LoadedRaw>,
    },
    /// The part of the photo the sharp crop covers, in its place. It has the
    /// crop's geometry, so the canvas draws it with the crop's coordinates.
    Crop {
        detail: Box<PreviewDetail<CropPipeline>>,
        /// The worker rendering it.
        render: Option<mpsc::Receiver<PreviewDetailRebuildEvent>>,
    },
}

impl ReducedGraph {
    /// The graph, unless a worker is rendering with it.
    pub(in crate::app) fn gpu(&self) -> Option<&RawGpuPipeline> {
        match self {
            Self::Whole { graph, .. } => graph.presented().map(PreviewPipeline::gpu),
            Self::Crop { detail, .. } => detail.pipeline.gpu(),
        }
    }

    /// Paints what the UI thread has just rendered in the graph.
    pub(in crate::app) fn show_rendered(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        match self {
            Self::Whole { graph, .. } => graph.show_live(),
            Self::Crop { detail, .. } => detail.pipeline.show_completed(device, queue),
        }
    }
}

/// The edit a worker renders in a reduced graph.
pub(in crate::app) struct ReducedJob {
    pub params: GpuParams,
    /// The first stage to render.
    pub first: ProcessingStage,
    /// The mask layers to draw and upload first.
    pub layers: Option<[bool; MAX_LOCAL_MASKS]>,
    pub masks: Arc<MaskStack>,
    pub full_raw: Arc<LoadedRaw>,
}

impl CalibRawApp {
    /// Hands `graph`, which must be here, to a worker that renders `job`.
    /// The graph is lost where no thread could be started.
    pub(in crate::app) fn start_reduced_render(
        &self,
        render_state: &eframe::egui_wgpu::RenderState,
        graph: ReducedGraph,
        job: ReducedJob,
    ) -> anyhow::Result<ReducedGraph> {
        let ReducedJob {
            params,
            first,
            layers,
            masks,
            full_raw,
        } = job;
        let remove = Arc::clone(&self.inpaint.edits);
        let exposure = self.develop.target_exposure;
        match graph {
            ReducedGraph::Whole { graph, raw } => {
                let job = FittedJob {
                    params,
                    first,
                    remove: Some(remove),
                    source: full_raw,
                    exposure,
                    masks: layers.map(|layers| DirtyMasks {
                        stack: masks,
                        preview_raw: Arc::clone(&raw),
                        layers,
                    }),
                    before: None,
                };
                let graph = graph.render(
                    None,
                    render_state,
                    &self.preview.retired_textures,
                    &self.egui_ctx,
                    job,
                )?;
                Ok(ReducedGraph::Whole { graph, raw })
            }
            ReducedGraph::Crop { mut detail, render } => {
                let Some(gpu) = detail.pipeline.lend() else {
                    return Ok(ReducedGraph::Crop { detail, render });
                };
                let job = DetailRenderJob {
                    device: render_state.device.clone(),
                    queue: render_state.queue.clone(),
                    first,
                    dirty_layers: layers,
                    before: None,
                    shows_original: false,
                    full_raw,
                    masks,
                    params,
                    remove,
                    exposure,
                    crop: detail.without_pipeline(),
                    started: Instant::now(),
                    rendering: Duration::ZERO,
                    dropped: Arc::default(),
                };
                let receiver = if job.skips_raw_stage() {
                    self.render_rest_of_crop(Box::new(DetailRender::after_raw_stage(gpu, job)))
                } else {
                    let graph = CropGraph::Current(gpu);
                    detail_render::spawn_raw_stage(graph, job, self.egui_ctx.clone())
                }
                .map_err(anyhow::Error::msg)?;
                Ok(ReducedGraph::Crop {
                    detail,
                    render: Some(receiver),
                })
            }
        }
    }

    /// Takes the next step of a worker's render of `graph`; returns how long
    /// the render took once it is complete, back and shown. After an error the
    /// graph may be gone.
    pub(in crate::app) fn poll_reduced_render(
        &self,
        render_state: &eframe::egui_wgpu::RenderState,
        graph: &mut ReducedGraph,
    ) -> anyhow::Result<Option<BatchTime>> {
        let (detail, render) = match graph {
            ReducedGraph::Whole { graph, .. } => {
                let timing = graph.poll()?;
                if timing.is_some() {
                    graph.snapshot(render_state, &self.preview.retired_textures);
                }
                return Ok(timing.map(|timing| BatchTime::uninterrupted(timing.elapsed)));
            }
            ReducedGraph::Crop { detail, render } => (detail, render),
        };
        let Some(receiver) = render.as_ref() else {
            return Ok(None);
        };
        match receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Ok(PreviewDetailRebuildEvent::RawRendered(rendered)) => {
                let rendered = rendered.map_err(anyhow::Error::msg)?;
                let next = self.render_rest_of_crop(rendered);
                *render = Some(next.map_err(anyhow::Error::msg)?);
                Ok(None)
            }
            Ok(PreviewDetailRebuildEvent::Rendered(rendered)) => {
                let (gpu, job) = rendered.map_err(anyhow::Error::msg)?.into_parts();
                *render = None;
                detail
                    .pipeline
                    .take_back(self.present_pipeline(gpu, render_state));
                detail
                    .pipeline
                    .show_completed(&render_state.device, &render_state.queue);
                Ok(Some(job.time()))
            }
            // Only a render worker sends here, which reports its panics.
            Ok(PreviewDetailRebuildEvent::Finished(_) | PreviewDetailRebuildEvent::Cancelled)
            | Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!(tr(
                "The reduced preview worker stopped unexpectedly."
            ))),
        }
    }
}
