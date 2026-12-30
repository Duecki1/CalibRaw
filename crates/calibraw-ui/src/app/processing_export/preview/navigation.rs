//! The navigation proxy: the whole photo rendered small while the view is
//! zoomed in, for the full-frame tone statistics and maps a crop takes
//! (`full_frame_tone_pipeline`).
//!
//! Its proxy is reduced from the full source and its graph is built on a
//! worker, and so is every later render of it where fitted renders go to one
//! (`delegate_preview_render`). The worker owns the graph meanwhile, and the
//! preview dispatch waits for it, because the crops that follow read it.
//! Forgetting the preview drops the receiver, and with it the result.

use super::detail_render::wait_for_queue;
use super::*;
use crate::i18n::{tr, tr_fmt};

pub(crate) struct PreviewNavigation(NavigationState);

enum NavigationState {
    Ready(Box<NavigationGraph>),
    Rendering(mpsc::Receiver<Result<Box<NavigationGraph>, String>>),
}

struct NavigationGraph {
    gpu: RawGpuPipeline,
    raw: Arc<LoadedRaw>,
}

impl PreviewNavigation {
    /// The graph, unless a worker is rendering with it.
    pub(crate) fn gpu(&self) -> Option<&RawGpuPipeline> {
        match &self.0 {
            NavigationState::Ready(graph) => Some(&graph.gpu),
            NavigationState::Rendering(_) => None,
        }
    }
}

/// A render of the navigation proxy, owned so a worker can take it.
struct NavigationJob {
    /// `None` to build the graph from `template`, which renders every stage.
    graph: Option<Box<NavigationGraph>>,
    template: RawGpuProgramTemplate,
    first: ProcessingStage,
    full_raw: Arc<LoadedRaw>,
    exposure: ExposureParams,
    masks: Arc<MaskStack>,
    /// The mask layers that changed since the graph last received them.
    dirty_layers: [bool; MAX_LOCAL_MASKS],
    geometry: GeometryTransform,
    look: Option<crate::luts::ResolvedLook>,
    local_white_balance: Option<Arc<crate::pipeline::LocalWhiteBalanceMap>>,
    /// A previewed camera profile, which replaces the photo's own.
    profile_color: Option<Arc<crate::pipeline::ProfileColor>>,
    remove: Arc<RemoveEditState>,
}

impl NavigationJob {
    fn params(&self, raw: &LoadedRaw) -> GpuParams {
        GpuParams::new_with_profile_color(
            &self.exposure,
            &self.masks,
            raw,
            self.profile_color.as_ref().unwrap_or(&raw.profile_color),
        )
        .with_vignette_geometry(self.geometry)
        .with_look_lut(self.look.as_ref())
        .with_local_white_balance(self.local_white_balance.as_ref())
    }

    /// Renders the job; `paced` for a worker, which then also waits until the
    /// GPU has run it.
    fn run(
        mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        paced: bool,
    ) -> Result<Box<NavigationGraph>, String> {
        let graph = match self.graph.take() {
            Some(graph) => {
                if self.dirty_layers.contains(&true) {
                    CalibRawApp::upload_dirty_preview_masks(
                        &graph.gpu,
                        queue,
                        &self.masks,
                        &graph.raw,
                        &mut self.dirty_layers,
                    )?;
                }
                graph
            }
            None => {
                self.first = ProcessingStage::Raw;
                self.build(device, queue)?
            }
        };
        let params = self.params(&graph.raw);
        graph.gpu.pace_submissions(paced);
        let rendered = [
            ProcessingStage::Raw,
            ProcessingStage::Tone,
            ProcessingStage::Output,
        ]
        .into_iter()
        .filter(|stage| *stage >= self.first)
        .try_for_each(|stage| {
            graph.gpu.dispatch_stage_with_remove(
                queue,
                device,
                &params,
                stage,
                RemoveSceneContext::full_frame(&self.remove, &self.full_raw, &self.exposure),
            )
        });
        if paced {
            wait_for_queue(device, queue);
            graph.gpu.pace_submissions(false);
        }
        rendered.map_err(|error| {
            tr_fmt(
                "Could not apply Remove to navigation preview: {error}",
                &[("error", &format!("{error:#}"))],
            )
        })?;
        Ok(graph)
    }

    fn build(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Box<NavigationGraph>, String> {
        let max_edge = navigation_proxy_edge();
        let raw = if self.full_raw.width.max(self.full_raw.height) <= max_edge {
            Arc::clone(&self.full_raw)
        } else {
            Arc::new(build_proxy(&self.full_raw, ProxySpec { max_edge }))
        };
        let gpu = RawGpuPipeline::new(
            device,
            queue,
            &raw,
            &self.params(&raw),
            PipelineOptions::new(ProcessingQuality::Preview)
                .profile_preview(crate::app::lifecycle::reserves_profile_preview(&raw))
                .mask_atlas_edge(navigation_mask_edge())
                .short_renders()
                .mask_layers(preview_mask_layer_capacity(self.masks.masks.len()))
                .programs(&self.template),
        )
        .map_err(|error| navigation_error(&format!("{error:#}")))?;
        CalibRawApp::upload_preview_masks(&gpu, queue, &self.masks, &raw)?;
        Ok(Box::new(NavigationGraph { gpu, raw }))
    }
}

fn navigation_error(error: &str) -> String {
    tr_fmt(
        "Could not prepare the adjusted navigation preview: {error}",
        &[("error", &error)],
    )
}

impl PreviewState {
    pub(super) fn navigation_rendering(&self) -> bool {
        matches!(
            self.navigation,
            Some(PreviewNavigation(NavigationState::Rendering(_)))
        )
    }
}

impl CalibRawApp {
    /// Takes the navigation graph back from its worker once it has rendered.
    pub(super) fn poll_navigation_preview(&mut self) {
        let Some(PreviewNavigation(NavigationState::Rendering(receiver))) =
            &self.preview.navigation
        else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(navigation_error(tr(
                "Preview rebuild worker stopped unexpectedly.",
            ))),
        };
        self.install_navigation(result);
    }

    fn install_navigation(&mut self, result: Result<Box<NavigationGraph>, String>) {
        match result {
            Ok(graph) => {
                self.preview.navigation = Some(PreviewNavigation(NavigationState::Ready(graph)));
            }
            Err(error) => {
                self.preview.navigation = None;
                self.preview.navigation_pending_stage = None;
                self.report_error(ErrorKind::Preview, error);
            }
        }
        self.egui_ctx.request_repaint();
    }

    pub(in crate::app) fn advance_navigation_preview(&mut self, frame: &eframe::Frame) {
        if self.preview.navigation_rendering()
            || self.ai_denoise_running()
            || self.defer_navigation_preview()
        {
            return;
        }
        let zoomed = self.preview.zoomed_in();
        let masks = self.preview_mask_stack();
        if self
            .preview
            .navigation
            .as_ref()
            .and_then(PreviewNavigation::gpu)
            .is_some_and(|gpu| gpu.mask_layer_capacity() < masks.masks.len().max(1))
        {
            self.preview.navigation = None;
            if zoomed {
                self.preview.navigation_pending_stage = Some(ProcessingStage::Raw);
            }
        }
        let Some(stage) = self.preview.navigation_pending_stage else {
            if !zoomed {
                self.preview.navigation = None;
            }
            return;
        };
        let Some(full_raw) = self.develop.loaded_raw.clone() else {
            self.preview.navigation_pending_stage = None;
            return;
        };
        if self.preview.navigation.is_none() && !zoomed {
            self.preview.navigation_pending_stage = None;
            return;
        }
        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };
        let Some(template) = self
            .preview
            .pipeline()
            .map(RawGpuPipeline::program_template)
        else {
            return;
        };
        let mut job = NavigationJob {
            graph: None,
            template,
            first: stage,
            full_raw,
            exposure: self.develop.target_exposure,
            masks,
            dirty_layers: self.masks.navigation_dirty_layers,
            geometry: self.develop.geometry,
            look: self.develop.target_look.clone(),
            local_white_balance: self.develop.target_local_white_balance.clone(),
            profile_color: self.develop.target_profile_color.clone(),
            remove: Arc::clone(&self.inpaint.edits),
        };
        let (device, queue) = (&render_state.device, &render_state.queue);
        let on_worker = match &self.preview.navigation {
            Some(PreviewNavigation(NavigationState::Ready(graph))) => {
                let params = job.params(&graph.raw);
                let delegated = self.delegate_preview_render(device, &params, Batch::Other);
                if !delegated && !self.edit_programs_ready(&params, &graph.raw) {
                    return;
                }
                delegated
            }
            _ => true,
        };
        // The output stage changes nothing a crop takes from here, and the
        // dispatch would wait for the worker before it renders the crop.
        if on_worker
            && stage == ProcessingStage::Output
            && (self.preview.pending_stage.is_some()
                || self.preview.detail_pending_stage.is_some()
                || self.preview.crop_edit_rendering())
        {
            return;
        }
        if let Some(PreviewNavigation(NavigationState::Ready(graph))) =
            self.preview.navigation.take()
        {
            job.graph = Some(graph);
        }
        self.masks.navigation_dirty_layers.fill(false);
        self.preview.navigation_pending_stage = None;
        if !on_worker {
            let result = job.run(device, queue, false);
            self.install_navigation(result);
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let (device, queue) = (device.clone(), queue.clone());
        let repaint = self.egui_ctx.clone();
        match std::thread::Builder::new()
            .name("calibraw-navigation".to_owned())
            .spawn(move || {
                let _ = sender.send(job.run(&device, &queue, true));
                repaint.request_repaint();
            }) {
            Ok(_) => {
                self.preview.navigation =
                    Some(PreviewNavigation(NavigationState::Rendering(receiver)));
            }
            Err(error) => self.install_navigation(Err(navigation_error(&error.to_string()))),
        }
    }
}
