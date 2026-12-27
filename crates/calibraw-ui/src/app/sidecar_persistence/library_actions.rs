//! Detaching or resetting the open document before library file operations.

use super::*;

impl CalibRawApp {
    pub(crate) fn detach_current_file_for_library_action(
        &mut self,
        raw_path: &std::path::Path,
    ) -> bool {
        if self.develop.current_path.as_deref() != Some(raw_path) {
            return false;
        }
        self.detach_current_sidecar_target_for_library_action()
    }

    /// Closes the open photo if it is the media-library one `raw_uri` names,
    /// and returns whether it was. Its edits are saved before the library job
    /// that follows starts ([`Self::start_library_job`]).
    pub(crate) fn close_android_document_for_library_job(
        &mut self,
        raw_uri: &str,
        display_name: &str,
    ) -> bool {
        let is_current = matches!(
            self.persistence.sidecar_target.as_ref(),
            Some(crate::sidecar::SidecarTarget::Android {
                raw_uri: current_uri,
                display_name: current_name,
            }) if current_uri == raw_uri && current_name == display_name
        );
        if is_current {
            self.begin_sidecar_open();
        }
        is_current
    }

    /// Stops showing a linked folder; its files stay where they are. An open
    /// photo from it and queued ratings of its photos save first, while
    /// CalibRaw can still write there.
    pub(crate) fn unlink_android_library_folder(&mut self, key: String) {
        // How the Android bridge names a linked folder's photos.
        let photo_prefix = format!("calibraw-tree://{key}/");
        let open_photo_is_there = matches!(
            self.persistence.sidecar_target.as_ref(),
            Some(crate::sidecar::SidecarTarget::Android { raw_uri, .. })
                if raw_uri.starts_with(&photo_prefix)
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

    pub(crate) fn detach_for_adjustment_reset(&mut self) {
        if self.caps().has_folders() {
            self.detach_current_sidecar_target_for_library_action();
        } else {
            self.begin_sidecar_open();
        }
    }

    pub(in crate::app) fn detach_current_sidecar_target_for_library_action(&mut self) -> bool {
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
        true
    }
}
