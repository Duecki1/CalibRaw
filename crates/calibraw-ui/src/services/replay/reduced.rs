//! The photo, reduced as far as the video allows, on one GPU graph that
//! renders every edit state of a replay in turn. As in the editor's fitted
//! preview, a state runs only the stages its difference from the last one
//! reaches.

use super::plan::ReplayRenderState;
use super::ReplayRequest;
use crate::pipeline::{
    affected_look_stage, affected_stage, build_proxy, transform_thumbnail_geometry_with_lens,
    GpuParams, LoadedRaw, PipelineOptions, ProcessingQuality, ProcessingStage, ProxySpec,
    RawGpuPipeline, RawThumbnail, RemoveSceneContext,
};
use anyhow::Context as _;
use std::sync::Arc;

pub(super) struct ReducedPhoto<'a> {
    request: &'a ReplayRequest,
    raw: Arc<LoadedRaw>,
    pipeline: RawGpuPipeline,
    /// The state the graph holds; `None` before the first and after a failure.
    rendered: Option<&'a ReplayRenderState>,
}

impl<'a> ReducedPhoto<'a> {
    /// The photo of `request` with a long edge of `edge` pixels, at most its
    /// own. `first` is the state to render first, with the most masks of all.
    pub(super) fn new(
        request: &'a ReplayRequest,
        edge: u32,
        first: &ReplayRenderState,
    ) -> anyhow::Result<Self> {
        prime_highlight_model(&request.raw, first);
        let raw = if request.raw.width.max(request.raw.height) <= edge {
            Arc::clone(&request.raw)
        } else {
            Arc::new(build_proxy(&request.raw, ProxySpec { max_edge: edge }))
        };
        let pipeline = RawGpuPipeline::new_reusing(
            &request.device,
            &request.queue,
            &raw,
            &gpu_params(first, &raw),
            PipelineOptions::new(ProcessingQuality::Preview)
                .mask_layers(first.masks.masks.len().max(1)),
            request.gpu_export_prewarm.as_deref(),
        )?;
        // The editor's frames share the GPU.
        pipeline.pace_submissions(true);
        Ok(Self {
            request,
            raw,
            pipeline,
            rendered: None,
        })
    }

    /// Renders `state` with its geometry applied. Blocks until the GPU is done.
    pub(super) fn render(&mut self, state: &'a ReplayRenderState) -> anyhow::Result<RawThumbnail> {
        let ReplayRequest { device, queue, .. } = self.request;
        // Taken, so that a failure below starts the next state over.
        let previous = self.rendered.take();
        let first = previous.map_or(ProcessingStage::Raw, |previous| {
            first_affected_stage(previous, state)
        });
        if first == ProcessingStage::Raw {
            prime_highlight_model(&self.request.raw, state);
        }
        if previous.is_none_or(|previous| previous.masks != state.masks) {
            self.pipeline
                .upload_whole_image_masks(queue, &state.masks, &self.raw)?;
        }
        let params = gpu_params(state, &self.raw);
        self.pipeline.prepare_look_lut(queue, params.look_lut())?;
        for stage in [
            ProcessingStage::Raw,
            ProcessingStage::Tone,
            ProcessingStage::Output,
        ] {
            if stage >= first {
                self.pipeline.dispatch_stage_with_remove(
                    queue,
                    device,
                    &params,
                    stage,
                    RemoveSceneContext::full_frame(
                        &state.remove,
                        &self.request.raw,
                        &state.exposure,
                    ),
                )?;
            }
        }
        self.pipeline.ensure_effects_rendered()?;
        let (width, height) = (self.raw.width, self.raw.height);
        let rgba = self
            .pipeline
            .read_output_region_blocking(device, queue, 0, 0, width, height)
            .context("read the reduced photo")?;
        self.rendered = Some(state);
        Ok(transform_thumbnail_geometry_with_lens(
            &RawThumbnail {
                width,
                height,
                rgba,
            },
            state.geometry,
            self.raw.lens_geometry.as_deref(),
        ))
    }
}

/// Fits the highlight model `state` reads, which the photo keeps and its
/// reduced copies share, unless it is fitted already.
fn prime_highlight_model(raw: &LoadedRaw, state: &ReplayRenderState) {
    if raw.uses_highlight_model(&state.exposure) {
        raw.prime_highlight_model(&state.exposure);
    }
}

fn gpu_params(state: &ReplayRenderState, raw: &LoadedRaw) -> GpuParams {
    GpuParams::new(&state.exposure, &state.masks, raw)
        .with_vignette_geometry(state.geometry)
        .with_look_lut(state.look.as_ref())
        .with_local_white_balance(state.local_white_balance.as_ref())
}

/// The first stage to run again from `before` to `after`, by the editor's
/// rules: Remove patches the RAW stage's scene, masks and geometry are read by
/// the output stage alone.
fn first_affected_stage(before: &ReplayRenderState, after: &ReplayRenderState) -> ProcessingStage {
    if before.remove != after.remove {
        return ProcessingStage::Raw;
    }
    let local_wb_stage =
        (before.local_white_balance != after.local_white_balance).then_some(ProcessingStage::Tone);
    [
        affected_stage(&before.exposure, &after.exposure),
        affected_look_stage(before.look.as_ref(), after.look.as_ref()),
        local_wb_stage,
    ]
    .into_iter()
    .flatten()
    .min()
    .unwrap_or(ProcessingStage::Output)
}
