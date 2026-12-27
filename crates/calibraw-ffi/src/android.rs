mod replay;
pub use replay::ReplayVideoEncoder;

use android_activity::AndroidApp;
use calibraw_core::sidecar::{LibraryPhoto, VirtualCopy};
use jni::{
    errors::{LogContextErrorAndDefault, ThrowRuntimeExAndDefault},
    objects::{JByteArray, JByteBuffer, JClass, JIntArray, JObject, JString},
    refs::Global,
    EnvUnowned, JValue, JavaVM,
};
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File},
    os::fd::FromRawFd,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

mod callbacks;
mod export;
mod library;
mod lut_folder;
mod notifications;
mod sidecars;
mod thumbnail_cache;
mod xmp;
pub use callbacks::*;
pub use export::*;
pub use library::*;
pub use lut_folder::*;
pub use notifications::*;
pub use sidecars::*;
pub use thumbnail_cache::*;
pub use xmp::*;

#[derive(Debug)]
pub struct PickedDocument {
    pub path: PathBuf,
    pub display_name: String,
    pub library_uri: String,
    pub delete_after_decode: bool,
    pub raw_fd_guard: Option<File>,
}

#[derive(Clone, Debug)]
pub struct LibraryDocument {
    pub uri: String,
    pub display_name: String,
    /// The virtual copy, or `None` for the photo with its own edits. A photo
    /// is listed once for each.
    pub copy: Option<VirtualCopy>,
    pub display_path: String,
    pub bytes: u64,
    pub modified_seconds: u64,
    /// The sidecar of these edits; `None` when there is none.
    pub sidecar: Option<calibraw_core::display_metadata_cache::FileStamp>,
    /// The photo's XMP sidecars; a virtual copy has none.
    pub xmp_sidecars: calibraw_core::display_metadata_cache::XmpSidecarStamps,
    /// The folder below the listed one that holds the photo, relative to it;
    /// empty for the listed folder itself.
    pub subfolder: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryFolder {
    pub path: String,
    pub name: String,
}

/// A folder the user linked; `key` names it in the bridge and in settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedFolder {
    pub key: String,
    pub label: String,
}

#[derive(Debug)]
pub enum LinkFolderResult {
    Linked { key: String },
    Cancelled,
    Failed(String),
}

#[derive(Debug)]
pub enum PickerResult {
    Picked(PickedDocument),
    BatchImported {
        imported: usize,
        failed: usize,
        errors: String,
    },
    Cancelled,
    Failed(String),
}

/// How far a running multi-photo import has copied into the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportProgress {
    pub completed: usize,
    pub total: usize,
}

/// A finished export in MediaStore.
#[derive(Debug)]
pub struct PublishedExport {
    /// Human-readable folder and name, for notices.
    pub location: String,
    /// Content URI other apps can be granted, or empty when Android did not report one.
    pub uri: String,
}

#[derive(Debug)]
pub enum ExportPublishResult {
    Published(PublishedExport),
    /// The export could not be saved where it was meant to go and was saved
    /// to the CalibRaw folder instead; `reason` says why.
    PublishedInstead {
        published: PublishedExport,
        reason: String,
    },
    Failed(String),
}

/// The answer to a picker for a folder that is used where it is.
#[derive(Debug)]
pub enum FolderPick {
    Picked { tree_uri: String, label: String },
    Cancelled,
    Failed(String),
}

#[derive(Debug)]
pub enum CameraProfileFolderResult {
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

/// Files picked into app storage, such as `.cube` files for the LUT library,
/// presets or the watermark image.
#[derive(Debug)]
pub enum StagedFilesResult {
    Staged {
        /// The picked files' copies, in the app's cache. The receiver imports
        /// them and deletes the folder.
        folder: PathBuf,
        /// How many picked files were not copied, as one pick takes only so
        /// many.
        left_out: usize,
    },
    Cancelled,
    Failed(String),
}

/// The answer to [`save_document`].
#[derive(Debug)]
pub enum DocumentSaveResult {
    /// Saved under this name, for messages.
    Saved(String),
    Cancelled,
    Failed(String),
}

static RESULTS: OnceLock<Mutex<VecDeque<PickerResult>>> = OnceLock::new();
/// Photos other apps sent ("Open with", Share). Kept apart from `RESULTS`,
/// whose entries answer an open the UI requested.
static EXTERNAL_OPEN_RESULTS: OnceLock<Mutex<VecDeque<PickerResult>>> = OnceLock::new();
static CAMERA_PROFILE_FOLDER_RESULTS: OnceLock<Mutex<VecDeque<CameraProfileFolderResult>>> =
    OnceLock::new();
static LUT_FILES_RESULTS: OnceLock<Mutex<VecDeque<StagedFilesResult>>> = OnceLock::new();
static PRESET_FILES_RESULTS: OnceLock<Mutex<VecDeque<StagedFilesResult>>> = OnceLock::new();
static WATERMARK_IMAGE_RESULTS: OnceLock<Mutex<VecDeque<StagedFilesResult>>> = OnceLock::new();
/// Text fonts and Image pictures, one picker open at a time.
static EFFECT_GRAPHIC_RESULTS: OnceLock<Mutex<VecDeque<StagedFilesResult>>> = OnceLock::new();
/// Edit files picked for import.
static EDIT_PACKAGE_RESULTS: OnceLock<Mutex<VecDeque<StagedFilesResult>>> = OnceLock::new();
static DOCUMENT_SAVE_RESULTS: OnceLock<Mutex<VecDeque<DocumentSaveResult>>> = OnceLock::new();
static EXPORT_RESULTS: OnceLock<Mutex<VecDeque<ExportPublishResult>>> = OnceLock::new();
static LINK_FOLDER_RESULTS: OnceLock<Mutex<VecDeque<LinkFolderResult>>> = OnceLock::new();
static EXPORT_FOLDER_PICKS: OnceLock<Mutex<VecDeque<FolderPick>>> = OnceLock::new();
static LUT_FOLDER_PICKS: OnceLock<Mutex<VecDeque<FolderPick>>> = OnceLock::new();
/// Set when sync changed the selected linked folder while the app was away.
static LIBRARY_CHANGED: AtomicBool = AtomicBool::new(false);
/// Set when Android waits to hear that a frame was presented; see
/// `CalibRawActivity.surfaceRedrawNeededAsync`.
static FRAME_REPORT_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Only the newest progress matters, so this is a slot rather than a queue.
static IMPORT_PROGRESS: Mutex<Option<ImportProgress>> = Mutex::new(None);
static DIRECT_EXPORTS: OnceLock<Mutex<HashMap<PathBuf, DirectExportTarget>>> = OnceLock::new();
/// Wakes the UI thread after a Java callback queued a result.
type RepaintNotifier = std::sync::Arc<dyn Fn() + Send + Sync>;
static REPAINT_NOTIFIER: Mutex<Option<RepaintNotifier>> = Mutex::new(None);
static BACK_NAVIGATION_ACTIVE: AtomicBool = AtomicBool::new(false);
static BACK_REQUESTED: AtomicBool = AtomicBool::new(false);
static SYSTEM_INSET_LEFT_PX: AtomicI32 = AtomicI32::new(0);
static SYSTEM_INSET_TOP_PX: AtomicI32 = AtomicI32::new(0);
static SYSTEM_INSET_RIGHT_PX: AtomicI32 = AtomicI32::new(0);
static SYSTEM_INSET_BOTTOM_PX: AtomicI32 = AtomicI32::new(0);
/// Height of the soft keyboard from the bottom of the window in pixels, 0
/// while it is hidden.
static KEYBOARD_INSET_BOTTOM_PX: AtomicI32 = AtomicI32::new(0);
static DENSITY_DPI: AtomicI32 = AtomicI32::new(0);
static HARDWARE_KEYBOARD: Mutex<HardwareKeyboard> = Mutex::new(HardwareKeyboard {
    attached: false,
    layout: None,
});

fn results() -> &'static Mutex<VecDeque<PickerResult>> {
    RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn external_open_results() -> &'static Mutex<VecDeque<PickerResult>> {
    EXTERNAL_OPEN_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn camera_profile_folder_results() -> &'static Mutex<VecDeque<CameraProfileFolderResult>> {
    CAMERA_PROFILE_FOLDER_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn lut_files_results() -> &'static Mutex<VecDeque<StagedFilesResult>> {
    LUT_FILES_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn preset_files_results() -> &'static Mutex<VecDeque<StagedFilesResult>> {
    PRESET_FILES_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn watermark_image_results() -> &'static Mutex<VecDeque<StagedFilesResult>> {
    WATERMARK_IMAGE_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn effect_graphic_results() -> &'static Mutex<VecDeque<StagedFilesResult>> {
    EFFECT_GRAPHIC_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn edit_package_results() -> &'static Mutex<VecDeque<StagedFilesResult>> {
    EDIT_PACKAGE_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn document_save_results() -> &'static Mutex<VecDeque<DocumentSaveResult>> {
    DOCUMENT_SAVE_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn export_results() -> &'static Mutex<VecDeque<ExportPublishResult>> {
    EXPORT_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn link_folder_results() -> &'static Mutex<VecDeque<LinkFolderResult>> {
    LINK_FOLDER_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn export_folder_picks() -> &'static Mutex<VecDeque<FolderPick>> {
    EXPORT_FOLDER_PICKS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn lut_folder_picks() -> &'static Mutex<VecDeque<FolderPick>> {
    LUT_FOLDER_PICKS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn direct_exports() -> &'static Mutex<HashMap<PathBuf, DirectExportTarget>> {
    DIRECT_EXPORTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn take_queued<T>(queue: &'static Mutex<VecDeque<T>>) -> Option<T> {
    queue.lock().ok()?.pop_front()
}

/// Asks the attached UI for a frame, for input queued outside it.
pub fn request_repaint() {
    // Call outside the lock so a notifier can never deadlock against attach.
    let notifier = REPAINT_NOTIFIER
        .lock()
        .ok()
        .and_then(|installed| installed.clone());
    if let Some(notify) = notifier {
        notify();
    }
}

/// Connects the running UI. Java callbacks queue their results and then call
/// `request_repaint`, so the UI thread polls them on its next frame.
pub fn attach_ui(request_repaint: impl Fn() + Send + Sync + 'static) {
    if let Ok(mut installed) = REPAINT_NOTIFIER.lock() {
        *installed = Some(std::sync::Arc::new(request_repaint));
    }
}

/// Disconnects the UI before its activity goes away. Later callbacks still
/// queue results but wake nothing, and back navigation returns to the system.
pub fn detach_ui() {
    if let Ok(mut installed) = REPAINT_NOTIFIER.lock() {
        *installed = None;
    }
    BACK_NAVIGATION_ACTIVE.store(false, Ordering::Release);
    BACK_REQUESTED.store(false, Ordering::Release);
}

pub fn set_back_navigation_active(active: bool) {
    BACK_NAVIGATION_ACTIVE.store(active, Ordering::Release);
}

pub fn take_back_request() -> bool {
    BACK_REQUESTED.swap(false, Ordering::AcqRel)
}

pub fn system_bar_insets_points(pixels_per_point: f32) -> [f32; 4] {
    let scale = pixels_per_point.max(0.5);
    let to_points = |value: i32| value.max(0) as f32 / scale;
    [
        to_points(SYSTEM_INSET_LEFT_PX.load(Ordering::Acquire)),
        to_points(SYSTEM_INSET_TOP_PX.load(Ordering::Acquire)),
        to_points(SYSTEM_INSET_RIGHT_PX.load(Ordering::Acquire)),
        to_points(SYSTEM_INSET_BOTTOM_PX.load(Ordering::Acquire)),
    ]
}

/// Height of the soft keyboard from the bottom of the window in points, 0
/// while it is hidden.
pub fn keyboard_inset_points(pixels_per_point: f32) -> f32 {
    KEYBOARD_INSET_BOTTOM_PX.load(Ordering::Acquire).max(0) as f32 / pixels_per_point.max(0.5)
}

/// The density of the display the activity is on, in dots per inch, as Java
/// last reported it.
pub fn display_density_dpi() -> Option<u32> {
    u32::try_from(DENSITY_DPI.load(Ordering::Acquire))
        .ok()
        .filter(|dpi| *dpi > 0)
}

/// The hardware keyboard as Java's `HardwareKeyboard` last reported it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HardwareKeyboard {
    /// A hardware keyboard is attached and not folded away.
    pub attached: bool,
    /// What the keyboard types without modifiers on the keys whose character
    /// differs between layouts, in the order of `HardwareKeyboard.KEY_CODES`
    /// (calibraw-ui's `KeyPosition::ALL`); `None` without a physical
    /// alphabetic keyboard.
    pub layout: Option<Vec<Option<HardwareKeyChar>>>,
}

/// What one key of a hardware keyboard types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HardwareKeyChar {
    pub character: char,
    /// A dead key types nothing itself and accents the next letter.
    pub dead: bool,
}

impl HardwareKeyChar {
    /// `HardwareKeyboard.DEAD_KEY` in Java: bit 31 marks a dead key, the
    /// other bits are the code point, and 0 is a key that types nothing.
    const DEAD_KEY: u32 = 1 << 31;

    pub(crate) fn from_reported(reported: jni::sys::jint) -> Option<Self> {
        let bits = reported as u32;
        Some(Self {
            character: char::from_u32(bits & !Self::DEAD_KEY).filter(|c| *c != '\0')?,
            dead: bits & Self::DEAD_KEY != 0,
        })
    }
}

fn hardware_keyboard_state() -> std::sync::MutexGuard<'static, HardwareKeyboard> {
    HARDWARE_KEYBOARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The hardware keyboard as the activity last reported it.
pub fn hardware_keyboard() -> HardwareKeyboard {
    hardware_keyboard_state().clone()
}

pub fn take_picker_result() -> Option<PickerResult> {
    take_queued(results())
}

/// Next photo another app sent. Never `Cancelled`.
pub fn take_external_open_result() -> Option<PickerResult> {
    take_queued(external_open_results())
}

pub fn has_external_open_result() -> bool {
    external_open_results()
        .lock()
        .is_ok_and(|queue| !queue.is_empty())
}

/// The newest import progress reported since the last call. Java reports it
/// before queueing the batch's `BatchImported` result.
pub fn take_import_progress() -> Option<ImportProgress> {
    IMPORT_PROGRESS.lock().ok()?.take()
}

pub fn take_camera_profile_folder_result() -> Option<CameraProfileFolderResult> {
    take_queued(camera_profile_folder_results())
}

pub fn take_lut_files_result() -> Option<StagedFilesResult> {
    take_queued(lut_files_results())
}

pub fn take_preset_files_result() -> Option<StagedFilesResult> {
    take_queued(preset_files_results())
}

pub fn take_watermark_image_result() -> Option<StagedFilesResult> {
    take_queued(watermark_image_results())
}

pub fn take_effect_graphic_result() -> Option<StagedFilesResult> {
    take_queued(effect_graphic_results())
}

pub fn take_edit_package_result() -> Option<StagedFilesResult> {
    take_queued(edit_package_results())
}

pub fn take_document_save_result() -> Option<DocumentSaveResult> {
    take_queued(document_save_results())
}

pub fn take_export_publish_result() -> Option<ExportPublishResult> {
    take_queued(export_results())
}

pub fn take_link_folder_result() -> Option<LinkFolderResult> {
    take_queued(link_folder_results())
}

/// The answer to the export folder picker. The folder's grant is not
/// persisted; it lasts until the device restarts.
pub fn take_export_folder_pick() -> Option<FolderPick> {
    take_queued(export_folder_picks())
}

pub fn take_library_changed() -> bool {
    LIBRARY_CHANGED.swap(false, Ordering::AcqRel)
}

/// Whether Android asked, since the last call, to be told when the next frame
/// is presented; answer with [`report_frame_presented`].
pub fn take_frame_report_request() -> bool {
    FRAME_REPORT_REQUESTED.swap(false, Ordering::AcqRel)
}

/// Tells the activity a frame has been presented, so Android may show the
/// window (and end the launch animation's splash screen) with it.
pub fn report_frame_presented(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("onFramePresented"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not report a presented frame to Android: {error:#}"))
}

/// Switches the soft keyboard between its number and text layouts. winit
/// still decides whether the keyboard is shown.
pub fn set_numeric_keyboard(app: &AndroidApp, numeric: bool) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("setNumericKeyboard"),
            jni::jni_sig!((i32) -> void),
            &[JValue::Int(i32::from(numeric))],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not switch the Android keyboard layout: {error:#}"))
}

pub fn set_light_system_bars(app: &AndroidApp, light: bool) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("setLightSystemBars"),
            jni::jni_sig!((i32) -> void),
            &[JValue::Int(i32::from(light))],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not update Android system-bar appearance: {error:#}"))
}

/// Hides the status and navigation bars while `hidden`, until a swipe from
/// the edge shows them for a moment.
pub fn set_system_bars_hidden(app: &AndroidApp, hidden: bool) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("setSystemBarsHidden"),
            jni::jni_sig!((i32) -> void),
            &[JValue::Int(i32::from(hidden))],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not show or hide the Android system bars: {error:#}"))
}

pub fn open_link_folder_picker(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openLinkFolderPicker"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's folder picker: {error:#}"))
}

/// Asks for the folder of one export task; the answer arrives through
/// [`take_export_folder_pick`].
pub fn open_export_folder_picker(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openExportFolderPicker"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's folder picker: {error:#}"))
}

pub fn open_camera_profile_folder(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openCameraProfileFolder"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's camera-profile folder picker: {error:#}"))
}

pub fn open_lut_files(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openLutFiles"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's LUT file picker: {error:#}"))
}

pub fn open_preset_files(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openPresetFiles"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's preset file picker: {error:#}"))
}

pub fn open_watermark_image(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openWatermarkImage"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's image picker: {error:#}"))
}

pub fn open_effect_image(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openEffectImage"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's image picker: {error:#}"))
}

pub fn open_font_file(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openFontFile"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's font picker: {error:#}"))
}

/// Asks for an edit file to import; the answer arrives through
/// [`take_edit_package_result`].
pub fn open_edit_package(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openEditPackage"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's file picker: {error:#}"))
}

/// Asks where to save the file at `path`, in the app's cache, as
/// `display_name` and moves it there (`ACTION_CREATE_DOCUMENT`); the answer
/// arrives through [`take_document_save_result`].
pub fn save_document(
    app: &AndroidApp,
    path: &Path,
    display_name: &str,
    mime_type: &str,
) -> Result<(), String> {
    let path = path.to_string_lossy().into_owned();
    with_activity(app, |env, activity| {
        let path = env.new_string(&path)?;
        let display_name = env.new_string(display_name)?;
        let mime_type = env.new_string(mime_type)?;
        env.call_method(
            activity,
            jni::jni_str!("saveDocument"),
            jni::jni_sig!((JString, JString, JString) -> void),
            &[
                JValue::Object(&path),
                JValue::Object(&display_name),
                JValue::Object(&mime_type),
            ],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's save dialog: {error:#}"))
}

pub fn remove_camera_profile_mirror(app: &AndroidApp, path: &Path) -> Result<(), String> {
    let path = path.to_string_lossy().into_owned();
    with_profile_importer(app, |env, profile_importer| {
        let path = env.new_string(&path)?;
        env.call_method(
            profile_importer,
            jni::jni_str!("removeCameraProfileMirror"),
            jni::jni_sig!((JString) -> void),
            &[JValue::Object(&path)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not schedule Android camera-profile cleanup: {error:#}"))
}

pub fn scavenge_camera_profile_mirrors(
    app: &AndroidApp,
    active_mirror: Option<&Path>,
) -> Result<(), String> {
    let active_mirror = active_mirror
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    with_activity(app, |env, activity| {
        let active_mirror = env.new_string(&active_mirror)?;
        env.call_method(
            activity,
            jni::jni_str!("scavengeCameraProfileMirrors"),
            jni::jni_sig!((JString) -> void),
            &[JValue::Object(&active_mirror)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not schedule Android camera-profile scavenging: {error:#}"))
}

pub fn clear_camera_profile_folder_picker_location(app: &AndroidApp) -> Result<(), String> {
    with_profile_importer(app, |env, profile_importer| {
        env.call_method(
            profile_importer,
            jni::jni_str!("clearFolderPickerLocation"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not clear Android's camera-profile picker location: {error:#}"))
}

pub fn open_raw_document(app: &AndroidApp) -> Result<(), String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("openRawDocument"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not open Android's file picker: {error:#}"))
}

pub fn device_diagnostics(app: &AndroidApp) -> Result<String, String> {
    with_activity(app, |env, activity| {
        let value = env.call_method(
            activity,
            jni::jni_str!("deviceDiagnostics"),
            jni::jni_sig!(() -> JString),
            &[],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not read Android device diagnostics: {error:#}"))
}

/// How Android reported the end of this app's last main process
/// (`ApplicationExitInfo`, Android 11 and later), or `None` without a record.
pub fn previous_process_exit(
    app: &AndroidApp,
) -> Result<Option<calibraw_core::diagnostics::ProcessExit>, String> {
    let fields = with_activity(app, |env, activity| {
        let value = env.call_method(
            activity,
            jni::jni_str!("previousProcessExit"),
            jni::jni_sig!(() -> JString),
            &[],
        )?;
        java_string(env, value)
    })
    .map_err(|error| {
        format!("could not read Android's record of the last process exit: {error:#}")
    })?;
    Ok(calibraw_core::diagnostics::ProcessExit::from_fields(
        &fields,
    ))
}

/// Whether the activity was launched with the extra that turns GPU stage
/// timing on (`calibraw_gpu::stage_timing`).
pub fn gpu_stage_timing_requested(app: &AndroidApp) -> Result<bool, String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("gpuStageTimingRequested"),
            jni::jni_sig!(() -> bool),
            &[],
        )?
        .z()
    })
    .map_err(|error| format!("could not read the GPU stage timing switch: {error:#}"))
}

/// Whether this process was started by GPU-loss recovery, so that a
/// GPU that fails again right away does not restart CalibRaw in a loop.
pub fn restarted_after_gpu_loss(app: &AndroidApp) -> Result<bool, String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("restartedAfterGpuLoss"),
            jni::jni_sig!(() -> bool),
            &[],
        )?
        .z()
    })
    .map_err(|error| format!("could not read how CalibRaw was started: {error:#}"))
}

/// Transfers the notice to an independent Android process and ends the lost
/// render process. Never waits for user input on the native event thread.
pub fn recover_after_gpu_loss(
    app: &AndroidApp,
    title: &str,
    message: &str,
    restart: bool,
) -> Result<(), String> {
    with_activity(app, |env, activity| {
        let title = env.new_string(title)?;
        let message = env.new_string(message)?;
        env.call_method(
            activity,
            jni::jni_str!("recoverAfterGpuLoss"),
            jni::jni_sig!((JString, JString, bool) -> void),
            &[
                JValue::Object(&title),
                JValue::Object(&message),
                JValue::Bool(restart),
            ],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not transfer GPU-loss recovery: {error:#}"))
}

pub fn copy_text_to_clipboard(app: &AndroidApp, label: &str, text: &str) -> Result<(), String> {
    with_activity(app, |env, activity| {
        let label = env.new_string(label)?;
        let text = env.new_string(text)?;
        env.call_method(
            activity,
            jni::jni_str!("copyTextToClipboard"),
            jni::jni_sig!((JString, JString) -> void),
            &[JValue::Object(&label), JValue::Object(&text)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not copy diagnostics to Android clipboard: {error:#}"))
}

/// The system clipboard's text, `None` while it holds none.
pub fn clipboard_text(app: &AndroidApp) -> Result<Option<String>, String> {
    with_activity(app, |env, activity| {
        let value = env
            .call_method(
                activity,
                jni::jni_str!("clipboardText"),
                jni::jni_sig!(() -> JString),
                &[],
            )?
            .l()?;
        if value.is_null() {
            return Ok(None);
        }
        Ok(Some(env.cast_local::<JString>(value)?.to_string()))
    })
    .map_err(|error| format!("could not read the Android clipboard: {error:#}"))
}

/// Puts `text` on the system clipboard, without a notice of its own.
pub fn set_clipboard_text(app: &AndroidApp, text: &str) -> Result<(), String> {
    with_activity(app, |env, activity| {
        let text = env.new_string(text)?;
        env.call_method(
            activity,
            jni::jni_str!("setClipboardText"),
            jni::jni_sig!((JString) -> void),
            &[JValue::Object(&text)],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not copy to the Android clipboard: {error:#}"))
}

pub fn performance_settings_path(app: &AndroidApp) -> Result<PathBuf, String> {
    let path = with_activity(app, |env, activity| {
        let value = env.call_method(
            activity,
            jni::jni_str!("performanceSettingsPath"),
            jni::jni_sig!(() -> JString),
            &[],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not locate Android performance settings: {error:#}"))?;
    non_empty_path(path, "Android returned no performance settings path")
}

pub fn gpu_pipeline_cache_dir(app: &AndroidApp) -> Result<PathBuf, String> {
    let path = with_activity(app, |env, activity| {
        let value = env.call_method(
            activity,
            jni::jni_str!("gpuPipelineCacheDir"),
            jni::jni_sig!(() -> JString),
            &[],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not locate Android GPU pipeline cache: {error:#}"))?;
    non_empty_path(path, "Android returned no GPU pipeline cache directory")
}

/// How long a touch must be held to become a long press: the Touch & hold
/// delay the user chose under Accessibility (400 ms unless changed).
pub fn long_press_timeout(app: &AndroidApp) -> Result<Duration, String> {
    with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni::jni_str!("longPressTimeout"),
            jni::jni_sig!(() -> i32),
            &[],
        )?
        .i()
    })
    .map(|millis| Duration::from_millis(u64::try_from(millis).unwrap_or_default()))
    .map_err(|error| format!("could not read the touch & hold delay: {error:#}"))
}

pub fn lensfun_database_dir(app: &AndroidApp) -> Result<PathBuf, String> {
    let path = with_activity(app, |env, activity| {
        let value = env.call_method(
            activity,
            jni::jni_str!("lensfunDatabaseDir"),
            jni::jni_sig!(() -> JString),
            &[],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not materialize bundled Lensfun database: {error:#}"))?;
    non_empty_path(path, "Android returned no Lensfun database directory")
}

/// The `String` a Java method returned; `null` is an error.
fn java_string<'local>(
    env: &mut jni::Env<'local>,
    value: jni::JValueOwned<'local>,
) -> jni::errors::Result<String> {
    let object = value.l()?;
    Ok(env.cast_local::<JString>(object)?.to_string())
}

/// Android reports a missing directory or file as an empty path.
fn non_empty_path(path: String, missing: &str) -> Result<PathBuf, String> {
    if path.is_empty() {
        Err(missing.to_owned())
    } else {
        Ok(PathBuf::from(path))
    }
}

fn with_activity<T>(
    app: &AndroidApp,
    operation: impl FnOnce(&mut jni::Env<'_>, &JObject) -> jni::errors::Result<T>,
) -> jni::errors::Result<T> {
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread(|env| {
        let raw_activity = app.activity_as_ptr() as jni::sys::jobject;
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw_activity)? };
        operation(env, activity.as_ref())
    })
}

fn with_storage_manager<T>(
    app: &AndroidApp,
    operation: impl FnOnce(&mut jni::Env<'_>, &JObject) -> jni::errors::Result<T>,
) -> jni::errors::Result<T> {
    with_activity(app, |env, activity| {
        let storage_manager = env
            .get_field(
                activity,
                jni::jni_str!("storageManager"),
                jni::jni_sig!(de.duecki.calibraw.StorageManager),
            )?
            .l()?;
        operation(env, &storage_manager)
    })
}

fn with_profile_importer<T>(
    app: &AndroidApp,
    operation: impl FnOnce(&mut jni::Env<'_>, &JObject) -> jni::errors::Result<T>,
) -> jni::errors::Result<T> {
    with_activity(app, |env, activity| {
        let profile_importer = env
            .get_field(
                activity,
                jni::jni_str!("profileImporter"),
                jni::jni_sig!(de.duecki.calibraw.ProfileImporter),
            )?
            .l()?;
        operation(env, &profile_importer)
    })
}

fn with_export_publisher<T>(
    app: &AndroidApp,
    operation: impl FnOnce(&mut jni::Env<'_>, &JObject) -> jni::errors::Result<T>,
) -> jni::errors::Result<T> {
    with_activity(app, |env, activity| {
        let export_publisher = env
            .get_field(
                activity,
                jni::jni_str!("exportPublisher"),
                jni::jni_sig!(de.duecki.calibraw.ExportPublisher),
            )?
            .l()?;
        operation(env, &export_publisher)
    })
}

fn decode_uri_component(encoded: &str) -> Result<String, String> {
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            decoded.push(bytes[index]);
            index += 1;
            continue;
        }
        if index + 2 >= bytes.len() {
            return Err("truncated percent escape in Android library record".to_owned());
        }
        let high = hex_digit(bytes[index + 1])?;
        let low = hex_digit(bytes[index + 2])?;
        decoded.push((high << 4) | low);
        index += 3;
    }
    String::from_utf8(decoded)
        .map_err(|error| format!("Android library record is not valid UTF-8: {error}"))
}

fn hex_digit(value: u8) -> Result<u8, String> {
    match value {
        b'0'..=b'9' => Ok(value - b'0'),
        b'a'..=b'f' => Ok(value - b'a' + 10),
        b'A'..=b'F' => Ok(value - b'A' + 10),
        _ => Err("invalid percent escape in Android library record".to_owned()),
    }
}
