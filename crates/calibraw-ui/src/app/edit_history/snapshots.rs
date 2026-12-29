//! The open photo's snapshots: states of its edit the user saved by name.
//!
//! The sidecar holds them (`calibraw_core::sidecar::Snapshots`). A change made
//! here is listed at once and saved with the photo's next save, which applies
//! it to the snapshots it finds in the sidecar. Every change has a number, so
//! a save that succeeds settles those it carried and no later one.
//!
//! A snapshot is read on a worker, once its preview or its restore needs it,
//! into a state of the edit history ([`EditSnapshot`]). Restoring it is then a
//! step like any other. Only its camera profile is not part of the history:
//! another one opens the photo again, which clears the history.

use super::{
    EditHistory, EditLooks, EditSnapshot, EditStep, EditStepId, LensEditState, MaskSelection,
};
use crate::app::ai::MaskSourceUse;
use crate::app::lifecycle::{install_missing_range_sources, masks_have_missing_range_sources};
use crate::app::preview_visibility::PreviewVisibility;
use crate::app::worker::spawn_ui_worker;
use crate::app::{
    CalibRawApp, CameraProfileChoice, EditTransferOrigin, ErrorKind, LensCorrectionState,
};
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{ExposureParams, GeometryTransform, LoadedRaw, MaskRgbImage, MaskStack};
use crate::sidecar::{
    EditState, KnownEdits, LensEditState as SidecarLensEditState, OpenPhoto, RefusedSnapshot,
    SavedSidecar, SidecarError, SnapshotChange, SnapshotId, SnapshotInfo, SnapshotRefusal,
    Snapshots, MAX_SNAPSHOTS,
};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
struct UnsavedChange {
    serial: u64,
    change: SnapshotChange,
}

/// The snapshots of an open photo, as a save of it takes them.
#[derive(Clone, Debug, Default)]
pub(in crate::app) struct SnapshotSave {
    /// Names the photo while it is open, also through a change of its camera
    /// profile, which opens it as a new document.
    photo: u64,
    /// What its sidecar held when it was last read or written.
    stored: Snapshots,
    /// The changes made since, oldest first.
    unsaved: Vec<UnsavedChange>,
}

/// Names what a [`SnapshotSave`] carried: the changes of its photo up to one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct SnapshotSaveId {
    photo: u64,
    last_serial: u64,
}

impl SnapshotSave {
    pub(in crate::app) fn id(&self) -> SnapshotSaveId {
        SnapshotSaveId {
            photo: self.photo,
            last_serial: self.unsaved.last().map_or(0, |unsaved| unsaved.serial),
        }
    }

    pub(in crate::app) fn open_photo(self, known: KnownEdits) -> OpenPhoto {
        OpenPhoto {
            known,
            snapshots: self.stored,
            snapshot_changes: self
                .unsaved
                .into_iter()
                .map(|unsaved| unsaved.change)
                .collect(),
        }
    }

    /// Notes that the save `id` left `stored` in the sidecar.
    fn settle(&mut self, id: SnapshotSaveId, stored: &Snapshots) {
        if self.photo == id.photo {
            self.stored = stored.clone();
            self.unsaved
                .retain(|unsaved| unsaved.serial > id.last_serial);
        }
    }
}

/// A snapshot's contents, which an update replaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SnapshotVersion {
    id: SnapshotId,
    saved_ms: u64,
}

/// A snapshot as a state of the open photo's history, with what the history
/// does not hold.
#[derive(Clone, Debug)]
struct ReadSnapshot {
    state: EditSnapshot,
    /// The saved form of a [`CameraProfileChoice`].
    camera_profile: Option<PathBuf>,
}

/// Where a snapshot is read from.
enum SnapshotSource {
    Unsaved(Box<EditState>),
    Stored(Snapshots, SnapshotId),
}

impl ReadSnapshot {
    /// Runs on a worker. `current` is the current state of the history: what
    /// the snapshot has in common with it is shared, as between the states of
    /// the history, so restoring renders only what changes. `mask_source` is
    /// the photo's.
    ///
    /// Nothing is left to settle, as in edits the Library makes for a photo
    /// that is not open: a snapshot was taken while this photo was.
    fn read(
        source: SnapshotSource,
        current: &EditSnapshot,
        mask_source: Option<&MaskRgbImage>,
    ) -> Result<Self, SidecarError> {
        let edits = match source {
            SnapshotSource::Unsaved(edits) => *edits,
            SnapshotSource::Stored(snapshots, id) => snapshots.decode(id)?,
        };
        let camera_profile = edits.camera_profile.clone();
        let mut state = EditSnapshot::from_saved(edits);
        if state.remove == current.remove {
            state.remove = Arc::clone(&current.remove);
        }
        // Range masks sample the photo without its edits but for these.
        let samples_current = Arc::ptr_eq(&state.remove, &current.remove)
            && state.lens == current.lens
            && state.exposure.source_reference() == current.exposure.source_reference();
        if let Some(source) = mask_source.filter(|_| samples_current) {
            install_missing_range_sources(Arc::make_mut(&mut state.masks), source);
        }
        if state.masks == current.masks {
            state.masks = Arc::clone(&current.masks);
        }
        Ok(Self {
            state,
            camera_profile,
        })
    }
}

/// The snapshot read last. One that cannot be read stays here too, so hovering
/// it does not read it over and over.
struct LastRead {
    version: SnapshotVersion,
    result: Result<ReadSnapshot, String>,
    /// The mask source was asked for, for its preview.
    source_requested: bool,
}

struct SnapshotRead {
    version: SnapshotVersion,
    receiver: mpsc::Receiver<Result<ReadSnapshot, String>>,
}

/// A snapshot being restored: once it is read.
#[derive(Clone, Copy)]
struct Restore {
    id: SnapshotId,
    /// The user agreed to another camera profile.
    profile_confirmed: bool,
}

/// The camera profile of a snapshot that is being restored.
enum SnapshotProfile {
    /// The open photo has it.
    Same,
    /// Opening the photo again gives it this one.
    Other(CameraProfileChoice),
    /// It is not on this device, or not for this camera: the open photo keeps
    /// its own.
    Missing,
}

/// The open dialog of a snapshot.
pub(crate) enum SnapshotDialog {
    Name(SnapshotNameEditor),
    Delete(SnapshotInfo),
    /// Restoring it changes the camera profile, which clears the history.
    OtherProfile(SnapshotInfo),
}

pub(crate) struct SnapshotNameEditor {
    pub(crate) name: String,
    pub(crate) focus_requested: bool,
    purpose: NamePurpose,
}

enum NamePurpose {
    /// A new snapshot of this edit.
    New(Box<EditState>),
    Rename(SnapshotId),
}

impl SnapshotNameEditor {
    pub(crate) fn creates(&self) -> bool {
        matches!(self.purpose, NamePurpose::New(_))
    }
}

/// A state the edit returned to, a restored snapshot or one of the history,
/// while the photo does not show its lens correction yet.
struct UnappliedLens {
    /// Whether its AI masks need an update once the photo does.
    ai_masks_need_update: bool,
    /// The name of a snapshot.
    snapshot: Option<String>,
}

#[derive(Default)]
pub(crate) struct SnapshotState {
    save: SnapshotSave,
    /// Those of `save` with its unsaved changes, oldest first.
    listed: Vec<SnapshotInfo>,
    /// The number of the last change of any photo.
    last_serial: u64,
    last_read: Option<LastRead>,
    reading: Option<SnapshotRead>,
    restoring: Option<Restore>,
    /// The masks of a state just returned to may lack the photo's mask source,
    /// as those of a restored snapshot do until it is captured.
    range_sources_due: bool,
    lens_unapplied: Option<UnappliedLens>,
    pub(crate) dialog: Option<SnapshotDialog>,
}

impl SnapshotState {
    /// Takes the snapshots of a photo that was opened.
    pub(in crate::app) fn install(&mut self, stored: Snapshots) {
        self.save = SnapshotSave {
            photo: self.save.photo.wrapping_add(1),
            stored,
            unsaved: Vec::new(),
        };
        self.list();
    }

    /// Ends what was going on with the document that is closed. Its snapshots
    /// stay, for one that opens again with another camera profile.
    pub(in crate::app) fn close_document(&mut self) {
        self.last_read = None;
        self.reading = None;
        self.restoring = None;
        self.range_sources_due = false;
        self.lens_unapplied = None;
        self.dialog = None;
    }

    pub(in crate::app) fn to_save(&self) -> SnapshotSave {
        self.save.clone()
    }

    /// Those the sidecar held when it was last read or written.
    pub(in crate::app) fn stored(&self) -> &Snapshots {
        &self.save.stored
    }

    fn list(&mut self) {
        self.listed = self.save.stored.infos().collect();
        for unsaved in &self.save.unsaved {
            unsaved.change.apply_to_list(&mut self.listed);
        }
    }

    /// Notes that the edit became another state of the history: it may be one
    /// of a restored snapshot whose masks have no source yet.
    pub(super) fn note_returned_to_state(&mut self) {
        self.range_sources_due = true;
    }

    /// Notes that the photo does not show the lens correction yet of a state
    /// just returned to.
    pub(super) fn note_unapplied_lens(&mut self, ai_masks_need_update: bool) {
        self.lens_unapplied = Some(UnappliedLens {
            ai_masks_need_update,
            snapshot: None,
        });
    }

    /// Whether the AI masks of a state returned to need an update once the
    /// photo shows its lens correction; `None` when none waits for one.
    pub(in crate::app) fn unapplied_ai_masks_need_update(&self) -> Option<bool> {
        let unapplied = self.lens_unapplied.as_ref()?;
        Some(unapplied.ai_masks_need_update)
    }

    /// Notes that the photo's content changed otherwise, by a Retouch stroke
    /// for example, before it shows the lens correction of a state returned to.
    pub(in crate::app) fn note_mask_source_changed(&mut self) {
        if let Some(unapplied) = &mut self.lens_unapplied {
            unapplied.ai_masks_need_update = true;
        }
    }

    /// Notes that the photo shows the edit's lens correction, that another one
    /// was asked for, or that the edit became another state of the history.
    pub(in crate::app) fn forget_unapplied_lens(&mut self) {
        self.lens_unapplied = None;
    }

    /// What became of the restored snapshot whose lens correction failed or
    /// was cancelled, if one waited for it.
    pub(super) fn restored_without_lens(&mut self) -> Option<String> {
        let name = self.lens_unapplied.take()?.snapshot?;
        Some(tr_fmt(
            "Restored “{name}” without changing the lens correction.",
            &[("name", &name)],
        ))
    }

    fn change(&mut self, change: SnapshotChange) {
        change.apply_to_list(&mut self.listed);
        self.last_serial += 1;
        self.save.unsaved.push(UnsavedChange {
            serial: self.last_serial,
            change,
        });
    }

    fn info(&self, id: SnapshotId) -> Option<&SnapshotInfo> {
        self.listed.iter().find(|info| info.id == id)
    }

    fn version(&self, id: SnapshotId) -> Option<SnapshotVersion> {
        self.info(id).map(|info| SnapshotVersion {
            id,
            saved_ms: info.saved_ms,
        })
    }

    fn source(&self, id: SnapshotId) -> SnapshotSource {
        let unsaved = self.save.unsaved.iter().rev();
        unsaved
            .filter_map(|unsaved| match &unsaved.change {
                SnapshotChange::Save { info, edits } if info.id == id => Some(edits),
                _ => None,
            })
            .next()
            .map_or_else(
                || SnapshotSource::Stored(self.save.stored.clone(), id),
                |edits| SnapshotSource::Unsaved(edits.clone()),
            )
    }

    /// The current contents of the snapshot `id`, once they are read.
    fn last_read_of(&self, id: SnapshotId) -> Option<&LastRead> {
        let version = self.version(id)?;
        self.last_read
            .as_ref()
            .filter(|read| read.version == version)
    }

    pub(super) fn read_state(&self, id: SnapshotId) -> Option<&EditSnapshot> {
        let read = self.last_read_of(id)?.result.as_ref().ok()?;
        Some(&read.state)
    }

    /// Takes the result of a read that finished, and returns whose it is.
    fn poll_read(&mut self) -> Option<SnapshotId> {
        let read = self.reading.as_ref()?;
        let result = match read.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(tr("its worker stopped unexpectedly").to_owned())
            }
        };
        let version = read.version;
        self.reading = None;
        self.last_read = Some(LastRead {
            version,
            result,
            source_requested: false,
        });
        Some(version.id)
    }

    /// "Snapshot 3" for the third, or the next number no snapshot is named by.
    fn suggested_name(&self) -> String {
        let mut number = self.listed.len() + 1;
        loop {
            let name = tr_fmt("Snapshot {number}", &[("number", &number)]);
            if !self.listed.iter().any(|info| info.name == name) {
                return name;
            }
            number += 1;
        }
    }
}

impl LensEditState {
    fn from_saved(lens: SidecarLensEditState) -> Self {
        Self {
            enabled: lens.enabled,
            corrections: lens.corrections(),
            selected_maker: lens.maker,
            selected_model: lens.model,
            source: lens.source,
        }
    }

    fn to_saved(&self) -> SidecarLensEditState {
        SidecarLensEditState {
            enabled: self.enabled,
            maker: self.selected_maker.clone(),
            model: self.selected_model.clone(),
            geometry: self.corrections.geometry,
            vignetting: self.corrections.vignetting,
            source: self.source,
        }
    }
}

impl EditSnapshot {
    fn from_saved(edits: EditState) -> Self {
        let mut masks = edits.masks;
        let mask_selection = MaskSelection::capture(&masks, &masks);
        MaskSelection::default().apply_to(Arc::make_mut(&mut masks));
        Self {
            // Both are set as the history takes the state (`EditHistory::advance`).
            id: EditStepId(0),
            step: EditStep::Opened,
            exposure: edits.exposure,
            geometry: edits.geometry.sanitized(),
            masks,
            mask_selection,
            lens: LensEditState::from_saved(edits.lens),
            look_lut: edits.look_lut,
            camera_match: edits.camera_match,
            remove: edits.remove,
            ai_masks_need_update: edits.ai_masks_need_update,
        }
    }

    /// The state as a sidecar holds it, with what the history does not hold.
    fn to_saved(&self, camera_profile: Option<PathBuf>) -> EditState {
        let refinement = &self.masks.subject_refinement;
        EditState {
            exposure: self.exposure,
            geometry: self.geometry,
            camera_profile,
            look_lut: self.look_lut.clone(),
            camera_match: self.camera_match.clone(),
            subject_refinement: (!refinement.is_empty()).then(|| refinement.clone()),
            masks: Arc::clone(&self.masks),
            lens: self.lens.to_saved(),
            remove: Arc::clone(&self.remove),
            ai_masks_need_update: self.ai_masks_need_update,
        }
    }
}

impl EditHistory {
    fn state(&self, id: EditStepId) -> Option<&EditSnapshot> {
        std::iter::once(&self.current)
            .chain(&self.undo)
            .chain(&self.redo)
            .find(|state| state.id == id)
    }

    /// Makes `state` the next state of the history and returns it like
    /// [`Self::undo`]; `None` when it does not differ from the current one.
    #[allow(clippy::too_many_arguments)]
    fn restore(
        &mut self,
        mut state: EditSnapshot,
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
        raw: Option<&LoadedRaw>,
    ) -> Option<(EditSnapshot, bool, bool)> {
        self.commit_current_state(exposure, geometry, masks, lens, looks, raw);
        let current = &self.current;
        let masks_changed = !Arc::ptr_eq(&state.masks, &current.masks);
        let remove_changed = !Arc::ptr_eq(&state.remove, &current.remove);
        if !masks_changed {
            state.mask_selection = current.mask_selection;
        }
        let differs = masks_changed
            || remove_changed
            || state.exposure != current.exposure
            || state.geometry != current.geometry
            || state.lens != current.lens
            || state.looks() != current.looks();
        differs.then(|| {
            self.advance(state, lens, raw);
            (self.current.clone(), masks_changed, remove_changed)
        })
    }
}

impl CalibRawApp {
    /// The open photo's snapshots, oldest first.
    pub(crate) fn snapshots(&self) -> &[SnapshotInfo] {
        &self.persistence.snapshots.listed
    }

    /// The snapshot that is being restored.
    pub(crate) fn snapshot_being_restored(&self) -> Option<SnapshotId> {
        self.persistence
            .snapshots
            .restoring
            .map(|restore| restore.id)
    }

    /// Asks for the name of a new snapshot of the edit as it is now.
    pub(crate) fn name_new_snapshot(&mut self) {
        self.commit_edit_history_now();
        self.name_snapshot_of_step(self.persistence.history.current.id);
    }

    /// Asks for the name of a new snapshot of the history's state `step`.
    pub(crate) fn name_snapshot_of_step(&mut self, step: EditStepId) {
        if !self.can_save_edits() {
            return;
        }
        if self.persistence.snapshots.listed.len() >= MAX_SNAPSHOTS {
            self.report_error(ErrorKind::Snapshots, too_many_snapshots());
            return;
        }
        let Some(edits) = self.saved_form_of_step(step) else {
            return;
        };
        let snapshots = &mut self.persistence.snapshots;
        snapshots.dialog = Some(SnapshotDialog::Name(SnapshotNameEditor {
            name: snapshots.suggested_name(),
            focus_requested: false,
            purpose: NamePurpose::New(Box::new(edits)),
        }));
    }

    /// Every state of the history has the open photo's camera profile.
    fn saved_form_of_step(&self, step: EditStepId) -> Option<EditState> {
        let state = self.persistence.history.state(step)?;
        Some(state.to_saved(self.saved_camera_profile()))
    }

    fn saved_camera_profile(&self) -> Option<PathBuf> {
        self.develop
            .selected_camera_profile
            .to_saved(self.preferences.camera_profile_folder.as_deref())
    }

    pub(crate) fn rename_snapshot(&mut self, id: SnapshotId) {
        let snapshots = &mut self.persistence.snapshots;
        let Some(name) = snapshots.info(id).map(|info| info.name.clone()) else {
            return;
        };
        snapshots.dialog = Some(SnapshotDialog::Name(SnapshotNameEditor {
            name,
            focus_requested: false,
            purpose: NamePurpose::Rename(id),
        }));
    }

    pub(crate) fn ask_to_delete_snapshot(&mut self, id: SnapshotId) {
        let snapshots = &mut self.persistence.snapshots;
        if let Some(info) = snapshots.info(id).cloned() {
            snapshots.dialog = Some(SnapshotDialog::Delete(info));
        }
    }

    /// Replaces the contents of the snapshot `id` with the edit as it is now.
    pub(crate) fn update_snapshot(&mut self, id: SnapshotId) {
        if !self.can_save_edits() {
            return;
        }
        self.commit_edit_history_now();
        let snapshots = &self.persistence.snapshots;
        let Some(name) = snapshots.info(id).map(|info| info.name.clone()) else {
            return;
        };
        let Some(edits) = self.saved_form_of_step(self.persistence.history.current.id) else {
            return;
        };
        let notice = tr_fmt("Updated “{name}”.", &[("name", &name)]);
        self.change_snapshots(SnapshotChange::Save {
            info: SnapshotInfo {
                id,
                name,
                saved_ms: now_ms(),
            },
            edits: Box::new(edits),
        });
        self.ui.notice = Some(notice);
    }

    /// Does what the open snapshot dialog asks about.
    pub(crate) fn confirm_snapshot_dialog(&mut self) {
        match self.persistence.snapshots.dialog.take() {
            Some(SnapshotDialog::Name(editor)) => {
                let name = editor.name.trim().to_owned();
                self.change_snapshots(match editor.purpose {
                    NamePurpose::New(edits) => SnapshotChange::Save {
                        info: SnapshotInfo {
                            id: SnapshotId::random(),
                            name,
                            saved_ms: now_ms(),
                        },
                        edits,
                    },
                    NamePurpose::Rename(id) => SnapshotChange::Rename { id, name },
                });
            }
            Some(SnapshotDialog::Delete(info)) => {
                self.change_snapshots(SnapshotChange::Delete(info.id));
            }
            Some(SnapshotDialog::OtherProfile(info)) => {
                self.persistence.snapshots.restoring = Some(Restore {
                    id: info.id,
                    profile_confirmed: true,
                });
                self.egui_ctx.request_repaint();
            }
            None => {}
        }
    }

    fn change_snapshots(&mut self, change: SnapshotChange) {
        self.persistence.snapshots.change(change);
        self.persistence.history.note_unsaved();
        self.egui_ctx.request_repaint();
    }

    /// Settles the snapshot changes a save carried, also in the saves of its
    /// photo that wait, and reports the snapshots it could not save.
    pub(in crate::app) fn finish_snapshot_save(
        &mut self,
        id: SnapshotSaveId,
        saved: &SavedSidecar,
    ) {
        for request in &mut self.persistence.sidecar_pending {
            request.snapshots.settle(id, &saved.snapshots);
        }
        let snapshots = &mut self.persistence.snapshots;
        snapshots.save.settle(id, &saved.snapshots);
        snapshots.list();
        for refused in &saved.refused {
            self.report_error(ErrorKind::Snapshots, refusal_message(refused));
        }
    }

    /// Returns the edit to the snapshot `id`, once it is read.
    pub(crate) fn restore_snapshot(&mut self, id: SnapshotId) {
        self.persistence.snapshots.restoring = Some(Restore {
            id,
            profile_confirmed: false,
        });
        self.egui_ctx.request_repaint();
    }

    /// Reads the snapshot that is previewed or restored and carries on with
    /// it. Runs once per frame, after the preview's delay.
    pub(in crate::app) fn advance_snapshots(&mut self, frame: &eframe::Frame) {
        if let Some(read) = self.persistence.snapshots.poll_read() {
            if self.previewed_snapshot() == Some(read) {
                PreviewVisibility::refresh_projection(&self.egui_ctx);
            }
        }
        self.fill_restored_range_sources(frame);

        let restoring = self.persistence.snapshots.restoring;
        let Some(id) = restoring
            .map(|restore| restore.id)
            .or_else(|| self.previewed_snapshot())
        else {
            return;
        };
        if self.persistence.snapshots.last_read_of(id).is_none() {
            self.start_snapshot_read(id);
        } else if let Some(restore) = restoring {
            self.persistence.snapshots.restoring = None;
            self.finish_snapshot_restore(restore, frame);
        } else {
            self.request_previewed_range_source(frame);
        }
    }

    fn start_snapshot_read(&mut self, id: SnapshotId) {
        let snapshots = &mut self.persistence.snapshots;
        let Some(version) = snapshots.version(id) else {
            // Deleted, also by another device.
            snapshots.restoring = None;
            return;
        };
        // One at a time: each may hold the images of many masks.
        if snapshots.reading.is_some() {
            return;
        }
        let source = snapshots.source(id);
        let current = self.persistence.history.current.clone();
        let mask_source = self.masks.source_cache.clone();
        let receiver = spawn_ui_worker(&self.egui_ctx, move || {
            ReadSnapshot::read(source, &current, mask_source.as_ref())
                .map_err(|error| error.to_string())
        });
        self.persistence.snapshots.reading = Some(SnapshotRead { version, receiver });
    }

    fn finish_snapshot_restore(&mut self, restore: Restore, frame: &eframe::Frame) {
        let snapshots = &self.persistence.snapshots;
        let (Some(info), Some(read)) = (
            snapshots.info(restore.id).cloned(),
            snapshots.last_read_of(restore.id),
        ) else {
            return;
        };
        let read = match &read.result {
            Ok(read) => read.clone(),
            Err(error) => {
                let message = tr_fmt(
                    "Could not read “{name}”: {error}",
                    &[("name", &info.name), ("error", error)],
                );
                self.report_error(ErrorKind::Snapshots, message);
                return;
            }
        };
        let profile = self.profile_of_snapshot(read.camera_profile.as_deref());
        if let SnapshotProfile::Other(_) = &profile {
            if !restore.profile_confirmed {
                self.persistence.snapshots.dialog = Some(SnapshotDialog::OtherProfile(info));
                return;
            }
            if !self.can_change_camera_profile() {
                return;
            }
        }

        self.finish_mask_geometry_interaction();
        self.note_ai_masks_for_history();
        let restored = self.persistence.history.restore(
            read.state,
            &self.develop.exposure,
            self.develop.geometry,
            &self.masks.stack,
            &self.develop.lens_correction,
            EditLooks::of(&self.develop),
            self.develop.loaded_raw.as_deref(),
        );
        if let Some((state, masks_changed, remove_changed)) = restored {
            let lens_shown = state.lens.is_shown(&self.develop.lens_correction);
            self.apply_edit_snapshot(state, masks_changed, remove_changed);
            if let Some(unapplied) = &mut self.persistence.snapshots.lens_unapplied {
                unapplied.snapshot = (!lens_shown).then(|| info.name.clone());
            }
            self.clear_preset_row_selection();
        }
        // Also when nothing differs: a source asked for before may have been
        // cancelled.
        self.persistence.snapshots.note_returned_to_state();
        self.end_snapshot_preview(restore.id);
        let notice = match &profile {
            SnapshotProfile::Missing => tr_fmt(
                "Restored “{name}” without its camera profile, which was not found.",
                &[("name", &info.name)],
            ),
            _ => tr_fmt("Restored “{name}”.", &[("name", &info.name)]),
        };
        self.ui.notice = Some(notice);

        if let SnapshotProfile::Other(choice) = profile {
            self.develop.selected_camera_profile = choice.clone();
            self.queue_explicit_sidecar_save();
            let edits = self.capture_sidecar_edit_state();
            self.reload_current_after_edit_transfer(
                frame,
                choice,
                edits,
                EditTransferOrigin::Develop,
            );
        }
    }

    /// What the saved camera profile of a snapshot is to the open photo.
    fn profile_of_snapshot(&self, saved: Option<&Path>) -> SnapshotProfile {
        if saved == self.saved_camera_profile().as_deref() {
            return SnapshotProfile::Same;
        }
        let folder = self.preferences.camera_profile_folder.as_deref();
        let choice = CameraProfileChoice::from_saved(saved, folder);
        // Without the profile folder a DCP gives the automatic choice.
        if choice.to_saved(folder).as_deref() == saved && self.camera_profile_available(&choice) {
            SnapshotProfile::Other(choice)
        } else {
            SnapshotProfile::Missing
        }
    }

    /// Asks for the mask source the range masks of a restored snapshot lack,
    /// which its sidecar does not hold. A changed lens correction comes first:
    /// the source shows the corrected photo.
    fn fill_restored_range_sources(&mut self, frame: &eframe::Frame) {
        if !self.persistence.snapshots.range_sources_due
            || self.develop.lens_correction_dirty
            || self.foreground_operation_active()
        {
            return;
        }
        self.persistence.snapshots.range_sources_due = false;
        if masks_have_missing_range_sources(&self.masks.stack) {
            self.request_range_mask_sources(frame);
            // Read again, it shares the masks completed with the new one.
            self.persistence.snapshots.last_read = None;
        }
    }

    /// Asks, once, for the mask source the previewed snapshot's range masks
    /// lack where the edit has none that brought it.
    fn request_previewed_range_source(&mut self, frame: &eframe::Frame) {
        let Some(read) = self.persistence.snapshots.last_read.as_mut() else {
            return;
        };
        let lacks_source = read
            .result
            .as_ref()
            .is_ok_and(|read| masks_have_missing_range_sources(&read.state.masks));
        if !lacks_source || std::mem::replace(&mut read.source_requested, true) {
            return;
        }
        self.mask_source_ready(MaskSourceUse::SnapshotPreview, frame);
    }
}

fn now_ms() -> u64 {
    let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH);
    since_epoch.map_or(0, |time| {
        u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
    })
}

fn too_many_snapshots() -> String {
    tr_fmt(
        "A photo can have {count} snapshots. Delete one to save another.",
        &[("count", &MAX_SNAPSHOTS)],
    )
}

fn refusal_message(refused: &RefusedSnapshot) -> String {
    let name = &refused.info.name;
    match &refused.reason {
        SnapshotRefusal::TooMany => not_saved(name, &too_many_snapshots()),
        SnapshotRefusal::TooLarge => tr_fmt(
            "“{name}” was not saved: this photo's snapshots take too much space. Delete one to save another.",
            &[("name", name)],
        ),
        SnapshotRefusal::Invalid(error) => not_saved(name, error),
    }
}

fn not_saved(name: &str, error: &str) -> String {
    tr_fmt(
        "“{name}” was not saved: {error}",
        &[("name", &name), ("error", &error)],
    )
}
