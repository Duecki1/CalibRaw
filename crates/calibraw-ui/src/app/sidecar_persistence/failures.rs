//! Reporting sidecar save failures and replacing unreadable sidecars.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::photo_label::photo_name;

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
        let photo = photo_name(target);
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
        let failed = self.persistence.sidecar_recovery.as_ref();
        let previous = failed.is_some_and(|failed| {
            failed.request.generation != self.persistence.document_generation
        });
        let can_retry = previous
            || (self.can_save_edits()
                && (failed.is_some()
                    || (!self.sidecar_save_in_progress()
                        && self.persistence.sidecar_failed_revision
                            == Some(self.edit_commit_revision()))));
        let has_recovery = failed.is_some_and(|failed| failed.unreadable);
        let mut retry = false;
        let mut close = false;
        let mut recover = false;
        let mut quit = false;
        let closing = self.persistence.close_after_save;
        let idle = self.persistence.sidecar_in_flight.is_none()
            && self.persistence.sidecar_pending.is_empty();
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
                    ui.small(tr("This error was added to the log in Settings → About."));
                    if has_recovery {
                        ui.label(tr("This sidecar is damaged or was saved by a newer version of CalibRaw. You can back up its exact contents and create a new sidecar with the edits currently in memory. Its previous review rating will not be carried over."));
                    }
                },
                |ui| {
                    action = moduwu_design::dialog_confirmation_actions(
                        ui,
                        if previous { tr("Discard changes") } else { tr("Close") },
                        tr("Try again"),
                        can_retry,
                        false,
                        moduwu_design::DialogKeyboard {
                            escape_closes: !previous,
                            enter_confirms: false,
                        },
                    );
                    if has_recovery
                        && moduwu_design::secondary_button_enabled(
                            ui,
                            true,
                            tr("Back up sidecar and create new one"),
                        )
                        .clicked()
                    {
                        recover = true;
                    }
                    if closing && moduwu_design::secondary_button_enabled(
                        ui, idle, tr("Quit without saving"),
                    ).clicked() {
                        quit = true;
                    }
                },
            );
        match action {
            moduwu_design::DialogAction::Cancel => close = true,
            moduwu_design::DialogAction::Confirm => retry = true,
            moduwu_design::DialogAction::None => {}
        }
        if quit {
            // No writes are in flight. Detach this target so the last-chance
            // flush in on_exit cannot retry a write the user declined.
            self.persistence.sidecar_target = None;
            self.persistence.sidecar_save_error_dialog = None;
            self.persistence.sidecar_recovery = None;
            self.persistence.close_after_save = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if recover || (retry && previous) {
            self.retry_sidecar_request(recover);
        } else if retry {
            self.persistence.sidecar_save_error_dialog = None;
            self.persistence.sidecar_recovery = None;
            self.save_edits_now();
        } else if close {
            self.persistence.close_after_save = false;
            self.persistence.sidecar_save_error_dialog = None;
            self.persistence.sidecar_recovery = None;
            self.poll_sidecar_save();
        }
    }

    /// Retry a closed photo from its frozen revision. For the current photo
    /// a backup and replacement must include any more recent changes.
    pub(in crate::app) fn retry_sidecar_request(&mut self, replace_unreadable: bool) {
        let Some(failed) = self.persistence.sidecar_recovery.take() else {
            return;
        };
        let mut request = failed.request;
        self.persistence.sidecar_save_error_dialog = None;
        request.explicit = true;
        request.replace_unreadable |= replace_unreadable;
        // The open photo may have been edited since the save failed.
        if request.generation == self.persistence.document_generation {
            self.commit_edit_history_now();
            request.revision = self.edit_commit_revision();
            request.edits = self.capture_sidecar_edit_state();
            request.history = Arc::new(self.persistence.history.for_save(&request.edits));
            request.snapshots = self.persistence.snapshots.to_save();
            request.editing_time_ms = self.raw_editing_time_ms();
            request.review = self.develop.review;
            self.persistence.sidecar_pending.retain(|pending| {
                if pending.generation != request.generation {
                    return true;
                }
                request.review_changed |= pending.review_changed;
                false
            });
        }
        self.persistence.sidecar_pending.push_front(request);
        self.start_next_sidecar_save();
    }
}
