//! migration: remove in v2.0.0
//!
//! Schema 9 preserves bright surfaces when adding haze. Older readers use
//! `legacy_dehaze` for the two earlier responses. An explicit false keeps
//! ordered transmission even in a schema 9 edit with a mix of responses.

use super::older_readers::{V6_SCHEMA_VERSION, V8_SCHEMA_VERSION};
use crate::pipeline::AddedHazeResponse;
use crate::sidecar::EditState;
use serde::{Deserialize, Deserializer, Serializer};
use std::sync::Arc;

pub(crate) fn serialize<S: Serializer>(
    value: &AddedHazeResponse,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_bool(*value == AddedHazeResponse::Original)
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<AddedHazeResponse, D::Error> {
    Ok(if bool::deserialize(deserializer)? {
        AddedHazeResponse::Original
    } else {
        AddedHazeResponse::Ordered
    })
}

pub(crate) fn is_protected(value: &AddedHazeResponse) -> bool {
    *value == AddedHazeResponse::Protected
}

pub(crate) fn uses_versioned_control(edits: &EditState) -> bool {
    let photo = &edits.exposure;
    (photo.dehaze < 0.0 && is_protected(&photo.added_haze_response))
        || edits.masks.masks.iter().any(|mask| {
            let a = &mask.adjustments;
            a.dehaze < 0.0 && is_protected(&a.added_haze_response)
        })
}

pub(crate) fn migrate(edits: &mut EditState, schema: u32) -> bool {
    if schema <= V6_SCHEMA_VERSION || schema > V8_SCHEMA_VERSION || !uses_versioned_control(edits) {
        return false;
    }
    let photo = &mut edits.exposure;
    if photo.dehaze < 0.0 && is_protected(&photo.added_haze_response) {
        photo.added_haze_response = AddedHazeResponse::Ordered;
    }
    if edits
        .masks
        .masks
        .iter()
        .any(|mask| mask.adjustments.dehaze < 0.0)
    {
        for mask in &mut Arc::make_mut(&mut edits.masks).masks {
            let a = &mut mask.adjustments;
            if a.dehaze < 0.0 && is_protected(&a.added_haze_response) {
                a.added_haze_response = AddedHazeResponse::Ordered;
            }
        }
    }
    true
}
