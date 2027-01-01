use crate::appearance::{PreviewBackdrop, UiDesign};
use crate::pipeline::RawThumbnail;
use crate::pipeline::{
    affected_stage, build_proxy, build_region_proxy_until, keeps_tone_statistics,
    load_raw_file_with_profile_selection, preview_mask_layer_capacity, reads_full_image_maps,
    spawn_tiled_export, Area, BrushMode, CameraProfileChoice, CameraProfileMode, ExportEvent,
    ExportFormat, ExportMetadata, ExportPlan, ExportSettings, ExportStep, ExportStepProgress,
    ExportTileLayout, ExposureParams, GeometryTransform, GpuParams, GpuProgramPrewarm,
    LensCorrection, LensfunCatalog, LensfunCorrections, LensfunLens, LoadedRaw,
    ManualLensCorrection, MaskGeometry, MaskImage, MaskKind, MaskRgbImage, MaskStack,
    MobilePreviewRole, NativeRect, PerspectiveGuide, PipelineOptions, PreviewResourceShape,
    ProcessingQuality, ProcessingStage, ProxySpec, RawGpuPipeline, RawGpuProgramTemplate,
    RemoveBrushPoint, RemoveBrushStroke, RemoveEditState, RemoveSceneContext, RemoveSelection,
    RetouchAlignment, RetouchStroke, RetouchTool, SceneDepth, SourceCorrections, SubjectRefinement,
    TileSpec, TiledExportJob, MAX_LOCAL_MASKS,
};
use crate::platform::{GpuAi, Platform, PlatformCaps};
use crate::sidecar::{
    AdjustmentCopySettings, AdjustmentPasteMode, EditSelection, EditState as SidecarEditState,
    LensEditState as SidecarLensEditState,
};
use crate::ui::develop::Develop;
use crate::ui::library::{AdjustmentClipboard, Library, LibraryState};
use crate::ui::settings::Settings;
use crate::ui::sidebar::Sidebar;
use crate::ui::top_bar::TopBar;
use calibraw_ai::models::masks::{spawn_ai_mask, AiMaskEvent, AiMaskWorkerRequest};
use calibraw_ai::models::object::{
    spawn_object_mask, ObjectInferenceCache, ObjectMaskEvent, ObjectMaskRequest,
    ObjectMaskWorkerRequest, ObjectModels,
};
use calibraw_ai::models::people::{PeopleAnalysis, PeopleMaskEvent};
use calibraw_ai::models::remove::{
    spawn_remove, spawn_retouch, RemoveEvent, RemoveRequest, RetouchEvent, RetouchOutcome,
    RetouchRequest, RetouchSource,
};
use eframe::{egui, wgpu};
use moduwu_design::ScreenLayout;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

mod actions;
pub(crate) use actions::AppAction;
mod ai_denoise;
mod auto_wb;
mod discord_presence;
mod edit_in;
mod gamepad;
pub(crate) use gamepad::GamepadCommand;
mod photo_companions;
use discord_presence::DiscordPresence;
mod edit_history;
use edit_history::{EditHistory, SnapshotSave, SnapshotSaveId, SnapshotState};
pub(crate) use edit_history::{EditStep, EditStepId, EditStepPosition, SnapshotDialog};
mod version_update;
pub(crate) use version_update::{
    show_version_check_privacy, GITHUB_UPDATE_CHECKS_AVAILABLE, UPDATE_STORE_NAME,
};
mod worker;
use worker::drain_worker_events;
use worker::{model_download_progress, poll_ai_job, AiJobUpdate};
pub(crate) use worker::{spawn_ui_worker, JobSteps};

mod decoded_raw_cache;
mod develop_cards;
pub(crate) use develop_cards::{DevelopCard, DevelopCardOrder};
mod shortcuts;
pub(crate) use shortcuts::{
    set_keyboard_layout, KeyBinding, KeyFocus, ShortcutAction, ShortcutGroup, Shortcuts,
    MAX_BINDINGS,
};
mod area_tool;
mod brush_adjust;
mod carousel;
mod compare;
mod develop_state;
mod edit_package;
mod effect_graphics;
mod effect_handles;
mod export_state;
mod frame;
mod full_screen;
pub(crate) use full_screen::FullScreenView;
mod geometry_edit;
mod job_state;
mod list_selection;
mod mask_properties;
mod mask_state;
mod mask_strip;
mod mask_tool;
mod persistence_state;
mod preview_state;
mod progress_tips;
mod setup;
mod task_service;
mod text_clipboard;
mod ui_state;
mod watermark;
pub(crate) use area_tool::{area_combine, AreaOwner, AreaPointer, AreaTool, AreaToolAction};
pub(crate) use brush_adjust::{
    BrushAdjustState, BrushDrag, BrushDragAction, BrushHud, BrushSetting, FEATHER_DRAG_POINTS,
    FEATHER_PERCENT, OPACITY_PERCENT, SIZE_PERCENT,
};
pub(crate) use carousel::{CarouselAction, CarouselState, CarouselView};
pub(crate) use compare::{
    CompareCanvas, CompareLayout, CompareOrientation, CompareOther, CompareState,
};
pub(crate) use decoded_raw_cache::{DecodeKey, DecodeRequest, DecodedRaw, DecodedRawCache};
pub(crate) use develop_state::*;
pub(crate) use edit_package::{EditPackageState, ReloadAfter};
pub(crate) use effect_graphics::{
    EffectGraphicRequest, EffectGraphicsState, GraphicPickKind, GraphicRequest, ImageCropDialog,
};
pub(crate) use effect_handles::{
    EffectComponentRef, EffectHandle, EffectHandleAction, EffectHandleEdit, EffectList,
    SelectedInstances,
};
pub(crate) use export_state::*;
pub(crate) use frame::{FrameAction, FrameConfig, FrameState, FrameStyle, FrameView};
pub(crate) use job_state::*;
pub(crate) use list_selection::{ListSelection, SelectGesture};
pub(crate) use mask_properties::{
    apply_mask_property_actions, MaskPropertiesControls, MaskPropertyAction, MaskPropertyChanges,
    PeopleChoices, PeopleEdit, PersonThumbnail, RefineRow,
};
pub(crate) use mask_state::*;
pub(crate) use mask_strip::{MaskStripActions, MaskStripCommand, MaskStripEdit};
pub(crate) use mask_tool::{BrushStrokeSamples, MaskPointerEdit, MaskToolAction};
pub(crate) use persistence_state::*;
pub(crate) use preview_state::*;
pub(crate) use setup::{SetupFlow, SetupSection, SetupStep};
use task_service::{FinishedShare, TaskServiceState};
pub(crate) use ui_state::*;
pub(crate) use watermark::{
    WatermarkAction, WatermarkKind, WatermarkState, WatermarkText, WatermarkView,
};

pub struct CalibRawApp {
    pub(crate) develop: DevelopState,
    pub(crate) preview: PreviewState,
    pub(crate) develop_ui: DevelopUiState,
    pub(crate) compare: CompareState,
    pub(crate) library: LibraryState,
    pub(crate) masks: MaskState,
    pub(crate) ai: AiState,
    pub(crate) inpaint: InpaintState,
    pub(crate) export: ExportState,
    pub(crate) persistence: PersistenceState,
    pub(crate) usage: UsageState,
    pub(crate) preferences: PreferencesState,
    pub(crate) presets: PresetState,
    pub(crate) luts: LutState,
    pub(crate) ui: UiState,
    discord_presence: DiscordPresence,
    gamepad: gamepad::GamepadKeys,
    egui_ctx: egui::Context,
    task_service: TaskServiceState,
    adjustment_job: Option<library_adjustments::RunningLibraryJob>,
    foreground_operation: Option<ForegroundOperation>,
    pub(crate) android: AndroidState,
    pub(crate) platform: Arc<dyn Platform>,
}

impl CalibRawApp {
    /// What this device offers; views and handlers branch on it.
    pub(crate) fn caps(&self) -> PlatformCaps {
        self.platform.caps()
    }

    /// Whether a hardware keyboard is attached: always on desktops, and on
    /// phones and tablets while one is connected.
    pub(crate) fn has_keyboard(&self) -> bool {
        self.platform.hardware_keyboard()
    }

    pub(crate) fn app_usage_duration(&self) -> Duration {
        self.usage
            .app_persisted
            .saturating_add(self.usage.app_started_at.elapsed())
    }

    /// The format of the open photo when it is a rendered JPEG or PNG
    /// rather than a RAW. Android documents only carry their name in the label.
    pub(crate) fn current_rendered_format(&self) -> Option<crate::pipeline::RenderedImageFormat> {
        self.develop
            .current_label
            .as_deref()
            .map(std::path::Path::new)
            .or(self.develop.current_path.as_deref())
            .and_then(crate::pipeline::RenderedImageFormat::from_path)
    }

    pub(crate) fn raw_edit_duration(&self) -> Duration {
        self.usage.raw_accumulated.saturating_add(
            self.usage
                .raw_active_since
                .map(|started| started.elapsed())
                .unwrap_or_default(),
        )
    }

    pub(crate) fn raw_editing_time_ms(&self) -> u64 {
        duration_millis_saturating(self.raw_edit_duration())
    }

    pub(in crate::app) fn install_raw_edit_timer(&mut self, editing_time_ms: u64) {
        self.usage.raw_accumulated = Duration::from_millis(editing_time_ms);
        self.usage.raw_active_since = self.raw_edit_timer_should_run().then(Instant::now);
    }

    pub(in crate::app) fn clear_raw_edit_timer(&mut self) {
        self.usage.raw_accumulated = Duration::ZERO;
        self.usage.raw_active_since = None;
    }

    fn pause_raw_edit_timer(&mut self) {
        let Some(started) = self.usage.raw_active_since.take() else {
            return;
        };
        self.usage.raw_accumulated = self.usage.raw_accumulated.saturating_add(started.elapsed());
    }

    fn resume_raw_edit_timer(&mut self) {
        if self.usage.raw_active_since.is_none() && self.raw_edit_timer_should_run() {
            self.usage.raw_active_since = Some(Instant::now());
        }
    }

    fn raw_edit_timer_should_run(&self) -> bool {
        self.develop.loaded_raw.is_some() && self.ui.active_tab == AppTab::Develop
    }

    /// Opens Settings, or returns from it to the tab it was opened from.
    pub(crate) fn toggle_settings(&mut self) {
        if self.ui.active_tab == AppTab::Settings {
            self.activate_tab(self.ui.tab_before_settings);
        } else {
            self.activate_tab(AppTab::Settings);
        }
    }

    /// A category list is a separate screen on phones and narrow windows.
    pub(crate) fn back_from_settings(&mut self, separate_categories: bool) {
        if self.luts.pending_remove.take().is_some()
            || self.luts.rename.take().is_some()
            || self.ui.settings_dialog.take().is_some()
        {
            return;
        }
        if !self.ui.settings_search.trim().is_empty() {
            self.ui.settings_search.clear();
            return;
        }
        if separate_categories && self.ui.settings_page.take().is_some() {
            self.ui.shortcut_recording = None;
            return;
        }
        self.toggle_settings();
    }

    pub(crate) fn activate_tab(&mut self, tab: AppTab) {
        if self.ui.active_tab == tab {
            return;
        }
        if self.ui.active_tab == AppTab::Develop && tab != AppTab::Develop {
            self.set_full_screen(false);
            self.pause_raw_edit_timer();
            self.hide_original_preview();
            self.preview.original_fade.clear();
            self.develop_ui.ai_update_prompt = false;
            self.platform.release_free_memory();
        }
        if self.ui.active_tab == AppTab::Settings {
            // A shortcut waiting for its keys is abandoned with the tab.
            self.ui.shortcut_recording = None;
        }
        if self.ui.active_tab == AppTab::Library && tab != AppTab::Library {
            self.library.prepare_for_develop();
            // A phone's Folders page closes with the Library; the desktop
            // shell's column stays.
            if self.shell() == crate::ui::layout::Shell::Phone {
                self.library.set_folder_sidebar_open(false);
            }
        }
        if tab == AppTab::Settings {
            self.ui.tab_before_settings = self.ui.active_tab;
            self.ui.settings_search.clear();
            // A phone's Settings opens on its list of pages.
            if self.shell() == crate::ui::layout::Shell::Phone {
                self.ui.settings_page = None;
            }
            self.ui.thumbnail_cache_size = None;
            self.ui.thumbnail_cache_size_receiver = None;
        }
        self.ui.active_tab = tab;
        if tab == AppTab::Develop {
            self.resume_raw_edit_timer();
        }
        self.sync_ai_runtime();
    }

    /// Whether the app consumes system back presses: outside the library, or
    /// while a tutorial shows or the library is selecting or has Quick preview or
    /// an open folder sidebar to dismiss.
    pub(crate) fn handles_back_navigation(&self) -> bool {
        self.ui.active_tab != AppTab::Library
            || self.ui.guide.tour_open()
            || self.library.is_selecting()
            || self.library.quick_preview_open()
            || self.folders_page_open()
            || self.library.transient_dialog_open()
            || self.adjusting_photos()
    }

    /// Whether a phone's Folders page covers the library, which Back
    /// closes. The desktop shell's Folders column is no page to go back from.
    pub(crate) fn folders_page_open(&self) -> bool {
        self.shell() == crate::ui::layout::Shell::Phone && self.library.folder_sidebar_open()
    }

    fn clear_android_original_hold(&mut self) {
        self.preview.original_hold = None;
    }

    fn release_retired_egui_textures(&mut self, frame: &eframe::Frame) {
        if self.preview.retired_textures.is_empty() {
            return;
        }
        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };
        self.preview
            .retired_textures
            .release(&mut render_state.renderer.write());
        self.ui.tab_transition.preview_textures_released();
    }

    /// Registers `pipeline`'s output for display; its texture is retired when
    /// the returned value is dropped.
    pub(crate) fn present_pipeline(
        &self,
        pipeline: RawGpuPipeline,
        render_state: &eframe::egui_wgpu::RenderState,
    ) -> PreviewPipeline {
        PreviewPipeline::register(
            pipeline,
            &render_state.device,
            &mut render_state.renderer.write(),
            &self.preview.retired_textures,
        )
    }

    fn take_preview_pipeline_and_release_textures(&mut self) -> Option<RawGpuPipeline> {
        self.preview.dispatch_gate.forget_timings();
        self.preview.interactive.forget_drag_speed();
        let pipeline = self
            .preview
            .gpu_pipeline
            .take()
            .and_then(FittedPipeline::into_gpu);
        if let Some(pipeline) = pipeline.as_ref() {
            self.preview.program_template = Some(pipeline.program_template());
        }
        self.discard_auxiliary_previews();
        pipeline
    }

    fn discard_auxiliary_previews(&mut self) {
        self.preview.detail = None;
        self.preview.navigation = None;
        self.preview.interactive.reset();
    }

    /// `None` when the platform has no clipboard of its own and egui's is used.
    pub(crate) fn copy_text_to_clipboard(
        &self,
        label: &str,
        text: &str,
    ) -> Option<Result<(), String>> {
        self.platform.copy_text_to_clipboard(label, text)
    }
}

pub(crate) fn duration_millis_saturating(duration: Duration) -> u64 {
    duration.as_millis().min(u128::from(u64::MAX)) as u64
}

pub(crate) fn format_usage_duration(duration: Duration) -> String {
    let total_seconds = duration.as_secs();
    let days = total_seconds / 86_400;
    let hours = (total_seconds / 3_600) % 24;
    let minutes = (total_seconds / 60) % 60;
    let seconds = total_seconds % 60;
    if days > 0 {
        format!("{days}d {hours:02}h {minutes:02}m {seconds:02}s")
    } else if hours > 0 {
        format!("{hours}h {minutes:02}m {seconds:02}s")
    } else if minutes > 0 {
        format!("{minutes}m {seconds:02}s")
    } else {
        format!("{seconds}s")
    }
}

mod ai;
mod background_tasks;
pub(crate) mod camera_match;
pub(crate) mod canvas_gesture;
pub(crate) use camera_match::{CameraMatchCard, MatchSource, CAMERA_MATCH_CARD_TITLE};
mod eframe_impl;
mod error_dialogs;
pub(crate) use error_dialogs::{ErrorDialogQueue, ErrorKind};
mod film_negative;
pub(crate) use film_negative::FILM_NEGATIVE_CARD_TITLE;
mod foreground;
mod frame_watch;
mod gpu_recovery;
mod hover_preview;
mod inpainting;
mod library_adjustments;
mod library_review;
mod luts;
mod manual_lens;
mod presets;
pub(crate) use library_adjustments::{
    AiRefreshPhoto, EditTransfer, EditTransferOrigin, LibraryEditTransferOutcome, LibraryJob,
};
pub(crate) use luts::{
    missing_look_lut_notice, LutChoice, LutFolderSetting, LutFolderStatus, LutRef, LutState,
    LOOK_LUT_CARD_TITLE,
};
use presets::{fade_preset_edits, PresetEndpoints};
pub(crate) use presets::{
    GroupDialogMode, PresetAmount, PresetEditor, PresetEditorMode, PresetState,
};
mod focus_overlay;
mod full_resolution;
mod highlight_model_fit;
mod interaction;
mod interactive_preview;
mod lifecycle;
mod preview_clipping;
mod preview_dispatch_gate;
mod preview_histogram;
mod preview_texture;
mod preview_viewport;
pub(crate) use focus_overlay::FocusMarks;
pub(crate) use full_resolution::FullResolutionState;
pub(crate) use highlight_model_fit::HighlightModelFit;
pub(crate) use interactive_preview::{shown_pipeline, InteractiveState};
pub(crate) use preview_dispatch_gate::{Batch, BatchTime, PreviewDispatchGate};
pub(crate) use preview_texture::{PreviewPipeline, ShownTexture, TextureRetirement};
pub(crate) use preview_viewport::PreviewViewportAction;
use processing_export::FittedPipeline;
use processing_export::PreviewNavigation;
use processing_export::ProgramWarmup;
mod geometry;
mod processing_export;
pub(crate) use geometry::AutoGeometry;
use geometry::AutoGeometryResult;
pub(crate) use processing_export::{CropPicture, FadeLayer, OriginalFade, OriginalPictures};
mod guide;
pub(crate) use guide::{GuidePreferences, GuideState};
mod unsupported_gpu;
pub(crate) use unsupported_gpu::create_app;
mod saved_edits;
pub(crate) use saved_edits::{EditedRender, EditedRenderJob, SavedEditsGpu, SavedEditsSettings};
mod sidecar_persistence;
#[cfg(test)]
mod ui_review_tests;

pub(crate) use ai::ObjectTarget;
use ai::{AiUpdate, MaskSourceCapture, ObjectJobTarget, PeopleState};
pub(crate) use lifecycle::DocumentSource;
pub(crate) use lifecycle::ProfileReload;
use lifecycle::{
    masks_have_missing_range_sources, needs_canonical_mask_source,
    reconstruct_canonical_mask_source,
};
pub(crate) use sidecar_persistence::SaveStatus;

pub(crate) mod preview_visibility;
