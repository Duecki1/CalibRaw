use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::ProfileToneCurve;

impl CalibRawApp {
    /// Renders the open photo with its camera profile's tone curve applied or
    /// ignored, as a change of the edit. The canonical rendering keeps the
    /// choice (`ExposureParams::source_reference`), so the masks drawn from
    /// it are out of date and a fitted Camera match look is fitted again; a
    /// pending one fits the choice when it runs.
    pub(crate) fn set_profile_tone_curve(&mut self, choice: ProfileToneCurve) {
        if self.develop.exposure.profile_tone_curve == choice {
            return;
        }
        self.develop.exposure.profile_tone_curve = choice;
        self.note_mask_source_changed();
        if self.develop.camera_match.look().is_some() {
            let state = self.develop.camera_match.clone().awaiting_refit();
            self.install_camera_match(state);
        }
        self.mark_pipeline_dirty();
    }

    /// Tells the user once per scan of the profile folder when it holds more DCP profiles
    /// than the index keeps, so that profiles for their camera may be missing.
    pub(super) fn report_camera_profile_limit(&mut self) {
        let limit = self
            .preferences
            .camera_profile_folder
            .as_deref()
            .and_then(crate::pipeline::take_dcp_profile_limit_notice);
        if let Some(limit) = limit {
            self.report_error(
                ErrorKind::CameraProfile,
                tr_fmt(
                    "The camera profile folder holds more than {limit} DCP profiles, so some \
                     are not listed. Choose a smaller folder, such as the CameraProfiles \
                     folder inside it.",
                    &[("limit", &limit)],
                ),
            );
        }
    }

    /// Asks for a DCP profile folder: a native folder dialog, or the
    /// platform's picker, which copies the folder into app storage.
    pub(crate) fn choose_camera_profile_folder(&mut self) {
        if self.caps().has_folders() {
            self.choose_desktop_camera_profile_folder();
        } else {
            self.import_camera_profile_folder();
        }
    }

    fn choose_desktop_camera_profile_folder(&mut self) {
        if self.ui.desktop_picker_receiver.is_some() {
            return;
        }
        let mut dialog = crate::platform::FileDialog::new();
        if let Some(folder) = &self.preferences.camera_profile_folder {
            dialog = dialog.set_directory(folder);
        }
        self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
            crate::app::DesktopPickerEvent::CameraProfileFolder(dialog.pick_folder_on_worker())
        }));
    }

    pub(in crate::app) fn apply_camera_profile_folder(&mut self, folder: PathBuf) {
        crate::pipeline::invalidate_dcp_profile_index();
        self.preferences.camera_profile_folder_label = folder
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned);
        self.preferences.camera_profile_folder = Some(folder);
        self.preferences.camera_profile_auto_detect = false;
        self.preferences.last_camera_profile = None;
        self.clear_decoded_raws();
        self.persist_performance_settings();
        self.announce(
            tr("Camera profile folder updated. Reopen the RAW to apply the new profile selection.")
                .to_owned(),
        );
    }

    fn import_camera_profile_folder(&mut self) {
        if self.android.picker_pending {
            self.announce(tr("Finish the current Android file picker first.").to_owned());
            return;
        }
        match self.platform.open_camera_profile_folder() {
            Ok(()) => {
                self.android.picker_pending = true;
                self.android.camera_profile_folder_importing_label = None;
                self.ui.notice = None;
                self.ui.status = tr("Choose a CameraProfiles folder…").to_owned();
            }
            Err(error) => self.report_error(ErrorKind::CameraProfile, error),
        }
    }

    pub(crate) fn clear_camera_profile_folder(&mut self) {
        let previous_folder = self.preferences.camera_profile_folder.take();
        if previous_folder.is_some() || self.preferences.camera_profile_auto_detect {
            crate::pipeline::invalidate_dcp_profile_index();
            self.preferences.camera_profile_folder_label = None;
            self.preferences.camera_profile_auto_detect = false;
            self.preferences.last_camera_profile = None;
            self.clear_decoded_raws();
            // Imported profiles are app-storage copies; forget the picker
            // location and delete the copy.
            let imported = self.caps().has_media_library();
            if imported {
                if let Err(error) = self.platform.clear_camera_profile_folder_picker_location() {
                    log::warn!("{error}");
                }
            }
            if self.persist_performance_settings() && imported {
                if let Some(previous_folder) = previous_folder {
                    if let Err(error) = self.platform.remove_camera_profile_mirror(&previous_folder)
                    {
                        log::warn!("{error}");
                    }
                }
            }
            self.announce(
                tr("Camera profile folder cleared. Reopen the RAW to apply the new profile selection.")
                    .to_owned(),
            );
        }
    }

    pub(crate) fn auto_detect_camera_profile_folder(&mut self) {
        crate::pipeline::invalidate_dcp_profile_index();
        self.preferences.camera_profile_auto_detect = true;
        match crate::platform::detected_camera_profile_folder() {
            Some(folder) => {
                self.preferences.camera_profile_folder = Some(folder.clone());
                self.preferences.camera_profile_folder_label =
                    Some(tr("DCP profiles (auto-detected)").to_owned());
                self.preferences.last_camera_profile = None;
                self.clear_decoded_raws();
                self.persist_performance_settings();
                self.announce(tr_fmt(
                    "Using DCP profiles from {folder}. Reopen the RAW to apply them.",
                    &[("folder", &folder.display())],
                ));
            }
            None => {
                self.preferences.camera_profile_folder = None;
                self.preferences.camera_profile_folder_label = None;
                self.preferences.last_camera_profile = None;
                self.clear_decoded_raws();
                self.persist_performance_settings();
                self.announce(
                    tr("No DCP profile folder was found in the standard locations.").to_owned(),
                );
            }
        }
    }

    pub(crate) fn set_camera_profile_mode(&mut self, mode: CameraProfileMode) {
        if self.preferences.camera_profile_mode == mode {
            return;
        }
        self.preferences.camera_profile_mode = mode;
        self.clear_decoded_raws();
        self.persist_performance_settings();
        self.announce(
            tr("RAW color profile mode changed. Reopen the RAW to apply the new profile selection.")
                .to_owned(),
        );
    }

    /// Whether the open photo can be opened again with another camera profile
    /// now; says what to wait for when it cannot.
    pub(in crate::app) fn can_change_camera_profile(&mut self) -> bool {
        if self.android_foreground_task_active() {
            self.announce(
                tr("Wait for the current foreground operation to finish before changing camera profile.")
                    .to_owned(),
            );
            self.egui_ctx.request_repaint();
            return false;
        }
        if self.develop.running_load.is_some() {
            self.announce(
                tr("Wait for the current RAW load to finish before changing camera profile.")
                    .to_owned(),
            );
            return false;
        }
        true
    }

    /// Whether the open photo can use `choice`: a DCP is one of those found
    /// for its camera.
    pub(in crate::app) fn camera_profile_available(&self, choice: &CameraProfileChoice) -> bool {
        !matches!(choice, CameraProfileChoice::Dcp(_))
            || self.develop.loaded_raw.as_ref().is_some_and(|raw| {
                raw.available_camera_profiles
                    .iter()
                    .any(|candidate| candidate.choice == *choice)
            })
    }

    pub(crate) fn select_camera_profile_for_current(
        &mut self,
        selection: CameraProfileChoice,
        frame: &eframe::Frame,
    ) {
        if !self.can_change_camera_profile() {
            return;
        }
        if self.develop.selected_camera_profile == selection {
            return;
        }
        let Some(sidecar_target) = self.persistence.sidecar_target.clone() else {
            self.announce(tr("Open a RAW before choosing a camera profile.").to_owned());
            return;
        };
        if !self.camera_profile_available(&selection) {
            self.report_error(
                ErrorKind::CameraProfile,
                tr("That DCP is no longer available for the current camera. Refresh the profile folder and reopen the RAW.")
                    .to_owned(),
            );
            return;
        }

        self.keep_camera_profile_preview_for(&selection);
        self.develop.selected_camera_profile = selection.clone();
        // Photos opened for the first time start with it. The embedded matrix is a choice
        // for this photo alone.
        self.preferences.last_camera_profile = match &selection {
            CameraProfileChoice::EmbeddedMatrix => None,
            choice => choice.to_saved(self.preferences.camera_profile_folder.as_deref()),
        };
        self.persist_performance_settings();
        self.queue_explicit_sidecar_save();
        let edit_override = self.capture_sidecar_edit_state();

        let reload = ProfileReload {
            camera_profile: selection,
            edits: edit_override,
            view: self.preview.kept_view(),
            custom_match: self.develop.custom_match.clone(),
        };
        if self.caps().has_folders() {
            if let SidecarTarget::Desktop(photo) = sidecar_target {
                self.reopen_desktop_with_camera_profile(photo, reload, frame);
            }
        } else {
            let SidecarTarget::Android(photo) = sidecar_target else {
                self.report_error(
                    ErrorKind::CameraProfile,
                    tr("The current Android RAW does not have a reloadable library target.")
                        .to_owned(),
                );
                return;
            };
            match self.request_library_document(&photo) {
                Ok(()) => {
                    self.android.pending_android_profile_reload = Some(reload);
                    self.ui.notice = None;
                    self.ui.status = tr_fmt(
                        "Applying camera profile to {display_name}…",
                        &[("display_name", &photo.display_name)],
                    );
                }
                Err(error) => {
                    self.report_error(
                        ErrorKind::CameraProfile,
                        tr_fmt(
                            "Could not reload RAW for camera profile: {error}",
                            &[("error", &error)],
                        ),
                    );
                }
            }
        }
    }
}
