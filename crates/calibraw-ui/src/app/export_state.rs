//! Export, batch export and library AI-refresh jobs.

use super::*;
use crate::ui::tile_map::TileMap;

/// A preset and a LUT applied to every photo of a batch export on top of the
/// photo's own edit. Sidecars are left unchanged.
#[derive(Clone, Debug, Default)]
pub(crate) struct ExportOverride {
    /// Already limited to what an export can apply (`Preset::for_export`).
    preset: Option<crate::presets::Preset>,
    /// Replaces the LUT of every photo.
    look_lut: Option<crate::luts::LookLut>,
}

impl ExportOverride {
    pub(crate) fn new(
        preset: Option<&crate::presets::Preset>,
        look_lut: Option<crate::luts::LookLut>,
    ) -> Self {
        Self {
            preset: preset.and_then(crate::presets::Preset::for_export),
            look_lut,
        }
    }

    /// Applies the preset, then the LUT, to `edits`. The photo keeps its own
    /// AI denoise setting and card switches, except that the export's LUT
    /// shows on every photo, whatever its LUT card's switch.
    pub(crate) fn apply(&self, edits: &mut SidecarEditState) {
        if let Some(preset) = &self.preset {
            let ai_denoise_enabled = edits.exposure.ai_denoise_enabled;
            preset.apply_to(edits);
            edits.exposure.ai_denoise_enabled = ai_denoise_enabled;
        }
        if let Some(look_lut) = &self.look_lut {
            edits.look_lut = Some(look_lut.clone());
            edits
                .exposure
                .set_card_on(crate::pipeline::CardSwitch::Lut, true);
        }
    }
}

/// The preset and LUT chosen in the Library export dialog, kept for the
/// session.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExportOverrideChoice {
    /// The preset file.
    pub(crate) preset: Option<PathBuf>,
    pub(crate) look_lut: Option<crate::luts::LutEntry>,
    /// 0–1.
    pub(crate) look_amount: f32,
}

impl Default for ExportOverrideChoice {
    fn default() -> Self {
        Self {
            preset: None,
            look_lut: None,
            look_amount: crate::luts::LookLut::DEFAULT_AMOUNT,
        }
    }
}

/// A photo in a folder that the batch export worker renders.
#[derive(Clone, Debug)]
pub(super) struct FileBatchExportJob {
    pub(super) source: PathBuf,
    pub(super) destination: LibraryExportDestination,
}

impl FileBatchExportJob {
    pub(super) fn sidecar_target(&self) -> crate::sidecar::SidecarTarget {
        crate::sidecar::SidecarTarget::Desktop {
            raw_path: self.source.clone(),
        }
    }
}

/// One photo of a library batch export.
#[derive(Clone, Debug)]
pub(super) enum LibraryBatchExportJob {
    /// Rendered by the batch worker straight from the file.
    File(FileBatchExportJob),
    /// Opened through the platform and exported from Develop, one at a time.
    MediaLibrary(AndroidLibraryExportTarget),
}

impl LibraryBatchExportJob {
    pub(super) fn display_name(&self) -> String {
        match self {
            Self::File(job) => job.source.display().to_string(),
            Self::MediaLibrary(target) => target.display_name().to_owned(),
        }
    }
}

/// A library photo a batch job opens in Develop.
#[derive(Clone, Debug)]
pub(super) enum LibraryJobPhoto {
    File(PathBuf),
    MediaLibrary(AndroidLibraryExportTarget),
}

impl LibraryJobPhoto {
    /// The path, or the media-library name.
    pub(super) fn label(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::MediaLibrary(target) => target.display_name.clone(),
        }
    }

    /// The file name, or the media-library name.
    pub(super) fn name(&self) -> String {
        match self {
            Self::File(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            Self::MediaLibrary(target) => target.display_name.clone(),
        }
    }
}

/// Where a desktop library export of one photo goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LibraryExportDestination {
    /// A path from a save dialog, which already asked before replacing a file.
    Chosen(PathBuf),
    /// `{stem}.{extension}` in `folder`, numbered on when the name is taken.
    /// Nobody confirmed this name, so it never replaces an existing file.
    InFolder { folder: PathBuf, stem: String },
}

/// A media-library photo, by URI and display name.
#[derive(Clone, Debug)]
pub(crate) struct AndroidLibraryExportTarget {
    pub(crate) uri: String,
    pub(crate) display_name: String,
}

impl AndroidLibraryExportTarget {
    pub(super) fn display_name(&self) -> &str {
        &self.display_name
    }

    pub(super) fn sidecar_target(&self) -> crate::sidecar::SidecarTarget {
        crate::sidecar::SidecarTarget::Android {
            raw_uri: self.uri.clone(),
            display_name: self.display_name.clone(),
        }
    }
}

/// Where a published export task's files go, fixed when the task starts so
/// that changing the setting while it runs changes nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TaskLocation {
    CalibRawFolder,
    /// Beside each photo where it is in a linked folder; see
    /// `CalibRawApp::resolve_publish_folder`.
    PhotoFolder,
    Picked(crate::platform::PickedFolder),
}

/// An export that waits for the export folder picker and starts in the
/// folder picked. The photo exports record the document they were asked
/// for, so they export nothing once another photo is open.
pub(crate) enum ExportFolderRequest {
    Single {
        format: ExportFormat,
        share: bool,
        document_generation: u64,
    },
    Carousel {
        carousel: crate::pipeline::Carousel,
        format: ExportFormat,
        share: bool,
        document_generation: u64,
    },
    Replay {
        document_generation: u64,
    },
    /// The open photo's masks, or only mask `only`.
    Masks {
        only: Option<usize>,
        document_generation: u64,
    },
    Batch {
        targets: Vec<AndroidLibraryExportTarget>,
        settings: ExportSettings,
        format: ExportFormat,
        export_override: Box<ExportOverride>,
    },
}

/// One photo of a Library AI refresh, which regenerates its AI masks and then
/// its AI denoise.
#[derive(Clone, Debug)]
pub(super) struct LibraryAiMaskRefreshJob {
    pub(super) photo: LibraryJobPhoto,
    pub(super) mask_targets: usize,
    /// AI denoise is on but its result is missing.
    pub(super) denoise: bool,
}

impl LibraryAiMaskRefreshJob {
    /// Model runs the photo needs, counted in the refresh progress.
    pub(super) fn ai_runs(&self) -> usize {
        self.mask_targets + usize::from(self.denoise)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LibraryAiMaskRefreshPhase {
    Loading,
    Updating,
    Denoising,
    Saving,
}

#[derive(Debug)]
pub(crate) struct LibraryAiMaskRefreshState {
    pub(super) pending: VecDeque<LibraryAiMaskRefreshJob>,
    pub(super) current: Option<LibraryAiMaskRefreshJob>,
    pub(super) phase: LibraryAiMaskRefreshPhase,
    pub(super) total: usize,
    pub(super) completed: usize,
    pub(super) mask_total: usize,
    pub(super) mask_completed: usize,
    pub(super) failures: Vec<String>,
    pub(super) cancel_requested: bool,
}

pub(crate) struct LibraryBatchExportState {
    /// The batch exports nothing before its photos' saved edits are checked.
    pub(super) edits_check: processing_export::BatchEditsCheck,
    /// What a folder batch's worker exports once the check has passed; a
    /// media-library batch starts each export itself.
    pub(super) folder_request: Option<processing_export::DesktopLibraryBatchExportRequest>,
    pub(super) pending: VecDeque<LibraryBatchExportJob>,
    pub(super) current: Option<LibraryBatchExportJob>,
    pub(super) total: usize,
    pub(super) completed: usize,
    pub(super) failures: Vec<String>,
    pub(super) cancel_requested: bool,
    /// Used by media-library batches, which start each export themselves.
    pub(super) format: ExportFormat,
    pub(super) settings: ExportSettings,
    pub(super) export_override: ExportOverride,
    /// The editor the batch's photo is opened in once it is saved (a library
    /// Edit In), and the file it was saved as.
    pub(super) edit_in: Option<crate::edit_in::EditInTarget>,
    pub(super) edit_in_file: Option<PathBuf>,
    /// Where a media-library batch publishes; `CalibRawFolder` for folder
    /// batches, which do not publish.
    pub(super) location: TaskLocation,
    /// Why the photo being exported is saved to the CalibRaw folder instead
    /// of where `location` says, once that is known.
    pub(super) current_elsewhere: Option<String>,
    /// "{photo}: {reason}" for every photo saved to the CalibRaw folder
    /// instead of where `location` says.
    pub(super) saved_elsewhere: Vec<String>,
    /// Whether the photo being exported is copied beside its photo, once
    /// that is known.
    pub(super) current_beside_photo: bool,
    /// How many photos were saved beside their photo; with the Photo's
    /// folder setting, a photo in CalibRaw's own library or one saved
    /// elsewhere goes to the CalibRaw folder instead.
    pub(super) beside_photo: usize,
}

/// A batch export's settings as chosen, which a media-library batch keeps for
/// each export it starts, and as the desktop batch renders them.
pub(super) struct LibraryExportSettings {
    pub(super) chosen: ExportSettings,
    pub(super) rendered: ExportSettings,
}

pub(super) enum LibraryBatchExportEvent {
    Started {
        job: FileBatchExportJob,
    },
    Progress {
        completed_tiles: usize,
        total_tiles: usize,
    },
    /// See [`ExportItemEvent::Planned`].
    Planned(ExportSteps),
    /// See [`ExportEvent::TileLayout`].
    TileLayout(ExportTileLayout),
    /// See [`ExportEvent::Step`].
    Step(ExportStepProgress),
    /// See [`ExportItemEvent::Denoising`].
    Denoising {
        completed: usize,
        total: usize,
    },
    ItemFinished {
        /// The saved file; `None` when the item failed or was cancelled.
        path: Option<PathBuf>,
        error: Option<String>,
    },
    Finished {
        cancelled: bool,
        error: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExportTaskKind {
    Single,
    LibraryBatch,
    Replay,
    /// The open photo's masks as images (`processing_export::mask_export`).
    Masks,
}

/// The steps of one export, in order: the AI denoise its edit needs, then
/// those of the tiled export ([`ExportPlan`]).
#[derive(Clone, Copy, Debug)]
pub(super) struct ExportSteps {
    denoise: bool,
    plan: ExportPlan,
    /// The steps finished, those before the running one.
    completed: usize,
}

/// A step of one export as [`ExportSteps`] counts it.
#[derive(Clone, Copy, Debug)]
pub(super) enum ExportStage {
    Denoise,
    /// A prepass or finalizing.
    Step(ExportStep),
    /// Rendering the final tiles.
    Tiles,
}

impl ExportSteps {
    pub(super) fn new(denoise: bool, plan: ExportPlan) -> Self {
        Self {
            denoise,
            plan,
            completed: 0,
        }
    }

    /// Notes that `stage` began.
    pub(super) fn begin(&mut self, stage: ExportStage) {
        let denoise = usize::from(self.denoise);
        self.completed = match stage {
            ExportStage::Denoise => 0,
            ExportStage::Step(step) => denoise + self.plan.steps_before(step),
            ExportStage::Tiles => denoise + self.plan.steps_before_tiles(),
        };
    }

    pub(super) fn completed(self) -> usize {
        self.completed
    }

    pub(super) fn total(self) -> usize {
        usize::from(self.denoise) + self.plan.step_count()
    }
}

/// What the worker of one export reports.
pub(super) enum ExportItemEvent {
    /// The steps the export runs, sent before the first.
    Planned(ExportSteps),
    /// The AI denoise the edit needs is being restored or run; rendering
    /// starts after it. `total` is 0 while no tile count is known.
    Denoising {
        completed: usize,
        total: usize,
    },
    Render(ExportEvent),
}

pub(super) enum ExportTaskReceiver {
    Tiled(mpsc::Receiver<ExportItemEvent>),
    LibraryBatch(mpsc::Receiver<LibraryBatchExportEvent>),
    Replay(mpsc::Receiver<ReplayExportEvent>),
    Masks(mpsc::Receiver<MaskExportEvent>),
}

pub(super) enum MaskExportEvent {
    /// Output rows written, of all the files' rows together.
    Progress { done: usize, total: usize },
    /// The first file written, or why the export stopped.
    Finished(Result<PathBuf, String>),
}

pub(super) enum ReplayExportEvent {
    Progress(crate::services::replay::ReplayProgress),
    Finished(Result<PathBuf, crate::services::replay::ReplayError>),
}

/// What one export writes.
#[derive(Clone, Debug)]
pub(super) enum ExportItemOutput {
    /// The whole output, in one file.
    Single(ExportDestination),
    /// The stencil of `carousel`, one destination per slide, left to right.
    Carousel {
        carousel: crate::pipeline::Carousel,
        slides: Vec<ExportDestination>,
    },
}

impl ExportItemOutput {
    pub(super) fn files(&self) -> crate::pipeline::ExportFiles {
        use crate::pipeline::ExportFiles;
        match self {
            Self::Single(destination) => ExportFiles::Single(destination.target()),
            Self::Carousel { carousel, slides } => ExportFiles::Carousel {
                carousel: *carousel,
                slides: slides.iter().map(ExportDestination::target).collect(),
            },
        }
    }

    pub(super) fn into_single(self) -> Option<ExportDestination> {
        match self {
            Self::Single(destination) => Some(destination),
            Self::Carousel { .. } => None,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum ExportDestination {
    File(PathBuf),
    /// A new file in `directory`; see [`crate::pipeline::ExportTarget::NewFile`].
    NewFile {
        directory: PathBuf,
        stem: String,
        extension: String,
    },
    /// A MediaStore descriptor written in place; intermediates are staged in
    /// `staging_dir`.
    AndroidDirect {
        path: PathBuf,
        /// Shared with the export job while the UI keeps its publication token.
        file: Arc<std::fs::File>,
        staging_dir: PathBuf,
    },
    /// A file in the app's cache, copied to `folder` once it is rendered.
    AndroidGallery {
        path: PathBuf,
        display_name: String,
        format: ExportFormat,
        folder: crate::platform::PublishFolder,
    },
}

impl ExportDestination {
    pub(super) fn target(&self) -> crate::pipeline::ExportTarget {
        use crate::pipeline::ExportTarget;
        match self {
            Self::File(path) => ExportTarget::File(path.clone()),
            Self::NewFile {
                directory,
                stem,
                extension,
            } => ExportTarget::NewFile {
                directory: directory.clone(),
                stem: stem.clone(),
                extension: extension.clone(),
            },
            Self::AndroidDirect {
                path,
                file,
                staging_dir,
            } => ExportTarget::Descriptor {
                path: path.clone(),
                file: Arc::clone(file),
                staging_dir: staging_dir.clone(),
            },
            // Gallery exports are cached as files and published afterwards.
            Self::AndroidGallery { path, .. } => ExportTarget::File(path.clone()),
        }
    }
}

pub(crate) struct ExportTask {
    pub(super) kind: ExportTaskKind,
    pub(super) cancellation: Arc<std::sync::atomic::AtomicBool>,
    pub(super) receiver: Option<ExportTaskReceiver>,
    pub(super) output: Option<ExportItemOutput>,
    /// The bar: for a single export, the share of its running step done; for a
    /// batch or replay, the share of the whole task.
    pub(super) progress: f32,
    pub(super) phase: String,
    pub(super) completed: usize,
    pub(super) total: usize,
    /// Units of the running step that `progress` measures: tiles while they
    /// render and, for a single export, also the units of its `step`. A
    /// `total_tiles` of 0 leaves the bar indeterminate until `progress` moves.
    pub(super) completed_tiles: usize,
    pub(super) total_tiles: usize,
    /// The step before or after the final tiles that is running, which
    /// `phase` names; `None` while preparing or rendering tiles.
    pub(super) step: Option<ExportStepProgress>,
    /// The steps of the export rendering now and how many are done; `None`
    /// until its worker plans them, and between a batch's images.
    pub(super) steps: Option<ExportSteps>,
    /// The photo rendering now, filling in tile by tile. It stays while a
    /// batch prepares its next photo; `None` for a replay or masks.
    pub(super) tiles: Option<TileMap>,
    pub(super) cancelling: bool,
    /// Where a replay is published; single and carousel exports carry theirs
    /// in their `ExportDestination`.
    pub(super) publish_folder: Option<crate::platform::PublishFolder>,
}

pub(super) struct PreparedExportSource {
    pub(super) raw: Arc<LoadedRaw>,
    pub(super) geometry: GeometryTransform,
    pub(super) exposure: ExposureParams,
    pub(super) masks: MaskStack,
    pub(super) remove: RemoveEditState,
    pub(super) look: Option<crate::luts::ResolvedLook>,
    pub(super) source_file_name: Option<String>,
    /// Embedded where the export settings include the rating.
    pub(super) review: crate::sidecar::PhotoReview,
    pub(super) gpu_export_prewarm: Option<Arc<GpuProgramPrewarm>>,
    /// Where the photo's AI-denoise result is saved, restored from there or
    /// saved there when the export has to run Greycard.
    pub(super) ai_denoise_result: Option<PathBuf>,
}

pub(super) struct ExportItemRequest {
    pub(super) ai_denoise_quality: calibraw_ai::models::denoise::AiDenoiseQuality,
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
    pub(super) source: PreparedExportSource,
    pub(super) output: ExportItemOutput,
    pub(super) format: ExportFormat,
    pub(super) settings: ExportSettings,
}

/// The lens-correction task prepares the source from the decode: its hot
/// pixels repaired, then lens-corrected (`SourceCorrections`).
pub(super) struct LensCorrectionTaskRequest {
    pub(super) original_raw: Arc<LoadedRaw>,
    pub(super) corrections: SourceCorrections,
    /// What the task is for: a changed lens correction, which it reports in
    /// the Lens Corrections card, or the hot pixel removal alone, which keeps
    /// the view.
    pub(super) purpose: SourceTask,
    pub(super) preview_quality: PreviewQuality,
    pub(super) preview_proxy_edge: u32,
    pub(super) cached_raws: Option<(Arc<LoadedRaw>, Arc<LoadedRaw>)>,
}

/// A finished export being copied to where it goes.
pub(crate) struct PendingPublish {
    /// What the status line says meanwhile.
    pub(crate) status: String,
    /// It goes into a folder of the person's (beside the photo, or picked),
    /// which the library may show.
    pub(crate) into_folder: bool,
}

pub(crate) struct ExportState {
    pub(crate) format: ExportFormat,
    pub(crate) gpu_prewarm: Option<Arc<GpuProgramPrewarm>>,
    /// Compiles the programs of `gpu_prewarm` and the preview at idle.
    pub(crate) program_warmup: ProgramWarmup,
    /// What exports of the open photo and the library's dialog start from;
    /// saved with the settings, but for the watermark and frame, which are
    /// kept apart and added by [`Self::rendered_settings`].
    pub(crate) settings: ExportSettings,
    /// `format` or `settings` changed since the settings were last saved.
    pub(crate) settings_unsaved: bool,
    pub(crate) task: Option<ExportTask>,
    pub(crate) batch: Option<LibraryBatchExportState>,
    /// The finished export being copied to where it goes, which the
    /// platform reports back.
    pub(crate) publishing: Option<PendingPublish>,
    /// The export waiting for the export folder picker.
    pub(crate) folder_request: Option<ExportFolderRequest>,
    /// Why the running single export, carousel or replay is saved to the
    /// CalibRaw folder instead of where the setting says, once that is known.
    pub(crate) saved_elsewhere: Option<String>,
    /// The platform is opening a photo for the media-library batch export.
    pub(crate) android_batch_load_pending: bool,
    /// MIME type to share the next finished single export or replay as; `None`
    /// publishes without sharing. Kept outside the task because a replay's task
    /// ends before its gallery publish does.
    pub(crate) share_mime_type: Option<&'static str>,
    /// The editor the running single export is opened in once it is saved;
    /// see `app::edit_in`.
    pub(crate) edit_in: Option<crate::edit_in::EditInTarget>,
    pub(crate) override_choice: ExportOverrideChoice,
    /// Drawn over every export while it is on; see `app::watermark`.
    pub(crate) watermark: WatermarkState,
    /// Drawn around every export but a carousel while it is on; see `app::frame`.
    pub(crate) frame: FrameState,
    /// Cuts the next export of the open photo into slides while it is on; see `app::carousel`.
    pub(crate) carousel: CarouselState,
    /// The finished carousel or mask export being published, file by file.
    pub(crate) slide_publish: Option<processing_export::SlidePublish>,
    /// Where the running mask export writes, one destination per mask.
    pub(super) mask_destinations: Option<Vec<ExportDestination>>,
}

/// What the next export of the open photo writes, as the Export panel's Size
/// group shows it: its resized size, with the frame or cut into slides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportFileSize {
    /// No one photo to measure: none is open, or a batch exports several.
    Unknown,
    /// One file's width and height, in pixels.
    File(u32, u32),
    /// A carousel: how many slides, and each slide's width and height in
    /// pixels.
    Slides(u8, u32, u32),
    /// The file exceeds the export limits.
    TooLarge,
    /// The framed file exceeds the export limits.
    FrameTooLarge,
    /// The photo is too small for the carousel's slides, or they exceed the
    /// export limits.
    SlidesUnavailable,
}

impl ExportFileSize {
    pub(crate) fn exportable(self) -> bool {
        matches!(self, Self::File(..) | Self::Slides(..))
    }
}

impl CalibRawApp {
    pub(crate) fn export_file_size(&self) -> ExportFileSize {
        let Some((width, height)) = self.source_dimensions() else {
            return ExportFileSize::Unknown;
        };
        if self.export.carousel.active().is_some() {
            return match self.carousel_view().layout {
                Some(layout) => {
                    let (width, height) = layout.slide_size();
                    ExportFileSize::Slides(layout.slides(), width, height)
                }
                None => ExportFileSize::SlidesUnavailable,
            };
        }
        let (width, height) = self.develop.geometry.crop_pixel_dimensions(width, height);
        let settings = self.export.rendered_settings(&self.export.settings);
        match settings.output_layout(width, height) {
            Ok(layout) => {
                let (width, height) = layout.file_size();
                ExportFileSize::File(width, height)
            }
            Err(_) if settings.frame.is_some() => ExportFileSize::FrameTooLarge,
            Err(_) => ExportFileSize::TooLarge,
        }
    }
}

impl CalibRawApp {
    /// The Export panel or the library's export dialog changed the format or
    /// export settings; [`Self::poll_export_settings`] saves them.
    pub(crate) fn export_settings_edited(&mut self) {
        self.export.settings_unsaved = true;
        self.egui_ctx.request_repaint();
    }

    /// Saves changed export settings once the pointer is released, so a
    /// slider drag is not saved every frame.
    pub(in crate::app) fn poll_export_settings(&mut self) {
        if self.export.settings_unsaved && !self.egui_ctx.input(|input| input.pointer.any_down()) {
            self.export.settings_unsaved = false;
            self.persist_performance_settings();
        }
    }
}
