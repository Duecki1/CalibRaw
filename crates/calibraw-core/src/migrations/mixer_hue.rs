//! migration: remove in v2.0.0
//!
//! Schema 8 widens the ordered Hue response. Keep the existing
//! `legacy_hsl_hue` field readable by schema 6. True means the original
//! weighted bands, false the narrow ordered response. Schema 6 and 7
//! omitted false, so recover it for active bands on load. In schema 8
//! omission selects the wide response, independently for photo and masks.

use super::older_readers::{V5_SCHEMA_VERSION, V7_SCHEMA_VERSION};
use crate::pipeline::MixerHueResponse;
use crate::sidecar::EditState;
use serde::{Deserialize, Deserializer, Serializer};
use std::sync::Arc;

pub(crate) fn serialize<S: Serializer>(
    response: &MixerHueResponse,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_bool(*response == MixerHueResponse::Original)
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<MixerHueResponse, D::Error> {
    Ok(if bool::deserialize(deserializer)? {
        MixerHueResponse::Original
    } else {
        MixerHueResponse::Limited
    })
}

pub(crate) fn is_wide(response: &MixerHueResponse) -> bool {
    *response == MixerHueResponse::Wide
}

fn uses_wide(values: &[f32; 8], response: MixerHueResponse) -> bool {
    is_wide(&response) && values.iter().any(|&v| v != 0.0)
}

pub(crate) fn uses_versioned_control(edits: &EditState) -> bool {
    let photo = &edits.exposure;
    uses_wide(&photo.hsl_hue, photo.mixer_hue_response)
        || edits.masks.masks.iter().any(|mask| {
            let a = &mask.adjustments;
            uses_wide(&a.hsl_hue, a.mixer_hue_response)
        })
}

pub(crate) fn migrate(edits: &mut EditState, schema: u32) -> bool {
    // Earlier files are handled by mixer_and_shadows.
    if schema <= V5_SCHEMA_VERSION || schema > V7_SCHEMA_VERSION {
        return false;
    }
    let photo = &mut edits.exposure;
    let global = uses_wide(&photo.hsl_hue, photo.mixer_hue_response);
    if global {
        photo.mixer_hue_response = MixerHueResponse::Limited;
    }
    let local = edits.masks.masks.iter().any(|mask| {
        let a = &mask.adjustments;
        uses_wide(&a.hsl_hue, a.mixer_hue_response)
    });
    if local {
        for mask in &mut Arc::make_mut(&mut edits.masks).masks {
            let a = &mut mask.adjustments;
            if uses_wide(&a.hsl_hue, a.mixer_hue_response) {
                a.mixer_hue_response = MixerHueResponse::Limited;
            }
        }
    }
    global || local
}
