//! The reduced preview shown while a control is dragged.
//!
//! On a GPU that needs more than a few frames for the preview, a slider drag
//! falls far behind the pointer. While a control is dragged, a second graph at
//! half the edge (a quarter of the pixels and of the GPU time) follows it, and
//! the sharp preview waits. When the drag ends, the sharp preview renders
//! everything it missed (`queue_preview_processing` keeps merging the stage it
//! owes while it waits) and replaces the reduced one once it is done.
//!
//! A mask handle, brush or mask slider drag is followed the same way. Each
//! edit marks the layers it changes (`MaskState::reduced_dirty_layers`), and
//! the reduced graph rasterizes only those, at its own small atlas
//! (`interactive_mask_edge`), before its Output stage; the sharp preview
//! rasterizes them at its full atlas once, when it catches up.
//!
//! What is reduced depends on the view. The photo is shown whole by the fitted
//! preview, so the reduced graph is the whole photo at half the fitted edge.
//! Zoomed in, the sharp crop (`PreviewDetail`) covers the view and is the
//! larger graph, so the reduced graph is that same part of the photo at half
//! the crop's edge, drawn with the crop's coordinates
//! (`processing_export::preview::interactive_crop`).
//!
//! Which GPUs need it is measured, not assumed (`gpu_is_slow`): the dispatch
//! gate times the batches of the preview that is shown.
//!
//! An edit that takes the GPU long even at that size is rendered on a worker
//! (`processing_export::preview::interactive_render`); what is edited meanwhile
//! is merged into its next render.
//!
//! The reduced graph is built from the sharp one's source on a worker once the
//! editor is quiet, so a drag finds it ready; one that starts earlier just
//! uses the sharp preview. There is one at a time: changing the zoom drops it
//! and builds the other, so it never adds more than a quarter of a graph.

use super::preview_dispatch_gate::Batch;
use super::preview_texture::ShownTexture;
use super::processing_export::{pace_heavy_edit, ReducedGraph, ReducedJob};
use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::RenderTier;

/// Minimum long edge of a temporary drag image. The M11's fitted proxy can
/// itself be only 640 pixels long and still take seconds with Lens Blur.
const MIN_DRAG_EDGE_MOBILE: u32 = 320;
const MIN_DRAG_EDGE_DESKTOP: u32 = 640;

/// A fitted batch time above this makes the reduced preview follow
/// drags. At about 22 frames a second a drag starts to feel behind.
const ENGAGE_ABOVE_MS: f32 = 45.0;

/// A median below this lets the fitted preview follow drags again. The gap
/// keeps the choice from flipping on noise.
const RELEASE_BELOW_MS: f32 = 25.0;

/// How long the fitted preview has to be current before it replaces the
/// reduced one, so a final value that arrives late is not shown twice.
const SETTLE_DELAY: Duration = Duration::from_millis(80);

/// A drag whose value stays put this long lets the fitted preview catch up
/// while the pointer is still down.
const HOLD_STILL: Duration = Duration::from_millis(300);

/// How long after a drag ends or pauses the reduced preview goes on owning the
/// edits before the sharp preview starts to catch up. The GPU cannot take back
/// a batch it was given, so a control grabbed again within it finds the GPU
/// free instead of busy with a sharp render that the next edit outdates.
const CATCH_UP_DELAY: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InteractiveMode {
    /// Follow drags with the reduced preview where the GPU is slow.
    Auto,
    Always,
    Off,
}

/// The mode from the setting (`fallback_enabled`): `Auto` when it is on, `Off`
/// when it is not. `CALIBRAW_INTERACTIVE_PREVIEW=off|auto|always` overrides the
/// setting on the desktop, to compare the two paths on a fast GPU.
fn interactive_mode(fallback_enabled: bool) -> InteractiveMode {
    static OVERRIDE: std::sync::OnceLock<Option<InteractiveMode>> = std::sync::OnceLock::new();
    let forced =
        *OVERRIDE.get_or_init(
            || match std::env::var("CALIBRAW_INTERACTIVE_PREVIEW").as_deref() {
                Ok("always") => Some(InteractiveMode::Always),
                Ok("off") => Some(InteractiveMode::Off),
                Ok("auto") => Some(InteractiveMode::Auto),
                _ => None,
            },
        );
    forced.unwrap_or(if fallback_enabled {
        InteractiveMode::Auto
    } else {
        InteractiveMode::Off
    })
}

/// The edge of the reduced graph for a source of `source_edge`, or `None`
/// where the source is small enough already.
fn interactive_edge(source_edge: u32, constrained_memory: bool) -> Option<u32> {
    let edge = source_edge / 2;
    let minimum = if constrained_memory {
        MIN_DRAG_EDGE_MOBILE
    } else {
        MIN_DRAG_EDGE_DESKTOP
    };
    (edge >= minimum).then_some(edge)
}

/// The reduced whole-photo graph renders half the fitted edge, so its mask
/// atlas can be small.
fn interactive_mask_edge() -> u32 {
    if PlatformCaps::CURRENT.constrained_memory() {
        384
    } else {
        512
    }
}

/// Whether the fitted preview is too slow to follow a drag. Between the two
/// thresholds the last answer stands; before there are timings, a device with
/// little memory is assumed to be slow.
fn gpu_is_slow(
    mode: InteractiveMode,
    latency_ms: Option<f32>,
    was_slow: bool,
    constrained_memory: bool,
) -> bool {
    match mode {
        InteractiveMode::Always => true,
        InteractiveMode::Off => false,
        InteractiveMode::Auto => match latency_ms {
            Some(ms) if ms > ENGAGE_ABOVE_MS => true,
            Some(ms) if ms < RELEASE_BELOW_MS => false,
            Some(_) => was_slow,
            None => was_slow || constrained_memory,
        },
    }
}

/// Which preview the canvas shows while a control is dragged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DragPhase {
    /// The fitted preview follows every edit.
    #[default]
    Idle,
    /// A control is dragged: the reduced preview follows it and the fitted
    /// one waits.
    Dragging { last_edit: Instant },
    /// The drag ended or paused: the fitted preview catches up while the
    /// reduced one stays on screen.
    Settling { since: Instant },
}

/// What decides the next phase.
#[derive(Clone, Copy, Debug)]
struct DragInput {
    /// The reduced preview may stand in for the fitted one right now.
    eligible: bool,
    /// A widget is being dragged.
    dragging_control: bool,
    /// An edit was queued since the last frame.
    edit: bool,
    /// The sharp preview (the fitted one, or the crop when zoomed in) shows
    /// every edit and the GPU has finished it.
    sharp_current: bool,
    now: Instant,
}

impl DragPhase {
    fn next(self, input: DragInput) -> Self {
        let now = input.now;
        if !input.eligible {
            return Self::Idle;
        }
        match self {
            Self::Idle => {
                if input.dragging_control && input.edit {
                    Self::Dragging { last_edit: now }
                } else {
                    self
                }
            }
            Self::Dragging { last_edit } => {
                if input.dragging_control && input.edit {
                    Self::Dragging { last_edit: now }
                } else if !input.dragging_control
                    || now.saturating_duration_since(last_edit) >= HOLD_STILL
                {
                    Self::Settling { since: now }
                } else {
                    self
                }
            }
            Self::Settling { since } => {
                if input.dragging_control && input.edit {
                    Self::Dragging { last_edit: now }
                } else if input.sharp_current
                    && now.saturating_duration_since(since) >= SETTLE_DELAY
                {
                    Self::Idle
                } else {
                    self
                }
            }
        }
    }

    fn is_dragging(self) -> bool {
        matches!(self, Self::Dragging { .. })
    }

    /// Whether the reduced preview still owns the edits at `now`: while
    /// dragging, and for `CATCH_UP_DELAY` after.
    fn follows(self, now: Instant) -> bool {
        match self {
            Self::Idle => false,
            Self::Dragging { .. } => true,
            Self::Settling { since } => now.saturating_duration_since(since) < CATCH_UP_DELAY,
        }
    }
}

/// The reduced graph.
struct InteractivePreview {
    reduced: ReducedGraph,
    /// What it was reduced from, the fitted proxy or the sharp crop's raw. It
    /// is dropped once that changes.
    source: Arc<LoadedRaw>,
    /// The masks it has room for.
    mask_layers: usize,
    /// It has rendered since it was built, so its texture holds a picture.
    rendered: bool,
}

/// A reduction of the current sharp source (the fitted proxy, or the zoomed
/// crop's raw) being prepared.
struct WarmUp {
    source: Arc<LoadedRaw>,
    receiver: mpsc::Receiver<Arc<LoadedRaw>>,
}

#[derive(Default)]
pub(crate) struct InteractiveState {
    graph: Option<InteractivePreview>,
    warm: Option<WarmUp>,
    /// The proxy a reduced graph could not be built for, which is not tried
    /// again.
    failed_for: Option<Arc<LoadedRaw>>,
    phase: DragPhase,
    /// The reduced preview owns the edits (`DragPhase::follows`): the sharp
    /// preview keeps what it owes until that ends.
    following: bool,
    /// The fitted preview is too slow to follow a drag (`gpu_is_slow`).
    slow: bool,
    /// The weakest stage an edit queued since the last frame needs.
    edit: Option<ProcessingStage>,
    /// What the reduced graph still has to render.
    pending: Option<ProcessingStage>,
    /// The reduced graph shows every edit made so far.
    synced: bool,
    /// The masks have to be uploaded to it before it renders.
    masks_pending: bool,
    /// The control drag being timed, for the diagnostics line when it ends.
    drag: Option<DragLog>,
}

struct DragLog {
    started: Instant,
    edits: u32,
    /// The reduced preview followed some of it.
    reduced_used: bool,
    /// The sharp preview's batch kind when it started. Zooming during the
    /// drag does not change it, so both counts below are of the same kind.
    sharp_batch: Batch,
    /// How many reduced and `sharp_batch` batches had finished when it started.
    batches_before: [u64; 2],
}

impl InteractiveState {
    /// The reduced graph's pipeline, while one exists and no worker has it.
    pub(in crate::app) fn gpu(&self) -> Option<&RawGpuPipeline> {
        self.graph.as_ref().and_then(|graph| graph.reduced.gpu())
    }

    /// Whether a worker renders the reduced graph.
    pub(in crate::app) fn rendering(&self) -> bool {
        self.graph.is_some() && self.gpu().is_none()
    }

    /// An edit was queued for the fitted preview.
    pub(crate) fn note_edit(&mut self, stage: ProcessingStage) {
        self.edit = Some(self.edit.map_or(stage, |existing| existing.min(stage)));
    }

    pub(in crate::app) fn pending_stage(&self) -> Option<ProcessingStage> {
        self.pending
    }

    fn visible(&self) -> bool {
        self.phase != DragPhase::Idle && self.graph.as_ref().is_some_and(|graph| graph.rendered)
    }

    /// The texture to show instead of the fitted one.
    pub(crate) fn texture(&self) -> Option<egui::TextureId> {
        match self.graph.as_ref()? {
            InteractivePreview {
                reduced: ReducedGraph::Whole { graph, .. },
                ..
            } if self.visible() => Some(graph.texture()),
            _ => None,
        }
    }

    /// The texture to show instead of the sharp crop's. It has the crop's
    /// coordinates (`PreviewDetailImage`).
    pub(crate) fn crop_texture(&self) -> Option<egui::TextureId> {
        match self.graph.as_ref()? {
            InteractivePreview {
                reduced: ReducedGraph::Crop { detail, .. },
                ..
            } if self.visible() => Some(detail.pipeline.texture()),
            _ => None,
        }
    }

    /// Moves to `next`, keeping what the reduced graph owes in step. `edit` is
    /// the weakest stage queued this frame, and `following` whether the
    /// reduced preview owns the edits (`DragPhase::follows`).
    fn enter(&mut self, next: DragPhase, following: bool, edit: Option<ProcessingStage>) {
        let entering = next.is_dragging() && !self.phase.is_dragging();
        self.following = following;
        if following {
            if !self.synced && (entering || edit.is_some()) {
                // Everything is rendered once, with the masks uploaded, so the
                // graph shows the edit as it is and not as it was when it
                // last followed a drag.
                self.pending = Some(ProcessingStage::Raw);
                self.masks_pending = true;
            } else if let Some(stage) = edit {
                self.pending = Some(self.pending.map_or(stage, |pending| pending.min(stage)));
            }
        } else {
            // An edit that arrives while the fitted preview owns the edits, or
            // work left over, means the reduced graph has fallen behind.
            if edit.is_some() || self.pending.is_some() {
                self.synced = false;
            }
            self.pending = None;
        }
        self.phase = next;
    }

    pub(in crate::app) fn forget_drag_speed(&mut self) {
        self.slow = false;
        self.drag = None;
    }

    /// Drops the graph and everything prepared for it.
    pub(in crate::app) fn reset(&mut self) {
        self.graph = None;
        self.warm = None;
        self.phase = DragPhase::Idle;
        self.following = false;
        self.pending = None;
        self.synced = false;
        self.masks_pending = false;
    }
}

/// The preview whose picture is on the canvas: the reduced one while it
/// stands in (`None` while a worker renders it), otherwise the fitted one.
/// Takes the fields so a caller can hold other parts of `PreviewState` mutably
/// meanwhile.
pub(crate) fn shown_pipeline<'a>(
    fitted: Option<&'a PreviewPipeline>,
    interactive: &'a InteractiveState,
) -> Option<&'a PreviewPipeline> {
    match interactive.graph.as_ref() {
        Some(InteractivePreview {
            reduced: ReducedGraph::Whole { graph, .. },
            ..
        }) if interactive.visible() => graph.presented(),
        _ => fitted,
    }
}

impl CalibRawApp {
    /// Whether the reduced preview may stand in for the sharp one, whatever
    /// the speed of the GPU: a plain photo, nothing rebuilding, and zoomed in
    /// a crop that covers the view.
    fn interactive_usable(&self) -> bool {
        interactive_mode(self.preferences.interactive_preview_fallback) != InteractiveMode::Off
            && self.preview.gpu_pipeline.is_some()
            && !self.preview.original_requested
            && !self.preview_is_preparing()
            && !self.lens_correction_busy()
            // An export tile needs the memory the reduced graph would hold.
            && self.export.task.is_none()
            // The reduced graph has no AI source.
            && !self.develop.target_exposure.ai_denoise_enabled
            // The clipping overlay is composed from the sharp output.
            && !self.preview.clipping.shadows
            && !self.preview.clipping.highlights
            && !self.fitted_mask_capacity_stale()
            && (!self.preview.zoomed_in() || self.sharp_crop_covers_view())
    }

    /// Whether the sharp crop is there to be reduced: it covers the part of
    /// the photo in view. It need not be the crop this view would get
    /// (`preview_detail_is_current`): one prepared for a view since moved,
    /// coarser than the zoom asks for, with a smaller border than the edit
    /// needs, or about to be replaced by a crop a worker renders, still shows
    /// everything a drag changes. The replacement waits for the end of the
    /// drag (`poll_preview_detail_rebuild_worker`), so the crop stays put
    /// under the reduced one, and is refreshed after. A drag already followed
    /// keeps it wherever the view goes.
    fn sharp_crop_covers_view(&self) -> bool {
        self.preview.detail.as_ref().is_some_and(|detail| {
            detail.revision == self.preview.revision
                && (self.preview.interactive.phase != DragPhase::Idle
                    || (0..2).all(|axis| {
                        detail.uv_rect.min[axis] <= self.preview.visible_uv.min[axis] + 1e-6
                            && detail.uv_rect.max[axis] >= self.preview.visible_uv.max[axis] - 1e-6
                    }))
        })
    }

    /// Whether the sharp preview has every edit queued so far rendered. It
    /// is the crop when zoomed in, as the fitted preview is not on the canvas.
    fn sharp_preview_rendered(&self) -> bool {
        if self.preview.zoomed_in() {
            self.preview.detail_pending_stage.is_none()
                && !self.preview.crop_edit_rendering()
                && self.preview_detail_is_current()
        } else {
            !self.preview.fitted_rendering() && self.preview.pending_stage.is_none()
        }
    }

    /// Whether the reduced preview owns the edits: a control is being dragged,
    /// or was a moment ago. The sharp preview waits meanwhile.
    pub(in crate::app) fn interactive_following(&self) -> bool {
        self.preview.interactive.following
    }

    /// The tier of the costly effects (the light bake, Lens Blur) for a sharp
    /// preview rendered now (docs/rework/DEPTH_EFFECTS_PLAN.md §4.4): Draft
    /// while a control or an effect's handle is dragged, so the drag stays
    /// quick, else Final. The reduced preview always renders Draft.
    pub(in crate::app) fn sharp_render_tier(&self) -> RenderTier {
        if super::interaction::control_dragged(&self.egui_ctx) {
            RenderTier::Draft
        } else {
            RenderTier::Final
        }
    }

    /// Notes a sharp render with `params`, so a Draft render is refined once
    /// the drag ends.
    pub(in crate::app) fn note_sharp_render_tier(&mut self, params: &GpuParams, tier: RenderTier) {
        if tier == RenderTier::Draft && params.uses_render_tier() {
            self.preview.draft_rendered = true;
        }
    }

    /// Once no control is dragged, renders the output stage of the sharp
    /// previews again if they last rendered Draft: the same "sharp after
    /// release" refine the reduced preview gets. Both tiers estimate the same
    /// light and blur, so only their detail changes.
    fn refine_draft_render(&mut self) {
        if !self.preview.draft_rendered || super::interaction::control_dragged(&self.egui_ctx) {
            return;
        }
        self.preview.draft_rendered = false;
        self.queue_preview_processing(ProcessingStage::Output);
        if self.preview.detail.is_some() {
            self.preview.detail_pending_stage = Some(
                self.preview
                    .detail_pending_stage
                    .map_or(ProcessingStage::Output, |stage| {
                        stage.min(ProcessingStage::Output)
                    }),
            );
        }
    }

    /// Keeps the reduced graph (builds it when the editor is quiet, drops it
    /// when it cannot be used) and advances the drag phase.
    pub(in crate::app) fn advance_interactive_preview(&mut self, frame: &eframe::Frame) {
        self.refine_draft_render();
        self.poll_interactive_render(frame);
        let now = Instant::now();
        let edit = self.preview.interactive.edit.take();
        let usable = self.interactive_usable();
        let sharp_batch = if self.preview.zoomed_in() {
            Batch::Detail
        } else {
            Batch::Fitted
        };
        let latency = self
            .preview
            .dispatch_gate
            .drag_latency_ms(sharp_batch, ENGAGE_ABOVE_MS);
        let slow = gpu_is_slow(
            interactive_mode(self.preferences.interactive_preview_fallback),
            latency,
            self.preview.interactive.slow,
            self.caps().constrained_memory(),
        );
        self.preview.interactive.slow = slow;
        // A crop a worker is replacing keeps the reduced graph it has, but
        // gets none built: the replacement would need its own.
        let replacing_crop = self.preview.zoomed_in() && self.preview.detail_rebuild.is_some();
        let keep_or_build = !replacing_crop || self.preview.interactive.graph.is_some();
        self.maintain_interactive_graph(frame, usable && slow && keep_or_build);

        let eligible = usable && slow && self.interactive_graph_current();
        // The GPU has finished what it was given, too, so the sharp picture
        // that replaces the reduced one is on the screen.
        let sharp_current = self.sharp_preview_rendered()
            && frame.wgpu_render_state().is_none_or(|render_state| {
                self.preview.dispatch_gate.poll_open(&render_state.device)
            });
        let before = self.preview.interactive.phase;
        let dragging_control = super::interaction::control_dragged(&self.egui_ctx);
        let next = before.next(DragInput {
            eligible,
            dragging_control,
            edit: edit.is_some(),
            sharp_current,
            now,
        });
        self.preview
            .interactive
            .enter(next, next.follows(now), edit);
        self.log_drag(next, edit.is_some(), dragging_control, now);
        match next {
            DragPhase::Idle => {}
            DragPhase::Dragging { .. } => self.egui_ctx.request_repaint_after(HOLD_STILL),
            DragPhase::Settling { since } => {
                // The frame that ends the wait starts the sharp preview.
                let wait = CATCH_UP_DELAY.saturating_sub(now.saturating_duration_since(since));
                self.egui_ctx.request_repaint_after(if wait.is_zero() {
                    SETTLE_DELAY
                } else {
                    wait
                });
            }
        }
    }

    /// One line per control drag for the diagnostics, with the rates and
    /// timings that show what the reduced preview gains (or would).
    fn log_drag(&mut self, next: DragPhase, edit: bool, dragging_control: bool, now: Instant) {
        let zoomed_now = self.preview.zoomed_in();
        let gate = &self.preview.dispatch_gate;
        let state = &mut self.preview.interactive;
        let completed = |sharp_batch| {
            [
                gate.completed(Batch::Interactive),
                gate.completed(sharp_batch),
            ]
        };
        if state.drag.is_none() && dragging_control && edit {
            let sharp_batch = if zoomed_now {
                Batch::Detail
            } else {
                Batch::Fitted
            };
            state.drag = Some(DragLog {
                started: now,
                edits: 0,
                reduced_used: false,
                sharp_batch,
                batches_before: completed(sharp_batch),
            });
        }
        let Some(drag) = state.drag.as_mut() else {
            return;
        };
        drag.edits += u32::from(edit);
        drag.reduced_used |= next.is_dragging();
        if dragging_control {
            return;
        }
        let sharp_batch = drag.sharp_batch;
        let zoomed = sharp_batch == Batch::Detail;
        let batches = completed(sharp_batch);
        let seconds = now.saturating_duration_since(drag.started).as_secs_f64();
        // The totals only grow, and both reads are of the same kinds.
        let reduced = batches[0].saturating_sub(drag.batches_before[0]);
        let sharp = batches[1].saturating_sub(drag.batches_before[1]);
        calibraw_core::diagnostics::record(format!(
            "Control drag{}: {} edits over {seconds:.2}s, reduced preview {} ({:?} mode, GPU judged {}), {reduced} reduced and {sharp} {} GPU batches ({:.1} a second); median batch reduced {:?} ms, {} {:?} ms",
            if zoomed { " (zoomed in)" } else { "" },
            drag.edits,
            if drag.reduced_used { "used" } else { "not used" },
            interactive_mode(self.preferences.interactive_preview_fallback),
            if state.slow { "slow" } else { "fast" },
            if zoomed { "crop" } else { "fitted" },
            (reduced + sharp) as f64 / seconds.max(0.001),
            gate.median_latency_ms(Batch::Interactive).map(f32::round),
            if zoomed { "crop" } else { "fitted" },
            gate.median_latency_ms(sharp_batch).map(f32::round),
        ));
        state.drag = None;
    }

    /// What the reduced graph would be made from: the sharp crop's raw when
    /// zoomed in, otherwise the fitted proxy. `None` where there is nothing to
    /// reduce, or it is small enough already.
    fn reduction(&self) -> Option<Reduction> {
        let source = if self.preview.zoomed_in() {
            &self
                .preview
                .detail
                .as_ref()
                .filter(|detail| detail.revision == self.preview.revision)?
                .raw
        } else {
            self.develop.preview_raw.as_ref()?
        };
        Some(Reduction {
            edge: interactive_edge(
                source.width.max(source.height),
                self.caps().constrained_memory(),
            )?,
            source: Arc::clone(source),
        })
    }

    /// Whether there is a reduced graph of the current sharp preview, with room
    /// for its masks.
    fn interactive_graph_current(&self) -> bool {
        let Some(graph) = self.preview.interactive.graph.as_ref() else {
            return false;
        };
        self.reduction()
            .is_some_and(|reduction| Arc::ptr_eq(&graph.source, &reduction.source))
            && graph.mask_layers >= self.preview_mask_stack().masks.len().max(1)
    }

    /// Builds the reduced graph for the current sharp preview when it is
    /// wanted and the editor is quiet, and drops it when it is not wanted or
    /// out of date: once it is back, if a worker renders it.
    fn maintain_interactive_graph(&mut self, frame: &eframe::Frame, wanted: bool) {
        if self.preview.interactive.rendering() {
            return;
        }
        let reduction = self.reduction().filter(|_| wanted);
        let out_of_date =
            self.preview.interactive.graph.is_some() && !self.interactive_graph_current();
        let waiting_for_render = self.preview.dispatch_gate.compiling_edit()
            || (self.caps().is_mobile() && self.preview.processing_pending());
        let state = &mut self.preview.interactive;
        let Some(reduction) = reduction else {
            if state.graph.is_some() || state.warm.is_some() {
                state.reset();
            }
            return;
        };
        if out_of_date {
            state.reset();
        }
        if state
            .warm
            .as_ref()
            .is_some_and(|warm| !Arc::ptr_eq(&warm.source, &reduction.source))
        {
            state.warm = None;
        }
        // A drag can start while the proxy is being prepared. Constructing a
        // graph warms the current edit, so wait for the sharp render to have
        // compiled its programs before consuming the proxy.
        if state.graph.is_some() || waiting_for_render {
            return;
        }
        if let Some(warm) = state.warm.as_ref() {
            match warm.receiver.try_recv() {
                Ok(reduced) => {
                    state.warm = None;
                    self.build_interactive_graph(frame, reduction.source, reduced);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    state.warm = None;
                    state.failed_for = Some(reduction.source);
                    self.report_error(
                        ErrorKind::Preview,
                        tr("The reduced preview worker stopped unexpectedly.").to_owned(),
                    );
                }
            }
            return;
        }
        if state
            .failed_for
            .as_ref()
            .is_some_and(|failed| Arc::ptr_eq(failed, &reduction.source))
        {
            return;
        }
        if !self.interactive_quiet() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let context = self.egui_ctx.clone();
        let Reduction { source, edge } = reduction;
        let worker_source = Arc::clone(&source);
        let spawn = std::thread::Builder::new()
            .name("calibraw-interactive-preview".to_owned())
            .spawn(move || {
                let reduced = Arc::new(build_proxy(&worker_source, ProxySpec { max_edge: edge }));
                let _ = sender.send(reduced);
                context.request_repaint();
            });
        match spawn {
            Ok(_) => {
                self.preview.interactive.warm = Some(WarmUp { source, receiver });
            }
            Err(error) => {
                self.preview.interactive.failed_for = Some(source);
                self.report_error(
                    ErrorKind::Preview,
                    tr_fmt(
                        "Could not start the reduced preview: {error}",
                        &[("error", &error)],
                    ),
                );
            }
        }
    }

    /// Whether nothing is being edited or rendered, so preparing the reduced
    /// graph takes time from no one.
    fn interactive_quiet(&self) -> bool {
        !self.preview.processing_pending()
            && !super::interaction::pointer_engaged(&self.egui_ctx)
            && (!self.preview.zoomed_in() || self.preview_detail_is_current())
    }

    /// Builds the reduced graph of `source` from `reduced`, the worker's
    /// reduction of it, and keeps a graph that does not fit as a failure not
    /// to be tried again.
    fn build_interactive_graph(
        &mut self,
        frame: &eframe::Frame,
        source: Arc<LoadedRaw>,
        reduced: Arc<LoadedRaw>,
    ) {
        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };
        let built = if self.preview.zoomed_in() {
            self.preview
                .detail
                .as_ref()
                .filter(|detail| Arc::ptr_eq(&detail.raw, &source))
                .map(|sharp| {
                    self.build_interactive_crop(
                        &render_state.device,
                        &render_state.queue,
                        |pipeline| {
                            let shown = ShownTexture::new(
                                [pipeline.width, pipeline.height],
                                &render_state.device,
                                &mut render_state.renderer.write(),
                                &self.preview.retired_textures,
                            );
                            CropPipeline::new(self.present_pipeline(pipeline, render_state), shown)
                        },
                        sharp,
                        &reduced,
                    )
                    .map(|detail| ReducedGraph::Crop {
                        detail: Box::new(detail),
                        render: None,
                    })
                })
        } else {
            Some(self.build_whole_graph(render_state, &reduced))
        };
        // The sharp crop was replaced while the worker ran.
        let Some(built) = built else {
            return;
        };
        match built {
            Ok(reduced_graph) => {
                let gpu = reduced_graph.gpu();
                calibraw_core::diagnostics::record(format!(
                    "Interactive preview graph built{}: {}x{} ({:.1} MiB)",
                    if matches!(reduced_graph, ReducedGraph::Crop { .. }) {
                        " for the zoomed crop"
                    } else {
                        ""
                    },
                    reduced.width,
                    reduced.height,
                    gpu.map_or(0, RawGpuPipeline::resident_bytes) as f64 / (1024.0 * 1024.0)
                ));
                self.preview.interactive.graph = Some(InteractivePreview {
                    mask_layers: gpu.map_or(0, RawGpuPipeline::mask_layer_capacity),
                    reduced: reduced_graph,
                    source,
                    rendered: false,
                });
                self.preview.interactive.synced = false;
            }
            Err(error) => {
                self.preview.interactive.failed_for = Some(source);
                // Memory the sharp previews and an export tile leave is not
                // enough: expected on a small device, and nothing is lost.
                if error.to_string().contains("GPU pipelines already reserve") {
                    calibraw_core::diagnostics::record(format!(
                        "Interactive preview graph skipped: {error:#}"
                    ));
                } else {
                    self.report_error(
                        ErrorKind::Preview,
                        tr_fmt(
                            "Could not build the reduced preview: {error}",
                            &[("error", &format!("{error:#}"))],
                        ),
                    );
                }
            }
        }
    }

    /// The reduced graph of the whole photo, from the reduced fitted proxy.
    fn build_whole_graph(
        &self,
        render_state: &eframe::egui_wgpu::RenderState,
        reduced: &Arc<LoadedRaw>,
    ) -> anyhow::Result<ReducedGraph> {
        let template = self
            .preview
            .pipeline()
            .map(RawGpuPipeline::program_template)
            .or_else(|| self.preview.program_template.clone())
            .ok_or_else(|| anyhow::anyhow!(tr("the fitted preview is gone")))?;
        let masks = self.preview_mask_stack();
        let params = self.interactive_whole_params(reduced, &masks);
        let options = fitted_pipeline_options(masks.masks.len())
            .mask_atlas_edge(interactive_mask_edge())
            .short_renders()
            .programs(&template);
        let pipeline = RawGpuPipeline::new(
            &render_state.device,
            &render_state.queue,
            reduced,
            &params,
            options,
        )?;
        Ok(ReducedGraph::Whole {
            graph: self.present_pipeline(pipeline, render_state).into(),
            raw: Arc::clone(reduced),
        })
    }

    /// What the reduced graph of the whole photo, made from `raw`, renders the
    /// edit with.
    fn interactive_whole_params(&self, raw: &LoadedRaw, masks: &MaskStack) -> GpuParams {
        GpuParams::new(&self.develop.target_exposure, masks, raw)
            .with_vignette_geometry(self.develop.geometry)
            .with_look_lut(self.develop.target_look.as_ref())
            .with_local_white_balance(self.develop.target_local_white_balance.as_ref())
            .with_render_tier(RenderTier::Draft)
    }

    /// Takes the reduced graph back from a worker that has rendered it.
    fn poll_interactive_render(&mut self, frame: &eframe::Frame) {
        if !self.preview.interactive.rendering() {
            return;
        }
        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };
        let Some(mut graph) = self.preview.interactive.graph.take() else {
            return;
        };
        let polled = self.poll_reduced_render(render_state, &mut graph.reduced);
        let source = Arc::clone(&graph.source);
        match polled {
            Ok(completed) => {
                graph.rendered |= completed.is_some();
                self.preview.interactive.graph = Some(graph);
                if let Some(time) = completed {
                    self.preview
                        .dispatch_gate
                        .record_worker_render(Batch::Interactive, time);
                    // Now, as the dispatch may hand the graph to a worker again.
                    self.update_preview_histogram(frame);
                    self.egui_ctx.request_repaint();
                }
            }
            Err(error) => self.interactive_render_failed(source, &error),
        }
    }

    /// Drops the reduced graph of `source`, which is not tried again.
    fn interactive_render_failed(&mut self, source: Arc<LoadedRaw>, error: &anyhow::Error) {
        self.preview.interactive.failed_for = Some(source);
        self.preview.interactive.reset();
        self.report_error(
            ErrorKind::Preview,
            tr_fmt(
                "Could not render the reduced preview: {error}",
                &[("error", &format!("{error:#}"))],
            ),
        );
    }

    /// Renders the next pending stage of the reduced graph here, or has a
    /// worker render all of them (`pace_heavy_edit`, `holds_up_frames`).
    pub(in crate::app) fn advance_interactive_stage(&mut self, frame: &eframe::Frame) {
        let Some(stage) = self.preview.interactive.pending else {
            return;
        };
        if self.preview.interactive.rendering() {
            return;
        }
        let masks = self.preview_mask_stack();
        let Some(full_raw) = self.develop.loaded_raw.clone() else {
            self.preview.interactive.pending = None;
            return;
        };
        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };
        let Some(graph) = self.preview.interactive.graph.as_ref() else {
            self.preview.interactive.pending = None;
            return;
        };
        let (params, raw) = match &graph.reduced {
            ReducedGraph::Whole { raw, .. } => (self.interactive_whole_params(raw, &masks), raw),
            ReducedGraph::Crop { detail, .. } => {
                (self.interactive_crop_params(detail, &masks), &detail.raw)
            }
        };
        let delegated = pace_heavy_edit(&render_state.device, &params)
            || self
                .preview
                .dispatch_gate
                .holds_up_frames(Batch::Interactive);
        if !delegated && !self.edit_programs_ready(&params, raw) {
            return;
        }
        // While the masks are pending all of them go up first, as the graph
        // was built without; otherwise the Output stage takes the layers a
        // drag changed.
        let dirty = self.masks.reduced_dirty_layers;
        let layers = if self.preview.interactive.masks_pending {
            Some([true; MAX_LOCAL_MASKS])
        } else {
            ((delegated || stage == ProcessingStage::Output) && dirty.contains(&true))
                .then_some(dirty)
        };
        let uploads_masks = layers.is_some();
        let job = ReducedJob {
            params,
            first: stage,
            layers,
            masks,
            full_raw,
        };
        let Some(mut graph) = self.preview.interactive.graph.take() else {
            return;
        };
        let result = if delegated {
            self.start_reduced_render(render_state, graph.reduced, job)
        } else {
            self.render_interactive_stage(render_state, &graph.reduced, &job)
                .map(|()| graph.reduced)
        };
        graph.reduced = match result {
            Ok(reduced) => reduced,
            Err(error) => {
                self.interactive_render_failed(graph.source, &error);
                return;
            }
        };
        if uploads_masks {
            self.masks.reduced_dirty_layers.fill(false);
        }
        let state = &mut self.preview.interactive;
        state.masks_pending = false;
        state.pending = match stage {
            _ if delegated => None,
            ProcessingStage::Raw => Some(ProcessingStage::Tone),
            ProcessingStage::Tone => Some(ProcessingStage::Output),
            ProcessingStage::Output => None,
        };
        if state.pending.is_none() {
            // A worker's render counts as well: later edits are queued again.
            state.synced = true;
            if !delegated {
                graph
                    .reduced
                    .show_rendered(&render_state.device, &render_state.queue);
                graph.rendered = true;
            }
        }
        state.graph = Some(graph);
        self.egui_ctx.request_repaint();
    }

    /// Renders the stage `job` starts with in the reduced graph.
    fn render_interactive_stage(
        &self,
        render_state: &eframe::egui_wgpu::RenderState,
        reduced: &ReducedGraph,
        job: &ReducedJob,
    ) -> anyhow::Result<()> {
        let (graph, raw) = match reduced {
            ReducedGraph::Whole { graph, raw } => (graph, raw),
            ReducedGraph::Crop { detail, .. } => {
                return self.render_interactive_crop_stage(render_state, detail, job)
            }
        };
        let Some(gpu) = graph.presented().map(PreviewPipeline::gpu) else {
            return Ok(());
        };
        if let Some(mut layers) = job.layers {
            Self::upload_dirty_preview_masks(
                gpu,
                &render_state.queue,
                &job.masks,
                raw,
                &mut layers,
            )
            .map_err(anyhow::Error::msg)?;
        }
        gpu.dispatch_stage_with_remove(
            &render_state.queue,
            &render_state.device,
            &job.params,
            job.first,
            RemoveSceneContext::full_frame(
                &self.inpaint.edits,
                &job.full_raw,
                &self.develop.target_exposure,
            ),
        )
    }
}

/// What the reduced graph is made from, and how large it is.
struct Reduction {
    source: Arc<LoadedRaw>,
    /// The long edge of the reduction.
    edge: u32,
}
