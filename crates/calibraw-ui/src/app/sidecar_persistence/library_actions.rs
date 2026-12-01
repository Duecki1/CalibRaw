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

    pub(crate) fn detach_current_android_document_for_library_action(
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
        if !is_current {
            return false;
        }
        self.detach_current_sidecar_target_for_library_action()
    }

    /// Stops showing a linked folder; its files stay where they are. An open
    /// photo from it saves first, while CalibRaw can still write there.
    pub(crate) fn unlink_android_library_folder(&mut self, key: &str) {
        // How the Android bridge names a linked folder's photos.
        let photo_prefix = format!("calibraw-tree://{key}/");
        let open_photo_is_there = matches!(
            self.persistence.sidecar_target.as_ref(),
            Some(crate::sidecar::SidecarTarget::Android { raw_uri, .. })
                if raw_uri.starts_with(&photo_prefix)
        );
        if open_photo_is_there {
            self.detach_current_sidecar_target_for_library_action();
        }
        // Queued ratings of its photos still need to reach their sidecars.
        self.settle_library_review_saves();
        if let Err(error) = self.platform.unlink_folder(key) {
            self.report_error(
                ErrorKind::LinkedFolder,
                crate::i18n::tr_fmt("Could not unlink the folder: {error}", &[("error", &error)]),
            );
            return;
        }
        self.library.reload_linked_folders();
        if self.library.android_root() == key {
            self.select_android_library_root(String::new());
        }
    }

    pub(crate) fn detach_for_adjustment_reset(&mut self) {
        if self.caps().has_folders() {
            self.detach_current_sidecar_target_for_library_action();
        } else {
            self.begin_sidecar_open();
        }
    }

    pub(crate) fn rename_android_library_item(
        &mut self,
        raw_uri: &str,
        display_name: &str,
        requested_name: &str,
    ) -> Result<String, String> {
        let was_current =
            self.detach_current_android_document_for_library_action(raw_uri, display_name);
        let result = self
            .platform
            .rename_library_document(raw_uri, display_name, requested_name);
        match result {
            Ok(renamed_uri) => {
                if was_current {
                    self.open_android_library_document(&renamed_uri, requested_name);
                }
                Ok(renamed_uri)
            }
            Err(error) => {
                if was_current {
                    self.open_android_library_document(raw_uri, display_name);
                }
                Err(error)
            }
        }
    }

    pub(crate) fn delete_android_library_item(
        &mut self,
        raw_uri: &str,
        display_name: &str,
    ) -> Result<(), String> {
        let was_current =
            self.detach_current_android_document_for_library_action(raw_uri, display_name);
        let result = self.platform.delete_library_document(raw_uri, display_name);
        if result.is_err() && was_current {
            self.open_android_library_document(raw_uri, display_name);
        }
        result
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
