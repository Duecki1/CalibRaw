use super::{FileDialog, PlatformCaps};
use crate::pipeline::RawThumbnail;
use crate::sidecar::xmp_review::{XmpReview, XmpSidecarName};
use crate::sidecar::{
    EditState, LibraryPhoto, LoadedSidecar, OpenPhoto, PhotoCompanion, PhotoReview,
    ReplacedSidecar, SavedSidecar, SidecarError, SidecarMetadata, SidecarStart, SidecarSummary,
    VirtualCopy,
};
use calibraw_core::display_metadata_cache::{FileStamp, XmpSidecarStamps};
use calibraw_core::focus_cache::FocusCrop;
use calibraw_core::luts::{DiskLutFolder, LutFolderSource};
use calibraw_core::pipeline::RawDisplayMetadata;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a touch is held to become a long press where the platform has
/// no setting of its own: Android's default Touch & hold delay.
pub(super) const DEFAULT_LONG_PRESS: Duration = Duration::from_millis(400);

/// What the on-screen keyboard shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SoftKeyboard {
    #[default]
    Hidden,
    Text,
    Number,
}

/// How Edit In reaches other editors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditInSupport {
    Unavailable,
    /// The person adds editors in Settings, and the app starts them.
    #[allow(dead_code, reason = "only the desktop backend starts editors")]
    Editors,
    /// The system asks which application opens the file, as a sandbox that
    /// cannot start other programs must (Flatpak).
    SystemChooser,
}

/// A photo the platform's document picker or another app handed over.
#[derive(Debug)]
pub(crate) struct PickedDocument {
    pub(crate) path: PathBuf,
    pub(crate) display_name: String,
    pub(crate) library_uri: String,
    pub(crate) delete_after_decode: bool,
    /// Keeps the descriptor behind `path` open until the decode finishes.
    pub(crate) raw_fd_guard: Option<File>,
}

#[derive(Clone, Debug)]
pub(crate) struct LibraryDocument {
    /// The virtual copy this is, or `None` for the photo with its own edits.
    pub(crate) copy: Option<VirtualCopy>,
    pub(crate) uri: String,
    pub(crate) display_name: String,
    pub(crate) display_path: String,
    pub(crate) bytes: u64,
    pub(crate) modified_seconds: u64,
    pub(crate) sidecar: ListedSidecar,
    /// The photo's XMP sidecars; `None` where the platform does not list them.
    pub(crate) xmp_sidecars: Option<XmpSidecarStamps>,
    /// The folder below the listed one that holds the photo, `/`-separated
    /// and relative to it; empty for the listed folder itself.
    pub(crate) subfolder: String,
}

/// What a media-library listing says about a photo's sidecar.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "listed only by the Android backend")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListedSidecar {
    /// The platform does not list sidecars; the photo's is read to find out.
    Unlisted,
    Absent,
    /// The sidecar's size and modification time, which tell its versions apart.
    Present(FileStamp),
}

/// A media-library folder; `path` is relative to the library root, `/`-separated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LibraryFolder {
    pub(crate) path: String,
    pub(crate) name: String,
}

/// A folder of the person's own, opened where it is; `key` names it in the
/// platform and in settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkedFolder {
    pub(crate) key: String,
    pub(crate) label: String,
}

#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "constructed only by the Android backend")
)]
#[derive(Debug)]
pub(crate) enum LinkFolderResult {
    Linked { key: String },
    Cancelled,
    Failed(String),
}

#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "constructed only by the Android backend")
)]
#[derive(Debug)]
pub(crate) enum PickerResult {
    Picked(PickedDocument),
    BatchImported {
        imported: usize,
        failed: usize,
        errors: String,
    },
    Cancelled,
    Failed(String),
}

/// What the system asked CalibRaw to open: the command line, "Open with",
/// or a launch handed to the running window.
#[cfg_attr(
    any(target_os = "android", target_os = "ios"),
    allow(dead_code, reason = "constructed only by the desktop backend")
)]
#[derive(Debug)]
pub(crate) enum OpenRequest {
    /// Only bring the window forward.
    Activate,
    /// A photo to open in Develop, as File > Open does.
    Photo(PathBuf),
    /// A folder to open in Library, as Open Folder does.
    Folder(PathBuf),
    /// A photo reachable only through a single-file grant (Flatpak's
    /// document portal), beside which edits cannot be saved.
    PhotoNeedsFolder(PathBuf),
}

/// How far a running multi-photo import has copied into the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ImportProgress {
    pub(crate) completed: usize,
    pub(crate) total: usize,
}

/// A finished export in the platform's shared media store.
#[derive(Debug)]
pub(crate) struct PublishedExport {
    /// Human-readable folder and name, for notices.
    pub(crate) location: String,
    /// Content URI other apps can be granted, or empty when none was reported.
    pub(crate) uri: String,
}

#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "constructed only by the Android backend")
)]
#[derive(Debug)]
pub(crate) enum ExportPublishResult {
    Published(PublishedExport),
    /// The export could not be saved where it was meant to go and was saved
    /// to the shared media store instead; `reason` says why.
    PublishedInstead {
        published: PublishedExport,
        reason: String,
    },
    Failed(String),
}

/// A folder picked with the platform's folder picker. The grant of one picked
/// for an export task lasts until the device restarts, so it is never saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PickedFolder {
    pub(crate) tree_uri: String,
    /// The folder's name, for notices.
    pub(crate) label: String,
}

/// Where a finished export that was rendered into the cache is copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PublishFolder {
    /// The platform's shared media store: Pictures/CalibRaw, and
    /// Movies/CalibRaw for edit replays, on Android; Photos on iOS.
    MediaStore,
    /// The linked folder that holds this media-library photo.
    BesidePhoto {
        photo_uri: String,
        photo_name: String,
    },
    Picked(PickedFolder),
}

/// The platform's answer to its folder picker.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "constructed only by the Android backend")
)]
#[derive(Debug)]
pub(crate) enum FolderPick {
    Picked(PickedFolder),
    Cancelled,
    Failed(String),
}

/// Whether exports of a media-library photo can be saved beside it.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "constructed only by the Android backend")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PhotoFolderAccess {
    /// It is in a linked folder CalibRaw can write to.
    Writable,
    /// It is in CalibRaw's own library, which galleries do not show.
    InAppLibrary,
    /// Its folder is no longer linked.
    NotLinked,
}

#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "constructed only by the Android backend")
)]
#[derive(Debug)]
pub(crate) enum CameraProfileFolderResult {
    ImportStarted {
        label: String,
    },
    Picked {
        path: PathBuf,
        label: String,
        profiles: usize,
    },
    Cancelled,
    Failed(String),
}

/// Files a platform picker copied into app storage, such as `.cube` files for
/// the LUT library, presets or the watermark image.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "constructed only by the Android backend")
)]
#[derive(Debug)]
pub(crate) enum StagedFilesResult {
    Staged {
        /// The picked files' copies. The receiver deletes the folder after
        /// importing them.
        folder: PathBuf,
        /// How many picked files were not copied, as one pick takes only so
        /// many.
        left_out: usize,
    },
    Cancelled,
    Failed(String),
}

/// The answer to [`Platform::save_document`].
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "constructed only by the Android backend")
)]
#[derive(Debug)]
pub(crate) enum DocumentSaveResult {
    /// Saved where this names, for messages.
    Saved(String),
    Cancelled,
    Failed(String),
}

/// A photo copied into the media library.
#[derive(Clone, Debug)]
pub(crate) struct ImportedLibraryDocument {
    pub(crate) uri: String,
    pub(crate) display_name: String,
}

/// The progress shown in the platform's background-task notification.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "read only by the Android backend")
)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct TaskNotification<'a> {
    pub(crate) title: &'a str,
    pub(crate) text: &'a str,
    /// 0 to 100; `None` while it cannot be measured.
    pub(crate) percent: Option<u8>,
    /// Whether the notification offers Cancel
    /// ([`Platform::take_task_cancel_request`]).
    pub(crate) can_cancel: bool,
    /// What to announce if the system ends the app during the task.
    pub(crate) interrupted: &'a TaskOutcome,
    /// What to announce, under the task's title, when the system lets the
    /// task run no longer in the background.
    pub(crate) time_limit_text: &'a str,
    /// Whether the task is transferring data over the network (e.g. downloading
    /// an AI model) rather than processing local media.
    pub(crate) data_sync: bool,
}

/// How a long task went, for the notification or toast that announces it.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "read only by the Android backend")
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskOutcome {
    /// What the notification says while the app is not visible.
    pub(crate) title: String,
    pub(crate) text: String,
    /// What a toast says while it is; `None` if the app shows the result
    /// itself.
    pub(crate) toast: Option<String>,
}

/// Encodes replay frames into a video file through the platform's codec.
pub(crate) trait ReplayVideoEncoder: Send {
    /// One planar YUV 4:2:0 frame (Y, U, V) of the size the encoder was
    /// started with, as the next `count` frames.
    fn write_frames(&mut self, yuv: &[u8], count: u32) -> Result<(), String>;
    fn finish(self: Box<Self>) -> Result<(), String>;
}

/// The platform's terminal recovery action, prepared before its notice is
/// worded. The application saves and flushes before handing control to it.
pub(crate) struct GpuLossRecovery {
    restarts: bool,
    finish: GpuLossNotice,
}

type GpuLossNotice = Box<dyn FnOnce(&str, &str) -> Result<(), String>>;

impl GpuLossRecovery {
    pub(crate) fn new(
        restarts: bool,
        finish: impl FnOnce(&str, &str) -> Result<(), String> + 'static,
    ) -> Self {
        Self {
            restarts,
            finish: Box::new(finish),
        }
    }

    pub(crate) fn restarts(&self) -> bool {
        self.restarts
    }

    pub(crate) fn finish(self, title: &str, message: &str) -> Result<(), String> {
        (self.finish)(title, message)
    }
}

/// The operating-system services behind actions. Handlers call these; views
/// never do.
///
/// Each backend implements what its platform offers. The provided methods
/// answer for a platform without the service: they report an error, return
/// nothing or do nothing, and are only reached if a caller ignored
/// [`PlatformCaps`].
pub(crate) trait Platform: Send + Sync {
    fn caps(&self) -> PlatformCaps;

    // --- UI connection and system chrome ---

    /// Wakes the UI after a platform callback queued a result.
    fn attach_ui(&self, _request_repaint: Box<dyn Fn() + Send + Sync>) {}
    /// Disconnects the UI before it goes away; later callbacks wake nothing.
    fn detach_ui(&self) {}
    /// Moves the input the window backend does not forward (the touchpad
    /// pinch on Wayland), received since the last frame, into `events`.
    fn take_input_events(&self, _events: &mut Vec<eframe::egui::Event>) {}
    /// Moves the game controller input received since the last frame into
    /// `input`.
    fn take_gamepad_input(&self, _input: &mut Vec<super::GamepadInput>) {}
    /// What the keyboard layout in use types on the keys that differ between
    /// layouts, for shortcut labels. Called on the UI thread once a frame;
    /// `None` where the system does not say.
    fn keyboard_layout(&self) -> Option<super::KeyboardLayout> {
        None
    }
    /// Whether a hardware keyboard is attached, so keyboard settings apply.
    /// Desktops are taken to have one.
    fn hardware_keyboard(&self) -> bool {
        self.caps().is_desktop()
    }
    /// Whether the app handles the system back gesture, or leaves it to the system.
    fn set_back_navigation_active(&self, _active: bool) {}
    fn take_back_request(&self) -> bool {
        false
    }
    /// Whether the system menu asked to open Settings (macOS Settings…,
    /// Cmd+,) since the last call.
    fn take_settings_request(&self) -> bool {
        false
    }
    /// Left, top, right and bottom system-bar insets in points.
    fn system_bar_insets_points(&self, _pixels_per_point: f32) -> [f32; 4] {
        [0.0; 4]
    }
    /// Height in points of an on-screen keyboard that overlays the bottom of
    /// the window, 0 while none is shown or when the window resizes for it.
    fn keyboard_inset_points(&self, _pixels_per_point: f32) -> f32 {
        0.0
    }
    /// Shows the on-screen keyboard with a layout, or hides it, where the
    /// window backend leaves that to the app (Android). Asking for the layout
    /// on screen brings back a keyboard the user closed.
    fn set_soft_keyboard(&self, _keyboard: SoftKeyboard) -> Result<(), String> {
        Ok(())
    }
    fn set_light_system_bars(&self, _light: bool) -> Result<(), String> {
        Ok(())
    }
    /// Hides the status and navigation bars of a phone or tablet while
    /// `hidden`, for Full screen; a swipe from the edge shows them for a
    /// moment. Desktop windows go full screen through eframe instead.
    fn set_system_bars_hidden(&self, _hidden: bool) -> Result<(), String> {
        Ok(())
    }
    /// How long a touch is held to become a long press, as the user set it.
    fn long_press_duration(&self) -> Duration {
        DEFAULT_LONG_PRESS
    }
    fn device_diagnostics(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Copies `text` with the platform's own clipboard, or returns `None`
    /// when egui's clipboard reaches the system one.
    fn copy_text_to_clipboard(&self, _label: &str, _text: &str) -> Option<Result<(), String>> {
        None
    }
    /// Whether text fields copy and paste through [`Self::clipboard_text`]
    /// and [`Self::set_clipboard_text`], because the window backend keeps
    /// egui's clipboard inside the app (egui-winit on Android).
    fn bridges_text_clipboard(&self) -> bool {
        false
    }
    /// The system clipboard's text, `None` while it holds none.
    fn clipboard_text(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Puts `text` on the system clipboard.
    fn set_clipboard_text(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }
    /// Whether the app's window is visible on screen (even behind a
    /// translucent system dialog). While it is not, the app frees optional
    /// memory and announces finished tasks in a notification
    /// (`PlatformCaps::tasks_run_in_service`).
    fn is_visible(&self) -> bool {
        true
    }
    /// Follows the running long task, which the platform shows in the
    /// system's notifications and keeps running, and the app with it, while
    /// the app is not visible.
    fn show_task(&self, _notification: TaskNotification<'_>) -> Result<(), String> {
        Ok(())
    }
    /// Ends the task [`Self::show_task`] follows; `outcome` announces how it
    /// went. Does nothing while no task runs.
    fn finish_task(&self, _outcome: Option<TaskOutcome>) -> Result<(), String> {
        Ok(())
    }
    /// Whether the system has yet to ask for the permission to post the
    /// notifications of [`Self::show_task`]; setup then explains them first.
    /// Read once, as setup opens.
    fn notification_permission_unasked(&self) -> bool {
        false
    }
    /// The answer to that explanation: with `ask`, the system shows its
    /// permission prompt; without, the person is not asked again.
    fn answer_notification_explanation(&self, _ask: bool) -> Result<(), String> {
        Ok(())
    }
    /// Whether the running task was cancelled from its notification since
    /// the last call.
    fn take_task_cancel_request(&self) -> bool {
        false
    }
    /// A notice and optional restart after the application saved its state.
    /// Android must never wait for the notice on its native event thread:
    /// Java lifecycle callbacks synchronously wait for that thread to poll.
    fn gpu_loss_recovery(&self) -> GpuLossRecovery {
        GpuLossRecovery::new(false, |title, message| {
            super::files::show_fatal_message(title, message);
            Ok(())
        })
    }

    // --- Memory ---

    /// Returns the heap memory the app has freed to the system, without
    /// blocking the caller. Handlers call it after work that frees a lot.
    /// Where the allocator returns freed memory by itself, it does nothing
    /// (`calibraw_core::system_memory::release_free_heap`).
    fn release_free_memory(&self) {
        calibraw_core::system_memory::release_free_heap();
    }

    // --- App storage ---

    fn performance_settings_path(&self) -> Result<Option<PathBuf>, String>;
    /// The app's private data folder, where the platform assigns one.
    fn internal_data_dir(&self) -> Option<PathBuf> {
        None
    }
    /// Where downloaded AI models (and on desktop, automatic runtimes) live.
    fn model_root(&self) -> PathBuf;
    /// The persistent GPU pipeline cache, when the platform keeps one.
    fn gpu_pipeline_cache_dir(&self) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    /// Where GPU AI jobs are recorded, so the next start can tell a run that
    /// died during one; `None` keeps no record. Where GPU AI is unavailable
    /// there is nothing to record.
    fn gpu_ai_job_record_path(&self) -> Option<PathBuf> {
        None
    }
    /// A Lensfun database the platform materializes, when it bundles one.
    fn lensfun_database_dir(&self) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }

    // --- Document picker and results queued by the platform ---

    /// Opens the platform's document picker; the result arrives through
    /// [`Platform::take_picker_result`].
    fn open_raw_document(&self) -> Result<(), String> {
        Err(unavailable("the document picker"))
    }
    /// Picker anchor in normalized window coordinates; other platforms ignore it.
    fn open_raw_document_at(&self, _anchor: Option<[f32; 2]>) -> Result<(), String> {
        self.open_raw_document()
    }
    fn take_picker_result(&self) -> Option<PickerResult> {
        None
    }
    /// Next photo another app sent ("Open with", Share). Never `Cancelled`.
    fn take_external_open_result(&self) -> Option<PickerResult> {
        None
    }
    fn has_external_open_result(&self) -> bool {
        false
    }
    /// Whether the system asked to open something (desktop "Open with",
    /// the command line, or a launch handed to the running window).
    fn has_open_request(&self) -> bool {
        false
    }
    /// The newest such request; a request not yet taken is replaced by the
    /// next one.
    fn take_open_request(&self) -> Option<OpenRequest> {
        None
    }
    /// The newest progress of a running multi-photo import.
    fn take_import_progress(&self) -> Option<ImportProgress> {
        None
    }
    /// Ends the running multi-photo imports, whose results follow as they do
    /// for a finished one. Only sets a flag.
    fn cancel_photo_imports(&self) {}
    fn take_camera_profile_folder_result(&self) -> Option<CameraProfileFolderResult> {
        None
    }
    fn take_export_publish_result(&self) -> Option<ExportPublishResult> {
        None
    }
    fn take_lut_files_result(&self) -> Option<StagedFilesResult> {
        None
    }
    /// The presets [`Self::open_preset_files`] asked for.
    fn take_preset_files_result(&self) -> Option<StagedFilesResult> {
        None
    }
    fn take_watermark_image_result(&self) -> Option<StagedFilesResult> {
        None
    }
    /// The picture or font [`Self::open_effect_image`] or
    /// [`Self::open_font_file`] asked for.
    fn take_effect_graphic_result(&self) -> Option<StagedFilesResult> {
        None
    }
    /// The edit file [`Self::open_edit_package`] asked for.
    fn take_edit_package_result(&self) -> Option<StagedFilesResult> {
        None
    }
    /// The answer to [`Self::save_document`].
    fn take_document_save_result(&self) -> Option<DocumentSaveResult> {
        None
    }

    // --- Files copied into app storage ---

    /// Asks for `.cube` files; the result arrives through
    /// [`Self::take_lut_files_result`]. Folder storage uses `FileDialog`.
    fn open_lut_files(&self) -> Result<(), String> {
        Err(unavailable("the LUT file picker"))
    }

    /// Asks for the folder whose LUTs to use where they are; the answer
    /// arrives through [`Self::take_lut_folder_pick`]. Folder storage uses
    /// `FileDialog`.
    fn open_lut_folder_picker(&self) -> Result<(), String> {
        Err(unavailable("the LUT folder picker"))
    }

    fn take_lut_folder_pick(&self) -> Option<FolderPick> {
        None
    }

    /// Reads the linked LUT folder at `location`: a path, or the tree URI of
    /// a [`FolderPick`]. Reaches no storage itself.
    fn lut_folder_source(&self, location: &str) -> Box<dyn LutFolderSource> {
        Box::new(DiskLutFolder::new(PathBuf::from(location)))
    }

    /// Gives up the access to a LUT folder that is no longer linked.
    fn release_lut_folder(&self, _location: &str) -> Result<(), String> {
        Ok(())
    }

    /// Asks for preset files to import; the result arrives through
    /// [`Self::take_preset_files_result`]. Folder storage uses `FileDialog`.
    fn open_preset_files(&self) -> Result<(), String> {
        Err(unavailable("the preset file picker"))
    }

    /// Asks for one image; the result arrives through
    /// [`Self::take_watermark_image_result`]. Folder storage uses `FileDialog`.
    fn open_watermark_image(&self) -> Result<(), String> {
        Err(unavailable("the watermark image picker"))
    }

    /// Asks for an Image effect's picture; the result arrives through
    /// [`Self::take_effect_graphic_result`]. Folder storage uses `FileDialog`.
    fn open_effect_image(&self) -> Result<(), String> {
        Err(unavailable("the image picker"))
    }

    /// Asks for a font file to import; the result arrives through
    /// [`Self::take_effect_graphic_result`]. Folder storage uses `FileDialog`.
    fn open_font_file(&self) -> Result<(), String> {
        Err(unavailable("the font picker"))
    }

    /// Asks for an edit file to import; the result arrives through
    /// [`Self::take_edit_package_result`]. Folder storage uses `FileDialog`.
    fn open_edit_package(&self) -> Result<(), String> {
        Err(unavailable("the edit file picker"))
    }

    /// Asks where to save the file at `path`, in the app's cache, as
    /// `display_name`, and moves it there; the answer arrives through
    /// [`Self::take_document_save_result`]. Folder storage uses a save
    /// dialog.
    fn save_document(
        &self,
        _path: &Path,
        _display_name: &str,
        _mime_type: &str,
    ) -> Result<(), String> {
        Err(unavailable("the save dialog"))
    }

    fn open_camera_profile_folder(&self) -> Result<(), String> {
        Err(unavailable("the camera profile folder picker"))
    }
    /// Shows a local file in the system file manager, selected where the
    /// platform allows. The error is the system's own text, for an error dialog.
    fn reveal_file(&self, _path: &Path) -> Result<(), String> {
        Err(unavailable("the system file manager"))
    }

    // --- Edit In ---

    /// How Edit In reaches other editors here.
    fn edit_in_support(&self) -> EditInSupport {
        EditInSupport::Unavailable
    }
    /// Editors installed here that Settings offers to add. May read many
    /// files, so call it off the UI thread.
    fn installed_editors(&self) -> Vec<crate::edit_in::ExternalEditor> {
        Vec::new()
    }
    /// A file dialog that picks a program to add as an editor.
    fn editor_program_dialog(&self) -> FileDialog {
        FileDialog::new()
    }
    /// The editor `program`, a path [`Self::editor_program_dialog`] chose,
    /// opens files as; `None` when it is not something that opens files.
    fn editor_for_program(&self, _program: &Path) -> Option<crate::edit_in::ExternalEditor> {
        None
    }
    /// Opens the local `file` in `program` (an [`ExternalEditor`]'s
    /// program), or in the application the person picks from the system's
    /// chooser when `None`. Returns once the editor was started or the
    /// chooser shown; the error is for an error dialog.
    ///
    /// [`ExternalEditor`]: crate::edit_in::ExternalEditor
    fn open_in_editor(&self, _program: Option<&Path>, _file: &Path) -> Result<(), String> {
        Err(unavailable("Edit In"))
    }
    /// The app-cache folder for Edit In's files, which the app empties of
    /// old files; `None` where there is none.
    fn edit_in_cache_dir(&self) -> Option<PathBuf> {
        None
    }
    fn remove_camera_profile_mirror(&self, _path: &Path) -> Result<(), String> {
        Ok(())
    }
    fn scavenge_camera_profile_mirrors(&self, _active_mirror: Option<&Path>) -> Result<(), String> {
        Ok(())
    }
    fn clear_camera_profile_folder_picker_location(&self) -> Result<(), String> {
        Ok(())
    }

    // --- Media library ---

    fn library_location(&self) -> Result<String, String> {
        Err(unavailable("the media library"))
    }
    /// The photos of the selected folder and, with `include_subfolders`, of
    /// every folder below it.
    fn list_library_documents(
        &self,
        _include_subfolders: bool,
    ) -> Result<Vec<LibraryDocument>, String> {
        Err(unavailable("the media library"))
    }
    fn list_library_folders(&self) -> Result<Vec<LibraryFolder>, String> {
        Err(unavailable("the media library"))
    }
    fn select_library_folder(&self, _relative_path: &str) -> Result<(), String> {
        Err(unavailable("the media library"))
    }
    /// Asks for a folder to link; the result arrives through
    /// [`Self::take_link_folder_result`].
    fn open_link_folder_picker(&self) -> Result<(), String> {
        Err(unavailable("linked folders"))
    }
    fn take_link_folder_result(&self) -> Option<LinkFolderResult> {
        None
    }
    fn list_linked_folders(&self) -> Result<Vec<LinkedFolder>, String> {
        Ok(Vec::new())
    }
    /// Stops showing a linked folder; its files stay where they are.
    fn unlink_folder(&self, _key: &str) -> Result<(), String> {
        Err(unavailable("linked folders"))
    }
    /// The folders of the linked folder `key`, or of the media library for an
    /// empty key, as [`Self::list_library_folders`] lists them, whichever
    /// folder is selected.
    fn list_folder_tree(&self, _key: &str) -> Result<Vec<LibraryFolder>, String> {
        Err(unavailable("linked folders"))
    }
    /// Lists from the top of a linked folder, or of the media library for an
    /// empty key.
    fn select_library_root(&self, key: &str) -> Result<(), String> {
        if key.is_empty() {
            Ok(())
        } else {
            Err(unavailable("linked folders"))
        }
    }
    /// Whether sync changed the selected linked folder since the last call.
    fn take_library_changed(&self) -> bool {
        false
    }
    /// Creates `name` under `parent_path` and returns the new folder's path.
    fn create_library_folder(&self, _parent_path: &str, _name: &str) -> Result<String, String> {
        Err(unavailable("the media library"))
    }
    /// Copies a library photo to a readable local file, which the caller deletes.
    fn materialize_library_document(
        &self,
        _raw_uri: &str,
        _display_name: &str,
    ) -> Result<PathBuf, String> {
        Err(unavailable("the media library"))
    }
    /// Opens a library photo; the result arrives as a picker result.
    fn open_library_document(&self, _uri: &str, _display_name: &str) -> Result<(), String> {
        Err(unavailable("the media library"))
    }
    fn import_local_library_document(
        &self,
        _raw_path: &Path,
        _display_name: &str,
    ) -> Result<ImportedLibraryDocument, String> {
        Err(unavailable("the media library"))
    }
    fn delete_imported_library_document(
        &self,
        _raw_uri: &str,
        _display_name: &str,
    ) -> Result<(), String> {
        Err(unavailable("the media library"))
    }
    /// Renames a library photo and returns its new display name.
    fn rename_library_document(
        &self,
        _raw_uri: &str,
        _display_name: &str,
        _requested_name: &str,
    ) -> Result<String, String> {
        Err(unavailable("the media library"))
    }
    /// Deletes a library photo with all its virtual copies.
    fn delete_library_document(&self, _raw_uri: &str, _display_name: &str) -> Result<(), String> {
        Err(unavailable("the media library"))
    }
    /// Gives the photo of `source` another virtual copy, which starts with
    /// the edits, review and derived files of `source`.
    fn create_virtual_copy(&self, _source: &LibraryPhoto) -> Result<LibraryPhoto, String> {
        Err(unavailable("virtual copies"))
    }
    /// Deletes `copy` of a library photo, which keeps its other edits.
    fn delete_virtual_copy(
        &self,
        _raw_uri: &str,
        _display_name: &str,
        _copy: VirtualCopy,
    ) -> Result<(), String> {
        Err(unavailable("virtual copies"))
    }

    // --- Media-library sidecars and caches ---

    fn load_sidecar(&self, _photo: &LibraryPhoto) -> Result<Option<LoadedSidecar>, SidecarError> {
        Ok(None)
    }
    /// The sidecar's review, editing time and start, without decoding its
    /// edits; `None` when the photo has no sidecar.
    fn load_sidecar_metadata(
        &self,
        _photo: &LibraryPhoto,
    ) -> Result<Option<SidecarMetadata>, SidecarError> {
        Ok(None)
    }
    /// What a save keeps of the photo's sidecar; `None` when it has none.
    fn load_replaced_sidecar(
        &self,
        _photo: &LibraryPhoto,
    ) -> Result<Option<ReplacedSidecar>, SidecarError> {
        Ok(None)
    }
    /// The review of a media-library photo, from the review in its sidecar
    /// (`None` when it has none) and, as the XMP settings say, its XMP.
    /// XMP records none for a virtual copy. `file` is a readable path to the
    /// photo while the caller has it open.
    fn resolve_photo_review(
        &self,
        _photo: &LibraryPhoto,
        sidecar_review: Option<PhotoReview>,
        _file: Option<&Path>,
    ) -> PhotoReview {
        sidecar_review.unwrap_or_default()
    }
    /// The review a media-library photo's XMP records, its `preferred`
    /// sidecar name first. Asked only of platforms whose listing reports XMP
    /// sidecars ([`LibraryDocument::xmp_sidecars`]). `listed` is what a
    /// listing taken since the app last wrote the photo's XMP shows of its
    /// sidecars; only those it shows are read.
    fn read_xmp_review(
        &self,
        _raw_uri: &str,
        _display_name: &str,
        _preferred: XmpSidecarName,
        _listed: Option<XmpSidecarStamps>,
    ) -> XmpReview {
        XmpReview::default()
    }
    /// Saves a changed review to a media-library photo's XMP sidecar when the
    /// XMP settings write XMP, before its sidecar is saved with it; nothing
    /// for a virtual copy.
    fn save_xmp_review(
        &self,
        _photo: &LibraryPhoto,
        _review: PhotoReview,
    ) -> Result<(), SidecarError> {
        Ok(())
    }
    /// Saves `edits`, keeping the photo's review and the rest of the sidecar.
    fn save_sidecar(
        &self,
        _photo: &LibraryPhoto,
        _edits: EditState,
    ) -> Result<SavedSidecar, SidecarError> {
        Err(SidecarError::Io(std::io::Error::other(unavailable(
            "media-library sidecars",
        ))))
    }
    /// Saves `edits` with `review`, `editing_time_ms` and `start`, keeping the
    /// snapshots. `open` is given for the open photo: its snapshot changes are
    /// saved too, and edits its sidecar holds that are not those it knows are
    /// kept in a copy before they are replaced.
    // Each value is a separate part of the sidecar; a struct would only name them again.
    #[allow(clippy::too_many_arguments)]
    fn save_sidecar_with_review_and_editing_time(
        &self,
        _photo: &LibraryPhoto,
        _edits: EditState,
        _review: PhotoReview,
        _editing_time_ms: u64,
        _start: SidecarStart,
        _open: Option<&OpenPhoto>,
    ) -> Result<SavedSidecar, SidecarError> {
        Err(SidecarError::Io(std::io::Error::other(unavailable(
            "media-library sidecars",
        ))))
    }
    /// Resets a media-library photo's edits to those a first open gives it;
    /// `camera_match`: whether Camera match is on, which keeps its camera
    /// look (`reset_edit_state`).
    fn reset_adjustments(
        &self,
        _photo: &LibraryPhoto,
        _editing_time_ms: Option<u64>,
        _camera_match: bool,
    ) -> Result<(), String> {
        Err(unavailable("media-library sidecars"))
    }
    /// Replaces a media-library photo's saved edit with `edits`, keeping its
    /// review; the editing time is `editing_time_ms` when given, else the
    /// sidecar's. Its developed thumbnail is made again.
    fn restore_edits(
        &self,
        _photo: &LibraryPhoto,
        _edits: EditState,
        _start: SidecarStart,
        _editing_time_ms: Option<u64>,
    ) -> Result<(), String> {
        Err(unavailable("media-library sidecars"))
    }
    fn materialize_raw_sidecar(&self, _photo: &LibraryPhoto) -> Result<Option<PathBuf>, String> {
        Err(unavailable("media-library sidecars"))
    }
    fn ai_denoise_result_path(&self, _photo: &LibraryPhoto) -> Result<PathBuf, String> {
        Err(unavailable("media-library AI denoise results"))
    }
    fn people_analysis_path(&self, _photo: &LibraryPhoto) -> Result<PathBuf, String> {
        Err(unavailable("media-library people analyses"))
    }
    /// Makes the companion's local path hold what the photo's folder has,
    /// where that path is not the folder itself. May copy a large file.
    fn fetch_photo_companion(
        &self,
        _photo: &LibraryPhoto,
        _companion: PhotoCompanion,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Stores what was written at the companion's local path in the photo's
    /// folder. May copy a large file.
    fn publish_photo_companion(
        &self,
        _photo: &LibraryPhoto,
        _companion: PhotoCompanion,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Whether the photo's folder holds this companion.
    fn photo_companion_exists(
        &self,
        photo: &LibraryPhoto,
        companion: PhotoCompanion,
    ) -> Result<bool, String> {
        let path = match companion {
            PhotoCompanion::AiDenoise => self.ai_denoise_result_path(photo),
            PhotoCompanion::PeopleAnalysis => self.people_analysis_path(photo),
        }?;
        Ok(path.is_file())
    }
    /// Where the folder cache of a media-library folder (dimensions and
    /// sidecar summaries) is kept: `folder` within the linked folder
    /// `linked_folder`, or within the library for an empty one. `None` keeps
    /// it for one scan only.
    fn library_folder_cache_path(&self, _linked_folder: &str, _folder: &str) -> Option<PathBuf> {
        None
    }
    /// The stored preview of a media-library photo, or `None` when it has to
    /// be extracted with [`Self::extract_library_preview`].
    fn load_cached_library_preview(
        &self,
        _uri: &str,
        _display_name: &str,
        _bytes: u64,
        _modified_seconds: u64,
        _maximum_edge: u32,
    ) -> Result<Option<RawThumbnail>, String> {
        Ok(None)
    }
    /// Reads a media-library photo's preview, and with
    /// `read_display_metadata` its display metadata from the same read, and
    /// stores the preview. A failed metadata read is `None`; the preview is
    /// still returned.
    fn extract_library_preview(
        &self,
        uri: &str,
        display_name: &str,
        bytes: u64,
        modified_seconds: u64,
        maximum_edge: u32,
        read_display_metadata: bool,
    ) -> Result<(RawThumbnail, Option<RawDisplayMetadata>), String> {
        let thumbnail =
            self.load_library_thumbnail(uri, display_name, bytes, modified_seconds, maximum_edge)?;
        let display_metadata = if read_display_metadata {
            self.load_library_display_metadata(uri, display_name)
                .map_err(|error| log::warn!("{error}"))
                .ok()
        } else {
            None
        };
        Ok((thumbnail, display_metadata))
    }
    /// A media-library photo's display metadata, read on its own.
    fn load_library_display_metadata(
        &self,
        uri: &str,
        _display_name: &str,
    ) -> Result<RawDisplayMetadata, String> {
        self.load_library_display_dimensions(uri)
            .map(|dimensions| RawDisplayMetadata {
                dimensions,
                ..RawDisplayMetadata::default()
            })
    }
    /// The preview half of the default [`Self::extract_library_preview`], for
    /// platforms that cache previews themselves.
    fn load_library_thumbnail(
        &self,
        _uri: &str,
        _display_name: &str,
        _bytes: u64,
        _modified_seconds: u64,
        _maximum_edge: u32,
    ) -> Result<RawThumbnail, String> {
        Err(unavailable("media-library thumbnails"))
    }
    /// The dimensions half of the default
    /// [`Self::load_library_display_metadata`].
    fn load_library_display_dimensions(&self, _uri: &str) -> Result<[u32; 2], String> {
        Err(unavailable("media-library thumbnails"))
    }
    /// How many sidecar writes the app has made, taken before listing a
    /// folder for [`Self::sidecar_written_since`].
    fn sidecar_write_count(&self) -> u64 {
        0
    }
    /// Whether the app wrote the photo's sidecar after `count` was taken, so a
    /// listing taken before does not show it.
    fn sidecar_written_since(&self, _photo: &LibraryPhoto, _count: u64) -> bool {
        false
    }
    /// What the library grid needs from a media-library photo's sidecar;
    /// `None` when it has none. Asked only of platforms whose listing reports
    /// sidecars ([`ListedSidecar::Present`]).
    fn load_sidecar_summary(
        &self,
        _photo: &LibraryPhoto,
    ) -> Result<Option<SidecarSummary>, SidecarError> {
        Err(SidecarError::Platform(unavailable("sidecar summaries")))
    }
    /// Runs `read` with a readable path to a media-library photo, valid only
    /// while `read` runs: the photo's descriptor, or a private copy when the
    /// decoders cannot reopen that, so `read` may run twice.
    fn read_library_photo(
        &self,
        _uri: &str,
        _display_name: &str,
        _read: &mut dyn FnMut(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        Err(unavailable("reading media-library photos"))
    }
    /// The photo's sidecar and its render fingerprint from one read, for
    /// rendering its edits; `None` when it has none.
    fn load_sidecar_for_render(
        &self,
        _photo: &LibraryPhoto,
    ) -> Result<Option<(LoadedSidecar, u64)>, SidecarError> {
        Err(SidecarError::Platform(unavailable("rendering saved edits")))
    }
    /// Saves a developed thumbnail rendered from the photo's sidecar while it
    /// had `render_fingerprint`. False, and nothing kept, when the sidecar no
    /// longer has it.
    fn save_rendered_developed_thumbnail(
        &self,
        _photo: &LibraryPhoto,
        _thumbnail: &RawThumbnail,
        _render_fingerprint: u64,
    ) -> Result<bool, String> {
        Err(unavailable("media-library thumbnails"))
    }
    /// The developed thumbnail saved for the photo while its sidecar had
    /// `render_fingerprint`; `None` when there is none or it is out of date.
    /// Asked only of platforms whose listing reports sidecars.
    fn load_current_developed_thumbnail(
        &self,
        _photo: &LibraryPhoto,
        _render_fingerprint: u64,
        _maximum_edge: u32,
    ) -> Result<Option<RawThumbnail>, String> {
        Err(unavailable("media-library thumbnails"))
    }
    fn load_developed_thumbnail_cache(
        &self,
        _photo: &LibraryPhoto,
        _maximum_edge: u32,
    ) -> Result<Option<RawThumbnail>, String> {
        Ok(None)
    }
    fn save_developed_thumbnail_cache(
        &self,
        _photo: &LibraryPhoto,
        _thumbnail: &RawThumbnail,
    ) -> Result<(), String> {
        Err(unavailable("media-library thumbnails"))
    }
    /// Carries the developed thumbnail of `source` over to the photo at
    /// `destination_uri`, whose own edits are those of `source`.
    fn copy_library_developed_thumbnail_cache(
        &self,
        _source: &LibraryPhoto,
        _destination_uri: &str,
    ) -> Result<(), String> {
        Err(unavailable("media-library thumbnails"))
    }
    /// The focus crop stored for this version of a media-library photo, by its
    /// size and modification time; `None` when there is none, as where the
    /// platform stores none.
    fn load_focus_crop(
        &self,
        _uri: &str,
        _bytes: u64,
        _modified_seconds: u64,
    ) -> Result<Option<FocusCrop>, String> {
        Ok(None)
    }
    /// Stores a photo's focus crop in the library thumbnail cache.
    fn save_focus_crop(
        &self,
        _uri: &str,
        _bytes: u64,
        _modified_seconds: u64,
        _crop: &FocusCrop,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Clears the app's library thumbnail cache.
    fn clear_thumbnail_cache(&self) -> Result<(), String> {
        Err(unavailable("the thumbnail cache"))
    }
    fn thumbnail_cache_size_bytes(&self) -> Result<u64, String> {
        Err(unavailable("the thumbnail cache"))
    }

    // --- Publishing exports to the shared media store ---

    fn export_location_label(&self) -> &'static str {
        "Pictures/CalibRaw"
    }

    /// A file to write the export into, or `None` to write it elsewhere and
    /// publish it with [`Platform::publish_image`].
    fn prepare_direct_export(
        &self,
        _display_name: &str,
        _mime_type: &str,
    ) -> Result<Option<(PathBuf, File)>, String> {
        Ok(None)
    }
    fn finalize_direct_export(&self, _path: &Path) -> Result<PublishedExport, String> {
        Err(unavailable("publishing exports"))
    }
    fn cancel_direct_export(&self, _path: &Path) {}
    fn cancel_all_direct_exports(&self) {}
    /// Copies a finished file into the media store; the result arrives
    /// through [`Platform::take_export_publish_result`].
    fn publish_image(
        &self,
        _path: &Path,
        _display_name: &str,
        _mime_type: &str,
    ) -> Result<(), String> {
        Err(unavailable("publishing exports"))
    }
    /// Copies a finished file into `folder`; the result arrives through
    /// [`Platform::take_export_publish_result`].
    fn publish_image_to(
        &self,
        path: &Path,
        display_name: &str,
        mime_type: &str,
        folder: &PublishFolder,
    ) -> Result<(), String> {
        match folder {
            PublishFolder::MediaStore => self.publish_image(path, display_name, mime_type),
            PublishFolder::BesidePhoto { .. } | PublishFolder::Picked(_) => {
                Err(unavailable("export folders"))
            }
        }
    }
    /// Asks for the folder of one export task; the answer arrives through
    /// [`Platform::take_export_folder_pick`].
    fn open_export_folder_picker(&self) -> Result<(), String> {
        Err(unavailable("export folders"))
    }
    fn take_export_folder_pick(&self) -> Option<FolderPick> {
        None
    }
    /// Whether exports of the media-library photo at `uri` can be saved
    /// beside it. Reaches no storage.
    fn photo_folder_access(&self, _uri: &str, _display_name: &str) -> PhotoFolderAccess {
        PhotoFolderAccess::InAppLibrary
    }
    fn share_export(&self, _uri: &str, _mime_type: &str) -> Result<(), String> {
        Err(unavailable("sharing exports"))
    }
    /// Opens the share sheet for several published exports, in this order.
    fn share_exports(&self, _uris: &[String], _mime_type: &str) -> Result<(), String> {
        Err(unavailable("sharing several exports"))
    }
    /// The replay size the platform encoder accepts for a canvas of at most
    /// `width` x `height` (both even); never larger than the request.
    fn replay_encoder_size(&self, width: u32, height: u32, _fps: u32) -> (u32, u32) {
        (width, height)
    }
    fn start_replay_encoder(
        &self,
        _path: &Path,
        _width: u32,
        _height: u32,
        _fps: u32,
    ) -> Result<Box<dyn ReplayVideoEncoder>, String> {
        Err(unavailable("the replay video encoder"))
    }
}

fn unavailable(service: &str) -> String {
    format!("{service} is not available on this platform")
}
