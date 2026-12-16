//! migration: remove in v2.0.0
//!
//! Schema 8 widened the ordered Hue response and schema 14 stopped it from
//! pushing the colours ahead of a move. `legacy_hsl_hue` names the response,
//! independently for photo and masks: true is the original weighted bands,
//! false the narrow ordered response, "wide" the one of schemas 8 to 13.
//!
//! Left out, it means the newest response its schema knows: narrow in schemas
//! 6 and 7, wide in 8 to 13, the current one from 14. Wide edits are written
//! that way ([`leave_out_wide`]) while their schema allows it, so v1.6.1 still
//! opens them, and reading one is no reason to save it again.

use super::older_readers::{V13_SCHEMA_VERSION, V5_SCHEMA_VERSION, V7_SCHEMA_VERSION};
use crate::pipeline::MixerHueResponse;
use crate::sidecar::EditState;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::sync::Arc;

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Saved {
    Original(bool),
    Named(Name),
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Name {
    Wide,
    Local,
}

pub(crate) fn serialize<S: Serializer>(
    response: &MixerHueResponse,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match response {
        MixerHueResponse::Original => Saved::Original(true),
        MixerHueResponse::Limited => Saved::Original(false),
        MixerHueResponse::Wide => Saved::Named(Name::Wide),
        MixerHueResponse::Local => Saved::Named(Name::Local),
    }
    .serialize(serializer)
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<MixerHueResponse, D::Error> {
    Ok(match Saved::deserialize(deserializer)? {
        Saved::Original(true) => MixerHueResponse::Original,
        Saved::Original(false) => MixerHueResponse::Limited,
        Saved::Named(Name::Wide) => MixerHueResponse::Wide,
        Saved::Named(Name::Local) => MixerHueResponse::Local,
    })
}

pub(crate) fn is_local(response: &MixerHueResponse) -> bool {
    *response == MixerHueResponse::Local
}

/// Whether a Hue slider of the photo or a mask is moved and renders with
/// `response`.
pub(crate) fn uses(edits: &EditState, response: MixerHueResponse) -> bool {
    let active = |values: &[f32; 8], saved| saved == response && values.iter().any(|&v| v != 0.0);
    let photo = &edits.exposure;
    active(&photo.hsl_hue, photo.mixer_hue_response)
        || edits.masks.masks.iter().any(|mask| {
            let a = &mask.adjustments;
            active(&a.hsl_hue, a.mixer_hue_response)
        })
}

pub(crate) fn migrate(edits: &mut EditState, schema: u32) -> bool {
    // Earlier files are handled by mixer_and_shadows.
    if schema <= V5_SCHEMA_VERSION || schema > V13_SCHEMA_VERSION {
        return false;
    }
    let left_out = if schema <= V7_SCHEMA_VERSION {
        MixerHueResponse::Limited
    } else {
        MixerHueResponse::Wide
    };
    if !uses(edits, MixerHueResponse::Local) {
        return false;
    }
    let restore = |values: &[f32; 8], response: &mut MixerHueResponse| {
        if is_local(response) && values.iter().any(|&v| v != 0.0) {
            *response = left_out;
        }
    };
    let photo = &mut edits.exposure;
    restore(&photo.hsl_hue, &mut photo.mixer_hue_response);
    if !edits.masks.masks.is_empty() {
        for mask in &mut Arc::make_mut(&mut edits.masks).masks {
            let a = &mut mask.adjustments;
            restore(&a.hsl_hue, &mut a.mixer_hue_response);
        }
    }
    left_out == MixerHueResponse::Limited
}

/// Leaves the wide response out of `edits` about to be written as `schema`
/// where [`migrate`] restores it: readers of those schemas know no name for
/// it.
pub(crate) fn leave_out_wide(edits: &mut EditState, schema: u32) {
    if schema > V13_SCHEMA_VERSION {
        return;
    }
    let wide = |response: &MixerHueResponse| *response == MixerHueResponse::Wide;
    if wide(&edits.exposure.mixer_hue_response) {
        edits.exposure.mixer_hue_response = MixerHueResponse::Local;
    }
    if edits
        .masks
        .masks
        .iter()
        .any(|mask| wide(&mask.adjustments.mixer_hue_response))
    {
        for mask in &mut Arc::make_mut(&mut edits.masks).masks {
            if wide(&mask.adjustments.mixer_hue_response) {
                mask.adjustments.mixer_hue_response = MixerHueResponse::Local;
            }
        }
    }
}
