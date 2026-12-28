/// What the device offers. Views and handlers branch on these instead of
/// naming an operating system, so every branch compiles and can be tested on
/// any host.
///
/// [`PlatformCaps::CURRENT`] describes the build target; tests use
/// [`PlatformCaps::DESKTOP`] or [`PlatformCaps::ANDROID`] to exercise the other
/// platform's paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlatformCaps {
    pub(crate) form_factor: FormFactor,
    pub(crate) storage: StorageKind,
    pub(crate) memory: MemoryClass,
    /// Long tasks go on in a service while the app is not visible, with a
    /// notification of their progress (`app::task_service`). In the app they
    /// hold the UI in a dialog.
    pub(crate) tasks_run_in_service: bool,
    /// The person chooses the ONNX Runtime (automatic download or a manual
    /// library). Elsewhere the runtime is built into the app.
    pub(crate) configurable_ai_runtime: bool,
    /// Whether AI may run on the GPU, and how the person decides.
    pub(crate) gpu_ai: GpuAi,
    pub(crate) video_encoder: VideoEncoder,
    /// The app can start itself again, so a lost GPU device ends in a
    /// native notice and a restart.
    pub(crate) can_restart: bool,
    /// The person can link folders of their own, whose photos are worked on
    /// where they are, beside the media library.
    pub(crate) linked_folders: bool,
    /// A folder of LUTs can be linked and its files used where they are
    /// (`app::luts`).
    pub(crate) lut_folder: bool,
    /// The library renders the saved edits of photos whose thumbnail does not
    /// show them yet, once their previews have loaded.
    pub(crate) edited_thumbnails: bool,
    /// Ratings can be read from and saved to XMP: the photo's own and the
    /// XMP sidecars other photo apps keep beside it.
    pub(crate) xmp_reviews: bool,
    /// A photo can have virtual copies ([`crate::sidecar::VirtualCopy`]).
    pub(crate) virtual_copies: bool,
    /// An edit can be saved as an edit file anywhere the person chooses and
    /// imported from one (`app::edit_package`).
    pub(crate) edit_files: bool,
    /// Preset files can be picked and imported (`app::presets`).
    pub(crate) preset_import: bool,
    /// Touch slides explain what the effect picker offers (`ui::guide::slides`).
    /// A desktop, whose popups do, would need a view of its own for them.
    pub(crate) picker_slides: bool,
}

/// How the person works with the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormFactor {
    /// Resizable windows, pointer and keyboard: menus, hover, shortcuts and
    /// resizable panels.
    Desktop,
    /// One full-screen touch surface with system bars and a back gesture.
    Mobile,
}

/// Where photos and their edits live.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StorageKind {
    /// Folders on a file system the app reads and writes by path, with edit
    /// sidecars beside the photos and native file dialogs.
    Folders,
    /// The app's media library, reached through content URIs; imports,
    /// exports and sidecars go through the platform bridge.
    MediaLibrary,
}

/// How AI comes to run on the GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GpuAi {
    /// A setting, on by default.
    Setting,
    /// An experimental setting, off by default and offered only on devices
    /// with the GPU and memory for it (`calibraw_ai::gpu_ai_supported`).
    Experimental,
    /// Never: the built-in runtime has no GPU provider in use.
    Unavailable,
}

/// What encodes the Edit Replay video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VideoEncoder {
    /// An FFmpeg program with libx264, found on `PATH` or through
    /// `CALIBRAW_FFMPEG`.
    Ffmpeg,
    /// The platform's own codec, through [`super::Platform::start_replay_encoder`].
    Platform,
}

/// How much memory the app can count on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemoryClass {
    /// A desktop computer: caches and worker pools sized from installed
    /// memory and cores.
    Standard,
    /// A phone or tablet, where memory is shared with the GPU and the system
    /// ends apps under pressure: small fixed caches and pools.
    Constrained,
}

impl PlatformCaps {
    pub(crate) const DESKTOP: Self = Self {
        form_factor: FormFactor::Desktop,
        storage: StorageKind::Folders,
        memory: MemoryClass::Standard,
        tasks_run_in_service: false,
        configurable_ai_runtime: true,
        gpu_ai: GpuAi::Setting,
        video_encoder: VideoEncoder::Ffmpeg,
        can_restart: true,
        linked_folders: false,
        lut_folder: true,
        edited_thumbnails: true,
        xmp_reviews: true,
        virtual_copies: true,
        edit_files: true,
        preset_import: true,
        picker_slides: false,
    };

    pub(crate) const ANDROID: Self = Self {
        form_factor: FormFactor::Mobile,
        storage: StorageKind::MediaLibrary,
        memory: MemoryClass::Constrained,
        tasks_run_in_service: true,
        configurable_ai_runtime: false,
        gpu_ai: GpuAi::Experimental,
        video_encoder: VideoEncoder::Platform,
        can_restart: true,
        linked_folders: true,
        lut_folder: true,
        edited_thumbnails: true,
        xmp_reviews: true,
        virtual_copies: true,
        edit_files: true,
        preset_import: true,
        picker_slides: true,
    };

    #[cfg(target_os = "ios")]
    pub(crate) const IOS: Self = Self {
        form_factor: FormFactor::Mobile,
        storage: StorageKind::MediaLibrary,
        memory: MemoryClass::Constrained,
        tasks_run_in_service: false,
        configurable_ai_runtime: false,
        gpu_ai: GpuAi::Unavailable,
        video_encoder: VideoEncoder::Platform,
        can_restart: false,
        linked_folders: false,
        lut_folder: false,
        edited_thumbnails: false,
        xmp_reviews: false,
        virtual_copies: false,
        edit_files: false,
        preset_import: false,
        picker_slides: false,
    };

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) const CURRENT: Self = Self::DESKTOP;
    #[cfg(target_os = "android")]
    pub(crate) const CURRENT: Self = Self::ANDROID;
    #[cfg(target_os = "ios")]
    pub(crate) const CURRENT: Self = Self::IOS;

    pub(crate) const fn is_desktop(self) -> bool {
        matches!(self.form_factor, FormFactor::Desktop)
    }

    pub(crate) const fn is_mobile(self) -> bool {
        matches!(self.form_factor, FormFactor::Mobile)
    }

    pub(crate) const fn has_folders(self) -> bool {
        matches!(self.storage, StorageKind::Folders)
    }

    pub(crate) const fn has_media_library(self) -> bool {
        matches!(self.storage, StorageKind::MediaLibrary)
    }

    pub(crate) const fn constrained_memory(self) -> bool {
        matches!(self.memory, MemoryClass::Constrained)
    }

    /// Whether the preview can be rendered from the whole native photo while
    /// idle: it takes a graph of the photo's size for a few seconds, which
    /// only a device with its own GPU memory has.
    pub(crate) const fn full_resolution_preview(self) -> bool {
        !self.constrained_memory()
    }
}
