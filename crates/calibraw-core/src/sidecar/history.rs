//! A photo's two stacks, nearest to the active edit first. The active state
//! is the ordinary edit. A step carries its own versioned sidecar, except
//! that unchanged masks and retouch data are inherited from the nearer step.
//! This keeps an exposure drag from encoding or decoding the same images again.

use super::{decode, encode, EditFingerprint, EditState, LoadedSidecar, SidecarError, StoredEdits};
use serde::{Deserialize, Serialize};
use serde_json::value::{to_raw_value, RawValue};
use std::sync::Arc;

pub const MAX_HISTORY_STEPS: usize = 256;
const MAX_HISTORY_BYTES: usize = 64 * 1024 * 1024;
// Across *all* steps, before decoding even one compressed image. The
// current edit has its own budget. Use the same history budget on mobile.
const HISTORY_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Deserialize)]
struct ImageSize {
    width: u32,
    height: u32,
}

#[derive(Deserialize)]
struct Assets {
    #[serde(default)]
    mask_assets: Vec<ImageSize>,
    scene_depth: Option<super::SidecarSceneDepth>,
    #[serde(default)]
    remove_assets: Vec<ImageSize>,
}

fn reserve_images(state: &RawValue, remaining: &mut u64) -> bool {
    let Ok(assets) = serde_json::from_str::<Assets>(state.get()) else {
        return false;
    };
    let mut available = *remaining;
    let disparity = assets.scene_depth.map(|depth| depth.disparity_asset);
    let masks = assets
        .mask_assets
        .iter()
        .enumerate()
        .map(|(index, image)| (image, super::decoded_mask_bytes_per_pixel(index, disparity)));
    let patches = assets
        .remove_assets
        .iter()
        .map(|image| (image, super::REMOVE_PATCH_BYTES_PER_PIXEL));
    for (image, bytes) in masks.chain(patches) {
        let pixels = u64::from(image.width) * u64::from(image.height);
        let Some(left) = available.checked_sub(pixels.saturating_mul(bytes)) else {
            return false;
        };
        available = left;
    }
    *remaining = available;
    true
}

#[derive(Clone, Debug, Default)]
pub struct History {
    pub undo: Vec<EditState>,
    pub redo: Vec<EditState>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(transparent)]
pub struct StoredHistory(Option<Arc<RawValue>>);

impl PartialEq for StoredHistory {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_ref().map(|raw| raw.get()) == other.0.as_ref().map(|raw| raw.get())
    }
}

#[derive(Deserialize, Serialize)]
struct Archive {
    current: EditFingerprint,
    undo: Vec<Box<RawValue>>,
    redo: Vec<Box<RawValue>>,
}

#[derive(Deserialize, Serialize)]
struct Step<'a> {
    same_masks: bool,
    same_remove: bool,
    #[serde(borrow)]
    state: &'a RawValue,
}

impl History {
    /// A paste, reset or import from the library is one step. A no-op keeps redo.
    pub(super) fn after_library_edit(
        previous: Option<&LoadedSidecar>,
        next: &EditState,
    ) -> Result<Self, SidecarError> {
        let Some(previous) = previous else {
            // A first paste has no sidecar yet. Keep the starting camera look,
            // just as a reset would. No step for a rating or a bare reset.
            if next.camera_profile.is_some() || !super::edit_state_has_adjustments(next) {
                return Ok(Self::default());
            }
            return Ok(Self {
                undo: vec![super::reset_edit_state(
                    Some(next),
                    !next.camera_match.is_off(),
                )],
                redo: Vec::new(),
            });
        };
        let (mut history, incomplete) =
            previous
                .history
                .restore(&previous.edits, previous.stored, || false);
        // A batch edit has no open document in which to resolve a partial
        // recovery. Leave this photo untouched and report it to the batch.
        if incomplete {
            return Err(SidecarError::Invalid(
                "cannot replace a sidecar with unreadable history steps".to_owned(),
            ));
        }
        if previous.edits.camera_profile != next.camera_profile {
            return Ok(Self::default());
        }
        if previous.edits != *next {
            history.redo.clear();
            history.undo.insert(0, previous.edits.clone());
            history.undo.truncate(MAX_HISTORY_STEPS);
        }
        Ok(history)
    }

    pub(super) fn store(
        &self,
        current: &EditState,
        fingerprint: EditFingerprint,
        room: usize,
    ) -> (StoredHistory, bool) {
        let mut archive = Archive {
            current: fingerprint,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let mut left = room.min(MAX_HISTORY_BYTES).saturating_sub(128);
        // Alternate sides so a cap cannot evict the next redo in favour of
        // a distant undo. A missing intermediate step breaks inheritance.
        let mut sides = [
            (&self.undo, &mut archive.undo),
            (&self.redo, &mut archive.redo),
        ];
        let mut remaining = MAX_HISTORY_STEPS;
        let mut images = HISTORY_IMAGE_BYTES;
        for i in 0..self.undo.len().max(self.redo.len()).min(MAX_HISTORY_STEPS) {
            for (input, output) in &mut sides {
                if output.len() != i || remaining == 0 {
                    continue;
                }
                let Some(state) = input.get(i) else { continue };
                let previous = if i == 0 { current } else { &input[i - 1] };
                let mut after = images;
                match encode_step(state, previous, &mut after) {
                    Ok(raw) if raw.get().len() < left => {
                        images = after;
                        left -= raw.get().len() + 1;
                        remaining -= 1;
                        output.push(raw);
                    }
                    Ok(_) => {}
                    Err(error) => log::warn!("could not save history step: {error}"),
                }
            }
        }
        let kept = archive.undo.len() + archive.redo.len();
        let trimmed = kept < self.undo.len() + self.redo.len();
        if kept == 0 {
            return (StoredHistory::default(), trimmed);
        }
        match to_raw_value(&archive) {
            Ok(raw) => (StoredHistory(Some(Arc::from(raw))), trimmed),
            Err(_) => (StoredHistory::default(), true),
        }
    }
}

fn encode_step(
    state: &EditState,
    previous: &EditState,
    images: &mut u64,
) -> Result<Box<RawValue>, SidecarError> {
    let same_masks = Arc::ptr_eq(&state.masks, &previous.masks);
    let same_remove = Arc::ptr_eq(&state.remove, &previous.remove);
    let mut state = state.clone();
    if same_masks {
        state.masks = Arc::default();
        state.subject_refinement = None;
    }
    if same_remove {
        state.remove = Arc::default();
    }
    let bytes = encode(state)?;
    let invalid = |error: serde_json::Error| SidecarError::Invalid(error.to_string());
    let state: &RawValue = serde_json::from_slice(&bytes).map_err(invalid)?;
    if !reserve_images(state, images) {
        return Err(SidecarError::TooLarge(HISTORY_IMAGE_BYTES + 1));
    }
    to_raw_value(&Step {
        same_masks,
        same_remove,
        state,
    })
    .map_err(invalid)
}

impl StoredHistory {
    pub(super) fn revision(&self) -> Option<u64> {
        use std::io::Write;
        let mut hash = super::Fnv1a::new();
        hash.write_all(self.0.as_ref()?.get().as_bytes()).ok()?;
        Some(hash.finish())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// Decode only for Develop, never for a thumbnail or an export.
    /// A bad step loses only that side's unreachable suffix.
    pub fn restore(
        &self,
        current: &EditState,
        stored: StoredEdits,
        cancelled: impl Fn() -> bool,
    ) -> (History, bool) {
        let Some(raw) = &self.0 else {
            return (History::default(), false);
        };
        if raw.get().len() > MAX_HISTORY_BYTES {
            return (History::default(), true);
        }
        let Ok(archive) = serde_json::from_str::<Archive>(raw.get()) else {
            return (History::default(), true);
        };
        let count = archive.undo.len() + archive.redo.len();
        if count > MAX_HISTORY_STEPS || !stored.matches_edit(archive.current) {
            return (History::default(), true);
        }
        let mut history = History::default();
        let mut images = HISTORY_IMAGE_BYTES;
        for (input, output) in [
            (archive.undo, &mut history.undo),
            (archive.redo, &mut history.redo),
        ] {
            for raw in input {
                if cancelled() {
                    return (History::default(), false);
                }
                let Ok(step) = serde_json::from_str::<Step<'_>>(raw.get()) else {
                    break;
                };
                let mut after = images;
                if !reserve_images(step.state, &mut after) {
                    break;
                }
                let Ok(loaded) = decode(step.state.get().as_bytes()) else {
                    break;
                };
                let mut state = loaded.edits;
                if state.camera_profile != current.camera_profile {
                    break;
                }
                let previous = output.last().unwrap_or(current);
                if step.same_masks {
                    state.masks = Arc::clone(&previous.masks);
                    state
                        .subject_refinement
                        .clone_from(&previous.subject_refinement);
                }
                if step.same_remove {
                    state.remove = Arc::clone(&previous.remove);
                }
                images = after;
                output.push(state);
            }
        }
        let incomplete = history.undo.len() + history.redo.len() != count;
        (history, incomplete)
    }
}

#[cfg(test)]
mod tests {
    use crate::sidecar;

    #[test]
    fn a_broken_step_stops_only_its_side_and_cancellation_publishes_nothing() {
        let old = include_bytes!("../../../../data/formats/sidecar/history-v19.json");
        let mut file: serde_json::Value = serde_json::from_slice(old).unwrap();
        let undo = file["history"]["undo"].as_array_mut().unwrap();
        // The state beyond the gap inherits data from the missing step.
        undo.extend([serde_json::Value::Null, undo[0].clone()]);
        let photo = sidecar::decode(&serde_json::to_vec(&file).unwrap()).unwrap();
        let (cancelled, incomplete) = photo.history.restore(&photo.edits, photo.stored, || true);
        assert!(!incomplete);
        assert!(cancelled.undo.is_empty() && cancelled.redo.is_empty());

        let (steps, incomplete) = photo.history.restore(&photo.edits, photo.stored, || false);
        assert!(incomplete);
        assert_eq!((steps.undo.len(), steps.redo.len()), (1, 1));
        assert_eq!(steps.undo[0].masks, photo.edits.masks);
        assert_eq!(steps.undo[0].exposure.exposure, -0.5);
        assert_eq!(steps.redo[0].exposure.exposure, 1.5);
    }
}
