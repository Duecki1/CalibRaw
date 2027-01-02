//! State of the develop preview: quality, detail and navigation renders, crop drags.

use super::*;
use crate::i18n::tr;

#[derive(Clone, Copy, Debug)]
pub(crate) struct AndroidOriginalHold {
    pub start: egui::Pos2,
    pub started_at: Instant,
    pub phase: AndroidOriginalHoldPhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AndroidOriginalHoldPhase {
    /// The finger is down and still; the original shows once the hold time passes.
    Waiting,
    ShowingOriginal,
    /// The original was shown and the finger then moved. The touch stays
    /// with the hold until it lifts, so the cancelled tool gesture cannot
    /// resume mid-press.
    Moved,
}

/// How densely the preview is rendered, as a share of the physical screen
/// pixels it covers (`pixel_scale`). A memory-constrained device tops out at
/// exactly one rendered pixel per screen pixel; a computer supersamples, so
/// scaling the preview down to the screen keeps it sharp. The serialized names
/// are stable; on constrained devices the density behind them moved in
/// settings version 6 (`PerformanceSettings::sanitized`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PreviewQuality {
    Low,
    Medium,
    High,
    Max,
}

impl Default for PreviewQuality {
    /// The top tier, except where memory is constrained: a phone or tablet
    /// starts one step down, which its GPU can update more smoothly.
    fn default() -> Self {
        if PlatformCaps::CURRENT.constrained_memory() {
            Self::High
        } else {
            Self::Max
        }
    }
}

/// The smallest preview edge, used until the canvas has a size and as the
/// floor for tiny canvases.
const MIN_PROXY_EDGE: u32 = 640;

/// Samples added to a proxy edge so rounding it down to a whole CFA period
/// (2 for Bayer, 6 for X-Trans) never leaves it shorter than asked.
const CFA_PHASE_GUARD: u32 = 6;

/// A CFA-aligned proxy may fall this many pixels short of the edge asked for
/// and still count as full size.
pub(crate) const PROXY_EDGE_TOLERANCE: u32 = 5;

/// `requested` rounded down to a whole number and padded with the CFA phase
/// guard, so the phase-aligned proxy is never shorter than asked.
fn cfa_guarded_edge(requested: f64) -> u32 {
    requested.min(f64::from(u32::MAX - CFA_PHASE_GUARD)) as u32 + CFA_PHASE_GUARD
}

/// The preview graph a size bound is for: it sets how much of the GPU budget
/// the graph may take on a memory-constrained device, and what the graph
/// reserves besides its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreviewGraph {
    /// The whole image, sized for `mask_count` masks.
    Fitted { mask_count: usize },
    /// The zoomed crop, with its own mask atlas.
    Detail {
        mask_count: usize,
        mask_atlas_edge: u32,
        /// What the fitted graph has reserved; see
        /// `PreviewResourceShape::fitted_resident_bytes`.
        fitted_resident_bytes: u64,
    },
}

impl PreviewGraph {
    fn role(self) -> MobilePreviewRole {
        match self {
            Self::Fitted { .. } => MobilePreviewRole::Fitted,
            Self::Detail { .. } => MobilePreviewRole::Detail,
        }
    }

    /// Whole mask-layer steps, so the bound changes only where the graph's
    /// capacity does.
    pub(in crate::app) fn shape(self) -> PreviewResourceShape {
        match self {
            Self::Fitted { mask_count } => PreviewResourceShape {
                mask_atlas_edge: None,
                mask_layers: preview_mask_layer_capacity(mask_count),
                fitted_resident_bytes: 0,
            },
            Self::Detail {
                mask_count,
                mask_atlas_edge,
                fitted_resident_bytes,
            } => PreviewResourceShape {
                mask_atlas_edge: Some(mask_atlas_edge),
                mask_layers: detail_mask_layers(mask_count),
                fitted_resident_bytes,
            },
        }
    }
}

/// The mask layers of the zoomed crop's graph: one for each mask it renders.
/// It gets no spare layers, unlike the fitted graph: they would take memory
/// from the crop's pixels, and a crop is rebuilt as the view moves anyway.
pub(crate) fn detail_mask_layers(mask_count: usize) -> usize {
    mask_count.clamp(1, MAX_LOCAL_MASKS)
}

/// How to build the displayed fitted graph: with mask layers for the masks it
/// renders and a few spare, instead of every layer the editor allows. A graph
/// with fewer layers than masks is rebuilt (`CalibRawApp::fitted_mask_capacity_stale`).
pub(crate) fn fitted_pipeline_options<'a>(mask_count: usize) -> PipelineOptions<'a> {
    PipelineOptions::new(ProcessingQuality::Preview)
        .mask_layers(preview_mask_layer_capacity(mask_count))
}

impl PreviewQuality {
    pub(crate) fn bounded_source_edge(
        width: u32,
        height: u32,
        requested: u32,
        cfa_kind: crate::pipeline::CfaKind,
        graph: PreviewGraph,
    ) -> u32 {
        if PlatformCaps::CURRENT.constrained_memory() {
            RawGpuPipeline::bounded_mobile_preview_edge(
                width,
                height,
                requested,
                cfa_kind,
                graph.role(),
                graph.shape(),
            )
        } else {
            requested.min(width.max(height))
        }
    }

    /// Rendered pixels per physical screen pixel along each axis.
    ///
    /// A computer renders up to 150% of the screen pixels and averages the
    /// extra ones down when the preview is scaled to the screen; a
    /// memory-constrained device stops at 100%, where the tiers only trade
    /// density for GPU time.
    pub(crate) const fn pixel_scale(self) -> f32 {
        if PlatformCaps::CURRENT.constrained_memory() {
            match self {
                Self::Low => 0.50,
                Self::Medium => 0.75,
                Self::High => 0.90,
                Self::Max => 1.00,
            }
        } else {
            match self {
                Self::Low => 0.75,
                Self::Medium => 1.00,
                Self::High => 1.25,
                Self::Max => 1.50,
            }
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Low => tr("Low"),
            Self::Medium => tr("Medium"),
            Self::High => tr("High"),
            Self::Max => tr("Max"),
        }
    }

    /// `fitted_pixels` is the image as laid out at fit, in physical pixels,
    /// not the part of it that happens to be unobscured.
    pub(crate) fn proxy_edge_for_fitted_source(
        self,
        fitted_pixels: [u32; 2],
        source_width: u32,
        source_height: u32,
        geometry: GeometryTransform,
        cfa_kind: crate::pipeline::CfaKind,
        mask_count: usize,
    ) -> u32 {
        let source_width = source_width.max(1);
        let source_height = source_height.max(1);
        let source_edge = source_width.max(source_height);
        let (display_width, display_height) =
            geometry.crop_pixel_dimensions(source_width, source_height);
        let fit_scale = (f64::from(fitted_pixels[0].max(1)) / f64::from(display_width.max(1)))
            .min(f64::from(fitted_pixels[1].max(1)) / f64::from(display_height.max(1)));
        let requested = cfa_guarded_edge(
            (f64::from(source_edge) * fit_scale * f64::from(self.pixel_scale())).ceil(),
        );
        Self::bounded_source_edge(
            source_width,
            source_height,
            MIN_PROXY_EDGE.max(requested),
            cfa_kind,
            PreviewGraph::Fitted { mask_count },
        )
    }

    /// The most samples along the long edge a zoomed crop gets: the viewport at
    /// this tier's density, with 35% extra for the border the crop keeps
    /// around the view so small pans need no new render.
    pub(crate) fn detail_edge_for_viewport(self, viewport_pixels: [u32; 2]) -> u32 {
        const BORDER_SCALE: f32 = 1.35;
        let viewport_edge = viewport_pixels[0].max(viewport_pixels[1]).max(1) as f64;
        let requested = (viewport_edge * f64::from(self.pixel_scale() * BORDER_SCALE)).ceil();
        MIN_PROXY_EDGE.max(cfa_guarded_edge(requested))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CropHandle {
    Move,
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CropDragState {
    pub handle: CropHandle,
    pub start: [f32; 2],
    pub crop: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct StraightenDragState {
    pub start: egui::Pos2,
    pub current: egui::Pos2,
}

/// A drag that turns the photo in Crop. Its `rotation` is the fine rotation in degrees as the
/// drag left it, before it is rounded for the photo, so slow moves add up.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CropTurn {
    /// Pressed outside the crop at `at`, in screen points, and not yet moved far enough to turn.
    Pressed { at: egui::Pos2 },
    /// The photo follows the pointer around its centre.
    Around {
        /// The pointer's direction from the centre last frame, in radians; `None` while it was
        /// too close to the centre to have one.
        pointer: Option<f32>,
        rotation: f32,
    },
    /// The angle wheel is dragged.
    Wheel { rotation: f32 },
}

impl CropTurn {
    /// Whether the drag has begun to turn the photo.
    pub(crate) fn is_turning(self) -> bool {
        !matches!(self, Self::Pressed { .. })
    }
}

/// What the angle wheel over the photo in Crop did this frame.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CropWheelAction {
    /// A drag took hold of it.
    Grab,
    /// The drag turned it by this many degrees.
    Turn(f32),
    /// Another way of setting it asks for this fine rotation, in degrees.
    Set(f32),
}

/// A perspective guide being drawn or reshaped, in screen points.
#[derive(Clone, Copy, Debug)]
pub(crate) enum GuideDrag {
    /// A new guide from `start` to the pointer at `current`.
    Draw {
        start: egui::Pos2,
        current: egui::Pos2,
    },
    /// End `end` (0 for the start, 1 for the end) of guide `guide`, moved to `current`.
    MoveEnd {
        guide: usize,
        end: usize,
        current: egui::Pos2,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PreviewUvRect {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl PreviewUvRect {
    /// The whole image.
    pub(crate) const FULL: Self = Self {
        min: [0.0, 0.0],
        max: [1.0, 1.0],
    };

    /// Whether this part of the image includes all of `other`.
    pub(crate) fn covers(self, other: Self) -> bool {
        (0..2).all(|axis| {
            self.min[axis] <= other.min[axis] + 1e-6 && self.max[axis] >= other.max[axis] - 1e-6
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OverlayRasterKey {
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub texture_width: u32,
    pub texture_height: u32,
}

impl OverlayRasterKey {
    /// Whether this region of the source includes all of `other`'s.
    pub(crate) fn covers(self, other: Self) -> bool {
        self.source_x <= other.source_x
            && self.source_y <= other.source_y
            && self.source_x + self.source_width >= other.source_x + other.source_width
            && self.source_y + self.source_height >= other.source_y + other.source_height
    }
}

/// A crop of the photo rendered at the density it is shown, with where it
/// sits. `P` holds its graph: a [`CropPipeline`], or nothing while a worker's
/// job describes the crop.
pub(crate) struct PreviewDetail<P> {
    pub pipeline: P,
    pub uv_rect: PreviewUvRect,
    pub texture_uv_rect: PreviewUvRect,
    pub revision: u64,
    pub(super) raw: Arc<LoadedRaw>,
    pub(super) source_origin: [u32; 2],
    pub(super) source_size: [u32; 2],
    pub(super) mask_source_region: [u32; 4],
    pub(super) mask_texture_extent: [u32; 2],
    pub(super) virtual_origin: [i32; 2],
    pub(super) virtual_full_size: [u32; 2],
    pub(super) full_source_size: [u32; 2],
    pub(super) processing_halo: u32,
}

/// A crop's graph and the picture the canvas paints of it. A worker renders
/// each new crop (`detail_render`), holding the graph meanwhile, so the canvas
/// paints a copy of the last completed render instead of the
/// graph's output, which the worker may be half way through writing.
pub(crate) struct CropPipeline {
    /// `None` while a worker renders the next crop with it, or once it was
    /// released for that crop's new graph (`free_graph_now`).
    gpu: Option<PreviewPipeline>,
    shown: ShownTexture,
}

impl CropPipeline {
    /// `gpu`, whose output has completed, with `shown` holding it.
    pub(crate) fn new(gpu: PreviewPipeline, shown: ShownTexture) -> Self {
        Self {
            gpu: Some(gpu),
            shown,
        }
    }

    /// The graph, unless a worker is rendering with it.
    pub(crate) fn gpu(&self) -> Option<&RawGpuPipeline> {
        self.gpu.as_ref().map(PreviewPipeline::gpu)
    }

    /// The graph with its output's registration, unless a worker has it.
    pub(crate) fn presented(&self) -> Option<&PreviewPipeline> {
        self.gpu.as_ref()
    }

    /// The graph's size in pixels, which the shown copy has too.
    pub(crate) fn size(&self) -> [u32; 2] {
        self.shown.size()
    }

    /// What the canvas paints: the last completed render.
    pub(crate) fn texture(&self) -> egui::TextureId {
        self.shown.texture()
    }

    /// Paints the graph's output from now on. Call once a render queued on
    /// this thread has written it: the copy runs after that work.
    pub(crate) fn show_completed(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if let Some(gpu) = self.gpu() {
            self.shown.show(gpu, device, queue);
        }
    }

    /// Hands the graph to a worker; the last completed render stays shown.
    pub(crate) fn lend(&mut self) -> Option<RawGpuPipeline> {
        self.gpu.take().map(PreviewPipeline::into_gpu)
    }

    /// Takes the graph back from the worker it was lent to.
    pub(crate) fn take_back(&mut self, gpu: PreviewPipeline) {
        self.gpu = Some(gpu);
    }

    /// Releases the graph now and keeps painting its last completed render,
    /// until the crop that needed its memory replaces this one.
    pub(crate) fn free_graph_now(&mut self, renderer: &mut eframe::egui_wgpu::Renderer) {
        if let Some(gpu) = self.gpu.take() {
            gpu.free_now(renderer);
        }
    }

    /// The shown copy, to keep for a graph of the same size.
    pub(crate) fn into_shown(self) -> ShownTexture {
        self.shown
    }
}

pub(crate) struct LoadedPreview {
    pub(super) source_path: Option<PathBuf>,
    pub(super) label: String,
    pub(super) original_raw: Arc<LoadedRaw>,
    pub(super) full_raw: Arc<LoadedRaw>,
    pub(super) preview_raw: Arc<LoadedRaw>,
    pub(super) pipeline: RawGpuPipeline,
    pub(super) review: crate::sidecar::PhotoReview,
    /// The edit as stored; the preview renders it with its card switches
    /// applied.
    pub(super) exposure: ExposureParams,
    pub(super) masks: MaskStack,
    pub(super) remove: RemoveEditState,
    pub(super) ai_masks_need_update: bool,
    pub(super) mask_source: Option<MaskRgbImage>,
    /// The people analysis kept beside the photo, when it is still of its content.
    pub(super) people_analysis: Option<PeopleAnalysis>,
    pub(super) lens_correction: LensCorrectionState,
    /// Automatic lens correction was due, but no profile matched the RAW.
    pub(super) lens_profile_missing: bool,
    /// `full_raw` has its hot pixels repaired (`DevelopState::hot_pixels_removed`).
    pub(super) hot_pixels_removed: bool,
    pub(super) sidecar_target: crate::sidecar::SidecarTarget,
    pub(super) document_generation: u64,
    /// Why the photo's sidecar could not be read, which left it at its
    /// defaults.
    pub(super) sidecar_unreadable: Option<String>,
    pub(super) sidecar_warning: Option<String>,
    pub(super) sidecar_needs_rewrite: bool,
    pub(super) editing_time_ms: u64,
    pub(super) selected_camera_profile: CameraProfileChoice,
    /// The edit's LUT, and its table when the LUT library holds it.
    pub(super) look_lut: Option<crate::luts::LookLut>,
    pub(super) look_lut_table: Option<Arc<crate::luts::CubeLut>>,
    pub(super) local_white_balance: Option<Arc<crate::pipeline::LocalWhiteBalanceMap>>,
    /// The Camera match the photo opened with: its saved one, or one fitted
    /// as it opened (`camera_match.rs`).
    pub(super) camera_match: crate::pipeline::camera_look::CameraMatch,
    pub(super) custom_match: crate::app::camera_match::CustomMatch,
    /// The embedded preview, kept when the file is not readable later.
    pub(super) camera_preview: Option<Arc<crate::pipeline::RawThumbnail>>,
    pub(super) geometry: GeometryTransform,
    pub(super) starts_unedited: bool,
    /// The photo's start; `None` for a reload, which keeps the open photo's.
    pub(super) start: Option<DocumentStart>,
    /// The edits its sidecar held; `None` for a reload, whose edits still
    /// grow from what the open photo's saves wrote.
    pub(super) known_edits: Option<crate::sidecar::KnownEdits>,
    /// The snapshots its sidecar held; `None` for a reload, which keeps the
    /// open photo's.
    pub(super) snapshots: Option<crate::sidecar::Snapshots>,
    pub(super) history: Option<Box<super::edit_history::RestoredHistory>>,
}

pub(crate) struct PreparedPreviewRebuild {
    pub(super) source_raw: Arc<LoadedRaw>,
    pub(super) preview_raw: Arc<LoadedRaw>,
    pub(super) quality: PreviewQuality,
    pub(super) requested_edge: u32,
    pub(super) ai_enabled: bool,
    /// The graph of `preview_raw`, not rendered yet, where the previews were
    /// released: the worker has no other graph to fit it beside.
    pub(super) graph: Option<Box<RawGpuPipeline>>,
}

pub(crate) enum PreviewRebuild {
    Preparing(mpsc::Receiver<Result<PreparedPreviewRebuild, String>>),
    /// The proxy is ready. Rendering its graph must wait for the programs and
    /// the highlight model of the latest edit.
    Prepared(PreparedPreviewRebuild),
}

pub(crate) struct PreparedPreviewDetail {
    pub(super) source_raw: Arc<LoadedRaw>,
    pub(super) revision: u64,
    pub(super) quality: PreviewQuality,
    pub(super) visible: PreviewUvRect,
    pub(super) texture_uv_rect: PreviewUvRect,
    pub(super) source_origin: [u32; 2],
    pub(super) source_size: [u32; 2],
    pub(super) raw: Arc<LoadedRaw>,
    pub(super) processing_halo: u32,
}

pub(crate) enum PreviewDetailRebuildEvent {
    Finished(Result<PreparedPreviewDetail, String>),
    /// The worker stopped early because its crop was no longer wanted.
    Cancelled,
    /// A render worker built the crop's graph and rendered its RAW stage
    /// (`detail_render`); the UI thread adds the full frame's statistics.
    RawRendered(Result<Box<super::processing_export::DetailRender>, String>),
    /// A render worker finished the crop and the GPU has run it.
    Rendered(Result<Box<super::processing_export::DetailRender>, String>),
}

/// What a zoomed crop is requested for: the source revision, the part of the
/// photo in view and the preview quality. A crop that failed is not requested
/// again for the same view (`PreviewState::detail_failed`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DetailRequestView {
    revision: u64,
    visible: PreviewUvRect,
    quality: PreviewQuality,
}

/// A zoomed crop being prepared, then rendered, on a worker.
pub(crate) struct DetailRebuild {
    pub(crate) receiver: mpsc::Receiver<PreviewDetailRebuildEvent>,
    cancel: Arc<AtomicBool>,
    /// The view the crop was requested for.
    view: DetailRequestView,
    /// Set when the crop is forgotten unfinished (`drop_detail_rebuild`):
    /// nothing receives its render any more, so its render worker skips the
    /// steps it has not started (`detail_render`).
    dropped: Arc<AtomicBool>,
    work: DetailWork,
}

/// What a worker does for a crop.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailWork {
    /// It cuts the crop out of the photo.
    Preparing,
    /// It renders the crop (`continued`), with the edit as it was when the
    /// render started, so what changes meanwhile waits for the crop it
    /// installs rather than going into the crop shown until then.
    Rendering,
    /// The same, for the crop that is shown and now has another edit.
    RenderingEdit,
}

impl DetailRebuild {
    pub(crate) fn new(
        receiver: mpsc::Receiver<PreviewDetailRebuildEvent>,
        cancel: Arc<AtomicBool>,
        view: DetailRequestView,
    ) -> Self {
        Self {
            receiver,
            cancel,
            view,
            dropped: Arc::new(AtomicBool::new(false)),
            work: DetailWork::Preparing,
        }
    }

    /// The crop shown for `view`, whose changed edit a worker is about to
    /// render (`continued`).
    pub(crate) fn of_edit(view: DetailRequestView) -> Self {
        let (_, receiver) = mpsc::channel();
        Self {
            work: DetailWork::RenderingEdit,
            ..Self::new(receiver, Arc::default(), view)
        }
    }

    /// Asks the worker to stop. It reports `Cancelled` once it has, which is
    /// soon: it looks at the request for every row it resamples.
    fn cancel(&self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// The same crop, now rendered by a worker followed through `receiver`:
    /// the next step of its rendering.
    pub(crate) fn continued(self, receiver: mpsc::Receiver<PreviewDetailRebuildEvent>) -> Self {
        Self {
            receiver,
            work: match self.work {
                DetailWork::Preparing => DetailWork::Rendering,
                rendering => rendering,
            },
            ..self
        }
    }

    /// Whether a render worker has the crop, which the edit's changes then
    /// wait for.
    pub(crate) fn rendering(&self) -> bool {
        self.work != DetailWork::Preparing
    }

    /// Whether a render worker has the shown crop to render its edit.
    pub(crate) fn rendering_edit(&self) -> bool {
        self.work == DetailWork::RenderingEdit
    }

    /// The flag a render worker reads to learn that its crop was dropped.
    pub(crate) fn dropped_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.dropped)
    }

    /// The view the crop was requested for.
    pub(crate) const fn view(&self) -> DetailRequestView {
        self.view
    }
}

pub(crate) struct PreviewState {
    pub(crate) clipping: preview_clipping::ClippingState,
    pub(crate) focus_overlay: focus_overlay::FocusOverlayState,
    pub(crate) histogram: preview_histogram::HistogramState,
    pub(crate) gpu_pipeline: Option<FittedPipeline>,
    pub(crate) program_template: Option<RawGpuProgramTemplate>,
    pub(crate) retired_textures: TextureRetirement,
    pub(crate) quality: PreviewQuality,
    pub(crate) zoom: f32,
    pub(crate) center: [f32; 2],
    pub(crate) visible_uv: PreviewUvRect,
    /// The part of the image in view, in physical pixels. Bounds the zoomed
    /// crop and sets its density.
    pub(crate) viewport_pixels: [u32; 2],
    /// The image as laid out at fit, in physical pixels, including the parts
    /// an overlay panel covers (a portrait phone's tool sheet). Sets the
    /// fitted preview's density: the visible part can be shorter than the
    /// displayed image, which would make the proxy too coarse.
    pub(crate) fitted_viewport_pixels: [u32; 2],
    pub(crate) source_axes_swapped: bool,
    pub(crate) motion_at: Option<Instant>,
    pub(crate) touch_navigation_active: bool,
    /// Space was held over the preview, so the primary button pans instead
    /// of driving the canvas tool. Ends when that button is released.
    pub(crate) space_pan_active: bool,
    /// Brush settings changed from the keyboard or by a drag on the photo.
    pub(crate) brush_adjust: super::BrushAdjustState,
    /// The `zoom` at which one displayed photo pixel covers one physical
    /// screen pixel (100%, 1:1). `zoom` itself is relative to the fitted view.
    /// `None` until the preview has been laid out.
    pub(crate) native_zoom: Option<f32>,
    /// A view kept from the previous document, shown by the first layout of
    /// the new one, once its 100% zoom is known. See `reset_view_keeping`.
    pub(crate) pending_view: Option<KeptView>,
    pub(crate) revision: u64,
    pub(crate) detail: Option<PreviewDetail<CropPipeline>>,
    pub(crate) navigation: Option<PreviewNavigation>,
    pub(crate) detail_pending_stage: Option<ProcessingStage>,
    pub(crate) navigation_pending_stage: Option<ProcessingStage>,
    /// Whether an edit the full-frame previews still owe moves the tone
    /// statistics a zoomed crop takes from them. Says nothing unless one of
    /// them has the Raw or Tone stage pending (`owes_tone`).
    pub(crate) tone_statistics_moved: bool,
    pub(crate) detail_urgent: bool,
    /// Why the zoomed crop is not being prepared, as last reported to the
    /// diagnostics, so each reason is reported once.
    pub(crate) detail_block: Option<&'static str>,
    /// The view a zoomed crop last failed for. Another attempt would allocate
    /// the same graph again, so none is made until the view, the source, the
    /// quality or the edit changes, or the user zooms out.
    pub(crate) detail_failed: Option<DetailRequestView>,
    pub(crate) quality_dirty: bool,
    /// The idle-time render from the native RAW; see `full_resolution`.
    pub(crate) full_resolution: FullResolutionState,
    /// The reduced preview shown while a control is dragged; see `interactive`.
    pub(crate) interactive: InteractiveState,
    /// The Preview quality setting changed: the next check rebuilds a proxy
    /// that is clearly larger than the new density asks for, instead of
    /// keeping it as sufficient.
    pub(crate) shrink_oversized: bool,
    pub(crate) fitted_rebuild: Option<PreviewRebuild>,
    pub(crate) detail_rebuild: Option<DetailRebuild>,
    pub(crate) original_exposure: ExposureParams,
    /// The original shows: Compare is on or a touch hold shows it
    /// (`refresh_original_preview`).
    pub(crate) original_requested: bool,
    /// Compare shows the original in Full view (`CompareState`); a hold
    /// that ends meanwhile leaves the original showing.
    pub(crate) original_toggled: bool,
    pub(crate) original_rendered_state: Option<(bool, u64)>,
    pub(crate) original_hold: Option<AndroidOriginalHold>,
    /// The original Compare's Split view and Side by side paint beside the
    /// edit.
    pub(crate) compare_original: OriginalPictures,
    /// Fades the preview between the edit and the original.
    pub(crate) original_fade: OriginalFade,
    pub(crate) pending_stage: Option<ProcessingStage>,
    /// A sharp preview (fitted or zoomed crop) was rendered in the Draft tier
    /// while a control was dragged; its output stage is rendered again in
    /// Final once the drag ends
    /// (`refine_draft_render`).
    pub(crate) draft_rendered: bool,
    pub(crate) dispatch_gate: PreviewDispatchGate,
    /// Fits the highlight model the previews wait for; see
    /// `highlight_model_fit`.
    pub(crate) highlight_fit: HighlightModelFit,
    /// Where memory is constrained, the last source prepared without a lens
    /// correction and the last one with one ([`Self::keep_prepared_source`]).
    pub(crate) lens_original_cache: Option<PreparedSource>,
    pub(crate) lens_corrected_cache: Option<PreparedSource>,
}

/// A source prepared from the decode for `corrections`, with its preview
/// proxy at `quality`.
pub(crate) struct PreparedSource {
    pub(crate) corrections: SourceCorrections,
    pub(crate) quality: PreviewQuality,
    pub(crate) full_raw: Arc<LoadedRaw>,
    pub(crate) preview_raw: Arc<LoadedRaw>,
}

/// A zoomed-in view carried from one document to the next, so a photo switched
/// to from the filmstrip or reopened with another camera profile shows the
/// same magnification and position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct KeptView {
    /// Photo pixels per physical screen pixel (`zoom / native_zoom`), the
    /// scale the zoom readout shows: 1.0 is 100%. Unlike the fit-relative
    /// `zoom`, it means the same for photos of another size or crop.
    magnification: f32,
    /// The view centre, as `PreviewState::center`.
    center: [f32; 2],
}

impl KeptView {
    /// The fit-relative zoom and centre for a document whose 100% view is
    /// at `native_zoom`. The viewport clamps both, as for any navigation.
    pub(crate) fn navigation(self, native_zoom: f32) -> (f32, [f32; 2]) {
        (self.magnification * native_zoom, self.center)
    }
}

impl PreviewState {
    /// The view a zoomed crop requested now would be for.
    pub(crate) fn detail_request_view(&self) -> DetailRequestView {
        DetailRequestView {
            revision: self.revision,
            visible: self.visible_uv,
            quality: self.quality,
        }
    }

    /// Stops the crop being prepared, if one is, because the view moved on. The
    /// worker is kept until it ends, so that the next crop is not prepared
    /// beside it.
    pub(crate) fn cancel_detail_rebuild(&self) {
        if let Some(rebuild) = &self.detail_rebuild {
            rebuild.cancel();
        }
    }

    /// Stops the crop being prepared and forgets it: its photo or its graphs
    /// are gone.
    pub(crate) fn drop_detail_rebuild(&mut self) {
        self.cancel_detail_rebuild();
        if let Some(rebuild) = self.detail_rebuild.take() {
            rebuild
                .dropped
                .store(true, std::sync::atomic::Ordering::Release);
        }
        self.detail_block = None;
        // A crop without its graph (lent to the worker, or released for the
        // worker's new one) gets no graph back any more.
        if self
            .detail
            .as_ref()
            .is_some_and(|detail| detail.pipeline.gpu().is_none())
        {
            self.detail = None;
        }
    }

    /// Keeps the source just installed where memory is constrained: the last
    /// one with a lens correction and the last one without, so switching the
    /// correction back does not prepare and bin the photo again. One without
    /// a lens correction is not kept while it repairs hot pixels, as it would
    /// hold a second full mosaic beside the decode.
    pub(crate) fn keep_prepared_source(&mut self, source: PreparedSource) {
        if source.corrections.lens.is_some() {
            self.lens_corrected_cache = Some(source);
        } else {
            self.lens_original_cache = (!source.corrections.hot_pixels).then_some(source);
        }
    }

    /// The kept source and preview proxy for `corrections` at `quality`.
    pub(crate) fn prepared_source(
        &self,
        corrections: &SourceCorrections,
        quality: PreviewQuality,
    ) -> Option<(Arc<LoadedRaw>, Arc<LoadedRaw>)> {
        let kept = if corrections.lens.is_some() {
            &self.lens_corrected_cache
        } else {
            &self.lens_original_cache
        };
        kept.as_ref()
            .filter(|kept| kept.corrections == *corrections && kept.quality == quality)
            .map(|kept| (Arc::clone(&kept.full_raw), Arc::clone(&kept.preview_raw)))
    }

    /// Fits the whole image in the view again and stops view motion. Bumping
    /// the revision rejects detail renders made for the previous view.
    pub(crate) fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.center = [0.5, 0.5];
        self.visible_uv = PreviewUvRect::FULL;
        self.motion_at = None;
        self.touch_navigation_active = false;
        self.pending_view = None;
        self.detail_block = None;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Like `reset_view`, but the next layout shows `kept` instead of the
    /// fitted view when it is set.
    pub(crate) fn reset_view_keeping(&mut self, kept: Option<KeptView>) {
        self.reset_view();
        self.pending_view = kept;
    }

    /// The current view to carry to the next document, or `None` while the
    /// photo is fitted, so the next one is fitted too.
    pub(crate) fn kept_view(&self) -> Option<KeptView> {
        if self.pending_view.is_some() {
            // Not laid out yet: pass on the view the last switch kept.
            return self.pending_view;
        }
        if crate::ui::preview::zoom_is_fit(self.zoom) {
            return None;
        }
        let native_zoom = self
            .native_zoom
            .filter(|native| native.is_finite() && *native > 0.0)?;
        Some(KeptView {
            magnification: self.zoom / native_zoom,
            center: self.center,
        })
    }
}
