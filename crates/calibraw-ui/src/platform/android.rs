//! The Android backend: the JNI bridge in `calibraw-ffi`.

use super::service::{
    CameraProfileFolderResult, DocumentSaveResult, ExportPublishResult, FolderPick,
    GpuLossRecovery, ImportProgress, ImportedLibraryDocument, LibraryDocument, LibraryFolder,
    LinkFolderResult, LinkedFolder, ListedSidecar, PhotoFolderAccess, PickedDocument, PickedFolder,
    PickerResult, Platform, PublishFolder, PublishedExport, ReplayVideoEncoder, StagedFilesResult,
    TaskNotification, TaskOutcome,
};
use super::{GamepadButton, GamepadInput, GamepadStick, PlatformCaps};
use crate::pipeline::RawThumbnail;
use crate::sidecar::xmp_review::{XmpReview, XmpSidecarName};
use crate::sidecar::{
    EditState, LibraryPhoto, LoadedSidecar, OpenPhoto, PhotoCompanion, PhotoReview,
    ReplacedSidecar, SavedSidecar, SidecarError, SidecarMetadata, SidecarStart, SidecarSummary,
    VirtualCopy,
};
use calibraw_core::display_metadata_cache::XmpSidecarStamps;
use calibraw_core::focus_cache::FocusCrop;
use calibraw_core::luts::LutFolderSource;
use calibraw_core::pipeline::RawDisplayMetadata;
use calibraw_ffi::AndroidApp;
use eframe::egui::{plugin::Plugin, Context, RawInput, ViewportId};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

mod background;
mod lut_folder;
use background::{AbortOnPanic, Session};
use lut_folder::AndroidLutFolder;

/// The Android activity's entry point, called by `android-activity`.
#[unsafe(no_mangle)]
#[allow(
    unreachable_pub,
    reason = "found by its symbol name, which `no_mangle` exports"
)]
pub fn android_main(android_app: AndroidApp) {
    // For a panic outside the app's own frames, such as in eframe or `on_exit`.
    // First, so that it drops last.
    let _abort_on_panic = AbortOnPanic;
    let _ = calibraw_core::diagnostics::install_logger(
        android_logger::AndroidLogger::new(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("CalibRaw"),
        ),
        log::LevelFilter::Info,
    );

    match calibraw_ffi::gpu_stage_timing_requested(&android_app) {
        Ok(true) => calibraw_gpu::stage_timing::request(),
        Ok(false) => {}
        Err(error) => log::warn!("{error}"),
    }
    let settings_path = calibraw_ffi::performance_settings_path(&android_app)
        .map_err(|error| log::warn!("{error}"))
        .ok();
    if let Some(directory) = settings_path.as_deref().and_then(Path::parent) {
        let previous_exit = calibraw_ffi::previous_process_exit(&android_app)
            .map_err(|error| log::warn!("{error}"))
            .ok()
            .flatten();
        calibraw_core::diagnostics::persist_to(&directory.join("diagnostics"), previous_exit);
    }
    let graphics_backend =
        crate::performance_settings::load_graphics_backend(settings_path.as_deref());
    let mut options = crate::native_options(PlatformCaps::ANDROID, graphics_backend);
    // Own and drop this Activity's event loop before android_main returns.
    // eframe's default TLS cache outlives the native destruction handshake,
    // racing a replacement Activity's event-loop creation guard.
    options.run_and_return = false;
    options.wgpu_options.surface = eframe::egui_wgpu::SurfaceConfig::LOW_LATENCY;
    options.android_app = Some(android_app.clone());
    options.viewport = eframe::egui::ViewportBuilder::default();

    let frame_report = PresentedFrameReport {
        app: android_app.clone(),
        awaiting_frame: None,
    };
    let task_running = Arc::new(AtomicBool::new(false));
    let platform = AndroidPlatform::new(android_app, Arc::clone(&task_running));
    let result = eframe::run_native(
        "CalibRaw",
        options,
        Box::new(move |cc| {
            // On the context rather than in an App, so the unsupported-GPU
            // screen answers too.
            cc.egui_ctx.add_plugin(frame_report);
            let render_state = cc
                .wgpu_render_state
                .as_ref()
                .ok_or("eframe is not running with the wgpu backend")?;
            Ok(crate::app::create_app(cc, platform, |app| {
                Box::new(Session::start(
                    app,
                    &cc.egui_ctx,
                    render_state,
                    task_running,
                ))
            }))
        }),
    );
    if let Err(error) = result {
        log::error!("CalibRaw terminated: {error:#}");
    }
    calibraw_core::diagnostics::flush();
}

/// Answers `CalibRawActivity.surfaceRedrawNeededAsync`: Android shows the
/// window, and ends the launch animation's splash screen, only once told that
/// a frame drawn after its request has been presented.
///
/// eframe presents a frame at the end of egui-wgpu's
/// `Painter::paint_and_update_textures` (`Queue::present`), after
/// `Context::run_ui` returns and before the next frame begins, and egui counts
/// a frame at the end of `run_ui` (egui 0.36 `Context::cumulative_frame_nr`).
/// So once the count passes the frame that started after the request, that
/// frame has been presented. A frame whose surface texture could not be
/// acquired presents nothing; the report then comes a frame early.
struct PresentedFrameReport {
    app: AndroidApp,
    /// The frame that started after Android's request, until it is presented.
    awaiting_frame: Option<u64>,
}

impl Plugin for PresentedFrameReport {
    fn debug_name(&self) -> &'static str {
        "CalibRaw presented-frame report"
    }

    // Runs before each pass; a frame may have several passes.
    fn input_hook(&mut self, ctx: &Context, _input: &mut RawInput) {
        // A frame while paused (`background`) presents nothing.
        if !calibraw_ffi::in_front() {
            return;
        }
        let frame = ctx.cumulative_frame_nr_for(ViewportId::ROOT);
        if self.awaiting_frame.is_some_and(|awaited| frame > awaited) {
            self.awaiting_frame = None;
            if let Err(error) = calibraw_ffi::report_frame_presented(&self.app) {
                log::warn!("{error}");
            }
        }
        if self.awaiting_frame.is_none() && calibraw_ffi::take_frame_report_request() {
            self.awaiting_frame = Some(frame);
            // The next frame delivers the report even when nothing else changes.
            ctx.request_repaint();
        }
    }
}

/// The program's `main` does nothing on Android; the activity starts
/// [`android_main`].
pub(crate) fn main() -> eframe::Result {
    Ok(())
}

struct AndroidPlatform {
    app: AndroidApp,
    task_running: Arc<AtomicBool>,
}

impl AndroidPlatform {
    fn new(app: AndroidApp, task_running: Arc<AtomicBool>) -> Arc<Self> {
        winit::platform::android::set_gamepad_handler(queue_gamepad_input);
        Arc::new(Self { app, task_running })
    }
}

/// Game controller input from the patched winit, until the next frame takes
/// it. winit calls its handler on the UI thread, between frames.
static GAMEPAD_INPUT: std::sync::Mutex<Vec<GamepadInput>> = std::sync::Mutex::new(Vec::new());

fn queue_gamepad_input(input: winit::platform::android::GamepadInput) {
    use winit::platform::android::{GamepadButton as Button, GamepadInput as Input};
    let mapped: Vec<GamepadInput> = match input {
        Input::Button { button, pressed } => {
            let button = match button {
                Button::A => GamepadButton::South,
                Button::B => GamepadButton::East,
                Button::X => GamepadButton::West,
                Button::Y => GamepadButton::North,
                Button::L1 => GamepadButton::LeftBumper,
                Button::R1 => GamepadButton::RightBumper,
                Button::L2 => GamepadButton::LeftTrigger,
                Button::R2 => GamepadButton::RightTrigger,
                Button::Start => GamepadButton::Start,
                Button::Select => GamepadButton::Select,
                _ => return,
            };
            vec![GamepadInput::Button { button, pressed }]
        }
        Input::Axes { stick, hat } => vec![
            GamepadInput::Stick {
                stick: GamepadStick::Left,
                position: stick,
            },
            GamepadInput::Stick {
                stick: GamepadStick::Hat,
                position: hat,
            },
        ],
    };
    GAMEPAD_INPUT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extend(mapped);
    // The handler takes the event from winit, so egui asks for no frame.
    calibraw_ffi::request_repaint();
}

impl Platform for AndroidPlatform {
    fn caps(&self) -> PlatformCaps {
        PlatformCaps::ANDROID
    }

    fn attach_ui(&self, request_repaint: Box<dyn Fn() + Send + Sync>) {
        calibraw_ffi::attach_ui(request_repaint);
    }

    fn detach_ui(&self) {
        calibraw_ffi::detach_ui();
    }

    fn set_back_navigation_active(&self, active: bool) {
        calibraw_ffi::set_back_navigation_active(active);
    }

    fn long_press_duration(&self) -> std::time::Duration {
        calibraw_ffi::long_press_timeout(&self.app).unwrap_or_else(|error| {
            log::warn!("{error}");
            super::service::DEFAULT_LONG_PRESS
        })
    }

    fn take_back_request(&self) -> bool {
        calibraw_ffi::take_back_request()
    }

    fn system_bar_insets_points(&self, pixels_per_point: f32) -> [f32; 4] {
        calibraw_ffi::system_bar_insets_points(pixels_per_point)
    }

    fn take_gamepad_input(&self, input: &mut Vec<GamepadInput>) {
        input.append(
            &mut GAMEPAD_INPUT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
    }

    fn hardware_keyboard(&self) -> bool {
        calibraw_ffi::hardware_keyboard().attached
    }

    fn keyboard_layout(&self) -> Option<super::KeyboardLayout> {
        let layout = calibraw_ffi::hardware_keyboard().layout?;
        let mut chars = layout.into_iter();
        // Java reports the keys in `KeyPosition::ALL`'s order.
        Some(super::KeyboardLayout::from_fn(|_| {
            let key = chars.next().flatten()?;
            Some(super::keyboard_layout::KeyChar {
                character: key.character,
                dead: key.dead,
            })
        }))
    }

    fn keyboard_inset_points(&self, pixels_per_point: f32) -> f32 {
        calibraw_ffi::keyboard_inset_points(pixels_per_point)
    }

    fn set_soft_keyboard(&self, keyboard: super::SoftKeyboard) -> Result<(), String> {
        let keyboard = match keyboard {
            super::SoftKeyboard::Hidden => calibraw_ffi::SoftKeyboard::Hidden,
            super::SoftKeyboard::Text => calibraw_ffi::SoftKeyboard::Text,
            super::SoftKeyboard::Number => calibraw_ffi::SoftKeyboard::Number,
        };
        calibraw_ffi::set_soft_keyboard(&self.app, keyboard)
    }

    fn set_light_system_bars(&self, light: bool) -> Result<(), String> {
        calibraw_ffi::set_light_system_bars(&self.app, light)
    }

    fn set_system_bars_hidden(&self, hidden: bool) -> Result<(), String> {
        calibraw_ffi::set_system_bars_hidden(&self.app, hidden)
    }

    fn device_diagnostics(&self) -> Result<Option<String>, String> {
        calibraw_ffi::device_diagnostics(&self.app).map(Some)
    }

    fn copy_text_to_clipboard(&self, label: &str, text: &str) -> Option<Result<(), String>> {
        Some(calibraw_ffi::copy_text_to_clipboard(&self.app, label, text))
    }

    fn bridges_text_clipboard(&self) -> bool {
        true
    }

    fn clipboard_text(&self) -> Result<Option<String>, String> {
        calibraw_ffi::clipboard_text(&self.app)
    }

    fn set_clipboard_text(&self, text: &str) -> Result<(), String> {
        calibraw_ffi::set_clipboard_text(&self.app, text)
    }

    fn is_visible(&self) -> bool {
        calibraw_ffi::visible()
    }

    fn show_task(&self, notification: TaskNotification<'_>) -> Result<(), String> {
        self.task_running.store(true, Ordering::Release);
        calibraw_ffi::show_task(
            &self.app,
            calibraw_ffi::TaskProgress {
                title: notification.title,
                text: notification.text,
                percent: notification.percent,
                cancel_label: notification.can_cancel.then(|| crate::i18n::tr("Cancel")),
                interrupted_title: &notification.interrupted.title,
                interrupted_text: &notification.interrupted.text,
                time_limit_text: notification.time_limit_text,
                data_sync: notification.data_sync,
            },
        )
    }

    fn finish_task(&self, outcome: Option<TaskOutcome>) -> Result<(), String> {
        self.task_running.store(false, Ordering::Release);
        calibraw_ffi::finish_task(
            &self.app,
            outcome.as_ref().map(|outcome| calibraw_ffi::TaskResult {
                title: &outcome.title,
                text: &outcome.text,
                toast: outcome.toast.as_deref(),
            }),
        )
    }

    fn notification_permission_unasked(&self) -> bool {
        calibraw_ffi::notification_permission_unasked(&self.app).unwrap_or_else(|error| {
            log::warn!("{error}");
            false
        })
    }

    fn answer_notification_explanation(&self, ask: bool) -> Result<(), String> {
        calibraw_ffi::answer_notification_explanation(&self.app, ask)
    }

    fn take_task_cancel_request(&self) -> bool {
        calibraw_ffi::take_task_cancel_request()
    }

    fn performance_settings_path(&self) -> Result<Option<PathBuf>, String> {
        calibraw_ffi::performance_settings_path(&self.app).map(Some)
    }

    fn internal_data_dir(&self) -> Option<PathBuf> {
        self.app.internal_data_path()
    }

    fn model_root(&self) -> PathBuf {
        self.app
            .internal_data_path()
            .unwrap_or_else(std::env::temp_dir)
            .join("models")
    }

    fn gpu_pipeline_cache_dir(&self) -> Result<Option<PathBuf>, String> {
        calibraw_ffi::gpu_pipeline_cache_dir(&self.app).map(Some)
    }

    /// In the app's files folder rather than its cache, which Android may
    /// clear while the app is not running.
    fn gpu_ai_job_record_path(&self) -> Option<PathBuf> {
        self.app
            .internal_data_path()
            .map(|folder| folder.join("gpu-ai-job.txt"))
    }

    /// Transfers the notice to a separate process, allowing a single restart.
    fn gpu_loss_recovery(&self) -> GpuLossRecovery {
        let restart = match calibraw_ffi::restarted_after_gpu_loss(&self.app) {
            Ok(restarted) => !restarted,
            Err(error) => {
                log::warn!("{error}");
                false
            }
        };
        let app = self.app.clone();
        GpuLossRecovery::new(restart, move |title, message| {
            calibraw_ffi::recover_after_gpu_loss(&app, title, message, restart)
        })
    }

    fn lensfun_database_dir(&self) -> Result<Option<PathBuf>, String> {
        calibraw_ffi::lensfun_database_dir(&self.app).map(Some)
    }

    fn open_raw_document(&self) -> Result<(), String> {
        calibraw_ffi::open_raw_document(&self.app)
    }

    fn take_picker_result(&self) -> Option<PickerResult> {
        calibraw_ffi::take_picker_result().map(picker_result)
    }

    fn take_external_open_result(&self) -> Option<PickerResult> {
        calibraw_ffi::take_external_open_result().map(picker_result)
    }

    fn has_external_open_result(&self) -> bool {
        calibraw_ffi::has_external_open_result()
    }

    fn take_import_progress(&self) -> Option<ImportProgress> {
        calibraw_ffi::take_import_progress().map(|progress| ImportProgress {
            completed: progress.completed,
            total: progress.total,
        })
    }

    fn cancel_photo_imports(&self) {
        if let Err(error) = calibraw_ffi::cancel_photo_imports(&self.app) {
            log::warn!("could not cancel the photo import: {error}");
        }
    }

    fn take_camera_profile_folder_result(&self) -> Option<CameraProfileFolderResult> {
        calibraw_ffi::take_camera_profile_folder_result().map(|result| match result {
            calibraw_ffi::CameraProfileFolderResult::ImportStarted { label } => {
                CameraProfileFolderResult::ImportStarted { label }
            }
            calibraw_ffi::CameraProfileFolderResult::Picked {
                path,
                label,
                profiles,
            } => CameraProfileFolderResult::Picked {
                path,
                label,
                profiles,
            },
            calibraw_ffi::CameraProfileFolderResult::Cancelled => {
                CameraProfileFolderResult::Cancelled
            }
            calibraw_ffi::CameraProfileFolderResult::Failed(error) => {
                CameraProfileFolderResult::Failed(error)
            }
        })
    }

    fn take_export_publish_result(&self) -> Option<ExportPublishResult> {
        calibraw_ffi::take_export_publish_result().map(|result| match result {
            calibraw_ffi::ExportPublishResult::Published(export) => {
                ExportPublishResult::Published(published_export(export))
            }
            calibraw_ffi::ExportPublishResult::PublishedInstead { published, reason } => {
                ExportPublishResult::PublishedInstead {
                    published: published_export(published),
                    reason,
                }
            }
            calibraw_ffi::ExportPublishResult::Failed(error) => ExportPublishResult::Failed(error),
        })
    }

    fn open_camera_profile_folder(&self) -> Result<(), String> {
        calibraw_ffi::open_camera_profile_folder(&self.app)
    }

    fn take_lut_files_result(&self) -> Option<StagedFilesResult> {
        calibraw_ffi::take_lut_files_result().map(staged_files_result)
    }

    fn take_preset_files_result(&self) -> Option<StagedFilesResult> {
        calibraw_ffi::take_preset_files_result().map(staged_files_result)
    }

    fn take_watermark_image_result(&self) -> Option<StagedFilesResult> {
        calibraw_ffi::take_watermark_image_result().map(staged_files_result)
    }

    fn open_lut_files(&self) -> Result<(), String> {
        calibraw_ffi::open_lut_files(&self.app)
    }

    fn open_lut_folder_picker(&self) -> Result<(), String> {
        calibraw_ffi::open_lut_folder_picker(&self.app)
    }

    fn take_lut_folder_pick(&self) -> Option<FolderPick> {
        calibraw_ffi::take_lut_folder_pick().map(folder_pick)
    }

    fn lut_folder_source(&self, location: &str) -> Box<dyn LutFolderSource> {
        Box::new(AndroidLutFolder::new(self.app.clone(), location.to_owned()))
    }

    fn release_lut_folder(&self, location: &str) -> Result<(), String> {
        calibraw_ffi::release_lut_folder(&self.app, location)
    }

    fn open_preset_files(&self) -> Result<(), String> {
        calibraw_ffi::open_preset_files(&self.app)
    }

    fn open_watermark_image(&self) -> Result<(), String> {
        calibraw_ffi::open_watermark_image(&self.app)
    }

    fn take_effect_graphic_result(&self) -> Option<StagedFilesResult> {
        calibraw_ffi::take_effect_graphic_result().map(staged_files_result)
    }

    fn open_effect_image(&self) -> Result<(), String> {
        calibraw_ffi::open_effect_image(&self.app)
    }

    fn open_font_file(&self) -> Result<(), String> {
        calibraw_ffi::open_font_file(&self.app)
    }

    fn take_edit_package_result(&self) -> Option<StagedFilesResult> {
        calibraw_ffi::take_edit_package_result().map(staged_files_result)
    }

    fn open_edit_package(&self) -> Result<(), String> {
        calibraw_ffi::open_edit_package(&self.app)
    }

    fn save_document(
        &self,
        path: &Path,
        display_name: &str,
        mime_type: &str,
    ) -> Result<(), String> {
        calibraw_ffi::save_document(&self.app, path, display_name, mime_type)
    }

    fn take_document_save_result(&self) -> Option<DocumentSaveResult> {
        calibraw_ffi::take_document_save_result().map(|result| match result {
            calibraw_ffi::DocumentSaveResult::Saved(location) => {
                DocumentSaveResult::Saved(location)
            }
            calibraw_ffi::DocumentSaveResult::Cancelled => DocumentSaveResult::Cancelled,
            calibraw_ffi::DocumentSaveResult::Failed(error) => DocumentSaveResult::Failed(error),
        })
    }

    fn remove_camera_profile_mirror(&self, path: &Path) -> Result<(), String> {
        calibraw_ffi::remove_camera_profile_mirror(&self.app, path)
    }

    fn scavenge_camera_profile_mirrors(&self, active_mirror: Option<&Path>) -> Result<(), String> {
        calibraw_ffi::scavenge_camera_profile_mirrors(&self.app, active_mirror)
    }

    fn clear_camera_profile_folder_picker_location(&self) -> Result<(), String> {
        calibraw_ffi::clear_camera_profile_folder_picker_location(&self.app)
    }

    fn library_location(&self) -> Result<String, String> {
        calibraw_ffi::library_location(&self.app)
    }

    fn list_library_documents(
        &self,
        include_subfolders: bool,
    ) -> Result<Vec<LibraryDocument>, String> {
        calibraw_ffi::list_library_documents(&self.app, include_subfolders).map(|documents| {
            documents
                .into_iter()
                .map(|document| LibraryDocument {
                    copy: document.copy,
                    uri: document.uri,
                    display_name: document.display_name,
                    display_path: document.display_path,
                    bytes: document.bytes,
                    modified_seconds: document.modified_seconds,
                    sidecar: document
                        .sidecar
                        .map_or(ListedSidecar::Absent, ListedSidecar::Present),
                    xmp_sidecars: Some(document.xmp_sidecars),
                    subfolder: document.subfolder,
                })
                .collect()
        })
    }

    fn list_library_folders(&self) -> Result<Vec<LibraryFolder>, String> {
        calibraw_ffi::list_library_folders(&self.app).map(library_folders)
    }

    fn list_folder_tree(&self, key: &str) -> Result<Vec<LibraryFolder>, String> {
        calibraw_ffi::list_folder_tree(&self.app, key).map(library_folders)
    }

    fn select_library_folder(&self, relative_path: &str) -> Result<(), String> {
        calibraw_ffi::select_library_folder(&self.app, relative_path)
    }

    fn open_link_folder_picker(&self) -> Result<(), String> {
        calibraw_ffi::open_link_folder_picker(&self.app)
    }

    fn take_link_folder_result(&self) -> Option<LinkFolderResult> {
        calibraw_ffi::take_link_folder_result().map(|result| match result {
            calibraw_ffi::LinkFolderResult::Linked { key } => LinkFolderResult::Linked { key },
            calibraw_ffi::LinkFolderResult::Cancelled => LinkFolderResult::Cancelled,
            calibraw_ffi::LinkFolderResult::Failed(error) => LinkFolderResult::Failed(error),
        })
    }

    fn list_linked_folders(&self) -> Result<Vec<LinkedFolder>, String> {
        calibraw_ffi::list_linked_folders(&self.app).map(|folders| {
            folders
                .into_iter()
                .map(|folder| LinkedFolder {
                    key: folder.key,
                    label: folder.label,
                })
                .collect()
        })
    }

    fn unlink_folder(&self, key: &str) -> Result<(), String> {
        calibraw_ffi::unlink_folder(&self.app, key)
    }

    fn select_library_root(&self, key: &str) -> Result<(), String> {
        calibraw_ffi::select_library_root(&self.app, key)
    }

    fn take_library_changed(&self) -> bool {
        calibraw_ffi::take_library_changed()
    }

    fn create_library_folder(&self, parent_path: &str, name: &str) -> Result<String, String> {
        calibraw_ffi::create_library_folder(&self.app, parent_path, name)
    }

    fn materialize_library_document(
        &self,
        raw_uri: &str,
        display_name: &str,
    ) -> Result<PathBuf, String> {
        calibraw_ffi::materialize_library_document(&self.app, raw_uri, display_name)
    }

    fn open_library_document(&self, uri: &str, display_name: &str) -> Result<(), String> {
        calibraw_ffi::open_library_document(&self.app, uri, display_name)
    }

    fn import_local_library_document(
        &self,
        raw_path: &Path,
        display_name: &str,
    ) -> Result<ImportedLibraryDocument, String> {
        calibraw_ffi::import_local_library_document(&self.app, raw_path, display_name).map(
            |document| ImportedLibraryDocument {
                uri: document.uri,
                display_name: document.display_name,
            },
        )
    }

    fn delete_imported_library_document(
        &self,
        raw_uri: &str,
        display_name: &str,
    ) -> Result<(), String> {
        calibraw_ffi::delete_imported_library_document(&self.app, raw_uri, display_name)
    }

    fn rename_library_document(
        &self,
        raw_uri: &str,
        display_name: &str,
        requested_name: &str,
    ) -> Result<String, String> {
        calibraw_ffi::rename_library_document(&self.app, raw_uri, display_name, requested_name)
    }

    fn delete_library_document(&self, raw_uri: &str, display_name: &str) -> Result<(), String> {
        calibraw_ffi::delete_library_document(&self.app, raw_uri, display_name)
    }

    fn create_virtual_copy(&self, source: &LibraryPhoto) -> Result<LibraryPhoto, String> {
        calibraw_ffi::create_virtual_copy(&self.app, source)
    }

    fn delete_virtual_copy(
        &self,
        raw_uri: &str,
        display_name: &str,
        copy: VirtualCopy,
    ) -> Result<(), String> {
        let photo = LibraryPhoto {
            raw_uri: raw_uri.to_owned(),
            display_name: display_name.to_owned(),
            copy: Some(copy),
        };
        calibraw_ffi::remove_raw_sidecar(&self.app, &photo)
    }

    fn load_sidecar(&self, photo: &LibraryPhoto) -> Result<Option<LoadedSidecar>, SidecarError> {
        calibraw_ffi::load_android(&self.app, photo)
    }

    fn load_sidecar_metadata(
        &self,
        photo: &LibraryPhoto,
    ) -> Result<Option<SidecarMetadata>, SidecarError> {
        calibraw_ffi::load_android_sidecar_metadata(&self.app, photo)
    }

    fn load_replaced_sidecar(
        &self,
        photo: &LibraryPhoto,
    ) -> Result<Option<ReplacedSidecar>, SidecarError> {
        calibraw_ffi::load_android_replaced_sidecar(&self.app, photo)
    }

    fn resolve_photo_review(
        &self,
        photo: &LibraryPhoto,
        sidecar_review: Option<PhotoReview>,
        file: Option<&Path>,
    ) -> PhotoReview {
        calibraw_ffi::resolve_android_review(&self.app, photo, sidecar_review, file)
    }

    fn read_xmp_review(
        &self,
        raw_uri: &str,
        display_name: &str,
        preferred: XmpSidecarName,
        listed: Option<XmpSidecarStamps>,
    ) -> XmpReview {
        calibraw_ffi::read_android_xmp_review(&self.app, raw_uri, display_name, preferred, listed)
    }

    fn save_xmp_review(
        &self,
        photo: &LibraryPhoto,
        review: PhotoReview,
    ) -> Result<(), SidecarError> {
        calibraw_ffi::save_android_xmp_review(&self.app, photo, review)
    }

    fn save_sidecar(
        &self,
        photo: &LibraryPhoto,
        edits: EditState,
    ) -> Result<SavedSidecar, SidecarError> {
        calibraw_ffi::save_android(&self.app, photo, edits)
    }

    fn save_sidecar_with_review_and_editing_time(
        &self,
        photo: &LibraryPhoto,
        edits: EditState,
        review: PhotoReview,
        editing_time_ms: u64,
        start: SidecarStart,
        open: Option<&OpenPhoto>,
    ) -> Result<SavedSidecar, SidecarError> {
        calibraw_ffi::save_android_with_review_and_editing_time(
            &self.app,
            photo,
            edits,
            review,
            editing_time_ms,
            start,
            open,
        )
    }

    fn reset_adjustments(
        &self,
        photo: &LibraryPhoto,
        editing_time_ms: Option<u64>,
        camera_match: bool,
    ) -> Result<(), String> {
        calibraw_ffi::reset_android_adjustments(&self.app, photo, editing_time_ms, camera_match)
    }

    fn restore_edits(
        &self,
        photo: &LibraryPhoto,
        edits: EditState,
        start: SidecarStart,
        editing_time_ms: Option<u64>,
    ) -> Result<(), String> {
        calibraw_ffi::restore_android_edits(&self.app, photo, edits, start, editing_time_ms)
    }

    fn materialize_raw_sidecar(&self, photo: &LibraryPhoto) -> Result<Option<PathBuf>, String> {
        calibraw_ffi::materialize_raw_sidecar(&self.app, photo)
    }

    fn ai_denoise_result_path(&self, photo: &LibraryPhoto) -> Result<PathBuf, String> {
        calibraw_ffi::ai_denoise_result_path(&self.app, photo)
    }

    fn people_analysis_path(&self, photo: &LibraryPhoto) -> Result<PathBuf, String> {
        calibraw_ffi::people_analysis_path(&self.app, photo)
    }

    fn fetch_photo_companion(
        &self,
        photo: &LibraryPhoto,
        companion: PhotoCompanion,
    ) -> Result<(), String> {
        calibraw_ffi::fetch_photo_companion(&self.app, photo, companion)
    }

    fn publish_photo_companion(
        &self,
        photo: &LibraryPhoto,
        companion: PhotoCompanion,
    ) -> Result<(), String> {
        calibraw_ffi::publish_photo_companion(&self.app, photo, companion)
    }

    fn photo_companion_exists(
        &self,
        photo: &LibraryPhoto,
        companion: PhotoCompanion,
    ) -> Result<bool, String> {
        calibraw_ffi::photo_companion_exists(&self.app, photo, companion)
    }

    fn library_folder_cache_path(&self, linked_folder: &str, folder: &str) -> Option<PathBuf> {
        calibraw_ffi::library_folder_cache_path(&self.app, linked_folder, folder)
            .map_err(|error| log::warn!("{error}"))
            .ok()
    }

    fn load_cached_library_preview(
        &self,
        uri: &str,
        display_name: &str,
        bytes: u64,
        modified_seconds: u64,
        maximum_edge: u32,
    ) -> Result<Option<RawThumbnail>, String> {
        calibraw_ffi::load_cached_library_preview(
            &self.app,
            uri,
            display_name,
            bytes,
            modified_seconds,
            maximum_edge,
        )
    }

    fn extract_library_preview(
        &self,
        uri: &str,
        display_name: &str,
        bytes: u64,
        modified_seconds: u64,
        maximum_edge: u32,
        read_display_metadata: bool,
    ) -> Result<(RawThumbnail, Option<RawDisplayMetadata>), String> {
        calibraw_ffi::extract_library_preview(
            &self.app,
            uri,
            display_name,
            bytes,
            modified_seconds,
            maximum_edge,
            read_display_metadata,
        )
    }

    fn load_library_display_metadata(
        &self,
        uri: &str,
        display_name: &str,
    ) -> Result<RawDisplayMetadata, String> {
        calibraw_ffi::load_library_display_metadata(&self.app, uri, display_name)
    }

    fn sidecar_write_count(&self) -> u64 {
        calibraw_ffi::sidecar_write_count()
    }

    fn sidecar_written_since(&self, photo: &LibraryPhoto, count: u64) -> bool {
        calibraw_ffi::sidecar_written_since(photo, count)
    }

    fn load_sidecar_summary(
        &self,
        photo: &LibraryPhoto,
    ) -> Result<Option<SidecarSummary>, SidecarError> {
        calibraw_ffi::load_android_sidecar_summary(&self.app, photo)
    }

    fn read_library_photo(
        &self,
        uri: &str,
        display_name: &str,
        read: &mut dyn FnMut(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        calibraw_ffi::read_library_photo(&self.app, uri, display_name, "photo", read)
    }

    fn load_sidecar_for_render(
        &self,
        photo: &LibraryPhoto,
    ) -> Result<Option<(LoadedSidecar, u64)>, SidecarError> {
        calibraw_ffi::load_android_sidecar_for_render(&self.app, photo)
    }

    fn save_rendered_developed_thumbnail(
        &self,
        photo: &LibraryPhoto,
        thumbnail: &RawThumbnail,
        render_fingerprint: u64,
    ) -> Result<bool, String> {
        calibraw_ffi::save_rendered_developed_thumbnail(
            &self.app,
            photo,
            thumbnail,
            render_fingerprint,
        )
    }

    fn load_current_developed_thumbnail(
        &self,
        photo: &LibraryPhoto,
        render_fingerprint: u64,
        maximum_edge: u32,
    ) -> Result<Option<RawThumbnail>, String> {
        calibraw_ffi::load_current_developed_thumbnail(
            &self.app,
            photo,
            render_fingerprint,
            maximum_edge,
        )
    }

    fn load_developed_thumbnail_cache(
        &self,
        photo: &LibraryPhoto,
        maximum_edge: u32,
    ) -> Result<Option<RawThumbnail>, String> {
        calibraw_ffi::load_developed_thumbnail_cache(&self.app, photo, maximum_edge)
    }

    fn save_developed_thumbnail_cache(
        &self,
        photo: &LibraryPhoto,
        thumbnail: &RawThumbnail,
    ) -> Result<(), String> {
        calibraw_ffi::save_developed_thumbnail_cache(&self.app, photo, thumbnail)
    }

    fn copy_library_developed_thumbnail_cache(
        &self,
        source: &LibraryPhoto,
        destination_uri: &str,
    ) -> Result<(), String> {
        calibraw_ffi::copy_library_developed_thumbnail_cache(&self.app, source, destination_uri)
    }

    fn load_focus_crop(
        &self,
        uri: &str,
        bytes: u64,
        modified_seconds: u64,
    ) -> Result<Option<FocusCrop>, String> {
        calibraw_ffi::load_library_focus_crop(&self.app, uri, bytes, modified_seconds)
    }

    fn save_focus_crop(
        &self,
        uri: &str,
        bytes: u64,
        modified_seconds: u64,
        crop: &FocusCrop,
    ) -> Result<(), String> {
        calibraw_ffi::save_library_focus_crop(&self.app, uri, bytes, modified_seconds, crop)
    }

    fn clear_thumbnail_cache(&self) -> Result<(), String> {
        calibraw_ffi::clear_thumbnail_cache(&self.app)
    }

    fn thumbnail_cache_size_bytes(&self) -> Result<u64, String> {
        calibraw_ffi::thumbnail_cache_size_bytes(&self.app)
    }

    fn prepare_direct_export(
        &self,
        display_name: &str,
        mime_type: &str,
    ) -> Result<Option<(PathBuf, std::fs::File)>, String> {
        calibraw_ffi::prepare_direct_export(&self.app, display_name, mime_type)
    }

    fn finalize_direct_export(&self, path: &Path) -> Result<PublishedExport, String> {
        calibraw_ffi::finalize_direct_export(&self.app, path).map(published_export)
    }

    fn cancel_direct_export(&self, path: &Path) {
        calibraw_ffi::cancel_direct_export(&self.app, path);
    }

    fn cancel_all_direct_exports(&self) {
        calibraw_ffi::cancel_all_direct_exports(&self.app);
    }

    fn publish_image(
        &self,
        path: &Path,
        display_name: &str,
        mime_type: &str,
    ) -> Result<(), String> {
        calibraw_ffi::publish_image(&self.app, path, display_name, mime_type)
    }

    fn publish_image_to(
        &self,
        path: &Path,
        display_name: &str,
        mime_type: &str,
        folder: &PublishFolder,
    ) -> Result<(), String> {
        match folder {
            PublishFolder::MediaStore => self.publish_image(path, display_name, mime_type),
            PublishFolder::BesidePhoto {
                photo_uri,
                photo_name,
            } => calibraw_ffi::publish_image_beside_photo(
                &self.app,
                path,
                display_name,
                mime_type,
                photo_uri,
                photo_name,
            ),
            PublishFolder::Picked(folder) => calibraw_ffi::publish_image_to_folder(
                &self.app,
                path,
                display_name,
                mime_type,
                &folder.tree_uri,
                &folder.label,
            ),
        }
    }

    fn open_export_folder_picker(&self) -> Result<(), String> {
        calibraw_ffi::open_export_folder_picker(&self.app)
    }

    fn take_export_folder_pick(&self) -> Option<FolderPick> {
        calibraw_ffi::take_export_folder_pick().map(folder_pick)
    }

    fn photo_folder_access(&self, uri: &str, display_name: &str) -> PhotoFolderAccess {
        // The codes of `StorageManager.photoFolderAccess`.
        match calibraw_ffi::photo_folder_access(&self.app, uri, display_name) {
            Ok(0) => PhotoFolderAccess::Writable,
            Ok(1) => PhotoFolderAccess::InAppLibrary,
            Ok(2) => PhotoFolderAccess::NotLinked,
            Ok(code) => {
                log::warn!("unknown photo folder access code {code}");
                PhotoFolderAccess::NotLinked
            }
            Err(error) => {
                log::warn!("{error}");
                PhotoFolderAccess::NotLinked
            }
        }
    }

    fn share_export(&self, uri: &str, mime_type: &str) -> Result<(), String> {
        calibraw_ffi::share_export(&self.app, uri, mime_type)
    }

    fn share_exports(&self, uris: &[String], mime_type: &str) -> Result<(), String> {
        calibraw_ffi::share_exports(&self.app, uris, mime_type)
    }

    fn replay_encoder_size(&self, width: u32, height: u32, fps: u32) -> (u32, u32) {
        calibraw_ffi::ReplayVideoEncoder::supported_size(&self.app, width, height, fps)
            .unwrap_or_else(|error| {
                log::warn!("{error}; keeping replay size {width}x{height}");
                (width, height)
            })
    }

    fn start_replay_encoder(
        &self,
        path: &Path,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<Box<dyn ReplayVideoEncoder>, String> {
        calibraw_ffi::ReplayVideoEncoder::start(&self.app, path, width, height, fps)
            .map(|encoder| Box::new(MediaCodecEncoder(encoder)) as Box<dyn ReplayVideoEncoder>)
    }
}

struct MediaCodecEncoder(calibraw_ffi::ReplayVideoEncoder);

impl ReplayVideoEncoder for MediaCodecEncoder {
    fn write_frames(&mut self, yuv: &[u8], count: u32) -> Result<(), String> {
        self.0.write_frames(yuv, count)
    }

    fn finish(self: Box<Self>) -> Result<(), String> {
        self.0.finish()
    }
}

fn library_folders(folders: Vec<calibraw_ffi::LibraryFolder>) -> Vec<LibraryFolder> {
    folders
        .into_iter()
        .map(|folder| LibraryFolder {
            path: folder.path,
            name: folder.name,
        })
        .collect()
}

fn folder_pick(pick: calibraw_ffi::FolderPick) -> FolderPick {
    match pick {
        calibraw_ffi::FolderPick::Picked { tree_uri, label } => {
            FolderPick::Picked(PickedFolder { tree_uri, label })
        }
        calibraw_ffi::FolderPick::Cancelled => FolderPick::Cancelled,
        calibraw_ffi::FolderPick::Failed(error) => FolderPick::Failed(error),
    }
}

fn staged_files_result(result: calibraw_ffi::StagedFilesResult) -> StagedFilesResult {
    match result {
        calibraw_ffi::StagedFilesResult::Staged { folder, left_out } => {
            StagedFilesResult::Staged { folder, left_out }
        }
        calibraw_ffi::StagedFilesResult::Cancelled => StagedFilesResult::Cancelled,
        calibraw_ffi::StagedFilesResult::Failed(error) => StagedFilesResult::Failed(error),
    }
}

fn picker_result(result: calibraw_ffi::PickerResult) -> PickerResult {
    match result {
        calibraw_ffi::PickerResult::Picked(document) => PickerResult::Picked(PickedDocument {
            path: document.path,
            display_name: document.display_name,
            library_uri: document.library_uri,
            delete_after_decode: document.delete_after_decode,
            raw_fd_guard: document.raw_fd_guard,
        }),
        calibraw_ffi::PickerResult::BatchImported {
            imported,
            failed,
            errors,
        } => PickerResult::BatchImported {
            imported,
            failed,
            errors,
        },
        calibraw_ffi::PickerResult::Cancelled => PickerResult::Cancelled,
        calibraw_ffi::PickerResult::Failed(error) => PickerResult::Failed(error),
    }
}

fn published_export(export: calibraw_ffi::PublishedExport) -> PublishedExport {
    PublishedExport {
        location: export.location,
        uri: export.uri,
    }
}
