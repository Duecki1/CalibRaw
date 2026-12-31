//! Platform differences of the UI, decided once.
//!
//! - [`PlatformCaps`]: what the device offers. Views and handlers branch on
//!   these values, so every branch compiles, and can be tested, on every host.
//! - [`Platform`]: the operating-system services behind actions (the Android
//!   bridge, its pickers, media library, publishing and notifications).
//!   Handlers reach it through `CalibRawApp::platform`; tests use
//!   `fake::FakePlatform`.
//! - Desktop services without state: native file dialogs, the trash, the
//!   Flatpak portal and per-OS folders.
//!
//! This is the only module of `calibraw-ui` that names a `target_os`
//! (`cargo xtask arch-check` enforces it).

// Each target runs one backend, which builds only its own capabilities.
#[allow(dead_code, reason = "the other backend's capabilities are unused")]
mod caps;
pub(crate) mod discord;
mod files;
mod fonts;
// Android reports the D-pad as arrow keys, and iOS no controller at all.
#[allow(dead_code, reason = "a backend reports only some controls")]
mod gamepad;
mod graphics;
mod keyboard_layout;
mod locale;
mod service;

#[cfg(target_os = "android")]
mod android;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop;
#[cfg(test)]
pub(crate) mod fake;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "ios")]
mod ios_library;

pub(crate) use caps::{GpuAi, MemoryClass, PlatformCaps, StorageKind, VideoEncoder};
pub(crate) use files::{
    camera_profile_search_locations, detected_camera_profile_folder, is_flatpak, is_on_hard_drive,
    is_onnx_runtime_library_name, trash, trash_name, FileDialog, ONNX_RUNTIME_IS_DLL,
    PRIMARY_MODIFIER_NAME,
};
pub(crate) use fonts::{chinese_font, hindi_font, SystemFont};
pub(crate) use gamepad::{GamepadButton, GamepadInput, GamepadStick};
pub(crate) use graphics::{PROCESSING_DRIVER_INSTALL_HINT, PROCESSING_GRAPHICS_API};
pub(crate) use keyboard_layout::KeyboardLayout;
pub(crate) use locale::preferred_languages;
pub(crate) use service::{
    CameraProfileFolderResult, DocumentSaveResult, EditInSupport, ExportPublishResult, FolderPick,
    ImportProgress, ImportedLibraryDocument, LibraryDocument, LibraryFolder, LinkFolderResult,
    LinkedFolder, ListedSidecar, OpenRequest, PhotoFolderAccess, PickedFolder, PickerResult,
    Platform, PublishFolder, PublishedExport, ReplayVideoEncoder, SoftKeyboard, StagedFilesResult,
    TaskNotification, TaskOutcome,
};

#[cfg(target_os = "android")]
pub(crate) use android::main;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) use desktop::main;
#[cfg(target_os = "ios")]
pub(crate) use ios::main;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) use desktop::save_window_out_of_full_screen;

/// Phones save no window between launches.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn save_window_out_of_full_screen(
    _storage: &mut dyn eframe::Storage,
    _maximized: bool,
    _size: Option<eframe::egui::Vec2>,
) {
}
