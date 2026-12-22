//! The fitted graph is either available to the editor or owned by one render
//! job. The latter can wait on GPU fences while Android continues to deliver
//! input. Replacing the graph drops the receiver, so an old document's job
//! cannot install its result in the new document.

use super::detail_render::wait_for_queue;
use super::*;
use crate::app::ai::{render_mask_source, CaptureError};
use crate::app::preview_texture::ShownTexture;

pub(crate) struct FittedPipeline {
    state: FittedState,
    // Reuse the display copy across gestures. It is allocated only on a
    // device which delegates fitted rendering to a worker.
    shown: Option<ShownTexture>,
    size: [u32; 2],
    source_texture: egui::TextureId,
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
}

impl From<PreviewPipeline> for FittedPipeline {
    fn from(graph: PreviewPipeline) -> Self {
        Self {
            size: [graph.gpu().width, graph.gpu().height],
            source_texture: graph.texture(),
            state: FittedState::Ready(Box::new(graph)),
            shown: None,
        }
    }
}

impl FittedPipeline {
    pub(crate) fn presented(&self) -> Option<&PreviewPipeline> {
        match &self.state {
            FittedState::Ready(graph) => Some(graph),
            FittedState::Rendering(..) => None,
        }
    }

    pub(crate) fn texture(&self) -> egui::TextureId {
        self.shown
            .as_ref()
            .map(ShownTexture::texture)
            .unwrap_or_else(|| {
                self.presented()
                    .expect("a running graph has a display copy")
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
            FittedState::Rendering(..) => None,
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
                        reference.capture(gpu, &device, &queue, &job.source);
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
        if let FittedState::Rendering(receiver) = &self.state {
            match receiver.try_recv() {
                Ok((graph, result, timing)) => {
                    self.state = FittedState::Ready(graph);
                    return result.map(|()| Some(timing));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    anyhow::bail!("fitted preview worker stopped")
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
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

/// A render of the photo without its edits in the fitted graph, which a job
/// makes and reads back before its own render replaces it (`ai/source.rs`).
pub(in crate::app) struct ReferenceCapture {
    pub(in crate::app) preview_raw: Arc<LoadedRaw>,
    pub(in crate::app) exposure: ExposureParams,
    pub(in crate::app) remove: Arc<RemoveEditState>,
    pub(in crate::app) captured: mpsc::Sender<Result<MaskRgbImage, CaptureError>>,
}

impl ReferenceCapture {
    fn capture(
        &self,
        gpu: &RawGpuPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: &LoadedRaw,
    ) {
        let params = GpuParams::new(&self.exposure, &MaskStack::default(), &self.preview_raw);
        let _ = self.captured.send(render_mask_source(
            gpu,
            device,
            queue,
            &params,
            RemoveSceneContext::full_frame(&self.remove, source, &self.exposure),
        ));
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
