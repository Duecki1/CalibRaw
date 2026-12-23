//! The check of a batch export's saved edits before its first photo is
//! exported. A photo whose sidecar cannot be read would be exported without
//! its edits, so the batch asks first whether to go on. Asking about all of
//! them at the start keeps an unattended batch from waiting halfway.

use super::*;
use crate::app::lifecycle::load_sidecar_for_target;
use crate::i18n::{tr, tr_fmt};
use crate::sidecar::SidecarTarget;

/// How many of the photos the dialog names.
const NAMED_PHOTOS: usize = 20;

/// Where a batch export stands with its photos' saved edits. It exports
/// nothing before [`Self::Passed`].
pub(in crate::app) enum BatchEditsCheck {
    /// A worker reads them.
    Running(mpsc::Receiver<Vec<UnreadableEdits>>),
    /// Some cannot be read, and the dialog asks whether to go on.
    Asking(Vec<UnreadableEdits>),
    Passed {
        /// The photos the person chose to export without their edits.
        without_edits: Vec<SidecarTarget>,
    },
}

/// A photo whose saved edits cannot be read.
pub(in crate::app) struct UnreadableEdits {
    photo: SidecarTarget,
    error: String,
}

/// Reads the saved edits of `photos` as their exports will, and reports those
/// it cannot read. It always reports, if only on the photos it reached before
/// `cancellation`.
pub(super) fn spawn_batch_edits_check(
    photos: Vec<SidecarTarget>,
    platform: Arc<dyn Platform>,
    cancellation: Arc<std::sync::atomic::AtomicBool>,
    repaint: egui::Context,
) -> std::io::Result<mpsc::Receiver<Vec<UnreadableEdits>>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("calibraw-batch-edits-check".to_owned())
        .spawn(move || {
            let mut unreadable = Vec::new();
            for photo in photos {
                if cancellation.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                if let Err(error) = load_sidecar_for_target(&photo, &*platform) {
                    log::warn!(
                        "the saved edits of {} cannot be read: {error}",
                        photo_name(&photo)
                    );
                    unreadable.push(UnreadableEdits {
                        photo,
                        error: error.to_string(),
                    });
                }
            }
            let _ = sender.send(unreadable);
            repaint.request_repaint();
        })?;
    Ok(receiver)
}

fn photo_name(photo: &SidecarTarget) -> String {
    match photo {
        SidecarTarget::Desktop { raw_path } => raw_path
            .file_name()
            .unwrap_or(raw_path.as_os_str())
            .to_string_lossy()
            .into_owned(),
        SidecarTarget::Android { display_name, .. } => display_name.clone(),
    }
}

/// Why the export of the photo called `name` failed when its saved edits
/// could not be read and the person was not asked about it.
pub(super) fn unreadable_edits_failure(name: &str, error: &str) -> String {
    tr_fmt(
        "{name}: the saved edits could not be read: {error}",
        &[("name", &name), ("error", &error)],
    )
}

impl CalibRawApp {
    /// The photos the batch export asks about, while its dialog is open.
    pub(in crate::app) fn batch_edits_question(&self) -> Option<&[UnreadableEdits]> {
        match &self.export.batch.as_ref()?.edits_check {
            BatchEditsCheck::Asking(unreadable) => Some(unreadable),
            BatchEditsCheck::Running(_) | BatchEditsCheck::Passed { .. } => None,
        }
    }

    /// Checks the saved edits of `photos`, all those of the batch just
    /// installed, before it exports any.
    pub(super) fn start_batch_edits_check(&mut self, photos: Vec<SidecarTarget>) {
        let Some(task) = self.export.task.as_mut() else {
            return;
        };
        task.phase = tr("Checking saved edits…").to_owned();
        let check = spawn_batch_edits_check(
            photos,
            Arc::clone(&self.platform),
            Arc::clone(&task.cancellation),
            self.egui_ctx.clone(),
        );
        match check {
            Ok(receiver) => {
                if let Some(batch) = self.export.batch.as_mut() {
                    batch.edits_check = BatchEditsCheck::Running(receiver);
                }
            }
            Err(error) => self.fail_batch_export(tr_fmt(
                "could not start batch export worker: {error}",
                &[("error", &error)],
            )),
        }
    }

    /// Ends the batch, which exported nothing, with `error`.
    fn fail_batch_export(&mut self, error: String) {
        if let Some(batch) = self.export.batch.as_mut() {
            batch.failures.push(error);
        }
        self.finish_library_batch_export();
    }

    /// Starts the batch when the saved edits of all its photos can be read,
    /// and asks otherwise. A batch cancelled before it starts ends here.
    pub(in crate::app) fn poll_batch_edits_check(&mut self) {
        let Some(batch) = self.export.batch.as_mut() else {
            return;
        };
        let checked = match &batch.edits_check {
            BatchEditsCheck::Running(receiver) => match receiver.try_recv() {
                Ok(unreadable) => Ok(unreadable),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => Err(()),
            },
            BatchEditsCheck::Asking(_) if batch.cancel_requested => Ok(Vec::new()),
            BatchEditsCheck::Asking(_) | BatchEditsCheck::Passed { .. } => return,
        };
        match checked {
            _ if batch.cancel_requested => self.finish_library_batch_export(),
            Ok(unreadable) if unreadable.is_empty() => self.start_checked_batch(Vec::new()),
            Ok(unreadable) => batch.edits_check = BatchEditsCheck::Asking(unreadable),
            Err(()) => {
                self.fail_batch_export(tr("Batch export worker stopped unexpectedly.").to_owned());
            }
        }
        self.egui_ctx.request_repaint();
    }

    /// Lets the batch export its photos, those in `without_edits` without
    /// their saved edits.
    fn start_checked_batch(&mut self, without_edits: Vec<SidecarTarget>) {
        let (Some(batch), Some(task)) = (self.export.batch.as_mut(), self.export.task.as_mut())
        else {
            return;
        };
        task.phase = tr("Preparing batch export…").to_owned();
        // A media-library batch opens its photos itself once it has passed.
        if let Some(request) = batch.folder_request.take() {
            task.receiver = Some(ExportTaskReceiver::LibraryBatch(
                batch::spawn_desktop_library_batch_export(request, without_edits.clone()),
            ));
        }
        batch.edits_check = BatchEditsCheck::Passed { without_edits };
        self.egui_ctx.request_repaint();
    }

    pub(in crate::app) fn show_batch_edits_dialog(&mut self, ctx: &egui::Context) {
        let Some(unreadable) = self.batch_edits_question() else {
            return;
        };
        let mut action = moduwu_design::DialogAction::None;
        moduwu_design::Dialog::new(
            "batch-export-unreadable-edits",
            tr("Saved edits cannot be read"),
        )
        .size(moduwu_design::DialogSize::Wide)
        .show_with_footer(
            ctx,
            |ui| {
                ui.label(match unreadable {
                    [one] => tr_fmt(
                        "The saved edits of {photo} cannot be read. If you continue, it is exported without them.",
                        &[("photo", &photo_name(&one.photo))],
                    ),
                    _ => tr_fmt(
                        "The saved edits of {count} photos cannot be read. If you continue, they are exported without them.",
                        &[("count", &unreadable.len())],
                    ),
                });
                for UnreadableEdits { photo, error } in unreadable.iter().take(NAMED_PHOTOS) {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(tr_fmt(
                                "{name}: {error}",
                                &[("name", &photo_name(photo)), ("error", error)],
                            ))
                            .monospace(),
                        )
                        .wrap()
                        .selectable(true),
                    );
                }
                let unnamed = unreadable.len().saturating_sub(NAMED_PHOTOS);
                if unnamed > 0 {
                    ui.label(tr_fmt("…and {count} more", &[("count", &unnamed)]));
                }
            },
            |ui| {
                action = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    tr("Continue"),
                    true,
                    false,
                    moduwu_design::DialogKeyboard::CLOSE_ONLY,
                );
            },
        );
        match action {
            moduwu_design::DialogAction::Confirm => {
                let without_edits = unreadable.iter().map(|edits| edits.photo.clone()).collect();
                self.start_checked_batch(without_edits);
            }
            // The next poll ends the batch.
            moduwu_design::DialogAction::Cancel => {
                self.cancel_export_task();
            }
            moduwu_design::DialogAction::None => {}
        }
    }

    /// Exports the media-library photo the batch opened. One whose saved
    /// edits could not be read (`unreadable`) fails, unless the person chose
    /// to export it without them.
    pub(in crate::app) fn on_library_batch_photo_opened(
        &mut self,
        unreadable: Option<&str>,
        frame: &eframe::Frame,
    ) {
        if let (Some(error), Some(batch)) = (unreadable, self.export.batch.as_ref()) {
            // Folder batches ignore loads.
            let Some(LibraryBatchExportJob::MediaLibrary(photo)) = batch.current.as_ref() else {
                return;
            };
            let accepted = match &batch.edits_check {
                BatchEditsCheck::Passed { without_edits } => {
                    without_edits.contains(&photo.sidecar_target())
                }
                BatchEditsCheck::Running(_) | BatchEditsCheck::Asking(_) => false,
            };
            if !accepted {
                let failure = unreadable_edits_failure(photo.display_name(), error);
                self.complete_android_library_batch_export_item(Err(failure));
                return;
            }
        }
        self.on_library_batch_load_finished(true, frame);
    }
}
