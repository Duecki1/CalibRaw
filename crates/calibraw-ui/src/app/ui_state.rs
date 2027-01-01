//! Application-level UI state: tabs, preferences, setup and platform chrome.

use super::*;
use crate::sidecar::LibraryPhoto;

pub(crate) enum DesktopPickerEvent {
    RawFile(Option<PathBuf>),
    LibraryFolder(Option<PathBuf>),
    /// Photos to copy into `folder`, a library folder.
    LibraryImport {
        folder: PathBuf,
        photos: Option<Vec<PathBuf>>,
    },
    CameraProfileFolder(Option<PathBuf>),
    ExportFolder(Option<PathBuf>),
    EditInFolder(Option<PathBuf>),
    EditorProgram(Option<PathBuf>),
    OnnxRuntime(Result<Option<(PathBuf, calibraw_ai::Sha256)>, String>),
    PresetFiles(Option<Vec<PathBuf>>),
    LutFiles(Option<Vec<PathBuf>>),
    LutFolder(Option<PathBuf>),
    WatermarkImage(Option<PathBuf>),
    /// A Text font or Image picture for the open effect-graphic request.
    EffectGraphic(Option<PathBuf>),
    /// An edit file to import onto the photo that asked.
    EditPackage(Option<PathBuf>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AppTab {
    #[default]
    Library,
    Develop,
    Settings,
}

pub(crate) struct PreferencesState {
    pub(crate) interactive_preview_fallback: bool,
    pub(crate) show_performance_stats: bool,
    pub(crate) image_relative_brush_size: bool,
    pub(crate) show_develop_navigation_labels: bool,
    /// Portrait's see-through top bar and sheet top
    /// ([`crate::ui::develop_viewport::transparency`]).
    pub(crate) portrait_transparency: bool,
    /// Views and controls change at once instead of animating
    /// ([`crate::ui::theme::apply_motion`]).
    pub(crate) reduce_animation: bool,
    pub(crate) mask_list_placement: crate::performance_settings::MaskListPlacement,
    pub(crate) mask_list_collapsed: bool,
    pub(crate) mask_list_corner: crate::performance_settings::MaskListCorner,
    pub(crate) mask_overlay_tint: crate::performance_settings::MaskOverlayTint,
    pub(crate) close_other_cards: bool,
    pub(crate) close_other_preset_groups: bool,
    /// Library and filmstrip thumbnails show their details card or name
    /// strip without the pointer over them.
    pub(crate) always_show_thumbnail_details: bool,
    pub(crate) develop_card_order: DevelopCardOrder,
    pub(crate) shortcuts: Shortcuts,
    pub(crate) automatic_lens_correction: AutomaticLensCorrection,
    /// Ask about manual correction when automatic correction finds no profile.
    pub(crate) missing_lens_profile_prompt: bool,
    /// Show a dialog when the library cannot render a photo's saved edits.
    pub(crate) edited_thumbnail_failure_dialog: bool,
    pub(crate) new_photo_preset: Option<PathBuf>,
    /// Amount for preset hover previews and applications.
    pub(crate) preset_amount: PresetAmount,
    /// The amount changed and is not saved yet; see `poll_preset_amount`.
    pub(crate) preset_amount_unsaved: bool,
    /// Match photos that open without a sidecar to their camera's look;
    /// `None` until the setup question is answered, which counts as off.
    pub(crate) camera_match_new_photos: Option<bool>,
    pub(crate) export_name_template: String,
    pub(crate) export_folder: crate::export_folders::ExportFolderSetting,
    pub(crate) export_location: crate::export_folders::PublishedExportLocation,
    pub(crate) edit_replay_detail: crate::services::replay::ReplayDetail,
    pub(crate) edit_in: crate::edit_in::EditInSettings,
    pub(crate) discord_rich_presence: bool,
    /// Applied to `calibraw_core` where the platform has folders, and off
    /// elsewhere.
    pub(crate) xmp_review: crate::sidecar::xmp_review::XmpReviewSettings,
    /// The saved choice, which the editor's device follows from the next start.
    pub(crate) graphics_backend: crate::graphics_backend::GraphicsBackend,
    pub(crate) ui_design: UiDesign,
    pub(crate) ui_density: crate::appearance::UiDensity,
    pub(crate) preview_backdrop: PreviewBackdrop,
    pub(crate) ui_scale: crate::appearance::UiScale,
    /// How tall the Portrait tool sheet opens.
    pub(crate) develop_sheet_size: crate::ui::develop_viewport::SheetSize,
    pub(crate) compare_layout: crate::app::CompareLayout,
    pub(crate) compare_orientation: crate::app::CompareOrientation,
    pub(crate) crop_overlay: crate::app::CropOverlay,
    pub(crate) crop_overlay_flip: crate::app::CropOverlayFlip,
    pub(crate) language: crate::i18n::LanguageChoice,
    pub(crate) onboarding_completed: bool,
    pub(crate) subject_mask_quality_chosen: bool,
    pub(crate) people_mask_quality_chosen: bool,
    pub(crate) scene_depth_quality_chosen: bool,
    pub(crate) object_mask_quality_chosen: bool,
    pub(crate) guide: GuidePreferences,
    pub(crate) auto_check_updates: bool,
    pub(crate) github_update_check_allowed: Option<bool>,
    pub(crate) ignored_update_version: Option<String>,
    pub(crate) adjustment_copy_settings: AdjustmentCopySettings,
    pub(crate) performance_settings_path: Option<PathBuf>,
    pub(crate) camera_profile_mode: CameraProfileMode,
    pub(crate) camera_profile_folder: Option<PathBuf>,
    pub(crate) camera_profile_folder_label: Option<String>,
    /// The folder whose LUTs are used where they are.
    pub(crate) lut_folder: Option<crate::app::LutFolderSetting>,
    pub(crate) camera_profile_auto_detect: bool,
    pub(crate) last_camera_profile: Option<PathBuf>,
}

/// A Settings dialog for a list too long for its card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsDialog {
    DevelopCardOrder,
    Luts,
    /// The editors Edit In offers.
    Editors,
    /// What XMP files call the color labels.
    LabelNames,
}

/// Standalone Settings destinations. The phone category list has no page
/// selected until the user opens one.
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub(crate) enum SettingsPage {
    #[default]
    General,
    Library,
    Develop,
    /// Camera profiles and LUTs.
    Profiles,
    Export,
    Performance,
    Ai,
    Keyboard,
    About,
}

impl SettingsPage {
    pub(crate) const ALL: [Self; 9] = [
        Self::General,
        Self::Library,
        Self::Develop,
        Self::Profiles,
        Self::Export,
        Self::Performance,
        Self::Ai,
        Self::Keyboard,
        Self::About,
    ];
}

/// Settings waits for the next key press to bind it to `action`, replacing
/// its binding at `replace` or adding one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShortcutRecording {
    pub(crate) action: crate::app::ShortcutAction,
    pub(crate) replace: Option<usize>,
}

#[derive(Clone, Debug)]
pub(crate) struct UnsupportedFileDialog {
    pub(crate) label: String,
    pub(crate) detail: String,
    pub(crate) format: crate::app::UnsupportedFormat,
}

pub(crate) struct UiState {
    pub(crate) active_tab: AppTab,
    /// The last tab fading out over the active one.
    pub(in crate::app) tab_transition: crate::ui::tab_transition::TabTransition,
    /// The tab Settings returns to when its button is pressed again.
    pub(crate) tab_before_settings: AppTab,
    pub(crate) sidebar_tab: SidebarTab,
    pub(crate) status: String,
    pub(crate) adaptive_preview_backdrop: egui::Color32,
    pub(crate) notice: Option<String>,
    pub(in crate::app) announcements: crate::ui::announcements::Announcements,
    pub(crate) error_dialogs: ErrorDialogQueue,
    pub(crate) unsupported_file_dialog: Option<UnsupportedFileDialog>,
    /// The message of the open missing-lens-profile prompt.
    pub(crate) missing_lens_profile_prompt: Option<String>,
    /// The message of the open restart prompt, shown after an ONNX Runtime
    /// choice changed while another runtime is already loaded.
    pub(crate) runtime_restart_prompt: Option<String>,
    /// First-run setup, or the catch-up of questions added since, while open.
    pub(crate) setup: Option<SetupFlow>,
    /// Setup's AI quality section has set the qualities not chosen yet to the
    /// recommended ones in this run (`preselect_recommended_ai_qualities`).
    pub(in crate::app) ai_qualities_preselected: bool,
    /// The tutorial and the feature popup.
    pub(in crate::app) guide: GuideState,
    /// Which tip the progress dialog of a long task shows.
    pub(in crate::app) progress_tips: super::progress_tips::ProgressTipTurns,
    pub(in crate::app) version_check: version_update::VersionCheckState,
    pub(crate) settings_page: Option<SettingsPage>,
    pub(crate) settings_search: String,
    /// The shell the installed theme's metrics are for; the frame starts by
    /// following the screen ([`CalibRawApp::sync_shell`]).
    pub(crate) shell: crate::ui::layout::Shell,
    /// The shortcut whose keys Settings is waiting for.
    pub(crate) shortcut_recording: Option<ShortcutRecording>,
    /// What the last recorded key did, shown under that shortcut's row.
    pub(crate) shortcut_feedback: Option<(crate::app::ShortcutAction, String)>,
    /// The Settings dialog that is open, shown while Settings is.
    pub(crate) settings_dialog: Option<SettingsDialog>,
    /// The names being typed in [`SettingsDialog::LabelNames`], in the order
    /// of `ColorLabel::COLORS`.
    pub(crate) label_name_drafts: [String; 5],
    pub(crate) thumbnail_cache_size: Option<Result<u64, String>>,
    pub(crate) thumbnail_cache_size_receiver: Option<mpsc::Receiver<Result<u64, String>>>,
    /// The editors installed here, found once Settings first shows Edit In.
    pub(crate) installed_editors: Option<Vec<crate::edit_in::ExternalEditor>>,
    pub(crate) installed_editors_receiver:
        Option<mpsc::Receiver<Vec<crate::edit_in::ExternalEditor>>>,
    pub(crate) desktop_picker_receiver: Option<mpsc::Receiver<DesktopPickerEvent>>,
    /// The window was asked to come forward for an open request last frame;
    /// it is asked once more, as a minimized window takes focus only once
    /// it has been restored.
    pub(in crate::app) focus_after_open_request: bool,
    /// What the on-screen keyboard is shown for.
    pub(in crate::app) soft_keyboard: crate::ui::soft_keyboard::SoftKeyboardFocus,
    /// The confirmation of the last rating or flag key, while it shows.
    pub(crate) review_feedback: Option<crate::ui::library::ReviewFeedback>,
    /// The recent frames the performance statistics strip averages.
    pub(crate) performance_stats: crate::ui::performance_stats::PerformanceStats,
    /// The widths the desktop's resizable panels were last dragged to.
    pub(crate) panel_widths: PanelWidths,
}

/// A panel whose width a desktop user sets by dragging its edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResizablePanel {
    /// The docked Develop layout's adjustment panel, on the right.
    DevelopSidebar,
    /// The docked Develop layout's left panel (History and Info).
    DevelopSidePanel,
    /// The Library's folder column.
    LibraryFolders,
}

/// The outer widths, in points, that the user dragged each [`ResizablePanel`]
/// to on a desktop, saved in the settings. `None` until that panel is
/// resized. egui keeps a panel's size only for the running app
/// (`persist_egui_memory` is off), so a saved width becomes the panel's
/// default width at launch, clamped to the limits of the window it opens in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PanelWidths {
    #[serde(skip_serializing_if = "Option::is_none")]
    develop_sidebar: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    develop_side_panel: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    library_folders: Option<f32>,
}

impl PanelWidths {
    /// No panel has been resized.
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn get(&self, panel: ResizablePanel) -> Option<f32> {
        *self.slot(panel)
    }

    /// Records `width` for `panel`; returns whether it changed.
    pub(crate) fn set(&mut self, panel: ResizablePanel, width: f32) -> bool {
        let slot = self.slot_mut(panel);
        let changed = *slot != Some(width);
        *slot = Some(width);
        changed
    }

    /// Drops widths a hand-edited file made unusable, which would otherwise
    /// reach egui's clamps as NaN or a negative size.
    pub(crate) fn sanitized(mut self) -> Self {
        for panel in [
            ResizablePanel::DevelopSidebar,
            ResizablePanel::DevelopSidePanel,
            ResizablePanel::LibraryFolders,
        ] {
            let slot = self.slot_mut(panel);
            *slot = slot.filter(|width| width.is_finite() && *width > 0.0);
        }
        self
    }

    fn slot(&self, panel: ResizablePanel) -> &Option<f32> {
        match panel {
            ResizablePanel::DevelopSidebar => &self.develop_sidebar,
            ResizablePanel::DevelopSidePanel => &self.develop_side_panel,
            ResizablePanel::LibraryFolders => &self.library_folders,
        }
    }

    fn slot_mut(&mut self, panel: ResizablePanel) -> &mut Option<f32> {
        match panel {
            ResizablePanel::DevelopSidebar => &mut self.develop_sidebar,
            ResizablePanel::DevelopSidePanel => &mut self.develop_side_panel,
            ResizablePanel::LibraryFolders => &mut self.library_folders,
        }
    }
}

/// Media-library workflows the platform finishes asynchronously: its picker,
/// library reloads and imports. Idle where storage is folders.
pub(crate) struct AndroidState {
    pub(crate) picker_pending: bool,
    /// The library photo the pending picker request reads for any workflow
    /// ([`CalibRawApp::request_library_document`]). The platform hands over
    /// the photo file and does not know its virtual copies.
    pub(crate) requested_photo: Option<LibraryPhoto>,
    /// The library photo the pending picker request opens, and the photo
    /// tapped since, which opens instead once the platform answers.
    pub(crate) library_open: Option<LibraryOpen>,
    /// AI results being copied into the linked folder of their photo.
    pub(crate) companion_publishes: Vec<(
        crate::sidecar::PhotoCompanion,
        std::sync::mpsc::Receiver<Result<(), String>>,
    )>,
    /// Why the media-library photo is being opened again, while it is.
    pub(crate) pending_android_library_reload: Option<crate::app::ReloadAfter>,
    pub(crate) camera_profile_folder_importing_label: Option<String>,
    pub(crate) pending_android_profile_reload: Option<ProfileReload>,
    /// A multi-photo import the library shows progress for, until the
    /// imported photos appear.
    pub(crate) photo_import: Option<PhotoImportStatus>,
}

impl AndroidState {
    /// Whether the running multi-photo import is ending because Cancel was chosen.
    pub(crate) fn photo_import_cancelled(&self) -> bool {
        matches!(
            self.photo_import,
            Some(PhotoImportStatus::Copying {
                cancelling: true,
                ..
            })
        )
    }

    pub(crate) fn cancel_photo_import(&mut self, platform: &dyn crate::platform::Platform) {
        if let Some(PhotoImportStatus::Copying { cancelling, .. }) = &mut self.photo_import {
            *cancelling = true;
            platform.cancel_photo_imports();
        }
    }
}

/// An interactive open of a media-library photo, while the platform opens it.
pub(crate) struct LibraryOpen {
    pub(crate) requested: LibraryPhoto,
    /// The latest photo tapped meanwhile.
    pub(crate) next: Option<LibraryPhoto>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PhotoImportStatus {
    /// The platform is copying the picked photos into the library.
    Copying {
        progress: crate::platform::ImportProgress,
        /// Cancel was chosen and the copy is ending.
        cancelling: bool,
    },
    /// The copy finished; the library is rescanning to show the photos.
    Loading,
}
