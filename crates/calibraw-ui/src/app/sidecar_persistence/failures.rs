//! Reporting sidecar save failures and replacing unreadable sidecars.

use super::*;
use crate::i18n::{tr, tr_fmt};

impl CalibRawApp {
    pub(crate) fn report_mask_persistence_limit(
        &mut self,
        action: &str,
        error: &crate::sidecar::SidecarError,
    ) {
        let message = tr_fmt(
            "{action} was not applied because the resulting edit could not be saved: {error}",
            &[("action", &action), ("error", &error)],
        );
        calibraw_core::diagnostics::record(&message);
        self.report_error(ErrorKind::EditNotApplied, message);
    }

    pub(in crate::app) fn report_sidecar_save_failure(
        &mut self,
        revision: Option<u64>,
        detail: impl AsRef<str>,
    ) {
        if let Some(revision) = revision {
            self.persistence.sidecar_failed_revision = Some(revision);
        }

        let message = tr_fmt(
            "Could not save edits: {detail}",
            &[("detail", &detail.as_ref())],
        );
        self.ui.notice = Some(message.clone());
        self.persistence.sidecar_save_error_dialog = Some(message.clone());
        self.persistence.sidecar_recovery = None;
        calibraw_core::diagnostics::record(format!("Edit save failed: {}", detail.as_ref()));
        log::error!("{message}");
        self.egui_ctx.request_repaint();
    }

    /// Tells that a save of `target` found edits saved over the ones it was
    /// opened with, and kept them at `location`.
    pub(in crate::app) fn report_kept_edits(
        &mut self,
        target: &crate::sidecar::SidecarTarget,
        location: &str,
    ) {
        let photo = match target {
            crate::sidecar::SidecarTarget::Desktop { raw_path } => raw_path
                .file_name()
                .unwrap_or(raw_path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            crate::sidecar::SidecarTarget::Android { display_name, .. } => display_name.clone(),
        };
        calibraw_core::diagnostics::record(
            "A sidecar changed while its photo was open; its edits were kept in a copy",
        );
        self.report_error(
            ErrorKind::OtherEditsKept,
            tr_fmt(
                "The saved edits of {photo} changed while it was open, for example on a synced device. Your edits are saved, and the other version was kept as {location}. To use that version, choose “{import_edit}” and pick this file.",
                &[
                    ("photo", &photo),
                    ("location", &location),
                    ("import_edit", &tr("Import edit…")),
                ],
            ),
        );
    }

    pub(in crate::app) fn show_sidecar_save_error_dialog(&mut self, ctx: &egui::Context) {
        let Some(message) = self.persistence.sidecar_save_error_dialog.clone() else {
            return;
        };
        let can_retry = self.can_save_edits()
            && !self.sidecar_save_in_progress()
            && self.persistence.sidecar_failed_revision == Some(self.edit_commit_revision());
        let has_recovery = self.persistence.sidecar_recovery.is_some();
        let can_recover = has_recovery && !self.sidecar_save_in_progress();
        let mut retry = false;
        let mut close = false;
        let mut recover = false;
        let mut action = moduwu_design::DialogAction::None;
        moduwu_design::Dialog::new("sidecar-save-error", tr("Could not save edits"))
            .size(moduwu_design::DialogSize::Wide)
            .show_with_footer(
                ctx,
                |ui| {
                    ui.label(tr("CalibRaw was unable to write the edit sidecar."));
                    ui.add(
                        egui::Label::new(egui::RichText::new(&message).monospace())
                            .wrap()
                            .selectable(true),
                    );
                    ui.small(tr("This error was added to the log in Settings → Diagnostics."));
                    if has_recovery {
                        ui.label(tr("This sidecar is damaged or was saved by a newer version of CalibRaw. You can back up its exact contents and create a new sidecar with the edits currently in memory. Its previous review rating will not be carried over."));
                    }
                },
                |ui| {
                    action = moduwu_design::dialog_confirmation_actions(
                        ui,
                        tr("Close"),
                        tr("Try again"),
                        can_retry,
                        false,
                        moduwu_design::DialogKeyboard::CLOSE_ONLY,
                    );
                    if has_recovery
                        && moduwu_design::secondary_button_enabled(
                            ui,
                            can_recover,
                            tr("Back up sidecar and create new one"),
                        )
                        .clicked()
                    {
                        recover = true;
                    }
                },
            );
        match action {
            moduwu_design::DialogAction::Cancel => close = true,
            moduwu_design::DialogAction::Confirm => retry = true,
            moduwu_design::DialogAction::None => {}
        }
        if retry {
            self.persistence.sidecar_save_error_dialog = None;
            self.persistence.sidecar_recovery = None;
            self.save_edits_now();
        } else if recover {
            self.replace_unreadable_sidecar();
        } else if close {
            self.persistence.sidecar_save_error_dialog = None;
            self.persistence.sidecar_recovery = None;
        }
    }

    /// Saves the edits an unreadable sidecar kept from being saved in a new
    /// one, once the save worker has backed the unreadable one up.
    fn replace_unreadable_sidecar(&mut self) {
        let Some(mut request) = self.persistence.sidecar_recovery.take() else {
            return;
        };
        self.persistence.sidecar_save_error_dialog = None;
        request.explicit = true;
        request.replace_unreadable = true;
        // The open photo may have been edited since the save failed.
        if request.generation == self.persistence.document_generation {
            self.commit_edit_history_now();
            request.revision = self.edit_commit_revision();
            request.edits = self.capture_sidecar_edit_state();
            request.editing_time_ms = self.raw_editing_time_ms();
            request.review = self.develop.review;
        }
        self.persistence.sidecar_pending.push_back(request);
        self.start_next_sidecar_save();
    }
}
