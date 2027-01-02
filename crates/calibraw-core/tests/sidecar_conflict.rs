//! Two devices edit one photo through a synced folder: a save of an open
//! photo keeps edits that were saved over the ones it was opened with.

use calibraw_core::sidecar::package::EditPackage;
use calibraw_core::sidecar::{
    self, EditFingerprint, EditState, KnownEdits, OpenPhoto, PhotoFile, PhotoReview, SavedSidecar,
    SidecarStart, StoredEdits,
};
use std::fs;
use std::path::{Path, PathBuf};

fn edits(exposure: f32) -> EditState {
    let mut edits = sidecar::default_edit_state();
    edits.exposure.exposure = exposure;
    edits
}

fn save(photo: &PhotoFile, exposure: f32, open: Option<&OpenPhoto>) -> SavedSidecar {
    let start = SidecarStart::Set(EditFingerprint::of_defaults().unwrap());
    sidecar::save_desktop_with_editing_time(photo, edits(exposure), 0, start, open).unwrap()
}

/// Opens the photo: its exposure and what its saves then know.
fn open(photo: &PhotoFile) -> (f32, OpenPhoto) {
    let (exposure, stored) = match sidecar::load_desktop(photo).unwrap() {
        Some(loaded) => (loaded.edits.exposure.exposure, loaded.stored),
        None => (0.0, StoredEdits::None),
    };
    let open = OpenPhoto {
        known: KnownEdits::new(stored),
        ..OpenPhoto::default()
    };
    (exposure, open)
}

fn kept_copies(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().contains(".conflict-"))
        .collect()
}

/// Two windows can arrive at the same active edit by different paths.
/// Replacing one of those histories must keep the other's redo steps.
#[test]
fn concurrent_histories_at_the_same_edit() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("history-conflict");
    fs::create_dir_all(&folder).unwrap();
    let a = PhotoFile::original(folder.join("A.CR3"));
    let b = PhotoFile::original(folder.join("B.CR3"));
    let (_, mut here) = open(&a);
    here.history = sidecar::History {
        undo: vec![edits(0.5), edits(0.0)],
        redo: vec![edits(1.5), edits(2.0)],
    }
    .into();
    save(&a, 1.0, Some(&here));
    save(&b, -1.0, None);
    let loaded = sidecar::load_desktop(&a).unwrap().unwrap();
    let (steps, incomplete) = loaded
        .history
        .restore(&loaded.edits, loaded.stored, || false);
    assert!(!incomplete);
    assert_eq!(steps.undo, here.history.undo);
    assert_eq!(steps.redo, here.history.redo);
    assert_eq!(open(&b).0, -1.0);
    let (_, mut there) = open(&a);
    there.history = sidecar::History {
        undo: vec![edits(-1.0)],
        redo: vec![edits(3.0)],
    }
    .into();
    assert!(save(&a, 1.0, Some(&there)).kept.is_none());
    let kept = save(&a, 1.0, Some(&here)).kept.unwrap();
    let copy = EditPackage::read_path(Path::new(&kept))
        .unwrap()
        .into_sidecar();
    let (steps, incomplete) = copy.history.restore(&copy.edits, copy.stored, || false);
    assert!(!incomplete);
    assert_eq!(steps.redo, there.history.redo);
    assert!(save(&a, 1.0, Some(&here)).kept.is_none());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn saving_an_open_photo_keeps_edits_saved_over_it() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sidecar-conflict");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let photo = PhotoFile::original(folder.join("IMG_0001.CR3"));

    // Its own saves, a rating and a sidecar without edits are no conflict.
    let (_, here) = open(&photo);
    sidecar::save_photo_review(
        &photo,
        PhotoReview {
            rating: 3,
            ..PhotoReview::default()
        },
    )
    .unwrap();
    assert!(save(&photo, 0.5, Some(&here)).kept.is_none());
    assert!(save(&photo, 1.0, Some(&here)).kept.is_none());

    // Another device opens the photo, edits it and saves.
    let (seen, there) = open(&photo);
    assert_eq!(seen, 1.0);
    assert!(save(&photo, -2.0, Some(&there)).kept.is_none());

    // Saving the same edits here loses nothing; saving others keeps theirs.
    assert!(save(&photo, -2.0, Some(&here)).kept.is_none());
    save(&photo, -3.0, Some(&there));
    let kept = save(&photo, 1.5, Some(&here)).kept.expect("a kept copy");
    assert_eq!(open(&photo).0, 1.5);
    assert_eq!(kept_copies(&folder), [PathBuf::from(&kept)]);
    let copy = EditPackage::read_path(Path::new(&kept)).unwrap();
    assert!(copy.photo().matches("IMG_0001.CR3", None));
    assert_eq!(copy.sidecar().edits.exposure.exposure, -3.0);
    assert_eq!(copy.sidecar().review.rating, 3);

    // The save after it knows what it wrote, so it keeps no second copy.
    assert!(save(&photo, 1.75, Some(&here)).kept.is_none());
    assert_eq!(kept_copies(&folder).len(), 1);

    // When the other edits cannot be kept, they are not replaced either.
    save(&photo, -4.0, Some(&there));
    let theirs = fs::read(sidecar::sidecar_path_for_raw(&photo)).unwrap();
    let blocked = folder.join(format!(
        "IMG_0001.CR3{}",
        sidecar::conflict_copy_suffix(&theirs)
    ));
    fs::create_dir_all(blocked.join("in the way")).unwrap();
    let start = SidecarStart::Set(EditFingerprint::of_defaults().unwrap());
    sidecar::save_desktop_with_editing_time(&photo, edits(2.0), 0, start, Some(&here))
        .expect_err("the copy could not be written");
    assert_eq!(open(&photo).0, -4.0);

    fs::remove_dir_all(&folder).unwrap();
}
