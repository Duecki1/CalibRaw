use super::hover_preview::HoverPreview;
use super::lifecycle::{install_missing_range_sources, masks_have_missing_range_sources};
use super::processing_export::applied_lens_status;
use super::{
    needs_canonical_mask_source, AppAction, AppTab, CalibRawApp, LensCorrectionState,
    LensfunCorrections,
};
use crate::i18n::tr;
use crate::luts::LookLut;
use crate::pipeline::camera_look::{CameraLook, CameraMatch, MatchReference};
use crate::pipeline::{
    ExposureParams, GeometryTransform, LoadedRaw, MaskGeometry, MaskRgbImage, MaskStack,
    ProcessingStage, RemoveEditState,
};
use crate::sidecar::LensSource;
use eframe::egui;
use std::collections::VecDeque;
use std::sync::Arc;

mod hover;
mod snapshots;
mod step_changes;
mod steps;
use hover::PreviewedState;
pub(crate) use snapshots::SnapshotDialog;
pub(in crate::app) use snapshots::{SnapshotSave, SnapshotSaveId, SnapshotState};
pub(crate) use steps::EditStep;

const EDIT_HISTORY_LIMIT: usize = if crate::platform::PlatformCaps::CURRENT.constrained_memory() {
    128
} else {
    256
};

fn edit_history_interaction_active(ctx: &egui::Context) -> bool {
    super::interaction::pointer_engaged(ctx) || super::interaction::focused_control_stepped(ctx)
}

#[derive(Clone, Debug, PartialEq)]
struct LensEditState {
    enabled: bool,
    corrections: LensfunCorrections,
    selected_maker: String,
    selected_model: String,
    source: LensSource,
}

impl LensEditState {
    fn capture(lens: &LensCorrectionState) -> Self {
        Self {
            enabled: lens.enabled,
            corrections: lens.corrections,
            selected_maker: lens.selected_maker.clone(),
            selected_model: lens.selected_model.clone(),
            source: lens.source,
        }
    }

    fn matches(&self, lens: &LensCorrectionState) -> bool {
        self.enabled == lens.enabled
            && self.corrections == lens.corrections
            && self.selected_maker == lens.selected_maker
            && self.selected_model == lens.selected_model
            && self.source == lens.source
    }

    /// Whether the photo of `lens` shows this edit, whatever its card asks for.
    fn is_shown(&self, lens: &LensCorrectionState) -> bool {
        let shown = lens.applied_edit();
        self.enabled == shown.enabled
            && self.corrections == shown.corrections()
            && self.selected_maker == shown.maker
            && self.selected_model == shown.model
            && self.source == shown.source
    }

    fn apply_to(&self, lens: &mut LensCorrectionState) {
        lens.enabled = self.enabled;
        lens.corrections = self.corrections;
        lens.selected_maker.clone_from(&self.selected_maker);
        lens.selected_model.clone_from(&self.selected_model);
        lens.source = self.source;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct MaskSelection {
    mask: Option<usize>,
    component: Option<usize>,
}

impl MaskSelection {
    fn capture(navigation: &MaskStack, contents: &MaskStack) -> Self {
        let mask = navigation
            .selected_mask
            .filter(|index| *index < contents.masks.len());
        let component = mask.and_then(|mask_index| {
            navigation.selected_component.filter(|component_index| {
                *component_index < contents.masks[mask_index].components.len()
            })
        });
        Self { mask, component }
    }

    fn updated_from(self, navigation: &MaskStack, contents: &MaskStack) -> Self {
        let Some(mask) = navigation.selected_mask else {
            return Self::default();
        };
        let Some(mask_contents) = contents.masks.get(mask) else {
            return self;
        };
        let component = match navigation.selected_component {
            Some(component) if component < mask_contents.components.len() => Some(component),
            Some(_) if self.mask == Some(mask) => self.component,
            Some(_) | None => None,
        };
        Self {
            mask: Some(mask),
            component,
        }
    }

    fn apply_to(self, masks: &mut MaskStack) {
        masks.selected_mask = self.mask;
        masks.selected_component = self.component;
    }
}

/// The looks an edit renders through the look-LUT stage: its LUT and its
/// camera look.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct EditLooks<'a> {
    lut: Option<&'a LookLut>,
    camera: &'a CameraMatch,
}

impl<'a> EditLooks<'a> {
    /// An edit without a LUT or Camera match.
    pub(super) const NONE: EditLooks<'static> = EditLooks {
        lut: None,
        camera: &CameraMatch::Off,
    };

    pub(super) fn of(develop: &'a super::DevelopState) -> Self {
        Self {
            lut: develop.look_lut.as_ref(),
            camera: &develop.camera_match,
        }
    }
}

/// Names one state of the edit history for as long as the history keeps it,
/// however undo, redo and new edits move it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct EditStepId(u64);

/// Where a state of the edit history stands from the current one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditStepPosition {
    /// Undo returns to it.
    Past,
    Current,
    /// Undone: redo returns to it.
    Undone,
}

/// One state of the edit history, as the History panel lists it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EditHistoryEntry<'a> {
    pub(crate) id: EditStepId,
    /// What the state changed from the one before it.
    pub(crate) step: &'a EditStep,
    pub(crate) position: EditStepPosition,
}

#[derive(Clone, Debug)]
struct EditSnapshot {
    /// Assigned by [`EditHistory::install`], which keeps each one unique.
    id: EditStepId,
    /// What this state changed from the one before it.
    step: EditStep,
    exposure: ExposureParams,
    geometry: GeometryTransform,
    masks: Arc<MaskStack>,
    mask_selection: MaskSelection,
    lens: LensEditState,
    look_lut: Option<LookLut>,
    camera_match: CameraMatch,
    remove: Arc<RemoveEditState>,
    /// As in the sidecar: what `masks` hold of the photo's content, such as AI
    /// masks, was made from another image than the photo with this edit, its
    /// lens correction included.
    ai_masks_need_update: bool,
}

impl EditSnapshot {
    fn capture(
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
    ) -> Self {
        let mut contents = masks.clone();
        contents.selected_mask = None;
        contents.selected_component = None;
        let contents = Arc::new(contents);
        Self {
            id: EditStepId(0),
            step: EditStep::Opened,
            exposure: *exposure,
            geometry,
            mask_selection: MaskSelection::capture(masks, &contents),
            masks: contents,
            lens: LensEditState::capture(lens),
            look_lut: looks.lut.cloned(),
            camera_match: looks.camera.clone(),
            remove: Arc::new(RemoveEditState::default()),
            ai_masks_need_update: false,
        }
    }

    /// The state that follows this one. The history sets what it alone knows:
    /// the id and step ([`EditHistory::advance`]) and `ai_masks_need_update`.
    fn capture_successor(
        &self,
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
        mask_contents_match: bool,
    ) -> Self {
        let contents = if mask_contents_match {
            Arc::clone(&self.masks)
        } else {
            let mut contents = masks.clone();
            contents.selected_mask = None;
            contents.selected_component = None;
            Arc::new(contents)
        };
        Self {
            id: self.id,
            step: EditStep::Opened,
            exposure: *exposure,
            geometry,
            mask_selection: MaskSelection::capture(masks, &contents),
            masks: contents,
            lens: LensEditState::capture(lens),
            look_lut: looks.lut.cloned(),
            camera_match: looks.camera.clone(),
            remove: Arc::clone(&self.remove),
            ai_masks_need_update: self.ai_masks_need_update,
        }
    }

    fn looks(&self) -> EditLooks<'_> {
        EditLooks {
            lut: self.look_lut.as_ref(),
            camera: &self.camera_match,
        }
    }

    /// Whether both states hold the same edit. States between which no mask
    /// and no Retouch stroke changed share them (`capture_successor`).
    fn same_edit(&self, other: &Self) -> bool {
        self.exposure == other.exposure
            && self.geometry == other.geometry
            && Arc::ptr_eq(&self.masks, &other.masks)
            && self.lens == other.lens
            && self.looks() == other.looks()
            && Arc::ptr_eq(&self.remove, &other.remove)
    }

    fn remember_selection(&mut self, masks: &MaskStack) {
        self.mask_selection = self.mask_selection.updated_from(masks, &self.masks);
    }

    fn materialize_masks(&self) -> MaskStack {
        let mut masks = (*self.masks).clone();
        self.mask_selection.apply_to(&mut masks);
        masks
    }
}

pub(crate) struct EditHistory {
    undo: VecDeque<EditSnapshot>,
    redo: VecDeque<EditSnapshot>,
    current: EditSnapshot,
    interaction_pending: bool,
    mask_interaction_pending: bool,
    change_observed: bool,
    mask_change_observed: bool,
    restoring_snapshot: bool,
    committed_revision: u64,
    /// The id the next state of the history takes.
    next_id: u64,
    /// The state the last undo, redo or jump left, until a new step follows.
    left: Option<EditStepId>,
    /// The first of the newest states whose lens edit the photo did not show
    /// when they were committed: its correction was still to be prepared.
    lens_unapplied_from: Option<EditStepId>,
    /// [`EditSnapshot::ai_masks_need_update`] of the edit as it is now, for the
    /// state it is or becomes (`CalibRawApp::note_ai_masks_for_history`).
    ai_masks_need_update: bool,
    /// What the pointer rests on in the History panel, which the preview
    /// shows in place of the edit.
    hover: HoverPreview<PreviewedState>,
}

impl EditHistory {
    pub(super) fn new(
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
    ) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            // The first id; `next_id` follows it.
            current: EditSnapshot::capture(exposure, geometry, masks, lens, looks),
            interaction_pending: false,
            mask_interaction_pending: false,
            change_observed: false,
            mask_change_observed: false,
            restoring_snapshot: false,
            committed_revision: 0,
            next_id: 1,
            left: None,
            lens_unapplied_from: None,
            ai_masks_need_update: false,
            hover: HoverPreview::default(),
        }
    }

    /// Gives `snapshot` the next unused id.
    fn install(&mut self, mut snapshot: EditSnapshot) -> EditSnapshot {
        snapshot.id = EditStepId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        snapshot
    }

    /// Makes `next`, a successor of the current state, current, with what it
    /// changed, and forgets the undone states. `lens` tells which lens edit the
    /// photo shows.
    fn advance(&mut self, next: EditSnapshot, lens: &LensCorrectionState, raw: Option<&LoadedRaw>) {
        let mut next = self.install(next);
        next.step = EditStep::between(&self.current, &next, raw);
        if next.lens.is_shown(lens) {
            self.lens_unapplied_from = None;
        } else if self.lens_unapplied_from.is_none()
            || self.left.is_some()
            || self.current.lens.is_shown(lens)
        {
            // The photo shows the lens edit of the state before, or an undo,
            // redo or jump returned to it.
            self.lens_unapplied_from = Some(next.id);
        }
        let previous = std::mem::replace(&mut self.current, next);
        Self::push_bounded(&mut self.undo, previous);
        self.redo.clear();
        self.left = None;
        self.committed_revision = self.committed_revision.wrapping_add(1);
    }

    fn push_bounded(history: &mut VecDeque<EditSnapshot>, snapshot: EditSnapshot) {
        if history.len() == EDIT_HISTORY_LIMIT {
            history.pop_front();
        }
        history.push_back(snapshot);
    }

    pub(super) fn reset(
        &mut self,
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
        remove: &Arc<RemoveEditState>,
    ) {
        self.undo.clear();
        self.redo.clear();
        self.left = None;
        self.lens_unapplied_from = None;
        self.current = self.install(EditSnapshot::capture(
            exposure, geometry, masks, lens, looks,
        ));
        self.current.remove = Arc::clone(remove);
        self.current.ai_masks_need_update = self.ai_masks_need_update;
        self.interaction_pending = false;
        self.mask_interaction_pending = false;
        self.change_observed = false;
        self.mask_change_observed = false;
        self.restoring_snapshot = false;
    }

    /// Gives every state of the history that waits for a Camera match fit to
    /// `reference` the fit's outcome (`CameraMatch::resolved`): the fit
    /// belongs to the photo rather than to one step, so undo and redo never
    /// bring the wait back. One that waits for a fit to something else is
    /// fitted when it is brought back.
    pub(super) fn resolve_pending_camera_match(
        &mut self,
        reference: Option<&MatchReference>,
        fitted: Option<&CameraLook>,
    ) {
        let snapshots = self
            .undo
            .iter_mut()
            .chain(self.redo.iter_mut())
            .chain(std::iter::once(&mut self.current));
        for snapshot in snapshots {
            if snapshot.camera_match.reference() == reference {
                snapshot.camera_match = std::mem::take(&mut snapshot.camera_match).resolved(fitted);
            }
        }
    }

    /// Hands scene depth made for the open photo, through `give`, to every
    /// state whose effects lack it, and to the current state if its step
    /// brought the first effect to read any. The depth belongs to the step
    /// that needed it, so one undo takes both back. `lens` tells which lens edit
    /// the photo shows.
    pub(super) fn resolve_scene_depth(
        &mut self,
        lens: &LensCorrectionState,
        give: impl Fn(&mut MaskStack),
    ) {
        let reads_depth = |state: &EditSnapshot| state.masks.content_dependencies().scene_depth;
        let brought_by_current =
            reads_depth(&self.current) && self.undo.back().is_some_and(|last| !reads_depth(last));
        let current = self.current.id;
        self.complete_masks(
            |state| state.masks.scene_depth_missing() || brought_by_current && state.id == current,
            lens,
            give,
        );
    }

    /// Hands the photo's mask source to every state with range components
    /// that lack it, as those of a restored snapshot do. It belongs to the
    /// photo, so it is no step of its own. `lens` tells which lens edit the
    /// photo shows.
    pub(super) fn resolve_range_sources(
        &mut self,
        lens: &LensCorrectionState,
        source: &MaskRgbImage,
    ) {
        self.complete_masks(
            |state| masks_have_missing_range_sources(&state.masks),
            lens,
            |masks| install_missing_range_sources(masks, source),
        );
    }

    /// Completes, through `give`, the masks of every state that `lacks`
    /// something of them. States between which no mask changed share one
    /// stack, and still do. What is given was made from the photo as it shows,
    /// with the lens edit `lens` tells, so it is stale in a state that shows
    /// another image.
    fn complete_masks(
        &mut self,
        lacks: impl Fn(&EditSnapshot) -> bool,
        lens: &LensCorrectionState,
        give: impl Fn(&mut MaskStack),
    ) {
        let current = self.current.id;
        let remove = Arc::clone(&self.current.remove);
        let source_reference = self.current.exposure.source_reference();
        let mut given: Option<(Arc<MaskStack>, Arc<MaskStack>)> = None;
        let states = self
            .undo
            .iter_mut()
            .chain(std::iter::once(&mut self.current))
            .chain(self.redo.iter_mut().rev());
        for state in states {
            if !lacks(state) {
                continue;
            }
            let before = Arc::clone(&state.masks);
            state.masks = match &given {
                Some((last, resolved)) if Arc::ptr_eq(last, &before) => Arc::clone(resolved),
                _ => {
                    let mut resolved = MaskStack::clone(&before);
                    give(&mut resolved);
                    Arc::new(resolved)
                }
            };
            given = Some((before, Arc::clone(&state.masks)));
            state.ai_masks_need_update |= !state.lens.is_shown(lens)
                || !Arc::ptr_eq(&state.remove, &remove)
                || state.exposure.source_reference() != source_reference;
            if state.id == current {
                self.committed_revision = self.committed_revision.wrapping_add(1);
            }
        }
    }

    fn note_change(&mut self) {
        if !self.restoring_snapshot {
            self.change_observed = true;
        }
    }

    fn note_mask_change(&mut self) {
        if !self.restoring_snapshot {
            self.change_observed = true;
            self.mask_change_observed = true;
        }
    }

    fn set_restoring_snapshot(&mut self, restoring: bool) {
        self.restoring_snapshot = restoring;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn observe(
        &mut self,
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
        raw: Option<&LoadedRaw>,
        interaction_active: bool,
    ) {
        self.current.remember_selection(masks);
        if self.current.geometry != geometry {
            self.change_observed = true;
        }
        if self.mask_change_observed {
            self.mask_interaction_pending = true;
            self.mask_change_observed = false;
        }
        if self.change_observed {
            self.interaction_pending = true;
            self.change_observed = false;
        }
        if !self.interaction_pending {
            // Also what changes without a step: a lens correction or a Retouch
            // stroke just applied, or an AI update that changed no pixel.
            self.current.ai_masks_need_update = self.ai_masks_need_update;
            return;
        }
        if interaction_active {
            return;
        }
        self.commit_current_state(exposure, geometry, masks, lens, looks, raw);
    }

    fn commit_current_state(
        &mut self,
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
        raw: Option<&LoadedRaw>,
    ) {
        let mask_change_pending = self.mask_interaction_pending || self.mask_change_observed;
        self.change_observed = false;
        self.mask_change_observed = false;
        let mask_contents_match = if self.current.masks.masks.len() != masks.masks.len() {
            false
        } else if mask_change_pending {
            self.current.masks.masks == masks.masks
                && self.current.masks.global_effects == masks.global_effects
                && self.current.masks.subject_refinement.dabs == masks.subject_refinement.dabs
                && self.current.masks.subject_refinement.stroke_starts
                    == masks.subject_refinement.stroke_starts
                && self.current.masks.subject_refinement.areas == masks.subject_refinement.areas
                && self.current.masks.subject_refinement.enabled == masks.subject_refinement.enabled
                && self.current.masks.scene_depth == masks.scene_depth
        } else {
            true
        };
        if self.current.exposure == *exposure
            && self.current.geometry == geometry
            && mask_contents_match
            && self.current.lens.matches(lens)
            && self.current.looks() == looks
        {
            self.current.remember_selection(masks);
            self.current.ai_masks_need_update = self.ai_masks_need_update;
            self.interaction_pending = false;
            self.mask_interaction_pending = false;
            return;
        }

        let mut next = self.current.capture_successor(
            exposure,
            geometry,
            masks,
            lens,
            looks,
            mask_contents_match,
        );
        next.ai_masks_need_update = self.ai_masks_need_update;
        self.advance(next, lens, raw);
        self.interaction_pending = false;
        self.mask_interaction_pending = false;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn commit_remove_state(
        &mut self,
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
        raw: Option<&LoadedRaw>,
        remove: &Arc<RemoveEditState>,
    ) {
        self.commit_current_state(exposure, geometry, masks, lens, looks, raw);
        if Arc::ptr_eq(&self.current.remove, remove) {
            return;
        }
        let mut next = self
            .current
            .capture_successor(exposure, geometry, masks, lens, looks, true);
        next.ai_masks_need_update = self.ai_masks_need_update;
        next.remove = Arc::clone(remove);
        self.advance(next, lens, raw);
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
            || self.interaction_pending
            || self.mask_interaction_pending
            || self.change_observed
            || self.mask_change_observed
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.interaction_pending
            && !self.mask_interaction_pending
            && !self.change_observed
            && !self.mask_change_observed
            && !self.redo.is_empty()
    }

    fn undo(
        &mut self,
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
        raw: Option<&LoadedRaw>,
    ) -> Option<(EditSnapshot, bool, bool)> {
        self.commit_current_state(exposure, geometry, masks, lens, looks, raw);
        let target = self.undo.pop_back()?;
        let masks_changed = !Arc::ptr_eq(&target.masks, &self.current.masks);
        let remove_changed = !Arc::ptr_eq(&target.remove, &self.current.remove);
        let present = std::mem::replace(&mut self.current, target.clone());
        self.left = Some(present.id);
        Self::push_bounded(&mut self.redo, present);
        self.committed_revision = self.committed_revision.wrapping_add(1);
        Some((target, masks_changed, remove_changed))
    }

    fn redo(
        &mut self,
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
        raw: Option<&LoadedRaw>,
    ) -> Option<(EditSnapshot, bool, bool)> {
        self.commit_current_state(exposure, geometry, masks, lens, looks, raw);
        let target = self.redo.pop_back()?;
        let masks_changed = !Arc::ptr_eq(&target.masks, &self.current.masks);
        let remove_changed = !Arc::ptr_eq(&target.remove, &self.current.remove);
        let present = std::mem::replace(&mut self.current, target.clone());
        self.left = Some(present.id);
        Self::push_bounded(&mut self.undo, present);
        self.committed_revision = self.committed_revision.wrapping_add(1);
        Some((target, masks_changed, remove_changed))
    }

    /// The state the last undo, redo or jump left, if the photo still shows
    /// it because the lens correction of the current one is not applied.
    fn shown_before_restore(&self, lens: &LensCorrectionState) -> Option<EditStepId> {
        let left = self.left?;
        let shown = self
            .undo
            .iter()
            .chain(&self.redo)
            .find(|snapshot| snapshot.id == left)?;
        (self.current.lens.matches(lens)
            && !self.current.lens.is_shown(lens)
            && shown.lens.is_shown(lens))
        .then_some(left)
    }

    /// Gives the current state, a new one, the lens edit `lens` in place of
    /// `replaced`, whose correction was not applied, and with it the states
    /// before it whose lens edit was not shown either: a stroke or a mask that
    /// was finished while the correction was prepared is a step of its own. A
    /// state that then holds the same edit as the one before it is dropped,
    /// so that undo goes past it. The AI masks of the others are as current as
    /// the edit's on the photo as it shows. A `replaced` edit not committed yet
    /// needs neither: the next commit records `lens`. So it does for a state
    /// that undo, redo or a jump returned to, which is kept as it was; like any
    /// new step, that commit forgets the undone states.
    fn replace_unapplied_lens(
        &mut self,
        replaced: &LensEditState,
        lens: &LensCorrectionState,
        raw: Option<&LoadedRaw>,
    ) {
        if self.current.lens != *replaced || replaced.matches(lens) {
            return;
        }
        if self.left.is_some() {
            self.change_observed = true;
            return;
        }
        let shown = LensEditState::capture(lens);
        let first = self.lens_unapplied_from.take().unwrap_or(self.current.id);
        // Ids grow from the oldest state to the newest (`install`).
        let kept = self.undo.partition_point(|state| state.id.0 < first.0);
        let mut unapplied = self.undo.split_off(kept);
        let base = self.undo.pop_back().or_else(|| {
            let mut oldest = unapplied.pop_front()?;
            oldest.lens.clone_from(&shown);
            oldest.ai_masks_need_update = self.ai_masks_need_update;
            Some(oldest)
        });
        if let Some(base) = base {
            unapplied.push_back(std::mem::replace(&mut self.current, base));
            for mut state in unapplied {
                state.lens.clone_from(&shown);
                state.ai_masks_need_update = self.ai_masks_need_update;
                if state.same_edit(&self.current) {
                    continue;
                }
                state.step = EditStep::between(&self.current, &state, raw);
                let previous = std::mem::replace(&mut self.current, state);
                Self::push_bounded(&mut self.undo, previous);
            }
        } else {
            self.current.lens = shown;
            self.current.ai_masks_need_update = self.ai_masks_need_update;
        }
        self.committed_revision = self.committed_revision.wrapping_add(1);
    }

    /// Every state the history keeps, oldest first.
    fn entries(&self) -> impl DoubleEndedIterator<Item = EditHistoryEntry<'_>> + '_ {
        fn entry(position: EditStepPosition) -> impl Fn(&EditSnapshot) -> EditHistoryEntry<'_> {
            move |snapshot| EditHistoryEntry {
                id: snapshot.id,
                step: &snapshot.step,
                position,
            }
        }
        self.undo
            .iter()
            .map(entry(EditStepPosition::Past))
            .chain(std::iter::once(&self.current).map(entry(EditStepPosition::Current)))
            .chain(self.redo.iter().rev().map(entry(EditStepPosition::Undone)))
    }

    /// Undoes or redoes every step up to the state `target`, as that many
    /// undos or redos would, and returns it like [`Self::undo`]; `None`
    /// when it is current or no longer kept.
    #[allow(clippy::too_many_arguments)]
    fn jump(
        &mut self,
        target: EditStepId,
        exposure: &ExposureParams,
        geometry: GeometryTransform,
        masks: &MaskStack,
        lens: &LensCorrectionState,
        looks: EditLooks<'_>,
        raw: Option<&LoadedRaw>,
    ) -> Option<(EditSnapshot, bool, bool)> {
        self.commit_current_state(exposure, geometry, masks, lens, looks, raw);
        let (from, to) = if self.undo.iter().any(|snapshot| snapshot.id == target) {
            (&mut self.undo, &mut self.redo)
        } else if self.redo.iter().any(|snapshot| snapshot.id == target) {
            (&mut self.redo, &mut self.undo)
        } else {
            return None;
        };
        self.left = Some(self.current.id);
        let start_masks = Arc::clone(&self.current.masks);
        let start_remove = Arc::clone(&self.current.remove);
        while self.current.id != target {
            // `from` holds `target`, so it runs out no sooner.
            let Some(snapshot) = from.pop_back() else {
                break;
            };
            let present = std::mem::replace(&mut self.current, snapshot);
            Self::push_bounded(to, present);
        }
        self.committed_revision = self.committed_revision.wrapping_add(1);
        let masks_changed = !Arc::ptr_eq(&start_masks, &self.current.masks);
        let remove_changed = !Arc::ptr_eq(&start_remove, &self.current.remove);
        Some((self.current.clone(), masks_changed, remove_changed))
    }

    fn committed_revision(&self) -> u64 {
        self.committed_revision
    }

    /// Has the photo saved like after a change of the edit, for something
    /// else its sidecar holds.
    fn note_unsaved(&mut self) {
        self.committed_revision = self.committed_revision.wrapping_add(1);
    }

    fn committed_masks(&self) -> Arc<MaskStack> {
        Arc::clone(&self.current.masks)
    }

    fn committed_remove(&self) -> Arc<RemoveEditState> {
        Arc::clone(&self.current.remove)
    }
}

impl CalibRawApp {
    pub(crate) fn note_edit_changed(&mut self) {
        self.persistence.history.note_change();
    }

    /// Whether the edit's AI masks and other content results need an update once
    /// the photo shows the edit, whose lens correction may still be on its way
    /// (`AiState::update_needed` is for the photo as it shows). The history and
    /// the sidecar keep this one with the edit.
    pub(in crate::app) fn edit_ai_masks_need_update(&self) -> bool {
        if let Some(need_update) = self.persistence.snapshots.unapplied_ai_masks_need_update() {
            need_update
        } else if self.develop.lens_correction_dirty || self.lens_edit_being_applied() {
            self.holds_content_results()
        } else {
            self.ai.update_needed
        }
    }

    /// Tells the history [`Self::edit_ai_masks_need_update`], before it takes
    /// the edit as a state.
    fn note_ai_masks_for_history(&mut self) {
        self.persistence.history.ai_masks_need_update = self.edit_ai_masks_need_update();
    }

    pub(crate) fn note_remove_edit_changed(&mut self) {
        self.note_ai_masks_for_history();
        self.persistence.history.commit_remove_state(
            &self.develop.exposure,
            self.develop.geometry,
            &self.masks.stack,
            &self.develop.lens_correction,
            EditLooks::of(&self.develop),
            self.develop.loaded_raw.as_deref(),
            &self.inpaint.edits,
        );
        self.note_mask_source_changed();
        self.queue_preview_processing(ProcessingStage::Raw);
    }

    pub(crate) fn note_geometry_changed(&mut self) {
        self.develop.geometry = self.develop.geometry.sanitized();
        self.develop.geometry_revision = self.develop.geometry_revision.wrapping_add(1);
        // Geometry also changes output parameters (for example crop-relative
        // vignetting), even when an existing detail crop still covers the view.
        self.queue_preview_processing(ProcessingStage::Output);
    }

    pub(crate) fn note_mask_edit_changed(&mut self) {
        super::preview_visibility::PreviewVisibility::invalidate_mask_cache(&self.egui_ctx);
        self.persistence.history.note_mask_change();
    }

    pub(crate) fn edit_commit_revision(&self) -> u64 {
        self.persistence
            .history
            .committed_revision()
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ self.develop.geometry_revision.rotate_left(17)
    }

    pub(crate) fn committed_mask_state_for_persistence(&self) -> Arc<MaskStack> {
        self.persistence.history.committed_masks()
    }

    pub(crate) fn committed_remove_state_for_persistence(&self) -> Arc<RemoveEditState> {
        self.persistence.history.committed_remove()
    }

    pub(crate) fn reset_edit_history(&mut self) {
        self.note_ai_masks_for_history();
        self.persistence.history.reset(
            &self.develop.exposure,
            self.develop.geometry,
            &self.masks.stack,
            &self.develop.lens_correction,
            EditLooks::of(&self.develop),
            &self.inpaint.edits,
        );
    }

    pub(crate) fn observe_edit_history(&mut self, ctx: &egui::Context) {
        // A run of brush key presses, or a brush drag, makes one step.
        let now = ctx.input(|input| input.time);
        // A range mask made just now is one step with the source it waits for, and an
        // object prompt with its mask. An AI update makes the masks of earlier prompts.
        let interaction_active = edit_history_interaction_active(ctx)
            || self.preview.brush_adjust.holds_history(now)
            || self.ranges_wait_for_mask_source()
            || (self.ai.update.is_none() && self.object_waits_for_mask());
        self.note_ai_masks_for_history();
        self.persistence.history.observe(
            &self.develop.exposure,
            self.develop.geometry,
            &self.masks.stack,
            &self.develop.lens_correction,
            EditLooks::of(&self.develop),
            self.develop.loaded_raw.as_deref(),
            interaction_active,
        );
    }

    pub(crate) fn commit_edit_history_now(&mut self) {
        self.finish_mask_geometry_interaction();
        self.note_ai_masks_for_history();
        self.persistence.history.observe(
            &self.develop.exposure,
            self.develop.geometry,
            &self.masks.stack,
            &self.develop.lens_correction,
            EditLooks::of(&self.develop),
            self.develop.loaded_raw.as_deref(),
            false,
        );
    }

    pub(crate) fn can_undo_edit(&self) -> bool {
        self.develop.loaded_raw.is_some() && self.persistence.history.can_undo()
    }

    pub(crate) fn can_redo_edit(&self) -> bool {
        self.develop.loaded_raw.is_some() && self.persistence.history.can_redo()
    }

    pub(crate) fn undo_edit(&mut self) {
        self.finish_mask_geometry_interaction();
        self.note_ai_masks_for_history();
        let snapshot = self.persistence.history.undo(
            &self.develop.exposure,
            self.develop.geometry,
            &self.masks.stack,
            &self.develop.lens_correction,
            EditLooks::of(&self.develop),
            self.develop.loaded_raw.as_deref(),
        );
        if let Some((snapshot, masks_changed, remove_changed)) = snapshot {
            self.apply_edit_snapshot(snapshot, masks_changed, remove_changed);
            self.clear_preset_row_selection();
            self.ui.notice = Some(tr("Undid edit.").to_owned());
        }
    }

    pub(crate) fn redo_edit(&mut self) {
        self.finish_mask_geometry_interaction();
        self.note_ai_masks_for_history();
        let snapshot = self.persistence.history.redo(
            &self.develop.exposure,
            self.develop.geometry,
            &self.masks.stack,
            &self.develop.lens_correction,
            EditLooks::of(&self.develop),
            self.develop.loaded_raw.as_deref(),
        );
        if let Some((snapshot, masks_changed, remove_changed)) = snapshot {
            self.apply_edit_snapshot(snapshot, masks_changed, remove_changed);
            self.clear_preset_row_selection();
            self.ui.notice = Some(tr("Redid edit.").to_owned());
        }
    }

    /// The open photo's edit history, oldest state first.
    pub(crate) fn edit_history_entries(
        &self,
    ) -> impl DoubleEndedIterator<Item = EditHistoryEntry<'_>> + '_ {
        self.persistence.history.entries()
    }

    /// Returns the edit to the history's state `target`, as undoing or
    /// redoing up to it would.
    pub(crate) fn jump_to_edit_step(&mut self, target: EditStepId) {
        if let Some((snapshot, masks_changed, remove_changed)) = self.jump_in_history(target) {
            self.apply_edit_snapshot(snapshot, masks_changed, remove_changed);
            self.clear_preset_row_selection();
        }
    }

    fn jump_in_history(&mut self, target: EditStepId) -> Option<(EditSnapshot, bool, bool)> {
        self.finish_mask_geometry_interaction();
        self.note_ai_masks_for_history();
        self.persistence.history.jump(
            target,
            &self.develop.exposure,
            self.develop.geometry,
            &self.masks.stack,
            &self.develop.lens_correction,
            EditLooks::of(&self.develop),
            self.develop.loaded_raw.as_deref(),
        )
    }

    pub(crate) fn handle_edit_history_shortcuts(&mut self, ctx: &egui::Context) {
        if self.ui.active_tab != AppTab::Develop || !self.edit_history_shortcuts_allowed(ctx) {
            return;
        }
        use crate::app::ShortcutAction;
        // Only an enabled action takes its press, as before shortcuts could
        // be changed.
        let actions: Vec<ShortcutAction> = [
            (ShortcutAction::Redo, AppAction::RedoEdit),
            (ShortcutAction::Undo, AppAction::UndoEdit),
        ]
        .into_iter()
        .filter(|(_, action)| self.action_enabled(*action))
        .map(|(shortcut, _)| shortcut)
        .collect();
        let shortcuts = &self.preferences.shortcuts;
        let focus = crate::ui::keyboard_focus::key_focus(ctx);
        let action = match ctx.input_mut(|input| shortcuts.take(input, &actions, focus)) {
            Some(ShortcutAction::Redo) => AppAction::RedoEdit,
            Some(ShortcutAction::Undo) => AppAction::UndoEdit,
            _ => return,
        };
        self.dispatch_action(action);
    }

    fn apply_edit_snapshot(
        &mut self,
        snapshot: EditSnapshot,
        masks_changed: bool,
        remove_changed: bool,
    ) {
        // A lens correction being prepared is cancelled below, so the photo
        // does not show the current lens edit yet either.
        let lens_changed =
            !snapshot.lens.matches(&self.develop.lens_correction) || self.lens_edit_being_applied();
        let lens_shown = snapshot.lens.is_shown(&self.develop.lens_correction);
        let look_lut_changed = snapshot.look_lut != self.develop.look_lut;
        let camera_match_changed = snapshot.camera_match != self.develop.camera_match;
        let geometry_changed = snapshot.geometry != self.develop.geometry;
        let ai_denoise_changed =
            snapshot.exposure.ai_denoise_enabled != self.develop.exposure.ai_denoise_enabled;
        // Mask sources render the canonical edit, which keeps the film
        // negative and the profile tone curve choice.
        let source_reference_changed =
            snapshot.exposure.source_reference() != self.develop.exposure.source_reference();
        self.cancel_document_bound_foreground_operation();
        self.persistence.snapshots.forget_unapplied_lens();

        self.persistence.history.set_restoring_snapshot(true);
        self.develop.exposure = snapshot.exposure;
        self.develop.exposure.sanitize_tone_curves();
        if masks_changed {
            // Undo steps back one refinement stroke; the brush settings stay
            // as the user last set them.
            let refinement = std::mem::take(&mut self.masks.stack.subject_refinement);
            self.masks.stack = snapshot.materialize_masks();
            let restored = &mut self.masks.stack.subject_refinement;
            restored.size = refinement.size;
            restored.feather = refinement.feather;
            restored.flow = refinement.flow;
            // A Refine gesture or object selection cannot go on in the
            // restored areas.
            self.masks.refine_pointer = super::AreaPointer::default();
            self.forget_object_target(super::ObjectTarget::Edit(
                crate::pipeline::ObjectSource::Refinement { area_index: 0 },
            ));
        } else {
            snapshot.mask_selection.apply_to(&mut self.masks.stack);
        }
        if remove_changed {
            if let Some(cancellation) = self.inpaint.cancellation.take() {
                cancellation.store(true, std::sync::atomic::Ordering::Release);
            }
            self.inpaint.edits = Arc::clone(&snapshot.remove);
            self.inpaint.active_points.clear();
            self.inpaint.pending_remove = None;
            self.inpaint.pending_brush = None;
            if self.ai_consent_is_for(calibraw_ai::AiFeature::Remove) {
                self.ai.consent = None;
            }
            self.inpaint.job = None;
            self.inpaint.processing_progress = None;
        }
        snapshot.lens.apply_to(&mut self.develop.lens_correction);
        if look_lut_changed {
            self.install_look_lut(snapshot.look_lut.clone());
        }
        if camera_match_changed {
            self.install_camera_match(snapshot.camera_match.clone());
        }
        if geometry_changed {
            self.develop.geometry = snapshot.geometry;
            // The restored crop is the one later straighten or transform
            // changes refit, and a drag from the replaced view must not
            // continue against it.
            self.develop_ui.crop_constraint_reference = Some(self.develop.geometry.crop);
            self.develop_ui.cancel_crop_drags();
            self.note_geometry_changed();
        }
        let source_changed = remove_changed || source_reference_changed;
        if lens_shown {
            // The masks are as current as the state recorded, also where its
            // Retouch strokes differ: they were made with those. This decides
            // whether they are reused.
            self.ai.update_needed = snapshot.ai_masks_need_update;
            self.rehydrate_restored_mask_state();
            if source_changed {
                self.invalidate_generated_mask_sources();
            }
        } else {
            // Other masks were made for a lens correction the photo does not
            // show, and never will if it fails or is cancelled. Masks the edit
            // had already are as current as they were.
            self.rehydrate_restored_mask_state();
            if source_changed || masks_changed {
                self.note_mask_source_changed();
            }
        }
        if ai_denoise_changed && self.develop.exposure.ai_denoise_enabled {
            self.ai.denoise_resume_pending = true;
        }
        self.persistence.snapshots.note_returned_to_state();

        if lens_changed {
            // The corrected source renders the edit once it is installed, with
            // the masks the preview keeps (`preview_mask_stack`). Until then
            // the edit with its other masks shows on the source there is.
            if masks_changed {
                super::preview_visibility::PreviewVisibility::refresh_projection(&self.egui_ctx);
            }
            self.mark_lens_correction_dirty();
        } else {
            self.render_restored_edit(
                masks_changed,
                remove_changed,
                ai_denoise_changed && self.develop.exposure.ai_denoise_enabled,
            );
        }
        if lens_changed || !lens_shown {
            self.persistence
                .snapshots
                .note_unapplied_lens(snapshot.ai_masks_need_update);
        }
        self.persistence.history.set_restoring_snapshot(false);
    }

    /// Renders the edit again on the installed source after its masks, its
    /// Retouch strokes or AI denoise were changed with its adjustments.
    fn render_restored_edit(
        &mut self,
        masks_changed: bool,
        remove_changed: bool,
        ai_denoise_added: bool,
    ) {
        if masks_changed {
            self.mark_all_mask_layers_dirty();
        }
        self.mark_pipeline_dirty();
        if remove_changed {
            self.queue_preview_processing(ProcessingStage::Raw);
        }
        if ai_denoise_added {
            self.preview.quality_dirty = true;
            self.preview.detail = None;
            self.preview.navigation = None;
        }
    }

    /// Returns the lens edit, and the steps of the history that have it, to the
    /// one the photo shows, after the correction for a newer one failed or was
    /// cancelled. An undo, redo or jump that needed the correction is called
    /// off as a whole, and every step stays. A restored snapshot is a new step,
    /// which keeps the rest of its edit: returns the message that says so.
    pub(in crate::app) fn restore_applied_lens_correction(&mut self) -> Option<String> {
        let shown = self
            .persistence
            .history
            .shown_before_restore(&self.develop.lens_correction)
            .and_then(|shown| self.jump_in_history(shown));
        if let Some((snapshot, masks_changed, remove_changed)) = shown {
            // The installed source has this lens edit, so none is prepared.
            let lens = &mut self.develop.lens_correction;
            lens.restore_applied();
            lens.catalog.status = applied_lens_status(lens.applied());
            self.apply_edit_snapshot(snapshot, masks_changed, remove_changed);
            return None;
        }
        let restored = self.persistence.snapshots.restored_without_lens();
        let replaced = LensEditState::capture(&self.develop.lens_correction);
        let lens = &mut self.develop.lens_correction;
        lens.restore_applied();
        lens.catalog.status = applied_lens_status(lens.applied());
        self.note_ai_masks_for_history();
        self.persistence.history.replace_unapplied_lens(
            &replaced,
            &self.develop.lens_correction,
            self.develop.loaded_raw.as_deref(),
        );
        // Chromatic aberration removal follows the card's switch, and an undo
        // or a paste left what else it changed to the source that is not
        // installed.
        let ai_denoise_added = self.preview_exposure().ai_denoise_enabled
            && !self.develop.target_exposure.ai_denoise_enabled;
        self.persistence.history.set_restoring_snapshot(true);
        self.render_restored_edit(true, true, ai_denoise_added);
        self.persistence.history.set_restoring_snapshot(false);
        restored
    }

    pub(super) fn rehydrate_restored_mask_state(&mut self) {
        self.masks.active_tool = self
            .masks
            .stack
            .selected_component()
            .map(|component| component.kind)
            .filter(|kind| kind.is_available());
        self.masks.subject_refinement_active &= self.masks.active_tool.is_some_and(|kind| {
            matches!(
                kind,
                crate::pipeline::MaskKind::Subject | crate::pipeline::MaskKind::Background
            )
        });
        self.masks.drag = None;
        self.masks.last_brush_point = None;
        self.masks.touch_gesture_backup = None;
        self.masks.interaction_dirty_layer = None;
        self.masks.interaction_last_upload = None;
        self.masks.interaction_has_uncommitted_change = false;
        self.masks.overlay_revision = self.masks.overlay_revision.wrapping_add(1);
        self.masks.coverage.clear();
        self.masks.overlay_blink = None;
        self.masks.thumbnail_group_textures.clear();
        self.masks.thumbnail_component_mask = None;
        self.masks.thumbnail_component_textures.clear();
        self.masks.thumbnail_revision = self.masks.overlay_revision;
        // Object inference caches carry the prompt strokes they were decoded
        // for, so a restored object mask must not reuse one from before the
        // undo or paste.
        self.ai.object_cache = None;
        self.ai.object_pending_target = None;
        self.ai.objects_waiting.clear();

        let restored_source = self.masks.stack.masks.iter().find_map(|mask| {
            mask.components
                .iter()
                .find_map(|component| match &component.geometry {
                    MaskGeometry::LuminanceRange {
                        source: Some(source),
                        ..
                    }
                    | MaskGeometry::ColorRange {
                        source: Some(source),
                        ..
                    }
                    | MaskGeometry::DepthRange {
                        source: Some(source),
                        ..
                    } => Some(source.clone()),
                    _ => None,
                })
        });
        if restored_source.is_some() || !needs_canonical_mask_source(&self.masks.stack) {
            self.masks.source_cache = restored_source;
        }
        // People masks being made were for the components before the restore.
        self.ai.people.composes.clear();
        if self.ai.update_needed {
            self.masks.clear_generated_caches();
        } else {
            self.masks.restore_generated_caches();
        }
        self.reset_ai_update_state();
        if self.ai.update_needed {
            self.ai.update_needed = self.holds_content_results();
        }
    }
}
