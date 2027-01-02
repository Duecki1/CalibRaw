use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::sidecar::SidecarTarget;

mod developed_thumbnail;
mod failures;
mod library_actions;

const SIDECAR_AUTOSAVE_INTERVAL: Duration = Duration::from_millis(900);
const SIDECAR_AUTOSAVE_ACTIVE_POLL: Duration = Duration::from_millis(100);

/// Where the open photo's current edit stands with its sidecar
/// ([`CalibRawApp::save_status`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SaveStatus {
    /// The photo has no writable sidecar target, or no photo is open.
    Unavailable,
    /// The edit waits for autosave.
    Pending,
    /// Its write is queued or running.
    Saving,
    Saved,
    /// Its write failed; the failure dialog offers retry and recovery.
    Failed,
}

pub(super) fn autosave_deadline(
    existing: Option<SidecarAutosaveDeadline>,
    generation: u64,
    now: Instant,
) -> SidecarAutosaveDeadline {
    existing
        .filter(|deadline| deadline.generation == generation)
        .unwrap_or(SidecarAutosaveDeadline {
            generation,
            due_at: now + SIDECAR_AUTOSAVE_INTERVAL,
        })
}

/// The edit is still changing, so autosave waits: a gesture, an arrow key held
/// on a focused control, or a text or number field being typed in. A control
/// that only has the focus does not hold it, as sliders, and buttons used from
/// the keyboard or a screen reader, keep the focus after the edit.
pub(super) fn sidecar_interaction_active(ctx: &egui::Context) -> bool {
    super::interaction::pointer_engaged(ctx)
        || super::interaction::focused_control_stepped(ctx)
        || ctx.text_edit_focused()
}

fn edited_preview_is_current_for_thumbnail(
    original_requested: bool,
    original_rendered_state: Option<(bool, u64)>,
    preview_revision: u64,
) -> bool {
    !original_requested && original_rendered_state == Some((false, preview_revision))
}

impl CalibRawApp {
    pub(super) fn capture_sidecar_edit_state(&self) -> SidecarEditState {
        let masks = self.committed_mask_state_for_persistence();
        let camera_profile = self
            .develop
            .selected_camera_profile
            .to_saved(self.preferences.camera_profile_folder.as_deref());
        SidecarEditState {
            exposure: self.develop.exposure,
            geometry: self.develop.geometry.sanitized(),
            camera_profile,
            look_lut: self.develop.look_lut.clone(),
            camera_match: self.develop.camera_match.clone(),
            subject_refinement: (!masks.subject_refinement.is_empty())
                .then(|| masks.subject_refinement.clone()),
            masks,
            lens: SidecarLensEditState {
                enabled: self.develop.lens_correction.enabled,
                maker: self.develop.lens_correction.selected_maker.clone(),
                model: self.develop.lens_correction.selected_model.clone(),
                geometry: self.develop.lens_correction.corrections.geometry,
                vignetting: self.develop.lens_correction.corrections.vignetting,
                source: self.develop.lens_correction.source,
            },
            remove: self.committed_remove_state_for_persistence(),
            ai_masks_need_update: self.ai.update_needed,
        }
    }

    /// Saves the edits of the open photo that are not saved or on their way
    /// yet, for what reads its sidecar next ([`Self::start_library_job`]).
    pub(crate) fn save_open_photo(&mut self) {
        self.commit_edit_history_now();
        let revision = self.edit_commit_revision();
        let pending_latest = self
            .persistence
            .sidecar_pending
            .iter_mut()
            .find(|request| {
                request.generation == self.persistence.document_generation
                    && request.revision == revision
            })
            .map(|request| request.explicit = true)
            .is_some();
        let already_queued = self.persistence.sidecar_in_flight.is_some_and(|job| {
            job.generation == self.persistence.document_generation && job.revision == revision
        }) || pending_latest;
        if self.persistence.sidecar_saved_revision != Some(revision) && !already_queued {
            self.queue_current_sidecar_save(true);
        }
        self.start_next_sidecar_save();
    }

    pub(super) fn begin_sidecar_open(&mut self) -> u64 {
        self.save_open_photo();

        self.persistence.document_generation = self.persistence.document_generation.wrapping_add(1);
        self.persistence.sidecar_target = None;
        self.persistence.sidecar_saved_revision = None;
        self.persistence.sidecar_failed_revision = None;
        self.persistence.sidecar_autosave_deadline = None;
        self.persistence.snapshots.close_document();
        self.clear_raw_edit_timer();
        self.persistence.document_generation
    }

    pub(super) fn install_sidecar_target(
        &mut self,
        target: crate::sidecar::SidecarTarget,
        generation: u64,
        needs_rewrite: bool,
    ) {
        if generation != self.persistence.document_generation {
            return;
        }
        self.persistence.sidecar_target = Some(target);
        self.persistence.sidecar_failed_revision = None;
        self.persistence.sidecar_saved_revision =
            (!needs_rewrite).then(|| self.edit_commit_revision());
        if needs_rewrite {
            self.queue_current_sidecar_save(false);
            self.start_next_sidecar_save();
        } else {
            // A folder photo opened with saved edits refreshes its developed thumbnail.
            if self.caps().has_folders()
                && self
                    .persistence
                    .sidecar_target
                    .as_ref()
                    .is_some_and(|target| match target {
                        SidecarTarget::Desktop(photo) => {
                            crate::sidecar::sidecar_path_for_raw(photo).is_file()
                        }
                        SidecarTarget::Android(_) => false,
                    })
            {
                self.queue_developed_thumbnail_refresh(generation, self.edit_commit_revision());
            }
        }
    }

    /// The start a save of the open photo records when it saves `edits`.
    pub(super) fn document_sidecar_start(
        &self,
        edits: &SidecarEditState,
    ) -> Result<crate::sidecar::SidecarStart, crate::sidecar::SidecarError> {
        match self.persistence.document_start {
            DocumentStart::Opening => {
                crate::sidecar::EditFingerprint::of(edits).map(crate::sidecar::SidecarStart::Set)
            }
            DocumentStart::Settled(start) => Ok(start),
        }
    }

    /// Fixes the start of a photo that opened unedited at how opening left it,
    /// the new-photo preset included.
    pub(super) fn settle_document_start(&mut self) {
        if self.persistence.document_start != DocumentStart::Opening {
            return;
        }
        match crate::sidecar::EditFingerprint::of(&self.capture_sidecar_edit_state()) {
            Ok(start) => {
                self.persistence.document_start =
                    DocumentStart::Settled(crate::sidecar::SidecarStart::Set(start));
            }
            Err(error) => {
                // Saves then compare the edits with the defaults instead.
                self.persistence.document_start =
                    DocumentStart::Settled(crate::sidecar::SidecarStart::Keep);
                self.report_error(
                    ErrorKind::PhotoOpenedWithProblems,
                    tr_fmt(
                        "Could not record how this photo looked when opened: {error}",
                        &[("error", &error)],
                    ),
                );
            }
        }
    }

    pub(crate) fn queue_explicit_sidecar_save(&mut self) {
        self.commit_edit_history_now();
        self.queue_current_sidecar_save(true);
        self.start_next_sidecar_save();
    }

    /// [`Self::queue_explicit_sidecar_save`] for a changed review of the open
    /// media-library photo, whose sidecar is saved with it.
    pub(crate) fn queue_review_sidecar_save(&mut self) {
        self.commit_edit_history_now();
        self.queue_sidecar_save(true, true);
        self.start_next_sidecar_save();
    }

    pub(super) fn queue_current_sidecar_save(&mut self, explicit: bool) {
        self.queue_sidecar_save(explicit, false);
    }

    fn queue_sidecar_save(&mut self, explicit: bool, review_changed: bool) {
        let Some(target) = self.persistence.sidecar_target.clone() else {
            return;
        };
        let generation = self.persistence.document_generation;
        let revision = self.edit_commit_revision();

        if !explicit
            && (self.persistence.sidecar_saved_revision == Some(revision)
                || self.persistence.sidecar_failed_revision == Some(revision)
                || self
                    .persistence
                    .sidecar_in_flight
                    .is_some_and(|job| job.generation == generation && job.revision == revision)
                || self.persistence.sidecar_pending.iter().any(|request| {
                    request.generation == generation && request.revision == revision
                }))
        {
            return;
        }

        let edits = self.capture_sidecar_edit_state();
        let start = match self.document_sidecar_start(&edits) {
            Ok(start) => start,
            Err(error) => {
                self.report_sidecar_save_failure(Some(revision), error.to_string());
                return;
            }
        };
        let mut request = SidecarSaveRequest {
            target,
            generation,
            revision,
            explicit,
            history: Arc::new(self.persistence.history.for_save(&edits)),
            edits,
            editing_time_ms: self.raw_editing_time_ms(),
            review: self.develop.review,
            review_changed,
            start,
            known: self.persistence.known_edits.clone(),
            snapshots: self.persistence.snapshots.to_save(),
            replace_unreadable: false,
        };
        if let Some(index) = self
            .persistence
            .sidecar_pending
            .iter()
            .position(|pending| pending.generation == generation)
        {
            request.explicit |= self.persistence.sidecar_pending[index].explicit;
            request.review_changed |= self.persistence.sidecar_pending[index].review_changed;
            request.replace_unreadable |=
                self.persistence.sidecar_pending[index].replace_unreadable;
            self.persistence.sidecar_pending[index] = request;
        } else {
            self.persistence.sidecar_pending.push_back(request);
        }
    }

    pub(super) fn schedule_sidecar_autosave(
        &mut self,
        ctx: &egui::Context,
        interaction_active: bool,
    ) {
        if self.develop.loaded_raw.is_none() || self.persistence.sidecar_target.is_none() {
            self.persistence.sidecar_autosave_deadline = None;
            return;
        }

        let generation = self.persistence.document_generation;
        let revision = self.edit_commit_revision();
        let revision_is_covered =
            self.persistence.sidecar_saved_revision == Some(revision)
                || self.persistence.sidecar_failed_revision == Some(revision)
                || self
                    .persistence
                    .sidecar_in_flight
                    .is_some_and(|job| job.generation == generation && job.revision == revision)
                || self.persistence.sidecar_pending.iter().any(|request| {
                    request.generation == generation && request.revision == revision
                });
        if revision_is_covered {
            self.persistence.sidecar_autosave_deadline = None;
            self.start_next_sidecar_save();
            return;
        }

        let stale_pending = self
            .persistence
            .sidecar_pending
            .iter()
            .any(|request| request.generation == generation && request.revision != revision);
        if stale_pending && !interaction_active {
            self.persistence.sidecar_autosave_deadline = None;
            self.queue_current_sidecar_save(false);
            self.start_next_sidecar_save();
            return;
        }

        let now = Instant::now();
        let deadline =
            autosave_deadline(self.persistence.sidecar_autosave_deadline, generation, now);
        self.persistence.sidecar_autosave_deadline = Some(deadline);
        if now < deadline.due_at {
            ctx.request_repaint_after(deadline.due_at.duration_since(now));
            return;
        }
        if interaction_active {
            ctx.request_repaint_after(SIDECAR_AUTOSAVE_ACTIVE_POLL);
            return;
        }

        self.persistence.sidecar_autosave_deadline = None;
        self.queue_current_sidecar_save(false);
        self.start_next_sidecar_save();
    }

    /// The save state of the open photo's current edit revision. A write of
    /// an older revision or of another photo never makes it saved or saving.
    pub(crate) fn save_status(&self) -> SaveStatus {
        if !self.can_save_edits() {
            return SaveStatus::Unavailable;
        }
        let generation = self.persistence.document_generation;
        let revision = self.edit_commit_revision();
        let writing =
            self.persistence
                .sidecar_in_flight
                .is_some_and(|job| job.generation == generation && job.revision == revision)
                || self.persistence.sidecar_pending.iter().any(|request| {
                    request.generation == generation && request.revision == revision
                });
        if writing {
            SaveStatus::Saving
        } else if self.persistence.sidecar_failed_revision == Some(revision) {
            SaveStatus::Failed
        } else if self.persistence.sidecar_saved_revision == Some(revision) {
            SaveStatus::Saved
        } else {
            SaveStatus::Pending
        }
    }

    pub(crate) fn can_save_edits(&self) -> bool {
        self.develop.loaded_raw.is_some() && self.persistence.sidecar_target.is_some()
    }

    pub(crate) fn sidecar_save_in_progress(&self) -> bool {
        self.persistence
            .sidecar_in_flight
            .is_some_and(|job| job.generation == self.persistence.document_generation)
            || self
                .persistence
                .sidecar_pending
                .iter()
                .any(|request| request.generation == self.persistence.document_generation)
    }

    pub(crate) fn save_edits_now(&mut self) {
        if !self.can_save_edits() {
            return;
        }
        self.commit_edit_history_now();
        self.persistence.sidecar_failed_revision = None;
        self.queue_current_sidecar_save(true);
        self.start_next_sidecar_save();
        self.ui.notice = Some(tr("Saving edits…").to_owned());
    }

    pub(crate) fn handle_sidecar_shortcut(&mut self, ctx: &egui::Context) {
        if !self.app_shortcuts_allowed(ctx) {
            return;
        }
        let action = AppAction::SaveEdits;
        let shortcuts = &self.preferences.shortcuts;
        let focus = crate::ui::keyboard_focus::key_focus(ctx);
        if self.action_enabled(action)
            && ctx.input_mut(|input| {
                shortcuts.consume(input, crate::app::ShortcutAction::SaveEdits, focus)
            })
        {
            self.dispatch_action(action);
        }
    }

    pub(super) fn start_next_sidecar_save(&mut self) {
        // A second failure must not replace the only remaining copy of a
        // previous photo's edits while its retry dialog is open.
        if self.persistence.sidecar_in_flight.is_some()
            || self.persistence.sidecar_recovery.is_some()
        {
            return;
        }
        if self
            .persistence
            .sidecar_pending
            .front()
            .is_some_and(|request| {
                !request.explicit
                    && request.generation == self.persistence.document_generation
                    && sidecar_interaction_active(&self.egui_ctx)
            })
        {
            self.egui_ctx
                .request_repaint_after(SIDECAR_AUTOSAVE_ACTIVE_POLL);
            return;
        }
        let Some(mut request) = self.persistence.sidecar_pending.pop_front() else {
            return;
        };
        // Also when it was queued before the save that failed to reach XMP
        // finished.
        request.review_changed |= self.persistence.review_xmp_unsaved == Some(request.generation);
        let writing_target = request.target.clone();
        let job = SidecarSaveJob {
            generation: request.generation,
            revision: request.revision,
            explicit: request.explicit,
            review_changed: request.review_changed,
            replace_unreadable: request.replace_unreadable,
            snapshots: request.snapshots.id(),
        };
        let repaint = self.egui_ctx.clone();
        let (sender, receiver) = mpsc::channel();
        let platform = Arc::clone(&self.platform);

        let spawn = std::thread::Builder::new()
            .name("calibraw-sidecar-save".to_owned())
            .spawn(move || {
                let recovery = request.clone();
                let target = request.target.clone();
                let result = save_sidecar_request(request, &*platform);
                let recovery = result.is_err().then(|| FailedSidecarSave {
                    request: recovery,
                    unreadable: sidecar_unreadable(&target, &*platform),
                });
                let _ = sender.send(SidecarSaveEvent {
                    job,
                    target,
                    result,
                    recovery,
                });
                repaint.request_repaint();
            });

        match spawn {
            Ok(_) => {
                self.persistence.sidecar_in_flight = Some(job);
                self.persistence.writing_target = Some(writing_target);
                self.persistence.sidecar_receiver = Some(receiver);
            }
            Err(error) => {
                self.note_sidecar_save_failed(job);
                if job.generation == self.persistence.document_generation {
                    self.report_sidecar_save_failure(
                        Some(job.revision),
                        tr_fmt(
                            "could not start the edit-save worker: {error}",
                            &[("error", &error)],
                        ),
                    );
                } else {
                    self.report_sidecar_save_failure(
                        None,
                        tr_fmt(
                            "could not start the edit-save worker for a previously opened RAW: {error}",
                            &[("error", &error)],
                        ),
                    );
                }
            }
        }
    }

    pub(super) fn poll_sidecar_save(&mut self) {
        let received = self
            .persistence
            .sidecar_receiver
            .as_ref()
            .map(|receiver| receiver.try_recv());
        let event = match received {
            Some(Ok(event)) => Some(event),
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                let job = self.persistence.sidecar_in_flight.take();
                self.persistence.sidecar_receiver = None;
                if let Some(job) = job {
                    self.note_sidecar_save_failed(job);
                }
                if let Some(job) =
                    job.filter(|job| job.generation == self.persistence.document_generation)
                {
                    self.report_sidecar_save_failure(
                        Some(job.revision),
                        tr("the edit-save worker stopped unexpectedly"),
                    );
                } else if job.is_some() {
                    self.report_sidecar_save_failure(
                        None,
                        tr("the edit-save worker for a previously opened RAW stopped unexpectedly"),
                    );
                }
                None
            }
            Some(Err(mpsc::TryRecvError::Empty)) | None => None,
        };

        if let Some(event) = event {
            self.finish_sidecar_save(event);
        }

        self.start_next_sidecar_save();
        if self
            .persistence
            .waiting_open
            .as_ref()
            .is_some_and(|(target, _)| !self.saving_target(target))
        {
            self.persistence.waiting_open = None;
        }
    }

    fn saving_target(&self, target: &SidecarTarget) -> bool {
        (self.persistence.sidecar_in_flight.is_some()
            && self.persistence.writing_target.as_ref() == Some(target))
            || self
                .persistence
                .sidecar_recovery
                .as_ref()
                .is_some_and(|failed| &failed.request.target == target)
            || self
                .persistence
                .sidecar_pending
                .iter()
                .any(|request| request.target == *target)
    }

    /// On a quick A -> B -> A, only A's decode worker waits. Dropping
    /// the sender releases it after the last write or a replacement open.
    pub(super) fn wait_for_photo_save(
        &mut self,
        target: &SidecarTarget,
    ) -> Option<mpsc::Receiver<()>> {
        self.persistence.waiting_open = None;
        if !self.saving_target(target) {
            return None;
        }
        let (sender, receiver) = mpsc::channel();
        self.persistence.waiting_open = Some((target.clone(), sender));
        Some(receiver)
    }

    /// A normal desktop close can wait over multiple frames, unlike the
    /// bounded last-chance flush in on_exit. A failure leaves the window open.
    pub(super) fn finish_saves_before_close(&mut self, ctx: &egui::Context) {
        let requested = ctx.input(|input| input.viewport().close_requested());
        if !requested && !self.persistence.close_after_save {
            return;
        }
        if self.persistence.sidecar_save_error_dialog.is_none() {
            self.save_open_photo();
        }
        let pending = self.persistence.sidecar_in_flight.is_some()
            || !self.persistence.sidecar_pending.is_empty();
        let failed = self.persistence.sidecar_save_error_dialog.is_some();
        if requested && (pending || failed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if failed {
            if !self.persistence.close_after_save {
                self.persistence.close_after_save = true;
                ctx.request_repaint();
            }
        } else if pending {
            self.persistence.close_after_save = true;
            ctx.request_repaint_after(SIDECAR_AUTOSAVE_ACTIVE_POLL);
        } else if std::mem::take(&mut self.persistence.close_after_save) && !requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Keeps a changed review the failed `job` carried due for XMP, while its
    /// photo is open: a closed photo is saved no more.
    fn note_sidecar_save_failed(&mut self, job: SidecarSaveJob) {
        if job.review_changed && job.generation == self.persistence.document_generation {
            self.persistence.review_xmp_unsaved = Some(job.generation);
        }
    }

    pub(super) fn finish_sidecar_save(&mut self, event: SidecarSaveEvent) {
        self.persistence.sidecar_receiver = None;
        self.persistence.sidecar_in_flight = None;
        match &event.result {
            // It wrote XMP before the sidecar, so XMP holds the review too.
            Ok(_)
                if event.job.review_changed
                    && self.persistence.review_xmp_unsaved == Some(event.job.generation) =>
            {
                self.persistence.review_xmp_unsaved = None;
            }
            Ok(_) => {}
            Err(_) => {
                self.note_sidecar_save_failed(event.job);
                // A newer queued revision already includes this one's edits.
                if self.persistence.sidecar_pending.iter().any(|pending| {
                    pending.generation == event.job.generation && pending.target == event.target
                }) {
                    return;
                }
            }
        }
        // Also for a photo opened before: the library shows every saved edit.
        if let Ok(saved) = &event.result {
            self.library
                .show_saved_edit_state(&(&event.target).into(), saved.edited);
            match &saved.kept {
                Some(backup) if event.job.replace_unreadable => {
                    self.announce(tr_fmt(
                        "Sidecar backed up to {backup}. Edits saved in a new sidecar.",
                        &[("backup", backup)],
                    ));
                }
                Some(kept) => self.report_kept_edits(&event.target, kept),
                None => {}
            }
            self.finish_snapshot_save(event.job.snapshots, saved);
            if saved.history_trimmed {
                self.announce(tr("Some history steps could not be saved.").to_owned());
            }
        }
        if event.job.generation == self.persistence.document_generation {
            match event.result {
                Ok(saved) => {
                    let recovered_from_failure =
                        self.persistence.sidecar_failed_revision.take().is_some();
                    self.persistence.sidecar_saved_revision = Some(event.job.revision);
                    self.queue_developed_thumbnail_refresh(
                        event.job.generation,
                        event.job.revision,
                    );
                    // A replaced sidecar's notice names its backup instead.
                    let backed_up = event.job.replace_unreadable && saved.kept.is_some();
                    if !backed_up
                        && !saved.history_trimmed
                        && (event.job.explicit || recovered_from_failure)
                    {
                        self.ui.notice = Some(tr_fmt(
                            "Edits saved to {location}.",
                            &[("location", &saved.location)],
                        ));
                    }
                }
                Err(error) => {
                    self.report_sidecar_save_failure(
                        Some(event.job.revision),
                        save_failure_detail(event.job, &error),
                    );
                    self.persistence.sidecar_recovery = event.recovery;
                }
            }
        } else if let Err(error) = event.result {
            self.report_sidecar_save_failure(
                None,
                tr_fmt(
                    "saving a previously opened RAW failed: {error}",
                    &[("error", &save_failure_detail(event.job, &error))],
                ),
            );
            self.persistence.sidecar_recovery = event.recovery;
        }
    }

    pub(super) fn flush_sidecar_on_exit(&mut self) {
        self.commit_edit_history_now();
        let revision = self.edit_commit_revision();
        for request in &mut self.persistence.sidecar_pending {
            if request.generation == self.persistence.document_generation
                && request.revision == revision
            {
                request.explicit = true;
            }
        }
        if self.persistence.sidecar_saved_revision != Some(revision)
            && !self.persistence.sidecar_in_flight.is_some_and(|job| {
                job.generation == self.persistence.document_generation && job.revision == revision
            })
            && !self.persistence.sidecar_pending.iter().any(|request| {
                request.generation == self.persistence.document_generation
                    && request.revision == revision
            })
        {
            self.queue_current_sidecar_save(true);
        }

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if self.persistence.sidecar_recovery.is_some() {
                break;
            }
            self.start_next_sidecar_save();
            if self.persistence.sidecar_in_flight.is_none()
                && self.persistence.sidecar_pending.is_empty()
            {
                break;
            }
            let Some(receiver) = self.persistence.sidecar_receiver.as_ref() else {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
                continue;
            };
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            match receiver.recv_timeout(remaining) {
                Ok(event) => self.finish_sidecar_save(event),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let job = self.persistence.sidecar_in_flight.take();
                    self.persistence.sidecar_receiver = None;
                    let revision = job
                        .filter(|job| job.generation == self.persistence.document_generation)
                        .map(|job| job.revision);
                    self.report_sidecar_save_failure(
                        revision,
                        tr("the edit-save worker stopped unexpectedly while finishing the save"),
                    );
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
            }
        }
        if self.persistence.sidecar_recovery.is_none()
            && (self.persistence.sidecar_in_flight.is_some()
                || !self.persistence.sidecar_pending.is_empty())
        {
            let revision = self
                .persistence
                .sidecar_in_flight
                .filter(|job| job.generation == self.persistence.document_generation)
                .map(|job| job.revision);
            self.report_sidecar_save_failure(
                revision,
                tr("timed out while finishing the edit save during shutdown"),
            );
        }
    }
}

/// What the failure dialog says about the failed `job`.
fn save_failure_detail(job: SidecarSaveJob, error: &crate::sidecar::SidecarError) -> String {
    if job.replace_unreadable {
        tr_fmt(
            "Could not back up and replace sidecar: {error}",
            &[("error", error)],
        )
    } else {
        error.to_string()
    }
}

/// Whether the sidecar of `target` is there but cannot be read: damaged, or
/// saved by a newer version. A read that fails says nothing about the sidecar.
fn sidecar_unreadable(target: &crate::sidecar::SidecarTarget, platform: &dyn Platform) -> bool {
    use crate::sidecar::SidecarError;
    let error = match target {
        SidecarTarget::Desktop(photo) => crate::sidecar::load_replaced_sidecar(photo).err(),
        SidecarTarget::Android(photo) => platform.load_replaced_sidecar(photo).err(),
    };
    matches!(
        error,
        Some(SidecarError::Invalid(_) | SidecarError::Unsupported(_))
    )
}

pub(super) fn save_sidecar_request(
    request: SidecarSaveRequest,
    platform: &dyn Platform,
) -> Result<crate::sidecar::SavedSidecar, crate::sidecar::SidecarError> {
    // The unreadable sidecar's start is lost with it.
    let start = if request.replace_unreadable {
        crate::sidecar::SidecarStart::Set(request.start.fingerprint(None)?)
    } else {
        request.start
    };
    let open = request.snapshots.open_photo(request.known, request.history);
    match request.target {
        SidecarTarget::Desktop(photo) if request.replace_unreadable => {
            crate::sidecar::backup_and_replace_desktop_sidecar(
                &photo,
                request.edits,
                request.editing_time_ms,
                start,
                &open,
            )
        }
        SidecarTarget::Desktop(photo) => crate::sidecar::save_desktop_with_editing_time(
            &photo,
            request.edits,
            request.editing_time_ms,
            start,
            Some(&open),
        ),
        SidecarTarget::Android(photo) => {
            // XMP first, as on desktop: CalibRaw's sidecar keeps the old
            // review if it fails.
            if request.review_changed {
                platform.save_xmp_review(&photo, request.review)?;
            }
            platform.save_sidecar_with_review_and_editing_time(
                &photo,
                request.edits,
                request.review,
                request.editing_time_ms,
                start,
                Some(&open),
            )
        }
    }
}
