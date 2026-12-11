//! migration: remove in v2.0.0
//!
//! Schema 7 widens the Color Grading wheels' Luminance transitions where a
//! strong setting would make a darker tone brighter than a lighter one
//! (`color_grade_luminance_width` in view_transform.wgsl), globally and per
//! mask. Luminance from earlier files keeps the response that can reverse
//! tones. An edit whose wheel Luminance all keeps it renders the same in the
//! readers of schema 6, which are still given it (`older_readers`).

use super::older_readers::V6_SCHEMA_VERSION;
use crate::pipeline::ColorGrading;
use crate::sidecar::EditState;
use std::sync::Arc;

fn moves_luminance(grading: &ColorGrading) -> bool {
    [
        grading.shadows,
        grading.midtones,
        grading.highlights,
        grading.global,
    ]
    .iter()
    .any(|wheel| wheel.luminance != 0.0)
}

/// Whether `edits` grade Luminance with the response of schema 7, which
/// readers of schema 6 would render with theirs.
pub(crate) fn uses_versioned_control(edits: &EditState) -> bool {
    let versioned = |grading: &ColorGrading| moves_luminance(grading) && !grading.legacy_luminance;
    versioned(&edits.exposure.color_grading)
        || edits
            .masks
            .masks
            .iter()
            .any(|mask| versioned(&mask.adjustments.color_grading))
}

pub(crate) fn migrate(edits: &mut EditState, schema: u32) -> bool {
    let photo_moves = moves_luminance(&edits.exposure.color_grading);
    let mask_moves = edits
        .masks
        .masks
        .iter()
        .any(|mask| moves_luminance(&mask.adjustments.color_grading));
    if schema > V6_SCHEMA_VERSION || !(photo_moves || mask_moves) {
        return false;
    }
    edits.exposure.color_grading.legacy_luminance = photo_moves;
    if mask_moves {
        for mask in &mut Arc::make_mut(&mut edits.masks).masks {
            let grading = &mut mask.adjustments.color_grading;
            grading.legacy_luminance = moves_luminance(grading);
        }
    }
    true
}
