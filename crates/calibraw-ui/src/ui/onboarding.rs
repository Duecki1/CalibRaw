use crate::app::{CalibRawApp, ErrorKind, OnboardingStep, PreviewQuality};
use crate::ui::settings::Settings;
use eframe::egui;

use crate::i18n::{tr, tr_fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnboardingAction {
    Back,
    Next,
    Finish,
}

pub(crate) fn show(ctx: &egui::Context, app: &mut CalibRawApp) {
    let Some(step) = app.ui.onboarding_step else {
        return;
    };
    let steps = OnboardingStep::pending(app);

    let mut action = None;
    moduwu_design::Dialog::new(("calibraw-first-run-onboarding", step), step.title())
        .size(moduwu_design::DialogSize::Wide)
        .show_with_footer(
            ctx,
            |ui| show_step_body(ui, app, steps, step),
            |ui| action = show_navigation(ui, steps, step),
        );

    match action {
        Some(OnboardingAction::Back) => {
            if let Some(previous) = step.previous(steps) {
                app.ui.onboarding_step = Some(previous);
            }
        }
        Some(OnboardingAction::Next) => app.ui.onboarding_step = step.next(steps),
        Some(OnboardingAction::Finish) => {
            app.preferences.onboarding_completed = true;
            app.preferences.subject_mask_quality_chosen = true;
            app.preferences.people_mask_quality_chosen = true;
            app.preferences.scene_depth_quality_chosen = true;
            app.preferences.object_mask_quality_chosen = true;
            // Leaving the question as shown (on unless turned off) answers it.
            app.preferences.camera_match_new_photos = Some(app.camera_match_enabled());
            app.ui.onboarding_step = None;
            if !app.persist_performance_settings() {
                app.report_error(
                    ErrorKind::Settings,
                    tr("Setup is complete, but CalibRaw could not save the first-run preferences.")
                        .to_owned(),
                );
            }
        }
        None => {}
    }
}

fn show_step_body(
    ui: &mut egui::Ui,
    app: &mut CalibRawApp,
    steps: &[OnboardingStep],
    step: OnboardingStep,
) {
    show_header(ui, steps, step);
    ui.add_space(moduwu_design::SPACE_SM);
    match step {
        OnboardingStep::Appearance => show_appearance(ui, app),
        OnboardingStep::Preview => show_preview(ui, app),
        OnboardingStep::AiQuality => show_ai_quality(ui, app),
        OnboardingStep::CopyPaste | OnboardingStep::CameraMatch | OnboardingStep::ExportNames => {
            Settings::show_setup_options(ui, app, step);
        }
        OnboardingStep::CameraProfiles => show_camera_profiles(ui, app),
        OnboardingStep::Discord => show_discord(ui, app),
    }
}

/// The step's place in the setup and what it is for. The dialog's header
/// shows the step title.
fn show_header(ui: &mut egui::Ui, steps: &[OnboardingStep], step: OnboardingStep) {
    if steps.len() > 1 {
        ui.weak(tr_fmt(
            "Step {step} of {count}",
            &[("step", &(step.index(steps) + 1)), ("count", &steps.len())],
        ));
    }
    ui.label(step.introduction());
}

fn show_appearance(ui: &mut egui::Ui, app: &mut CalibRawApp) {
    Settings::show_setup_options(ui, app, OnboardingStep::Appearance);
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
    Settings::show_setup_options(ui, app, OnboardingStep::Preview);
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
    Settings::show_setup_options(ui, app, OnboardingStep::AiQuality);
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
            && moduwu_design::primary_action_button(ui, tr("Auto-detect (Recommended)")).clicked()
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
    Settings::show_setup_options(ui, app, OnboardingStep::Discord);
    ui.add_space(moduwu_design::SPACE_SM);
    ui.small(tr(
        "This is optional and disabled by default. You can change it later in Settings.",
    ));
}

fn show_navigation(
    ui: &mut egui::Ui,
    steps: &[OnboardingStep],
    step: OnboardingStep,
) -> Option<OnboardingAction> {
    // Footer actions are added primary first.
    let (label, next) = if step.next(steps).is_some() {
        (tr("Next"), OnboardingAction::Next)
    } else if steps.len() > 1 {
        (tr("Finish setup"), OnboardingAction::Finish)
    } else {
        (tr("Done"), OnboardingAction::Finish)
    };
    let forward = moduwu_design::primary_action_button(ui, label).clicked();
    let back =
        moduwu_design::secondary_button_enabled(ui, step.previous(steps).is_some(), tr("Back"))
            .clicked();
    if forward {
        Some(next)
    } else {
        back.then_some(OnboardingAction::Back)
    }
}

impl OnboardingStep {
    /// Setup order; navigation and step numbers derive from it. Camera
    /// profiles and Discord stay last so platforms without a camera profile
    /// folder or Rich Presence can drop them from the end.
    const ALL: &'static [Self] = &[
        Self::Appearance,
        Self::Preview,
        Self::AiQuality,
        Self::CopyPaste,
        Self::CameraMatch,
        Self::ExportNames,
        Self::CameraProfiles,
        Self::Discord,
    ];

    /// `ALL` for builds without Discord Rich Presence.
    const ALL_WITHOUT_DISCORD: &'static [Self] = match Self::ALL.split_last() {
        Some((Self::Discord, rest)) => rest,
        _ => panic!("the Discord step must be the last setup step"),
    };

    /// `ALL` where camera profiles are imported through the system picker in
    /// Settings, which has no Rich Presence either.
    const ALL_WITHOUT_CAMERA_PROFILES: &'static [Self] =
        match Self::ALL_WITHOUT_DISCORD.split_last() {
            Some((Self::CameraProfiles, rest)) => rest,
            _ => panic!("the camera profile step must precede the Discord step"),
        };

    /// Steps added after setup first shipped, shown alone to users who
    /// finished an earlier setup and have not answered them: the AI quality
    /// choices, the Camera match question, or both.
    const CATCH_UP_QUALITY: &'static [Self] = &[Self::AiQuality];
    const CATCH_UP_CAMERA_MATCH: &'static [Self] = &[Self::CameraMatch];
    const CATCH_UP_BOTH: &'static [Self] = &[Self::AiQuality, Self::CameraMatch];

    /// The steps a user still has to go through, empty when none.
    pub(crate) fn pending(app: &CalibRawApp) -> &'static [Self] {
        use calibraw_ai::models::object::ObjectMaskQuality;
        use calibraw_ai::models::people::PeopleMaskQuality;
        use calibraw_ai::models::scene_geometry::SceneDepthQuality;
        // The quality step asks for every AI quality this device offers: the
        // subject-mask quality, the people-mask, scene-depth and object-mask
        // qualities it gained. A user who finished an earlier setup
        // that had fewer still has those choices outstanding and is shown the
        // step once again. Where the device offers a single quality for a
        // model there is nothing left to ask.
        let quality_choices_outstanding = !app.preferences.subject_mask_quality_chosen
            || !(app.preferences.people_mask_quality_chosen
                || PeopleMaskQuality::available().len() < 2)
            || !(app.preferences.scene_depth_quality_chosen
                || SceneDepthQuality::AVAILABLE.len() < 2)
            || !(app.preferences.object_mask_quality_chosen
                || ObjectMaskQuality::AVAILABLE.len() < 2);
        Self::pending_with(
            app.preferences.onboarding_completed,
            quality_choices_outstanding,
            app.preferences.camera_match_new_photos.is_none(),
            app.caps().has_folders(),
            app.discord_rich_presence_supported() && app.discord_rich_presence_configured(),
        )
    }

    /// `quality_choices_outstanding`: setup has an AI-quality choice this
    /// device offers that the user has not made. `camera_match_outstanding`:
    /// the Camera match question has not been answered.
    fn pending_with(
        onboarding_completed: bool,
        quality_choices_outstanding: bool,
        camera_match_outstanding: bool,
        camera_profile_folders: bool,
        discord_supported: bool,
    ) -> &'static [Self] {
        if !onboarding_completed {
            return if !camera_profile_folders {
                Self::ALL_WITHOUT_CAMERA_PROFILES
            } else if discord_supported {
                Self::ALL
            } else {
                Self::ALL_WITHOUT_DISCORD
            };
        }
        match (quality_choices_outstanding, camera_match_outstanding) {
            (true, true) => Self::CATCH_UP_BOTH,
            (true, false) => Self::CATCH_UP_QUALITY,
            (false, true) => Self::CATCH_UP_CAMERA_MATCH,
            (false, false) => &[],
        }
    }

    fn index(self, steps: &[Self]) -> usize {
        // The shown step is always one of the pending `steps`.
        steps
            .iter()
            .position(|&step| step == self)
            .unwrap_or_default()
    }

    fn next(self, steps: &[Self]) -> Option<Self> {
        steps.get(self.index(steps) + 1).copied()
    }

    fn previous(self, steps: &[Self]) -> Option<Self> {
        self.index(steps)
            .checked_sub(1)
            .and_then(|index| steps.get(index).copied())
    }

    fn title(self) -> &'static str {
        match self {
            Self::Appearance => tr("Welcome to CalibRaw"),
            Self::Preview => tr("Preview setup"),
            Self::AiQuality => tr("AI model quality"),
            Self::CopyPaste => tr("Copy & paste setup"),
            Self::CameraMatch => tr("Camera match"),
            Self::ExportNames => tr("Export file names"),
            Self::CameraProfiles => tr("Camera profiles"),
            Self::Discord => tr("Discord Rich Presence"),
        }
    }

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
            Self::CopyPaste => {
                tr("Choose which edit categories are included when copying and pasting adjustments.")
            }
            Self::CameraMatch => tr("Match new photos to the camera's look?"),
            Self::ExportNames => {
                tr("Choose how CalibRaw names exported files. You can combine source details with your own text.")
            }
            Self::CameraProfiles => {
                tr("Choose where CalibRaw finds DCP camera profiles for your RAW files.")
            }
            Self::Discord => {
                tr("Choose whether Discord may show that you are browsing or editing in CalibRaw.")
            }
        }
    }
}
