//! migration: remove in v2.0.0
//!
//! The fork at c41a8c06 used schema 19 for history before upstream used
//! that number for curves and graphics. Only the fork wrote `history`.
//! The stacks and their edit fingerprint are already in the current layout.
//! Leave the original fingerprint in place until the ordinary save re-anchors
//! the steps to the migrated edit. Never hydrate stacks on a metadata read.

use super::older_readers::V19_SCHEMA_VERSION;

pub(crate) fn needs_rewrite(schema: u32, has_history: bool) -> bool {
    schema == V19_SCHEMA_VERSION && has_history
}
