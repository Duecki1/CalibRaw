//! migration: remove in v2.0.0
//!
//! Schema 6 versions Shadows and the mixer's Hue independently, globally and
//! per mask. Active controls from earlier files keep their original response.
//! At zero either response renders identically, so a fresh adjustment uses
//! the new curve. Group resets also return to the new response.

use super::older_readers::V5_SCHEMA_VERSION;
use crate::pipeline::MixerHueResponse;
use crate::sidecar::EditState;
use std::sync::Arc;

fn active_hue(values: &[f32; 8]) -> bool {
    values.iter().any(|&value| value != 0.0)
}

fn original_hue(values: &[f32; 8]) -> MixerHueResponse {
    if active_hue(values) {
        MixerHueResponse::Original
    } else {
        MixerHueResponse::default()
    }
}

/// Whether readers of schema 6 know `response` by name.
fn before_wide(response: MixerHueResponse) -> bool {
    matches!(
        response,
        MixerHueResponse::Original | MixerHueResponse::Limited
    )
}

/// Older readers can still open files that do not use either control.
pub(crate) fn uses_versioned_controls(edits: &EditState) -> bool {
    let photo = &edits.exposure;
    photo.shadows != 0.0
        || active_hue(&photo.hsl_hue)
        || photo.legacy_shadows
        || before_wide(photo.mixer_hue_response)
        || edits.masks.masks.iter().any(|mask| {
            let a = &mask.adjustments;
            a.shadows != 0.0
                || active_hue(&a.hsl_hue)
                || a.legacy_shadows
                || before_wide(a.mixer_hue_response)
        })
}

pub(crate) fn migrate(edits: &mut EditState, schema: u32) -> bool {
    if schema > V5_SCHEMA_VERSION || !uses_versioned_controls(edits) {
        return false;
    }
    let photo = &mut edits.exposure;
    photo.legacy_shadows = photo.shadows != 0.0;
    photo.mixer_hue_response = original_hue(&photo.hsl_hue);
    for mask in &mut Arc::make_mut(&mut edits.masks).masks {
        let a = &mut mask.adjustments;
        a.legacy_shadows = a.shadows != 0.0;
        a.mixer_hue_response = original_hue(&a.hsl_hue);
    }
    true
}
