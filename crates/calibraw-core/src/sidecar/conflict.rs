//! Edits saved over an open photo's by someone else: another device through a
//! synced folder, or another CalibRaw window.
//!
//! An open photo is edited in memory from what its sidecar held when it was
//! opened, and each save replaces the whole sidecar. A save therefore checks
//! first that the sidecar still holds the edits the photo's own edits grew
//! from ([`KnownEdits`]). When it holds others, they are copied to
//! `<photo>.conflict-<16 hexadecimal digits>.calibraw` beside it, and only
//! then replaced, so neither version is lost. The copy is an ordinary sidecar
//! that can be imported onto its photo.

use super::virtual_copy::without_copy_marker;
use super::*;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Between a photo's name and the 16 hexadecimal digits of a kept copy.
const CONFLICT_MARKER: &str = ".conflict-";

/// Which edits a sidecar holds, as far as its header tells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoredEdits {
    /// There is no sidecar, or it could not be read.
    #[default]
    None,
    /// A sidecar written before edit fingerprints. Two of them cannot be told
    /// apart.
    Unrecorded,
    Recorded(EditFingerprint),
    WithHistory(EditFingerprint, u64),
}

impl StoredEdits {
    /// What a sidecar whose header has `edit_fingerprint` holds.
    pub(super) fn in_sidecar(edit: Option<EditFingerprint>, history: Option<u64>) -> Self {
        match (edit, history) {
            (Some(edit), Some(revision)) => Self::WithHistory(edit, revision),
            (Some(edit), None) => Self::Recorded(edit),
            (None, _) => Self::Unrecorded,
        }
    }

    pub(super) fn matches_edit(self, edit: EditFingerprint) -> bool {
        matches!(self, Self::Recorded(value) | Self::WithHistory(value, _) if value == edit)
    }
}

/// The edits the open photo's sidecar held when it was last read or written
/// for it. Clones share the value: every save of the photo carries one, so a
/// save knows what the one before it wrote.
#[derive(Clone, Debug)]
pub struct KnownEdits(Arc<Mutex<SaveOrigin>>);

#[derive(Clone, Copy, Debug)]
enum SaveOrigin {
    Known(StoredEdits),
    IncompleteHistory,
}

impl Default for KnownEdits {
    fn default() -> Self {
        Self::new(StoredEdits::None)
    }
}

impl KnownEdits {
    pub fn new(stored: StoredEdits) -> Self {
        Self(Arc::new(Mutex::new(SaveOrigin::Known(stored))))
    }

    /// Even a photo at its start with no recorded history revision may have
    /// steps that could not be read. Keep the original on the first save.
    pub fn incomplete_history() -> Self {
        Self(Arc::new(Mutex::new(SaveOrigin::IncompleteHistory)))
    }

    /// Records that a save of the photo wrote `edits`.
    pub fn wrote(&self, edits: StoredEdits) {
        *self.origin() = SaveOrigin::Known(edits);
    }

    /// Whether replacing the sidecar `found` with `edits` would lose edits
    /// saved since by someone else. A sidecar at its photo's start, such as
    /// one a rating made, holds none.
    pub fn would_lose(&self, found: &SidecarMetadata, edits: StoredEdits) -> bool {
        let SaveOrigin::Known(known) = *self.origin() else {
            return found.stored != StoredEdits::None;
        };
        (found.edited || matches!(found.stored, StoredEdits::WithHistory(..)))
            && found.stored != known
            && found.stored != edits
    }

    fn origin(&self) -> MutexGuard<'_, SaveOrigin> {
        // The value is replaced whole, so a poisoned lock is usable.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the copy that keeps the sidecar `bytes` adds to its photo's name. The
/// same bytes get the same name, so keeping them twice leaves one copy.
pub fn conflict_copy_suffix(bytes: &[u8]) -> String {
    let mut hasher = Fnv1a::new();
    // Hashing a slice never fails.
    let _ = hasher.write_all(bytes);
    format!("{CONFLICT_MARKER}{:016x}{SIDECAR_SUFFIX}", hasher.finish())
}

/// The name of the photo the sidecar called `file_name` belongs to; a kept
/// copy and a virtual copy belong to the photo they were made for.
pub(super) fn photo_name_of_sidecar(file_name: &str) -> &str {
    let name = file_name.strip_suffix(SIDECAR_SUFFIX).unwrap_or(file_name);
    let name = match name.rsplit_once(CONFLICT_MARKER) {
        Some((photo, digits))
            if digits.len() == 16 && digits.bytes().all(|digit| digit.is_ascii_hexdigit()) =>
        {
            photo
        }
        _ => name,
    };
    without_copy_marker(name)
}
