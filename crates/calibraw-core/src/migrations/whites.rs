//! migration: remove in v2.0.0
//!
//! Schema 10 confines Whites to the bright end of the range. Preserve the
//! broad response only where a photo or mask already used the control.

use super::older_readers::V9_SCHEMA_VERSION;
use crate::sidecar::EditState;
use std::sync::Arc;

pub(crate) fn uses_versioned_control(edits: &EditState) -> bool {
    let photo = &edits.exposure;
    (photo.whites != 0.0 && !photo.legacy_whites)
        || edits.masks.masks.iter().any(|mask| {
            let a = &mask.adjustments;
            a.whites != 0.0 && !a.legacy_whites
        })
}

pub(crate) fn migrate(edits: &mut EditState, schema: u32) -> bool {
    if schema > V9_SCHEMA_VERSION || !uses_versioned_control(edits) {
        return false;
    }
    if edits.exposure.whites != 0.0 {
        edits.exposure.legacy_whites = true;
    }
    if edits.masks.masks.iter().any(|mask| {
        let a = &mask.adjustments;
        a.whites != 0.0 && !a.legacy_whites
    }) {
        for mask in &mut Arc::make_mut(&mut edits.masks).masks {
            if mask.adjustments.whites != 0.0 {
                mask.adjustments.legacy_whites = true;
            }
        }
    }
    true
}
