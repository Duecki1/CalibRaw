//! Foreground operations, AI runtime state and remove/retouch jobs.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForegroundOperationKind {
    /// A local-AI job; Remove runs in its own worker and never appears here.
    Ai(calibraw_ai::AiFeature),
    LensCorrection,
    /// Automatic straightening or perspective correction.
    AutoGeometry(AutoGeometry),
    /// A Camera match fit started by hand.
    CameraMatch,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ForegroundProgressValue {
    Indeterminate,
    Units {
        completed: u64,
        total: u64,
        unit: Option<String>,
    },
    /// A completed share of a whole task in `0..=1`, for tasks whose units
    /// mix as they run (images, tile renders) so no count can be shown.
    Fraction {
        fraction: f32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ForegroundProgress {
    pub(crate) value: ForegroundProgressValue,
    pub(crate) phase: String,
    pub(crate) detail: Option<String>,
    /// True while transferring data over the network (e.g. downloading a model).
    pub(crate) data_sync: bool,
}

impl ForegroundProgress {
    pub(crate) fn indeterminate(phase: impl Into<String>) -> Self {
        Self {
            value: ForegroundProgressValue::Indeterminate,
            phase: phase.into(),
            detail: None,
            data_sync: false,
        }
    }

    pub(crate) fn units(
        completed: u64,
        total: u64,
        unit: impl Into<Option<String>>,
        phase: impl Into<String>,
    ) -> Self {
        Self {
            value: ForegroundProgressValue::Units {
                completed,
                total,
                unit: unit.into(),
            },
            phase: phase.into(),
            detail: None,
            data_sync: false,
        }
    }

    pub(crate) fn fraction(fraction: f32, phase: impl Into<String>) -> Self {
        Self {
            value: ForegroundProgressValue::Fraction { fraction },
            phase: phase.into(),
            detail: None,
            data_sync: false,
        }
    }

    pub(crate) fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub(crate) fn for_data_sync(mut self) -> Self {
        self.data_sync = true;
        self
    }
}

pub(super) enum ForegroundOperationReceiver {
    AiMask(mpsc::Receiver<AiMaskEvent>),
    Object(mpsc::Receiver<ObjectMaskEvent>),
    People(mpsc::Receiver<PeopleMaskEvent>),
    AiDenoise(mpsc::Receiver<calibraw_ai::models::denoise::AiDenoiseEvent>),
    AutoWhiteBalance(
        mpsc::Receiver<
            calibraw_ai::AiJobEvent<
                calibraw_ai::models::auto_wb::AutoWbResult,
                calibraw_ai::models::auto_wb::AutoWbProgress,
            >,
        >,
    ),
    LensCorrection(mpsc::Receiver<LensCorrectionEvent>),
    AutoGeometry(mpsc::Receiver<AutoGeometryResult>),
    CameraMatch(mpsc::Receiver<super::camera_match::OpenPhotoFit>),
}

/// Why the lens-correction task prepares the source again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SourceTask {
    /// The lens correction changed, and perhaps the hot pixel removal too.
    Lens,
    /// Only the hot pixel removal changed, to `removed`.
    HotPixels { removed: bool },
}

pub(super) enum ForegroundOperationContext {
    AiMask,
    Object {
        target: ObjectJobTarget,
        inference_started: bool,
        /// Whether an AI update makes the mask again, which keeps its prompt also when
        /// the job ends without one.
        for_update: bool,
    },
    /// The people components the job makes masks for, in the order of its
    /// targets.
    People {
        targets: Vec<AiMaskTarget>,
        /// The error its masks came with, reported once the job ends.
        error: Option<String>,
        /// Why the analysis could not be kept beside the photo.
        not_kept: Option<String>,
    },
    AiDenoise,
    AutoWhiteBalance,
    LensCorrection(SourceTask),
    /// The geometry the estimate was made for; flips, skews and perspective change its
    /// meaning.
    AutoGeometry {
        geometry: GeometryTransform,
    },
    /// Why the fit runs, which decides what is reported.
    CameraMatch(super::camera_match::CameraMatchRequest),
}

pub(crate) struct ForegroundOperation {
    pub(super) kind: ForegroundOperationKind,
    pub(super) document_id: u64,
    pub(super) cancellation: Arc<std::sync::atomic::AtomicBool>,
    pub(super) progress: ForegroundProgress,
    pub(super) cancelling: bool,
    pub(super) receiver: ForegroundOperationReceiver,
    pub(super) context: ForegroundOperationContext,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OnnxRuntimeMode {
    #[default]
    Automatic,
    Manual,
}

/// Why a local-AI job is about to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiJobOrigin {
    /// The user asked for the result just now.
    Requested,
    /// Re-creates a result an edit already uses but that is not saved, e.g.
    /// AI denoise on a reopened image. The model has to run again, so the user
    /// confirms first.
    Restore,
}

/// A local-AI job waiting for the user to confirm it, either to accept a model
/// or runtime download or to re-run a model for a restored edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AiConsent {
    pub(crate) feature: calibraw_ai::AiFeature,
    /// The model and whether the ONNX Runtime had to be downloaded when the
    /// question was asked; the dialog shows these rather than checking the
    /// files again every frame.
    pub(crate) model: calibraw_ai::ModelPresence,
    pub(crate) runtime_download_needed: bool,
    pub(crate) origin: AiJobOrigin,
    pub(crate) requester: AiConsentRequester,
}

/// Who waits for the consent dialog's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiConsentRequester {
    /// The editor's staged job, which starts when the dialog is accepted and
    /// is dropped when it is declined.
    Editor,
    /// A Library HDR merge or focus stack, which runs AI denoise on its
    /// sources itself.
    Merge,
}

/// How [`CalibRawApp::request_ai_consent`] answers a requester at once.
///
/// [`CalibRawApp::request_ai_consent`]: crate::app::CalibRawApp::request_ai_consent
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiConsentCheck {
    /// Nothing to download: run the model now, without downloading.
    Ready,
    /// The consent dialog asks; the answer follows.
    Asking,
    /// The ONNX Runtime cannot be used, which was reported.
    Unavailable,
}

/// The consent dialog's answer to a requester other than the editor
/// ([`AiConsentRequester`]), which then runs the model itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiConsentAnswer {
    Declined,
    /// The user accepted; the job may download what the dialog showed, or
    /// uses the models' previous files.
    Accepted {
        downloads: calibraw_ai::AiDownloads,
    },
}

pub(crate) struct AiState {
    pub(crate) subject_mask_quality: calibraw_ai::models::subject::SubjectMaskQuality,
    pub(crate) people_mask_quality: calibraw_ai::models::people::PeopleMaskQuality,
    pub(crate) sky_mask_quality: calibraw_ai::models::sky::SkyMaskQuality,
    /// Object selections made from now on: masks, subject refinement areas
    /// and Remove's parts.
    pub(crate) object_mask_quality: calibraw_ai::models::object::ObjectMaskQuality,
    pub(crate) ai_denoise_quality: calibraw_ai::models::denoise::AiDenoiseQuality,
    pub(crate) ai_remove_quality: calibraw_ai::models::remove::RemoveQuality,
    /// The model run in this session for the document of that generation;
    /// `None` after a restore, whose result file records its model
    /// (`CalibRawApp::ai_denoise_result_quality`).
    pub(super) denoise_run: Option<(u64, calibraw_ai::models::denoise::AiDenoiseQuality)>,
    pub(crate) scene_depth_quality: calibraw_ai::models::depth::SceneDepthQuality,
    pub(crate) gpu_acceleration: bool,
    /// Whether Settings offers GPU AI where it is experimental
    /// (`GpuAi::Experimental`). True until `CalibRawApp::new` knows the GPU.
    pub(crate) gpu_offered: bool,
    /// Content results (AI masks, scene depth, range sources) were made from an
    /// image that has since changed. Persisted as `ai_masks_need_update`.
    pub(crate) update_needed: bool,
    pub(crate) update: Option<AiUpdate>,
    /// Results that edits of the open photo came to depend on, requested once
    /// no other job runs (`CalibRawApp::request_new_content_dependencies`).
    pub(super) wanted: VecDeque<calibraw_ai::models::masks::AiMaskModel>,
    /// Decided as each content job starts, see `ai_holds_preview_memory`.
    pub(super) needs_preview_memory: bool,
    pub(crate) runtime_mode: OnnxRuntimeMode,
    /// The library Manual mode loads and the SHA-256 the user approved.
    pub(crate) manual_runtime: Option<(PathBuf, calibraw_ai::Sha256)>,
    pub(crate) library_mask_refresh: Option<LibraryAiMaskRefreshState>,
    pub(crate) consent: Option<AiConsent>,
    /// The answer to a requester other than the editor, until it takes it
    /// (`CalibRawApp::take_ai_consent_answer`).
    pub(crate) consent_answer: Option<(AiConsentRequester, AiConsentAnswer)>,
    /// Features whose updated models the user did not want to download yet:
    /// until the app closes, their jobs use the previous files without asking.
    /// migration: remove in v1.9.0, with `registry::previous` in calibraw-ai.
    pub(crate) previous_models: calibraw_ai::AiFeatureSet,
    pub(crate) object_pending_target: Option<ObjectTarget>,
    /// Objects painted while the selection of another one ran, which come after it.
    pub(crate) objects_waiting: Vec<ObjectTarget>,
    pub(crate) object_cache: Option<(ObjectTarget, ObjectInferenceCache)>,
    pub(crate) people: PeopleState,
    pub(crate) denoise_resume_pending: bool,
}

/// [`crate::pipeline::is_ai_edited`] for the open edit, kept until what it
/// reads changes: the Remove and Export panels ask every frame they show.
#[derive(Default)]
pub(crate) struct AiEditMarkCache {
    inputs: Option<AiEditMarkInputs>,
    marked: bool,
}

/// What `is_ai_edited` reads, by identity. A patch's pixels never change once
/// it is made, so its alpha allocation and bounds name it; a stroke's opacity
/// can change in place and is compared by value.
#[derive(PartialEq)]
struct AiEditMarkInputs {
    raw: usize,
    lens_geometry: Option<usize>,
    geometry: GeometryTransform,
    fills: Vec<(usize, NativeRect, u32)>,
}

impl AiEditMarkCache {
    pub(crate) fn marked(
        &mut self,
        edits: &RemoveEditState,
        raw: &Arc<LoadedRaw>,
        geometry: GeometryTransform,
    ) -> bool {
        let inputs = AiEditMarkInputs {
            raw: Arc::as_ptr(raw) as usize,
            lens_geometry: raw
                .lens_geometry
                .as_ref()
                .map(|lens| Arc::as_ptr(lens) as usize),
            geometry,
            fills: edits
                .strokes
                .iter()
                .filter(|stroke| stroke.retouch.is_none())
                .flat_map(|stroke| {
                    let opacity = stroke.opacity.to_bits();
                    stroke
                        .patches
                        .iter()
                        .map(move |patch| (patch.alpha.as_ptr() as usize, patch.bounds, opacity))
                })
                .collect(),
        };
        if self.inputs.as_ref() != Some(&inputs) {
            self.marked = crate::pipeline::is_ai_edited(edits, raw, geometry);
            self.inputs = Some(inputs);
        }
        self.marked
    }
}

/// The running Remove or retouch job.
pub(crate) enum InpaintJob {
    Remove(mpsc::Receiver<RemoveEvent>),
    Retouch(mpsc::Receiver<RetouchEvent>),
}

/// The sources found for an auto-source stroke, best first, and the one it
/// copies from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FoundSources {
    sources: Vec<[f32; 2]>,
    current: usize,
}

impl FoundSources {
    /// Sources a retouch job found, the stroke copying from the first.
    pub(crate) fn found(sources: Vec<[f32; 2]>) -> Option<Self> {
        (!sources.is_empty()).then_some(Self {
            sources,
            current: 0,
        })
    }

    /// These sources with the next one current, after the last the best.
    pub(crate) fn advanced(&self) -> Option<Self> {
        (self.sources.len() > 1).then(|| Self {
            sources: self.sources.clone(),
            current: (self.current + 1) % self.sources.len(),
        })
    }

    pub(crate) fn current(&self) -> [f32; 2] {
        self.sources[self.current]
    }

    /// The current source's place among them, from 1, and their count.
    pub(crate) fn position(&self) -> (usize, usize) {
        (self.current + 1, self.sources.len())
    }
}

/// Sources found for the edit's latest stroke, offered while it stays the
/// latest one.
pub(crate) struct LatestStrokeSources {
    /// The stroke's first patch pixels. Every retouch stroke has a patch, and
    /// copies of an edit share its pixels, so they recognise the stroke
    /// through undo and opacity changes; a stroke made again has new ones.
    pixels: Arc<[u16]>,
    found: FoundSources,
}

impl LatestStrokeSources {
    pub(crate) fn new(stroke: &crate::pipeline::RemoveStroke, found: FoundSources) -> Option<Self> {
        let patch = stroke.patches.first()?;
        Some(Self {
            pixels: Arc::clone(&patch.rgb_scene16f),
            found,
        })
    }

    /// The found sources while `strokes` still ends with their stroke.
    pub(crate) fn of_latest(
        &self,
        strokes: &[crate::pipeline::RemoveStroke],
    ) -> Option<&FoundSources> {
        let patch = strokes.last()?.patches.first()?;
        Arc::ptr_eq(&patch.rgb_scene16f, &self.pixels).then_some(&self.found)
    }
}

/// A coverage texture an area tool tints the photo with: the Remove draft,
/// or the object prompts awaiting their selections.
pub(crate) struct AreaOverlay {
    /// Identifies what was rasterized; a new key draws it again.
    pub(crate) key: u64,
    pub(crate) region: OverlayRasterKey,
    pub(crate) texture: egui::TextureHandle,
}

pub(crate) struct InpaintState {
    pub(crate) tool: InpaintTool,
    pub(crate) brush_size: f32,
    pub(crate) brush_hardness: f32,
    pub(crate) brush_opacity: f32,
    pub(crate) source_mode: RetouchSourceMode,
    pub(crate) alignment: RetouchAlignment,
    pub(crate) source_point: Option<[f32; 2]>,
    pub(crate) source_pick_active: bool,
    /// The primary press that placed the source is still held; it must not
    /// continue as a stroke.
    pub(crate) source_placement_press: bool,
    pub(crate) aligned_offset: Option<[f32; 2]>,
    pub(crate) edits: Arc<RemoveEditState>,
    pub(crate) active_points: Vec<RemoveBrushPoint>,
    pub(crate) last_brush_uv: Option<[f32; 2]>,
    /// The tool and mode Remove picks its area with.
    pub(crate) area_tool: AreaTool,
    pub(crate) area_mode: BrushMode,
    /// What Remove fills once committed. It stays until a fill of it
    /// succeeds, so a cancelled or failed fill can be tried again.
    pub(crate) draft: Area,
    /// Advances with every change of `draft`; keys its overlay.
    pub(crate) draft_revision: u64,
    pub(crate) area_pointer: AreaPointer,
    /// The draft's coverage as last drawn over the photo.
    pub(crate) draft_overlay: Option<AreaOverlay>,
    /// The draft's object prompts awaiting selections, as last drawn.
    pub(crate) prompt_overlay: Option<AreaOverlay>,
    /// The selection a staged or running Remove job fills.
    pub(crate) pending_remove: Option<RemoveSelection>,
    /// The stroke a staged or running Clone or Heal job paints.
    pub(crate) pending_brush: Option<RemoveBrushStroke>,
    pub(crate) pending_retouch: Option<RetouchStroke>,
    /// The running retouch job switches the latest stroke to the current
    /// one of these sources, instead of adding a stroke.
    pub(crate) pending_source_switch: Option<FoundSources>,
    pub(crate) latest_sources: Option<LatestStrokeSources>,
    pub(crate) job: Option<InpaintJob>,
    pub(crate) cancellation: Option<Arc<AtomicBool>>,
    pub(crate) processing_progress: Option<ForegroundProgress>,
    /// The stroke history row the pointer is over; an index into
    /// `edits.strokes`.
    pub(crate) hovered_stroke: Option<usize>,
    /// Indices into `edits.strokes`; any change of the strokes clears it.
    pub(crate) selected_strokes: ListSelection<usize>,
    /// Select is on: a click on the photo selects the stroke under it
    /// instead of painting.
    pub(crate) picking_strokes: bool,
    pub(crate) stroke_opacity_edit_pending: bool,
    /// Whether an export of the open edit is marked as AI-edited.
    pub(crate) ai_edit_mark: AiEditMarkCache,
}
