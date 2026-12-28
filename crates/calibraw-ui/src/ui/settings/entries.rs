//! The settings in the order and groups the pages show them. Each can be drawn
//! on its page, in search results, or in setup.

use super::{language_control, Settings};
use crate::app::{CalibRawApp, SettingsPage, SetupSection, GITHUB_UPDATE_CHECKS_AVAILABLE};
use crate::i18n::tr;
use crate::sidecar::AdjustmentCopySettings;
use eframe::egui::Ui;

type SettingView = fn(&mut Ui, &mut CalibRawApp);
type SettingForm = fn(&mut Ui, &mut CalibRawApp, &Setting);

enum Control {
    Switch {
        get: fn(&CalibRawApp) -> bool,
        set: fn(&mut CalibRawApp, bool),
    },
    CopySwitch(fn(&mut AdjustmentCopySettings) -> &mut bool),
    Form(SettingForm),
    View(SettingView),
}

/// Settings shown together under a heading.
pub(super) struct Group {
    /// Empty for a group that needs no heading.
    pub(super) title: &'static str,
    /// The heading's tooltip.
    pub(super) help: &'static str,
    pub(super) settings: &'static [Setting],
}

impl Group {
    pub(super) fn for_page(page: SettingsPage) -> &'static [Self] {
        match page {
            SettingsPage::General => GENERAL,
            SettingsPage::Library => LIBRARY,
            SettingsPage::Develop => DEVELOP,
            SettingsPage::Profiles => PROFILES,
            SettingsPage::Export => EXPORT,
            SettingsPage::Performance => PERFORMANCE,
            SettingsPage::Ai => AI,
            SettingsPage::Keyboard => KEYBOARD,
            SettingsPage::About => ABOUT,
        }
    }

    /// The settings to show now: those that apply to this device and app
    /// state and, while searching, that `terms` find. A setting is also found
    /// by the names of its group and page.
    pub(super) fn shown(
        &self,
        app: &CalibRawApp,
        page: SettingsPage,
        terms: &[String],
    ) -> Vec<&'static Setting> {
        self.settings
            .iter()
            .filter(|setting| {
                setting.is_visible(app)
                    && (terms.is_empty() || setting.matches(&[page.name(), self.title], terms))
            })
            .collect()
    }
}

pub(super) struct Setting {
    pub(super) key: &'static str,
    pub(super) label: &'static str,
    pub(super) description: &'static str,
    /// More words search finds it by: other text its view shows, its former
    /// name, and names people know it by. Words without a translation are
    /// found as written here.
    search: &'static [&'static str],
    control: Control,
    visible: fn(&CalibRawApp) -> bool,
    setup: Option<SetupSection>,
}

impl Setting {
    const fn new(
        key: &'static str,
        label: &'static str,
        description: &'static str,
        control: Control,
    ) -> Self {
        Self {
            key,
            label,
            description,
            search: &[],
            control,
            visible: |_| true,
            setup: None,
        }
    }

    const fn view(
        key: &'static str,
        label: &'static str,
        description: &'static str,
        draw: SettingView,
    ) -> Self {
        Self::new(key, label, description, Control::View(draw))
    }

    const fn form(
        key: &'static str,
        label: &'static str,
        description: &'static str,
        draw: SettingForm,
    ) -> Self {
        Self::new(key, label, description, Control::Form(draw))
    }

    const fn switch(
        key: &'static str,
        label: &'static str,
        description: &'static str,
        get: fn(&CalibRawApp) -> bool,
        set: fn(&mut CalibRawApp, bool),
    ) -> Self {
        Self::new(key, label, description, Control::Switch { get, set })
    }

    const fn copy(
        key: &'static str,
        label: &'static str,
        description: &'static str,
        access: fn(&mut AdjustmentCopySettings) -> &mut bool,
    ) -> Self {
        Self::new(key, label, description, Control::CopySwitch(access))
    }

    const fn found_by(mut self, search: &'static [&'static str]) -> Self {
        self.search = search;
        self
    }

    const fn when(mut self, visible: fn(&CalibRawApp) -> bool) -> Self {
        self.visible = visible;
        self
    }

    const fn in_setup(mut self, section: SetupSection) -> Self {
        self.setup = Some(section);
        self
    }

    fn is_visible(&self, app: &CalibRawApp) -> bool {
        (self.visible)(app)
    }

    /// Whether every term occurs in the setting's own text or in `place`, in
    /// the interface's language or in English.
    fn matches(&self, place: &[&'static str], terms: &[String]) -> bool {
        let text = place
            .iter()
            .chain(&[self.label, self.description])
            .chain(self.search)
            .map(|&text| format!("{} {text}", tr(text)))
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        terms.iter().all(|term| text.contains(term))
    }

    pub(super) fn show(&self, ui: &mut Ui, app: &mut CalibRawApp) {
        if !self.is_visible(app) {
            return;
        }
        ui.push_id(self.key, |ui| match self.control {
            Control::Switch { get, set } => {
                let mut value = get(app);
                if moduwu_design::toggle_with_help(
                    ui,
                    &mut value,
                    tr(self.label),
                    tr(self.description),
                )
                .changed()
                {
                    set(app, value);
                }
            }
            Control::CopySwitch(access) => {
                let mut settings = app.preferences.adjustment_copy_settings;
                if moduwu_design::toggle_with_help(
                    ui,
                    access(&mut settings),
                    tr(self.label),
                    tr(self.description),
                )
                .changed()
                {
                    app.set_adjustment_copy_settings(settings);
                }
            }
            Control::Form(draw) => draw(ui, app, self),
            Control::View(draw) => draw(ui, app),
        });
    }
}

impl Settings {
    pub(crate) fn show_setup_options(ui: &mut Ui, app: &mut CalibRawApp, section: SetupSection) {
        for page in SettingsPage::ALL {
            for setting in Group::for_page(page)
                .iter()
                .flat_map(|group| group.settings)
                .filter(|setting| setting.setup == Some(section))
            {
                setting.show(ui, app);
            }
        }
    }
}

const GENERAL: &[Group] = &[
    Group {
        title: "",
        help: "",
        settings: &[Setting::form(
            "language", "Language",
            "System default follows the language set in your operating system. Text without a translation is shown in English.",
            language_control,
        ).in_setup(SetupSection::Appearance)],
    },
    Group {
        title: "Appearance",
        help: "",
        settings: &[
            Setting::form("design", "Theme", "", Settings::show_design)
                .found_by(&["Design", "Color scheme", "Dark mode", "Light mode"])
                .in_setup(SetupSection::Appearance),
            Setting::form("interface-size", "Interface size",
                "Makes text, controls and panels larger or smaller. The photo keeps its full sharpness.",
                Settings::show_ui_scale)
                .found_by(&["Font size", "Zoom", "Scale"])
                .in_setup(SetupSection::Appearance),
            Setting::form("layout", "Layout",
                "Modern labels the editing tools and gives each slider two lines. Compact fits more controls on screen with one-line sliders and an icon-only tool rail. Buttons and switches keep their size.",
                Settings::show_layout)
                .found_by(&["Density"])
                // Phones always show Portrait, whose touch metrics override density.
                .when(CalibRawApp::can_dock),
            Setting::switch("reduce-animation", "Reduce animation",
                "Panels, menus and other controls change at once instead of moving or fading. Progress indicators stay.",
                |app| app.preferences.reduce_animation, CalibRawApp::set_reduce_animation)
                .in_setup(SetupSection::Appearance),
            // Setup shows a sample of the chosen background below its last
            // option, which this one has to stay.
            Setting::form("preview-background", "Preview background",
                "Changes only the canvas around the photo. Toolbars, sidebars, and panels keep the selected theme.",
                Settings::show_backdrop).in_setup(SetupSection::Appearance),
            Setting::switch("transparency", "Transparent toolbars",
                "Lets the photo show through the top bar and the top of the tool panel while you edit. Turn it off for solid bars.",
                |app| app.preferences.portrait_transparency, |app, value| {
                    app.preferences.portrait_transparency = value;
                    app.persist_performance_settings();
                })
                .found_by(&["Transparency"])
                // Portrait is how phones and tablets are held to edit; a desktop
                // window that turns tall keeps the default.
                .when(|app| app.caps().is_mobile()),
        ],
    },
    Group {
        title: "Help",
        help: "",
        settings: &[
            Setting::switch("tutorials", "Show tutorials",
                "Points out the main parts of each screen the first time it opens.",
                |app| app.preferences.guide.tutorials_enabled, CalibRawApp::set_tutorials_enabled),
            Setting::view("reset-tutorials", "Show tutorials again", "", Settings::show_reset_tutorials),
            Setting::switch("feature-popups", "Explain controls on hover",
                "Explains a control in a popup beside it while the pointer rests on it.",
                |app| app.preferences.guide.popups_enabled, CalibRawApp::set_feature_popups_enabled)
                .found_by(&["Show feature popups", "Tooltips"])
                .when(|app| app.caps().is_desktop()),
        ],
    },
    Group {
        title: "Privacy",
        help: "",
        settings: &[Setting::switch("discord", "Discord Rich Presence",
            "Shares only whether you are browsing the Library or editing, plus the elapsed edit time. Photo names and paths are never sent. Discord's desktop client must be running.",
            |app| app.preferences.discord_rich_presence, CalibRawApp::set_discord_rich_presence)
            .when(|app| app.discord_rich_presence_supported() && app.discord_rich_presence_configured())
            .in_setup(SetupSection::Discord)],
    },
];

const LIBRARY: &[Group] = &[
    Group {
        title: "Thumbnails",
        help: "",
        settings: &[
            Setting::switch("thumbnail-details", "Always show thumbnail details",
                "Shows each photo's name, capture settings and rating buttons on library thumbnails, and its name on filmstrip thumbnails, without pointing at them.",
                |app| app.preferences.always_show_thumbnail_details, |app, value| {
                    app.preferences.always_show_thumbnail_details = value;
                    app.persist_performance_settings();
                }),
            Setting::switch("edited-thumbnail-errors", "Warn when an edited thumbnail fails",
                "Shows a dialog when the saved edits of a photo cannot be rendered into its library thumbnail. The thumbnail's details name the error either way.",
                |app| app.preferences.edited_thumbnail_failure_dialog,
                CalibRawApp::set_edited_thumbnail_failure_dialog)
                .found_by(&["Report edited thumbnails that fail"])
                .when(|app| app.caps().edited_thumbnails),
        ],
    },
    Group {
        title: "Ratings",
        help: "Shares star ratings, pick and reject flags and color labels with apps such as Lightroom, darktable and digiKam through the XMP files beside your photos.",
        settings: &[Setting::form("xmp", "Ratings in XMP files",
            "Shares star ratings, pick and reject flags and color labels with apps such as Lightroom, darktable and digiKam through the XMP files beside your photos.",
            Settings::show_xmp_reviews)
            .found_by(&["XMP file name", "Color label names", "Use XMP", "Sidecar"])
            .when(|app| app.caps().xmp_reviews)],
    },
];

const DEVELOP: &[Group] = &[
    Group {
        title: "New photos",
        help: "Applied once, when a photo without saved edits first opens in Develop.",
        settings: &[
            Setting::form("default-preset", "Apply preset",
                "Applied once, when the photo first opens in Develop.",
                Settings::show_new_photo_preset)
                .found_by(&["Default preset"])
                .when(|app| app.presets.is_available()),
            Setting::switch("camera-match", "Apply Camera match",
                "Adjusts each photo that opens without saved edits to look like the JPEG your camera made. Photos with saved edits are never changed, and the look can be removed from any photo.",
                CalibRawApp::camera_match_enabled, CalibRawApp::set_camera_match_new_photos)
                .found_by(&["Match new photos to the camera's look"])
                .in_setup(SetupSection::CameraMatch),
            Setting::form("lens", "Apply lens correction",
                "Applies the Lensfun profile matched from the photo's RAW metadata when you open it. Enabled by default.",
                Settings::show_lens_correction)
                .found_by(&["Geometry", "Vignetting", "Ask when no profile matches",
                    "Corrects distortion and colour fringing (lateral chromatic aberration) automatically.",
                    "Automatic lens correction"]),
        ],
    },
    Group {
        title: "Panels",
        help: "",
        settings: &[
            Setting::switch("tool-labels", "Show tool names",
                "Shows a short name below each icon in the Develop navigation bars. The tool rail of the Compact layout always shows icons only.",
                |app| app.preferences.show_develop_navigation_labels, |app, value| {
                    app.preferences.show_develop_navigation_labels = value;
                    app.persist_performance_settings();
                })
                .found_by(&["Show Develop navigation labels"]),
            Setting::switch("close-other-cards", "Open one card at a time",
                "Opening an Edit card in the sidebar closes the others. Mask Properties stays as it is.",
                |app| app.preferences.close_other_cards, |app, value| {
                    app.preferences.close_other_cards = value;
                    app.persist_performance_settings();
                })
                .found_by(&["Close other cards when opening a card"]),
            Setting::switch("close-other-preset-groups", "Open one preset group at a time",
                "Opening a group in the Presets panel closes the others.",
                |app| app.preferences.close_other_preset_groups, |app, value| {
                    app.preferences.close_other_preset_groups = value;
                    app.persist_performance_settings();
                })
                .found_by(&["Close other preset groups when opening a group"])
                // A phone's panel shows one group at a time and folds none.
                .when(|app| app.shell() == crate::ui::layout::Shell::Desktop),
            Setting::form("card-order", "Card order",
                "The order of the Edit cards in the sidebar, and of the Edit tabs on phones in portrait.",
                Settings::show_develop_card_order)
                .found_by(&["Reorder…"]),
        ],
    },
    Group {
        title: "Brush",
        help: "",
        settings: &[Setting::switch("brush-size", "Scale brush with zoom",
            "When enabled, the brush keeps the same image footprint at every zoom level. When disabled, it keeps the same on-screen footprint.",
            |app| app.preferences.image_relative_brush_size, |app, value| {
                app.preferences.image_relative_brush_size = value;
                app.persist_performance_settings();
            })
            .found_by(&["Keep brush size fixed to the image"])],
    },
    // Named and ordered like the Copy edits dialog.
    Group {
        title: "Copying edits",
        help: "What Copy edits takes from a photo. The dialog that asks what to copy starts with these choices.",
        settings: &[
            Setting::copy("copy-adjustments", "Adjustments", "Exposure, color, tone, detail, effects, and other Develop adjustments.", |copy| &mut copy.adjustments),
            Setting::copy("copy-camera-match", "Camera match", "Whether Camera match is on, and its amount. Each photo is matched to its own embedded preview or chosen image.", |copy| &mut copy.camera_match),
            Setting::copy("copy-profile", "Camera profile", "The selected camera profile, when it is available for the destination image.", |copy| &mut copy.camera_profile),
            Setting::copy("copy-lut", "LUT", "The LUT and its amount.", |copy| &mut copy.lut),
            Setting::copy("copy-manual-masks", "Masks", "Brush, radial-gradient, and linear-gradient mask components, including local adjustments. Mixed groups are split so disabling this never copies their manual components.", |copy| &mut copy.masks)
                .found_by(&["Manual masks"]),
            Setting::copy("copy-ai-masks", "AI masks", "Subject, background, sky, object, luminance-range, and color-range components. Source-dependent results are marked for regeneration on the destination image.", |copy| &mut copy.ai_masks)
                .found_by(&["Content-aware masks"]),
            Setting::copy("copy-geometry", "Crop & geometry", "Crop, rotation, transforms, and flips.", |copy| &mut copy.geometry),
            Setting::copy("copy-lens", "Lens correction", "The enabled state and selected lens profile.", |copy| &mut copy.lens_correction),
        ],
    },
];

const PROFILES: &[Group] = &[
    Group {
        title: "Camera profiles",
        help: "Choose how CalibRaw builds the camera-to-working color transform and whether it applies DCP color-rendering stages.",
        settings: &[
            Setting::form("profile-source", "Profile source", "", Settings::show_camera_profile_source)
                .found_by(&["Profile mode", "RAW color profiles", "DCP", "Use DCP profiles", "Embedded matrix only"]),
            Setting::form("profile-folder", "Profile folder", "", Settings::show_camera_profile_folder)
                .found_by(&["Camera profile folder", "DCP", "Auto-detect DCP profiles"]),
        ],
    },
    Group {
        title: "LUTs",
        help: "",
        settings: &[
            Setting::form("luts", "Imported LUTs",
                "3D LUTs in the .cube format, for the LUT card in Develop and for batch exports. Imported files are copied into CalibRaw, so the originals can be moved or deleted.",
                Settings::show_luts)
                .when(|app| app.luts.is_available() || app.luts.failure().is_some()),
            Setting::form("lut-folder", "LUT folder",
                "The .cube files in this folder and its subfolders can be chosen in Develop and for batch exports. CalibRaw reads them where they are and never renames or deletes them. It keeps a copy of each LUT you use, so your photos look the same when the folder is not available.",
                Settings::show_lut_folder)
                .when(|app| app.caps().lut_folder && app.luts.is_available()),
        ],
    },
];

const EXPORT: &[Group] = &[
    Group {
        title: "Files",
        help: "",
        settings: &[
            Setting::form("export-location", "Export folder", "", Settings::show_export_location)
                .found_by(&["Where exports are saved."])
                .when(|app| app.caps().has_media_library() && app.caps().linked_folders),
            Setting::form("export-folder", "Export folder", "The folder export dialogs open in.",
                Settings::show_export_folder)
                .when(|app| app.caps().has_folders()),
            Setting::form("file-names", "File name",
                "Enter literal text and any of the placeholders listed below.",
                super::export_name_template_controls)
                .found_by(&["Name template", "Export file names"])
                .in_setup(SetupSection::ExportNames),
        ],
    },
    Group {
        title: "Edit replay",
        help: "",
        settings: &[Setting::form("replay", "Edit replay detail",
            "Normal replays the edit category by category. Detailed replays every Develop card and every mask on its own, highlighting each mask before it applies. Showcase makes a short vertical video for social apps: it draws each mask over the photo, then shows the finished edit.",
            Settings::show_edit_replay_detail)
            .found_by(&["Video"])],
    },
    Group {
        title: "Edit in another editor",
        help: "Renders the photo with its edits and opens it in another editor.",
        settings: &[Setting::view("edit-in", "Edit in…",
            "Renders the photo with its edits and opens it in another editor.",
            Settings::show_edit_in)
            .found_by(&["Folder", "Format", "Color space", "Editors", "External editor", "GIMP", "Photoshop"])
            .when(|app| app.edit_in_support() != crate::platform::EditInSupport::Unavailable)],
    },
];

const PERFORMANCE: &[Group] = &[
    Group {
        title: "Preview",
        help: "",
        settings: &[
            Setting::form("preview-quality", "Preview quality", "", Settings::show_preview_quality)
                .in_setup(SetupSection::Preview),
            Setting::switch("full-preview", "Full-resolution preview",
                "When nothing has changed for a moment, renders the whole photo from the original RAW instead of the reduced preview and shows it scaled to your screen. Editing and zooming stay on the fast preview. Needs extra GPU memory and a few seconds on large photos.",
                |app| app.preview.full_resolution.enabled(), |app, enabled| {
                    app.preview.full_resolution.set_enabled(enabled);
                    app.persist_performance_settings();
                }).when(|app| app.caps().full_resolution_preview()),
            Setting::switch("interactive-preview", "Allow lower quality while dragging",
                "When the GPU cannot keep up while a control is dragged, the preview follows the pointer at half resolution and renders the full preview when you let go. Turn it off to keep full quality while dragging, even if the preview lags.",
                |app| app.preferences.interactive_preview_fallback, |app, enabled| {
                    app.preferences.interactive_preview_fallback = enabled;
                    app.persist_performance_settings();
                })
                .found_by(&["Fall back to lower quality when the GPU is too slow"]),
        ],
    },
    Group {
        title: "Loading photos",
        help: "",
        settings: &[
            Setting::form("raw-cache", "RAW files kept in memory",
                "Keeps decoded RAW files in memory for faster switching, including the current image. Files beyond the current one are used to prepare the next and previous photos in advance. Set to 0 to disable reuse; the current edit stays loaded.",
                Settings::show_decoded_raw_cache)
                .found_by(&["Decoded RAW cache (files)", "RAM"])
                .when(|app| !app.caps().constrained_memory()),
            Setting::switch("hdd", "Optimize for hard drives",
                "Reads one photo file at a time, which is faster for libraries on spinning hard drives. Thumbnails are still decoded in parallel. Leave it off for SSDs and memory cards.",
                |app| app.preferences.hdd_mode, CalibRawApp::set_hdd_mode)
                .found_by(&["HDD mode", "Hard disk"])
                .when(|app| !app.caps().constrained_memory()),
            Setting::view("thumbnail-workers", "Set thumbnail loading automatically",
                "Thumbnails loaded at once", Settings::show_thumbnail_workers)
                .found_by(&["Automatic thumbnail workers", "Thumbnail workers", "Threads"])
                .when(|app| !app.caps().constrained_memory()),
            Setting::form("thumbnail-cache", "Thumbnail cache",
                "Delete generated library previews. CalibRaw rebuilds them from the RAW files and saved edits when needed.",
                Settings::show_thumbnail_cache)
                .found_by(&["Clear thumbnail cache", "Storage"]),
        ],
    },
    Group {
        title: "Graphics",
        help: "",
        settings: &[
            Setting::form("backend", "Graphics backend",
                "The graphics API CalibRaw draws its window and processes photos with. Automatic picks the best one for this device. Try another if the preview shows errors or CalibRaw is unstable. Takes effect after a restart.",
                |ui, app, setting| {
                    if let Some(support) = crate::graphics_backend::support() {
                        Settings::show_graphics_backend(ui, app, setting, &support);
                    }
                })
                .found_by(&["Vulkan", "Direct3D", "DirectX", "Metal", "OpenGL"])
                .when(|_| crate::graphics_backend::support().is_some_and(|support| support.available.len() > 1)),
            Setting::switch("performance-stats", "Show frame rate",
                "Shows the frame rate and the time each frame takes in a thin strip along the bottom edge of the window.",
                |app| app.preferences.show_performance_stats, |app, enabled| {
                    app.preferences.show_performance_stats = enabled;
                    app.persist_performance_settings();
                })
                .found_by(&["Performance statistics", "FPS"]),
        ],
    },
];

const AI: &[Group] = &[
    Group {
        title: "Processing",
        help: "",
        settings: &[
            Setting::switch("gpu-ai", "Run AI on the GPU",
                "Allows AI masks and AI denoise to use a supported GPU execution provider. A model that does not fit in free GPU memory runs on the CPU, and CPU fallback remains automatic. Turn this off if GPU inference causes driver errors, instability, or incorrect results.",
                |app| app.ai.gpu_acceleration, CalibRawApp::set_ai_gpu_acceleration)
                .found_by(&["Use GPU acceleration when available"])
                .when(|app| app.caps().configurable_ai_runtime),
            Setting::switch("gpu-ai-experimental", "Run AI on the GPU (experimental)",
                "Lets AI masks and AI denoise run on the GPU. Experimental: on some devices it is slower than the CPU or fails. A model that does not fit in free memory still runs on the CPU.",
                |app| app.ai.gpu_acceleration, CalibRawApp::set_ai_gpu_acceleration)
                .found_by(&["Use GPU acceleration when available"])
                .when(|app| !app.caps().configurable_ai_runtime && app.caps().gpu_ai == crate::platform::GpuAi::Experimental && app.ai.gpu_offered),
            // Draws nothing while no model session runs; hidden then, so it
            // leaves no empty row.
            Setting::view("ai-status", "AI models", "Diagnostics", Settings::show_ai_status)
                .when(|_| !calibraw_ai::ai_session_statuses().is_empty()),
        ],
    },
    Group {
        title: "Mask quality",
        help: "",
        settings: &[
            Setting::form("subject-quality", "Subject", "", super::subject_mask_quality_control)
                .found_by(&["Subject mask quality", "Background"])
                .in_setup(SetupSection::AiQuality),
            Setting::form("people-quality", "People",
                "Applies to newly generated people masks.\n\
                 Medium: faster\n\
                 High: finer outlines, also runs the subject model on each person · \
                 takes longer",
                super::people_mask_quality_control)
                .found_by(&["People mask quality"])
                .when(|_| calibraw_ai::models::people::PeopleMaskQuality::available().len() >= 2)
                .in_setup(SetupSection::AiQuality),
            Setting::form("object-quality", "Object",
                "Applies to new object selections in masks, Subject refinement and Remove.\n\
                 Low: fastest\n\
                 Medium: closer edges on fine detail · 870 MB download, takes longer\n\
                 High: Medium with refined edges · 1.1 GB download, for computers with \
                 a dedicated GPU",
                super::object_mask_quality_control)
                .found_by(&["Object mask quality"])
                .when(|_| calibraw_ai::models::object::ObjectMaskQuality::AVAILABLE.len() >= 2)
                .in_setup(SetupSection::AiQuality),
            Setting::form("sky-quality", "Sky",
                "Applies to newly generated sky masks.\n\
                 Low: SkySeg U2Net · fastest\n\
                 High: the scene depth model · cleaner around trees and buildings, takes longer \
                 unless the photo's scene depth was made at its highest quality",
                super::sky_mask_quality_control)
                .found_by(&["Sky mask quality"])
                .in_setup(SetupSection::AiQuality),
            Setting::form("depth-quality", "Scene depth",
                "Applies to newly estimated scene depth, which shapes Depth Range masks, Relight, Fog \
                 and other depth effects. All qualities share the same DA3Metric-Large model.\n\
                 Low: 504 px · fastest, lowest memory\n\
                 Medium: 756 px · balanced detail and speed\n\
                 High: 1008 px · finest edges and surface shapes",
                super::scene_depth_quality_control)
                .found_by(&["Scene depth quality"])
                .when(|_| calibraw_ai::models::depth::SceneDepthQuality::AVAILABLE.len() >= 2)
                .in_setup(SetupSection::AiQuality),
        ],
    },
    Group {
        title: "Tool quality",
        help: "",
        settings: &[
            Setting::form("denoise-quality", "AI denoise quality",
                "Applies to new results. To update this photo, turn AI denoise off and back on.",
                super::denoise_quality_control)
                .found_by(&["Greycard", "Noise reduction"])
                .in_setup(SetupSection::AiQuality),
            Setting::form("remove-quality", "Remove tool quality",
                "Applies to new fills. Both FLUX sizes share a 4.35 GB download. FLUX 1024 can preserve more detail but requires more memory and time.",
                super::remove_quality_control)
                .found_by(&["Big-LaMa", "Retouch", "Inpainting"])
                .when(|_| calibraw_ai::models::remove::RemoveQuality::available().len() > 1)
                .in_setup(SetupSection::AiQuality),
        ],
    },
    Group {
        title: "Runtime",
        help: "",
        settings: &[Setting::view("onnx", "ONNX Runtime", "", Settings::show_onnx_runtime)
            .found_by(&["Choose ONNX Runtime…"])
            .when(|app| app.caps().configurable_ai_runtime)],
    },
];

const KEYBOARD: &[Group] = &[Group {
    title: "",
    help: "",
    settings: &[Setting::view(
        "shortcuts",
        "Keyboard shortcuts",
        "Mouse and other controls",
        Settings::show_shortcuts_section,
    )
    .when(CalibRawApp::has_keyboard)],
}];

const ABOUT: &[Group] = &[
    Group {
        title: "Version & updates",
        help: "",
        settings: &[
            Setting::view("version", "CalibRaw", "", Settings::show_version),
            Setting::form("automatic-updates", "Check for updates at startup",
                "Requires GitHub version-check permission. When enabled, CalibRaw checks once at startup. The connection exposes its public IP address and sends CalibRaw/<version> as its User-Agent; CalibRaw sends no photos, paths, account identifier, or analytics/telemetry.",
                Settings::show_automatic_updates)
                .found_by(&["Automatically check for updates via GitHub"])
                .when(|_| GITHUB_UPDATE_CHECKS_AVAILABLE),
            Setting::view("updates", "Updates", "Review privacy & permission", Settings::show_updates_section)
                .found_by(&["Check now", "View releases"]),
        ],
    },
    Group {
        title: "Diagnostics",
        help: "",
        settings: &[
            Setting::view("diagnostics", "Diagnostics", "Copy log", |ui, app| {
                let layout = moduwu_design::ScreenLayout::from_size(ui.ctx().content_rect().size());
                Settings::show_diagnostics_section(ui, app, layout);
            })
            .found_by(&["View diagnostic log"]),
            Setting::form("usage", "Time spent in CalibRaw", "", Settings::show_usage)
                .found_by(&["Total app use"]),
        ],
    },
    Group {
        title: "Licenses",
        help: "Adapted code, bundled data, native libraries, optional AI models, Rust crates, fonts, and icons retain their listed upstream terms and notices.",
        settings: &[Setting::view(
            "legal",
            "Licenses",
            "Project source and license",
            Settings::show_licenses,
        )
        .found_by(&["Legal & attributions", "Project and third-party notices"])],
    },
];
