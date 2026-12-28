//! Detaching or resetting the open document before library file operations.

use super::*;
use crate::sidecar::SidecarTarget;

impl CalibRawApp {
    /// Closes the open photo when it is a version of the photo file of
    /// `photo`, for a library action on the file, and returns which version
    /// it was.
    pub(crate) fn close_open_version_of(&mut self, photo: &SidecarTarget) -> Option<SidecarTarget> {
        let open = self
            .persistence
            .sidecar_target
            .clone()
            .filter(|open| open.same_file(photo))?;
        self.detach_open_photo();
        Some(open)
    }

    /// Closes the open photo if it is `photo`, and returns whether it was.
    pub(crate) fn close_if_open(&mut self, photo: &SidecarTarget) -> bool {
        let is_open = self.photo_is_open(photo);
        if is_open {
            self.detach_open_photo();
        }
        is_open
    }

    /// Stops showing a linked folder; its files stay where they are. An open
    /// photo from it and queued ratings of its photos save first, while
    /// CalibRaw can still write there.
    pub(crate) fn unlink_android_library_folder(&mut self, key: String) {
        // How the Android bridge names a linked folder's photos.
        let photo_prefix = format!("calibraw-tree://{key}/");
        let open_photo_is_there = matches!(
            self.persistence.sidecar_target.as_ref(),
            Some(SidecarTarget::Android(photo)) if photo.raw_uri.starts_with(&photo_prefix)
        );
        if open_photo_is_there {
            self.begin_sidecar_open();
        }
        let platform = std::sync::Arc::clone(&self.platform);
        self.start_library_job(
            LibraryJob::Unlink,
            move || {
                let unlinked = platform.unlink_folder(&key);
                (key, unlinked)
            },
            |app, _, _, (key, unlinked)| {
                if let Err(error) = unlinked {
                    app.report_error(
                        ErrorKind::LinkedFolder,
                        crate::i18n::tr_fmt(
                            "Could not unlink the folder: {error}",
                            &[("error", &error)],
                        ),
                    );
                    return;
                }
                app.library.reload_linked_folders();
                if app.library.android_root() == key {
                    app.select_android_library_root(String::new());
                }
                app.library.set_status(crate::i18n::tr("Folder unlinked"));
            },
        );
    }

    /// Saves and lets go of the open photo before a library action changes its
    /// files. In the media library its edits are saved before the library job
    /// that follows starts ([`Self::start_library_job`]).
    pub(crate) fn detach_open_photo(&mut self) {
        // Also without a change to save: where the sidecar is gone, only this
        // photo still has its snapshots, and the action would not find them.
        if !self.snapshots().is_empty() {
            self.commit_edit_history_now();
            self.queue_current_sidecar_save(true);
        }
        if self.caps().has_folders() {
            self.detach_current_sidecar_target_for_library_action();
        } else {
            self.begin_sidecar_open();
        }
    }

    fn detach_current_sidecar_target_for_library_action(&mut self) {
        self.flush_sidecar_on_exit();
        let detached_generation = self.persistence.document_generation;
        self.persistence.document_generation = self.persistence.document_generation.wrapping_add(1);
        self.persistence.sidecar_target = None;
        self.persistence.sidecar_saved_revision = None;
        self.persistence.sidecar_failed_revision = None;
        self.persistence.sidecar_autosave_deadline = None;
        self.persistence
            .sidecar_pending
            .retain(|request| request.generation != detached_generation);
    }
}
