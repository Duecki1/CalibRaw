use crate::app::{CalibRawApp, PreviewQuality, SetupSection, SetupStep};
use crate::ui::settings::Settings;
use eframe::egui;
use egui_phosphor::bold;

use crate::i18n::{tr, tr_fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnboardingAction {
    Back,
    Next,
    Finish,
    /// Finishes without the system's prompt for the notification permission.
    FinishWithoutNotifications,
    /// Answers the update-check question, then goes on as `Next` or `Finish`.
    AnswerUpdateChecks {
        allowed: bool,
    },
}

/// Where the open page is among setup's pages.
#[derive(Clone, Copy)]
struct PagePosition {
    index: usize,
    count: usize,
    has_previous: bool,
    has_next: bool,
}

pub(crate) fn show(ctx: &egui::Context, app: &mut CalibRawApp) {
    let Some(flow) = &app.ui.setup else {
        return;
    };
    let step = flow.step();
    let sections = flow.sections().to_vec();
    let position = PagePosition {
        index: flow.index(),
        count: flow.len(),
        has_previous: flow.has_previous(),
        has_next: flow.has_next(),
    };

    let mut action = None;
    moduwu_design::Dialog::new(("calibraw-first-run-onboarding", step), step.title())
        .size(moduwu_design::DialogSize::Wide)
        .show_with_footer(
            ctx,
            |ui| show_step_body(ui, app, &sections, position),
            |ui| {
                action = if step == SetupStep::Notifications {
                    show_notification_answers(ui, position)
                } else if sections.contains(&SetupSection::UpdateChecks) {
                    show_update_check_answers(ui, position)
                } else {
                    show_navigation(ui, position)
                };
            },
        );

    match action {
        Some(OnboardingAction::Back) => {
            if let Some(flow) = app.ui.setup.as_mut() {
                flow.back();
            }
        }
        Some(OnboardingAction::Next) => {
            if let Some(flow) = app.ui.setup.as_mut() {
                flow.next();
            }
        }
        Some(OnboardingAction::Finish) => app.finish_setup(true),
        Some(OnboardingAction::FinishWithoutNotifications) => app.finish_setup(false),
        Some(OnboardingAction::AnswerUpdateChecks { allowed }) => {
            if let Some(flow) = app.ui.setup.as_mut() {
                flow.answer_update_checks(allowed);
                flow.next();
            }
            if !position.has_next {
                app.finish_setup(true);
            }
        }
        None => {}
    }
}

/// The page's place in setup, then its questions. A page with one question
/// is introduced by it under the dialog's title; a page with several
/// titles each.
fn show_step_body(
    ui: &mut egui::Ui,
    app: &mut CalibRawApp,
    sections: &[SetupSection],
    position: PagePosition,
) {
    if position.count > 1 {
        ui.weak(tr_fmt(
            "Step {step} of {count}",
            &[("step", &(position.index + 1)), ("count", &position.count)],
        ));
    }
    let titled = sections.len() > 1;
    for (index, &section) in sections.iter().enumerate() {
        if index > 0 {
            moduwu_design::section_separator(ui);
        }
        // Export names fold into a disclosure that carries its title and
        // introduction.
        if section != SetupSection::ExportNames {
            if titled {
                moduwu_design::section_title(ui, section.title());
            }
            let introduction = section.introduction();
            if !introduction.is_empty() {
                ui.label(introduction);
                ui.add_space(moduwu_design::SPACE_SM);
            }
        }
        show_section_body(ui, app, section);
    }
}

fn show_section_body(ui: &mut egui::Ui, app: &mut CalibRawApp, section: SetupSection) {
    match section {
        SetupSection::Appearance => show_appearance(ui, app),
        SetupSection::Preview => show_preview(ui, app),
        SetupSection::AiQuality => show_ai_quality(ui, app),
        SetupSection::CameraMatch => Settings::show_setup_options(ui, app, section),
        SetupSection::CameraProfiles => show_camera_profiles(ui, app),
        SetupSection::ExportNames => show_export_names(ui, app),
        SetupSection::UpdateChecks => show_update_checks(ui),
        SetupSection::Discord => show_discord(ui, app),
        SetupSection::Notifications => show_notifications(ui),
    }
}

fn show_appearance(ui: &mut egui::Ui, app: &mut CalibRawApp) {
    Settings::show_setup_options(ui, app, SetupSection::Appearance);
    ui.add_space(moduwu_design::SPACE_SM);
    let sample_color = app
        .preferences
        .preview_backdrop
        .color(app.ui.adaptive_preview_backdrop);
    let (sample, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(1.0), 38.0),
        egui::Sense::hover(),
    );
    ui.painter().rect_filled(sample, 6.0, sample_color);
    ui.painter().rect_stroke(
        sample,
        6.0,
        ui.visuals().widgets.noninteractive.bg_stroke,
        egui::StrokeKind::Inside,
    );
}

fn show_preview(ui: &mut egui::Ui, app: &mut CalibRawApp) {
    Settings::show_setup_options(ui, app, SetupSection::Preview);
    let constrained = app.caps().constrained_memory();
    let quality = app.preview.quality;
    ui.add_space(moduwu_design::SPACE_SM);
    ui.small(if constrained {
        match quality {
            PreviewQuality::Low => tr("50% render density · lowest GPU memory use"),
            PreviewQuality::Medium => tr("75% render density · lighter on the GPU"),
            PreviewQuality::High => tr("90% render density · nearly exact previews"),
            PreviewQuality::Max => tr("100% render density · exact screen pixels"),
        }
    } else {
        match quality {
            PreviewQuality::Low => tr("75% render density · lowest GPU memory use"),
            PreviewQuality::Medium => tr("100% render density · exact screen pixels"),
            PreviewQuality::High => tr("125% render density · finer detail"),
            PreviewQuality::Max => tr("150% render density · supersampled previews"),
        }
    });
}

fn show_ai_quality(ui: &mut egui::Ui, app: &mut CalibRawApp) {
    app.preselect_recommended_ai_qualities();
    Settings::show_setup_options(ui, app, SetupSection::AiQuality);
    ui.add_space(moduwu_design::SPACE_SM);
    ui.small(crate::ui::settings::subject_mask_quality_descriptions());
}

fn show_camera_profiles(ui: &mut egui::Ui, app: &mut CalibRawApp) {
    let auto_detect_available = !crate::platform::camera_profile_search_locations().is_empty();
    if auto_detect_available {
        ui.small(tr("Auto-detect looks for a CameraProfiles folder in:"));
        for location in crate::platform::camera_profile_search_locations() {
            ui.add(egui::Label::new(egui::RichText::new(*location).monospace().small()).wrap());
        }
        ui.add_space(moduwu_design::SPACE_SM);
    }

    moduwu_design::action_row(ui, |ui| {
        if auto_detect_available
            && moduwu_design::secondary_button(ui, tr("Auto-detect (Recommended)")).clicked()
        {
            app.auto_detect_camera_profile_folder();
        }
        if moduwu_design::secondary_button_enabled(
            ui,
            app.ui.desktop_picker_receiver.is_none(),
            tr("Choose folder…"),
        )
        .on_hover_text(tr("CalibRaw searches subfolders recursively."))
        .clicked()
        {
            app.choose_camera_profile_folder();
        }
        if moduwu_design::secondary_button(ui, tr("Not now")).clicked() {
            app.clear_camera_profile_folder();
        }
    });

    ui.add_space(moduwu_design::SPACE_SM);
    if let Some(folder) = &app.preferences.camera_profile_folder {
        ui.small(
            app.preferences
                .camera_profile_folder_label
                .as_deref()
                .unwrap_or(tr("DCP profiles")),
        );
        ui.add(
            egui::Label::new(egui::RichText::new(folder.display().to_string()).monospace()).wrap(),
        );
    } else if auto_detect_available && app.preferences.camera_profile_auto_detect {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            tr("No CameraProfiles folder was found."),
        );
    } else {
        ui.small(tr(
            "No DCP profile folder selected. You can add one later in Settings.",
        ));
    }
}

fn show_discord(ui: &mut egui::Ui, app: &mut CalibRawApp) {
    Settings::show_setup_options(ui, app, SetupSection::Discord);
    ui.add_space(moduwu_design::SPACE_SM);
    ui.small(tr(
        "This is optional and disabled by default. You can change it later in Settings.",
    ));
}

fn show_export_names(ui: &mut egui::Ui, app: &mut CalibRawApp) {
    let section = SetupSection::ExportNames;
    moduwu_design::disclosure(ui, "setup-export-names", section.title(), false, |ui| {
        ui.label(section.introduction());
        Settings::show_setup_options(ui, app, section);
    });
}

/// What the update check sends. `show_update_check_answers` takes the answer.
fn show_update_checks(ui: &mut egui::Ui) {
    crate::app::show_version_check_privacy(ui, tr("check GitHub for updates at startup"), None);
}

/// The tasks that notify: whatever shows a progress dialog
/// (`app::task_service`).
fn show_notifications(ui: &mut egui::Ui) {
    let tasks = [
        (bold::EXPORT, tr("Exports and Edit Replays")),
        (
            bold::STACK,
            tr("Merges such as HDR, panoramas and star trails"),
        ),
        (
            bold::SPARKLE,
            tr("AI masks, AI denoise, Remove and AI model downloads"),
        ),
        (
            bold::DOWNLOAD_SIMPLE,
            tr("Photo imports and edits to several photos"),
        ),
    ];
    ui.scope(|ui| {
        // Lines of text, not controls to touch.
        ui.spacing_mut().interact_size.y = 0.0;
        for (icon, task) in tasks {
            ui.horizontal(|ui| {
                let size = ui.text_style_height(&egui::TextStyle::Body);
                let (frame, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
                moduwu_design::Glyph::from(icon).paint_in(
                    ui.painter(),
                    frame,
                    size,
                    ui.visuals().weak_text_color(),
                );
                ui.add(egui::Label::new(task).wrap());
            });
        }
    });
    ui.add_space(moduwu_design::SPACE_SM);
    ui.label(tr(
        "CalibRaw only notifies you about tasks like these, and they also run without notifications. Android asks for your permission next. You can change it later in Android's settings.",
    ));
}

/// The notification page's footer: on to the system's permission prompt, or
/// past it. Android wants every such explanation to offer a way out:
/// <https://developer.android.com/training/permissions/requesting#principles>
fn show_notification_answers(
    ui: &mut egui::Ui,
    position: PagePosition,
) -> Option<OnboardingAction> {
    show_answers(
        ui,
        position,
        tr("Continue"),
        OnboardingAction::Finish,
        OnboardingAction::FinishWithoutNotifications,
    )
}

/// The footer of the page that asks about update checks. It answers only that
/// question: the accepting button names it, and any other question on the page
/// has its own control.
fn show_update_check_answers(
    ui: &mut egui::Ui,
    position: PagePosition,
) -> Option<OnboardingAction> {
    show_answers(
        ui,
        position,
        tr("Allow automatic checks"),
        OnboardingAction::AnswerUpdateChecks { allowed: true },
        OnboardingAction::AnswerUpdateChecks { allowed: false },
    )
}

/// A footer that answers the page's question in place of Next: `accept`,
/// "Not now" for `decline`, and Back where setup has other pages. `accept`
/// takes Next's place in the footer, so tapping on through setup never
/// declines.
fn show_answers(
    ui: &mut egui::Ui,
    position: PagePosition,
    accept_label: &str,
    accept: OnboardingAction,
    decline: OnboardingAction,
) -> Option<OnboardingAction> {
    let not_now = |ui: &mut egui::Ui| moduwu_design::secondary_button(ui, tr("Not now")).clicked();
    // A bottom sheet stacks its actions up from the screen's edge, where Next
    // sits right above Back: "Not now" goes on top to leave that place to
    // `accept`. A centred dialog has both rightmost, added first.
    let stacked = ui.layout().is_vertical();
    let declined_above = stacked && not_now(ui);
    let accepted = moduwu_design::primary_action_button(ui, accept_label).clicked();
    let declined = declined_above || (!stacked && not_now(ui));
    // Disabled on the first page, as in `show_navigation`, to hold its place.
    let back = position.count > 1
        && moduwu_design::secondary_button_enabled(ui, position.has_previous, tr("Back")).clicked();
    if accepted {
        Some(accept)
    } else if declined {
        Some(decline)
    } else {
        back.then_some(OnboardingAction::Back)
    }
}

fn show_navigation(ui: &mut egui::Ui, position: PagePosition) -> Option<OnboardingAction> {
    // Footer actions are added primary first.
    let (label, next) = if position.has_next {
        (tr("Next"), OnboardingAction::Next)
    } else if position.count > 1 {
        (tr("Finish setup"), OnboardingAction::Finish)
    } else {
        (tr("Done"), OnboardingAction::Finish)
    };
    let forward = moduwu_design::primary_action_button(ui, label).clicked();
    let back =
        moduwu_design::secondary_button_enabled(ui, position.has_previous, tr("Back")).clicked();
    if forward {
        Some(next)
    } else {
        back.then_some(OnboardingAction::Back)
    }
}

impl SetupStep {
    fn title(self) -> &'static str {
        match self {
            Self::Welcome => tr("Welcome to CalibRaw"),
            Self::Performance => tr("Preview & performance"),
            Self::Editing => tr("Editing"),
            Self::Privacy => tr("Privacy"),
            Self::Notifications => tr("Notifications"),
        }
    }
}

impl SetupSection {
    fn title(self) -> &'static str {
        match self {
            Self::Appearance => tr("Welcome to CalibRaw"),
            Self::Preview => tr("Preview setup"),
            Self::AiQuality => tr("AI model quality"),
            Self::CameraMatch => tr("Camera match"),
            Self::ExportNames => tr("Export file names"),
            Self::CameraProfiles => tr("Camera profiles"),
            Self::UpdateChecks => tr("GitHub update checks"),
            Self::Discord => tr("Discord Rich Presence"),
            Self::Notifications => tr("Notifications"),
        }
    }

    /// Empty when the section's body explains it.
    fn introduction(self) -> &'static str {
        match self {
            Self::Appearance => {
                tr("Choose how CalibRaw looks and the background shown around your photographs.")
            }
            Self::Preview => {
                tr("Choose the balance between interactive preview detail and GPU memory use.")
            }
            Self::AiQuality => {
                tr("Choose the model quality for subject, people and object masks and scene depth on this device. Each choice shows how well it suits this device. Models are downloaded when first needed.")
            }
            Self::CameraMatch => tr("Match new photos to the camera's look?"),
            Self::ExportNames => {
                tr("Choose how CalibRaw names exported files. You can combine source details with your own text.")
            }
            Self::CameraProfiles => {
                tr("Choose where CalibRaw finds DCP camera profiles for your RAW files.")
            }
            Self::UpdateChecks => "",
            Self::Discord => {
                tr("Choose whether Discord may show that you are browsing or editing in CalibRaw.")
            }
            Self::Notifications => {
                tr("Long tasks go on while you use another app. A notification then shows their progress, and another tells you when they are done. CalibRaw uses notifications for:")
            }
        }
    }
}
