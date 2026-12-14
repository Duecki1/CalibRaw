//! migration: remove in v2.0.0
//!
//! Schema 7 keeps the veil that negative Dehaze adds from thickening so fast
//! towards brighter tones that they end up darker than tones below them
//! (`haze_ordered_transmission` in haze.wgsl), globally and per mask.
//! Negative Dehaze from earlier files keeps the response that can reverse
//! them. Positive amounts render the same in both, so only a negative amount
//! sets the flag, and an edit whose negative amounts all keep the old
//! response renders the same in the readers of schema 6, which are still
//! given it (`older_readers`).

use super::older_readers::V6_SCHEMA_VERSION;
use crate::pipeline::AddedHazeResponse;
use crate::sidecar::EditState;
use std::sync::Arc;

/// Whether `edits` add haze with the response of schema 7, which readers of
/// schema 6 would render with theirs.
pub(crate) fn uses_versioned_control(edits: &EditState) -> bool {
    let photo = &edits.exposure;
    (photo.dehaze < 0.0 && photo.added_haze_response != AddedHazeResponse::Original)
        || edits.masks.masks.iter().any(|mask| {
            let a = &mask.adjustments;
            a.dehaze < 0.0 && a.added_haze_response != AddedHazeResponse::Original
        })
}

pub(crate) fn migrate(edits: &mut EditState, schema: u32) -> bool {
    let photo_adds = edits.exposure.dehaze < 0.0;
    let mask_adds = edits
        .masks
        .masks
        .iter()
        .any(|mask| mask.adjustments.dehaze < 0.0);
    if schema > V6_SCHEMA_VERSION || !(photo_adds || mask_adds) {
        return false;
    }
    if photo_adds {
        edits.exposure.added_haze_response = AddedHazeResponse::Original;
    }
    if mask_adds {
        for mask in &mut Arc::make_mut(&mut edits.masks).masks {
            let a = &mut mask.adjustments;
            if a.dehaze < 0.0 {
                a.added_haze_response = AddedHazeResponse::Original;
            }
        }
    }
    true
}
