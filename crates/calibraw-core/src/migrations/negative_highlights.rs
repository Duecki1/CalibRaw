//! migration: remove in v2.0.0
//!
//! Schema 9 bounds the fall of negative Highlights. Keep the original gain
//! for existing negative amounts, independently on the photo and each mask.
//! Earlier readers can still render edits that only use the original gain.

use super::older_readers::V8_SCHEMA_VERSION;
use crate::pipeline::HighlightsResponse;
use crate::sidecar::EditState;
use std::sync::Arc;

pub(crate) fn uses_versioned_control(edits: &EditState) -> bool {
    let photo = &edits.exposure;
    (photo.highlights < 0.0 && photo.highlights_response != HighlightsResponse::Original)
        || edits.masks.masks.iter().any(|mask| {
            let a = &mask.adjustments;
            a.highlights < 0.0 && a.highlights_response != HighlightsResponse::Original
        })
}

pub(crate) fn migrate(edits: &mut EditState, schema: u32) -> bool {
    if schema > V8_SCHEMA_VERSION || !uses_versioned_control(edits) {
        return false;
    }
    if edits.exposure.highlights < 0.0 {
        edits.exposure.highlights_response = HighlightsResponse::Original;
    }
    if edits
        .masks
        .masks
        .iter()
        .any(|mask| mask.adjustments.highlights < 0.0)
    {
        for mask in &mut Arc::make_mut(&mut edits.masks).masks {
            if mask.adjustments.highlights < 0.0 {
                mask.adjustments.highlights_response = HighlightsResponse::Original;
            }
        }
    }
    true
}
