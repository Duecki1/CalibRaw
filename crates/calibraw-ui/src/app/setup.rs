//! First-run setup: its questions, the pages they are asked on, and the
//! answers it saves when finished. `ui::onboarding` draws it.

use super::{CalibRawApp, ErrorKind, GITHUB_UPDATE_CHECKS_AVAILABLE};
use crate::i18n::tr;

/// One question setup asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SetupSection {
    Appearance,
    Preview,
    AiQuality,
    /// Whether new photos are matched to their camera's look.
    CameraMatch,
    /// Where camera profiles are read from a folder: Android imports them
    /// from Settings.
    CameraProfiles,
    ExportNames,
    /// Builds that check GitHub for releases: the consent to do so. The
    /// page's footer answers it, so it comes last on its page.
    UpdateChecks,
    /// Desktop only, where Discord can be reached.
    Discord,
    /// What notifications are for, where the system asks for the permission
    /// to post them (Android 13 and later) and has not yet.
    Notifications,
}

/// One page of setup. Every platform shows the steps that have a question
/// for it, in this order. `Notifications` stays last: the system's permission
/// prompt follows it as setup closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SetupStep {
    Welcome,
    Performance,
    Editing,
    Privacy,
    Notifications,
}

impl SetupStep {
    const ALL: [Self; 5] = [
        Self::Welcome,
        Self::Performance,
        Self::Editing,
        Self::Privacy,
        Self::Notifications,
    ];

    /// The questions the step can ask, in display order.
    const fn sections(self) -> &'static [SetupSection] {
        match self {
            Self::Welcome => &[SetupSection::Appearance],
            Self::Performance => &[SetupSection::Preview, SetupSection::AiQuality],
            Self::Editing => &[
                SetupSection::CameraMatch,
                SetupSection::CameraProfiles,
                SetupSection::ExportNames,
            ],
            Self::Privacy => &[SetupSection::Discord, SetupSection::UpdateChecks],
            Self::Notifications => &[SetupSection::Notifications],
        }
    }
}

impl SetupSection {
    /// Whether this build and device can ask the question.
    fn applies(self, app: &CalibRawApp) -> bool {
        match self {
            Self::Appearance
            | Self::Preview
            | Self::AiQuality
            | Self::CameraMatch
            | Self::ExportNames => true,
            Self::CameraProfiles => app.caps().has_folders(),
            Self::UpdateChecks => GITHUB_UPDATE_CHECKS_AVAILABLE,
            Self::Discord => {
                app.discord_rich_presence_supported() && app.discord_rich_presence_configured()
            }
            Self::Notifications => app.platform.notification_permission_unasked(),
        }
    }

    /// Whether a user who finished an earlier setup has not answered the
    /// question yet, because it was added since.
    fn outstanding(self, app: &CalibRawApp) -> bool {
        use calibraw_ai::models::depth::SceneDepthQuality;
        use calibraw_ai::models::object::ObjectMaskQuality;
        use calibraw_ai::models::people::PeopleMaskQuality;
        let preferences = &app.preferences;
        match self {
            Self::Appearance
            | Self::Preview
            | Self::CameraProfiles
            | Self::ExportNames
            | Self::Discord => false,
            // The quality question asks for every AI quality this device
            // offers: the subject-mask quality, the people-mask, scene-depth
            // and object-mask qualities it gained. A user who finished an
            // earlier setup that had fewer still has those choices
            // outstanding. Where the device offers a single quality for a
            // model there is nothing left to ask.
            Self::AiQuality => {
                !preferences.subject_mask_quality_chosen
                    || !(preferences.people_mask_quality_chosen
                        || PeopleMaskQuality::available().len() < 2)
                    || !(preferences.scene_depth_quality_chosen
                        || SceneDepthQuality::AVAILABLE.len() < 2)
                    || !(preferences.object_mask_quality_chosen
                        || ObjectMaskQuality::AVAILABLE.len() < 2)
            }
            Self::CameraMatch => preferences.camera_match_new_photos.is_none(),
            // It only applies until it is answered.
            Self::Notifications => true,
            // Exactly when the start-up check would otherwise have to ask.
            Self::UpdateChecks => {
                preferences.github_update_check_allowed.is_none() && preferences.auto_check_updates
            }
        }
    }
}

struct SetupPage {
    step: SetupStep,
    sections: Vec<SetupSection>,
}

/// Setup while it is open. Its pages are chosen once, when it opens, so
/// answering a question cannot add or remove a page on screen.
pub(crate) struct SetupFlow {
    /// Never empty; `current` is always a valid index into it.
    pages: Vec<SetupPage>,
    current: usize,
    /// Whether the user allowed update checks, saved only when setup finishes
    /// so that going back and changing the answer leaves no permission behind.
    update_checks_allowed: bool,
}

impl SetupFlow {
    /// The pages `app` has questions for: every question that applies on a
    /// first run, else only those added since the user finished setup.
    /// `None` when there is nothing to ask.
    pub(crate) fn open(app: &CalibRawApp) -> Option<Self> {
        let first_run = !app.preferences.onboarding_completed;
        let pages: Vec<SetupPage> = SetupStep::ALL
            .into_iter()
            .filter_map(|step| {
                let sections: Vec<SetupSection> = step
                    .sections()
                    .iter()
                    .copied()
                    .filter(|section| {
                        section.applies(app) && (first_run || section.outstanding(app))
                    })
                    .collect();
                (!sections.is_empty()).then_some(SetupPage { step, sections })
            })
            .collect();
        (!pages.is_empty()).then_some(Self {
            pages,
            current: 0,
            // The page that asks cannot be passed without an answer.
            update_checks_allowed: false,
        })
    }

    fn page(&self) -> &SetupPage {
        // `open` builds at least one page and `back`/`next` keep `current`
        // within them.
        &self.pages[self.current]
    }

    pub(crate) fn step(&self) -> SetupStep {
        self.page().step
    }

    /// The questions on the current page, in display order.
    pub(crate) fn sections(&self) -> &[SetupSection] {
        &self.page().sections
    }

    pub(crate) fn index(&self) -> usize {
        self.current
    }

    pub(crate) fn len(&self) -> usize {
        self.pages.len()
    }

    pub(crate) fn has_previous(&self) -> bool {
        self.current > 0
    }

    pub(crate) fn has_next(&self) -> bool {
        self.current + 1 < self.pages.len()
    }

    pub(crate) fn back(&mut self) {
        self.current = self.current.saturating_sub(1);
    }

    pub(crate) fn next(&mut self) {
        if self.has_next() {
            self.current += 1;
        }
    }

    /// Whether any page asks `section`.
    pub(crate) fn shows(&self, section: SetupSection) -> bool {
        self.pages
            .iter()
            .any(|page| page.sections.contains(&section))
    }

    pub(crate) fn answer_update_checks(&mut self, allowed: bool) {
        self.update_checks_allowed = allowed;
    }
}

impl CalibRawApp {
    /// Closes setup and saves its answers. With `ask_for_notifications`, the
    /// system then asks for the permission the notification page explained;
    /// it changes nothing where setup had no such page.
    pub(crate) fn finish_setup(&mut self, ask_for_notifications: bool) {
        let Some(flow) = self.ui.setup.take() else {
            return;
        };
        self.preferences.onboarding_completed = true;
        self.preferences.subject_mask_quality_chosen = true;
        self.preferences.people_mask_quality_chosen = true;
        self.preferences.scene_depth_quality_chosen = true;
        self.preferences.object_mask_quality_chosen = true;
        // Leaving the question as shown (on unless turned off) answers it.
        self.preferences.camera_match_new_photos = Some(self.camera_match_enabled());
        if flow.shows(SetupSection::UpdateChecks) {
            if flow.update_checks_allowed {
                // Allowing them is the consent the GitHub check needs.
                self.preferences.github_update_check_allowed = Some(true);
                self.preferences.auto_check_updates = true;
            } else {
                // The answer was "Not now": no lasting denial is saved.
                self.preferences.auto_check_updates = false;
            }
        }
        if !self.persist_performance_settings() {
            self.report_error(
                ErrorKind::Settings,
                tr("Setup is complete, but CalibRaw could not save the first-run preferences.")
                    .to_owned(),
            );
        }
        if flow.shows(SetupSection::Notifications) {
            if let Err(error) = self
                .platform
                .answer_notification_explanation(ask_for_notifications)
            {
                log::warn!("{error}");
            }
        }
    }
}
