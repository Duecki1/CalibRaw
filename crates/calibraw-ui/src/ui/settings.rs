use crate::app::maximum_raw_cache_limit;
use crate::app::OnnxRuntimeMode;
use crate::app::{CalibRawApp, PreviewQuality, GITHUB_UPDATE_CHECKS_AVAILABLE, UPDATE_STORE_NAME};
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::CameraProfileMode;
use crate::ui::components::adjustment_slider::AdjustmentSlider;
use crate::ui::library::maximum_thumbnail_worker_count;
use eframe::egui::{self, Ui};
use moduwu_design::ScreenLayout;

const PROJECT_LICENSE: &str = include_str!("../../../../COPYING");
const PROJECT_LICENSE_ID: &str = env!("CARGO_PKG_LICENSE");
const PROJECT_REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const THIRD_PARTY_NOTICES: &str = include_str!("../../../../THIRD_PARTY_NOTICES.md");
const RUST_DEPENDENCY_LICENSES: &str =
    include_str!(concat!(env!("OUT_DIR"), "/THIRD_PARTY_LICENSES.md"));

mod card_order;
mod editors;
mod entries;
mod lut_library;
use entries::Setting;
mod pages;
mod shortcuts;
mod xmp_reviews;

pub(crate) struct Settings;

/// An option of the Export and Edit In folder menus; choosing `Other` asks for
/// the folder. Only the Export folder menu offers `LastExport`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FolderChoice {
    AppCache,
    Photo,
    LastExport,
    Other,
}

impl FolderChoice {
    fn label(self) -> &'static str {
        match self {
            Self::AppCache => tr("App cache"),
            Self::Photo => tr("Photo's folder"),
            Self::LastExport => tr("Last export folder"),
            Self::Other => tr("Other folder"),
        }
    }
}

/// A count setting as a standard slider. Dragging or typing edits a draft that
/// is applied once the pointer is released and the value field loses focus,
/// because applying a change restarts work such as the thumbnail queue.
/// Returns whether the value was applied.
fn count_setting(
    ui: &mut Ui,
    label: &str,
    value: &mut usize,
    range: std::ops::RangeInclusive<usize>,
    default: usize,
    help: &str,
) -> bool {
    let draft_id = ui.make_persistent_id(("count-setting-draft", label));
    let mut draft = ui
        .data(|data| data.get_temp::<usize>(draft_id))
        .unwrap_or(*value);
    AdjustmentSlider::new(label, &mut draft, range)
        .reset_to(default)
        .show(ui);
    ui.small(tr_fmt(
        "{help} Default: {default}.",
        &[("help", &help), ("default", &default)],
    ));

    // Only an edited draft is kept, so a value changed elsewhere is not
    // overwritten by a stale copy.
    if draft == *value {
        ui.data_mut(|data| data.remove::<usize>(draft_id));
        return false;
    }
    let editing =
        ui.input(|input| input.pointer.any_down()) || ui.ctx().egui_wants_keyboard_input();
    if editing {
        ui.data_mut(|data| data.insert_temp(draft_id, draft));
        return false;
    }
    ui.data_mut(|data| data.remove::<usize>(draft_id));
    *value = draft;
    true
}

fn diagnostics_snapshot_with_ai_backends() -> String {
    let mut diagnostic_log = calibraw_core::diagnostics::snapshot();
    let statuses = calibraw_ai::ai_session_statuses();
    if statuses.is_empty() {
        return diagnostic_log;
    }

    if !diagnostic_log.ends_with('\n') && !diagnostic_log.is_empty() {
        diagnostic_log.push('\n');
    }
    diagnostic_log.push_str("AI sessions (current):\n");
    for status in statuses {
        diagnostic_log.push_str("- ");
        diagnostic_log.push_str(&status.model_name);
        diagnostic_log.push_str(": ");
        diagnostic_log.push_str(&status.label());
        diagnostic_log.push('\n');
    }
    diagnostic_log
}

/// Who each subject-mask quality offered on this platform is for, one line
/// each, so they can be compared at once in setup and in the tooltip.
pub(crate) fn subject_mask_quality_descriptions() -> String {
    use calibraw_ai::models::subject::SubjectMaskQuality;
    SubjectMaskQuality::AVAILABLE
        .iter()
        .map(|&quality| {
            let description = match quality {
                SubjectMaskQuality::Low => {
                    tr("For older laptops and phones · fastest, softer edges")
                }
                SubjectMaskQuality::Medium => tr("For most devices"),
                SubjectMaskQuality::High => {
                    tr("For computers with a dedicated GPU · finest edges, about twice as long")
                }
            };
            tr_fmt(
                "{quality}: {description}",
                &[
                    ("quality", &tr(quality.label())),
                    ("description", &description),
                ],
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What one use of a quality makes, for the time in its status line.
#[derive(Clone, Copy)]
enum QualityUse {
    Mask,
    Selection,
    Photo,
}

/// A quality setting's dropdown, in setup and the AI section of Settings:
/// each choice with how well it suits this device
/// (`calibraw_ai::suitability`), and below it a line on the chosen one:
/// where it runs, about how long a use takes, what it still downloads and
/// the memory it needs. Locked while an AI mask is being generated. Returns
/// the choice.
fn ai_quality_control<Q>(
    ui: &mut Ui,
    app: &CalibRawApp,
    setting: (&'static str, &'static str, &str),
    options: &[Q],
    current: Q,
    quality_label: fn(Q) -> &'static str,
    quality_use: QualityUse,
) -> Q
where
    Q: Copy + PartialEq + Into<calibraw_ai::suitability::QualityChoice>,
{
    let (label, id_salt, help) = setting;
    let choices: Vec<_> = options.iter().map(|&option| option.into()).collect();
    let ratings = calibraw_ai::suitability::rate(&choices);
    let mut chosen = current;
    ui.add_enabled_ui(app.ai_mask_generation_idle(), |ui| {
        moduwu_design::form_combo_with_help(
            ui,
            tr(label),
            id_salt,
            tr(quality_label(current)),
            160.0,
            help,
            |ui| {
                for (&option, rating) in options.iter().zip(&ratings) {
                    let (status, verdict) = quality_verdict(rating);
                    moduwu_design::combo_item(
                        ui,
                        &mut chosen,
                        option,
                        moduwu_design::MenuItem::new(tr(quality_label(option)))
                            .status(status, verdict),
                    );
                }
            },
        );
        let rating = options
            .iter()
            .position(|&option| option == current)
            .and_then(|index| ratings.get(index));
        if let Some(rating) = rating {
            let (status, _) = quality_verdict(rating);
            moduwu_design::status_label(ui, status, &quality_details(rating, quality_use));
        }
    });
    chosen
}

/// The rating's status and its word or two.
fn quality_verdict(
    rating: &calibraw_ai::suitability::QualityRating,
) -> (moduwu_design::Status, &'static str) {
    use calibraw_ai::suitability::Fit;
    use moduwu_design::Status;
    match rating.fit {
        Fit::Good if rating.recommended => (Status::Positive, tr("Recommended")),
        Fit::Good => (Status::Positive, tr("Runs well")),
        Fit::Slow => (Status::Caution, tr("Slow here")),
        Fit::TooHeavy => (Status::Negative, tr("Too heavy")),
    }
}

/// The chosen quality's status line: its verdict, where it runs and why on
/// the CPU, about how long a use takes, what it still downloads and the
/// memory that limits it.
fn quality_details(
    rating: &calibraw_ai::suitability::QualityRating,
    quality_use: QualityUse,
) -> String {
    use calibraw_ai::suitability::Processor;
    use calibraw_ai::CpuReason;
    let (_, verdict) = quality_verdict(rating);
    let mut parts = vec![verdict.to_owned()];
    let (place, reason) = match rating.processor {
        Processor::Gpu => (tr("on the GPU"), None),
        Processor::Cpu(reason) => (tr("on the CPU"), Some(reason)),
        Processor::GpuAndCpu(reason) => (tr("on the GPU and CPU"), Some(reason)),
    };
    let reason = reason.and_then(|reason| match reason {
        CpuReason::CpuOnly => None,
        CpuReason::Disabled => Some(tr("GPU AI is off").to_owned()),
        CpuReason::Quarantined => Some(tr("GPU AI paused after a GPU failure").to_owned()),
        CpuReason::SoftwareGpu => Some(tr("no GPU driver found").to_owned()),
        CpuReason::NoGpuBuild | CpuReason::NoGpuBackend => {
            Some(tr("no GPU support in the AI runtime").to_owned())
        }
        CpuReason::InsufficientMemory { free, needed } => Some(tr_fmt(
            "needs {needed} GB of GPU memory, {free} GB free",
            &[("needed", &gigabytes(needed)), ("free", &gigabytes(free))],
        )),
        CpuReason::OutOfMemory => Some(tr("the GPU ran out of memory").to_owned()),
        CpuReason::GpuFailed => Some(tr("the GPU failed").to_owned()),
    });
    parts.push(match reason {
        Some(reason) => format!("{place} ({reason})"),
        None => place.to_owned(),
    });
    if rating.seconds > 0.0 {
        let seconds = if rating.seconds < 10.0 {
            format!("{:.1}", rating.seconds)
        } else {
            format!("{:.0}", rating.seconds)
        };
        let template = match (quality_use, rating.measured) {
            (QualityUse::Mask, false) => "about {seconds} s per mask",
            (QualityUse::Mask, true) => "{seconds} s per mask here",
            (QualityUse::Selection, false) => "about {seconds} s per selection",
            (QualityUse::Selection, true) => "{seconds} s per selection here",
            (QualityUse::Photo, false) => "about {seconds} s per photo",
            (QualityUse::Photo, true) => "{seconds} s per photo here",
        };
        parts.push(tr_fmt(template, &[("seconds", &seconds)]));
    }
    if rating.download_bytes > 0 {
        let size = if rating.download_bytes >= 1 << 30 {
            format!("{} GB", gigabytes(rating.download_bytes))
        } else {
            format!("{} MB", rating.download_bytes / 1_000_000)
        };
        parts.push(tr_fmt("{size} download", &[("size", &size)]));
    }
    if let Some(memory) = rating.memory {
        parts.push(tr_fmt(
            "needs {needed} GB of {total} GB RAM",
            &[
                ("needed", &gigabytes(memory.needed)),
                ("total", &gigabytes(memory.total)),
            ],
        ));
    }
    parts.join(" · ")
}

/// `bytes` in gigabytes with one decimal.
fn gigabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1e9)
}

/// Subject-mask quality, in setup and in the AI section of Settings.
pub(crate) fn subject_mask_quality_control(
    ui: &mut Ui,
    app: &mut CalibRawApp,
    id_salt: &'static str,
) {
    use calibraw_ai::models::subject::SubjectMaskQuality;
    let help = tr_fmt(
        "Applies to newly generated Subject and Background masks.\n{descriptions}",
        &[("descriptions", &subject_mask_quality_descriptions())],
    );
    let quality = ai_quality_control(
        ui,
        app,
        ("Subject mask quality", id_salt, &help),
        SubjectMaskQuality::AVAILABLE,
        app.ai.subject_mask_quality,
        SubjectMaskQuality::label,
        QualityUse::Mask,
    );
    app.set_subject_mask_quality(quality);
}

/// The interface language, in setup and in the General section of Settings.
/// Chosen first in setup so the rest of setup already speaks it.
fn language_control(ui: &mut Ui, app: &mut CalibRawApp, setting: &Setting) {
    let mut language = app.preferences.language;
    moduwu_design::form_combo_with_help(
        ui,
        tr(setting.label),
        setting.key,
        language.label(),
        220.0,
        tr(setting.description),
        |ui| {
            for option in crate::i18n::LanguageChoice::ALL {
                moduwu_design::combo_value(ui, &mut language, option, option.label());
            }
        },
    );
    if language != app.preferences.language {
        app.set_language(language);
    }
}

/// People-mask quality, below the subject-mask quality where the device
/// offers a choice.
pub(crate) fn people_mask_quality_control(
    ui: &mut Ui,
    app: &mut CalibRawApp,
    id_salt: &'static str,
) {
    use calibraw_ai::models::people::PeopleMaskQuality;
    let available = PeopleMaskQuality::available();
    if available.len() < 2 {
        return;
    }
    let help = tr("Applies to newly generated people masks.\n\
                Medium: faster\n\
                High: finer outlines, also runs the subject model on each person · \
                takes longer");
    let quality = ai_quality_control(
        ui,
        app,
        ("People mask quality", id_salt, help),
        available,
        app.ai.people_mask_quality,
        PeopleMaskQuality::label,
        QualityUse::Mask,
    );
    app.set_people_mask_quality(quality);
}

/// Sky-mask quality, below the people-mask quality.
pub(crate) fn sky_mask_quality_control(ui: &mut Ui, app: &mut CalibRawApp, id_salt: &'static str) {
    use calibraw_ai::models::sky::SkyMaskQuality;
    let help = tr("Applies to newly generated sky masks.\n\
                Low: SkySeg U2Net · fastest\n\
                High: the scene depth model · cleaner around trees and buildings, takes longer \
                unless the photo's scene depth was made at its highest quality");
    let quality = ai_quality_control(
        ui,
        app,
        ("Sky mask quality", id_salt, help),
        SkyMaskQuality::ALL,
        app.ai.sky_mask_quality,
        SkyMaskQuality::label,
        QualityUse::Mask,
    );
    app.set_sky_mask_quality(quality);
}

/// Object-mask quality, below the sky-mask quality where the device
/// offers a choice.
pub(crate) fn object_mask_quality_control(
    ui: &mut Ui,
    app: &mut CalibRawApp,
    id_salt: &'static str,
) {
    use calibraw_ai::models::object::ObjectMaskQuality;
    if ObjectMaskQuality::AVAILABLE.len() < 2 {
        return;
    }
    let help = tr(
        "Applies to newly generated object masks, also in Subject refinement.\n\
                Low: fastest\n\
                Medium: closer edges on fine detail · 870 MB download, takes longer\n\
                High: Medium with refined edges · 1.1 GB download, for computers with \
                a dedicated GPU",
    );
    let quality = ai_quality_control(
        ui,
        app,
        ("Object mask quality", id_salt, help),
        ObjectMaskQuality::AVAILABLE,
        app.ai.object_mask_quality,
        ObjectMaskQuality::label,
        QualityUse::Selection,
    );
    app.set_object_mask_quality(quality);
}

fn denoise_quality_control(ui: &mut Ui, app: &mut CalibRawApp) {
    use calibraw_ai::models::denoise::AiDenoiseQuality;
    let current = app.ai.ai_denoise_quality;
    let mut chosen = current;
    ui.add_enabled_ui(!app.ai_denoise_running() && app.ai.consent.is_none(), |ui| {
        moduwu_design::form_combo_with_help(ui,tr("AI denoise quality"),"settings-ai-denoise-quality",current.label(),160.0,
            tr("Applies to new results. To update this photo, turn AI denoise off and back on."),
            |ui| {
                for option in AiDenoiseQuality::ALL {
                    moduwu_design::combo_value(ui,&mut chosen,option,option.label());
                }
            });
    });
    if chosen != current {
        app.set_ai_denoise_quality(chosen);
    }
}

fn remove_quality_control(ui: &mut Ui, app: &mut CalibRawApp) {
    use calibraw_ai::models::remove::RemoveQuality;
    let current = app.ai.ai_remove_quality;
    let mut chosen = current;
    ui.add_enabled_ui(!app.inpaint_processing() && app.ai.consent.is_none(), |ui| {
        moduwu_design::form_combo_with_help(
            ui, tr("Remove quality"), "settings-remove-quality", current.label(), 160.0,
            tr("Applies to new fills. Both FLUX sizes share a 4.35 GB download. FLUX 1024 can preserve more detail but requires more memory and time."),
            |ui| {
                for &option in RemoveQuality::available() {
                    moduwu_design::combo_value(ui, &mut chosen, option, option.label());
                }
            },
        );
    });
    if chosen != current {
        app.set_ai_remove_quality(chosen);
    }
}

/// Scene-depth quality, below the people-mask quality where the device
/// offers a choice.
pub(crate) fn scene_depth_quality_control(
    ui: &mut Ui,
    app: &mut CalibRawApp,
    id_salt: &'static str,
) {
    use calibraw_ai::models::depth::SceneDepthQuality;
    if SceneDepthQuality::AVAILABLE.len() < 2 {
        return;
    }
    let help = tr(
        "Applies to newly estimated scene depth, which shapes Depth Range masks, Relight, Fog \
         and other depth effects. All qualities share the same DA3Metric-Large model.\n\
         Low: 504 px · fastest, lowest memory\n\
         Medium: 756 px · balanced detail and speed\n\
         High: 1008 px · finest edges and surface shapes",
    );
    let quality = ai_quality_control(
        ui,
        app,
        ("Scene depth quality", id_salt, help),
        SceneDepthQuality::AVAILABLE,
        app.ai.scene_depth_quality,
        SceneDepthQuality::label,
        QualityUse::Photo,
    );
    app.set_scene_depth_quality(quality);
}

pub(crate) fn export_name_template_controls(
    ui: &mut Ui,
    app: &mut CalibRawApp,
    id_salt: &'static str,
) {
    ui.label(tr("Name template"));
    let changed = ui
        .add(
            moduwu_design::singleline_text_edit(&mut app.preferences.export_name_template)
                .id_salt(id_salt)
                .char_limit(crate::export_naming::MAX_EXPORT_NAME_TEMPLATE_CHARS)
                .desired_width(f32::INFINITY)
                .hint_text(crate::export_naming::DEFAULT_EXPORT_NAME_TEMPLATE),
        )
        .on_hover_text(tr(
            "Enter literal text and any of the placeholders listed below.",
        ))
        .changed();
    if changed {
        app.persist_performance_settings();
    }

    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(
                "{OriginalName}  {CurrentDate}  {EditedDate}  {ISO}  {ShutterSpeed}  {FocalLength}",
            )
            .monospace()
            .color(ui.visuals().weak_text_color()),
        );
    });
    ui.small(
        tr("Dates use YYYY-MM-DD. EditedDate uses the last saved edit or closest available file date, then today as a fallback. Missing capture metadata becomes “unknown”."),
    );

    let original_name = app
        .develop
        .current_label
        .as_deref()
        .and_then(|label| std::path::Path::new(label).file_stem())
        .and_then(std::ffi::OsStr::to_str)
        .filter(|name| !name.is_empty())
        .unwrap_or("IMG_1234");
    let edited_at = app
        .develop
        .current_path
        .as_deref()
        .filter(|_| app.caps().has_folders())
        .and_then(crate::export_naming::edited_time_for_path);
    let context = if let Some(raw) = app.develop.loaded_raw.as_deref() {
        crate::export_naming::ExportNameContext::from_raw(original_name, raw, edited_at)
    } else {
        crate::export_naming::ExportNameContext::from_display_metadata(
            original_name,
            None,
            edited_at,
        )
    };
    match crate::export_naming::render_export_stem(&app.preferences.export_name_template, &context)
    {
        Ok(preview) => {
            ui.label(
                egui::RichText::new(tr_fmt("Example: {preview}.jpg", &[("preview", &preview)]))
                    .color(ui.visuals().weak_text_color()),
            );
        }
        Err(error) => {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }
    if app.preferences.export_name_template != crate::export_naming::DEFAULT_EXPORT_NAME_TEMPLATE
        && moduwu_design::secondary_button(ui, tr("Reset to default")).clicked()
    {
        app.preferences.export_name_template =
            crate::export_naming::DEFAULT_EXPORT_NAME_TEMPLATE.to_owned();
        app.persist_performance_settings();
    }
}

impl Settings {
    fn show_design(ui: &mut Ui, app: &mut CalibRawApp, setting: &Setting) {
        let mut design = app.preferences.ui_design;
        moduwu_design::form_combo_with_help(
            ui,
            tr(setting.label),
            setting.key,
            design.label(),
            220.0,
            design.description(),
            |ui| {
                for option in crate::appearance::UiDesign::ALL {
                    moduwu_design::combo_value(ui, &mut design, option, option.label())
                        .on_hover_text(option.description());
                }
            },
        );
        if design != app.preferences.ui_design {
            app.set_ui_design(design);
        }
    }

    fn show_layout(ui: &mut Ui, app: &mut CalibRawApp, setting: &Setting) {
        let mut density = app.preferences.ui_density;
        let density_options =
            crate::appearance::UiDensity::ALL.map(|option| (option, option.label()));
        moduwu_design::form_row_with_help(
            ui,
            tr(setting.label),
            220.0,
            tr(setting.description),
            |ui, width| moduwu_design::segmented_control(ui, &mut density, &density_options, width),
        );
        if density != app.preferences.ui_density {
            app.set_ui_density(density);
        }
    }

    /// A dropdown rather than a slider: rescaling while a finger or the
    /// pointer is held would move the control under it.
    fn show_ui_scale(ui: &mut Ui, app: &mut CalibRawApp, setting: &Setting) {
        let mut scale = app.preferences.ui_scale;
        moduwu_design::form_combo_with_help(
            ui,
            tr(setting.label),
            setting.key,
            scale.label(),
            220.0,
            tr(setting.description),
            |ui| {
                for &option in crate::appearance::UiScale::steps(app.caps()) {
                    moduwu_design::combo_value(ui, &mut scale, option, option.label());
                }
            },
        );
        if scale != app.preferences.ui_scale {
            app.set_ui_scale(scale);
        }
    }

    fn show_backdrop(ui: &mut Ui, app: &mut CalibRawApp, setting: &Setting) {
        let mut backdrop = app.preferences.preview_backdrop;
        let backdrop_help = match backdrop {
            crate::appearance::PreviewBackdrop::MatchPhoto => {
                tr("Derives a quiet, low-contrast canvas color from each image without competing with the edit. Toolbars, sidebars, and panels keep the selected design.")
            }
            _ => tr(setting.description),
        };
        moduwu_design::form_combo_with_help(
            ui,
            tr(setting.label),
            setting.key,
            backdrop.label(),
            220.0,
            backdrop_help,
            |ui| {
                for option in crate::appearance::PreviewBackdrop::ALL {
                    moduwu_design::combo_value(ui, &mut backdrop, option, option.label());
                }
            },
        );
        if backdrop != app.preferences.preview_backdrop {
            app.set_preview_backdrop(backdrop);
        }
    }

    fn show_reset_tutorials(ui: &mut Ui, app: &mut CalibRawApp) {
        if moduwu_design::secondary_button_enabled(
            ui,
            !app.preferences.guide.seen.is_empty(),
            tr("Show tutorials again"),
        )
        .clicked()
        {
            app.reset_seen_tutorials();
        }
    }

    fn show_preview_quality(ui: &mut Ui, app: &mut CalibRawApp, setting: &Setting) {
        let previous_quality = app.preview.quality;
        let quality_help = if app.caps().constrained_memory() {
            tr("Controls how many pixels the preview renders compared with the screen pixels it covers: Low 50%, Medium 75%, High 90%, and Max 100%, one rendered pixel per screen pixel. Zoom detail uses the same density. A device with little GPU memory may render fewer pixels than asked.")
        } else {
            tr("Controls how many pixels the preview renders compared with the screen pixels it covers: Low 75%, Medium 100%, High 125%, and Max 150%. Above 100% the preview renders more pixels than the screen has and averages them down when scaled to it, which keeps the fitted view sharp. Zoom detail uses the same density.")
        };
        moduwu_design::form_combo_with_help(
            ui,
            tr(setting.label),
            setting.key,
            app.preview.quality.label(),
            160.0,
            quality_help,
            |ui| {
                moduwu_design::combo_value(
                    ui,
                    &mut app.preview.quality,
                    PreviewQuality::Low,
                    tr("Low"),
                );
                moduwu_design::combo_value(
                    ui,
                    &mut app.preview.quality,
                    PreviewQuality::Medium,
                    tr("Medium"),
                );
                moduwu_design::combo_value(
                    ui,
                    &mut app.preview.quality,
                    PreviewQuality::High,
                    tr("High"),
                );
                moduwu_design::combo_value(
                    ui,
                    &mut app.preview.quality,
                    PreviewQuality::Max,
                    tr("Max"),
                );
            },
        );
        if app.preview.quality != previous_quality {
            app.preview_quality_changed();
        }
    }

    fn show_decoded_raw_cache(ui: &mut Ui, app: &mut CalibRawApp) {
        let mut raw_cache_files = app.develop.decoded_raws.limit();
        if count_setting(
            ui,
            tr("Decoded RAW cache (files)"),
            &mut raw_cache_files,
            0..=maximum_raw_cache_limit(),
            crate::app::default_raw_cache_limit(),
            tr("Keeps decoded RAW files in memory for faster switching, including the current image. Files beyond the current one are used to prepare the next and previous photos in advance. Set to 0 to disable reuse; the current edit stays loaded."),
        ) {
            app.set_raw_cache_limit(raw_cache_files);
        }
    }

    fn show_thumbnail_workers(ui: &mut Ui, app: &mut CalibRawApp) {
        let mut automatic_workers = app.library.automatic_thumbnail_workers();
        let automatic_help = tr_fmt(
            "Uses {count} concurrent thumbnail jobs on this computer, sized from its processor cores and memory. Turn off to set the number yourself. Changing this restarts the queue.",
            &[("count", &crate::ui::library::automatic_thumbnail_worker_count())],
        );
        if moduwu_design::toggle_with_help(
            ui,
            &mut automatic_workers,
            tr("Automatic thumbnail workers"),
            &automatic_help,
        )
        .changed()
        {
            app.set_automatic_thumbnail_workers(automatic_workers);
        }

        if !app.library.automatic_thumbnail_workers() {
            ui.add_space(moduwu_design::SPACE_SM);
            let mut thumbnail_workers = app.thumbnail_worker_count();
            if count_setting(
                ui,
                tr("Thumbnail workers"),
                &mut thumbnail_workers,
                1..=maximum_thumbnail_worker_count(),
                crate::ui::library::default_thumbnail_worker_count(),
                tr("Concurrent thumbnail jobs. More workers can fill the library faster but use more memory, especially for edited RAW files or files without embedded previews. Changing this restarts the queue."),
            ) {
                app.set_thumbnail_worker_count(thumbnail_workers);
            }
        }
    }

    fn show_thumbnail_cache(ui: &mut Ui, app: &mut CalibRawApp) {
        moduwu_design::strong_with_help(
            ui,
            tr("Thumbnail cache"),
            tr("Delete generated library previews. CalibRaw rebuilds them from the RAW files and saved edits when needed."),
        );
        let cache_size = app.thumbnail_cache_size_label();
        moduwu_design::action_row(ui, |ui| {
            if moduwu_design::secondary_button(ui, tr("Clear thumbnail cache"))
                .on_hover_text(tr(
                    "Delete generated previews and rebuild them when needed.",
                ))
                .clicked()
            {
                app.clear_thumbnail_cache();
            }
            ui.label(egui::RichText::new(cache_size).color(ui.visuals().weak_text_color()));
        });
    }

    /// The graphics backend for the next start, among those `support` found.
    fn show_graphics_backend(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        support: &crate::graphics_backend::BackendSupport,
    ) {
        use crate::graphics_backend::GraphicsBackend;
        let automatic_label = match support.automatic.and_then(GraphicsBackend::api_name) {
            Some(api) => tr_fmt("Automatic ({api})", &[("api", &api)]),
            None => tr("Automatic").to_owned(),
        };
        let label = |choice: GraphicsBackend| {
            choice
                .api_name()
                .map_or_else(|| automatic_label.clone(), str::to_owned)
        };
        // A saved backend this machine no longer offers runs as Automatic.
        let saved = app.preferences.graphics_backend;
        let shown = if support.available.contains(&saved) {
            saved
        } else {
            GraphicsBackend::Automatic
        };
        let mut choice = shown;
        moduwu_design::form_combo_with_help(
            ui,
            tr("Graphics backend"),
            "settings-graphics-backend",
            label(choice),
            160.0,
            tr("The graphics API CalibRaw draws its window and processes photos with. Automatic picks the best one for this device. Try another if the preview shows errors or CalibRaw is unstable. Takes effect after a restart."),
            |ui| {
                for option in std::iter::once(GraphicsBackend::Automatic)
                    .chain(support.available.iter().copied())
                {
                    moduwu_design::combo_value(ui, &mut choice, option, label(option));
                }
            },
        );
        if choice != shown {
            app.set_graphics_backend(choice);
        }
        if support.resolve(choice) != support.active {
            ui.small(tr("Restart CalibRaw to switch the graphics backend."));
        }
    }

    fn show_new_photo_preset(ui: &mut Ui, app: &mut CalibRawApp) {
        let current = app
            .new_photo_preset_path()
            .filter(|path| app.presets.get(path).is_some());
        let mut choice = current.clone();
        let selected = current
            .as_deref()
            .and_then(|path| app.presets.get(path))
            .map_or_else(|| tr("None").to_owned(), |preset| preset.name().to_owned());
        moduwu_design::form_combo_with_help(
            ui,
            tr("Default preset"),
            "settings-new-photo-preset",
            selected,
            220.0,
            tr("Applied once, when the photo first opens in Develop."),
            |ui| {
                moduwu_design::combo_value(ui, &mut choice, None, tr("None"));
                for stored in app.presets.all() {
                    moduwu_design::combo_value(
                        ui,
                        &mut choice,
                        Some(stored.path.clone()),
                        format!("{} / {}", stored.preset.group(), stored.preset.name()),
                    );
                }
            },
        );
        if choice != current {
            app.set_new_photo_preset(
                choice.and_then(|path| path.file_name().map(std::path::PathBuf::from)),
            );
        }
    }

    fn show_lens_correction(ui: &mut Ui, app: &mut CalibRawApp) {
        let previous = app.preferences.automatic_lens_correction;
        let mut automatic = previous;
        let mut missing_profile_prompt = app.preferences.missing_lens_profile_prompt;
        moduwu_design::toggle_with_help(
            ui,
            &mut automatic.enabled,
            tr("Automatic lens correction"),
            tr("Applies the Lensfun profile matched from the photo's RAW metadata when you open it. Enabled by default."),
        );
        ui.add_enabled_ui(automatic.enabled, |ui| {
            moduwu_design::toggle_with_help(
                ui,
                &mut automatic.corrections.geometry,
                tr("Geometry"),
                tr("Corrects distortion and colour fringing (lateral chromatic aberration) automatically."),
            );
            moduwu_design::toggle_with_help(
                ui,
                &mut automatic.corrections.vignetting,
                tr("Vignetting"),
                tr("Brightens the corners the lens darkens automatically."),
            );
            moduwu_design::toggle_with_help(
                ui,
                &mut missing_profile_prompt,
                tr("Ask when no profile matches"),
                tr("Offers manual lens correction when a RAW opens without a matching Lensfun profile."),
            );
        });
        // At least one correction must stay selected.
        if !automatic.corrections.geometry && !automatic.corrections.vignetting {
            automatic.corrections = previous.corrections;
        }
        app.set_automatic_lens_correction(automatic);
        app.set_missing_lens_profile_prompt(missing_profile_prompt);
    }

    fn show_edit_replay_detail(ui: &mut Ui, app: &mut CalibRawApp) {
        let mut detail = app.preferences.edit_replay_detail;
        let help = [
            tr("Normal replays the edit category by category. Detailed replays every Develop card and every mask on its own, highlighting each mask before it applies."),
            tr("Showcase makes a short vertical video for social apps: it draws each mask over the photo, then shows the finished edit."),
        ]
        .join(" ");
        moduwu_design::form_combo_with_help(
            ui,
            tr("Edit replay"),
            "settings-edit-replay-detail",
            detail.label(),
            190.0,
            &help,
            |ui| {
                for option in crate::services::replay::ReplayDetail::ALL {
                    moduwu_design::combo_value(ui, &mut detail, option, option.label());
                }
            },
        );
        app.set_edit_replay_detail(detail);
    }

    fn show_edit_in(ui: &mut Ui, app: &mut CalibRawApp) {
        moduwu_design::strong_with_help(
            ui,
            tr("Edit In"),
            tr("Renders the photo with its edits and opens it in another editor."),
        );
        Self::show_edit_in_folder(ui, app);

        let mut format = app.preferences.edit_in.format;
        moduwu_design::form_combo(
            ui,
            tr("Format"),
            "settings-edit-in-format",
            format.label(),
            190.0,
            |ui| {
                for option in crate::edit_in::EditInFormat::ALL {
                    moduwu_design::combo_value(ui, &mut format, option, option.label());
                }
            },
        );
        app.set_edit_in_format(format);

        let mut color_space = app.preferences.edit_in.color_space;
        moduwu_design::form_combo_with_help(
            ui,
            tr("Color space"),
            "settings-edit-in-color-space",
            color_space.label(),
            190.0,
            tr("sRGB displays correctly everywhere. Wider spaces keep more saturated colors but need color-managed viewers; use 16-bit with ProPhoto RGB and Rec. 2020."),
            |ui| {
                for space in crate::pipeline::OutputColorSpace::ALL {
                    moduwu_design::combo_value(ui, &mut color_space, space, space.label());
                }
            },
        );
        app.set_edit_in_color_space(color_space);

        match app.edit_in_support() {
            crate::platform::EditInSupport::Editors => Self::show_editors_row(ui, app),
            crate::platform::EditInSupport::SystemChooser => {
                Self::description(ui, tr("The system asks which application opens the image."));
            }
            crate::platform::EditInSupport::Unavailable => {}
        }
    }

    fn show_export_folder(ui: &mut Ui, app: &mut CalibRawApp) {
        use crate::export_folders::ExportFolder;
        let export_folder = &app.preferences.export_folder;
        let (current, shown) = match &export_folder.choice {
            ExportFolder::PhotoFolder => (FolderChoice::Photo, None),
            ExportFolder::LastExport => (
                FolderChoice::LastExport,
                export_folder
                    .last_export()
                    .map(std::path::Path::to_path_buf),
            ),
            ExportFolder::Folder(folder) => (FolderChoice::Other, Some(folder.clone())),
        };
        let mut choice = current;
        moduwu_design::form_combo_with_help(
            ui,
            tr("Export folder"),
            "settings-export-folder",
            choice.label(),
            190.0,
            tr("The folder export dialogs open in."),
            |ui| {
                for option in [
                    FolderChoice::Photo,
                    FolderChoice::LastExport,
                    FolderChoice::Other,
                ] {
                    moduwu_design::combo_value(ui, &mut choice, option, option.label());
                }
            },
        );
        if choice != current {
            match choice {
                FolderChoice::Other => app.choose_export_folder(),
                FolderChoice::LastExport => app.set_export_folder(ExportFolder::LastExport),
                FolderChoice::Photo | FolderChoice::AppCache => {
                    app.set_export_folder(ExportFolder::PhotoFolder);
                }
            }
        }
        if let Some(folder) = shown {
            if current == FolderChoice::Other {
                if Self::chosen_folder(ui, app, &folder) {
                    app.choose_export_folder();
                }
            } else {
                Self::folder_path_label(ui, &folder);
            }
        }
    }

    /// Where exports go where they are published (Android).
    fn show_export_location(ui: &mut Ui, app: &mut CalibRawApp) {
        use crate::export_folders::PublishedExportLocation;
        fn label(location: PublishedExportLocation) -> &'static str {
            match location {
                PublishedExportLocation::CalibRawFolder => tr("CalibRaw folder"),
                PublishedExportLocation::PhotoFolder => tr("Photo's folder"),
                PublishedExportLocation::Ask => tr("Ask every time"),
            }
        }
        let current = app.preferences.export_location;
        let help = match current {
            PublishedExportLocation::CalibRawFolder => {
                tr("Pictures/CalibRaw, and Movies/CalibRaw for edit replays.")
            }
            PublishedExportLocation::PhotoFolder => tr(
                "Photos in linked folders are exported beside them; photos in CalibRaw's library go to Pictures/CalibRaw.",
            ),
            PublishedExportLocation::Ask => {
                tr("You choose a folder for each export, batch or replay.")
            }
        };
        let mut choice = current;
        moduwu_design::form_combo_with_help(
            ui,
            tr("Export folder"),
            "settings-export-location",
            label(choice),
            190.0,
            help,
            |ui| {
                for option in [
                    PublishedExportLocation::CalibRawFolder,
                    PublishedExportLocation::PhotoFolder,
                    PublishedExportLocation::Ask,
                ] {
                    moduwu_design::combo_value(ui, &mut choice, option, label(option));
                }
            },
        );
        if choice != current {
            app.set_export_location(choice);
        }
    }

    fn show_edit_in_folder(ui: &mut Ui, app: &mut CalibRawApp) {
        use crate::export_folders::EditInFolder;
        let (current, chosen) = match &app.preferences.edit_in.folder {
            EditInFolder::AppCache => (FolderChoice::AppCache, None),
            EditInFolder::PhotoFolder => (FolderChoice::Photo, None),
            EditInFolder::Folder(folder) => (FolderChoice::Other, Some(folder.clone())),
        };
        let mut choice = current;
        moduwu_design::form_combo_with_help(
            ui,
            tr("Folder"),
            "settings-edit-in-folder",
            choice.label(),
            190.0,
            tr("Where Edit In saves the image it opens in another editor."),
            |ui| {
                for option in [
                    FolderChoice::AppCache,
                    FolderChoice::Photo,
                    FolderChoice::Other,
                ] {
                    moduwu_design::combo_value(ui, &mut choice, option, option.label());
                }
            },
        );
        if choice != current {
            match choice {
                FolderChoice::AppCache => app.set_edit_in_folder(EditInFolder::AppCache),
                FolderChoice::Photo | FolderChoice::LastExport => {
                    app.set_edit_in_folder(EditInFolder::PhotoFolder);
                }
                FolderChoice::Other => app.choose_edit_in_folder(),
            }
        }
        if let Some(folder) = chosen {
            if Self::chosen_folder(ui, app, &folder) {
                app.choose_edit_in_folder();
            }
        }
    }

    /// Shows a chosen folder with a button to choose another; returns whether
    /// it was pressed.
    fn chosen_folder(ui: &mut Ui, app: &CalibRawApp, folder: &std::path::Path) -> bool {
        Self::folder_path_label(ui, folder);
        let picker_open = app.ui.desktop_picker_receiver.is_some();
        moduwu_design::action_row(ui, |ui| {
            moduwu_design::secondary_button_enabled(ui, !picker_open, tr("Choose folder…"))
                .clicked()
        })
        .inner
    }

    /// Shows a folder's path, wrapped, in the monospace face.
    fn folder_path_label(ui: &mut Ui, folder: &std::path::Path) {
        ui.add(
            egui::Label::new(egui::RichText::new(folder.display().to_string()).monospace()).wrap(),
        );
    }

    fn show_raw_color_profiles(ui: &mut Ui, app: &mut CalibRawApp) {
        moduwu_design::strong_with_help(
            ui,
            tr("RAW color profiles"),
            tr("Choose how CalibRaw builds the camera-to-working color transform and whether it applies DCP color-rendering stages."),
        );
        let previous_mode = app.preferences.camera_profile_mode;
        let mut mode = previous_mode;
        let profile_mode_help = match mode {
            CameraProfileMode::Automatic => {
                tr("Uses the RAW's embedded camera matrix by default. A DCP selected for an individual image remains explicit.")
            }
            CameraProfileMode::DcpProfiles => {
                tr("Searches the configured folder for this camera. If no safe DCP match exists, CalibRaw falls back to the profile embedded in a DNG, then to the embedded camera matrix.")
            }
            CameraProfileMode::MatrixOnly => {
                tr("Ignores DCP look tables, hue/saturation maps, and profile tone curves and uses the camera/DNG/LibRaw matrix path.")
            }
        };
        moduwu_design::form_combo_with_help(
            ui,
            tr("Profile mode"),
            "settings-camera-profile-mode",
            tr(mode.label()),
            190.0,
            profile_mode_help,
            |ui| {
                moduwu_design::combo_value(
                    ui,
                    &mut mode,
                    CameraProfileMode::Automatic,
                    tr("Automatic"),
                );
                moduwu_design::combo_value(
                    ui,
                    &mut mode,
                    CameraProfileMode::DcpProfiles,
                    tr("Use DCP profiles"),
                );
                moduwu_design::combo_value(
                    ui,
                    &mut mode,
                    CameraProfileMode::MatrixOnly,
                    tr("Embedded matrix only"),
                );
            },
        );
        if mode != previous_mode {
            app.set_camera_profile_mode(mode);
        }

        moduwu_design::section_separator(ui);
        let has_folders = app.caps().has_folders();
        let camera_folder_help = if has_folders {
            tr("Choose a top-level DCP profile folder. CalibRaw searches subfolders recursively. Auto-detect checks common CameraProfiles locations on Windows and macOS.")
        } else {
            tr("Choose a top-level CameraProfiles folder with Android's system picker. CalibRaw recursively imports only .dcp files into private persistent storage, groups matches by camera, and exposes them in Develop.")
        };
        moduwu_design::strong_with_help(ui, tr("Camera profile folder"), camera_folder_help);
        if let Some(label) = &app.android.camera_profile_folder_importing_label {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(tr_fmt("Importing {label}…", &[("label", &label)]))
                        .strong(),
                )
                .wrap(),
            );
        } else if let Some(path) = &app.preferences.camera_profile_folder {
            if has_folders {
                if let Some(label) = &app.preferences.camera_profile_folder_label {
                    ui.small(label);
                }
                ui.add(
                    egui::Label::new(egui::RichText::new(path.display().to_string()).monospace())
                        .wrap(),
                );
            } else {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(
                            app.preferences
                                .camera_profile_folder_label
                                .as_deref()
                                .unwrap_or("CameraProfiles"),
                        )
                        .strong(),
                    )
                    .wrap(),
                );
            }
        } else {
            ui.small(tr("No external DCP folder selected."));
        }
        moduwu_design::action_row(ui, |ui| {
            let choose_label = if app.android.camera_profile_folder_importing_label.is_some() {
                tr("Importing…")
            } else {
                tr("Choose folder…")
            };
            let choose_enabled = !app.android.picker_pending;

            if moduwu_design::secondary_button_enabled(ui, choose_enabled, choose_label)
                .on_hover_text(camera_folder_help)
                .clicked()
            {
                app.choose_camera_profile_folder();
            }
            if has_folders
                && moduwu_design::secondary_button(ui, tr("Auto-detect DCP profiles"))
                    .on_hover_text(tr("Check common CameraProfiles locations."))
                    .clicked()
            {
                app.auto_detect_camera_profile_folder();
            }
            let can_clear = (app.preferences.camera_profile_folder.is_some()
                || app.preferences.camera_profile_auto_detect)
                && !app.android.picker_pending;
            if moduwu_design::secondary_button_enabled(ui, can_clear, tr("Clear"))
                .on_hover_text(tr("Stop using the configured external DCP profile folder."))
                .clicked()
            {
                app.clear_camera_profile_folder();
            }
        });
    }

    fn show_lut_rename_dialog(ctx: &egui::Context, app: &mut CalibRawApp) {
        let Some(rename) = app.luts.rename.as_mut() else {
            return;
        };
        let mut choice = moduwu_design::DialogAction::None;
        let confirm_enabled = !rename.name.trim().is_empty();
        moduwu_design::Dialog::new("lut-rename-dialog", tr("Rename LUT")).show_with_footer(
            ctx,
            |ui| {
                ui.label(tr("LUT name"));
                let response = moduwu_design::dialog_text_field(
                    ui,
                    &mut rename.name,
                    "lut-name",
                    tr("e.g. Film"),
                );
                moduwu_design::request_initial_focus(&response, &mut rename.focus_requested);
            },
            |ui| {
                choice = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    tr("Rename"),
                    confirm_enabled,
                    false,
                    moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
                );
            },
        );
        match choice {
            moduwu_design::DialogAction::Cancel => app.luts.rename = None,
            moduwu_design::DialogAction::Confirm => {
                if let Some(rename) = app.luts.rename.as_ref() {
                    let (id, name) = (rename.id, rename.name.clone());
                    app.rename_lut(id, &name);
                }
            }
            moduwu_design::DialogAction::None => {}
        }
    }

    fn show_lut_remove_confirmation(ctx: &egui::Context, app: &mut CalibRawApp) {
        let Some(id) = app.luts.pending_remove else {
            return;
        };
        let Some(name) = app.luts.entry(id).map(|entry| entry.name.clone()) else {
            app.luts.pending_remove = None;
            return;
        };
        let mut choice = moduwu_design::DialogAction::None;
        moduwu_design::Dialog::new("lut-remove-confirmation", tr("Remove LUT?")).show_with_footer(
            ctx,
            |ui| {
                ui.add(
                    egui::Label::new(tr_fmt(
                        "“{name}” will be removed. Photos that use it keep naming it and are shown without it until it is imported again.",
                        &[("name", &name)],
                    ))
                    .wrap(),
                );
            },
            |ui| {
                choice = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    tr("Remove"),
                    true,
                    true,
                    moduwu_design::DialogKeyboard::CLOSE_ONLY,
                );
            },
        );
        match choice {
            moduwu_design::DialogAction::Cancel => app.luts.pending_remove = None,
            moduwu_design::DialogAction::Confirm => app.remove_lut(id),
            moduwu_design::DialogAction::None => {}
        }
    }

    fn show_ai_status(ui: &mut Ui, _app: &mut CalibRawApp) {
        let statuses = calibraw_ai::ai_session_statuses();
        let mut in_use: Vec<String> = statuses.iter().map(|status| status.label()).collect();
        in_use.sort_unstable();
        in_use.dedup();
        if !in_use.is_empty() {
            let text = tr_fmt("In use: {names}", &[("names", &in_use.join(", "))]);
            if statuses.iter().any(|status| status.gpu_failed()) {
                ui.colored_label(ui.visuals().warn_fg_color, text).on_hover_text(
                    tr("A GPU execution provider failed to start or run. The Diagnostics log lists the reason."),
                );
            } else {
                ui.small(text);
            }
        }
    }

    fn show_onnx_runtime(ui: &mut Ui, app: &mut CalibRawApp) {
        let bundled_runtime = calibraw_ai::runtime::bundled_onnx_runtime_path();
        let runtime_help = if bundled_runtime.is_some() {
            tr("Automatic uses the ONNX Runtime included with CalibRaw. AI tools can fall back to CPU inference. Manual uses a local shared-library override.")
        } else {
            tr("Automatic downloads the verified ONNX Runtime package matching this operating system and CPU architecture when an AI tool first needs it. Manual uses a local shared-library override.")
        };
        let previous_mode = app.ai.runtime_mode;
        let mut runtime_mode = previous_mode;
        moduwu_design::form_row_with_help(
            ui,
            tr("ONNX Runtime"),
            220.0,
            runtime_help,
            |ui, width| {
                moduwu_design::segmented_control(
                    ui,
                    &mut runtime_mode,
                    &[
                        (OnnxRuntimeMode::Automatic, tr("Automatic")),
                        (OnnxRuntimeMode::Manual, tr("Manual")),
                    ],
                    width,
                );
            },
        );
        if runtime_mode != previous_mode {
            app.set_onnx_runtime_mode(runtime_mode);
        }

        match app.ai.runtime_mode {
            OnnxRuntimeMode::Automatic => {
                if let Some(path) = bundled_runtime {
                    if let Some(runtime) = calibraw_ai::runtime::automatic_onnx_runtime_info() {
                        ui.label(tr_fmt(
                            "ONNX Runtime {version} is included with CalibRaw. No runtime download is needed.",
                            &[("version", &runtime.version)],
                        ));
                    }
                    ui.small(tr("AI tools can fall back to CPU inference. AI models are downloaded separately when needed."));
                    if !calibraw_ai::runtime::automatic_onnx_runtime_is_installed() {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            tr_fmt(
                                "The included runtime is missing: {path}. Repair the CalibRaw installation or select a trusted manual runtime.",
                                &[("path", &path.display())],
                            ),
                        );
                    }
                } else {
                    ui.label(tr_fmt(
                        "CalibRaw will select the {os} / {arch} runtime and download it when an AI tool first needs it.",
                        &[("os", &std::env::consts::OS), ("arch", &std::env::consts::ARCH)],
                    ));
                    ui.small(tr("The archive and extracted runtime are cached locally and verified with pinned SHA-256 values."));
                    if let Some(url) = calibraw_ai::runtime::automatic_onnx_runtime_info()
                        .and_then(|runtime| runtime.download_url)
                    {
                        ui.hyperlink_to(tr("View runtime source"), url);
                    }
                }
            }
            OnnxRuntimeMode::Manual => {
                let manual_help = if crate::platform::ONNX_RUNTIME_IS_DLL {
                    tr("Choose a trusted ONNX Runtime 1.22 or newer onnxruntime.dll matching this CalibRaw build's CPU architecture. CalibRaw validates it in an isolated helper process. AI uses the GPU only if WebGPU is built into it. Dependencies must remain beside it.")
                } else {
                    tr("Choose a trusted ONNX Runtime 1.22 or newer shared library built for this hardware. CalibRaw validates it in an isolated helper process. AI uses the GPU only if WebGPU is built into it. Dependencies must remain beside it.")
                };
                if let Some((path, sha256)) = &app.ai.manual_runtime {
                    ui.label(tr("Selected manual runtime:"));
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(path.display().to_string()).monospace(),
                        )
                        .wrap(),
                    );
                    ui.small(tr("Pinned SHA-256:"));
                    ui.add(
                        egui::Label::new(egui::RichText::new(sha256.as_str()).monospace()).wrap(),
                    );
                } else {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        tr("No manual runtime selected. AI tools need a file override or Automatic mode."),
                    );
                }
                moduwu_design::action_row(ui, |ui| {
                    if moduwu_design::secondary_button(ui, tr("Choose ONNX Runtime…"))
                        .on_hover_text(manual_help)
                        .clicked()
                    {
                        app.choose_onnx_runtime();
                    }
                    if moduwu_design::secondary_button_enabled(
                        ui,
                        app.ai.manual_runtime.is_some(),
                        tr("Clear"),
                    )
                    .on_hover_text(tr("Forget the selected manual runtime."))
                    .clicked()
                    {
                        app.clear_onnx_runtime();
                    }
                });
            }
        }
    }

    fn show_automatic_updates(ui: &mut Ui, app: &mut CalibRawApp, setting: &Setting) {
        let mut auto_check = app.preferences.auto_check_updates;
        let permission_denied = app.version_check_permission_denied();
        ui.add_enabled_ui(!permission_denied, |ui| {
            if moduwu_design::toggle_with_help(
                ui,
                &mut auto_check,
                tr(setting.label),
                tr(setting.description),
            )
            .changed()
            {
                app.set_auto_check_updates(auto_check);
            }
        });
    }

    fn show_updates_section(ui: &mut Ui, app: &mut CalibRawApp) {
        ui.strong(format!("CalibRaw {}", env!("CARGO_PKG_VERSION")));
        if !GITHUB_UPDATE_CHECKS_AVAILABLE {
            ui.small(tr_fmt(
                "Updates are delivered through {store}.",
                &[("store", &UPDATE_STORE_NAME)],
            ));
            return;
        }

        moduwu_design::section_separator(ui);
        let permission_denied = app.version_check_permission_denied();
        if permission_denied {
            ui.small(
                tr("Automatic and manual GitHub checks are disabled. Use ‘Review privacy & permission’ to explicitly change this choice."),
            );
        }

        ui.small(tr_fmt(
            "GitHub permission: {status}",
            &[("status", &app.version_check_permission_text())],
        ));
        moduwu_design::action_row(ui, |ui| {
            if moduwu_design::secondary_button(ui, tr("Review privacy & permission")).clicked() {
                app.review_version_check_privacy();
            }
            if moduwu_design::secondary_button_enabled(
                ui,
                app.version_check_permission_granted(),
                tr("Revoke permission"),
            )
            .on_hover_text(tr(
                "Stops future GitHub version checks and disables automatic checks.",
            ))
            .clicked()
            {
                app.revoke_version_check_permission();
            }
        });

        let checking = app.version_check_in_progress();
        let status = app.version_check_status_text();
        moduwu_design::action_row(ui, |ui| {
            if moduwu_design::secondary_button_enabled(
                ui,
                !checking && !permission_denied,
                tr("Check now"),
            )
                .on_hover_text(if permission_denied {
                    tr("GitHub checks are blocked because permission was declined. Use ‘Review privacy & permission’ to change that choice first.")
                } else {
                    tr("Check GitHub for the latest stable CalibRaw release. If permission has not been decided yet, CalibRaw asks first.")
                })
                .clicked()
            {
                app.check_for_updates(true);
            }
            ui.hyperlink_to(
                tr("View releases"),
                format!("{PROJECT_REPOSITORY}/releases"),
            );
        });
        ui.small(status);
    }

    fn show_usage(ui: &mut Ui, app: &mut CalibRawApp) {
        moduwu_design::property_row(ui, tr("Total app use"), |ui| {
            ui.label(crate::app::format_usage_duration(app.app_usage_duration()));
        });
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }

    fn show_about_section(ui: &mut Ui, app: &mut CalibRawApp) {
        ui.strong(format!("CalibRaw {}", env!("CARGO_PKG_VERSION")));
        moduwu_design::section_separator(ui);
        moduwu_design::strong_with_help(
            ui,
            tr("Legal & attributions"),
            tr("Adapted code, bundled data, native libraries, optional AI models, Rust crates, fonts, and icons retain their listed upstream terms and notices."),
        );
        ui.label("Copyright (C) 2026 Duecki and CalibRaw contributors");
        ui.label(tr_fmt(
            "Licensed under {license}.",
            &[("license", &PROJECT_LICENSE_ID)],
        ));
        ui.hyperlink_to(tr("Project source and license"), PROJECT_REPOSITORY);

        moduwu_design::action_row(ui, |ui| {
            if moduwu_design::secondary_button(ui, tr("Copy all legal text"))
                .on_hover_text(tr(
                    "Copy the project license and every bundled third-party notice.",
                ))
                .clicked()
            {
                let legal_text = format!(
                    "{PROJECT_LICENSE}\n\n{THIRD_PARTY_NOTICES}\n\n{RUST_DEPENDENCY_LICENSES}"
                );
                match app.copy_text_to_clipboard("CalibRaw legal notices", &legal_text) {
                    None => ui.ctx().copy_text(legal_text),
                    Some(Ok(())) => calibraw_core::diagnostics::record(
                        "CalibRaw legal notices copied to Android clipboard",
                    ),
                    Some(Err(error)) => calibraw_core::diagnostics::record(format!(
                        "Android legal-notice clipboard copy failed: {error}"
                    )),
                }
            }
        });

        let license = "GNU GPL v3 or later";
        moduwu_design::disclosure(ui, license, license, false, |ui| {
            Self::legal_text(ui, PROJECT_LICENSE, 16)
        });
        let notices = tr("Project and third-party notices");
        moduwu_design::disclosure(ui, notices, notices, false, |ui| {
            Self::legal_text(ui, THIRD_PARTY_NOTICES, 18)
        });
        let dependencies = tr("Rust dependencies, fonts, and icons");
        moduwu_design::disclosure(ui, dependencies, dependencies, false, |ui| {
            Self::legal_text(ui, RUST_DEPENDENCY_LICENSES, 18)
        });
    }

    fn show_diagnostics_section(ui: &mut Ui, app: &mut CalibRawApp, layout: ScreenLayout) {
        Self::description(
            ui,
            tr("For comparisons, open the same RAW and run an export on each device, then copy the log. It includes platform, GPU/backend, RAW calibration, fingerprints, and timing information."),
        );

        let mut diagnostic_log = diagnostics_snapshot_with_ai_backends();
        moduwu_design::action_row(ui, |ui| {
            if moduwu_design::secondary_button(ui, tr("Copy log"))
                .on_hover_text(tr("Copy the complete diagnostic report."))
                .clicked()
            {
                match app.copy_text_to_clipboard("CalibRaw diagnostics", &diagnostic_log) {
                    None => ui.ctx().copy_text(diagnostic_log.clone()),
                    Some(Ok(())) => calibraw_core::diagnostics::record(
                        "Diagnostic log copied to Android clipboard",
                    ),
                    Some(Err(error)) => calibraw_core::diagnostics::record(format!(
                        "Android clipboard copy failed: {error}"
                    )),
                }
            }
            if moduwu_design::secondary_button(ui, tr("Clear events"))
                .on_hover_text(tr(
                    "Clear recorded runtime events from the diagnostic report.",
                ))
                .clicked()
            {
                calibraw_core::diagnostics::clear();
                diagnostic_log = diagnostics_snapshot_with_ai_backends();
            }
        });

        let rows = match layout {
            ScreenLayout::Horizontal => 16,
            ScreenLayout::Vertical => 10,
        };
        let mut diagnostic_view = diagnostic_log.as_str();
        let view_log = tr("View diagnostic log");
        moduwu_design::disclosure(ui, view_log, view_log, false, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut diagnostic_view)
                    .font(egui::TextStyle::Monospace)
                    .interactive(false)
                    .desired_rows(rows)
                    .desired_width(f32::INFINITY),
            );
        });
    }

    /// The line under a section's header that says what its settings apply
    /// to; Settings may keep descriptions.
    fn description(ui: &mut Ui, text: &str) {
        ui.add(
            egui::Label::new(
                egui::RichText::new(text)
                    .small()
                    .color(ui.visuals().weak_text_color()),
            )
            .wrap(),
        );
    }

    fn legal_text(ui: &mut Ui, text: &str, rows: usize) {
        let mut view = text;
        ui.add(
            egui::TextEdit::multiline(&mut view)
                .font(egui::TextStyle::Monospace)
                .interactive(false)
                .desired_rows(rows)
                .desired_width(f32::INFINITY),
        );
    }
}
