//! The mask source: the photo developed without its edits but with its Remove
//! fills, which AI models, range masks and the people chips read. It is
//! rendered and read back on a worker, as both wait for the GPU, once per
//! content of the photo ([`MaskState::source_cache`]).
//!
//! Whoever needs it asks [`CalibRawApp::mask_source_ready`], naming what then
//! continues ([`MaskSourceUse`]). Desktops render a graph of their own.
//! Constrained memory has none to spare for it, so the fitted preview's
//! worker renders the source in the preview's graph and then the edit again,
//! while the canvas shows its copy of the last picture. Where the models that
//! wait for the source need the graph's memory, the worker releases the graph
//! instead (`preview_memory.rs`).

use super::*;
use crate::app::preview_visibility::PreviewVisibility;
use crate::app::processing_export::ReferenceCapture;
use crate::i18n::{tr, tr_fmt};
use crate::ui::progress_dialog::{ProgressCancel, ProgressDialog, TaskDone};

/// How long a capture runs before a dialog holds the UI for it.
const DIALOG_DELAY: Duration = Duration::from_millis(250);

/// What continues once the mask source is there.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum MaskSourceUse {
    Generated(AiMaskModel),
    /// Range components that have no source yet.
    Ranges,
    /// The range masks of a previewed snapshot.
    SnapshotPreview,
    /// The people job for these components (mask and component index).
    People(Vec<(usize, usize)>),
    /// The masks of people segmented before (`PeopleState::composes`).
    PeopleComposes,
    PeopleChips,
    Object(ObjectTarget),
    /// An Object component whose strokes are still to be painted.
    ObjectStrokes,
    AiUpdate,
}

/// The mask source being captured.
pub(crate) struct MaskSourceCapture {
    document_id: u64,
    asked: Instant,
    work: CaptureWork,
    waiting: Vec<MaskSourceUse>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureMode {
    /// Build a temporary dedicated graph of the photo up to `max_edge`.
    /// When `release_previews_first` is true (low-RAM mobile devices feeding AI
    /// models), open preview graphs are dropped first so the temporary graph
    /// runs within the freed GPU budget without coexisting with previews.
    OwnGraph {
        max_edge: u32,
        release_previews_first: bool,
    },
    /// Reuse the active fitted preview graph (low-RAM non-AI range captures,
    /// or fallback if `OwnGraph` hits `OverBudget`).
    FittedGraph,
}

enum CaptureWork {
    /// Not started: waits until required preview state is ready.
    Queued(CaptureMode),
    Running {
        mode: CaptureMode,
        receiver: mpsc::Receiver<Result<MaskRgbImage, CaptureError>>,
    },
}

pub(in crate::app) enum CaptureError {
    /// A graph of its own does not fit beside the preview's.
    OverBudget(String),
    Failed(String),
}

impl MaskState {
    /// Forgets the mask source, and one being captured: the content it shows
    /// changed.
    pub(in crate::app) fn forget_source(&mut self) {
        self.source_cache = None;
        self.source_capture = None;
    }
}

/// Renders `params`, the photo without its edits, in `gpu` and reads it back.
/// It waits for the GPU: for worker threads.
pub(in crate::app) fn render_mask_source(
    gpu: &RawGpuPipeline,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    params: &GpuParams,
    remove: RemoveSceneContext<'_>,
) -> Result<MaskRgbImage, CaptureError> {
    gpu.recompute_with_remove(queue, device, params, remove)
        .map_err(|error| {
            CaptureError::Failed(tr_fmt(
                "Could not apply Remove edits to the mask source: {error}",
                &[("error", &format!("{error:#}"))],
            ))
        })?;
    let rgba = gpu
        .read_output_region_blocking(device, queue, 0, 0, gpu.width, gpu.height)
        .map_err(|error| {
            CaptureError::Failed(tr_fmt(
                "Could not read the original photo for masking: {error}",
                &[("error", &format!("{error:#}"))],
            ))
        })?;
    MaskRgbImage::new(gpu.width, gpu.height, rgba).ok_or_else(|| {
        CaptureError::Failed(tr("The canonical mask source has invalid dimensions.").to_owned())
    })
}

/// A capture in a graph of its own.
struct OwnGraphCapture {
    device: wgpu::Device,
    queue: wgpu::Queue,
    programs: RawGpuProgramTemplate,
    full_raw: Arc<LoadedRaw>,
    exposure: ExposureParams,
    remove: Arc<RemoveEditState>,
    max_edge: u32,
}

impl OwnGraphCapture {
    fn run(&self) -> Result<MaskRgbImage, CaptureError> {
        let full_raw = &self.full_raw;
        if full_raw.uses_highlight_model(&self.exposure) {
            full_raw.prime_highlight_model(&self.exposure);
        }
        let source_edge = ai_mask_source_proxy_edge(full_raw.width, full_raw.height, self.max_edge);
        let raw = if full_raw.width.max(full_raw.height) <= source_edge {
            Arc::clone(full_raw)
        } else {
            Arc::new(build_proxy(
                full_raw,
                ProxySpec {
                    max_edge: source_edge,
                },
            ))
        };
        let params = GpuParams::new(&self.exposure, &MaskStack::default(), &raw);
        let gpu = RawGpuPipeline::new(
            &self.device,
            &self.queue,
            &raw,
            &params,
            PipelineOptions::new(ProcessingQuality::Preview)
                .mask_atlas_edge(64)
                .programs(&self.programs),
        )
        .map_err(|error| {
            let reason = format!("{error:#}");
            if error.to_string().contains("GPU pipelines already reserve") {
                CaptureError::OverBudget(reason)
            } else {
                CaptureError::Failed(tr_fmt(
                    "Could not prepare the original photo for masking: {error}",
                    &[("error", &reason)],
                ))
            }
        })?;
        gpu.pace_submissions(true);
        let captured = render_mask_source(
            &gpu,
            &self.device,
            &self.queue,
            &params,
            RemoveSceneContext::full_frame(&self.remove, full_raw, &self.exposure),
        );
        // Drop the temporary capture graph and drain device work before
        // returning so its GPU memory is freed before an AI model loads. The
        // UI's next frame handles a device lost here.
        drop(gpu);
        let _ = calibraw_gpu::poll_device(&self.device, wgpu::PollType::wait_indefinitely());
        captured
    }
}

impl CalibRawApp {
    /// Whether the mask source is there. When it is not, it is captured on a
    /// worker, and `then` continues once it is.
    pub(in crate::app) fn mask_source_ready(
        &mut self,
        then: MaskSourceUse,
        frame: &eframe::Frame,
    ) -> bool {
        if self.masks.source_cache.is_some() {
            return true;
        }
        self.queue_mask_source(then);
        self.start_mask_source_capture(frame);
        false
    }

    /// Chooses the mask-source capture mode for `feeds_models` given device
    /// capabilities and current free memory.
    fn choose_mask_source_mode(&self, feeds_models: bool) -> CaptureMode {
        if !self.caps().constrained_memory() {
            return CaptureMode::OwnGraph {
                max_edge: AI_MASK_SOURCE_MAX_EDGE,
                release_previews_first: false,
            };
        }
        if !self.memory_is_short_for_models() {
            // High-RAM phones (e.g. 8-12 GB) run a 2048 px capture beside previews.
            return CaptureMode::OwnGraph {
                max_edge: AI_MASK_SOURCE_MAX_EDGE_CONSTRAINED_HIGH,
                release_previews_first: false,
            };
        }
        if feeds_models {
            // Low-RAM tablets/phones (e.g. 4 GB M11) release previews first,
            // capture a 1536 px source in the freed GPU budget, and drop the
            // temporary capture graph before loading the ONNX model.
            CaptureMode::OwnGraph {
                max_edge: AI_MASK_SOURCE_MAX_EDGE_CONSTRAINED_LOW,
                release_previews_first: true,
            }
        } else {
            CaptureMode::FittedGraph
        }
    }

    fn mask_source_use_feeds_models(&self, then: &MaskSourceUse) -> bool {
        match then {
            MaskSourceUse::Generated(_) | MaskSourceUse::People(_) | MaskSourceUse::Object(_) => {
                true
            }
            MaskSourceUse::AiUpdate => self.masks.stack.content_dependencies().needs_ai(),
            MaskSourceUse::Ranges
            | MaskSourceUse::SnapshotPreview
            | MaskSourceUse::PeopleComposes
            | MaskSourceUse::PeopleChips
            | MaskSourceUse::ObjectStrokes => false,
        }
    }

    /// Has the next frame capture the mask source, after which `then`
    /// continues.
    pub(in crate::app) fn queue_mask_source(&mut self, then: MaskSourceUse) {
        let feeds_models = self.mask_source_use_feeds_models(&then);
        let initial_mode = self.choose_mask_source_mode(feeds_models);
        let document_id = self.persistence.document_generation;
        let capture = self
            .masks
            .source_capture
            .get_or_insert_with(|| MaskSourceCapture {
                document_id,
                asked: Instant::now(),
                work: CaptureWork::Queued(initial_mode),
                waiting: Vec::new(),
            });
        if !capture.waiting.contains(&then) {
            capture.waiting.push(then);
            // If a low-RAM capture was queued for Ranges (FittedGraph) and an
            // AI model joins before it starts, upgrade to the 1536 px AI mode.
            if feeds_models && matches!(capture.work, CaptureWork::Queued(CaptureMode::FittedGraph))
            {
                capture.work = CaptureWork::Queued(initial_mode);
            }
            self.egui_ctx.request_repaint();
        }
    }

    pub(crate) fn mask_source_pending(&self) -> bool {
        self.masks.source_capture.is_some()
    }

    /// Whether range components are to receive the source being captured.
    pub(in crate::app) fn ranges_wait_for_mask_source(&self) -> bool {
        self.masks
            .source_capture
            .as_ref()
            .is_some_and(|capture| capture.waiting.contains(&MaskSourceUse::Ranges))
    }

    /// Whether an object prompt waits for the source being captured.
    pub(super) fn objects_wait_for_mask_source(&self) -> bool {
        self.masks.source_capture.as_ref().is_some_and(|capture| {
            capture
                .waiting
                .iter()
                .any(|then| matches!(then, MaskSourceUse::Object(_)))
        })
    }

    /// Whether `model`'s job waits for the source being captured.
    pub(super) fn generated_mask_waits_for_source(&self, model: AiMaskModel) -> bool {
        self.masks
            .source_capture
            .as_ref()
            .is_some_and(|capture| capture.waiting.contains(&MaskSourceUse::Generated(model)))
    }

    fn start_mask_source_capture(&mut self, frame: &eframe::Frame) {
        let Some(MaskSourceCapture {
            work: CaptureWork::Queued(mode),
            ..
        }) = self.masks.source_capture
        else {
            return;
        };
        let started = match mode {
            CaptureMode::FittedGraph => {
                if self.preview.fitted_rendering() || self.released_preview_returns() {
                    return;
                }
                self.capture_in_fitted_graph(frame)
            }
            CaptureMode::OwnGraph {
                max_edge,
                release_previews_first,
            } => {
                if release_previews_first {
                    self.ai.needs_preview_memory = true;
                    self.yield_preview_memory_to_ai(frame);
                    self.platform.release_free_memory();
                    if self.preview.fitted_rendering() || self.preview.pipeline().is_some() {
                        self.egui_ctx.request_repaint();
                        return;
                    }
                }
                self.capture_in_own_graph(frame, max_edge)
            }
        };
        let receiver = started.unwrap_or_else(|error| {
            // Reported by the next frame, like a capture that failed.
            let (sender, receiver) = mpsc::channel();
            let _ = sender.send(Err(CaptureError::Failed(error)));
            self.egui_ctx.request_repaint();
            receiver
        });
        if let Some(capture) = self.masks.source_capture.as_mut() {
            capture.work = CaptureWork::Running { mode, receiver };
        }
    }

    /// Whether a model runs once the source being captured is there.
    pub(super) fn captured_source_feeds_models(&self) -> bool {
        self.masks.source_capture.as_ref().is_some_and(|capture| {
            capture
                .waiting
                .iter()
                .any(|then| self.mask_source_use_feeds_models(then))
        })
    }

    fn capture_in_own_graph(
        &self,
        frame: &eframe::Frame,
        max_edge: u32,
    ) -> Result<mpsc::Receiver<Result<MaskRgbImage, CaptureError>>, String> {
        let render_state = frame
            .wgpu_render_state()
            .ok_or_else(|| tr("The GPU preview is not available.").to_owned())?;
        let programs = self
            .preview
            .pipeline()
            .map(RawGpuPipeline::program_template)
            .or_else(|| self.preview.program_template.clone())
            .ok_or_else(|| tr("Open an image before creating this mask.").to_owned())?;
        let full_raw = self
            .develop
            .loaded_raw
            .clone()
            .ok_or_else(|| tr("The original photo is not available.").to_owned())?;
        let capture = OwnGraphCapture {
            device: render_state.device.clone(),
            queue: render_state.queue.clone(),
            programs,
            full_raw,
            exposure: self.develop.exposure.source_reference(),
            remove: Arc::clone(&self.inpaint.edits),
            max_edge,
        };
        Ok(spawn_ui_worker(&self.egui_ctx, move || capture.run()))
    }

    fn capture_in_fitted_graph(
        &mut self,
        frame: &eframe::Frame,
    ) -> Result<mpsc::Receiver<Result<MaskRgbImage, CaptureError>>, String> {
        let render_state = frame
            .wgpu_render_state()
            .ok_or_else(|| tr("The GPU preview is not available.").to_owned())?;
        if self.preview.pipeline().is_none() {
            return Err(tr("Open an image before creating this mask.").to_owned());
        }
        let preview_raw = self
            .develop
            .preview_raw
            .clone()
            .ok_or_else(|| tr("The preview image is not available yet.").to_owned())?;
        let full_raw = self
            .develop
            .loaded_raw
            .clone()
            .ok_or_else(|| tr("The original photo is not available.").to_owned())?;
        let (sender, receiver) = mpsc::channel();
        let reference = ReferenceCapture {
            preview_raw,
            exposure: self.develop.exposure.source_reference(),
            remove: Arc::clone(&self.inpaint.edits),
            captured: sender,
        };
        if self.captured_source_feeds_models() && self.memory_is_short_for_models() {
            self.release_previews_after_capture(reference, full_raw, render_state);
        } else {
            self.render_reference_in_fitted_graph(reference, full_raw, render_state);
        }
        Ok(receiver)
    }

    /// Starts a queued capture once it can run, and continues what waits for
    /// one that ended.
    pub(in crate::app) fn advance_mask_source_capture(&mut self, frame: &eframe::Frame) {
        self.start_mask_source_capture(frame);
        let Some(mut capture) = self.masks.source_capture.take() else {
            return;
        };
        if capture.document_id != self.persistence.document_generation {
            return;
        }
        let CaptureWork::Running { mode, receiver } = &capture.work else {
            self.masks.source_capture = Some(capture);
            return;
        };
        let running_mode = *mode;
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                self.masks.source_capture = Some(capture);
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(CaptureError::Failed(tr_fmt(
                "Could not read the original photo for masking: {error}",
                &[("error", &tr("its worker stopped unexpectedly"))],
            ))),
        };
        match result {
            Ok(source) => {
                self.masks.source_cache = Some(source);
                for then in capture.waiting {
                    self.use_mask_source(then, frame);
                }
            }
            Err(CaptureError::OverBudget(reason)) => {
                let next_mode = match running_mode {
                    CaptureMode::OwnGraph {
                        max_edge,
                        release_previews_first: true,
                    } if max_edge > AI_MASK_SOURCE_FALLBACK_EDGE => Some(CaptureMode::OwnGraph {
                        max_edge: AI_MASK_SOURCE_FALLBACK_EDGE,
                        release_previews_first: true,
                    }),
                    CaptureMode::OwnGraph {
                        max_edge,
                        release_previews_first: false,
                    } if self.caps().constrained_memory()
                        && max_edge > AI_MASK_SOURCE_MAX_EDGE_CONSTRAINED_LOW =>
                    {
                        Some(CaptureMode::OwnGraph {
                            max_edge: AI_MASK_SOURCE_MAX_EDGE_CONSTRAINED_LOW,
                            release_previews_first: false,
                        })
                    }
                    CaptureMode::OwnGraph {
                        release_previews_first: false,
                        ..
                    } => Some(CaptureMode::FittedGraph),
                    _ => None,
                };
                if let Some(next_mode) = next_mode {
                    calibraw_core::diagnostics::record(format!(
                        "Dedicated AI mask-source graph exceeded the GPU budget ({reason}); retrying with {next_mode:?}"
                    ));
                    capture.work = CaptureWork::Queued(next_mode);
                    self.masks.source_capture = Some(capture);
                } else {
                    self.give_up_mask_source(&capture.waiting, Some(reason));
                }
            }
            Err(CaptureError::Failed(error)) => {
                self.give_up_mask_source(&capture.waiting, Some(error));
            }
        }
        self.egui_ctx.request_repaint();
    }

    fn use_mask_source(&mut self, then: MaskSourceUse, frame: &eframe::Frame) {
        match then {
            MaskSourceUse::Generated(model) => {
                let _ = self.request_generated_mask(model, frame);
            }
            MaskSourceUse::Ranges => self.fill_range_mask_sources(),
            MaskSourceUse::SnapshotPreview => {
                PreviewVisibility::refresh_projection(&self.egui_ctx);
            }
            MaskSourceUse::People(components) => self.request_people_masks(components, frame),
            MaskSourceUse::Object(target) => self.request_object_mask(target),
            MaskSourceUse::AiUpdate => self.start_ai_update(),
            // Their owners look for the source every frame.
            MaskSourceUse::PeopleComposes
            | MaskSourceUse::PeopleChips
            | MaskSourceUse::ObjectStrokes => {}
        }
    }

    /// Ends the wait of `waiting` for a mask source that failed with `error`
    /// or was cancelled.
    fn give_up_mask_source(&mut self, waiting: &[MaskSourceUse], error: Option<String>) {
        let mut mask_error = false;
        for then in waiting {
            match then {
                MaskSourceUse::Ranges => {
                    if let Some(error) = &error {
                        self.ui.status = error.clone();
                    }
                }
                // The preview shows the snapshot without them.
                MaskSourceUse::SnapshotPreview => {}
                MaskSourceUse::AiUpdate => {
                    if let Some(error) = &error {
                        self.report_error(ErrorKind::AiUpdate, error.clone());
                    }
                }
                MaskSourceUse::PeopleComposes => {
                    self.ai.people.drop_waiting_composes();
                    mask_error = true;
                }
                MaskSourceUse::PeopleChips => {
                    // The panel offers to find people instead.
                    self.ai.people.show_no_chips();
                    mask_error = true;
                }
                MaskSourceUse::Object(target) => {
                    self.drop_unanswered_object_prompt(*target);
                    mask_error = true;
                }
                MaskSourceUse::Generated(_)
                | MaskSourceUse::People(_)
                | MaskSourceUse::ObjectStrokes => mask_error = true,
            }
        }
        if let Some(error) = error.filter(|_| mask_error) {
            self.report_ai_mask_error(error);
        }
    }

    /// Holds the UI while a capture that takes a while runs, as the job it
    /// is for does.
    pub(in crate::app) fn show_mask_source_dialog(&mut self, ctx: &egui::Context) {
        if self.ai.library_mask_refresh.is_some() {
            return;
        }
        let Some(capture) = self.masks.source_capture.as_ref() else {
            return;
        };
        // Resting the pointer on a snapshot holds nothing up.
        if capture.waiting == [MaskSourceUse::SnapshotPreview] {
            return;
        }
        let delay = DIALOG_DELAY.saturating_sub(capture.asked.elapsed());
        if !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return;
        }
        let tip = self.progress_tip(ctx);
        let cancelled = ProgressDialog {
            id: "mask-source-progress",
            title: tr("Preparing masks…"),
            tiles: None,
            progress: &ForegroundProgress::indeterminate(tr("Rendering image…")),
            cancel: ProgressCancel::Offered,
            warning: None,
            tip,
            done: TaskDone::OpenPhoto(tr("Masks ready")),
        }
        .show(ctx);
        if cancelled {
            if let Some(capture) = self.masks.source_capture.take() {
                self.give_up_mask_source(&capture.waiting, None);
            }
        }
    }

    pub(crate) fn report_ai_mask_error(&mut self, error: String) {
        self.report_error(ErrorKind::AiMask, error);
    }
}
