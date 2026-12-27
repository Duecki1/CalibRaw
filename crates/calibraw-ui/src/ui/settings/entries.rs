//! Settings that can be drawn on a page, in search results, or in setup.

use super::{
    export_name_template_controls, language_control, object_mask_quality_control,
    people_mask_quality_control, scene_depth_quality_control, sky_mask_quality_control,
    subject_mask_quality_control, Settings,
};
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

pub(super) struct Setting {
    pub(super) key: &'static str,
    pub(super) label: &'static str,
    pub(super) description: &'static str,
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

    const fn when(mut self, visible: fn(&CalibRawApp) -> bool) -> Self {
        self.visible = visible;
        self
    }

    const fn in_setup(mut self, section: SetupSection) -> Self {
        self.setup = Some(section);
        self
    }

    pub(super) fn is_visible(&self, app: &CalibRawApp) -> bool {
        (self.visible)(app)
    }

    pub(super) fn matches(&self, app: &CalibRawApp, terms: &[String]) -> bool {
        if !self.is_visible(app) {
            return false;
        }
        let section = match self.control {
            Control::CopySwitch(_) => tr("Copy & paste adjustments"),
            _ => "",
        };
        let text = format!(
            "{} {} {} {} {section}",
            tr(self.label),
            tr(self.description),
            self.label,
            self.description
        )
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

    pub(super) fn for_page(page: SettingsPage) -> &'static [Self] {
        match page {
            SettingsPage::General => GENERAL,
            SettingsPage::Appearance => APPEARANCE,
            SettingsPage::Library => LIBRARY,
            SettingsPage::Editing => EDITING,
            SettingsPage::ColorLens => COLOR_LENS,
            SettingsPage::Export => EXPORT,
            SettingsPage::Performance => PERFORMANCE,
            SettingsPage::Ai => AI,
            SettingsPage::Keyboard => KEYBOARD,
            SettingsPage::About => ABOUT,
        }
    }
}

impl Settings {
    pub(crate) fn show_setup_options(ui: &mut Ui, app: &mut CalibRawApp, section: SetupSection) {
        for page in SettingsPage::ALL {
            for setting in Setting::for_page(page)
                .iter()
                .filter(|setting| setting.setup == Some(section))
            {
                setting.show(ui, app);
            }
        }
    }
}

const GENERAL: &[Setting] = &[
    Setting::form(
        "language", "Language",
        "System default follows the language set in your operating system. Text without a translation is shown in English.",
        language_control,
    ).in_setup(SetupSection::Appearance),
    Setting::switch("tutorials", "Show tutorials",
        "Points out the main parts of each screen the first time it opens.",
        |app| app.preferences.guide.tutorials_enabled, CalibRawApp::set_tutorials_enabled),
    Setting::view("reset-tutorials", "Show tutorials again", "", Settings::show_reset_tutorials),
    Setting::switch("feature-popups", "Show feature popups",
        "Explains a control in a popup beside it while the pointer rests on it.",
        |app| app.preferences.guide.popups_enabled, CalibRawApp::set_feature_popups_enabled)
        .when(|app| app.caps().is_desktop()),
    Setting::switch("discord", "Discord Rich Presence",
        "Shares only whether you are browsing the Library or editing, plus the elapsed edit time. Photo names and paths are never sent. Discord's desktop client must be running.",
        |app| app.preferences.discord_rich_presence, CalibRawApp::set_discord_rich_presence)
        .when(|app| app.discord_rich_presence_supported() && app.discord_rich_presence_configured())
        .in_setup(SetupSection::Discord),
    Setting::view("usage", "Total app use", "", Settings::show_usage),
    Setting::form("automatic-updates", "Automatically check for updates via GitHub",
        "Requires GitHub version-check permission. When enabled, CalibRaw checks once at startup. The connection exposes its public IP address and sends CalibRaw/<version> as its User-Agent; CalibRaw sends no photos, paths, account identifier, or analytics/telemetry.",
        Settings::show_automatic_updates).when(|_| GITHUB_UPDATE_CHECKS_AVAILABLE),
    Setting::view("updates", "Updates", "Review privacy & permission", Settings::show_updates_section),
];

const APPEARANCE: &[Setting] = &[
    Setting::form("layout", "Layout",
        "Modern labels the editing tools and gives each slider two lines. Compact fits more controls on screen with one-line sliders and an icon-only tool rail. Buttons and switches keep their size.",
        Settings::show_layout)
        // Phones always show Portrait, whose touch metrics override density.
        .when(CalibRawApp::can_dock),
    Setting::form("interface-size", "Interface size",
        "Makes text, controls and panels larger or smaller. The photo keeps its full sharpness.",
        Settings::show_ui_scale).in_setup(SetupSection::Appearance),
    Setting::form("design", "Design", "", Settings::show_design).in_setup(SetupSection::Appearance),
    Setting::switch("reduce-animation", "Reduce animation",
        "Panels, menus and other controls change at once instead of moving or fading. Progress indicators stay.",
        |app| app.preferences.reduce_animation, CalibRawApp::set_reduce_animation)
        .in_setup(SetupSection::Appearance),
    Setting::form("preview-background", "Preview background",
        "Changes only the canvas around the photo. Toolbars, sidebars, and panels keep the selected design.",
        Settings::show_backdrop).in_setup(SetupSection::Appearance),
    Setting::switch("transparency", "Transparency",
        "Lets the photo show through the top bar and the top of the tool panel while you edit. Turn it off for solid bars.",
        |app| app.preferences.portrait_transparency, |app, value| {
            app.preferences.portrait_transparency = value;
            app.persist_performance_settings();
        })
        // Portrait is how phones and tablets are held to edit; a desktop
        // window that turns tall keeps the default.
        .when(|app| app.caps().is_mobile()),
];

const LIBRARY: &[Setting] = &[
    Setting::switch("thumbnail-details", "Always show thumbnail details",
        "Shows each photo's name, capture settings and rating buttons on library thumbnails, and its name on filmstrip thumbnails, without pointing at them.",
        |app| app.preferences.always_show_thumbnail_details, |app, value| {
            app.preferences.always_show_thumbnail_details = value;
            app.persist_performance_settings();
        }),
    Setting::view("xmp", "Ratings in XMP files", "", Settings::show_xmp_reviews)
        .when(|app| app.caps().xmp_reviews),
    Setting::view("raw-cache", "Decoded RAW cache (files)", "", Settings::show_decoded_raw_cache)
        .when(|app| !app.caps().constrained_memory()),
    Setting::switch("hdd", "HDD mode",
        "Reads one photo file at a time, which is faster for libraries on spinning hard drives. Thumbnail workers still decode in parallel. Leave it off for SSDs and memory cards.",
        |app| app.preferences.hdd_mode, CalibRawApp::set_hdd_mode)
        .when(|app| !app.caps().constrained_memory()),
    Setting::view("thumbnail-workers", "Automatic thumbnail workers", "Thumbnail workers", Settings::show_thumbnail_workers)
        .when(|app| !app.caps().constrained_memory()),
    Setting::view("thumbnail-cache", "Thumbnail cache", "Clear thumbnail cache", Settings::show_thumbnail_cache),
    Setting::switch("edited-thumbnail-errors", "Report edited thumbnails that fail",
        "Shows a dialog when the saved edits of a photo cannot be rendered into its library thumbnail. The thumbnail's details name the error either way.",
        |app| app.preferences.edited_thumbnail_failure_dialog,
        CalibRawApp::set_edited_thumbnail_failure_dialog)
        .when(|app| app.caps().edited_thumbnails),
];

const EDITING: &[Setting] = &[
    Setting::switch("tool-labels", "Show Develop navigation labels",
        "Shows a short name below each icon in the Develop navigation bars. Turn this off for a quieter, more compact interface.",
        |app| app.preferences.show_develop_navigation_labels, |app, value| {
            app.preferences.show_develop_navigation_labels = value;
            app.persist_performance_settings();
        }),
    Setting::switch("close-other-cards", "Close other cards when opening a card",
        "Opening an Edit card in the sidebar closes the others. Mask Properties stays as it is.",
        |app| app.preferences.close_other_cards, |app, value| {
            app.preferences.close_other_cards = value;
            app.persist_performance_settings();
        }),
    Setting::switch("close-other-preset-groups", "Close other preset groups when opening a group",
        "Opening a group in the Presets panel closes the others.",
        |app| app.preferences.close_other_preset_groups, |app, value| {
            app.preferences.close_other_preset_groups = value;
            app.persist_performance_settings();
        })
        // A phone's panel shows one group at a time and folds none.
        .when(|app| app.shell() == crate::ui::layout::Shell::Desktop),
    Setting::view("card-order", "Develop card order", "", Settings::show_develop_card_order),
    Setting::switch("brush-size", "Keep brush size fixed to the image",
        "When enabled, the brush keeps the same image footprint at every zoom level. When disabled, it keeps the same on-screen footprint.",
        |app| app.preferences.image_relative_brush_size, |app, value| {
            app.preferences.image_relative_brush_size = value;
            app.persist_performance_settings();
        }),
    Setting::view("default-preset", "Default preset", "Applied once, when the photo first opens in Develop.",
        Settings::show_new_photo_preset).when(|app| app.presets.is_available()),
    Setting::switch("camera-match", "Match new photos to the camera's look",
        "Adjusts each photo that opens without saved edits to look like the JPEG your camera made. Photos with saved edits are never changed, and the look can be removed from any photo.",
        CalibRawApp::camera_match_enabled, CalibRawApp::set_camera_match_new_photos)
        .in_setup(SetupSection::CameraMatch),
    Setting::view("copy-heading", "Copy & paste adjustments", "", |ui, _| {
        moduwu_design::section_title(ui, tr("Copy & paste adjustments"));
    }),
    Setting::copy("copy-adjustments", "Adjustments", "Exposure, color, tone, detail, effects, and other Develop adjustments.", |copy| &mut copy.adjustments),
    Setting::copy("copy-geometry", "Crop & geometry", "Crop, rotation, transforms, and flips.", |copy| &mut copy.geometry),
    Setting::copy("copy-profile", "Camera profile", "The selected camera profile, when it is available for the destination image.", |copy| &mut copy.camera_profile),
    Setting::copy("copy-lut", "LUT", "The LUT and its amount.", |copy| &mut copy.lut),
    Setting::copy("copy-camera-match", "Camera match", "Whether Camera match is on, and its amount. Each photo is matched to its own embedded preview.", |copy| &mut copy.camera_match),
    Setting::copy("copy-manual-masks", "Manual masks", "Brush, radial-gradient, and linear-gradient mask components, including local adjustments. Mixed groups are split so disabling this never copies their manual components.", |copy| &mut copy.masks),
    Setting::copy("copy-ai-masks", "Content-aware masks", "Subject, background, sky, object, luminance-range, and color-range components. Source-dependent results are marked for regeneration on the destination image.", |copy| &mut copy.ai_masks),
    Setting::copy("copy-lens", "Lens correction", "The enabled state and selected lens profile.", |copy| &mut copy.lens_correction),
];

const COLOR_LENS: &[Setting] = &[
    Setting::view(
        "camera-profiles",
        "Camera profile folder",
        "RAW color profiles",
        Settings::show_raw_color_profiles,
    ),
    Setting::view("luts", "Color profiles & LUTs", "LUT", Settings::show_luts)
        .when(|app| app.luts.is_available() || app.luts.failure().is_some()),
    Setting::view("lut-folder", "LUT folder", "LUT", Settings::show_lut_folder)
        .when(|app| app.caps().lut_folder && app.luts.is_available()),
    Setting::view(
        "lens",
        "Automatic lens correction",
        "Vignetting",
        Settings::show_lens_correction,
    ),
];

const EXPORT: &[Setting] = &[
    Setting::view(
        "file-names",
        "Name template",
        "Export file names",
        |ui, app| {
            export_name_template_controls(ui, app, "settings-export-name-template");
        },
    )
    .in_setup(SetupSection::ExportNames),
    Setting::view(
        "export-location",
        "Export folder",
        "Where exports are saved.",
        Settings::show_export_location,
    )
    .when(|app| app.caps().has_media_library() && app.caps().linked_folders),
    Setting::view(
        "export-folder",
        "Export folder",
        "The folder export dialogs open in.",
        Settings::show_export_folder,
    )
    .when(|app| app.caps().has_folders()),
    Setting::view(
        "replay",
        "Edit replay",
        "",
        Settings::show_edit_replay_detail,
    ),
    Setting::view(
        "edit-in",
        "Edit In",
        "Renders the photo with its edits and opens it in another editor.",
        Settings::show_edit_in,
    )
    .when(|app| app.edit_in_support() != crate::platform::EditInSupport::Unavailable),
];

const PERFORMANCE: &[Setting] = &[
    Setting::form("preview-quality", "Preview quality", "", Settings::show_preview_quality).in_setup(SetupSection::Preview),
    Setting::switch("full-preview", "Full-resolution preview",
        "When nothing has changed for a moment, renders the whole photo from the original RAW instead of the reduced preview and shows it scaled to your screen. Editing and zooming stay on the fast preview. Needs extra GPU memory and a few seconds on large photos.",
        |app| app.preview.full_resolution.enabled(), |app, enabled| {
            app.preview.full_resolution.set_enabled(enabled);
            app.persist_performance_settings();
        }).when(|app| app.caps().full_resolution_preview()),
    Setting::switch("interactive-preview", "Fall back to lower quality when the GPU is too slow",
        "When the GPU cannot keep up while a control is dragged, the preview follows the pointer at half resolution and renders the full preview when you let go. Turn it off to keep full quality while dragging, even if the preview lags.",
        |app| app.preferences.interactive_preview_fallback, |app, enabled| {
            app.preferences.interactive_preview_fallback = enabled;
            app.persist_performance_settings();
        }),
    Setting::switch("performance-stats", "Performance statistics",
        "Shows the frame rate and the time each frame takes in a thin strip along the bottom edge of the window.",
        |app| app.preferences.show_performance_stats, |app, enabled| {
            app.preferences.show_performance_stats = enabled;
            app.persist_performance_settings();
        }),
    Setting::view("backend", "Graphics backend", "", |ui, app| {
        if let Some(support) = crate::graphics_backend::support() {
            Settings::show_graphics_backend(ui, app, &support);
        }
    }).when(|_| crate::graphics_backend::support().is_some_and(|support| support.available.len() > 1)),
];

const AI: &[Setting] = &[
    Setting::switch("gpu-ai", "Use GPU acceleration when available",
        "Allows AI masks and AI denoise to use a supported GPU execution provider. A model that does not fit in free GPU memory runs on the CPU, and CPU fallback remains automatic. Turn this off if GPU inference causes driver errors, instability, or incorrect results.",
        |app| app.ai.gpu_acceleration, CalibRawApp::set_ai_gpu_acceleration)
        .when(|app| app.caps().configurable_ai_runtime),
    Setting::switch("gpu-ai-experimental", "Use the GPU for AI (experimental)",
        "Lets AI masks and AI denoise run on the GPU. Experimental: on some devices it is slower than the CPU or fails. A model that does not fit in free memory still runs on the CPU.",
        |app| app.ai.gpu_acceleration, CalibRawApp::set_ai_gpu_acceleration)
        .when(|app| !app.caps().configurable_ai_runtime && app.caps().gpu_ai == crate::platform::GpuAi::Experimental && app.ai.gpu_offered),
    // Draws nothing while no model session runs; hidden then, so it leaves
    // no empty row between dividers.
    Setting::view("ai-status", "AI models", "Diagnostics", Settings::show_ai_status)
        .when(|_| !calibraw_ai::ai_session_statuses().is_empty()),
    Setting::view("subject-quality", "Subject mask quality", "", |ui, app| {
        subject_mask_quality_control(ui, app, "settings-subject-mask-quality");
    }).in_setup(SetupSection::AiQuality),
    Setting::view("people-quality", "People mask quality", "", |ui, app| {
        people_mask_quality_control(ui, app, "settings-people-mask-quality");
    }).when(|_| calibraw_ai::models::people::PeopleMaskQuality::available().len() >= 2).in_setup(SetupSection::AiQuality),
    Setting::view("sky-quality", "Sky mask quality", "", |ui, app| {
        sky_mask_quality_control(ui, app, "settings-sky-mask-quality");
    }).in_setup(SetupSection::AiQuality),
    Setting::view("object-quality", "Object mask quality", "", |ui, app| {
        object_mask_quality_control(ui, app, "settings-object-mask-quality");
    }).when(|_| calibraw_ai::models::object::ObjectMaskQuality::AVAILABLE.len() >= 2).in_setup(SetupSection::AiQuality),
    Setting::view("denoise-quality", "AI denoise quality", "", super::denoise_quality_control)
        .in_setup(SetupSection::AiQuality),
    Setting::view("remove-quality", "Remove quality", "", super::remove_quality_control)
        .when(|_| calibraw_ai::models::remove::RemoveQuality::available().len() > 1)
        .in_setup(SetupSection::AiQuality),
    Setting::view("depth-quality", "Scene depth quality", "", |ui, app| {
        scene_depth_quality_control(ui, app, "settings-scene-depth-quality");
    }).when(|_| calibraw_ai::models::depth::SceneDepthQuality::AVAILABLE.len() >= 2).in_setup(SetupSection::AiQuality),
    Setting::view("onnx", "ONNX Runtime", "", Settings::show_onnx_runtime)
        .when(|app| app.caps().configurable_ai_runtime),
];

const KEYBOARD: &[Setting] = &[Setting::view(
    "shortcuts",
    "Keyboard shortcuts",
    "Mouse and other controls",
    Settings::show_shortcuts_section,
)
.when(CalibRawApp::has_keyboard)];

const ABOUT: &[Setting] = &[
    Setting::view(
        "legal",
        "Legal & attributions",
        "Project source and license",
        Settings::show_about_section,
    ),
    Setting::view("diagnostics", "Diagnostics", "Copy log", |ui, app| {
        let layout = moduwu_design::ScreenLayout::from_size(ui.ctx().content_rect().size());
        Settings::show_diagnostics_section(ui, app, layout);
    }),
];
