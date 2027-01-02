//! Exercise the same disk reads and writes as Develop and the library.

use calibraw_core::sidecar::{
    self, KnownEdits, OpenPhoto, PhotoFile, SidecarError, SidecarStart, SnapshotChange, SnapshotId,
    SnapshotInfo,
};
use std::fs;

const OLD_HISTORY: &[u8] = include_bytes!("../../../data/formats/sidecar/history-v19.json");

#[test]
fn upgrading_then_switching_photos_keeps_both_sides_of_the_current_edit() {
    let folder = tempfile::tempdir().unwrap();
    let a = PhotoFile::original(folder.path().join("A.CR3"));
    let b = PhotoFile::original(folder.path().join("B.CR3"));
    let path = sidecar::sidecar_path_for_raw(&a);
    fs::write(&path, OLD_HISTORY).unwrap();
    let snapshot = SnapshotId::random();
    let old = sidecar::load_desktop(&a).unwrap().unwrap();
    assert!(old.migrated);
    let (before, incomplete) = old.history.restore(&old.edits, old.stored, || false);
    assert!(!incomplete);
    assert_eq!((before.undo.len(), before.redo.len()), (1, 1));
    let open = OpenPhoto {
        known: KnownEdits::new(old.stored),
        history: before.into(),
        snapshot_changes: vec![SnapshotChange::Save {
            info: SnapshotInfo {
                id: snapshot,
                name: "Before".into(),
                saved_ms: 42,
            },
            edits: Box::new(old.edits.clone()),
        }],
        ..OpenPhoto::default()
    };
    let saved = sidecar::save_desktop_with_editing_time(
        &a,
        old.edits.clone(),
        old.editing_time_ms,
        SidecarStart::Set(old.start.unwrap()),
        Some(&open),
    )
    .unwrap();
    assert!(!saved.history_trimmed && saved.kept.is_none() && saved.refused.is_empty());
    let disk: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(disk["schema_version"], sidecar::SIDECAR_SCHEMA_VERSION);

    let mut other = sidecar::default_edit_state();
    other.exposure.exposure = -2.0;
    sidecar::save_desktop(&b, other.clone()).unwrap();
    let again = sidecar::load_desktop(&a).unwrap().unwrap();
    assert!(!again.migrated);
    assert_eq!(again.edits, old.edits);
    assert_eq!(again.review, old.review);
    assert_eq!(again.editing_time_ms, old.editing_time_ms);
    assert_eq!(again.snapshots.decode(snapshot).unwrap(), old.edits);
    let (steps, incomplete) = again.history.restore(&again.edits, again.stored, || false);
    assert!(!incomplete);
    assert_eq!(steps.undo, open.history.undo);
    assert_eq!(steps.redo, open.history.redo);

    // A new library edit branches at the active step of A, leaving B alone.
    let mut next = again.edits.clone();
    next.exposure.exposure = 2.0;
    sidecar::save_desktop(&a, next).unwrap();
    let changed = sidecar::load_desktop(&a).unwrap().unwrap();
    let (steps, incomplete) = changed
        .history
        .restore(&changed.edits, changed.stored, || false);
    assert!(!incomplete && steps.redo.is_empty());
    assert_eq!(steps.undo[0], old.edits);
    assert_eq!(steps.undo[1..], open.history.undo);
    assert_eq!(changed.snapshots, again.snapshots);
    assert_eq!(sidecar::load_desktop(&b).unwrap().unwrap().edits, other);
}

#[test]
fn partial_recovery_preserves_the_original_even_without_a_revision() {
    let folder = tempfile::tempdir().unwrap();
    let photo = PhotoFile::original(folder.path().join("A.CR3"));
    let path = sidecar::sidecar_path_for_raw(&photo);
    let mut damaged: serde_json::Value = serde_json::from_slice(OLD_HISTORY).unwrap();
    damaged.as_object_mut().unwrap().remove("history_revision");
    damaged["history"]["redo"][0] = serde_json::Value::Null;
    let original = serde_json::to_vec(&damaged).unwrap();
    fs::write(&path, &original).unwrap();
    let loaded = sidecar::load_desktop(&photo).unwrap().unwrap();
    let (steps, incomplete) = loaded
        .history
        .restore(&loaded.edits, loaded.stored, || false);
    assert!(incomplete && !loaded.edited);
    assert_eq!((steps.undo.len(), steps.redo.len()), (1, 0));
    let mut edit = loaded.edits;
    edit.exposure.exposure += 1.0;
    assert!(matches!(
        sidecar::save_desktop(&photo, edit.clone()),
        Err(SidecarError::Invalid(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), original);

    let open = OpenPhoto {
        known: KnownEdits::incomplete_history(),
        history: steps.into(),
        ..OpenPhoto::default()
    };
    for first in [true, false] {
        let save = sidecar::save_desktop_with_editing_time(
            &photo,
            edit.clone(),
            loaded.editing_time_ms,
            SidecarStart::Keep,
            Some(&open),
        )
        .unwrap();
        assert_eq!(save.kept.is_some(), first);
        if let Some(copy) = save.kept {
            assert_eq!(fs::read(copy).unwrap(), original);
        }
    }
    assert_eq!(sidecar::load_desktop(&photo).unwrap().unwrap().edits, edit);
}
