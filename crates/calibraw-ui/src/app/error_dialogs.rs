//! Error popups. A failure the user must know about is shown in a dialog as
//! well as the status line, so it is never visible only in the logs.

use super::*;
use crate::i18n::{tr, tr_fmt};

/// Errors waiting beyond this many are dropped; the status line still shows the latest.
const MAX_QUEUED_ERROR_DIALOGS: usize = 8;
/// How long a dismissed error stays quiet when it recurs, so an automatic
/// retry that fails the same way does not reopen the dialog at once.
const REPEAT_QUIET_PERIOD: Duration = Duration::from_secs(10);

/// What failed; it titles the error dialog. Add a kind rather than reusing
/// one whose title would mislead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ErrorKind {
    Export,
    /// An export was saved, but not where it was meant to go.
    ExportElsewhere,
    ExportUnavailable,
    BatchExport,
    Share,
    EditReplay,
    EditIn,
    Preview,
    Sampling,
    LensCorrection,
    CameraMatch,
    OpenPhoto,
    Import,
    PhotoOpenedWithProblems,
    CameraProfile,
    Presets,
    Snapshots,
    Luts,
    Watermark,
    /// A Text font or Image picture could not be imported.
    EffectGraphic,
    AiDenoise,
    AiDenoiseNotSaved,
    AiMask,
    AiMaskRefresh,
    NoPeopleFound,
    PeopleNotSaved,
    AiUpdate,
    AiRuntime,
    AiFilesNotMoved,
    HdrMerge,
    FocusStack,
    Panorama,
    LongExposure,
    StarTrails,
    BurstDenoise,
    GpuMemory,
    GpuAi,
    PreviousSession,
    Retouch,
    Straighten,
    Perspective,
    Settings,
    EditNotApplied,
    /// The photo's sidecar held edits saved by someone else, which were kept
    /// in a copy.
    OtherEditsKept,
    /// An edit file could not be saved.
    EditExport,
    /// An edit file could not be read or applied.
    EditImport,
    LibraryAdjustments,
    EditedThumbnails,
    PhotoReview,
    RevealFile,
    LinkedFolder,
}

impl ErrorKind {
    pub(in crate::app) fn title(self) -> &'static str {
        match self {
            Self::Export => tr("Export failed"),
            Self::ExportElsewhere => tr("Saved to another folder"),
            Self::ExportUnavailable => tr("Export unavailable"),
            Self::BatchExport => tr("Batch export failed"),
            Self::Share => tr("Sharing failed"),
            Self::EditReplay => tr("Edit replay failed"),
            Self::EditIn => tr("Edit In failed"),
            Self::Preview => tr("Preview failed"),
            Self::Sampling => tr("Sampling failed"),
            Self::LensCorrection => tr("Lens correction failed"),
            Self::CameraMatch => tr("Camera match failed"),
            Self::OpenPhoto => tr("Could not open photo"),
            Self::LinkedFolder => tr("Linked folder problem"),
            Self::Import => tr("Import failed"),
            Self::PhotoOpenedWithProblems => tr("Photo opened with problems"),
            Self::CameraProfile => tr("Camera profile failed"),
            Self::Presets => tr("Presets failed"),
            Self::Snapshots => tr("Snapshots failed"),
            Self::Luts => tr("LUTs failed"),
            Self::Watermark => tr("Watermark failed"),
            Self::EffectGraphic => tr("Import failed"),
            Self::AiDenoise => tr("AI denoise failed"),
            Self::AiDenoiseNotSaved => tr("AI denoise not saved"),
            Self::AiMask => tr("AI mask failed"),
            Self::AiMaskRefresh => tr("AI refresh failed"),
            Self::NoPeopleFound => tr("No people found"),
            Self::PeopleNotSaved => tr("People not saved"),
            Self::AiUpdate => tr("AI update failed"),
            Self::AiRuntime => tr("AI runtime unavailable"),
            Self::AiFilesNotMoved => tr("AI files not moved"),
            Self::HdrMerge => tr("HDR merge failed"),
            Self::FocusStack => tr("Focus stacking failed"),
            Self::Panorama => tr("Panorama merge failed"),
            Self::LongExposure => tr("Long exposure failed"),
            Self::StarTrails => tr("Star trails failed"),
            Self::BurstDenoise => tr("Burst denoise failed"),
            Self::GpuMemory => tr("GPU memory exhausted"),
            Self::GpuAi => tr("GPU AI turned off"),
            Self::PreviousSession => tr("CalibRaw closed unexpectedly"),
            Self::Retouch => tr("Retouch failed"),
            Self::Straighten => tr("Straightening failed"),
            Self::Perspective => tr("Perspective correction failed"),
            Self::Settings => tr("Settings error"),
            Self::EditNotApplied => tr("Edit not applied"),
            Self::OtherEditsKept => tr("Another version was kept"),
            Self::EditExport => tr("Edit not exported"),
            Self::EditImport => tr("Edit not imported"),
            Self::LibraryAdjustments => tr("Library adjustment failed"),
            Self::EditedThumbnails => tr("Edited thumbnails failed"),
            Self::PhotoReview => tr("Rating not saved"),
            Self::RevealFile => tr("File manager did not open"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ErrorDialog {
    kind: ErrorKind,
    message: String,
}

/// Error dialogs shown one at a time, oldest first.
#[derive(Debug, Default)]
pub(crate) struct ErrorDialogQueue {
    dialogs: VecDeque<ErrorDialog>,
    last_dismissed: Option<(ErrorDialog, Instant)>,
    /// The last error reported, whether or not it got a dialog of its own,
    /// and how many were.
    latest: Option<ErrorDialog>,
    reported: u64,
}

impl ErrorDialogQueue {
    /// Queues an error unless the same one is already waiting or was just
    /// dismissed, so a failure that repeats shows once.
    fn push(&mut self, kind: ErrorKind, message: String, now: Instant) {
        let dialog = ErrorDialog { kind, message };
        self.latest = Some(dialog.clone());
        self.reported += 1;
        let recently_dismissed = self.last_dismissed.as_ref().is_some_and(|(last, at)| {
            *last == dialog && now.saturating_duration_since(*at) < REPEAT_QUIET_PERIOD
        });
        if recently_dismissed
            || self.dialogs.contains(&dialog)
            || self.dialogs.len() >= MAX_QUEUED_ERROR_DIALOGS
        {
            return;
        }
        self.dialogs.push_back(dialog);
    }

    pub(crate) fn is_open(&self) -> bool {
        !self.dialogs.is_empty()
    }

    /// Whether an error on screen or waiting contains `text`.
    pub(crate) fn says(&self, text: &str) -> bool {
        self.dialogs
            .iter()
            .any(|dialog| dialog.message.contains(text))
    }

    /// How many errors were reported so far, for [`Self::latest_since`].
    pub(crate) fn reported(&self) -> u64 {
        self.reported
    }

    /// The title and message of the last error, if any was reported since
    /// there were `reported`.
    pub(crate) fn latest_since(&self, reported: u64) -> Option<(&'static str, &str)> {
        self.latest
            .as_ref()
            .filter(|_| self.reported > reported)
            .map(|dialog| (dialog.kind.title(), dialog.message.as_str()))
    }

    /// Closes the visible dialog and shows the next one, if any.
    pub(crate) fn dismiss_current(&mut self) {
        self.dismiss_current_at(Instant::now());
    }

    /// Closes every error of `kind`, for when the work that failed starts again.
    pub(crate) fn dismiss_kind(&mut self, kind: ErrorKind) {
        self.dialogs.retain(|dialog| dialog.kind != kind);
    }

    fn dismiss_current_at(&mut self, now: Instant) {
        if let Some(dialog) = self.dialogs.pop_front() {
            self.last_dismissed = Some((dialog, now));
        }
    }
}

impl CalibRawApp {
    /// Reports a failure: shows `message` in an error dialog titled by `kind`,
    /// keeps it in the status line, and logs it.
    pub(crate) fn report_error(&mut self, kind: ErrorKind, message: impl Into<String>) {
        let message = message.into();
        log::error!("{}: {message}", kind.title());
        self.ui.notice = Some(message.clone());
        self.ui.error_dialogs.push(kind, message, Instant::now());
        self.egui_ctx.request_repaint();
    }

    /// Shows `message` over every tab for a few seconds and keeps it as the
    /// notice: what an action did where nothing else shows it, or why it did
    /// nothing.
    pub(crate) fn announce(&mut self, message: String) {
        self.ui.notice = Some(message.clone());
        self.ui.announcements.push(message);
        self.egui_ctx.request_repaint();
    }

    /// Takes back the message announced last, for a dialog that says the same.
    pub(in crate::app) fn withdraw_announcement(&mut self) {
        if let Some(notice) = &self.ui.notice {
            self.ui.announcements.remove(notice);
        }
    }

    pub(in crate::app) fn show_announcements(&mut self, ctx: &egui::Context) {
        for message in self.library.take_reported() {
            self.ui.announcements.push(message);
        }
        if !self.task_may_show_toast() {
            let area = self.unobscured_area(ctx);
            self.ui.announcements.show(ctx, area);
        }
    }

    pub(in crate::app) fn show_error_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.ui.error_dialogs.dialogs.front().cloned() else {
            return;
        };
        let remaining = self.ui.error_dialogs.dialogs.len() - 1;
        // Edited-thumbnail failures recur on every scan of a folder whose
        // photos cannot render, so they alone can be turned off here; Settings
        // turns them on again.
        let can_turn_off = dialog.kind == ErrorKind::EditedThumbnails;
        let mut close = false;
        let mut never_again = false;
        moduwu_design::Dialog::new("error-dialog", dialog.kind.title()).show_with_footer(
            ctx,
            |ui| {
                ui.label(&dialog.message);
                if remaining > 0 {
                    ui.add_space(moduwu_design::SPACE_XS);
                    ui.label(
                        egui::RichText::new(if remaining == 1 {
                            tr("1 more error follows.").to_owned()
                        } else {
                            tr_fmt("{count} more errors follow.", &[("count", &remaining)])
                        })
                        .small()
                        .color(ui.visuals().weak_text_color()),
                    );
                }
            },
            |ui| {
                close |= moduwu_design::secondary_button(ui, tr("Close")).clicked();
                if can_turn_off {
                    never_again |=
                        moduwu_design::secondary_button(ui, tr("Never show again")).clicked();
                }
                if !(close || never_again)
                    && moduwu_design::dialog_keyboard_action(
                        ui,
                        moduwu_design::DialogKeyboard::CLOSE_ONLY,
                        false,
                    ) == moduwu_design::DialogAction::Cancel
                {
                    close = true;
                }
            },
        );
        if never_again {
            self.set_edited_thumbnail_failure_dialog(false);
            self.ui.error_dialogs.dismiss_kind(dialog.kind);
        } else if close {
            self.ui.error_dialogs.dismiss_current();
        }
    }
}
