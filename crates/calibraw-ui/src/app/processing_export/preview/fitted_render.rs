//! The fitted graph is available to the editor, owned by one render job, or
//! released. A job can wait on GPU fences while Android continues to deliver
//! input. Replacing the graph drops the receiver, so an old document's job
//! cannot install its result in the new document. A released graph has given
//! its memory to something else (`ai/preview_memory.rs`): its last picture
//! stays on the canvas until the graph is built again from the same proxy.

use super::detail_render::wait_for_queue;
use super::*;
use crate::app::ai::{render_mask_source, CaptureError};
use crate::app::preview_texture::ShownTexture;
use crate::pipeline::CfaKind;

pub(crate) struct FittedPipeline {
    state: FittedState,
    // Reuse the display copy across gestures. It is allocated only on a
    // device which delegates fitted rendering to a worker.
    shown: Option<ShownTexture>,
    size: [u32; 2],
    source_texture: egui::TextureId,
    /// For a graph that is being or was released: whether it had the AI-denoise
    /// source of a photo with AI denoise off, and on.
    released_ai_source: [bool; 2],
}

/// Whether a render with `params` keeps a GPU that shares the system's memory
/// busy for long, whatever the size of the preview.
pub(in crate::app) fn pace_heavy_edit(device: &wgpu::Device, params: &GpuParams) -> bool {
    params.uses_render_tier() && calibraw_gpu::memory::uses_system_memory(device)
}

pub(crate) struct FittedRenderTime {
    pub(in crate::app) elapsed: Duration,
    pub(in crate::app) heavy_on_shared_gpu: bool,
}

enum FittedState {
    Ready(Box<PreviewPipeline>),
    Rendering(mpsc::Receiver<(Box<PreviewPipeline>, anyhow::Result<()>, FittedRenderTime)>),
    /// A worker uses the graph a last time and then drops it, which it reports.
    Releasing(mpsc::Receiver<()>),
    Released,
}

impl From<PreviewPipeline> for FittedPipeline {
    fn from(graph: PreviewPipeline) -> Self {
        Self {
            size: [graph.gpu().width, graph.gpu().height],
            source_texture: graph.texture(),
            state: FittedState::Ready(Box::new(graph)),
            shown: None,
            released_ai_source: [false; 2],
        }
    }
}

impl FittedPipeline {
    pub(crate) fn presented(&self) -> Option<&PreviewPipeline> {
        match &self.state {
            FittedState::Ready(graph) => Some(graph),
            FittedState::Rendering(..) | FittedState::Releasing(..) | FittedState::Released => None,
        }
    }

    /// Whether a worker has the graph.
    pub(super) fn rendering(&self) -> bool {
        matches!(
            self.state,
            FittedState::Rendering(..) | FittedState::Releasing(..)
        )
    }

    /// Whether the graph is gone, or will be once its worker is done with it.
    pub(super) fn released(&self) -> bool {
        matches!(
            self.state,
            FittedState::Releasing(..) | FittedState::Released
        )
    }

    /// Whether the graph has, or had when it was released, the source a photo
    /// of `cfa_kind` needs with AI denoise on or off (`enabled`). `None` while
    /// a worker has it.
    pub(super) fn ai_source_matches(&self, cfa_kind: CfaKind, enabled: bool) -> Option<bool> {
        match &self.state {
            FittedState::Ready(graph) => {
                Some(graph.gpu().immutable_ai_source_matches(cfa_kind, enabled))
            }
            FittedState::Released => Some(self.released_ai_source[usize::from(enabled)]),
            FittedState::Rendering(..) | FittedState::Releasing(..) => None,
        }
    }

    pub(crate) fn texture(&self) -> egui::TextureId {
        self.shown
            .as_ref()
            .map(ShownTexture::texture)
            .unwrap_or_else(|| {
                self.presented()
                    .expect("a running or released graph has a display copy")
                    .texture()
            })
    }

    /// Stable registration of the source graph for derived display textures.
    pub(in crate::app) fn source_texture(&self) -> egui::TextureId {
        self.source_texture
    }

    pub(crate) fn size(&self) -> [u32; 2] {
        self.size
    }

    pub(crate) fn into_gpu(self) -> Option<RawGpuPipeline> {
        match self.state {
            FittedState::Ready(graph) => Some(graph.into_gpu()),
            FittedState::Rendering(..) | FittedState::Releasing(..) | FittedState::Released => None,
        }
    }

    pub(in crate::app) fn snapshot(
        &mut self,
        render: &eframe::egui_wgpu::RenderState,
        retirement: &TextureRetirement,
    ) {
        let FittedState::Ready(graph) = &self.state else {
            return;
        };
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.size() != self.size)
        {
            self.shown = None;
        }
        let shown = self.shown.get_or_insert_with(|| {
            ShownTexture::new(
                self.size,
                &render.device,
                &mut render.renderer.write(),
                retirement,
            )
        });
        shown.show(graph.gpu(), &render.device, &render.queue);
    }

    /// Shows the graph's own output again, which a render on a worker left
    /// in the display copy, so that renders encoded on this thread show. For
    /// devices that render the fitted preview on a worker only now and then
    /// (`advance_main_processing_stage`); call it once the graph is back.
    pub(crate) fn show_live(&mut self) {
        if matches!(self.state, FittedState::Ready(_)) {
            self.shown = None;
        }
    }

    /// The replacement can display the previous fitted photo, scaled to its
    /// new size, until its own first render completes.
    pub(super) fn take_snapshot(&mut self) -> Option<ShownTexture> {
        self.shown.take()
    }

    /// Gives back the picture of [`Self::take_snapshot`] when no replacement
    /// could be made. A released graph has nothing else to show; one that is
    /// there shows its own output.
    pub(super) fn keep_snapshot(&mut self, shown: ShownTexture) {
        if self.released() {
            self.shown = Some(shown);
        }
    }

    /// Notes what a graph of a photo of `cfa_kind` had, and has a copy of its
    /// last picture stay on the canvas, before the graph goes.
    fn prepare_release(
        &mut self,
        cfa_kind: CfaKind,
        render: &eframe::egui_wgpu::RenderState,
        retirement: &TextureRetirement,
    ) {
        self.released_ai_source =
            [false, true].map(|enabled| self.ai_source_matches(cfa_kind, enabled) == Some(true));
        if self.shown.is_none() {
            self.snapshot(render, retirement);
        }
    }

    /// Drops a graph that is there; one a worker has stays as it is.
    fn release(
        &mut self,
        cfa_kind: CfaKind,
        render: &eframe::egui_wgpu::RenderState,
        retirement: &TextureRetirement,
    ) {
        if self.presented().is_some() {
            self.prepare_release(cfa_kind, render, retirement);
            self.state = FittedState::Released;
        }
    }

    /// Has a worker capture `reference`, a render of `source`, in the graph
    /// and drop the graph. The capture is reported once its memory is free.
    fn release_after_capture(
        mut self,
        reference: ReferenceCapture,
        source: Arc<LoadedRaw>,
        render: &eframe::egui_wgpu::RenderState,
        retirement: &TextureRetirement,
        ctx: &egui::Context,
    ) -> std::io::Result<Self> {
        self.prepare_release(source.cfa_kind, render, retirement);
        let FittedState::Ready(graph) = self.state else {
            return Ok(self);
        };
        let (sender, receiver) = mpsc::channel();
        let device = render.device.clone();
        let queue = render.queue.clone();
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("calibraw-fitted".into())
            .spawn(move || {
                let gpu = graph.gpu();
                gpu.pace_submissions(true);
                let captured = reference.render(gpu, &device, &queue, &source);
                drop(graph);
                // The GPU's last use of it is over, and its memory returned.
                wait_for_queue(&device, &queue);
                // First what starts the work the memory is for: once the graph
                // counts as released, it is built again unless that runs.
                let _ = reference.captured.send(captured);
                let _ = sender.send(());
                repaint.request_repaint();
            })?;
        self.state = FittedState::Releasing(receiver);
        Ok(self)
    }

    pub(super) fn render(
        mut self,
        previous: Option<ShownTexture>,
        render: &eframe::egui_wgpu::RenderState,
        retirement: &TextureRetirement,
        ctx: &egui::Context,
        mut job: FittedJob,
    ) -> std::io::Result<Self> {
        if let Some(previous) = previous {
            self.shown = Some(previous);
        } else if self.shown.is_none() {
            self.snapshot(render, retirement);
        }
        let FittedState::Ready(graph) = self.state else {
            return Ok(self);
        };
        let (sender, receiver) = mpsc::channel();
        let device = render.device.clone();
        let queue = render.queue.clone();
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("calibraw-fitted".into())
            .spawn(move || {
                let heavy_on_shared_gpu = pace_heavy_edit(&device, &job.params);
                let gpu = graph.gpu();
                gpu.pace_submissions(true);
                match job.before.take() {
                    Some(Prelude::Reference(reference)) => {
                        let captured = reference.render(gpu, &device, &queue, &job.source);
                        let _ = reference.captured.send(captured);
                        repaint.request_repaint();
                    }
                    Some(Prelude::Original(original)) => original.render(gpu, &device, &queue),
                    None => {}
                }
                let started = Instant::now();
                let result = job.run(gpu, &device, &queue);
                wait_for_queue(&device, &queue);
                gpu.pace_submissions(false);
                let timing = FittedRenderTime {
                    elapsed: started.elapsed(),
                    heavy_on_shared_gpu,
                };
                let _ = sender.send((graph, result, timing));
                repaint.request_repaint();
            })?;
        self.state = FittedState::Rendering(receiver);
        Ok(self)
    }

    pub(crate) fn poll(&mut self) -> anyhow::Result<Option<FittedRenderTime>> {
        match &self.state {
            FittedState::Rendering(receiver) => match receiver.try_recv() {
                Ok((graph, result, timing)) => {
                    self.state = FittedState::Ready(graph);
                    return result.map(|()| Some(timing));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    anyhow::bail!("fitted preview worker stopped")
                }
                Err(mpsc::TryRecvError::Empty) => (),
            },
            // A worker that stopped dropped the graph as well; whoever waits
            // for the capture is told that it failed.
            FittedState::Releasing(receiver) => {
                if !matches!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    self.state = FittedState::Released;
                }
            }
            FittedState::Ready(..) | FittedState::Released => (),
        }
        Ok(None)
    }
}

pub(super) struct FittedJob {
    pub params: GpuParams,
    pub first: ProcessingStage,
    pub remove: Option<Arc<RemoveEditState>>,
    pub source: Arc<LoadedRaw>,
    pub exposure: ExposureParams,
    /// The mask layers to draw and upload before the render.
    pub masks: Option<DirtyMasks>,
    pub before: Option<Prelude>,
}

/// What a job renders in the graph before its own render replaces it.
pub(super) enum Prelude {
    /// The mask source, which is read back.
    Reference(Box<ReferenceCapture>),
    /// The original Compare paints beside the edit.
    Original(Box<OriginalCapture>),
}

/// Mask layers that changed since the graph last received them.
pub(super) struct DirtyMasks {
    pub stack: Arc<MaskStack>,
    pub preview_raw: Arc<LoadedRaw>,
    pub layers: [bool; MAX_LOCAL_MASKS],
}

impl DirtyMasks {
    /// Takes the layers marked in `dirty`, if any, of the graph of
    /// `preview_raw`, which the job then uploads.
    pub(super) fn take(
        dirty: &mut [bool; MAX_LOCAL_MASKS],
        stack: &Arc<MaskStack>,
        preview_raw: &Arc<LoadedRaw>,
    ) -> Option<Self> {
        dirty.contains(&true).then(|| Self {
            stack: Arc::clone(stack),
            preview_raw: Arc::clone(preview_raw),
            layers: std::mem::replace(dirty, [false; MAX_LOCAL_MASKS]),
        })
    }
}

/// A render of the photo without its edits in the fitted graph, which a worker
/// makes and reads back before the edit is rendered again or the graph is
/// released (`ai/source.rs`).
pub(in crate::app) struct ReferenceCapture {
    pub(in crate::app) preview_raw: Arc<LoadedRaw>,
    pub(in crate::app) exposure: ExposureParams,
    pub(in crate::app) remove: Arc<RemoveEditState>,
    pub(in crate::app) captured: mpsc::Sender<Result<MaskRgbImage, CaptureError>>,
}

impl ReferenceCapture {
    fn render(
        &self,
        gpu: &RawGpuPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: &LoadedRaw,
    ) -> Result<MaskRgbImage, CaptureError> {
        let params = GpuParams::new(&self.exposure, &MaskStack::default(), &self.preview_raw);
        render_mask_source(
            gpu,
            device,
            queue,
            &params,
            RemoveSceneContext::full_frame(&self.remove, source, &self.exposure),
        )
    }
}

impl FittedJob {
    fn run(
        &self,
        gpu: &RawGpuPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> anyhow::Result<()> {
        if let Some(masks) = &self.masks {
            CalibRawApp::upload_dirty_preview_masks(
                gpu,
                queue,
                &masks.stack,
                &masks.preview_raw,
                &mut masks.layers.clone(),
            )
            .map_err(anyhow::Error::msg)?;
        }
        for stage in [
            ProcessingStage::Raw,
            ProcessingStage::Tone,
            ProcessingStage::Output,
        ] {
            if stage >= self.first {
                if let Some(remove) = &self.remove {
                    gpu.dispatch_stage_with_remove(
                        queue,
                        device,
                        &self.params,
                        stage,
                        RemoveSceneContext::full_frame(remove, &self.source, &self.exposure),
                    )?;
                } else {
                    gpu.dispatch_stage(queue, device, &self.params, stage);
                }
            }
        }
        Ok(())
    }
}

impl CalibRawApp {
    /// Renders and reads back `reference` in the fitted graph, which must be
    /// ready, then renders what the preview shows again.
    pub(in crate::app) fn render_reference_in_fitted_graph(
        &mut self,
        reference: ReferenceCapture,
        full_raw: Arc<LoadedRaw>,
        render_state: &eframe::egui_wgpu::RenderState,
    ) {
        let mut masks = self.preview_mask_stack();
        // A mask added just now has no layer yet: the rebuilt graph shows it.
        if let Some(gpu) = self.preview.pipeline() {
            let layers = gpu.mask_layer_capacity();
            if masks.masks.len() > layers {
                Arc::make_mut(&mut masks).masks.truncate(layers);
            }
        }
        let mut job = self.whole_fitted_job(&masks, &reference.preview_raw, full_raw);
        job.before = Some(Prelude::Reference(Box::new(reference)));
        self.start_fitted_render(job, render_state);
    }

    /// Renders and reads back `reference` in the fitted graph, which must be
    /// ready, and releases the previews (`release_previews`): the capture is
    /// reported once the graph's memory is free.
    pub(in crate::app) fn release_previews_after_capture(
        &mut self,
        reference: ReferenceCapture,
        full_raw: Arc<LoadedRaw>,
        render_state: &eframe::egui_wgpu::RenderState,
    ) {
        self.forget_preview_renders();
        let graph = self
            .preview
            .gpu_pipeline
            .take()
            .expect("captures are made only in the ready fitted graph");
        match graph.release_after_capture(
            reference,
            full_raw,
            render_state,
            &self.preview.retired_textures,
            &self.egui_ctx,
        ) {
            Ok(graph) => self.preview.gpu_pipeline = Some(graph),
            Err(error) => self.report_error(ErrorKind::Preview, error.to_string()),
        }
    }

    /// Drops every preview graph, for work that needs their memory. The last
    /// fitted picture stays on the canvas, and a rebuild that renders the
    /// whole edit is owed (`apply_pending_preview_quality`). A graph a worker
    /// has stays: a later call drops it once it is back.
    pub(in crate::app) fn release_previews(
        &mut self,
        render_state: &eframe::egui_wgpu::RenderState,
    ) {
        if self.preview.fitted_rebuild.take().is_some() {
            self.preview.quality_dirty = true;
        }
        let Some(cfa_kind) = self.develop.loaded_raw.as_ref().map(|raw| raw.cfa_kind) else {
            return;
        };
        if self.preview.pipeline().is_none() {
            return;
        }
        self.forget_preview_renders();
        if let Some(graph) = self.preview.gpu_pipeline.as_mut() {
            graph.release(cfa_kind, render_state, &self.preview.retired_textures);
        }
    }

    /// Prepares the release of the ready fitted graph: keeps its compiled
    /// programs, drops the graphs beside it, and owes a rebuild in place of
    /// every pending render.
    fn forget_preview_renders(&mut self) {
        if let Some(gpu) = self.preview.pipeline() {
            self.preview.program_template = Some(gpu.program_template());
        }
        self.discard_auxiliary_previews();
        self.preview.drop_detail_rebuild();
        self.preview.pending_stage = None;
        self.preview.detail_pending_stage = None;
        self.preview.navigation_pending_stage = None;
        self.preview.detail_urgent = false;
        self.preview.quality_dirty = true;
    }

    pub(super) fn start_fitted_render(
        &mut self,
        job: FittedJob,
        render_state: &eframe::egui_wgpu::RenderState,
    ) {
        let graph = self
            .preview
            .gpu_pipeline
            .take()
            .expect("jobs are made only from the ready fitted graph");
        self.start_fitted_render_of(graph, None, job, render_state);
    }

    /// Installs `graph` rendering `job`, with `previous` or its own last
    /// picture shown meanwhile. Without a thread for it, the graph is built
    /// again.
    pub(super) fn start_fitted_render_of(
        &mut self,
        graph: FittedPipeline,
        previous: Option<ShownTexture>,
        job: FittedJob,
        render_state: &eframe::egui_wgpu::RenderState,
    ) {
        match graph.render(
            previous,
            render_state,
            &self.preview.retired_textures,
            &self.egui_ctx,
            job,
        ) {
            Ok(graph) => self.preview.gpu_pipeline = Some(graph),
            Err(error) => {
                self.preview.quality_dirty = true;
                self.report_error(ErrorKind::Preview, error.to_string());
            }
        }
    }
}
