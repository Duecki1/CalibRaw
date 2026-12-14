//! migration: remove in v2.0.0
//!
//! Schema 12 limits the reach of Highlights at middle grey. The old
//! boolean remains readable in both directions. An explicit false keeps
//! the schema 9 broad response even in a file with mixed responses.

use super::older_readers::V11_SCHEMA_VERSION;
use crate::pipeline::HighlightsResponse;
use crate::sidecar::EditState;
use serde::{Deserialize, Deserializer, Serializer};
use std::sync::Arc;

pub(crate) fn serialize<S: Serializer>(
    value: &HighlightsResponse,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_bool(*value == HighlightsResponse::Original)
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<HighlightsResponse, D::Error> {
    Ok(if bool::deserialize(deserializer)? {
        HighlightsResponse::Original
    } else {
        HighlightsResponse::Broad
    })
}

pub(crate) fn is_protected(value: &HighlightsResponse) -> bool {
    *value == HighlightsResponse::Protected
}

fn uses_protected(amount: f32, response: HighlightsResponse) -> bool {
    amount != 0.0 && response == HighlightsResponse::Protected
}

pub(crate) fn uses_versioned_control(edits: &EditState) -> bool {
    let photo = &edits.exposure;
    uses_protected(photo.highlights, photo.highlights_response)
        || edits.masks.masks.iter().any(|mask| {
            let a = &mask.adjustments;
            uses_protected(a.highlights, a.highlights_response)
        })
}

pub(crate) fn migrate(edits: &mut EditState, schema: u32) -> bool {
    if schema > V11_SCHEMA_VERSION {
        return false;
    }
    let photo = &mut edits.exposure;
    let global = uses_protected(photo.highlights, photo.highlights_response);
    if global {
        photo.highlights_response = HighlightsResponse::Broad;
    }
    let local = edits.masks.masks.iter().any(|mask| {
        let a = &mask.adjustments;
        uses_protected(a.highlights, a.highlights_response)
    });
    if local {
        for mask in &mut Arc::make_mut(&mut edits.masks).masks {
            let a = &mut mask.adjustments;
            if uses_protected(a.highlights, a.highlights_response) {
                a.highlights_response = HighlightsResponse::Broad;
            }
        }
    }
    global || local
}
