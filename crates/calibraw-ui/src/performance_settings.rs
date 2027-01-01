use crate::app::FrameStyle;
use crate::edit_in::{EditInFormat, ExternalEditor};
use crate::export_folders::{EditInFolder, ExportFolder, PublishedExportLocation};
use crate::pipeline::{
    CameraProfileMode, Carousel, ExportBitDepth, ExportFormat, ExportResizeMode, ExportSettings,
    FrameColor, OutputColorSpace, OutputRatio, WatermarkAnchor, WatermarkOpacity,
    WatermarkPlacement,
};
use crate::platform::PlatformCaps;
use crate::services::replay::ReplayDetail;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

// Bump when a public settings change needs migration; see `sanitized`.
// Version 5 dropped the automatic runtime choice (`onnx_runtime_kind` and
// `onnx_runtime_kind_chosen`), which unknown fields leave to be ignored.
// Version 6 moved the Preview quality tiers of memory-constrained devices;
// version 7 moved the Calibration card above Lens Corrections; version 8 saved
// the watermark's offset from its anchor in place of its margin; version 9
// added the text watermark, the default kind; version 10 added automatic HDD
// mode. See `sanitized`.
const SETTINGS_VERSION: u32 = 10;
const DEFAULT_PRESET_AMOUNT: f32 = 1.0;
/// The desktop decoded-RAW cache default before version 2 raised it, so that
/// Develop can prefetch both neighbours of the open photo.
///
/// migration: remove in v2.0.0, with the version 2 step in `sanitized`.
const DESKTOP_RAW_CACHE_FILES_BEFORE_V2: usize = 2;
/// The Develop card order before version 7, which ended with Lens Corrections
/// and Calibration.
///
/// migration: remove in v2.0.0, with the version 7 step in `sanitized`.
const DEVELOP_CARD_ORDER_BEFORE_V7: [crate::app::DevelopCard; 11] = [
    crate::app::DevelopCard::CameraProfile,
    crate::app::DevelopCard::Light,
    crate::app::DevelopCard::ToneCurve,
    crate::app::DevelopCard::Lut,
    crate::app::DevelopCard::Color,
    crate::app::DevelopCard::ColorGrading,
    crate::app::DevelopCard::Detail,
    crate::app::DevelopCard::Effects,
    crate::app::DevelopCard::ColorMixer,
    crate::app::DevelopCard::LensCorrections,
    crate::app::DevelopCard::Calibration,
];
const MAX_SETTINGS_BYTES: u64 = 64 * 1024;

/// A folder pinned to the top of the library's folder list.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PinnedFolder {
    /// A folder on the file system, and the top-level folder open when it was
    /// pinned, whose tree shows it.
    Local { root: PathBuf, path: PathBuf },
    /// The folder `path` of the linked folder with the key `root`, or of the
    /// media library for an empty key. An empty path is a linked folder itself.
    Media { root: String, path: String },
}

impl PinnedFolder {
    /// `path` below `root`, unless a settings file, which is text, cannot hold it.
    pub(crate) fn local(root: &Path, path: &Path) -> Option<Self> {
        let folder = Self::Local {
            root: root.to_path_buf(),
            path: path.to_path_buf(),
        };
        folder.bytes().is_some().then_some(folder)
    }

    /// `None` for the top of the media library, which always leads the list.
    pub(crate) fn media(root: &str, path: &str) -> Option<Self> {
        (!root.is_empty() || !path.is_empty()).then(|| Self::Media {
            root: root.to_owned(),
            path: path.to_owned(),
        })
    }

    /// Whether both are the same folder, whichever top-level folder a local one
    /// was pinned under.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local { path, .. }, Self::Local { path: other, .. }) => path == other,
            _ => self == other,
        }
    }

    /// The length of its paths; `None` where one is not text.
    pub(crate) fn bytes(&self) -> Option<usize> {
        match self {
            Self::Local { root, path } => Some(root.to_str()?.len() + path.to_str()?.len()),
            Self::Media { root, path } => Some(root.len() + path.len()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MaskListPlacement {
    #[default]
    Floating,
    Docked,
}

/// The corner of the docked arrangement's canvas the floating mask list and
/// the side strip sit in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MaskListCorner {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

impl MaskListCorner {
    pub(crate) fn is_left(self) -> bool {
        matches!(self, Self::TopLeft | Self::BottomLeft)
    }

    pub(crate) fn is_top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopRight)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MaskOverlayTint {
    #[default]
    Auto,
    Red,
    Green,
    Blue,
    Yellow,
    White,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PerformanceSettings {
    pub develop_histogram_open: bool,
    pub mask_list_placement: MaskListPlacement,
    /// The docked arrangement's mask list is collapsed into the side strip,
    /// in the list's corner, wherever it is placed expanded. Android starts
    /// collapsed; only its tablets dock the list.
    pub mask_list_collapsed: bool,
    /// The canvas corner the floating mask list and side strip sit in.
    /// Missing in files written before it existed: the top right, where they
    /// always were.
    #[serde(deserialize_with = "lenient")]
    pub mask_list_corner: MaskListCorner,
    pub mask_overlay_tint: MaskOverlayTint,
    /// Draw the histogram over the preview.
    pub develop_histogram_overlay: bool,
    /// Draw the tone curve over the preview in the portrait layout.
    pub tone_curve_overlay_vertical: bool,
    /// Draw the tone curve over the preview in the sidebar layout.
    pub tone_curve_overlay_sidebar: bool,
    pub app_usage_ms: u64,
    pub version: u32,
    pub raw_cache_files: usize,
    /// The manual thumbnail worker limit, used while `thumbnail_workers_automatic` is off.
    pub thumbnail_workers: usize,
    /// Size the thumbnail worker pool from the machine's cores and memory.
    /// Missing in files written before it existed, which therefore turn it on.
    pub thumbnail_workers_automatic: bool,
    pub library_thumbnail_size: crate::ui::library::LibraryThumbnailSize,
    /// Show the library as equal square tiles.
    pub library_square_thumbnails: bool,
    /// Show the details library and filmstrip thumbnails otherwise show only
    /// under the pointer. Missing in files written before it existed, which
    /// therefore keep them on hover as they did.
    pub always_show_thumbnail_details: bool,
    /// Show the photos of the selected folder's subfolders with its own.
    pub library_include_subfolders: bool,
    /// Show the library's photos at 100% where the camera focused.
    pub library_focus_crops: bool,
    pub library_sort_order: crate::ui::library::LibrarySortOrder,
    /// Show RAW+JPEG pairs once, as the RAW.
    pub library_stack_raw_companions: bool,
    pub preview_quality: crate::app::PreviewQuality,
    /// Render the idle preview from the whole native photo; where the platform offers it.
    pub preview_full_resolution: bool,
    /// Follow control drags with a half-size preview where the GPU cannot keep
    /// up with the sharp one. Defaults on where memory is constrained.
    pub interactive_preview_fallback: bool,
    /// Show the frame rate and frame time in a strip along the bottom edge.
    pub show_performance_stats: bool,
    pub image_relative_brush_size: bool,
    pub show_develop_navigation_labels: bool,
    /// Let the photo show through Portrait's top bar and the top of its tool
    /// sheet. Missing in files written before it existed, which therefore
    /// turn it on, as it was then.
    pub portrait_transparency: bool,
    /// Change views and controls at once instead of animating them. Missing
    /// in files written before it existed, which therefore keep animating.
    pub reduce_animation: bool,
    /// How tall the Portrait tool sheet opens; always automatic on phones and
    /// tablets. Missing in files written before it existed, which therefore
    /// size it automatically as they did.
    #[serde(deserialize_with = "lenient")]
    pub develop_sheet_size: crate::ui::develop_viewport::SheetSize,
    /// How Compare shows the edit. Missing in files written before it
    /// existed, which therefore show the original in place of the edit as
    /// Compare did.
    #[serde(deserialize_with = "lenient")]
    pub compare_layout: crate::app::CompareLayout,
    /// Missing in files written before it existed: automatic.
    #[serde(deserialize_with = "lenient")]
    pub compare_orientation: crate::app::CompareOrientation,
    /// The guide over the crop. Missing in files written before it existed,
    /// which therefore show the rule of thirds as they did.
    #[serde(deserialize_with = "lenient")]
    pub crop_overlay: crate::app::CropOverlay,
    /// Which way an asymmetric crop guide faces. Missing in files written
    /// before it existed: unmirrored.
    #[serde(deserialize_with = "lenient")]
    pub crop_overlay_flip: crate::app::CropOverlayFlip,
    /// Opening a sidebar card closes the other open ones, except Mask Properties.
    /// Missing in files written before it existed, which therefore turn it on.
    pub close_other_cards: bool,
    /// Opening a group in the Presets panel closes the open one. Missing in
    /// files written before it existed, which therefore turn it on.
    pub close_other_preset_groups: bool,
    /// The Develop cards of the sidebar layout, in the order shown.
    pub develop_card_order: crate::app::DevelopCardOrder,
    /// Keyboard shortcuts changed from their defaults, by action.
    #[serde(skip_serializing_if = "crate::app::Shortcuts::is_default")]
    pub keyboard_shortcuts: crate::app::Shortcuts,
    pub export_name_template: String,
    #[serde(with = "export_format_serde")]
    pub export_format: ExportFormat,
    /// The colour space of 8- and 16-bit exports. Missing in files written
    /// before it existed, which therefore export sRGB as they did.
    #[serde(with = "export_color_space_serde")]
    pub export_color_space: OutputColorSpace,
    /// Embed the rating in exports that keep metadata.
    pub export_include_rating: bool,
    /// The quality, precision, size and metadata switch of exports. Missing
    /// in files written before it existed, which therefore take the defaults
    /// every start-up took.
    #[serde(deserialize_with = "lenient")]
    pub export_output: SavedExportOutput,
    pub export_watermark: SavedWatermark,
    pub export_carousel: SavedCarousel,
    /// Missing in files written before it existed, which therefore export
    /// without a frame as they did.
    #[serde(deserialize_with = "lenient")]
    pub export_frame: SavedFrame,
    /// Where export dialogs open, possibly the folder of the last image
    /// export; folder storage only. Missing in files written before it
    /// existed, which therefore open in the photo's folder as they did.
    #[serde(deserialize_with = "lenient")]
    pub export_folder: ExportFolder,
    /// The folder the last image export from an export dialog was saved in,
    /// which `ExportFolder::LastExport` opens; folder storage only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_export_folder: Option<PathBuf>,
    /// Where exports are published; media library with linked folders only.
    /// Missing in files written before it existed, which therefore keep
    /// exporting to Pictures/CalibRaw as they did.
    #[serde(deserialize_with = "lenient")]
    pub export_location: PublishedExportLocation,
    /// Where Edit In saves its copy, the file it renders and the editors it
    /// offers; folder storage only (`crate::edit_in`).
    /// How Edit Replay shows the edit. Missing in files
    /// written before it existed, which therefore replay as they did.
    #[serde(deserialize_with = "lenient")]
    pub edit_replay_detail: ReplayDetail,
    #[serde(deserialize_with = "lenient")]
    pub edit_in_folder: EditInFolder,
    #[serde(deserialize_with = "lenient")]
    pub edit_in_format: EditInFormat,
    #[serde(with = "export_color_space_serde")]
    pub edit_in_color_space: OutputColorSpace,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Vec::is_empty")]
    pub edit_in_editors: Vec<ExternalEditor>,
    pub ui_design: crate::appearance::UiDesign,
    /// Missing in files written before it existed, which therefore take the
    /// platform default: compact on mobile, comfortable elsewhere.
    #[serde(deserialize_with = "lenient")]
    pub ui_density: crate::appearance::UiDensity,
    pub preview_backdrop: crate::appearance::PreviewBackdrop,
    /// Missing in files written before it existed, which therefore keep
    /// 100 %; a value the platform does not offer moves to its nearest step.
    #[serde(deserialize_with = "lenient")]
    pub ui_scale: crate::appearance::UiScale,
    /// Missing in files written before it existed, which therefore follow the
    /// system; a first open starts in English and asks for another language in
    /// setup.
    pub language: crate::i18n::LanguageChoice,
    pub onboarding_completed: bool,
    /// Missing in files written before the setup step existed, so existing
    /// users are asked once.
    pub subject_mask_quality_chosen: bool,
    /// Missing in files written before the setup step offered the people-mask
    /// quality, so existing users are asked about it once where their device
    /// offers the choice; the choice itself is never reset by it.
    pub people_mask_quality_chosen: bool,
    /// Missing in files written before the setup step offered the scene-depth
    /// quality, so existing users are asked about it once where their device
    /// offers the choice; the choice itself is never reset by it.
    pub scene_depth_quality_chosen: bool,
    /// Missing in files written before the setup step offered the object-mask
    /// quality, so existing users are asked about it once where their device
    /// offers the choice; the choice itself is never reset by it.
    pub object_mask_quality_chosen: bool,
    /// Offer each screen's tutorial the first time it opens.
    pub tutorials_enabled: bool,
    /// `Tour::key`s of the tutorials already shown, including keys of
    /// tutorials other versions know.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub seen_tutorials: BTreeSet<String>,
    /// Explain a control in a popup beside it while the pointer rests on it.
    pub feature_popups_enabled: bool,
    pub auto_check_updates: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github_update_check_allowed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored_update_version: Option<String>,
    pub subject_mask_quality: calibraw_ai::models::subject::SubjectMaskQuality,
    pub people_mask_quality: calibraw_ai::models::people::PeopleMaskQuality,
    /// Missing in files written before the choice existed, which keep Low's
    /// model.
    #[serde(deserialize_with = "lenient")]
    pub sky_mask_quality: calibraw_ai::models::sky::SkyMaskQuality,
    pub object_mask_quality: calibraw_ai::models::object::ObjectMaskQuality,
    #[serde(deserialize_with = "lenient")]
    pub ai_denoise_quality: calibraw_ai::models::denoise::AiDenoiseQuality,
    #[serde(deserialize_with = "lenient")]
    pub ai_remove_quality: calibraw_ai::models::remove::RemoveQuality,
    /// The normal model that runs with the depth model.
    pub scene_depth_quality: calibraw_ai::models::depth::SceneDepthQuality,
    // The fields below are read only where the platform offers what they
    // configure; every platform writes all of them.
    /// Where GPU AI is a setting (`GpuAi::Setting`).
    pub ai_gpu_acceleration: bool,
    /// Where GPU AI is experimental (`GpuAi::Experimental`), off by default.
    /// A field of its own, as Android wrote `ai_gpu_acceleration` on before
    /// it read it.
    pub experimental_gpu_ai: bool,
    /// Where the AI runtime is configurable.
    pub onnx_runtime_mode: crate::app::OnnxRuntimeMode,
    /// Read before the window opens (`load_graphics_backend`).
    #[serde(deserialize_with = "crate::graphics_backend::deserialize_lenient")]
    pub graphics_backend: crate::graphics_backend::GraphicsBackend,
    /// Where Discord can be reached.
    pub discord_rich_presence: bool,
    /// Serialize photo file reads while the library's folder is on a hard
    /// drive; folder storage only.
    pub hdd_mode_automatic: bool,
    /// Serialize them always, used while `hdd_mode_automatic` is off.
    pub hdd_mode: bool,
    /// How ratings use XMP files; folder storage only.
    #[serde(deserialize_with = "lenient")]
    pub xmp_review_sync: crate::sidecar::xmp_review::XmpReviewSync,
    #[serde(deserialize_with = "lenient")]
    pub xmp_sidecar_name: crate::sidecar::xmp_review::XmpSidecarName,
    /// What XMP files call the color labels.
    #[serde(deserialize_with = "lenient")]
    pub xmp_label_names: crate::sidecar::xmp_review::LabelNames,
    pub camera_profile_mode: CameraProfileMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_profile_folder: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_profile_folder_label: Option<String>,
    /// The folder whose LUTs are used where they are.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub lut_folder: Option<crate::app::LutFolderSetting>,
    pub camera_profile_auto_detect: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_camera_profile: Option<PathBuf>,
    /// Apply the matched Lensfun profile when a photo without saved edits opens.
    pub automatic_lens_correction: bool,
    pub automatic_lens_geometry: bool,
    pub automatic_lens_vignetting: bool,
    /// Ask about manual correction when automatic correction finds no profile.
    pub missing_lens_profile_prompt: bool,
    /// Show a dialog when the library cannot render a photo's saved edits.
    pub edited_thumbnail_failure_dialog: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_photo_preset: Option<PathBuf>,
    /// Amount for preset hover previews and applications, 0–1 (limited when
    /// loaded). Missing in files written before it existed, which therefore
    /// use 100%.
    #[serde(
        default = "default_preset_amount",
        deserialize_with = "readable_preset_amount"
    )]
    pub preset_amount: f32,
    /// Match photos that open without a sidecar to their camera's look. On
    /// unless set to false; missing until the setup question is answered, so
    /// existing users are asked once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_match_new_photos: Option<bool>,
    pub adjustment_copy_settings: crate::sidecar::AdjustmentCopySettings,
    /// The media-library folder open last; media-library storage only.
    pub(crate) last_android_library_folder: String,
    /// The linked folder that folder is in; empty for the media library.
    pub(crate) last_android_library_root: String,
    /// The folder library's root and selected folder; folder storage only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_library_folder: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_library_selected_folder: Option<PathBuf>,
    /// The folders pinned to the top of the library's folder list. Missing in
    /// files written before folders could be pinned, which have none.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient")]
    pub(crate) pinned_library_folders: Vec<PinnedFolder>,
    /// Desktop window layout.
    pub library_folder_sidebar_open: bool,
    pub develop_filmstrip_open: bool,
    /// The docked Develop layout's left panel and its tab. Missing in files
    /// written before the panel existed, which therefore show it on History:
    /// open on desktop, and closed on tablets, where the photo needs the room
    /// (phones never dock it).
    pub develop_side_panel_open: bool,
    #[serde(deserialize_with = "lenient")]
    pub develop_side_panel_tab: crate::app::SidePanelTab,
    /// The widths the desktop's resizable panels were dragged to. Missing in
    /// files written before they were saved, and until a panel is resized.
    #[serde(
        deserialize_with = "lenient",
        skip_serializing_if = "crate::app::PanelWidths::is_empty"
    )]
    pub panel_widths: crate::app::PanelWidths,
}

/// The export settings of the File, Size and Metadata groups that the format,
/// colour space and rating switch (saved beside it) leave: what every export
/// starts from, in the Export panel and the library's export dialog.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SavedExportOutput {
    pub jpeg_quality: u8,
    #[serde(with = "export_bit_depth_serde")]
    pub bit_depth: ExportBitDepth,
    #[serde(with = "export_resize_mode_serde")]
    pub resize_mode: ExportResizeMode,
    /// The edge, width or height in pixels, for those modes.
    pub resize_pixels: u32,
    /// For the Percentage mode.
    pub resize_percentage: f32,
    pub allow_upscale: bool,
    pub keep_metadata: bool,
}

impl SavedExportOutput {
    pub(crate) fn of(settings: &ExportSettings) -> Self {
        Self {
            jpeg_quality: settings.jpeg_quality,
            bit_depth: settings.bit_depth,
            resize_mode: settings.resize_mode,
            resize_pixels: settings.edge_or_dimension,
            resize_percentage: settings.percentage,
            allow_upscale: settings.allow_upscale,
            keep_metadata: settings.keep_metadata,
        }
    }

    /// `settings` with these values, kept within the ranges the Export
    /// panel offers.
    pub(crate) fn apply_to(self, settings: ExportSettings) -> ExportSettings {
        let defaults = ExportSettings::default();
        ExportSettings {
            jpeg_quality: self.jpeg_quality.clamp(1, 100),
            bit_depth: self.bit_depth,
            resize_mode: self.resize_mode,
            edge_or_dimension: self
                .resize_pixels
                .clamp(1, crate::pipeline::MAX_EXPORT_EDGE),
            percentage: if self.resize_percentage.is_finite() {
                self.resize_percentage.clamp(1.0, 400.0)
            } else {
                defaults.percentage
            },
            allow_upscale: self.allow_upscale,
            keep_metadata: self.keep_metadata,
            ..settings
        }
    }
}

impl Default for SavedExportOutput {
    fn default() -> Self {
        Self::of(&ExportSettings::default())
    }
}

/// The export watermark's switch, kind, placement, opacity and text. The
/// image is kept beside the settings file (`app::watermark`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SavedWatermark {
    pub enabled: bool,
    /// Text or an image. Files of version 8 and earlier knew only images;
    /// `sanitized` keeps them so.
    pub kind: crate::app::WatermarkKind,
    /// The side, corner or centre the offset is measured from.
    #[serde(with = "watermark_anchor_serde")]
    pub anchor: WatermarkAnchor,
    /// Horizontal and vertical, from the anchor, in percent of the output's
    /// shorter edge (`WatermarkPlacement::offset`).
    pub offset: [f32; 2],
    /// The longer side, in percent of the output's shorter edge.
    pub size: f32,
    /// In percent. Missing in files written before it existed, which
    /// therefore draw the watermark fully opaque as they did.
    pub opacity: f32,
    /// The text watermark's font size, in percent of the output's shorter
    /// edge; `size` is the image's.
    pub text_size: f32,
    /// The text watermark, with capture-detail tokens such as `{ISO}`.
    pub text: String,
    pub font: crate::pipeline::graphics::FontId,
    /// sRGB.
    pub text_color: [f32; 3],
    /// The distance from the edges the anchor touches, in percent of the
    /// output's shorter edge, which version 7 and earlier saved in place of
    /// `offset`; `sanitized` converts it.
    ///
    /// migration: remove in v2.0.0, with the version 8 step in `sanitized`.
    #[serde(skip_serializing)]
    pub margin: Option<f32>,
}

impl Default for SavedWatermark {
    fn default() -> Self {
        let placement = WatermarkPlacement::default();
        let text = crate::app::WatermarkText::default();
        Self {
            enabled: false,
            kind: crate::app::WatermarkKind::default(),
            anchor: placement.anchor(),
            offset: placement.offset(),
            size: placement.size(),
            opacity: WatermarkOpacity::default().percent(),
            text_size: WatermarkPlacement::DEFAULT_TEXT_SIZE,
            text: text.text,
            font: text.font,
            text_color: text.color,
            margin: None,
        }
    }
}

/// The export carousel's slide count and shape. Its switch and placement belong to the open photo
/// (`app::carousel`).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SavedCarousel {
    pub slides: u8,
    /// Stored as `width:height`.
    #[serde(with = "ratio_serde")]
    pub ratio: OutputRatio,
}

impl Default for SavedCarousel {
    fn default() -> Self {
        let carousel = Carousel::default();
        Self {
            slides: carousel.slides(),
            ratio: carousel.ratio(),
        }
    }
}

/// The export frame's switch, the values of each of its styles and its
/// colour (`app::frame`). Widths are in percent of the photo's shorter edge.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SavedFrame {
    pub enabled: bool,
    #[serde(deserialize_with = "lenient")]
    pub style: FrameStyle,
    /// The even border.
    pub width: f32,
    /// The sides' borders.
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
    /// The ratio's file, stored as `width:height`.
    #[serde(with = "ratio_serde")]
    pub ratio: OutputRatio,
    /// The ratio's least border.
    pub border: f32,
    /// Where the ratio's photo sits in the height left over, 0 top to 1
    /// bottom.
    pub position: f32,
    /// sRGB, stored as `#rrggbb`.
    #[serde(with = "frame_color_serde")]
    pub color: FrameColor,
}

impl Default for SavedFrame {
    fn default() -> Self {
        let state = crate::app::FrameConfig::default();
        Self {
            enabled: false,
            style: state.style,
            width: state.width,
            top: state.sides.top,
            right: state.sides.right,
            bottom: state.sides.bottom,
            left: state.sides.left,
            ratio: state.ratio,
            border: state.border,
            position: state.position,
            color: state.color,
        }
    }
}

mod frame_color_serde {
    use super::FrameColor;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S>(color: &FrameColor, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let [red, green, blue] = color.srgb();
        serializer.serialize_str(&format!("#{red:02x}{green:02x}{blue:02x}"))
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<FrameColor, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        value
            .strip_prefix('#')
            .filter(|hex| hex.len() == 6)
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .map(|rgb| FrameColor::from_srgb([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]))
            .ok_or_else(|| serde::de::Error::custom(format!("unknown frame color `{value}`")))
    }
}

mod ratio_serde {
    use super::OutputRatio;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S>(ratio: &OutputRatio, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let (width, height) = ratio.terms();
        serializer.serialize_str(&format!("{width}:{height}"))
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<OutputRatio, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        value
            .split_once(':')
            .and_then(|(width, height)| {
                Some(OutputRatio::from_terms(
                    width.parse().ok()?,
                    height.parse().ok()?,
                ))
            })
            .ok_or_else(|| serde::de::Error::custom(format!("unknown ratio `{value}`")))
    }
}

mod watermark_anchor_serde {
    use super::WatermarkAnchor;
    use serde::{Deserialize, Deserializer, Serializer};

    /// The stored name of each anchor.
    const NAMES: [(WatermarkAnchor, &str); 9] = [
        (WatermarkAnchor::TopLeft, "top-left"),
        (WatermarkAnchor::Top, "top"),
        (WatermarkAnchor::TopRight, "top-right"),
        (WatermarkAnchor::Left, "left"),
        (WatermarkAnchor::Center, "center"),
        (WatermarkAnchor::Right, "right"),
        (WatermarkAnchor::BottomLeft, "bottom-left"),
        (WatermarkAnchor::Bottom, "bottom"),
        (WatermarkAnchor::BottomRight, "bottom-right"),
    ];

    pub(super) fn serialize<S>(anchor: &WatermarkAnchor, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let (_, name) = NAMES
            .iter()
            .find(|(candidate, _)| candidate == anchor)
            .ok_or_else(|| serde::ser::Error::custom("watermark anchor has no stored name"))?;
        serializer.serialize_str(name)
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<WatermarkAnchor, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        NAMES
            .iter()
            .find(|(_, name)| *name == value)
            .map(|(anchor, _)| *anchor)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown watermark anchor `{value}`")))
    }
}

/// Decodes a value whose unreadable form, such as a choice a newer version
/// added, falls back to its default instead of failing the whole file, which
/// `load` would replace with defaults.
fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(T::deserialize(value).unwrap_or_else(|error| {
        log::warn!("ignoring an unreadable setting: {error}");
        T::default()
    }))
}

fn default_preset_amount() -> f32 {
    DEFAULT_PRESET_AMOUNT
}

/// Decodes the preset amount without discarding the rest of a settings file
/// when this one value is unreadable.
fn readable_preset_amount<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(f32::deserialize(value).unwrap_or_else(|error| {
        log::warn!("ignoring an unreadable setting: {error}");
        DEFAULT_PRESET_AMOUNT
    }))
}

mod export_format_serde {
    use super::ExportFormat;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S>(format: &ExportFormat, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(match format {
            ExportFormat::Jpeg => "jpeg",
            ExportFormat::Png => "png",
            ExportFormat::Tiff => "tiff",
            ExportFormat::JpegXl => "jxl",
        })
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<ExportFormat, D::Error>
    where
        D: Deserializer<'de>,
    {
        match String::deserialize(deserializer)?.as_str() {
            "jpeg" => Ok(ExportFormat::Jpeg),
            "png" => Ok(ExportFormat::Png),
            "tiff" => Ok(ExportFormat::Tiff),
            "jxl" => Ok(ExportFormat::JpegXl),
            value => Err(serde::de::Error::unknown_variant(
                value,
                &["jpeg", "png", "tiff", "jxl"],
            )),
        }
    }
}

mod export_bit_depth_serde {
    use super::ExportBitDepth;
    use serde::{Deserialize, Deserializer, Serializer};

    /// The stored name of each precision.
    const NAMES: [(ExportBitDepth, &str); 3] = [
        (ExportBitDepth::Eight, "8-bit"),
        (ExportBitDepth::Sixteen, "16-bit"),
        (ExportBitDepth::Float32Linear, "32-bit-float"),
    ];

    pub(super) fn serialize<S>(depth: &ExportBitDepth, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let (_, name) = NAMES
            .iter()
            .find(|(candidate, _)| candidate == depth)
            .ok_or_else(|| serde::ser::Error::custom("export precision has no stored name"))?;
        serializer.serialize_str(name)
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<ExportBitDepth, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        NAMES
            .iter()
            .find(|(_, name)| *name == value)
            .map(|(depth, _)| *depth)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown export precision `{value}`")))
    }
}

mod export_resize_mode_serde {
    use super::ExportResizeMode;
    use serde::{Deserialize, Deserializer, Serializer};

    /// The stored name of each mode.
    const NAMES: [(ExportResizeMode, &str); 6] = [
        (ExportResizeMode::Original, "original"),
        (ExportResizeMode::LongEdge, "long-edge"),
        (ExportResizeMode::ShortEdge, "short-edge"),
        (ExportResizeMode::Width, "width"),
        (ExportResizeMode::Height, "height"),
        (ExportResizeMode::Percentage, "percentage"),
    ];

    pub(super) fn serialize<S>(mode: &ExportResizeMode, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let (_, name) = NAMES
            .iter()
            .find(|(candidate, _)| candidate == mode)
            .ok_or_else(|| serde::ser::Error::custom("export size mode has no stored name"))?;
        serializer.serialize_str(name)
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<ExportResizeMode, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        NAMES
            .iter()
            .find(|(_, name)| *name == value)
            .map(|(mode, _)| *mode)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown export size mode `{value}`")))
    }
}

mod export_color_space_serde {
    use super::OutputColorSpace;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S>(space: &OutputColorSpace, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(space.id())
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<OutputColorSpace, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        OutputColorSpace::from_id(&value).ok_or_else(|| {
            serde::de::Error::unknown_variant(
                &value,
                &["srgb", "display-p3", "adobe-rgb", "prophoto-rgb", "rec2020"],
            )
        })
    }
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self::default_for(PlatformCaps::CURRENT)
    }
}

impl PerformanceSettings {
    /// The settings a first launch starts with on a device with `caps`.
    pub(crate) fn default_for(caps: PlatformCaps) -> Self {
        Self {
            develop_histogram_open: true,
            mask_list_placement: MaskListPlacement::default(),
            mask_list_collapsed: caps.is_mobile(),
            mask_list_corner: MaskListCorner::default(),
            mask_overlay_tint: MaskOverlayTint::default(),
            develop_histogram_overlay: caps.is_mobile(),
            tone_curve_overlay_vertical: true,
            tone_curve_overlay_sidebar: false,
            app_usage_ms: 0,
            version: SETTINGS_VERSION,
            raw_cache_files: crate::app::default_raw_cache_limit(),
            thumbnail_workers: crate::ui::library::default_thumbnail_worker_count(),
            thumbnail_workers_automatic: true,
            library_thumbnail_size: crate::ui::library::LibraryThumbnailSize::default(),
            library_square_thumbnails: false,
            always_show_thumbnail_details: false,
            library_include_subfolders: false,
            library_focus_crops: false,
            library_sort_order: crate::ui::library::LibrarySortOrder::default(),
            library_stack_raw_companions: true,
            preview_quality: crate::app::PreviewQuality::default(),
            preview_full_resolution: false,
            interactive_preview_fallback: caps.constrained_memory(),
            show_performance_stats: false,
            image_relative_brush_size: false,
            show_develop_navigation_labels: true,
            portrait_transparency: true,
            reduce_animation: false,
            develop_sheet_size: crate::ui::develop_viewport::SheetSize::Auto,
            compare_layout: crate::app::CompareLayout::default(),
            compare_orientation: crate::app::CompareOrientation::default(),
            crop_overlay: crate::app::CropOverlay::default(),
            crop_overlay_flip: crate::app::CropOverlayFlip::default(),
            close_other_cards: true,
            close_other_preset_groups: true,
            develop_card_order: crate::app::DevelopCardOrder::default(),
            keyboard_shortcuts: crate::app::Shortcuts::default(),
            export_name_template: crate::export_naming::DEFAULT_EXPORT_NAME_TEMPLATE.to_owned(),
            export_format: ExportFormat::Jpeg,
            export_color_space: OutputColorSpace::Srgb,
            export_include_rating: false,
            export_output: SavedExportOutput::default(),
            export_watermark: SavedWatermark::default(),
            export_carousel: SavedCarousel::default(),
            export_frame: SavedFrame::default(),
            export_folder: ExportFolder::default(),
            last_export_folder: None,
            export_location: PublishedExportLocation::default(),
            edit_replay_detail: ReplayDetail::default(),
            edit_in_folder: EditInFolder::default(),
            edit_in_format: EditInFormat::default(),
            // The widest space a 16-bit TIFF keeps without banding, as photo
            // editors commonly hand on; the editors Edit In targets read its
            // embedded profile.
            edit_in_color_space: OutputColorSpace::ProPhotoRgb,
            edit_in_editors: Vec::new(),
            ui_design: crate::appearance::UiDesign::default(),
            ui_density: crate::appearance::UiDensity::default(),
            preview_backdrop: crate::appearance::PreviewBackdrop::default(),
            ui_scale: crate::appearance::UiScale::DEFAULT,
            // A first open shows English; `System` is only the decode default for
            // files written before the language setting existed, whose users had
            // no choice to make.
            language: crate::i18n::LanguageChoice::English,
            onboarding_completed: false,
            subject_mask_quality_chosen: false,
            people_mask_quality_chosen: false,
            scene_depth_quality_chosen: false,
            object_mask_quality_chosen: false,
            tutorials_enabled: true,
            seen_tutorials: BTreeSet::new(),
            feature_popups_enabled: true,
            auto_check_updates: true,
            github_update_check_allowed: None,
            ignored_update_version: None,
            subject_mask_quality: calibraw_ai::models::subject::SubjectMaskQuality::default(),
            people_mask_quality: calibraw_ai::models::people::PeopleMaskQuality::default(),
            sky_mask_quality: Default::default(),
            object_mask_quality: calibraw_ai::models::object::ObjectMaskQuality::default(),
            ai_denoise_quality: Default::default(),
            ai_remove_quality: Default::default(),
            scene_depth_quality: calibraw_ai::models::depth::SceneDepthQuality::default(),
            ai_gpu_acceleration: true,
            experimental_gpu_ai: false,
            onnx_runtime_mode: crate::app::OnnxRuntimeMode::default(),
            graphics_backend: crate::graphics_backend::GraphicsBackend::default(),
            discord_rich_presence: false,
            hdd_mode_automatic: true,
            hdd_mode: false,
            xmp_review_sync: crate::sidecar::xmp_review::XmpReviewSync::default(),
            xmp_sidecar_name: crate::sidecar::xmp_review::XmpSidecarName::default(),
            xmp_label_names: crate::sidecar::xmp_review::LabelNames::default(),
            camera_profile_mode: CameraProfileMode::default(),
            camera_profile_folder: None,
            camera_profile_folder_label: None,
            lut_folder: None,
            // Folder storage finds profiles in the standard folders;
            // a media library imports them instead.
            camera_profile_auto_detect: caps.has_folders(),
            last_camera_profile: None,
            automatic_lens_correction: true,
            automatic_lens_geometry: true,
            automatic_lens_vignetting: false,
            missing_lens_profile_prompt: true,
            edited_thumbnail_failure_dialog: true,
            new_photo_preset: None,
            preset_amount: DEFAULT_PRESET_AMOUNT,
            camera_match_new_photos: None,
            adjustment_copy_settings: crate::sidecar::AdjustmentCopySettings::default(),
            last_android_library_folder: String::new(),
            last_android_library_root: String::new(),
            last_library_folder: None,
            last_library_selected_folder: None,
            pinned_library_folders: Vec::new(),
            library_folder_sidebar_open: true,
            develop_filmstrip_open: true,
            develop_side_panel_open: caps.is_desktop(),
            develop_side_panel_tab: crate::app::SidePanelTab::History,
            panel_widths: crate::app::PanelWidths::default(),
        }
    }
}

/// The tier that keeps the density of a Preview quality stored before settings
/// version 6 on a memory-constrained device; elsewhere the tiers kept their
/// densities and the stored choice is kept as it is.
// migration: remove in v2.0.0. Listed in `calibraw_core`'s `migrations`.
fn preview_quality_before_v6(
    stored: crate::app::PreviewQuality,
    constrained_memory: bool,
) -> crate::app::PreviewQuality {
    use crate::app::PreviewQuality::{High, Low, Max, Medium};
    if !constrained_memory {
        return stored;
    }
    match stored {
        Low => Medium,
        Medium | High | Max => High,
    }
}

impl PerformanceSettings {
    pub(crate) fn sanitized(mut self) -> Self {
        // Version 1 is the public baseline. Apply public-version migrations here before updating
        // the stored version, then keep the value sanitization below version-agnostic.
        //
        // Version 2: every save wrote the cache size, so a stored old default is almost always
        // the default rather than a choice; move it to the new one.
        // migration: remove in v2.0.0. Listed in `calibraw_core`'s `migrations`.
        if self.version < 2
            && !PlatformCaps::CURRENT.constrained_memory()
            && self.raw_cache_files == DESKTOP_RAW_CACHE_FILES_BEFORE_V2
        {
            self.raw_cache_files = crate::app::default_raw_cache_limit();
        }
        // Version 3: automatic vignetting correction is off by default. Every save wrote the old
        // default, so it is turned off unless it was the only correction chosen.
        // migration: remove in v2.0.0. Listed in `calibraw_core`'s `migrations`.
        if self.version < 3 && self.automatic_lens_geometry {
            self.automatic_lens_vignetting = false;
        }
        // Version 4: Develop navigation labels are on by default. Every save wrote the old
        // default, so they are turned on once.
        // migration: remove in v2.0.0. Listed in `calibraw_core`'s `migrations`.
        if self.version < 4 {
            self.show_develop_navigation_labels = true;
        }
        // Version 6: a memory-constrained device's Preview quality tiers became
        // densities relative to the screen, topping out at one rendered pixel per
        // screen pixel. It never rendered the old tiers — its preview was capped
        // near 1050 pixels whatever they said — so they become the tier a new
        // install starts with, except old Low, which keeps its nominal 75% as the
        // new Medium. A computer kept the old densities (Low 75%, Medium 100%,
        // High 125%, Max 150%), so there the stored tier keeps its meaning.
        // migration: remove in v2.0.0. Listed in `calibraw_core`'s `migrations`.
        if self.version < 6 {
            self.preview_quality = preview_quality_before_v6(
                self.preview_quality,
                PlatformCaps::CURRENT.constrained_memory(),
            );
        }
        // Version 7: the Calibration card moved above Lens Corrections. Every
        // save wrote the whole order, so an order equal to the old default
        // becomes the new default.
        // migration: remove in v2.0.0. Listed in `calibraw_core`'s `migrations`.
        if self.version < 7
            && self.develop_card_order.cards() == DEVELOP_CARD_ORDER_BEFORE_V7.as_slice()
        {
            self.develop_card_order = crate::app::DevelopCardOrder::default();
        }
        // Version 8: the watermark is dragged anywhere, measured from its anchor
        // by an offset on each axis. Its margin is that offset from each edge
        // the anchor touches, so it stays where it was.
        // migration: remove in v2.0.0. Listed in `calibraw_core`'s `migrations`.
        let watermark = &mut self.export_watermark;
        if let Some(margin) = watermark.margin.take() {
            if self.version < 8 {
                watermark.offset =
                    WatermarkPlacement::with_margin(watermark.anchor, margin, watermark.size)
                        .offset();
            }
        }
        // Version 9: text watermarks, the new default. Earlier watermarks were
        // images, so they stay images; one whose image was never chosen
        // becomes text when the image is found missing (`load_saved_watermark`).
        // migration: remove in v2.0.0. Listed in `calibraw_core`'s `migrations`.
        if self.version < 9 {
            self.export_watermark.kind = crate::app::WatermarkKind::Image;
        }
        // Version 10: HDD mode follows the folder's drive by default. Whoever
        // had turned it on keeps it on.
        // migration: remove in v2.0.0. Listed in `calibraw_core`'s `migrations`.
        if self.version < 10 && self.hdd_mode {
            self.hdd_mode_automatic = false;
        }
        self.version = SETTINGS_VERSION;
        // Setup offers the default until the user has chosen; earlier builds
        // saved other defaults.
        if !self.subject_mask_quality_chosen
            || !calibraw_ai::models::subject::SubjectMaskQuality::AVAILABLE
                .contains(&self.subject_mask_quality)
        {
            self.subject_mask_quality = calibraw_ai::models::subject::SubjectMaskQuality::default();
        }
        // Settings shared from a device with more memory.
        if !calibraw_ai::models::depth::SceneDepthQuality::AVAILABLE
            .contains(&self.scene_depth_quality)
        {
            self.scene_depth_quality = calibraw_ai::models::depth::SceneDepthQuality::default();
        }
        if !calibraw_ai::models::object::ObjectMaskQuality::AVAILABLE
            .contains(&self.object_mask_quality)
        {
            self.object_mask_quality = calibraw_ai::models::object::ObjectMaskQuality::default();
        }
        if !calibraw_ai::models::remove::RemoveQuality::available()
            .contains(&self.ai_remove_quality)
        {
            self.ai_remove_quality = calibraw_ai::models::remove::RemoveQuality::default();
        }
        self.ui_scale = self.ui_scale.nearest(PlatformCaps::CURRENT);
        self.raw_cache_files = self
            .raw_cache_files
            .min(crate::app::maximum_raw_cache_limit());
        self.thumbnail_workers = self
            .thumbnail_workers
            .clamp(1, crate::ui::library::maximum_thumbnail_worker_count());
        if !self.automatic_lens_geometry && !self.automatic_lens_vignetting {
            let defaults = Self::default();
            self.automatic_lens_geometry = defaults.automatic_lens_geometry;
            self.automatic_lens_vignetting = defaults.automatic_lens_vignetting;
        }
        if self.github_update_check_allowed == Some(false) {
            self.auto_check_updates = false;
        }
        self.export_name_template =
            crate::export_naming::sanitize_template_setting(&self.export_name_template);
        self.panel_widths = self.panel_widths.sanitized();
        self
    }
}

/// The settings file's bytes, or `None` when there is none or it cannot be read.
fn read_settings_bytes(path: &Path) -> Option<Vec<u8>> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_SETTINGS_BYTES => {}
        Ok(_) => return None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            log::warn!(
                "could not inspect performance settings {}: {error}",
                path.display()
            );
            return None;
        }
    }
    std::fs::read(path)
        .map_err(|error| {
            log::warn!(
                "could not load performance settings {}: {error}",
                path.display()
            );
        })
        .ok()
}

pub(crate) fn load(path: Option<&Path>) -> PerformanceSettings {
    let Some(bytes) = path.and_then(read_settings_bytes) else {
        return PerformanceSettings::default();
    };
    match serde_json::from_slice::<PerformanceSettings>(&bytes) {
        Ok(settings) => settings.sanitized(),
        Err(error) => {
            if let Some(path) = path {
                log::warn!(
                    "could not load performance settings {}: {error}",
                    path.display()
                );
            }
            PerformanceSettings::default()
        }
    }
}

/// The saved graphics backend, read alone because the window's adapter is
/// chosen before the app loads its settings. Anything unreadable is left to
/// `load` to report and counts as Automatic.
pub(crate) fn load_graphics_backend(
    path: Option<&Path>,
) -> crate::graphics_backend::GraphicsBackend {
    #[derive(Deserialize)]
    struct GraphicsSettings {
        #[serde(
            default,
            deserialize_with = "crate::graphics_backend::deserialize_lenient"
        )]
        graphics_backend: crate::graphics_backend::GraphicsBackend,
    }
    path.and_then(read_settings_bytes)
        .and_then(|bytes| serde_json::from_slice::<GraphicsSettings>(&bytes).ok())
        .map(|settings| settings.graphics_backend)
        .unwrap_or_default()
}

pub(crate) fn save(path: Option<&Path>, settings: PerformanceSettings) -> Result<(), String> {
    let Some(path) = path else {
        return Ok(());
    };
    let settings = settings.sanitized();
    let bytes = serde_json::to_vec_pretty(&settings)
        .map_err(|error| format!("could not encode performance settings: {error}"))?;
    calibraw_core::file_ops::write_bytes_atomically(path, &bytes).map_err(|error| {
        format!(
            "could not save performance settings {}: {error}",
            path.display()
        )
    })
}
