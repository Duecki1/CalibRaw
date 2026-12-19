//! Scene depth saved by schemas 1 to 14 came from retired depth models
//! (Depth Anything V2 Small or Distill-Any-Depth Small with MoGe-2).
//!
//! migration: remove in v2.0.0
//!
//! The stored disparity, sky, legacy-XY normals and camera stay intact so old
//! edits keep rendering as they did, while `ai_masks_need_update` is set so
//! the editor offers to refresh them with DA3Metric-Large. Re-saving writes
//! schema 15, so the migration runs once per old sidecar and clearing the flag
//! after an update persists.

use super::older_readers::V14_SCHEMA_VERSION;
use crate::sidecar::EditState;

/// Marks `edits` as needing an AI update when it holds scene depth saved in
/// schema 14 or older. Returns whether the sidecar should be re-saved in the
/// current layout.
pub(crate) fn migrate(edits: &mut EditState, schema_version: u32) -> bool {
    if schema_version <= V14_SCHEMA_VERSION && edits.masks.scene_depth.is_some() {
        edits.ai_masks_need_update = true;
        true
    } else {
        false
    }
}
