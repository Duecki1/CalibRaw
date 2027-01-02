//! Hover preview of a snapshot, or an earlier or undone state of the edit
//! history, while the pointer rests on it in the History panel, as for a
//! preset or a camera profile. Only the Develop preview reads it, through the
//! projection in `preview_visibility`; saved edits, history and export never
//! contain it.
//!
//! The preview shows the state's adjustments, masks, LUT and Camera match
//! over the edit's camera profile, crop, lens corrections and Retouch strokes,
//! which the preview reads from the edit in too many places to stand in for.
use super::{EditHistory, EditSnapshot, EditStepId};
use crate::app::lifecycle::install_missing_range_sources;
use crate::app::preview_visibility::PreviewVisibility;
use crate::app::CalibRawApp;
use crate::luts::ResolvedLook;
use crate::pipeline::{CardSwitch, ExposureParams, MaskStack};
use crate::sidecar::SnapshotId;
use std::sync::Arc;
use std::time::Instant;

/// What a row of the History panel previews.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PreviewedState {
    Step(EditStepId),
    /// Shown once it is read (`snapshots.rs`).
    Snapshot(SnapshotId),
}

impl EditHistory {
    /// A kept state other than the current one.
    fn other_state(&self, id: EditStepId) -> Option<&EditSnapshot> {
        self.undo
            .iter()
            .chain(&self.redo)
            .find(|snapshot| snapshot.id == id)
    }
}

impl CalibRawApp {
    /// Reports the history state under the pointer for this frame.
    pub(crate) fn request_edit_step_preview(&mut self, step: EditStepId) {
        self.persistence
            .history
            .hover
            .request(PreviewedState::Step(step));
    }

    /// Reports the snapshot under the pointer for this frame.
    pub(crate) fn request_snapshot_preview(&mut self, snapshot: SnapshotId) {
        self.persistence
            .history
            .hover
            .request(PreviewedState::Snapshot(snapshot));
    }

    /// The snapshot whose preview is due.
    pub(super) fn previewed_snapshot(&self) -> Option<SnapshotId> {
        match self.persistence.history.hover.shown() {
            Some(PreviewedState::Snapshot(id)) => Some(*id),
            Some(PreviewedState::Step(_)) | None => None,
        }
    }

    /// Ends the preview of a snapshot that was just restored.
    pub(super) fn end_snapshot_preview(&mut self, snapshot: SnapshotId) {
        let restored = PreviewedState::Snapshot(snapshot);
        if self.persistence.history.hover.suppress(&restored) {
            PreviewVisibility::refresh_projection(&self.egui_ctx);
        }
    }

    /// Starts, switches or ends the hover preview. Runs once per frame after
    /// the History panel has reported the state under the pointer.
    pub(in crate::app) fn sync_history_hover_preview(&mut self) {
        let (changed, wait) = self.persistence.history.hover.advance(Instant::now());
        if let Some(wait) = wait {
            self.egui_ctx.request_repaint_after(wait);
        }
        if changed {
            PreviewVisibility::refresh_projection(&self.egui_ctx);
        }
    }

    /// The state rendered on the Develop preview in place of the edit.
    fn previewed_edit_state(&self) -> Option<&EditSnapshot> {
        let history = &self.persistence.history;
        match *history.hover.shown()? {
            PreviewedState::Step(step) => history.other_state(step),
            PreviewedState::Snapshot(id) => self.persistence.snapshots.read_state(id),
        }
    }

    /// Puts the previewed state's adjustments in `exposure`. AI denoise
    /// stays as the edit has it: switching it renders for seconds.
    pub(in crate::app) fn preview_edit_state_adjustments_on(&self, exposure: &mut ExposureParams) {
        let Some(state) = self.previewed_edit_state() else {
            return;
        };
        let ai_denoise_enabled = exposure.ai_denoise_enabled;
        *exposure = state.exposure;
        exposure.sanitize_tone_curves();
        exposure.ai_denoise_enabled = ai_denoise_enabled;
    }

    /// The previewed state's masks, with the selection they had.
    pub(in crate::app) fn previewed_edit_state_masks(&self) -> Option<MaskStack> {
        let mut masks = self.previewed_edit_state()?.materialize_masks();
        // The sidecar does not hold the source of a snapshot's range masks.
        if let Some(source) = &self.masks.source_cache {
            if self.previewed_snapshot().is_some() {
                install_missing_range_sources(&mut masks, source);
            }
        }
        Some(masks)
    }

    /// The looks of the previewed state: its Camera match, and its LUT when
    /// it is the edit's own, whose table is read (at the state's amount),
    /// or none. `None` without a previewed state.
    pub(in crate::app) fn previewed_edit_state_look(&self) -> Option<Option<ResolvedLook>> {
        let state = self.previewed_edit_state()?;
        let exposure = &state.exposure;
        let creative = match (&state.look_lut, &self.develop.look_lut) {
            (None, _) => None,
            (Some(look), Some(edit)) if look.id == edit.id => self
                .develop
                .look_lut_table
                .clone()
                .map(|lut| ResolvedLook::creative(lut, look.amount)),
            // Another LUT's table is not read; the preview keeps the edit's.
            (Some(_), _) => self.creative_look(),
        }
        .filter(|_| exposure.card_on(CardSwitch::Lut));
        let camera = state
            .camera_match
            .look()
            .filter(|_| exposure.card_on(CardSwitch::CameraMatch));
        Some(ResolvedLook::of_edit(creative, camera))
    }

    /// The spatial local white-balance map of the previewed history state, if
    /// any. `None` when no history state is being hovered.
    pub(in crate::app) fn previewed_edit_state_local_white_balance(
        &self,
    ) -> Option<Option<Arc<crate::pipeline::LocalWhiteBalanceMap>>> {
        let state = self.previewed_edit_state()?;
        Some(
            state
                .local_white_balance
                .clone()
                .filter(|_| state.exposure.card_on(CardSwitch::Color)),
        )
    }
}
