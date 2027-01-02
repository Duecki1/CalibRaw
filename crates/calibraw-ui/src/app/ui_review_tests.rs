//! Opt-in visual review of the real app, with generated scenes and no downloads.
//!
//! From the workspace root:
//! ```text
//! CALIBRAW_UI_REVIEW_DIR=/tmp/calibraw-ui-baseline cargo test -p calibraw-ui --lib app::ui_review_tests::gpu_ui_review -- --ignored --exact --nocapture --test-threads=1
//! ```
//! Requires the normal desktop build dependencies and a working wgpu adapter
//! (a software Vulkan adapter also works); no window/display server is needed.
//! CALIBRAW_UI_REVIEW_FILTER optionally selects comma-separated substrings of
//! `theme/size/state.png`, e.g. `obsidian-blue/desktop-1280x800/presets-populated`.
//! Plain Grey Dark, the default design, is captured at every size in every
//! state. The other themes are captured only where they differ from it
//! ([`Coverage`]): designs change colours and no layout, `-compact` is the
//! compact density, `-de` shows German and `-ja` shows the Library and
//! Settings in Japanese. The `-largest` sizes run at the platform's largest
//! interface size (150 % and 120 %). Desktop sizes run with desktop
//! capabilities (`portrait-480x800` is a narrow desktop window); `phone-*`
//! and `tablet-*` sizes run with Android's, at the density the app starts
//! with (the tablets show the desktop shell with touch controls). The filter
//! selects from these captures. Reuse a directory to replace the same
//! captures, or separate baseline/after directories for manual comparison.
//! A child test process isolates config/cache without mutating this process's
//! environment, in a fixed `calibraw-ui-review` folder of the system temporary
//! directory so shown paths match between runs; one review runs at a time.
//! The parent bounds the entire capture, including GPU startup.

use super::*;
use crate::appearance::{UiDensity, UiScale};
use crate::i18n::{tr, tr_fmt, LanguageChoice};
use crate::luts::{LookLut, LutEntry, LutId};
use crate::performance_settings::{
    MaskListCorner, MaskListPlacement, MaskOverlayTint, PerformanceSettings,
};
use crate::pipeline::{
    CameraColorModel, CameraWhiteBalanceModel, CfaKind, CompactPixelMap, EffectComponent,
    EffectStyle, GlowShape, GlowStyle, LightShaftsMode, MaskCombineMode, MaskEffect, MaskNames,
};
use crate::platform::PlatformCaps;
use crate::sidecar::{
    BatchAiDenoise, BatchEdit, BatchLens, BatchRotation, ColorLabel, PhotoFile, PhotoFlag,
    PhotoReview, SidecarTarget, ToneShift,
};
use crate::ui::develop_viewport::SheetSize;
use crate::ui::library::LibraryView;
use crate::ui::photo_flight::Thumbnail;
use crate::ui::tile_map::{TileMap, TileStage};
use eframe::egui_wgpu::{RenderState, Renderer, RendererOptions, ScreenDescriptor, SurfaceConfig};
use std::process::Command;

const CHILD_ROOT: &str = "CALIBRAW_UI_REVIEW_CHILD_ROOT";
const TEST_NAME: &str = "app::ui_review_tests::gpu_ui_review";
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(600);
const GPU_TIMEOUT: Duration = Duration::from_secs(30);
const LIBRARY_TIMEOUT: Duration = Duration::from_secs(60);
const SETTLE_FRAMES: usize = 4;
/// When a preset group is tapped open, once the panel has scrolled to it.
const GROUP_TAP_FRAME: usize = 8;

/// A design, the density it is captured at (`None`: the density the
/// platform starts with), its language, its folder name and what is captured
/// in it.
struct Theme {
    design: UiDesign,
    density: Option<UiDensity>,
    language: LanguageChoice,
    name: &'static str,
    coverage: Coverage,
}

/// The sizes and states a theme is captured in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Coverage {
    /// Every state at every size that runs at 100 %.
    Full,
    /// The states of [`COLOR_CASES`], on one desktop and one phone.
    Colors,
    /// Every state in the smallest docked desktop window, where compact
    /// density has the least room.
    CompactWindow,
    /// Every state at the largest interface sizes, where the longest
    /// translation has the least room.
    LargestInterface,
    /// The Library and Settings, on one desktop and one phone.
    LibraryAndSettings,
}

/// The desktop and the phone that stand for the others in a theme with
/// partial coverage.
const REPRESENTATIVE_SIZES: [&str; 2] = ["desktop-1280x800", "phone-360x800"];

/// The states that between them show every surface, control and accent a
/// design colours.
const COLOR_CASES: [&str; 10] = [
    "presets-populated",
    "adjustments",
    "color-mixer",
    "crop",
    "export",
    "masks-populated",
    "ai-progress",
    "settings",
    "library-populated",
    "tour-edit",
];

const fn theme(design: UiDesign, name: &'static str) -> Theme {
    Theme {
        design,
        density: None,
        language: LanguageChoice::English,
        name,
        coverage: Coverage::Colors,
    }
}

const THEMES: [Theme; 9] = [
    theme(UiDesign::ObsidianBlue, "obsidian-blue"),
    theme(UiDesign::ObsidianRed, "obsidian-red"),
    Theme {
        coverage: Coverage::Full,
        ..theme(UiDesign::PlainGreyDark, "plain-grey-dark")
    },
    Theme {
        density: Some(UiDensity::Compact),
        coverage: Coverage::CompactWindow,
        ..theme(UiDesign::PlainGreyDark, "plain-grey-dark-compact")
    },
    theme(UiDesign::Porcelain, "porcelain"),
    theme(UiDesign::DaylightBlue, "daylight-blue"),
    theme(UiDesign::PlainGreyLight, "plain-grey-light"),
    Theme {
        language: LanguageChoice::German,
        coverage: Coverage::LargestInterface,
        ..theme(UiDesign::ObsidianBlue, "obsidian-blue-de")
    },
    Theme {
        language: LanguageChoice::Japanese,
        coverage: Coverage::LibraryAndSettings,
        ..theme(UiDesign::ObsidianBlue, "obsidian-blue-ja")
    },
];

/// A window size in pixels at the system's scale, the platform it stands
/// for, and whether it runs at the platform's largest interface size
/// instead of 100 %.
const SIZES: [(&str, [u32; 2], PlatformCaps, bool); 9] = [
    (
        "desktop-1280x800",
        [1280, 800],
        PlatformCaps::DESKTOP,
        false,
    ),
    ("compact-900x680", [900, 680], PlatformCaps::DESKTOP, false),
    ("portrait-480x800", [480, 800], PlatformCaps::DESKTOP, false),
    ("phone-360x800", [360, 800], PlatformCaps::ANDROID, false),
    (
        "phone-sideways-915x412",
        [915, 412],
        PlatformCaps::ANDROID,
        false,
    ),
    ("tablet-1280x800", [1280, 800], PlatformCaps::ANDROID, false),
    (
        "tablet-portrait-800x1280",
        [800, 1280],
        PlatformCaps::ANDROID,
        false,
    ),
    (
        "desktop-1280x800-largest",
        [1280, 800],
        PlatformCaps::DESKTOP,
        true,
    ),
    (
        "phone-360x800-largest",
        [360, 800],
        PlatformCaps::ANDROID,
        true,
    ),
];

/// Whether `theme` covers `case` at the size named `size_name`, which runs at
/// the largest interface size if `largest`.
fn covered(theme: &Theme, size_name: &str, largest: bool, case: &Case) -> bool {
    let representative = REPRESENTATIVE_SIZES.contains(&size_name);
    match theme.coverage {
        Coverage::Full => !largest,
        Coverage::Colors => representative && COLOR_CASES.contains(&case.name),
        Coverage::CompactWindow => size_name == "compact-900x680",
        Coverage::LargestInterface => largest,
        Coverage::LibraryAndSettings => representative && case.tab != AppTab::Develop,
    }
}

/// The interface size a size runs at.
fn interface_size(caps: PlatformCaps, largest: bool) -> UiScale {
    let steps = UiScale::steps(caps);
    match steps.last() {
        Some(&step) if largest => step,
        _ => UiScale::DEFAULT,
    }
}

/// The photo and edits a case opens.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Document {
    /// The landscape with one radial mask.
    Landscape,
    /// The landscape with several masks, components and effects, and photo
    /// effects.
    LandscapeEdited,
    /// The landscape with editable text overlays.
    TextOverlays,
    /// The landscape with editable image overlays.
    ImageOverlays,
    /// A vertical photo with the same edits as [`Self::LandscapeEdited`].
    VerticalEdited,
    /// The landscape from a monochrome sensor, with the same edits as
    /// [`Self::LandscapeEdited`]: the views without colour tools.
    MonochromeEdited,
}

const DOCUMENTS: [Document; 6] = [
    Document::Landscape,
    Document::LandscapeEdited,
    Document::TextOverlays,
    Document::ImageOverlays,
    Document::VerticalEdited,
    Document::MonochromeEdited,
];

/// What a case shows of the button that updates the AI results.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AiUpdateView {
    Closed,
    /// Opened to its text by the mouse over it.
    Hovered,
    /// The question a tap on it asks.
    Asked,
}

/// What a case prepares beyond its tab and document.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Setup {
    None,
    PresetsEmpty,
    /// The Presets panel where it folds groups, with another group tapped
    /// open, which closes the one that is open at start.
    PresetGroupOpened,
    PresetCreate,
    /// A folder of generated photos open in the library, with the filmstrip
    /// open on one of them. Folders are a desktop library feature.
    PopulatedLibrary,
    /// The populated library's Sort & filter menu tapped open on Color label.
    LibraryFilter,
    /// A labelled library photo's menu, opened by a secondary click, or on a
    /// touch device from the selection's More.
    LibraryPhotoMenu,
    /// A populated phone grid in selection mode.
    LibrarySelecting,
    /// Select by list opened from the selection's bar, with a pasted list
    /// that names four photos, one of them missing.
    LibrarySelectByList,
    /// The Batch edit dialog for the library's photos, with some changes
    /// chosen.
    LibraryBatchEdit,
    /// The merges, opened for all photos with the selection bar's Merge, or on
    /// a phone from its More.
    LibraryMergeMenu,
    /// The dialog that Long exposure opens from that menu.
    LibraryMerge,
    /// An export started from the phone grid's selection: the progress dialog
    /// shows, then the selection ends and the bottom bar comes back under it.
    LibraryExporting,
    /// The populated library's tiles showing Focus crops.
    LibraryFocusCrops,
    /// The populated library's first photo in Quick preview.
    LibraryQuickPreview,
    SettingsPage(SettingsPage),
    SettingsSearch,
    Adjustment(AdjustmentSection),
    /// The Tone Curve card with its parametric curve open and set.
    ParametricCurve,
    /// The Lens Corrections card with a profile applied and another brand
    /// tapped in its Brand list: the card lists that brand's lenses and
    /// shows none selected, and the applied profile stays the photo's.
    LensBrand,
    /// The LUT card with a linked LUT folder, one of its folders tapped open
    /// that holds the photo's LUT.
    LutFolder,
    /// The LUT card with a linked LUT folder that does not hold the photo's
    /// LUT.
    LutMissing,
    /// The Camera match card of a photo matched to an image, on its Custom
    /// image tab.
    CameraMatchImage,
    /// Phones: the top bar's ⋯ menu tapped open.
    PortraitMenu,
    /// The current panel's ⋯ menu tapped open, found by its accessible
    /// name: the panel header's, or in Portrait the top bar's.
    PanelMenu,
    /// The first mask's menu, opened by a secondary click on its row or card.
    MaskMenu,
    /// Phones: Compare tapped on, showing the original.
    CompareOn,
    /// The photo is a JPEG, which the top bar's tag names.
    RenderedPhoto,
    /// An effect waits for its scene depth, so the button that updates the AI
    /// results shows over the photo.
    AiUpdate(AiUpdateView),
    /// Compare on in a layout that shows the original beside the edit.
    Compare(crate::app::CompareLayout),
    /// The crop shows this overlay, faced this way.
    CropOverlay(crate::app::CropOverlay, crate::app::CropOverlayFlip),
    /// The Focus overlay over the turned and cropped photo.
    FocusOverlay,
    /// The photo turned by a drag outside the crop, then by one on the angle
    /// wheel that is still held at the capture.
    CropTurn,
    /// The mask column is docked beside the adjustment panel.
    MasksDocked,
    /// The desktop mask list is collapsed into the side strip.
    MasksCollapsed,
    /// The floating mask list dragged by its handle towards the canvas's
    /// bottom left, where it settles.
    MaskListMoved,
    /// The selected mask shows the 2D Light Rays controls.
    LightRays,
    Graphic(MaskEffect),
    /// The dialog that crops an Image effect's picture.
    ImageCrop,
    /// A Glow on the photo drawing star shapes, its card open with the
    /// Shape style's controls.
    GlowShape,
    /// New mask is open from the populated mask selector or desktop list.
    MaskPicker,
    /// The photo has no masks: the Masks panel offers every kind.
    MasksEmpty,
    /// Three Clone strokes, the last two selected, with Select on photo on:
    /// the stroke history, the selection's settings and its highlight.
    RetouchStrokes,
    /// A local curve takes the sheet when there is too little canvas.
    MaskCurve,
    /// The mask's Detail tab in Portrait's sheet.
    MaskDetail,
    /// Paint a stroke on the populated stack and verify thumbnail reuse.
    MaskBrush,
    /// The same stroke, still being painted at the capture.
    MaskStroke,
    /// Phones: the brush rail used as on a phone. Its mode button switches
    /// to Eraser, a drag on Size changes it, and a tap on Size opens the
    /// slider beside the rail, which the capture shows. Runs every rail
    /// widget and the slider in one frame, where egui's debug checks catch
    /// ids two of them share.
    MaskBrushRail,
    /// Phones: a brush was just added to a mask of a photo zoomed in, so the
    /// tall sheet folded. A stroke where the sheet was paints.
    MaskNewBrush,
    /// Three edits, the last undone, listed in the History panel.
    EditHistory,
    /// The same below two snapshots.
    Snapshots,
    /// The dialog that names a new snapshot.
    SnapshotName,
    /// The left panel on its Info tab.
    SidePanelInfo,
    /// What a finished export says, below a message too long to show whole.
    Announcements,
    /// An export halfway through its tiles, in the blocking progress dialog
    /// or, in a landscape desktop window, the opened toolbar indicator.
    ExportProgress,
    /// The export frame on, in its Sides style, around the preview.
    ExportFrame,
    /// A text watermark on, with the photo's capture details, over the
    /// preview.
    ExportWatermark,
    /// The Subject mask's model downloading, in the blocking progress dialog.
    AiProgress,
    /// The consent dialog for an updated subject model whose previous file is
    /// still on disk: the dialog with the most buttons.
    AiConsent,
    /// The open photo's sidecar is damaged, so its edits were not saved.
    DamagedSidecar,
    /// A batch export of a photo whose sidecar is damaged.
    UnreadableBatchEdits,
    /// A Nikon HE* photo, which CalibRaw does not decode.
    FormatNotSupported,
    /// First-run setup open on this step, as a new user meets it at start-up.
    FirstRun(SetupStep),
}

/// The tutorial or feature popup a case shows over what it prepares.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Guide {
    None,
    /// The screen's tutorial, started as Show tutorial starts it, on this
    /// page (from 1), which Next is tapped to reach.
    Tour(usize),
    /// The effect picker opened by Add and, from 1, its slides on this one,
    /// which Next is tapped to reach; 0 is the picker alone, its slides seen.
    /// Only devices with slides have the case.
    EffectSlides(usize),
    /// Feature popups on, and the pointer resting on the control whose
    /// accessible name is `control`, in the picker the button named `opener`
    /// opens if one is given. Popups need a pointer: desktops only.
    Popup {
        opener: Option<&'static str>,
        control: &'static str,
    },
}

struct Case {
    name: &'static str,
    tab: AppTab,
    sidebar: SidebarTab,
    document: Document,
    setup: Setup,
    guide: Guide,
}

const fn case(name: &'static str, tab: AppTab, sidebar: SidebarTab) -> Case {
    Case {
        name,
        tab,
        sidebar,
        document: Document::Landscape,
        setup: Setup::None,
        guide: Guide::None,
    }
}

/// Cases run in this order for each theme and size, so the cases that
/// populate the library come last and the earlier ones see an empty one.
const CASES: [Case; 121] = [
    case("presets-populated", AppTab::Develop, SidebarTab::Presets),
    Case {
        setup: Setup::PresetsEmpty,
        ..case("presets-empty", AppTab::Develop, SidebarTab::Presets)
    },
    Case {
        setup: Setup::PresetGroupOpened,
        ..case("presets-group-opened", AppTab::Develop, SidebarTab::Presets)
    },
    case("adjustments", AppTab::Develop, SidebarTab::Adjustments),
    Case {
        setup: Setup::RenderedPhoto,
        ..case("jpeg-photo", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::AiUpdate(AiUpdateView::Closed),
        ..case("ai-update", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        setup: Setup::AiUpdate(AiUpdateView::Hovered),
        ..case("ai-update-hovered", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        setup: Setup::AiUpdate(AiUpdateView::Asked),
        ..case("ai-update-question", AppTab::Develop, SidebarTab::Masks)
    },
    case("crop", AppTab::Develop, SidebarTab::Crop),
    case("export", AppTab::Develop, SidebarTab::Export),
    Case {
        setup: Setup::ExportFrame,
        ..case("export-frame", AppTab::Develop, SidebarTab::Export)
    },
    Case {
        setup: Setup::ExportWatermark,
        ..case("export-watermark", AppTab::Develop, SidebarTab::Export)
    },
    case("masks", AppTab::Develop, SidebarTab::Masks),
    Case {
        setup: Setup::MasksEmpty,
        ..case("masks-empty", AppTab::Develop, SidebarTab::Masks)
    },
    case("inpainting", AppTab::Develop, SidebarTab::Inpainting),
    Case {
        setup: Setup::RetouchStrokes,
        ..case(
            "inpainting-strokes",
            AppTab::Develop,
            SidebarTab::Inpainting,
        )
    },
    case("info", AppTab::Develop, SidebarTab::Info),
    case("settings", AppTab::Settings, SidebarTab::Adjustments),
    Case {
        setup: Setup::SettingsPage(SettingsPage::General),
        ..case(
            "settings-general",
            AppTab::Settings,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::SettingsPage(SettingsPage::Library),
        ..case(
            "settings-library",
            AppTab::Settings,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::SettingsPage(SettingsPage::Develop),
        ..case(
            "settings-develop",
            AppTab::Settings,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::SettingsPage(SettingsPage::Profiles),
        ..case(
            "settings-profiles",
            AppTab::Settings,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::SettingsPage(SettingsPage::Export),
        ..case("settings-export", AppTab::Settings, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::SettingsPage(SettingsPage::Performance),
        ..case(
            "settings-performance",
            AppTab::Settings,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::SettingsPage(SettingsPage::Ai),
        ..case("settings-ai", AppTab::Settings, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::SettingsPage(SettingsPage::Keyboard),
        ..case(
            "settings-keyboard",
            AppTab::Settings,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::SettingsPage(SettingsPage::About),
        ..case("settings-about", AppTab::Settings, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::SettingsSearch,
        ..case("settings-search", AppTab::Settings, SidebarTab::Adjustments)
    },
    case("library", AppTab::Library, SidebarTab::Adjustments),
    Case {
        document: Document::TextOverlays,
        setup: Setup::Graphic(MaskEffect::Text),
        ..case("text-overlay", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        document: Document::ImageOverlays,
        setup: Setup::Graphic(MaskEffect::Image),
        ..case("image-overlay", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        document: Document::ImageOverlays,
        setup: Setup::ImageCrop,
        ..case("image-crop", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::GlowShape,
        ..case("glow-shape", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::PresetCreate,
        ..case("preset-create", AppTab::Develop, SidebarTab::Presets)
    },
    Case {
        document: Document::LandscapeEdited,
        ..case("masks-populated", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::MasksDocked,
        ..case("masks-docked", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::MasksCollapsed,
        ..case("masks-collapsed", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::MaskListMoved,
        ..case("masks-moved", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::VerticalEdited,
        setup: Setup::MaskPicker,
        ..case("mask-picker", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::VerticalEdited,
        ..case(
            "adjustments-vertical",
            AppTab::Develop,
            SidebarTab::Adjustments,
        )
    },
    Case {
        document: Document::VerticalEdited,
        ..case("masks-vertical", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::VerticalEdited,
        ..case("crop-vertical", AppTab::Develop, SidebarTab::Crop)
    },
    Case {
        setup: Setup::CropOverlay(
            crate::app::CropOverlay::GoldenSpiral,
            crate::app::CropOverlayFlip::Both,
        ),
        ..case("crop-golden-spiral", AppTab::Develop, SidebarTab::Crop)
    },
    Case {
        setup: Setup::CropTurn,
        ..case("crop-turn", AppTab::Develop, SidebarTab::Crop)
    },
    Case {
        document: Document::VerticalEdited,
        setup: Setup::CropOverlay(
            crate::app::CropOverlay::Triangles,
            crate::app::CropOverlayFlip::Horizontal,
        ),
        ..case("crop-vertical-triangles", AppTab::Develop, SidebarTab::Crop)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::PortraitMenu,
        ..case("portrait-menu", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::PanelMenu,
        ..case("masks-menu", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::PanelMenu,
        ..case("export-menu", AppTab::Develop, SidebarTab::Export)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::MaskMenu,
        ..case("mask-menu", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::VerticalEdited,
        setup: Setup::CompareOn,
        ..case("compare", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::Compare(crate::app::CompareLayout::Split),
        ..case("compare-split", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::Compare(crate::app::CompareLayout::SideBySide),
        ..case(
            "compare-side-by-side",
            AppTab::Develop,
            SidebarTab::Adjustments,
        )
    },
    Case {
        document: Document::MonochromeEdited,
        ..case(
            "monochrome-adjustments",
            AppTab::Develop,
            SidebarTab::Adjustments,
        )
    },
    Case {
        document: Document::MonochromeEdited,
        ..case("monochrome-masks", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::MonochromeEdited,
        ..case("monochrome-info", AppTab::Develop, SidebarTab::Info)
    },
    Case {
        setup: Setup::FirstRun(SetupStep::Welcome),
        ..case("setup-welcome", AppTab::Library, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::FirstRun(SetupStep::Performance),
        ..case(
            "setup-performance",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::FirstRun(SetupStep::Editing),
        ..case("setup-editing", AppTab::Library, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::FirstRun(SetupStep::Privacy),
        ..case("setup-privacy", AppTab::Library, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::FirstRun(SetupStep::Notifications),
        ..case(
            "setup-notifications",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::PopulatedLibrary,
        ..case(
            "library-populated",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::LibraryFilter,
        ..case("library-filter", AppTab::Library, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::LibraryPhotoMenu,
        ..case(
            "library-photo-menu",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::LibrarySelecting,
        ..case(
            "library-selecting",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::LibrarySelectByList,
        ..case(
            "library-select-by-list",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::LibraryBatchEdit,
        ..case(
            "library-batch-edit",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::LibraryMergeMenu,
        ..case(
            "library-merge-menu",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::LibraryMerge,
        ..case("library-merge", AppTab::Library, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::LibraryExporting,
        ..case(
            "library-exporting",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::LibraryFocusCrops,
        ..case(
            "library-focus-crops",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::LibraryQuickPreview,
        ..case(
            "library-quick-preview",
            AppTab::Library,
            SidebarTab::Adjustments,
        )
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::PopulatedLibrary,
        ..case("filmstrip", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::MaskBrush,
        ..case("mask-brush", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::MaskStroke,
        ..case("mask-stroke", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::MaskBrushRail,
        ..case("mask-brush-rail", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::MaskNewBrush,
        ..case("mask-new-brush", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::VerticalEdited,
        setup: Setup::MaskCurve,
        ..case("mask-curve", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::VerticalEdited,
        setup: Setup::MaskDetail,
        ..case("mask-detail", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        document: Document::LandscapeEdited,
        setup: Setup::LightRays,
        ..case("light-rays", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        setup: Setup::Adjustment(AdjustmentSection::ColorMixer),
        ..case("color-mixer", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::Adjustment(AdjustmentSection::ColorGrading),
        ..case("color-grading", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::Adjustment(AdjustmentSection::Color),
        ..case("color-controls", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::Adjustment(AdjustmentSection::ToneCurve),
        ..case("tone-curve", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::ParametricCurve,
        ..case("parametric-curve", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::Adjustment(AdjustmentSection::Optics),
        ..case("lens-built-in", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::LensBrand,
        ..case("lens-brand", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::LutFolder,
        ..case("lut-folder", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::LutMissing,
        ..case("lut-missing", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::CameraMatchImage,
        ..case(
            "camera-match-image",
            AppTab::Develop,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::EditHistory,
        ..case("history", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::Snapshots,
        ..case("snapshots", AppTab::Develop, SidebarTab::History)
    },
    Case {
        setup: Setup::SidePanelInfo,
        ..case("side-panel-info", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::Announcements,
        ..case("announcements", AppTab::Develop, SidebarTab::Adjustments)
    },
    // The tutorial and popup cases come after the other panel cases: a
    // tutorial scrolls what it points at into view, and a case after it
    // would be captured so. The dialog cases below stay last, as their
    // dialogs stay open.
    Case {
        setup: Setup::PopulatedLibrary,
        guide: Guide::Tour(1),
        ..case("tour-library", AppTab::Library, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::PopulatedLibrary,
        guide: Guide::Tour(2),
        ..case("tour-library-2", AppTab::Library, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::PopulatedLibrary,
        guide: Guide::Tour(3),
        ..case("tour-library-3", AppTab::Library, SidebarTab::Adjustments)
    },
    Case {
        guide: Guide::Tour(1),
        ..case("tour-edit", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        guide: Guide::Tour(3),
        ..case("tour-edit-3", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        guide: Guide::Tour(1),
        ..case("tour-presets", AppTab::Develop, SidebarTab::Presets)
    },
    Case {
        guide: Guide::Tour(1),
        ..case("tour-crop", AppTab::Develop, SidebarTab::Crop)
    },
    // Before tour-masks, which clears the document's masks for the cases
    // after it.
    Case {
        guide: Guide::Tour(1),
        ..case("tour-mask-edit", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        guide: Guide::Tour(2),
        ..case("tour-mask-edit-2", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        setup: Setup::MasksEmpty,
        guide: Guide::Tour(1),
        ..case("tour-masks", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        guide: Guide::Tour(1),
        ..case("tour-retouch", AppTab::Develop, SidebarTab::Inpainting)
    },
    Case {
        guide: Guide::Tour(1),
        ..case("tour-export", AppTab::Develop, SidebarTab::Export)
    },
    Case {
        guide: Guide::EffectSlides(0),
        ..case("effect-picker", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        guide: Guide::EffectSlides(1),
        ..case("effect-slides", AppTab::Develop, SidebarTab::Adjustments)
    },
    // A slide without an image.
    Case {
        guide: Guide::EffectSlides(2),
        ..case("effect-slides-2", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        guide: Guide::EffectSlides(3),
        ..case("effect-slides-3", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        guide: Guide::Popup {
            opener: Some("Add effect"),
            control: "Glow",
        },
        ..case("popup-effect", AppTab::Develop, SidebarTab::Adjustments)
    },
    // A popup without an image.
    Case {
        guide: Guide::Popup {
            opener: Some("Add effect"),
            control: "Sharpen",
        },
        ..case(
            "popup-effect-text",
            AppTab::Develop,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::MasksEmpty,
        guide: Guide::Popup {
            opener: None,
            control: "Object",
        },
        ..case("popup-mask-kind", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        setup: Setup::ExportProgress,
        ..case("export-progress", AppTab::Develop, SidebarTab::Export)
    },
    Case {
        setup: Setup::AiProgress,
        ..case("ai-progress", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        setup: Setup::AiConsent,
        ..case("ai-consent", AppTab::Develop, SidebarTab::Masks)
    },
    Case {
        setup: Setup::SnapshotName,
        ..case("snapshot-name", AppTab::Develop, SidebarTab::History)
    },
    Case {
        setup: Setup::DamagedSidecar,
        ..case("damaged-sidecar", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::UnreadableBatchEdits,
        ..case(
            "unreadable-batch-edits",
            AppTab::Develop,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::FormatNotSupported,
        ..case(
            "format-not-supported",
            AppTab::Develop,
            SidebarTab::Adjustments,
        )
    },
    Case {
        setup: Setup::FocusOverlay,
        ..case("focus-overlay", AppTab::Develop, SidebarTab::Adjustments)
    },
    Case {
        setup: Setup::FocusOverlay,
        ..case("focus-overlay-crop", AppTab::Develop, SidebarTab::Crop)
    },
];

impl Setup {
    /// The Adjustments card the case scrolls to and opens, by its title.
    fn scrolled_card(self) -> Option<&'static str> {
        match self {
            Self::LutFolder | Self::LutMissing => Some(tr("LUT")),
            Self::CameraMatchImage => Some(tr("Camera match")),
            Self::ParametricCurve => Some(tr("Tone curve")),
            _ => None,
        }
    }
}

impl Case {
    /// Whether a device with `caps` and a window of `size` pixels has the
    /// case.
    fn applies(&self, caps: PlatformCaps, size: [u32; 2]) -> bool {
        // The effect picker opens from the docked panel's Add effect.
        let guide = match self.guide {
            Guide::None | Guide::Tour(_) => true,
            Guide::EffectSlides(_) => caps.picker_slides,
            Guide::Popup { opener: None, .. } => caps.is_desktop(),
            Guide::Popup {
                opener: Some(_), ..
            } => caps.is_desktop() && size[0] >= size[1],
        };
        guide
            && match self.setup {
                Setup::PopulatedLibrary => self.tab == AppTab::Library || caps.has_folders(),
                Setup::LibraryFilter => true,
                Setup::LibraryPhotoMenu | Setup::LibrarySelectByList | Setup::LibraryBatchEdit => {
                    true
                }
                // The selection's bar does not fit beside Folders in the
                // narrowest desktop window.
                Setup::LibraryMergeMenu | Setup::LibraryMerge => {
                    caps.is_mobile() || size[0] >= size[1]
                }
                Setup::LibrarySelecting | Setup::LibraryExporting => caps.has_media_library(),
                Setup::LibraryFocusCrops | Setup::LibraryQuickPreview => true,
                Setup::FocusOverlay => true,
                Setup::SettingsPage(SettingsPage::Keyboard) => caps.is_desktop(),
                Setup::SettingsPage(_) | Setup::SettingsSearch => true,
                Setup::PortraitMenu => {
                    caps.is_mobile()
                        && crate::ui::layout::DevelopArrangement::of(
                            caps,
                            egui::vec2(size[0] as f32, size[1] as f32),
                            1.0,
                        ) == crate::ui::layout::DevelopArrangement::Overlay
                }
                Setup::FirstRun(SetupStep::Notifications) => caps.tasks_run_in_service,
                Setup::CompareOn | Setup::MaskCurve | Setup::MaskDetail | Setup::MaskBrush => {
                    caps.is_mobile()
                }
                // Only an upright touch layout has the rail and a sheet that
                // folds; a sideways phone or tablet keeps the brush settings in
                // its side sheet.
                Setup::MaskBrushRail | Setup::MaskNewBrush => caps.is_mobile() && size[0] < size[1],
                Setup::MaskPicker
                | Setup::ParametricCurve
                | Setup::LensBrand
                | Setup::LutFolder
                | Setup::LutMissing
                | Setup::CameraMatchImage
                | Setup::PanelMenu
                | Setup::MaskMenu
                | Setup::MaskStroke
                | Setup::LightRays
                | Setup::Announcements
                | Setup::Compare(_)
                | Setup::RenderedPhoto
                | Setup::AiUpdate(AiUpdateView::Closed | AiUpdateView::Asked)
                | Setup::CropOverlay(..)
                | Setup::CropTurn => true,
                Setup::Adjustment(AdjustmentSection::ColorMixer)
                | Setup::Graphic(_)
                | Setup::ImageCrop
                | Setup::GlowShape => true,
                Setup::Adjustment(_) => caps.is_mobile(),
                // Only a landscape window docks Develop and floats the list; a
                // portrait one draws the tools over the photo
                // (`DevelopArrangement::of`).
                Setup::MaskListMoved => caps.is_desktop() && size[0] >= size[1],
                Setup::MasksDocked
                | Setup::MasksCollapsed
                | Setup::EditHistory
                | Setup::SidePanelInfo
                | Setup::AiUpdate(AiUpdateView::Hovered) => caps.is_desktop(),
                Setup::ExportProgress => caps.tasks_run_in_service || size[0] >= size[1],
                Setup::ExportFrame
                | Setup::ExportWatermark
                | Setup::MasksEmpty
                | Setup::RetouchStrokes
                | Setup::Snapshots
                | Setup::SnapshotName => true,
                Setup::AiProgress
                | Setup::AiConsent
                | Setup::DamagedSidecar
                | Setup::UnreadableBatchEdits
                | Setup::FormatNotSupported
                | Setup::FirstRun(_) => true,
                Setup::PresetGroupOpened => {
                    crate::ui::layout::Shell::of(
                        caps,
                        egui::vec2(size[0] as f32, size[1] as f32),
                        1.0,
                    ) == crate::ui::layout::Shell::Desktop
                }
                Setup::None | Setup::PresetsEmpty | Setup::PresetCreate => true,
            }
    }
}

/// Three edits, the last undone.
fn make_edit_history(app: &mut CalibRawApp) {
    for edit in [
        |exposure: &mut ExposureParams| exposure.exposure += 0.5,
        |exposure: &mut ExposureParams| exposure.saturation += 20.0,
        |exposure: &mut ExposureParams| exposure.clarity += 15.0,
    ] {
        app.note_edit_changed();
        edit(&mut app.develop.exposure);
        app.commit_edit_history_now();
    }
    app.undo_edit();
}

fn name_snapshot(app: &mut CalibRawApp, name: &str) {
    match &mut app.persistence.snapshots.dialog {
        Some(SnapshotDialog::Name(editor)) => editor.name = name.to_owned(),
        _ => panic!("the snapshot name dialog is open"),
    }
}

/// Generated photos for the populated library: name, size and scene phase.
/// Their modification times follow this order, newest last.
const LIBRARY_PHOTOS: [(&str, [u32; 2], f32); 8] = [
    ("DSC08055.JPG", [384, 256], 0.0),
    ("DSC08056.JPG", [256, 384], 0.7),
    ("DSC08058.JPG", [384, 256], 1.3),
    ("DSC08061.JPG", [384, 256], 2.1),
    ("DSC08062.JPG", [256, 384], 2.9),
    (
        "2026-11-02 Morioka castle ruins at dusk, handheld bracket 3.jpg",
        [384, 256],
        3.6,
    ),
    ("DSC08070.JPG", [320, 320], 4.4),
    ("DSC08071.JPG", [384, 256], 5.0),
];
/// The library photo the filmstrip case has open.
const OPEN_LIBRARY_PHOTO: usize = 4;
/// The library photo that has a virtual copy too.
const COPIED_LIBRARY_PHOTO: usize = 6;
/// Ratings, flags, color labels and edit states of library photos, so the
/// captures show every badge on each shape: name, rating, flag, label and
/// edited.
const LIBRARY_REVIEWS: [(&str, u8, PhotoFlag, ColorLabel, bool); 5] = [
    (
        "DSC08056.JPG",
        5,
        PhotoFlag::Picked,
        ColorLabel::Green,
        true,
    ),
    (
        "DSC08058.JPG",
        3,
        PhotoFlag::Rejected,
        ColorLabel::Red,
        false,
    ),
    (
        "DSC08062.JPG",
        1,
        PhotoFlag::Unflagged,
        ColorLabel::Blue,
        true,
    ),
    (
        "DSC08070.JPG",
        4,
        PhotoFlag::Picked,
        ColorLabel::Yellow,
        true,
    ),
    (
        "DSC08071.JPG",
        2,
        PhotoFlag::Unflagged,
        ColorLabel::None,
        false,
    ),
];

#[test]
#[ignore = "GPU screenshot review; set CALIBRAW_UI_REVIEW_DIR (optional CALIBRAW_UI_REVIEW_FILTER)"]
fn gpu_ui_review() {
    let output = PathBuf::from(
        std::env::var_os("CALIBRAW_UI_REVIEW_DIR")
            .filter(|value| !value.is_empty())
            .expect("set CALIBRAW_UI_REVIEW_DIR to the screenshot output directory"),
    );
    std::fs::create_dir_all(&output).expect("create screenshot output directory");
    let output = output.canonicalize().unwrap();
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        capture_review(&PathBuf::from(root), &output);
        return;
    }

    // The isolated config, cache and library live at one fixed path rather
    // than a random temporary one, so paths the UI shows (the Info panel's
    // Location) are the same in every run. The lock, released when this
    // process exits, keeps a second review from sharing the folder; a run
    // that fails leaves it for inspection and the next run clears it.
    let review_lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(std::env::temp_dir().join("calibraw-ui-review.lock"))
        .expect("open review lock file");
    review_lock.lock().expect("lock review folder");
    let isolated = std::env::temp_dir().join("calibraw-ui-review");
    match std::fs::remove_dir_all(&isolated) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => panic!("clear {}: {error}", isolated.display()),
    }
    let config = isolated.join("config");
    let cache = isolated.join("cache");
    let data = isolated.join("data");
    for folder in [&config, &cache, &data] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            TEST_NAME,
            "--ignored",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ROOT, &isolated)
        .env("CALIBRAW_UI_REVIEW_DIR", &output)
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("APPDATA", &config)
        .env("LOCALAPPDATA", &cache)
        .spawn()
        .expect("start isolated screenshot test process");
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("poll screenshot test process") {
            assert!(status.success(), "screenshot test process failed: {status}");
            std::fs::remove_dir_all(&isolated).expect("remove isolated review config/cache");
            break;
        }
        if started.elapsed() >= CAPTURE_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "GPU UI review exceeded {CAPTURE_TIMEOUT:?}; partial PNGs: {}",
                output.display()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A review document: its photo and edits, and the scene pipeline rendering
/// them while no app holds it.
struct ReviewDocument {
    raw: Arc<LoadedRaw>,
    masks: MaskStack,
    label: &'static str,
    pipeline: Option<RawGpuPipeline>,
}

fn capture_review(root: &Path, output_dir: &Path) {
    let filters: Vec<String> = std::env::var("CALIBRAW_UI_REVIEW_FILTER")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    let selected =
        |name: &str| filters.is_empty() || filters.iter().any(|part| name.contains(part));
    let mut filenames = Vec::new();
    for theme in &THEMES {
        for (size, dimensions, caps, largest) in SIZES {
            for case in CASES.iter().filter(|case| {
                covered(theme, size, largest, case) && case.applies(caps, dimensions)
            }) {
                let name = format!("{}/{size}/{}.png", theme.name, case.name);
                if selected(&name) {
                    filenames.push(name);
                }
            }
        }
    }
    assert!(
        !filenames.is_empty(),
        "CALIBRAW_UI_REVIEW_FILTER matched no screenshots"
    );

    let settings_path = root.join("config/calibraw/performance.json");
    let presets = presets::preset_folder_for_settings(&settings_path).unwrap();
    seed_presets(&presets);
    let empty_presets = root.join("empty-presets");
    std::fs::create_dir_all(&empty_presets).unwrap();
    let lut_folder = root.join("LUTs");
    seed_lut_folder(&lut_folder);
    let library_folder = root.join("library-photos");
    let library_photos = seed_library_photos(&library_folder);
    let copied_photo = PhotoFile::original(&library_photos[COPIED_LIBRARY_PHOTO]);
    let virtual_copy =
        crate::sidecar::create_virtual_copy(&copied_photo).expect("a virtual copy to show");
    let library_tiles = library_photos.len() + 1;
    let damaged_photo = seed_damaged_photo(&root.join("damaged"), &library_photos[0]);

    eprintln!(
        "Capturing {} GPU UI screenshots in {}",
        filenames.len(),
        output_dir.display()
    );
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.memory_budget_thresholds =
        crate::memory_budget_thresholds(crate::platform::MemoryClass::Standard);
    let instance = wgpu::Instance::new(descriptor);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("UI review needs a working wgpu adapter (hardware or software Vulkan)");
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("create UI review GPU device");
    std::fs::write(
        output_dir.join("manifest.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "source_revision": crate::SOURCE_REVISION,
            "adapter": format!("{:?}", adapter.get_info()),
            "scene": "deterministic generated scenes, 768x512 and 512x768, linear Rec.2020, and the 768x512 one as a monochrome mosaic",
            "pixels_per_point": 1,
            "settle_frames": SETTLE_FRAMES,
            "screenshots": filenames,
        }))
        .unwrap(),
    )
    .unwrap();

    let mut documents = DOCUMENTS.map(|document| {
        let (raw, masks, label) = match document {
            Document::Landscape => {
                let mut masks = MaskStack::default();
                let (mask, _) = masks
                    .add_mask(MaskKind::Radial, &MaskNames::ENGLISH)
                    .unwrap();
                masks.masks[mask].name = "Foreground light".to_owned();
                (review_scene(768, 512), masks, "Generated landscape")
            }
            Document::LandscapeEdited => (
                review_scene(768, 512),
                edited_masks(),
                "Generated landscape",
            ),
            Document::TextOverlays | Document::ImageOverlays => {
                let fixture = include_bytes!("../../../../data/formats/sidecar/text-image.json");
                let edit = calibraw_core::sidecar::decode(fixture).expect("load overlay fixture");
                let effect = if document == Document::TextOverlays {
                    MaskEffect::Text
                } else {
                    MaskEffect::Image
                };
                let mut masks = Arc::unwrap_or_clone(edit.edits.masks);
                masks
                    .global_effects
                    .retain(|component| component.effect == effect);
                (review_scene(768, 512), masks, "Generated landscape")
            }
            Document::VerticalEdited => {
                (review_scene(512, 768), edited_masks(), "Generated portrait")
            }
            Document::MonochromeEdited => (
                monochrome_review_scene(768, 512),
                edited_masks(),
                "Generated monochrome landscape",
            ),
        };
        let raw = Arc::new(raw);
        let params = GpuParams::new(&ExposureParams::scene_referred_default(), &masks, &raw);
        let pipeline = RawGpuPipeline::new(
            &device,
            &queue,
            &raw,
            &params,
            PipelineOptions::new(ProcessingQuality::Preview).mask_atlas_edge(256),
        )
        .expect("create review scene GPU pipeline");
        CalibRawApp::upload_preview_masks(&pipeline, &queue, &masks, &raw)
            .expect("upload review scene mask coverage");
        pipeline.recompute(&queue, &device, &params);
        ReviewDocument {
            raw,
            masks,
            label,
            pipeline: Some(pipeline),
        }
    });

    let mut count = 0;
    for theme in &THEMES {
        for (size_name, size, caps, largest) in SIZES {
            let prefix = format!("{}/{size_name}/", theme.name);
            if !filenames.iter().any(|name| name.starts_with(&prefix)) {
                continue;
            }
            let density = theme.density.unwrap_or_default();
            // The app's startup activates the saved language; this constructor does not.
            crate::i18n::set_active(theme.language.resolve()).expect("activate review language");
            let context = egui::Context::default();
            crate::ui::theme::install(&context);
            let shell =
                crate::ui::layout::Shell::of(caps, egui::vec2(size[0] as f32, size[1] as f32), 1.0);
            crate::ui::theme::apply(&context, theme.design, density, caps, shell);
            // Captures show every view at rest, as does the app's own theme.
            crate::ui::theme::apply_motion(&context, true);
            context.set_pixels_per_point(1.0);
            let ui_scale = interface_size(caps, largest);
            crate::ui::theme::apply_scale(&context, ui_scale);
            // The window in points: the capture's pixels at the interface size.
            let screen = egui::vec2(size[0] as f32, size[1] as f32) / ui_scale.zoom_factor();
            let settings = PerformanceSettings {
                ui_design: theme.design,
                ui_density: density,
                ui_scale,
                language: theme.language,
                reduce_animation: true,
                onboarding_completed: true,
                subject_mask_quality_chosen: true,
                people_mask_quality_chosen: true,
                scene_depth_quality_chosen: true,
                object_mask_quality_chosen: true,
                camera_match_new_photos: Some(false),
                auto_check_updates: false,
                github_update_check_allowed: Some(false),
                camera_profile_auto_detect: false,
                thumbnail_workers: 1,
                thumbnail_workers_automatic: false,
                develop_filmstrip_open: false,
                tutorials_enabled: false,
                feature_popups_enabled: false,
                ..PerformanceSettings::default_for(caps)
            };
            crate::performance_settings::save(Some(&settings_path), settings.clone()).unwrap();
            let platform = crate::platform::fake::FakePlatform::new(caps);
            // Same constructor as empty(), with an explicit isolated settings path.
            let mut app = CalibRawApp::from_performance_settings(
                &context,
                Some(settings_path.clone()),
                settings,
                Arc::clone(&platform) as Arc<dyn crate::platform::Platform>,
            );
            app.inpaint.tool = InpaintTool::Clone;
            // Preset thumbnails render on the editor's device, as in the app.
            app.library
                .set_saved_edits_gpu(crate::app::SavedEditsGpu::new(
                    device.clone(),
                    queue.clone(),
                    Arc::new(crate::pipeline::GpuProgramPrewarm::on_demand(None)),
                ));
            let mut renderer = Renderer::new(
                &device,
                wgpu::TextureFormat::Rgba8Unorm,
                RendererOptions::default(),
            );
            let mut open: Option<(Document, egui::TextureId)> = None;
            let mut frame = eframe::Frame::_new_kittest();
            let mut frame_number = 0u32;
            for case in &CASES {
                let name = format!("{prefix}{}.png", case.name);
                if !filenames.contains(&name) {
                    continue;
                }
                if open.is_none_or(|(document, _)| document != case.document) {
                    if let Some((document, _)) = open.take() {
                        documents[document as usize].pipeline =
                            Some(take_document_pipeline(&mut app));
                    }
                    let image_id = open_document(
                        &mut app,
                        &mut documents[case.document as usize],
                        &device,
                        &mut renderer,
                    );
                    open = Some((case.document, image_id));
                }
                let image_id = open.map(|(_, image_id)| image_id).unwrap();
                app.ui.active_tab = case.tab;
                app.ui.settings_page = match case.setup {
                    Setup::SettingsPage(page) => Some(page),
                    _ => None,
                };
                app.ui.settings_search.clear();
                if case.setup == Setup::SettingsSearch {
                    app.ui.settings_search.push_str("thumbnail");
                }

                // Docked Develop shows Info in a popover from the top bar, and
                // History in its left panel.
                let docked =
                    crate::ui::layout::DevelopArrangement::of(caps, screen, ui_scale.zoom_factor())
                        == crate::ui::layout::DevelopArrangement::Docked;
                let info_popover = docked && case.sidebar == SidebarTab::Info;
                let history_beside = docked && case.sidebar == SidebarTab::History;
                app.ui.sidebar_tab = if info_popover || history_beside {
                    SidebarTab::Adjustments
                } else {
                    case.sidebar
                };
                app.develop_ui.info_open = info_popover;
                app.presets = PresetState::load(Some(if case.setup == Setup::PresetsEmpty {
                    empty_presets.clone()
                } else {
                    presets.clone()
                }));
                assert!(app.presets.load_failures.is_empty());
                assert_eq!(
                    app.presets.all().len(),
                    if case.setup == Setup::PresetsEmpty {
                        0
                    } else {
                        6
                    }
                );
                app.preferences.mask_list_placement = if case.setup == Setup::MasksDocked {
                    MaskListPlacement::Docked
                } else {
                    MaskListPlacement::Floating
                };
                if case.setup == Setup::MasksDocked {
                    crate::app::preview_visibility::PreviewVisibility::toggle_mask_overlay(
                        &context,
                    );
                }
                // Tablets start collapsed, as Android does.
                app.preferences.mask_list_collapsed = case.setup == Setup::MasksCollapsed
                    || PerformanceSettings::default_for(caps).mask_list_collapsed;
                app.preferences.mask_list_corner = MaskListCorner::default();
                app.preferences.mask_overlay_tint = if case.setup == Setup::MasksDocked {
                    MaskOverlayTint::Yellow
                } else {
                    MaskOverlayTint::Auto
                };
                app.library.close_quick_preview();
                app.set_library_view(LibraryView {
                    focus_crops: false,
                    ..app.library.view()
                });
                app.preview.focus_overlay.shown = false;
                app.develop_ui.mask_section = match case.setup {
                    Setup::MaskCurve => MaskSection::ToneCurve,
                    Setup::MaskDetail => MaskSection::Detail,
                    Setup::LightRays => MaskSection::Effects,
                    _ => MaskSection::Properties,
                };
                app.develop_ui.mask_effect_component =
                    (case.setup == Setup::LightRays).then_some(MaskEffect::LightShafts);
                // With Close other cards off every effect card starts open, so
                // the docked panel scrolled to its end shows Light Rays.
                app.preferences.close_other_cards = !matches!(
                    case.setup,
                    Setup::LightRays | Setup::Graphic(_) | Setup::GlowShape
                );
                app.develop_ui.effect_component = match case.setup {
                    Setup::Graphic(effect) => Some(effect),
                    Setup::GlowShape => Some(MaskEffect::StyledGlow),
                    _ => None,
                };
                app.develop_ui.adjustment_section = match case.setup {
                    Setup::Adjustment(section) => section,
                    Setup::ParametricCurve => AdjustmentSection::ToneCurve,
                    Setup::LensBrand => AdjustmentSection::Optics,
                    Setup::LutFolder | Setup::LutMissing => AdjustmentSection::Lut,
                    Setup::Graphic(_) | Setup::GlowShape => AdjustmentSection::Effects,
                    _ => AdjustmentSection::Light,
                };
                let mut original_color_raw = None;
                // Keeps the AI job of `Setup::AiProgress` running, with no
                // events, until the capture.
                let mut ai_progress_sender = None;
                let original_exposure = app.develop.exposure;
                let original_geometry = app.develop.geometry;
                // The Brand case replaces the lens state, opens its card and
                // scrolls the panel, which the later cases must not see.
                let before_lens_brand = (case.setup == Setup::LensBrand).then(|| {
                    (
                        app.develop.lens_correction.clone(),
                        context.memory(Clone::clone),
                    )
                });
                // So do the cases that scroll to a card.
                let scrolled_card = case.setup.scrolled_card();
                let before_card = scrolled_card.map(|_| context.memory(Clone::clone));
                // The popup of a mask kind may scroll Portrait's sheet, and a new
                // component scrolls the mask strip.
                let before_mask_scroll = (case.setup == Setup::MaskNewBrush
                    || case.setup == Setup::MasksEmpty
                        && matches!(case.guide, Guide::Popup { .. }))
                .then(|| context.memory(Clone::clone));
                match case.setup {
                    Setup::Adjustment(AdjustmentSection::ColorMixer) => {
                        app.develop_ui.reveal_color_mixer_card = true;
                        app.develop_ui.hsl_mixer_color = super::HslMixerColor::Blue;
                    }
                    Setup::ImageCrop => {
                        app.request_effect_graphic(super::EffectGraphicRequest {
                            list: super::EffectList::Global,
                            instance: 0,
                            request: super::GraphicRequest::Crop,
                        });
                        let started = Instant::now();
                        let mut shown = false;
                        while !shown {
                            let mut dialog = app.take_image_crop().expect("the crop dialog");
                            shown = dialog.picture.poll(&context).is_some();
                            dialog.crop = [0.2, 0.1, 0.9, 0.8];
                            app.develop_ui.effect_graphics.crop = Some(dialog);
                            assert!(started.elapsed() < LIBRARY_TIMEOUT, "{name}: the picture");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                    Setup::ParametricCurve => {
                        app.develop.exposure.parametric_curve = crate::pipeline::ParametricCurve {
                            amounts: [-45.0, 20.0, 0.0, 60.0],
                            splits: [20.0, 50.0, 80.0],
                        };
                    }
                    // A photo whose DNG carries a built-in lens correction,
                    // with it selected.
                    Setup::Adjustment(AdjustmentSection::Optics) => {
                        app.develop.lens_correction.built_in_available = true;
                        app.develop
                            .lens_correction
                            .set_mode(super::LensMode::BuiltIn);
                    }
                    // A catalog of two brands, with the lens of one applied.
                    // The other's first lens, a Nikon 1 lens, fits no
                    // larger sensor.
                    Setup::LensBrand => {
                        let lens = |maker: &str, model: &str| crate::pipeline::LensfunLens {
                            maker: maker.to_owned(),
                            model: model.to_owned(),
                            ..Default::default()
                        };
                        let applied = lens("Sigma", "Sigma 17-50mm f/2.8 EX DC OS HSM");
                        let state = &mut app.develop.lens_correction;
                        *state = super::LensCorrectionState::automatic(
                            crate::pipeline::LensfunCatalog {
                                available: true,
                                lenses: vec![
                                    lens("Nikon", "1 Nikkor 10mm f/2.8"),
                                    lens("Nikon", "Nikkor AF-P 18-55mm f/3.5-5.6G DX VR"),
                                    applied.clone(),
                                ],
                                status: format!("Applied {}", applied.label()),
                                auto_match: Some(applied),
                                ..Default::default()
                            },
                            super::AutomaticLensCorrection::default(),
                            false,
                        );
                        state.applied = true;
                        app.develop_ui.reveal_lens_card = true;
                    }
                    Setup::CameraMatchImage => {
                        let matched = crate::sidecar::decode(include_bytes!(
                            "../../../../data/formats/sidecar/camera-match-image.json"
                        ))
                        .expect("read the matched edit");
                        app.install_camera_match(matched.edits.camera_match);
                    }
                    Setup::LutFolder | Setup::LutMissing => {
                        app.preferences.lut_folder = Some(super::LutFolderSetting {
                            location: lut_folder.to_str().unwrap().to_owned(),
                            label: "LUTs".to_owned(),
                        });
                        app.open_lut_folder();
                        wait_for(&name, || {
                            app.poll_luts();
                            app.luts
                                .folder_status()
                                .is_some_and(|folder| !folder.scanning)
                        });
                        if case.setup == Setup::LutFolder {
                            app.select_look_lut(Some(super::LutRef::File(
                                "Film/Warm fade.cube".to_owned(),
                            )));
                            wait_for(&name, || {
                                app.poll_luts();
                                app.luts.picking_for_photo().is_none()
                            });
                        } else {
                            app.install_look_lut(Some(LookLut::new(&LutEntry {
                                id: LutId::of_bytes(b"not in the folder"),
                                name: "Harbour dusk".to_owned(),
                                size: 33,
                            })));
                            wait_for(&name, || {
                                app.poll_luts();
                                app.look_lut_not_found()
                            });
                        }
                    }
                    Setup::Adjustment(AdjustmentSection::Color) => {
                        let mut raw = app.develop.loaded_raw.take().unwrap();
                        original_color_raw = Some(Arc::clone(&raw));
                        let raw_mut = Arc::make_mut(&mut raw);
                        Arc::make_mut(&mut raw_mut.profile_color).white_balance_model =
                            Some(CameraWhiteBalanceModel {
                                base_wb: [2.0, 1.0, 1.5, 1.0],
                                cdesc: *b"RGBG",
                                base_cct: 5000.0,
                                color: CameraColorModel::Matrix {
                                    xyz_to_camera: [
                                        [1.0, 0.0, 0.0],
                                        [0.0, 1.0, 0.0],
                                        [0.0, 0.0, 1.0],
                                        [0.0; 3],
                                    ],
                                },
                            });
                        app.develop.loaded_raw = Some(raw);
                    }
                    Setup::LightRays => {
                        app.masks.stack.select_mask(1);
                        app.develop_ui.mask_effect_mask = app.masks.stack.selected_mask;
                        let mut rays = EffectComponent::new(MaskEffect::LightShafts);
                        rays.set_style(EffectStyle::light_shafts(LightShaftsMode::Flat));
                        app.masks.stack.masks[1].effect_components.push(rays);
                    }
                    Setup::EditHistory => {
                        // Show a reopened photo. Leave while the last step is
                        // undone, then finish its queued write as on shutdown.
                        let photo = PhotoFile::original(root.join("history.raf"));
                        let target = SidecarTarget::Desktop(photo.clone());
                        let path = crate::sidecar::sidecar_path_for_raw(&photo);
                        app.persistence.sidecar_target = Some(target.clone());
                        make_edit_history(&mut app);
                        let exposure = app.develop.exposure;
                        if docked {
                            // Simulate an unwritable destination on the first attempt.
                            std::fs::create_dir(&path).unwrap();
                        }
                        app.begin_sidecar_open();
                        app.reset_edit_history();
                        let reopening = app.wait_for_photo_save(&target).unwrap();
                        if docked {
                            wait_for(&name, || {
                                app.poll_sidecar_save();
                                app.persistence.sidecar_recovery.is_some()
                            });
                            assert!(matches!(
                                reopening.try_recv(),
                                Err(std::sync::mpsc::TryRecvError::Empty)
                            ));
                            std::fs::remove_dir(&path).unwrap();
                            app.retry_sidecar_request(false);
                            app.ui.notice = None;
                        }
                        app.flush_sidecar_on_exit();
                        app.poll_sidecar_save();
                        assert!(matches!(
                            reopening.try_recv(),
                            Err(std::sync::mpsc::TryRecvError::Disconnected)
                        ));
                        let saved = crate::sidecar::load_desktop(&photo).unwrap().unwrap();
                        let (history, incomplete) =
                            super::edit_history::RestoredHistory::read(&saved, || false);
                        assert!(!incomplete);
                        let mut history = history.unwrap();
                        history.settle(
                            app.develop.loaded_raw.as_ref().unwrap(),
                            &app.develop.lens_correction,
                        );
                        app.persistence.history.install_saved(history);
                        app.redo_edit();
                        assert_ne!(app.develop.exposure.clarity, exposure.clarity);
                        app.undo_edit();
                        assert_eq!(app.develop.exposure, exposure);
                        std::fs::remove_file(path).unwrap();
                    }
                    Setup::Snapshots | Setup::SnapshotName => {
                        make_edit_history(&mut app);
                        app.persistence.sidecar_target = Some(SidecarTarget::Desktop(
                            PhotoFile::original(&library_photos[OPEN_LIBRARY_PHOTO]),
                        ));
                        for name in ["Warm", "Black and white, stronger contrast in the sky"] {
                            app.name_new_snapshot();
                            name_snapshot(&mut app, name);
                            app.confirm_snapshot_dialog();
                        }
                        if case.setup == Setup::SnapshotName {
                            app.name_new_snapshot();
                        }
                        // Nothing is due, so the case writes no file.
                        app.persistence.sidecar_saved_revision = Some(app.edit_commit_revision());
                    }
                    Setup::SidePanelInfo => {
                        app.develop_ui.side_panel_tab = crate::app::SidePanelTab::Info;
                    }
                    Setup::Announcements => {
                        let failures = LIBRARY_PHOTOS
                            .map(|(name, ..)| format!("{name}: Permission denied (os error 13)"));
                        app.announce(tr_fmt(
                            "Removed {deleted} of {total} selected originals. {details}",
                            &[
                                ("deleted", &0),
                                ("total", &failures.len()),
                                ("details", &failures.join(" · ")),
                            ],
                        ));
                        app.announce(tr_fmt(
                            "Exported {path}",
                            &[("path", &"/home/user/Pictures/Exports/DSC08055-edited.jpg")],
                        ));
                    }
                    Setup::GlowShape => {
                        let mut glow = EffectComponent::new(MaskEffect::StyledGlow);
                        glow.set_style(EffectStyle::glow(GlowStyle::Shape));
                        glow.settings.styled_glow.shape = GlowShape::Star;
                        app.masks.stack.global_effects.push(glow);
                    }
                    Setup::PresetCreate => {
                        app.open_new_preset_editor("Landscape".to_owned());
                        let editor = app.presets.editor.as_mut().expect("create preset dialog");
                        editor.name = "Evening light".to_owned();
                        editor.group = "Landscape".to_owned();
                    }
                    Setup::PopulatedLibrary
                    | Setup::LibraryFilter
                    | Setup::LibraryPhotoMenu
                    | Setup::LibrarySelecting
                    | Setup::LibrarySelectByList
                    | Setup::LibraryBatchEdit
                    | Setup::LibraryMergeMenu
                    | Setup::LibraryMerge
                    | Setup::LibraryExporting
                    | Setup::LibraryFocusCrops
                    | Setup::LibraryQuickPreview => {
                        let open_photo = &library_photos[OPEN_LIBRARY_PHOTO];
                        app.develop.current_path = Some(open_photo.clone());
                        app.persistence.sidecar_target =
                            Some(SidecarTarget::Desktop(PhotoFile::original(open_photo)));
                        // Nothing is due, so the case writes no file however
                        // long it takes.
                        app.persistence.sidecar_saved_revision = Some(app.edit_commit_revision());
                        app.develop_ui.filmstrip_open = case.tab == AppTab::Develop;
                        let mut run_frame = |app: &mut CalibRawApp| {
                            let mut output = context.run_ui(
                                egui::RawInput {
                                    screen_rect: Some(egui::Rect::from_min_size(
                                        egui::Pos2::ZERO,
                                        screen,
                                    )),
                                    ..Default::default()
                                },
                                |ui| eframe::App::ui(app, ui, &mut frame),
                            );
                            for (id, deltas) in output.textures_delta.set.drain() {
                                for delta in &deltas {
                                    renderer.update_texture(&device, &queue, id, delta);
                                }
                            }
                            for id in output.textures_delta.free.drain() {
                                renderer.free_texture(&id);
                            }
                        };
                        if caps.has_media_library() {
                            use crate::platform::{LibraryDocument, ListedSidecar};
                            let photos = library_photos.iter().enumerate();
                            let originals = photos.clone().map(|(index, path)| (index, path, None));
                            let copies = photos
                                .filter(|(_, path)| path.as_path() == virtual_copy.path())
                                .map(|(index, path)| (index, path, virtual_copy.copy()));
                            *platform.library_documents.lock().unwrap() = originals
                                .chain(copies)
                                .map(|(index, path, copy)| {
                                    let name = path.file_name().unwrap().to_string_lossy();
                                    LibraryDocument {
                                        uri: format!("file://{}", path.display()),
                                        display_name: name.to_string(),
                                        copy,
                                        display_path: name.to_string(),
                                        bytes: path.metadata().unwrap().len(),
                                        modified_seconds: 1_000_000 + index as u64,
                                        sidecar: ListedSidecar::Absent,
                                        xmp_sidecars: None,
                                        subfolder: String::new(),
                                    }
                                })
                                .collect();
                            if app.library.filmstrip_entry_indices().len() != library_tiles {
                                app.library.refresh(&context);
                            }
                        } else if app.library.folder() != Some(library_folder.as_path()) {
                            app.library.open_folder(library_folder.clone(), &context);
                        }
                        wait_for_library(&mut app, &context, library_tiles, &mut run_frame);
                        for (name, rating, flag, label, edited) in LIBRARY_REVIEWS {
                            let asset = app
                                .library
                                .filmstrip_entry_indices()
                                .into_iter()
                                .filter_map(|index| app.library.filmstrip_item(index))
                                .find(|item| item.asset.display_name == name)
                                .expect("seeded review photo in the library")
                                .asset;
                            let review = PhotoReview {
                                rating,
                                flag,
                                label,
                            };
                            app.library.show_saved_review(&asset.id, review);
                            app.library.show_saved_edit_state(&asset.id, edited);
                        }
                        // A tablet shows Folders beside the grid, as a desktop
                        // does; a phone's would cover it.
                        // Told from the size, as no frame has run
                        // yet when this is the first case.
                        let shell =
                            crate::ui::layout::Shell::of(caps, screen, ui_scale.zoom_factor());
                        if caps.has_media_library() && shell == crate::ui::layout::Shell::Desktop {
                            app.set_library_folder_sidebar_open(true);
                        }
                        let from_selection =
                            case.setup == Setup::LibraryPhotoMenu && caps.is_mobile();
                        if from_selection
                            || matches!(
                                case.setup,
                                Setup::LibrarySelecting
                                    | Setup::LibrarySelectByList
                                    | Setup::LibraryMergeMenu
                                    | Setup::LibraryMerge
                                    | Setup::LibraryExporting
                            )
                        {
                            app.library.begin_selection();
                        }
                        if case.setup == Setup::LibraryBatchEdit {
                            let photos = app.library.filmstrip_entry_indices();
                            let photos = photos
                                .into_iter()
                                .filter_map(|index| app.library.filmstrip_item(index))
                                .map(|item| item.asset)
                                .collect();
                            app.library
                                .open_batch_edit_dialog(photos, review_batch_edit());
                        }
                        if case.setup == Setup::LibraryExporting {
                            show_review_export(&mut app, &context);
                        }
                        if case.setup == Setup::LibraryQuickPreview {
                            app.open_quick_preview();
                        }
                        if matches!(
                            case.setup,
                            Setup::LibraryFocusCrops | Setup::LibraryQuickPreview
                        ) {
                            app.set_library_view(LibraryView {
                                focus_crops: case.setup == Setup::LibraryFocusCrops,
                                ..app.library.view()
                            });
                            let started = Instant::now();
                            // The first frame asks for the photos.
                            run_frame(&mut app);
                            while app.library.thumbnail_background_progress().is_some()
                                || app.library.quick_preview_reading()
                            {
                                assert!(
                                    started.elapsed() < LIBRARY_TIMEOUT,
                                    "{name}: the photos' focus was not read"
                                );
                                run_frame(&mut app);
                                std::thread::sleep(Duration::from_millis(5));
                            }
                        }
                    }
                    Setup::FocusOverlay => {
                        app.develop.geometry.rotation_degrees = 6.0;
                        app.develop.geometry.crop = [0.1, 0.1, 0.8, 0.75];
                        app.preview.focus_overlay.shown = true;
                        wait_for(&name, || {
                            app.update_focus_overlay();
                            app.focus_marks().is_some()
                        });
                    }
                    Setup::MasksEmpty => {
                        app.masks.stack.clear();
                        app.mark_all_mask_layers_dirty();
                    }
                    Setup::RetouchStrokes => {
                        let (width, height) = app
                            .develop
                            .loaded_raw
                            .as_deref()
                            .map(|raw| (raw.width as f32, raw.height as f32))
                            .expect("an open photo");
                        let radius = width.min(height) * 0.04;
                        // Brushed strokes without patches: the history lists
                        // them and the photo highlights them; they fill nothing.
                        let stroke = |from: [f32; 2], to: [f32; 2]| {
                            let points = (0..=8)
                                .map(|step| {
                                    let t = step as f32 / 8.0;
                                    crate::pipeline::RemoveBrushPoint {
                                        x: (from[0] + (to[0] - from[0]) * t) * width,
                                        y: (from[1] + (to[1] - from[1]) * t) * height,
                                        radius,
                                    }
                                })
                                .collect();
                            crate::pipeline::RemoveStroke {
                                area: crate::pipeline::RemoveArea::Brush(
                                    crate::pipeline::RemoveBrushStroke {
                                        points,
                                        dilation_radius: 0,
                                    },
                                ),
                                retouch: Some(RetouchStroke {
                                    tool: crate::pipeline::RetouchTool::Clone,
                                    alignment: RetouchAlignment::None,
                                    source: [from[0] * width, (from[1] + 0.2) * height],
                                    destination: [from[0] * width, from[1] * height],
                                    hardness: 0.5,
                                    opacity: 1.0,
                                }),
                                ..Default::default()
                            }
                        };
                        app.inpaint.edits = Arc::new(RemoveEditState {
                            strokes: vec![
                                stroke([0.2, 0.3], [0.4, 0.35]),
                                stroke([0.5, 0.55], [0.7, 0.5]),
                                stroke([0.3, 0.7], [0.45, 0.6]),
                            ],
                        });
                        app.inpaint.selected_strokes.select_all(&[1, 2]);
                        app.inpaint.picking_strokes = true;
                    }
                    Setup::MaskBrush | Setup::MaskStroke | Setup::MaskBrushRail => {
                        let (mask, component) = app
                            .masks
                            .stack
                            .masks
                            .iter()
                            .enumerate()
                            .find_map(|(mask, group)| {
                                group
                                    .components
                                    .iter()
                                    .position(|component| component.kind == MaskKind::Brush)
                                    .map(|component| (mask, component))
                            })
                            .expect("populated review document has a brush");
                        app.masks.stack.select_component(mask, component);
                    }
                    Setup::MaskNewBrush => {
                        app.set_develop_sheet_size(SheetSize::Custom(0.6));
                        app.preview.zoom = 5.0;
                    }
                    Setup::ExportFrame => {
                        app.apply_frame_action(crate::app::FrameAction::Configure(
                            crate::app::FrameConfig {
                                style: crate::app::FrameStyle::Sides,
                                ..crate::app::FrameConfig::default()
                            },
                        ));
                        app.apply_frame_action(crate::app::FrameAction::SetEnabled(true));
                    }
                    Setup::ExportWatermark => {
                        app.apply_watermark_action(crate::app::WatermarkAction::SetKind(
                            crate::app::WatermarkKind::Text,
                        ));
                        app.apply_watermark_action(crate::app::WatermarkAction::EditText(
                            crate::app::WatermarkText {
                                text: "© CalibRaw · {Camera} · {ISO}".to_owned(),
                                ..crate::app::WatermarkText::default()
                            },
                        ));
                        app.apply_watermark_action(crate::app::WatermarkAction::SetEnabled(true));
                    }
                    Setup::ExportProgress => show_review_export(&mut app, &context),
                    Setup::AiProgress => {
                        app.ui.progress_tips.next = 1;
                        let (sender, receiver) = mpsc::channel::<AiMaskEvent>();
                        ai_progress_sender = Some(sender);
                        app.foreground_operation = Some(ForegroundOperation {
                            kind: ForegroundOperationKind::Ai(calibraw_ai::AiFeature::Subject),
                            document_id: app.persistence.document_generation,
                            cancellation: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                            progress: super::worker::model_download_progress(
                                calibraw_ai::ModelDownloadProgress {
                                    label: "Subject",
                                    downloaded: 18_400_000,
                                    total: 44_000_000,
                                },
                            ),
                            cancelling: false,
                            receiver: ForegroundOperationReceiver::AiMask(receiver),
                            context: ForegroundOperationContext::AiMask,
                        });
                    }
                    Setup::AiConsent => {
                        app.ai.consent = Some(AiConsent {
                            feature: calibraw_ai::AiFeature::Subject,
                            model: calibraw_ai::ModelPresence::Previous,
                            runtime_download_needed: false,
                            origin: AiJobOrigin::Requested,
                            requester: AiConsentRequester::Editor,
                        });
                    }
                    Setup::DamagedSidecar => {
                        app.persistence.sidecar_target =
                            Some(SidecarTarget::Desktop(damaged_photo.clone()));
                        app.save_edits_now();
                        wait_for(&name, || {
                            app.poll_sidecar_save();
                            app.persistence.sidecar_recovery.is_some()
                        });
                    }
                    Setup::UnreadableBatchEdits => {
                        // Only the batch reads the frame's GPU; the other
                        // cases draw without one.
                        frame.wgpu_render_state = Some(RenderState {
                            adapter: adapter.clone(),
                            available_adapters: Vec::new(),
                            instance: instance.clone(),
                            device: device.clone(),
                            queue: queue.clone(),
                            target_format: wgpu::TextureFormat::Rgba8Unorm,
                            renderer: Arc::new(egui::mutex::RwLock::new(Renderer::new(
                                &device,
                                wgpu::TextureFormat::Rgba8Unorm,
                                RendererOptions::default(),
                            ))),
                            surface_config: SurfaceConfig::LOW_LATENCY,
                        });
                        app.start_library_exports(
                            vec![(
                                damaged_photo.clone(),
                                LibraryExportDestination::InFolder {
                                    folder: root.join("damaged"),
                                    stem: "export".to_owned(),
                                },
                            )],
                            ExportSettings::default(),
                            ExportFormat::Jpeg,
                            ExportOverride::default(),
                            &frame,
                        );
                        frame.wgpu_render_state = None;
                        wait_for(&name, || {
                            app.poll_batch_edits_check();
                            app.batch_edits_question().is_some()
                        });
                    }
                    Setup::FormatNotSupported => {
                        app.ui.unsupported_file_dialog = Some(UnsupportedFileDialog {
                            label: "DSC_0042.NEF".to_owned(),
                            detail: "LibRaw failed to unpack RAW file: CalibRaw does not \
                                     support Nikon HE/HE* RAW files"
                                .to_owned(),
                            format: UnsupportedFormat::NikonHighEfficiency,
                        });
                    }
                    Setup::FirstRun(step) => {
                        app.preferences.onboarding_completed = false;
                        // As on Android 13 and later.
                        platform.notifications_unasked.store(
                            caps.tasks_run_in_service,
                            std::sync::atomic::Ordering::Relaxed,
                        );
                        app.ui.setup = SetupFlow::open(&app);
                        let flow = app.ui.setup.as_mut().expect("first-run setup opens");
                        while flow.step() != step {
                            assert!(flow.has_next(), "{name}: setup has the {step:?} step");
                            flow.next();
                        }
                    }
                    Setup::RenderedPhoto => {
                        app.develop.current_label = Some("DSC08055.JPG".to_owned());
                    }
                    Setup::AiUpdate(_) => app
                        .masks
                        .stack
                        .global_effects
                        .push(EffectComponent::new(MaskEffect::Fog)),
                    Setup::CompareOn => app.set_compare(true),
                    Setup::Compare(layout) => {
                        app.preferences.compare_layout = layout;
                        app.set_compare(true);
                    }
                    Setup::CropOverlay(overlay, flip) => {
                        app.preferences.crop_overlay = overlay;
                        app.preferences.crop_overlay_flip = flip;
                    }
                    Setup::None
                    | Setup::CropTurn
                    | Setup::Graphic(_)
                    | Setup::SettingsPage(_)
                    | Setup::SettingsSearch
                    | Setup::Adjustment(_)
                    | Setup::PresetsEmpty
                    | Setup::PresetGroupOpened
                    | Setup::PortraitMenu
                    | Setup::PanelMenu
                    | Setup::MaskMenu
                    | Setup::MasksDocked
                    | Setup::MasksCollapsed
                    | Setup::MaskListMoved
                    | Setup::MaskPicker
                    | Setup::MaskCurve
                    | Setup::MaskDetail => {}
                }
                if matches!(case.guide, Guide::Popup { .. }) {
                    app.set_feature_popups_enabled(true);
                }
                // A sheet opened by the tap styles its buttons from their
                // state the frame before, its sizing pass: it settles in two
                // more frames.
                let settle_frames = match case.setup {
                    Setup::MaskPicker if !docked => SETTLE_FRAMES + 5,
                    Setup::PortraitMenu | Setup::MaskPicker => SETTLE_FRAMES + 2,
                    Setup::AiUpdate(_) => SETTLE_FRAMES + 2,
                    // The dialog opens in frame 4 and the list is pasted in
                    // frame 6.
                    Setup::LibrarySelectByList => SETTLE_FRAMES + 6,
                    Setup::PanelMenu | Setup::MaskMenu | Setup::ExportProgress => SETTLE_FRAMES + 3,
                    Setup::LibraryPhotoMenu => SETTLE_FRAMES + 5,
                    // On a phone the dialog opens in frame 13.
                    Setup::LibraryMergeMenu | Setup::LibraryMerge => SETTLE_FRAMES + 12,
                    // The menu opens in frame 4 and Color label is tapped in
                    // frame 6.
                    Setup::LibraryFilter => SETTLE_FRAMES + 6,
                    // The card is revealed first; it scrolls in frame 3, the
                    // list opens in frame 6 and the brand is tapped in frame 9.
                    Setup::LensBrand => SETTLE_FRAMES + 9,
                    _ if scrolled_card.is_some() => SETTLE_FRAMES + 18,
                    Setup::MaskCurve
                    | Setup::MaskDetail
                    | Setup::LightRays
                    | Setup::Graphic(_)
                    | Setup::GlowShape => SETTLE_FRAMES + 5,
                    Setup::MaskBrush | Setup::MaskStroke | Setup::MaskNewBrush => SETTLE_FRAMES + 3,
                    Setup::CropTurn => SETTLE_FRAMES + 8,
                    Setup::MaskBrushRail => SETTLE_FRAMES + 7,
                    // The drag, its release and the 0.15 s settle.
                    Setup::MaskListMoved => SETTLE_FRAMES + 6,
                    // A view of its own lays the photo out smaller, which
                    // may rebuild the preview before the original renders.
                    Setup::Compare(_) => SETTLE_FRAMES + 6,
                    _ => SETTLE_FRAMES,
                } + match case.guide {
                    Guide::None => 0,
                    // The tutorial opens in frame 2 and Next is tapped every
                    // other frame from frame 4; the springs settle in about
                    // 0.6 s, at most 0.05 s a frame.
                    Guide::Tour(page) => 2 * page + TOUR_SETTLE_FRAMES,
                    // Add is tapped in frame 4 and Next from frame 8.
                    Guide::EffectSlides(page) => 2 * page + 6 + TOUR_SETTLE_FRAMES,
                    // The pointer rests from frame 6, once Portrait's sheet
                    // or the picker has settled; the popup opens 0.45 s later
                    // and fades in.
                    Guide::Popup { .. } => POPUP_POINTER_FRAME + 8,
                };
                // Preset thumbnails render on a worker: wait until the panel
                // has asked for them and they have arrived, so the capture
                // shows them however long rendering takes. A group is opened
                // here, so that its presets' thumbnails are waited for too.
                if case.tab == AppTab::Develop && case.sidebar == SidebarTab::Presets {
                    let opens_group = case.setup == Setup::PresetGroupOpened;
                    if opens_group {
                        context.enable_accesskit();
                    }
                    let mut accessible = None;
                    let started = Instant::now();
                    for warm_frame in 0.. {
                        let find = |label: &str| {
                            named_widget(accessible.as_ref(), label)
                                .unwrap_or_else(|| panic!("{name}: the group {label}"))
                        };
                        let events = match warm_frame {
                            // The sheet of an upright tablet is too short
                            // for the second group: the panel scrolls it to
                            // where the first one is.
                            2 if opens_group => {
                                let shown =
                                    |label| named_widget(accessible.as_ref(), label).is_some();
                                assert!(
                                    shown("Soft contrast") && !shown("Golden hour"),
                                    "{name}: only the first group is open at start"
                                );
                                let first = find("Everyday");
                                vec![
                                    egui::Event::PointerMoved(first),
                                    egui::Event::MouseWheel {
                                        unit: egui::MouseWheelUnit::Point,
                                        delta: egui::vec2(0.0, first.y - find("Landscape").y),
                                        phase: egui::TouchPhase::Move,
                                        modifiers: egui::Modifiers::NONE,
                                    },
                                ]
                            }
                            GROUP_TAP_FRAME if opens_group => tap(find("Landscape")),
                            frame if opens_group && frame == GROUP_TAP_FRAME + 1 => {
                                vec![egui::Event::PointerGone]
                            }
                            _ => Vec::new(),
                        };
                        let mut output = context.run_ui(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    screen,
                                )),
                                time: Some(frame_number as f64 / 10.0),
                                events,
                                ..Default::default()
                            },
                            |ui| eframe::App::ui(&mut app, ui, &mut frame),
                        );
                        accessible = output.platform_output.accesskit_update.take();
                        frame_number += 1;
                        for (id, deltas) in output.textures_delta.set.drain() {
                            for delta in &deltas {
                                renderer.update_texture(&device, &queue, id, delta);
                            }
                        }
                        for id in output.textures_delta.free.drain() {
                            renderer.free_texture(&id);
                        }
                        let shown_from = if opens_group { GROUP_TAP_FRAME + 1 } else { 1 };
                        if warm_frame >= shown_from && !app.presets.thumbnails_rendering() {
                            break;
                        }
                        assert!(
                            started.elapsed() < LIBRARY_TIMEOUT,
                            "{name}: preset thumbnails did not render within {LIBRARY_TIMEOUT:?}"
                        );
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
                let mut final_output = None;
                // The menu cases find what they tap by its accessible name in
                // the frame before.
                let menu_case = matches!(
                    case.setup,
                    Setup::PanelMenu
                        | Setup::MaskMenu
                        | Setup::LibraryFilter
                        | Setup::LibraryPhotoMenu
                        | Setup::LibraryMergeMenu
                        | Setup::LibraryMerge
                );
                // So do the export indicator, the Brand list and the tutorial
                // and popup cases.
                let beside_photo = docked || screen.x > screen.y;
                // A sideways phone's sheet scrolls, so its filter stays on the
                // menu it opens with.
                let tall = screen.y >= 600.0;
                let opens_indicator =
                    case.setup == Setup::ExportProgress && !caps.tasks_run_in_service;
                let reads_labels = menu_case
                    || opens_indicator
                    || scrolled_card.is_some()
                    || matches!(
                        case.setup,
                        Setup::LensBrand
                            | Setup::CropTurn
                            | Setup::PresetGroupOpened
                            | Setup::LibrarySelectByList
                            | Setup::AiUpdate(AiUpdateView::Hovered | AiUpdateView::Asked)
                    )
                    || case.guide != Guide::None;
                // The panel's header holds its ⋯, and a tutorial is about the
                // panel, so the panel shows; an earlier case may have hidden
                // it, and later ones find it as it was.
                let sidebar_was_open =
                    reads_labels.then(|| std::mem::replace(&mut app.develop_ui.sidebar_open, true));
                if reads_labels {
                    context.enable_accesskit();
                }
                // Asked for only now that the panel shows: a tutorial asked
                // for while its screen is not ready is dropped.
                if matches!(case.guide, Guide::Tour(_)) {
                    app.show_tutorial();
                }
                // Add shows the slides as the first time; the picker alone
                // comes as after them.
                if matches!(case.guide, Guide::EffectSlides(page) if page > 0) {
                    app.preferences.guide.tutorials_enabled = true;
                }
                let mut accessible: Option<egui::accesskit::TreeUpdate> = None;
                let mut drag_start = None;
                let mut thumbnail_before_drag = None;
                let mut rail_size_before = None;
                let mut turned_outside = None;
                // On a phone at the largest interface size the crop's corner
                // handles reach all of the canvas the fitted photo leaves.
                let room_outside_crop = !(largest && caps.is_mobile());
                // Waiting for workers takes any number of frames, ten a second:
                // from a whole second on, what turns or blinks with the time
                // is the same in every run.
                frame_number = frame_number.next_multiple_of(10);
                for settle_frame in 0..settle_frames {
                    // An image's card reduces its picture on a worker.
                    if (scrolled_card.is_some() || matches!(case.setup, Setup::Graphic(_)))
                        && settle_frame == settle_frames - 2
                    {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    // The ⋯ button ends the Portrait top bar, inside its
                    // margin; it has settled after two frames. The pointer
                    // then leaves, so nothing shows as hovered.
                    let events = match (case.setup, settle_frame) {
                        (Setup::PortraitMenu, 2) => {
                            let top_bar =
                                crate::ui::develop_viewport::portrait_top_bar_height(&context);
                            tap(egui::pos2(screen.x - 24.0, top_bar * 0.5))
                        }
                        // The overlay layout's New starts the mask selector,
                        // below the sheet's handle or at the top of a sideways
                        // phone's side sheet. The selector has scrolled to the
                        // selected card, so it is scrolled back first.
                        (Setup::MaskPicker, 1 | 4) if !docked => {
                            let exposed = crate::ui::preview::exposed_canvas(&context)
                                .expect("visible canvas");
                            let new = if caps.is_mobile() && screen.x >= screen.y {
                                egui::pos2(exposed.right() + 40.0, exposed.top() + 44.0)
                            } else {
                                egui::pos2(exposed.left() + 40.0, exposed.bottom() + 52.0)
                            };
                            if settle_frame == 4 {
                                tap(new)
                            } else {
                                vec![
                                    egui::Event::PointerMoved(new),
                                    egui::Event::MouseWheel {
                                        unit: egui::MouseWheelUnit::Point,
                                        delta: egui::vec2(2400.0, 0.0),
                                        phase: egui::TouchPhase::Move,
                                        modifiers: egui::Modifiers::NONE,
                                    },
                                ]
                            }
                        }
                        (Setup::MaskPicker, 5) if !docked => vec![egui::Event::PointerGone],
                        (Setup::MaskPicker, 2) if docked => {
                            let list = crate::ui::preview::mask_list_rect(&context)
                                .expect("visible mask list");
                            // New starts the desktop list's last row, before
                            // its overlay, placement and collapse buttons. In
                            // the side strip it is the tile below the handle
                            // and Expand.
                            tap(if list.width() < 100.0 {
                                egui::pos2(
                                    list.center().x,
                                    list.top()
                                        + crate::ui::develop_viewport::HANDLE_STRIP_HEIGHT
                                        + 62.0,
                                )
                            } else {
                                egui::pos2(list.left() + 30.0, list.bottom() - 21.0)
                            })
                        }
                        // The rail's mode button, then a drag up on Size in
                        // two moves (the first only starts the drag), then
                        // a tap on Size. At the largest interface size the
                        // rail first shows in frame 2, which egui hit-tests
                        // only from the next one, so the taps start there.
                        (Setup::MaskBrushRail, 3) => tap(brush_rail_buttons(&context).0),
                        (Setup::MaskBrushRail, 4) => {
                            let size = brush_rail_buttons(&context).1;
                            drag_start = Some(size);
                            rail_size_before = Some(selected_brush_size(&app));
                            vec![egui::Event::PointerMoved(size), pointer_button(size, true)]
                        }
                        (Setup::MaskBrushRail, 5 | 6) => {
                            let rise = if settle_frame == 5 { 20.0 } else { 60.0 };
                            let start = drag_start.expect("Size press");
                            vec![egui::Event::PointerMoved(start - egui::vec2(0.0, rise))]
                        }
                        (Setup::MaskBrushRail, 7) => {
                            let end = drag_start.expect("Size press") - egui::vec2(0.0, 60.0);
                            vec![pointer_button(end, false)]
                        }
                        (Setup::MaskBrushRail, 8) => tap(drag_start.expect("Size press")),
                        (Setup::MaskBrushRail, 9) => vec![egui::Event::PointerGone],
                        // A press on the list's handle, a drag towards the
                        // canvas's bottom left in two moves (the first only
                        // starts the drag), the release, and the pointer
                        // leaves while the list settles.
                        (Setup::MaskListMoved, 2) => {
                            let list = crate::ui::preview::mask_list_rect(&context)
                                .expect("visible mask list");
                            let grip = list.center_top() + egui::vec2(0.0, 8.0);
                            drag_start = Some(grip);
                            vec![egui::Event::PointerMoved(grip), pointer_button(grip, true)]
                        }
                        (Setup::MaskListMoved, 3..=5) => {
                            let exposed = crate::ui::preview::exposed_canvas(&context)
                                .expect("visible canvas");
                            let end = exposed.left_bottom() + egui::vec2(40.0, -40.0);
                            match settle_frame {
                                3 => vec![egui::Event::PointerMoved(
                                    drag_start.expect("handle press").lerp(end, 0.5),
                                )],
                                4 => vec![egui::Event::PointerMoved(end)],
                                _ => vec![pointer_button(end, false)],
                            }
                        }
                        (Setup::MaskListMoved, 6) => vec![egui::Event::PointerGone],
                        // A press in the canvas's upper left corner, off the
                        // fitted photo, and a drag to the right in two moves
                        // (the first only starts the turn), which turns the
                        // photo clockwise. Then a drag to the right on the
                        // wheel, which turns it back in part and stays held.
                        (Setup::CropTurn, 2..=5) if !room_outside_crop => Vec::new(),
                        (Setup::CropTurn, 2) => {
                            let exposed = crate::ui::preview::exposed_canvas(&context)
                                .expect("visible canvas");
                            let start = exposed.left_top() + egui::vec2(6.0, 6.0);
                            drag_start = Some(start);
                            vec![
                                egui::Event::PointerMoved(start),
                                pointer_button(start, true),
                            ]
                        }
                        (Setup::CropTurn, 3 | 4) => {
                            let moved = if settle_frame == 3 { 6.0 } else { 40.0 };
                            let start = drag_start.expect("press outside the crop");
                            vec![egui::Event::PointerMoved(start + egui::vec2(moved, 0.0))]
                        }
                        (Setup::CropTurn, 5) => {
                            let start = drag_start.expect("press outside the crop");
                            vec![pointer_button(start + egui::vec2(40.0, 0.0), false)]
                        }
                        (Setup::CropTurn, 6) => {
                            turned_outside = Some(app.develop.geometry.rotation_degrees);
                            let label = tr("Angle wheel");
                            let wheel = labelled_widget(accessible.as_ref(), label, screen, true)
                                .unwrap_or_else(|| panic!("{name}: a control labelled {label}"));
                            drag_start = Some(wheel);
                            vec![
                                egui::Event::PointerMoved(wheel),
                                pointer_button(wheel, true),
                            ]
                        }
                        (Setup::CropTurn, 7 | 8) => {
                            let moved = if settle_frame == 7 { 10.0 } else { 26.0 };
                            let start = drag_start.expect("press on the wheel");
                            vec![egui::Event::PointerMoved(start + egui::vec2(moved, 0.0))]
                        }
                        (Setup::MaskBrush | Setup::MaskStroke, 2) => {
                            let exposed = crate::ui::preview::exposed_canvas(&context)
                                .expect("visible canvas");
                            let start = exposed.center();
                            drag_start = Some(start);
                            thumbnail_before_drag = Some(app.masks.thumbnail_revision);
                            vec![
                                egui::Event::PointerMoved(start),
                                pointer_button(start, true),
                            ]
                        }
                        // Not before the interface size applies: the sheet folds
                        // only in the Portrait layout.
                        (Setup::MaskNewBrush, 1) => {
                            let actions = MaskStripActions {
                                command: Some(MaskStripCommand::AddComponent(
                                    MaskKind::Brush,
                                    MaskCombineMode::Subtract,
                                )),
                                ..Default::default()
                            };
                            app.apply_mask_strip_actions(&context, &frame, actions);
                            // Its blink follows the wall clock.
                            app.masks.overlay_blink = None;
                            Vec::new()
                        }
                        (Setup::MaskNewBrush, 2) => {
                            let exposed = crate::ui::preview::exposed_canvas(&context)
                                .expect("visible canvas");
                            let start = exposed.center_bottom() - egui::vec2(0.0, 60.0);
                            drag_start = Some(start);
                            vec![
                                egui::Event::PointerMoved(start),
                                pointer_button(start, true),
                            ]
                        }
                        (Setup::MaskBrush | Setup::MaskStroke | Setup::MaskNewBrush, 3) => {
                            let end = drag_start.expect("brush press") + egui::vec2(24.0, 12.0);
                            vec![egui::Event::PointerMoved(end)]
                        }
                        (Setup::MaskBrush | Setup::MaskNewBrush, 4) => {
                            let end = drag_start.expect("brush press") + egui::vec2(24.0, 12.0);
                            vec![pointer_button(end, false), egui::Event::PointerGone]
                        }
                        (Setup::LightRays | Setup::Graphic(_) | Setup::GlowShape, 2) if docked => {
                            vec![
                                egui::Event::PointerMoved(egui::pos2(screen.x - 140.0, 280.0)),
                                egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    delta: egui::vec2(0.0, -2400.0),
                                    phase: egui::TouchPhase::Move,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ]
                        }
                        (Setup::MaskCurve | Setup::LightRays, 2) if screen.x < screen.y => {
                            let exposed = crate::ui::preview::exposed_canvas(&context)
                                .expect("visible canvas");
                            let start = egui::pos2(exposed.center().x, exposed.bottom() + 12.0);
                            drag_start = Some(start);
                            vec![
                                egui::Event::PointerMoved(start),
                                pointer_button(start, true),
                            ]
                        }
                        (Setup::MaskCurve | Setup::LightRays, 3 | 4) if drag_start.is_some() => {
                            let end = egui::pos2(screen.x * 0.5, 220.0);
                            if settle_frame == 3 {
                                vec![egui::Event::PointerMoved(end)]
                            } else {
                                vec![pointer_button(end, false), egui::Event::PointerGone]
                            }
                        }
                        (Setup::PortraitMenu, 3) => vec![egui::Event::PointerGone],
                        // A new window's first frames still move its bars, so
                        // the tap waits for frame 3.
                        (Setup::PanelMenu, 3) => {
                            let more = tr("More actions");
                            tap(labelled_widget(accessible.as_ref(), more, screen, false)
                                .unwrap_or_else(|| panic!("{name}: a ⋯ button labelled {more}")))
                        }
                        // The first mask whose row or card shows whole.
                        (Setup::MaskMenu, 3) => secondary_click(
                            app.masks
                                .stack
                                .masks
                                .iter()
                                .find_map(|mask| {
                                    labelled_widget(accessible.as_ref(), &mask.name, screen, true)
                                })
                                .unwrap_or_else(|| panic!("{name}: a mask's row or card")),
                        ),
                        (Setup::ExportProgress, 3) if opens_indicator => {
                            let chip = format!("{} · 58%", tr("Exporting"));
                            tap(labelled_widget(accessible.as_ref(), &chip, screen, false)
                                .unwrap_or_else(|| panic!("{name}: the indicator {chip}")))
                        }
                        (Setup::LibraryPhotoMenu, 5) if caps.is_mobile() => {
                            let find = |label: &str| {
                                labelled_widget(accessible.as_ref(), label, screen, false)
                            };
                            tap(find(tr("More"))
                                .or_else(|| find(tr("More selection actions")))
                                .unwrap_or_else(|| panic!("{name}: the selection's More")))
                        }
                        // The first reviewed photo that shows whole. A tap
                        // selects it.
                        (Setup::LibraryPhotoMenu, 3) => {
                            let photo = LIBRARY_REVIEWS
                                .iter()
                                .find_map(|(photo, ..)| {
                                    labelled_widget(accessible.as_ref(), photo, screen, true)
                                })
                                .unwrap_or_else(|| panic!("{name}: a reviewed photo"));
                            if caps.is_mobile() {
                                tap(photo)
                            } else {
                                secondary_click(photo)
                            }
                        }
                        // Selects all photos and opens the merges, which a
                        // phone's bar has in More, then Long exposure. A
                        // control that is missing leaves the last one unshown.
                        (Setup::LibraryMergeMenu | Setup::LibraryMerge, 3 | 6 | 9 | 12) => {
                            let find = |label: &str| {
                                labelled_widget(accessible.as_ref(), label, screen, false)
                            };
                            let long_exposure = find(tr("Long exposure"));
                            let control = match settle_frame {
                                3 => find(tr("Select all")),
                                6 => find(tr("Merge"))
                                    .or_else(|| find(tr("More")))
                                    .or_else(|| find(tr("More selection actions"))),
                                9 if long_exposure.is_none() => find(tr("Merge")),
                                _ => long_exposure.filter(|_| case.setup == Setup::LibraryMerge),
                            };
                            control.map_or_else(Vec::new, tap)
                        }
                        (Setup::LibraryFilter, 3 | 6) if settle_frame == 3 || tall => {
                            let control = tr(if settle_frame == 3 {
                                "Sort & filter"
                            } else {
                                "Color label"
                            });
                            tap(labelled_widget(accessible.as_ref(), control, screen, false)
                                .unwrap_or_else(|| panic!("{name}: a control labelled {control}")))
                        }
                        (
                            Setup::AiUpdate(AiUpdateView::Hovered | AiUpdateView::Asked)
                            | Setup::LibrarySelectByList,
                            3,
                        ) => {
                            let control = tr(match case.setup {
                                Setup::LibrarySelectByList => "Select by list",
                                _ => "Update AI results",
                            });
                            let control =
                                labelled_widget(accessible.as_ref(), control, screen, false)
                                    .unwrap_or_else(|| {
                                        panic!("{name}: a control labelled {control}")
                                    });
                            if case.setup == Setup::AiUpdate(AiUpdateView::Hovered) {
                                vec![egui::Event::PointerMoved(control)]
                            } else {
                                tap(control)
                            }
                        }
                        (Setup::LibrarySelectByList, 6) => vec![egui::Event::Paste(
                            "DSC08055, DSC08058.ARW\n8061 DSC09999".to_owned(),
                        )],
                        (
                            Setup::PanelMenu
                            | Setup::MaskMenu
                            | Setup::LibraryPhotoMenu
                            | Setup::ExportProgress,
                            4,
                        )
                        | (Setup::LibraryPhotoMenu, 6)
                        | (Setup::LibraryMergeMenu | Setup::LibraryMerge, 4 | 7 | 10 | 13)
                        | (Setup::LibraryFilter, 4 | 7) => {
                            vec![egui::Event::PointerGone]
                        }
                        // A sheet shows only the head of the card, so the
                        // card scrolls until its Brand list is where the
                        // mode selector was, or at mid-height where larger
                        // text has left the selector outside a docked panel.
                        (Setup::LensBrand, 3) => {
                            let find = |label: &str, within: egui::Vec2| {
                                labelled_widget(accessible.as_ref(), label, within, false)
                            };
                            let brand = find(tr("Brand"), egui::Vec2::splat(f32::MAX))
                                .unwrap_or_else(|| panic!("{name}: a list labelled Brand"));
                            let target = find(tr("Profile"), screen)
                                .unwrap_or(egui::pos2(brand.x, screen.y * 0.5));
                            vec![
                                egui::Event::PointerMoved(target),
                                egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    delta: egui::vec2(0.0, target.y - brand.y),
                                    phase: egui::TouchPhase::Move,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ]
                        }
                        (Setup::LensBrand, 6) => {
                            let brand = tr("Brand");
                            tap(labelled_widget(accessible.as_ref(), brand, screen, true)
                                .unwrap_or_else(|| panic!("{name}: a list labelled {brand}")))
                        }
                        (Setup::LensBrand, 9) => {
                            tap(labelled_widget(accessible.as_ref(), "Nikon", screen, false)
                                .unwrap_or_else(|| panic!("{name}: the brand Nikon in the list")))
                        }
                        (Setup::LensBrand, 10) => vec![egui::Event::PointerGone],
                        // Beside the photo an earlier case may have left the
                        // panel scrolled, so it is scrolled back to its top
                        // first, where the Light card is.
                        (_, 1) if scrolled_card.is_some() && beside_photo => {
                            let exposed = crate::ui::preview::exposed_canvas(&context)
                                .expect("visible canvas");
                            let panel = egui::pos2(exposed.right() + 40.0, exposed.center().y);
                            vec![
                                egui::Event::PointerMoved(panel),
                                egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    delta: egui::vec2(0.0, 10_000.0),
                                    phase: egui::TouchPhase::Move,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ]
                        }
                        // The panel scrolls until the case's card is at its top,
                        // where the Light card is beside the photo or below
                        // the sheet's handle, and again while the card opens:
                        // the smallest windows show its list only then. Cards
                        // are found by their switch or title: an earlier case
                        // may have folded the Light card, and a folded card
                        // without edits has no switch.
                        (_, 3 | 10 | 14) if let Some(card) = scrolled_card => {
                            let find = |label: &str| {
                                named_widget(accessible.as_ref(), label)
                                    .unwrap_or_else(|| panic!("{name}: a control named {label}"))
                            };
                            // The parametric curve is a group at the end of
                            // its card.
                            let group = case.setup == Setup::ParametricCurve
                                && !(beside_photo && settle_frame == 3);
                            let card = find(if group { tr("Parametric curve") } else { card });
                            let top = *drag_start.get_or_insert_with(|| {
                                if beside_photo {
                                    find(tr("Light"))
                                } else {
                                    let handle = find(tr("Collapse tools"));
                                    egui::pos2(card.x, handle.y + 32.0)
                                }
                            });
                            // Beside the photo there is room for its graph
                            // above it.
                            let top = if group && beside_photo {
                                egui::pos2(top.x, screen.y * 0.7)
                            } else {
                                top
                            };
                            vec![
                                egui::Event::PointerMoved(top),
                                egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    delta: egui::vec2(0.0, top.y - card.y),
                                    phase: egui::TouchPhase::Move,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ]
                        }
                        // Beside the photo the card is folded: its title,
                        // left of the switch, unfolds it.
                        (_, 8) if let Some(card) = scrolled_card.filter(|_| beside_photo) => {
                            let switch = labelled_widget(accessible.as_ref(), card, screen, true)
                                .unwrap_or_else(|| panic!("{name}: the switch of the {card} card"));
                            tap(switch - egui::vec2(200.0, 0.0))
                        }
                        (Setup::ParametricCurve, 18) => {
                            let title = tr("Parametric curve");
                            tap(labelled_widget(accessible.as_ref(), title, screen, true)
                                .unwrap_or_else(|| panic!("{name}: the group {title}")))
                        }
                        (Setup::LutFolder, 18) => {
                            tap(labelled_widget(accessible.as_ref(), "Film", screen, false)
                                .unwrap_or_else(|| panic!("{name}: the folder Film in the list")))
                        }
                        (_, 19) if scrolled_card.is_some() => vec![egui::Event::PointerGone],
                        (Setup::MaskPicker, 3) if docked => vec![egui::Event::PointerGone],
                        // Portrait's sheet shows Object only once it is
                        // scrolled: to where Subject is.
                        (Setup::MasksEmpty, 3)
                            if matches!(case.guide, Guide::Popup { .. }) && !beside_photo =>
                        {
                            let [subject, object] = ["Subject", "Object"].map(|label| {
                                labelled_widget(accessible.as_ref(), tr(label), screen, false)
                                    .unwrap_or_else(|| panic!("{name}: the mask kind {label}"))
                            });
                            vec![
                                egui::Event::PointerMoved(subject),
                                egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    delta: egui::vec2(0.0, subject.y - object.y),
                                    phase: egui::TouchPhase::Move,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ]
                        }
                        _ => guide_events(case.guide, settle_frame, accessible.as_ref(), screen)
                            .unwrap_or_else(|label| panic!("{name}: a control labelled {label}")),
                    };
                    // The dialog has shown for a frame by now.
                    if case.setup == Setup::LibraryExporting && settle_frame == 1 {
                        app.library.clear_selection();
                    }
                    // Usage totals are wall-clock time: restarted every frame
                    // from zero, they read 0s however long the review takes.
                    // A running editing timer stays running.
                    app.usage.app_persisted = Duration::ZERO;
                    app.usage.app_started_at = Instant::now();
                    app.usage.raw_accumulated = Duration::ZERO;
                    if let Some(started) = &mut app.usage.raw_active_since {
                        *started = Instant::now();
                    }
                    let mut output = context.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                            time: Some(frame_number as f64 / 10.0),
                            events,
                            ..Default::default()
                        },
                        |ui| eframe::App::ui(&mut app, ui, &mut frame),
                    );
                    if reads_labels {
                        accessible = output.platform_output.accesskit_update.take();
                    }
                    // The tapped brand shows without a lens, and the applied
                    // profile was neither replaced nor corrected again.
                    if case.setup == Setup::LensBrand && settle_frame == settle_frames - 1 {
                        let lens = &app.develop.lens_correction;
                        assert!(
                            lens.shown_maker() == "Nikon" && lens.shown_model().is_empty(),
                            "{name}: the card shows the tapped brand and no lens"
                        );
                        assert!(
                            lens.selected_lens().map(|lens| lens.label())
                                == lens.catalog.auto_match.as_ref().map(|lens| lens.label())
                                && lens.applied
                                && !app.develop.lens_correction_dirty,
                            "{name}: a brand alone keeps the applied profile"
                        );
                    }
                    // The tapped group is open and the one from the start closed.
                    if case.setup == Setup::PresetGroupOpened && settle_frame == settle_frames - 1 {
                        let shown = |label| named_widget(accessible.as_ref(), label).is_some();
                        assert!(
                            shown("Golden hour") && shown("Everyday") && !shown("Soft contrast"),
                            "{name}: opening a group closes the other one"
                        );
                    }
                    // The menu shows its export row, a photo's and the
                    // filter their color labels, and the merges their last
                    // one, which can be chosen.
                    if menu_case && settle_frame == settle_frames - 1 {
                        let row = match case.setup {
                            Setup::LibraryFilter if !tall => tr("Rating"),
                            Setup::MaskMenu => tr("Export mask…"),
                            Setup::LibraryPhotoMenu | Setup::LibraryFilter => tr("Green"),
                            Setup::LibraryMergeMenu => tr("Burst denoise"),
                            Setup::LibraryMerge => tr("Light trails"),
                            _ => tr("Export masks…"),
                        };
                        assert!(
                            accessible.as_ref().is_some_and(|update| update
                                .nodes
                                .iter()
                                .any(|(_, node)| node.label() == Some(row) && !node.is_disabled())),
                            "{name}: the menu offers {row}"
                        );
                    }
                    // The tutorial reached its page.
                    if let (Guide::Tour(page @ 1..) | Guide::EffectSlides(page @ 1..), true) =
                        (case.guide, settle_frame == settle_frames - 1)
                    {
                        // A label's text is its node's value.
                        let shown = |label: &str| {
                            accessible.as_ref().is_some_and(|update| {
                                update.nodes.iter().any(|(_, node)| {
                                    node.label() == Some(label) || node.value() == Some(label)
                                })
                            })
                        };
                        assert!(
                            if page == 1 {
                                shown(tr("Close tutorial"))
                            } else {
                                (page..=MAX_GUIDE_PAGES).any(|count| {
                                    shown(&crate::i18n::tr_fmt(
                                        "Page {page} of {count}",
                                        &[("page", &page), ("count", &count)],
                                    ))
                                })
                            },
                            "{name}: the tutorial shows page {page}"
                        );
                    }
                    if case.setup == Setup::MaskStroke && settle_frame == settle_frames - 1 {
                        assert!(
                            crate::app::canvas_gesture::clears_surfaces(&context),
                            "{name}: the stroke clears the screen"
                        );
                    }
                    if case.setup == Setup::MaskBrush && settle_frame == 3 {
                        assert!(
                            app.masks.interaction_dirty_layer.is_some(),
                            "{name}: brush is drawing"
                        );
                        assert_eq!(
                            Some(app.masks.thumbnail_revision),
                            thumbnail_before_drag,
                            "{name}: reuse thumbnails during the stroke"
                        );
                        assert_ne!(
                            app.masks.overlay_revision, app.masks.thumbnail_revision,
                            "{name}: coverage follows the stroke"
                        );
                    }
                    if case.setup == Setup::MaskBrush && settle_frame == settle_frames - 1 {
                        assert_eq!(
                            app.masks.thumbnail_revision, app.masks.overlay_revision,
                            "{name}: refresh thumbnails after release"
                        );
                    }
                    if case.setup == Setup::MaskNewBrush && settle_frame == settle_frames - 1 {
                        let brush = app.masks.stack.selected_component();
                        assert!(
                            brush.is_some_and(|brush| brush.geometry.is_initialized()),
                            "{name}: a stroke low on the photo paints"
                        );
                    }
                    // The drag reached the handle and moved the list.
                    if case.setup == Setup::MaskListMoved && settle_frame == settle_frames - 1 {
                        assert_eq!(
                            app.preferences.mask_list_corner,
                            MaskListCorner::BottomLeft,
                            "{name}: the drag moves the list to the bottom left"
                        );
                        let canvas =
                            crate::ui::preview::exposed_canvas(&context).expect("visible canvas");
                        let list = crate::ui::preview::mask_list_rect(&context)
                            .expect("visible mask list");
                        assert!(
                            list.center().x < canvas.center().x
                                && canvas.bottom() - list.bottom() <= 24.0,
                            "{name}: the list settles at the canvas's bottom left"
                        );
                    }
                    // Both drags turned the photo: the first, where it has
                    // room, clockwise, the second by the 16 points after its
                    // start, two degrees.
                    if case.setup == Setup::CropTurn && settle_frame == settle_frames - 1 {
                        let outside = turned_outside.expect("the first drag ended");
                        assert!(
                            outside > 1.0 || !room_outside_crop,
                            "{name}: a drag outside the crop turns the photo, not {outside}°"
                        );
                        let turned = app.develop.geometry.rotation_degrees - outside;
                        assert!(
                            (turned + 2.0).abs() < 0.06,
                            "{name}: the wheel turns the photo back by 2°, not {turned}°"
                        );
                    }
                    // The script reached the rail: otherwise a moved rail
                    // would leave the case passing without running it.
                    if case.setup == Setup::MaskBrushRail && settle_frame == settle_frames - 1 {
                        assert_eq!(
                            app.masks.brush_mode,
                            BrushMode::Erase,
                            "{name}: the mode button switches to Eraser"
                        );
                        assert!(
                            Some(selected_brush_size(&app)) > rail_size_before,
                            "{name}: dragging Size up enlarges the brush"
                        );
                        let slider = egui::LayerId::new(
                            egui::Order::Middle,
                            egui::Id::new("mask-quick-controls-slider"),
                        );
                        assert!(
                            context.memory(|memory| memory.areas().visible_last_frame(&slider)),
                            "{name}: a tap on Size opens its slider"
                        );
                    }
                    frame_number += 1;
                    for (id, deltas) in output.textures_delta.set.drain() {
                        for delta in &deltas {
                            renderer.update_texture(&device, &queue, id, delta);
                        }
                    }
                    // Keep the final frame's frees until after its render submission.
                    if let Some(mut previous) = final_output.replace(output) {
                        for id in previous.textures_delta.free.drain() {
                            renderer.free_texture(&id);
                        }
                    }
                }
                let mut output = final_output.unwrap();
                // The next case starts without the menu, the tutorial, the
                // popup or the original.
                if reads_labels {
                    context.disable_accesskit();
                }
                if case.guide != Guide::None {
                    app.ui.guide = Default::default();
                    app.set_feature_popups_enabled(false);
                    app.preferences.guide.tutorials_enabled = false;
                }
                if let Some(open) = sidebar_was_open {
                    app.develop_ui.sidebar_open = open;
                }
                app.library.dismiss_selection_dialog();
                if matches!(case.setup, Setup::LibraryMergeMenu | Setup::LibraryMerge) {
                    app.library.clear_selection();
                }
                // Each call leaves one page of the sheet.
                while moduwu_design::dismiss_menu_sheet(&context) {}
                eframe::egui::Popup::close_all(&context);
                app.ui.announcements = Default::default();
                app.hide_original_preview();
                if case.setup == Setup::MasksDocked {
                    crate::app::preview_visibility::PreviewVisibility::toggle_mask_overlay(
                        &context,
                    );
                }
                if case.setup == Setup::LightRays {
                    app.masks.stack.masks[1].effect_components.pop();
                }
                app.develop_ui.effect_graphics.crop = None;
                if let Setup::AiUpdate(_) = case.setup {
                    app.masks.stack.global_effects.pop();
                    app.develop_ui.ai_update_prompt = false;
                }
                if case.setup == Setup::RenderedPhoto {
                    app.develop.current_label =
                        Some(documents[case.document as usize].label.to_owned());
                }
                if case.setup == Setup::MaskNewBrush {
                    app.masks.stack = documents[case.document as usize].masks.clone();
                    app.masks.stop_awaiting_draw();
                    app.reset_edit_history();
                    app.set_develop_sheet_size(SheetSize::Auto);
                    app.preview.zoom = 1.0;
                    app.preview.center = [0.5, 0.5];
                }
                if case.setup == Setup::RetouchStrokes {
                    app.install_remove_edits(Arc::default());
                    app.inpaint.picking_strokes = false;
                }
                if original_color_raw.is_some() {
                    app.develop.loaded_raw = original_color_raw;
                }
                if let Some((lens_correction, memory)) = before_lens_brand {
                    app.develop.lens_correction = lens_correction;
                    context.memory_mut(|current| *current = memory);
                }
                if let Some(memory) = before_card {
                    match case.setup {
                        Setup::LutFolder | Setup::LutMissing => {
                            app.install_look_lut(None);
                            app.preferences.lut_folder = None;
                            app.open_lut_folder();
                        }
                        Setup::CameraMatchImage => {
                            app.install_camera_match(crate::pipeline::camera_look::CameraMatch::Off)
                        }
                        _ => {}
                    }
                    app.reset_edit_history();
                    context.memory_mut(|current| *current = memory);
                }
                if let Some(memory) = before_mask_scroll {
                    context.memory_mut(|current| *current = memory);
                }
                app.develop_ui.side_panel_tab = crate::app::SidePanelTab::History;
                app.export.task = None;
                app.export.batch = None;
                // Messages wait up to a second for what the task says itself.
                app.task_service = TaskServiceState::default();
                // The next cases edit no file, so nothing saves during them.
                app.persistence.sidecar_target = None;
                if case.setup == Setup::DamagedSidecar {
                    app.persistence.sidecar_failed_revision = None;
                    app.persistence.sidecar_recovery = None;
                    app.persistence.sidecar_save_error_dialog = None;
                    app.ui.notice = None;
                }
                if case.setup == Setup::ExportFrame {
                    app.apply_frame_action(crate::app::FrameAction::SetEnabled(false));
                    app.apply_frame_action(crate::app::FrameAction::Configure(
                        crate::app::FrameConfig::default(),
                    ));
                }
                app.foreground_operation = None;
                app.ai.consent = None;
                app.ui.unsupported_file_dialog = None;
                drop(ai_progress_sender);
                if matches!(case.setup, Setup::FirstRun(_)) {
                    app.preferences.onboarding_completed = true;
                    app.ui.setup = None;
                }
                if matches!(
                    case.setup,
                    Setup::EditHistory | Setup::Snapshots | Setup::SnapshotName
                ) {
                    app.persistence.snapshots = SnapshotState::default();
                    app.develop.exposure = original_exposure;
                    app.reset_edit_history();
                    app.mark_pipeline_dirty();
                }
                let jobs = context.tessellate(output.shapes, context.pixels_per_point());
                if case.tab == AppTab::Develop {
                    assert!(
                        jobs.iter().any(|job| matches!(
                            &job.primitive, egui::epaint::Primitive::Mesh(mesh)
                                if mesh.texture_id == image_id && !mesh.indices.is_empty()
                        )),
                        "{name}: the actual GPU preview must be painted"
                    );
                }
                let path = output_dir.join(&name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                save_snapshot(
                    &device,
                    &queue,
                    &mut renderer,
                    &jobs,
                    size,
                    ui_scale.zoom_factor(),
                    &path,
                );
                for id in output.textures_delta.free.drain() {
                    renderer.free_texture(&id);
                }
                if matches!(
                    case.setup,
                    Setup::MaskStroke | Setup::CropTurn | Setup::AiUpdate(AiUpdateView::Hovered)
                ) || matches!(case.guide, Guide::Popup { .. })
                {
                    // Ends the stroke or the wheel's drag, which the next case
                    // starts without, and takes the pointer off the popup's
                    // control or the AI update button.
                    let mut released = context.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                            time: Some(frame_number as f64 / 10.0),
                            events: vec![
                                pointer_button(egui::Pos2::ZERO, false),
                                egui::Event::PointerGone,
                            ],
                            ..Default::default()
                        },
                        |ui| eframe::App::ui(&mut app, ui, &mut frame),
                    );
                    frame_number += 1;
                    for (id, deltas) in released.textures_delta.set.drain() {
                        for delta in &deltas {
                            renderer.update_texture(&device, &queue, id, delta);
                        }
                    }
                    for id in released.textures_delta.free.drain() {
                        renderer.free_texture(&id);
                    }
                }
                if case.setup == Setup::FocusOverlay {
                    app.develop.geometry = original_geometry;
                    app.reset_edit_history();
                }
                if case.setup == Setup::CropTurn {
                    app.develop.geometry = original_geometry;
                    app.develop_ui.crop_constraint_reference = None;
                    app.reset_edit_history();
                    app.note_geometry_changed();
                    context.memory_mut(|memory| {
                        if let Some(focused) = memory.focused() {
                            memory.surrender_focus(focused);
                        }
                    });
                }
                count += 1;
                eprintln!("[{count}/{}] {}", filenames.len(), path.display());
            }
            if let Some((document, _)) = open {
                documents[document as usize].pipeline = Some(take_document_pipeline(&mut app));
            }
        }
    }
    assert_eq!(count, filenames.len());
}

/// More pages than a tutorial has on a phone, where each thing it points at
/// takes a page, or the effect picker slides.
const MAX_GUIDE_PAGES: usize = 40;
/// Frames a tutorial's motion takes to settle after it opens or turns a
/// page.
const TOUR_SETTLE_FRAMES: usize = 16;
/// The frame a popup case moves the pointer onto its control, once the
/// picker it opens or Portrait's sheet has settled.
const POPUP_POINTER_FRAME: usize = 6;

/// The events of `guide` in settle frame `frame`: Next tapped every other
/// frame from frame 4, once the tutorial shows, until its page shows, then
/// the pointer leaves; or the picker opened in frame 2 and the pointer moved
/// onto the popup's control once it shows. Controls are found by their
/// accessible name in `update`, from the frame before; the error is the name
/// missing.
fn guide_events(
    guide: Guide,
    frame: usize,
    update: Option<&egui::accesskit::TreeUpdate>,
    screen: egui::Vec2,
) -> Result<Vec<egui::Event>, &'static str> {
    let find = |label: &'static str| {
        let label = tr(label);
        labelled_widget(update, label, screen, false).ok_or(label)
    };
    Ok(match guide {
        Guide::None => Vec::new(),
        Guide::Tour(page) if frame >= 4 && frame.is_multiple_of(2) && frame / 2 <= page => {
            tap(find("Next")?)
        }
        Guide::Tour(page) if page > 1 && frame == 2 * page + 1 => vec![egui::Event::PointerGone],
        Guide::Tour(_) => Vec::new(),
        // Portrait's Add tab, which the largest interface size shows late, or
        // the panel's button.
        Guide::EffectSlides(_) if frame == 4 => {
            tap(find("Add photo effect").or_else(|_| find("Add effect"))?)
        }
        Guide::EffectSlides(page)
            if frame >= 8 && frame.is_multiple_of(2) && frame / 2 < page + 3 =>
        {
            tap(find("Next")?)
        }
        Guide::EffectSlides(page) if frame == 2 * page + 5 => vec![egui::Event::PointerGone],
        Guide::EffectSlides(_) => Vec::new(),
        Guide::Popup {
            opener: Some(opener),
            ..
        } if frame == 2 => tap(find(opener)?),
        Guide::Popup { control, .. } if frame == POPUP_POINTER_FRAME => {
            vec![egui::Event::PointerMoved(find(control)?)]
        }
        Guide::Popup { .. } => Vec::new(),
    })
}

/// The centres of the Portrait brush rail's mode and Size buttons: its first
/// slot, and the first below the divider (`quick_controls.rs` lays out 48 pt
/// slots with an 8 pt divider gap after the mode).
fn brush_rail_buttons(context: &egui::Context) -> (egui::Pos2, egui::Pos2) {
    let rail = context
        .memory(|memory| memory.area_rect(egui::Id::new("mask-quick-controls")))
        .expect("brush rail on the photo");
    let x = rail.center().x;
    (
        egui::pos2(x, rail.top() + 24.0),
        egui::pos2(x, rail.top() + 48.0 + 8.0 + 24.0),
    )
}

/// The size of the selected Brush component.
fn selected_brush_size(app: &CalibRawApp) -> f32 {
    match app.masks.stack.selected_component().map(|c| &c.geometry) {
        Some(MaskGeometry::Brush { size, .. }) => *size,
        _ => panic!("a Brush component is selected"),
    }
}

/// The events of a tap at `position`.
fn tap(position: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(position),
        pointer_button(position, true),
        pointer_button(position, false),
    ]
}

/// The events of a secondary click at `position`, which opens a context menu.
fn secondary_click(position: egui::Pos2) -> Vec<egui::Event> {
    let button = |pressed| egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![
        egui::Event::PointerMoved(position),
        button(true),
        button(false),
    ]
}

/// The centre of the topmost widget in `update` whose accessible name is
/// `label` and that shows on a `screen` of this size: its centre, or with
/// `whole` all of it, a card a strip scrolled half out of view being covered
/// at its edge. A panel's ⋯ ends its header, above those of its sections;
/// a phone's top bar lets its last button reach into the window's margin.
fn labelled_widget(
    update: Option<&egui::accesskit::TreeUpdate>,
    label: &str,
    screen: egui::Vec2,
    whole: bool,
) -> Option<egui::Pos2> {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, screen);
    update?
        .nodes
        .iter()
        .filter(|(_, node)| node.label() == Some(label))
        .filter_map(|(_, node)| node.bounds())
        .map(|bounds| {
            egui::Rect::from_min_max(
                egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
            )
        })
        .filter(|rect| {
            if whole {
                screen.contains_rect(*rect)
            } else {
                screen.contains(rect.center())
            }
        })
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .map(|rect| rect.center())
}

/// The centre of the topmost control or text named `label`, which may be
/// scrolled out of view. A text is its node's value.
fn named_widget(update: Option<&egui::accesskit::TreeUpdate>, label: &str) -> Option<egui::Pos2> {
    update?
        .nodes
        .iter()
        .filter(|(_, node)| node.label() == Some(label) || node.value() == Some(label))
        .filter_map(|(_, node)| node.bounds())
        .min_by(|a, b| a.y0.total_cmp(&b.y0))
        .map(|bounds| {
            egui::pos2(
                ((bounds.x0 + bounds.x1) * 0.5) as f32,
                ((bounds.y0 + bounds.y1) * 0.5) as f32,
            )
        })
}

fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Opens `document` in `app` with its edits and a fresh history, and returns
/// the texture its preview is painted with.
fn open_document(
    app: &mut CalibRawApp,
    document: &mut ReviewDocument,
    device: &wgpu::Device,
    renderer: &mut Renderer,
) -> egui::TextureId {
    app.develop.loaded_raw = Some(Arc::clone(&document.raw));
    app.develop.preview_raw = Some(Arc::clone(&document.raw));
    app.develop.original_raw = Some(Arc::clone(&document.raw));
    app.develop.current_label = Some(document.label.to_owned());
    app.develop.image_status = format!(
        "{} · {} × {}",
        document.label, document.raw.width, document.raw.height
    );
    app.masks.stack = document.masks.clone();
    app.reset_edit_history();
    let presented = PreviewPipeline::register(
        document.pipeline.take().expect("document pipeline is free"),
        device,
        renderer,
        &app.preview.retired_textures,
    );
    let image_id = presented.texture();
    app.preview.gpu_pipeline = Some(presented.into());
    image_id
}

fn take_document_pipeline(app: &mut CalibRawApp) -> RawGpuPipeline {
    app.preview
        .gpu_pipeline
        .take()
        .expect("retain reusable scene pipeline")
        .into_gpu()
        .expect("the reusable scene graph is idle")
}

/// Runs frames until the listed photos have their previews, so a capture
/// does not depend on how long scans and preview extraction take.
///
/// In the media library a loaded preview brings the sidecar's badges, which
/// replace the reviews the caller shows afterwards, so no load may still be
/// running then. The background pass finishes before the grid is drawn, so
/// no frame depends on how far the pass got. A tile then shows its preview
/// kept in memory, and asks for the decoded one only where their sizes
/// differ, until its preview has the decoded size.
fn wait_for_library(
    app: &mut CalibRawApp,
    context: &egui::Context,
    count: usize,
    run_frame: &mut impl FnMut(&mut CalibRawApp),
) {
    let started = Instant::now();
    while app.library.is_scanning()
        || app
            .library
            .thumbnail_background_progress()
            .is_some_and(|progress| progress.stage == crate::ui::library::ThumbnailStage::Previews)
    {
        assert!(
            started.elapsed() < LIBRARY_TIMEOUT,
            "the review library did not load within {LIBRARY_TIMEOUT:?}"
        );
        app.library.poll(context);
        std::thread::sleep(Duration::from_millis(20));
    }
    let loaded = |app: &CalibRawApp| {
        let entries = app.library.filmstrip_entry_indices();
        entries.len() == count
            && entries.iter().all(|index| {
                app.library.filmstrip_item(*index).is_some_and(|item| {
                    item.texture.as_ref().is_some_and(|texture| {
                        let [width, height] = texture.size();
                        item.thumbnail_size == Some([width as u32, height as u32])
                    })
                })
            })
    };
    while !loaded(app) {
        assert!(
            started.elapsed() < LIBRARY_TIMEOUT,
            "the review library did not load within {LIBRARY_TIMEOUT:?}"
        );
        run_frame(app);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Changes whose rows show their sliders and switches.
fn review_batch_edit() -> BatchEdit {
    BatchEdit {
        ai_denoise: Some(BatchAiDenoise::On { amount: 0.8 }),
        rotation: Some(BatchRotation::CounterClockwise),
        lens: Some(BatchLens::On {
            corrections: crate::pipeline::LensfunCorrections::default(),
            chromatic_aberration: None,
        }),
        tone: ToneShift {
            exposure: 0.35,
            shadows: 20.0,
            ..ToneShift::default()
        },
        white_balance: Some(crate::pipeline::WhiteBalance::Custom {
            kelvin: 5200.0,
            tint: 4.0,
            older_reader_offsets: [0.0, 0.0],
        }),
        ..BatchEdit::default()
    }
}

/// Shows an export of the open photo halfway through its tiles.
fn show_review_export(app: &mut CalibRawApp, context: &egui::Context) {
    // The tips start from the clock; the capture shows a fixed one.
    app.ui.progress_tips.next = 1;
    // Rendering the tiles after the AI denoise.
    let steps = app.develop.loaded_raw.as_deref().map(|raw| {
        let plan = ExportPlan::for_edit(raw, &ExposureParams::default(), &MaskStack::default());
        let mut steps = ExportSteps::new(true, plan);
        steps.begin(ExportStage::Tiles);
        steps
    });
    let tiles = app.develop.loaded_raw.as_deref().map(|raw| {
        let mut tiles = TileMap::new(Some(review_thumbnail(context, raw)));
        tiles.set_layout(&review_tile_layout(raw));
        tiles.set_stage(TileStage::Rendering { completed: 14 });
        tiles
    });
    // No worker: the task stays where it is set.
    app.export.task = Some(ExportTask {
        kind: ExportTaskKind::Single,
        cancellation: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        receiver: None,
        output: None,
        progress: 14.0 / 24.0,
        phase: crate::i18n::tr_fmt(
            "Rendering tile {completed_tiles}/{total_tiles}",
            &[("completed_tiles", &14), ("total_tiles", &24)],
        ),
        completed: 0,
        total: 1,
        completed_tiles: 14,
        total_tiles: 24,
        step: None,
        steps,
        tiles,
        cancelling: false,
        publish_folder: None,
    });
}

/// The tiles of an export of `raw`: 24 of them for the landscape scene.
fn review_tile_layout(raw: &LoadedRaw) -> ExportTileLayout {
    const EDGE: u32 = 128;
    let tiles = (0..raw.height)
        .step_by(EDGE as usize)
        .flat_map(|y| (0..raw.width).step_by(EDGE as usize).map(move |x| [x, y]))
        .map(|[x, y]| NativeRect {
            x,
            y,
            width: EDGE.min(raw.width - x),
            height: EDGE.min(raw.height - y),
        })
        .collect();
    ExportTileLayout {
        source_size: [raw.width, raw.height],
        geometry: GeometryTransform::default(),
        tiles,
        region: NativeRect {
            x: 0,
            y: 0,
            width: raw.width,
            height: raw.height,
        },
    }
}

/// The Library's thumbnail of the scene of `raw`.
fn review_thumbnail(context: &egui::Context, raw: &LoadedRaw) -> Thumbnail {
    let size = [raw.width, raw.height];
    let extent = size.map(|edge| edge as usize);
    let rgb: Vec<u8> = scene_rgb(extent[0], extent[1], 0.0)
        .into_iter()
        .map(|linear| (linear.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8)
        .collect();
    Thumbnail {
        texture: context.load_texture(
            "review-thumbnail",
            egui::ColorImage::from_rgb(extent, &rgb),
            egui::TextureOptions::LINEAR,
        ),
        size,
    }
}

/// Several masks with components of each combine mode and effects of their
/// own, and photo effects: the populated Masks and Edit states.
fn edited_masks() -> MaskStack {
    let mut masks = MaskStack::default();
    let mut add = |kind: MaskKind,
                   name: &str,
                   exposure: f32,
                   components: &[(MaskKind, MaskCombineMode)],
                   effects: &[MaskEffect]| {
        let (mask, _) = masks
            .add_mask(kind, &MaskNames::ENGLISH)
            .expect("add review mask");
        for (kind, combine) in components {
            masks
                .add_component(*kind, *combine, &MaskNames::ENGLISH)
                .expect("add review mask component");
        }
        let mask = &mut masks.masks[mask];
        for component in &mut mask.components {
            match &mut component.geometry {
                MaskGeometry::Linear {
                    initialized,
                    start,
                    end,
                    ..
                } => {
                    *initialized = true;
                    *start = [0.5, 0.62];
                    *end = [0.5, 0.34];
                }
                MaskGeometry::Radial {
                    initialized,
                    center,
                    ..
                } => {
                    *initialized = true;
                    *center = [0.82, 0.74];
                }
                MaskGeometry::Brush {
                    size,
                    feather,
                    dabs,
                    ..
                } => {
                    dabs.push(crate::pipeline::BrushDab {
                        center: [0.68, 0.78],
                        opacity: 1.0,
                        size: *size,
                        feather: *feather,
                    });
                }
                MaskGeometry::Fullscreen => {}
                _ => unreachable!("review mask geometry needs a placed shape"),
            }
        }
        mask.name = name.to_owned();
        mask.adjustments.exposure = exposure;
        mask.effect_components = effects.iter().copied().map(EffectComponent::new).collect();
    };
    add(
        MaskKind::Linear,
        "Sky",
        -0.4,
        &[(MaskKind::Radial, MaskCombineMode::Subtract)],
        &[MaskEffect::Glow],
    );
    add(
        MaskKind::Radial,
        "Foreground light on the meadow by the river",
        0.35,
        &[
            (MaskKind::Brush, MaskCombineMode::Add),
            (MaskKind::Linear, MaskCombineMode::Subtract),
        ],
        &[MaskEffect::Grain, MaskEffect::Sharpen],
    );
    add(
        MaskKind::Fullscreen,
        "Distant ridges",
        0.2,
        &[(MaskKind::Linear, MaskCombineMode::Intersect)],
        &[],
    );
    masks.global_effects = [MaskEffect::Vignette, MaskEffect::Grain]
        .into_iter()
        .map(EffectComponent::new)
        .collect();
    masks.select_mask(1);
    masks
}

/// Writes [`LIBRARY_PHOTOS`] as JPEGs with fixed modification times, and
/// returns their paths in that order. All but the square one state a focus
/// point.
fn seed_library_photos(folder: &Path) -> Vec<PathBuf> {
    std::fs::create_dir_all(folder).unwrap();
    let [landscape_focus, portrait_focus] = ["subject-area", "subject-location"].map(|name| {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/formats/focus");
        image::ImageReader::open(fixtures.join(name).with_extension("jpg"))
            .expect("open focus fixture")
            .into_decoder()
            .and_then(|mut fixture| image::ImageDecoder::exif_metadata(&mut fixture))
            .expect("read focus fixture")
            .expect("the focus fixture carries EXIF")
    });
    LIBRARY_PHOTOS
        .iter()
        .enumerate()
        .map(|(index, (name, [width, height], phase))| {
            let pixels = scene_rgb(*width as usize, *height as usize, *phase)
                .into_iter()
                .map(|linear| (linear.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8)
                .collect();
            let path = folder.join(name);
            let file = std::fs::File::create(&path).expect("create review library photo");
            let mut encoder = image::codecs::jpeg::JpegEncoder::new(file);
            let exif = if width > height {
                &landscape_focus
            } else {
                &portrait_focus
            };
            image::ImageEncoder::set_exif_metadata(&mut encoder, exif.clone())
                .expect("JPEG holds EXIF");
            image::RgbImage::from_raw(*width, *height, pixels)
                .unwrap()
                .write_with_encoder(encoder)
                .expect("write review library photo");
            let modified =
                std::time::UNIX_EPOCH + Duration::from_secs(1_762_000_000 + 60 * index as u64);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .and_then(|file| file.set_modified(modified))
                .expect("set review library photo time");
            path
        })
        .collect()
}

/// Copies `photo` into `folder` with a sidecar cut off while it was written.
fn seed_damaged_photo(folder: &Path, photo: &Path) -> PhotoFile {
    std::fs::create_dir_all(folder).unwrap();
    let copy = PhotoFile::original(folder.join(photo.file_name().unwrap()));
    std::fs::copy(photo, copy.path()).expect("copy review library photo");
    std::fs::write(
        crate::sidecar::sidecar_path_for_raw(&copy),
        r#"{"format":"CalibRaw edit sidecar","schema_ver"#,
    )
    .expect("write damaged review sidecar");
    copy
}

/// Polls `done` until a worker's result is in.
fn wait_for(name: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < LIBRARY_TIMEOUT,
            "{name}: no worker result within {LIBRARY_TIMEOUT:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// LUTs in folders, more than fit without a search field. Each changes
/// nothing: the captures compare the list.
fn seed_lut_folder(folder: &Path) {
    for name in [
        "Neutral.cube",
        "Black & white/Deep blacks.cube",
        "Black & white/Soft grain.cube",
        "Film/Bright daylight.cube",
        "Film/Cool shadows.cube",
        "Film/Muted greens with a long name that does not fit.cube",
        "Film/Slide.cube",
        "Film/Warm fade.cube",
        "Film/35 mm/Night street.cube",
        "Portrait/Gentle skin.cube",
    ] {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut cube = format!("TITLE \"{name}\"\nLUT_3D_SIZE 2\n");
        for corner in 0..8 {
            let [r, g, b] = [corner & 1, corner >> 1 & 1, corner >> 2 & 1];
            cube.push_str(&format!("{r} {g} {b}\n"));
        }
        std::fs::write(path, cube).expect("write review LUT");
    }
}

fn seed_presets(folder: &Path) {
    let selection = EditSelection {
        adjustment_groups: crate::pipeline::AdjustmentGroupSet::ALL,
        ..EditSelection::default()
    };
    for (index, (group, name)) in [
        ("Everyday", "Clean and natural"),
        ("Everyday", "Soft contrast"),
        ("Landscape", "Golden hour"),
        ("Landscape", "Cool mountain shadows"),
        ("Portrait", "Gentle skin tones"),
        ("Portrait", "Window light with lifted shadows"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut edits = crate::sidecar::default_edit_state();
        edits.exposure.exposure = (index as f32 - 2.0) * 0.15;
        let preset = crate::presets::Preset::new(name, group, selection, &edits).unwrap();
        crate::presets::save_new_preset(folder, &preset).expect("seed actual preset files");
    }
}

/// The generated landscape at `width` × `height`, as linear Rec.2020 RGB.
/// `phase` shifts the ridge line and the sun, so library photos differ.
fn scene_rgb(width: usize, height: usize, phase: f32) -> Vec<f32> {
    let mut rgb = Vec::with_capacity(width * height * 3);
    let sun = (0.76 - 0.08 * phase.sin(), 0.23 + 0.05 * (phase * 0.5).sin());
    for y in 0..height {
        for x in 0..width {
            let u = x as f32 / width as f32;
            let v = y as f32 / height as f32;
            let ridge = 0.46 + 0.13 * (u * 13.0 + phase).sin() + 0.05 * (u * 31.0).cos();
            let foreground = 0.76 + 0.07 * (u * 9.0).sin();
            let color = if (u - sun.0).powi(2) + (v - sun.1).powi(2) < 0.003 {
                [1.4, 1.0, 0.52]
            } else if v < ridge {
                [0.13 + 0.32 * v, 0.26 + 0.28 * v, 0.57 + 0.18 * v]
            } else if v < foreground {
                [0.07 + 0.07 * u, 0.14 + 0.09 * u, 0.19 + 0.08 * u]
            } else {
                let texture = ((x / 12 + y / 12) % 2) as f32 * 0.015;
                [0.17 + texture, 0.24 + 0.12 * u + texture, 0.08 + texture]
            };
            rgb.extend_from_slice(&color);
        }
    }
    rgb
}

fn review_scene(width: u32, height: u32) -> LoadedRaw {
    let rgb = scene_rgb(width as usize, height as usize, 0.0);
    let mut raw = LoadedRaw::from_scene_linear_rec2020(width, height, rgb).unwrap();
    raw.camera_make = "CalibRaw".to_owned();
    raw.camera_model = "Generated review scene".to_owned();
    raw.lens_model = "Synthetic landscape".to_owned();
    raw.focal_length = 35.0;
    raw.aperture = 5.6;
    raw.capture_metadata.iso_speed = 100.0;
    raw.capture_metadata.shutter_seconds = 1.0 / 125.0;
    raw
}

/// The review scene as a monochrome sensor records it: each photosite the
/// scene's Rec. 2020 luminance, scene white at half of a 14-bit range.
fn monochrome_review_scene(width: u32, height: u32) -> LoadedRaw {
    const BLACK: f32 = 512.0;
    const WHITE: f32 = 16383.0;
    let scene = review_scene(width, height);
    let pixels: Vec<u16> = scene_rgb(width as usize, height as usize, 0.0)
        .chunks_exact(3)
        .map(|rgb| {
            let luminance = 0.2627 * rgb[0] + 0.6780 * rgb[1] + 0.0593 * rgb[2];
            let level = (0.5 * luminance).clamp(0.0, 1.0);
            (BLACK + level * (WHITE - BLACK)).round() as u16
        })
        .collect();
    LoadedRaw {
        cfa_kind: CfaKind::Monochrome,
        raw_pixels: pixels.into(),
        scene_linear_raster: None,
        color_indices: CompactPixelMap::repeating(width, height, 1, 1, vec![1]),
        wb_coeffs: [1.0; 4],
        black_levels: [BLACK; 4],
        black_levels_per_pixel: CompactPixelMap::repeating(width, height, 1, 1, vec![BLACK]),
        white_levels: [WHITE; 4],
        camera_model: "Generated monochrome scene".to_owned(),
        ..scene
    }
}

/// Adapted from preview_tests::save_snapshot, kept here to avoid changing that
/// test's ownership/API. Uses arbitrary dimensions, padded rows and bounded waits.
fn save_snapshot(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut Renderer,
    jobs: &[egui::ClippedPrimitive],
    size: [u32; 2],
    pixels_per_point: f32,
    path: &Path,
) {
    let descriptor = ScreenDescriptor {
        size_in_pixels: size,
        pixels_per_point,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("UI review screenshot"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let commands = renderer.update_buffers(device, queue, &mut encoder, jobs, &descriptor);
    {
        let view = texture.create_view(&Default::default());
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        renderer.render(&mut pass.forget_lifetime(), jobs, &descriptor);
    }
    let row_bytes = size[0] * 4;
    let stride =
        row_bytes.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("UI review readback"),
        size: u64::from(stride) * u64::from(size[1]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    let submission = queue.submit(commands.into_iter().chain([encoder.finish()]));
    let (sender, receiver) = mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(GPU_TIMEOUT),
        })
        .expect("GPU screenshot submission must complete within 30 seconds");
    receiver
        .recv_timeout(GPU_TIMEOUT)
        .expect("GPU readback callback timed out")
        .expect("map screenshot pixels");
    let bytes = buffer
        .slice(..)
        .get_mapped_range()
        .expect("view screenshot pixels");
    let pixels = bytes
        .chunks_exact(stride as usize)
        .flat_map(|row| row[..row_bytes as usize].iter().copied())
        .collect();
    image::RgbaImage::from_raw(size[0], size[1], pixels)
        .unwrap()
        .save(path)
        .expect("save review PNG");
    drop(bytes);
    buffer.unmap();
}
