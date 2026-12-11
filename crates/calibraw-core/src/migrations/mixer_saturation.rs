//! migration: remove in v2.0.0
//!
//! Schema 7 lets negative colour mixer Saturation reach pale colours, which
//! the response of earlier files spares (`mixer_sample_from_rgb` in
//! view_transform.wgsl), globally and per mask. Negative bands from earlier
//! files keep that response. Positive bands render the same in both, so only
//! a negative band sets the flag, and an edit whose negative bands all keep
//! the old response renders the same in the readers of schema 6, which are
//! still given it (`older_readers`).

use super::older_readers::V6_SCHEMA_VERSION;
use crate::sidecar::EditState;
use std::sync::Arc;

fn lowers_saturation(values: &[f32; 8]) -> bool {
    values.iter().any(|&value| value < 0.0)
}

/// Whether `edits` lower a colour mixer band's Saturation with the response
/// of schema 7, which readers of schema 6 would render with theirs.
pub(crate) fn uses_versioned_control(edits: &EditState) -> bool {
    let photo = &edits.exposure;
    (lowers_saturation(&photo.hsl_saturation) && !photo.legacy_hsl_saturation)
        || edits.masks.masks.iter().any(|mask| {
            let a = &mask.adjustments;
            lowers_saturation(&a.hsl_saturation) && !a.legacy_hsl_saturation
        })
}

pub(crate) fn migrate(edits: &mut EditState, schema: u32) -> bool {
    let photo_lowers = lowers_saturation(&edits.exposure.hsl_saturation);
    let mask_lowers = edits
        .masks
        .masks
        .iter()
        .any(|mask| lowers_saturation(&mask.adjustments.hsl_saturation));
    if schema > V6_SCHEMA_VERSION || !(photo_lowers || mask_lowers) {
        return false;
    }
    edits.exposure.legacy_hsl_saturation = photo_lowers;
    if mask_lowers {
        for mask in &mut Arc::make_mut(&mut edits.masks).masks {
            let a = &mut mask.adjustments;
            a.legacy_hsl_saturation = lowers_saturation(&a.hsl_saturation);
        }
    }
    true
}
