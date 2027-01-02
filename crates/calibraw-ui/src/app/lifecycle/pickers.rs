use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::sidecar::{LibraryPhoto, SidecarTarget};

impl CalibRawApp {
    /// Asks for a photo to open: a native file dialog, or the platform's
    /// document picker where photos live in its media library.
    pub fn open_file_dialog(&mut self, _frame: &eframe::Frame) {
        if self.caps().has_folders() {
            self.open_desktop_file_dialog();
        } else {
            self.open_platform_document_picker();
        }
    }

    fn open_desktop_file_dialog(&mut self) {
        if crate::platform::is_flatpak() {
            // A single-file grant does not authorize persistent adjacent edit
            // sidecars. Authorize the folder, then choose the RAW in Library.
            self.open_library_folder_dialog();
            return;
        }
        if self.ui.desktop_picker_receiver.is_some() {
            return;
        }
        let extensions = crate::pipeline::supported_image_extensions()
            .flat_map(|extension| [extension.to_string(), extension.to_ascii_uppercase()])
            .collect::<Vec<_>>();
        let initial_directory = self
            .develop
            .current_path
            .as_deref()
            .and_then(selected_picker_directory)
            .or_else(|| self.library.folder().map(std::path::Path::to_path_buf));
        let mut dialog = crate::platform::FileDialog::new()
            .add_filter(tr("RAW, TIFF, JPEG and PNG images"), &extensions);
        if let Some(directory) = initial_directory {
            dialog = dialog.set_directory(directory);
        }
        self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
            crate::app::DesktopPickerEvent::RawFile(dialog.pick_file_on_worker())
        }));
    }

    /// Asks for photos to copy into `folder`, a folder of the open library.
    /// Their sidecars can be chosen with them, for those the import does not
    /// find beside its photos.
    pub(crate) fn open_library_import_dialog(&mut self, folder: PathBuf) {
        if self.ui.desktop_picker_receiver.is_some() {
            return;
        }
        let companions = crate::sidecar::RAW_COMPANION_SUFFIXES
            .iter()
            .map(|suffix| suffix.trim_start_matches('.'));
        let extensions = crate::pipeline::supported_image_extensions()
            .chain(companions)
            .flat_map(|extension| [extension.to_string(), extension.to_ascii_uppercase()])
            .collect::<Vec<_>>();
        let dialog =
            crate::platform::FileDialog::new().add_filter(tr("Photos and sidecars"), &extensions);
        self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
            let photos = dialog.pick_files_on_worker();
            crate::app::DesktopPickerEvent::LibraryImport { folder, photos }
        }));
    }

    pub fn open_library_folder_dialog(&mut self) {
        if self.ui.desktop_picker_receiver.is_some() {
            return;
        }
        let mut dialog = crate::platform::FileDialog::new();
        if crate::platform::is_flatpak() {
            dialog = dialog.set_title(tr(
                "Choose a photo folder to save edits; select a RAW in Library",
            ));
        }
        if let Some(folder) = self.library.folder() {
            dialog = dialog.set_directory(folder);
        }
        self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
            crate::app::DesktopPickerEvent::LibraryFolder(dialog.pick_folder_on_worker())
        }));
    }

    fn open_platform_document_picker(&mut self) {
        if self.android_foreground_task_active() {
            self.announce(
                tr("Wait for the current foreground operation to finish before opening another photo.")
                    .to_owned(),
            );
            self.egui_ctx.request_repaint();
            return;
        }
        if self.android.picker_pending {
            return;
        }
        self.develop_ui.loading_thumbnail.clear();
        let anchor = self.egui_ctx.input(|input| {
            let viewport = input.viewport_rect();
            input.pointer.interact_pos().map(|position| {
                [
                    (position.x - viewport.min.x) / viewport.width().max(1.0),
                    (position.y - viewport.min.y) / viewport.height().max(1.0),
                ]
            })
        });
        match self.platform.open_raw_document_at(anchor) {
            Ok(()) => {
                self.android.picker_pending = true;
                self.ui.notice = None;
                self.ui.status = tr("Choose one or more photos…").to_owned();
            }
            Err(error) => self.report_error(ErrorKind::OpenPhoto, error),
        }
    }

    /// Asks for a folder to link through the platform's folder picker.
    pub(crate) fn open_link_folder_picker(&mut self) {
        if self.android_foreground_task_active() {
            self.announce(
                tr("Wait for the current foreground operation to finish before linking a folder.")
                    .to_owned(),
            );
            self.egui_ctx.request_repaint();
            return;
        }
        if self.android.picker_pending {
            return;
        }
        match self.platform.open_link_folder_picker() {
            Ok(()) => self.android.picker_pending = true,
            Err(error) => self.report_error(
                ErrorKind::LinkedFolder,
                tr_fmt("Could not link the folder: {error}", &[("error", &error)]),
            ),
        }
    }

    fn poll_linked_folders(&mut self) {
        while let Some(result) = self.platform.take_link_folder_result() {
            self.android.picker_pending = false;
            match result {
                crate::platform::LinkFolderResult::Linked { key } => {
                    self.library.reload_linked_folders();
                    self.select_android_library_root(key);
                    self.set_library_folder_sidebar_open(false);
                }
                crate::platform::LinkFolderResult::Cancelled => {}
                crate::platform::LinkFolderResult::Failed(error) => self.report_error(
                    ErrorKind::LinkedFolder,
                    tr_fmt("Could not link the folder: {error}", &[("error", &error)]),
                ),
            }
        }
        // A change seen during a scan waits for it: the scan may have listed
        // the folder before the change.
        if !self.library.is_scanning() && self.platform.take_library_changed() {
            self.library.refresh(&self.egui_ctx);
        }
        if let Some(error) = self.library.take_linked_folder_error() {
            self.report_error(ErrorKind::LinkedFolder, error);
        }
        self.poll_photo_companion_publishes();
    }

    pub(crate) fn poll_desktop_picker(&mut self, frame: &eframe::Frame) {
        let result = self
            .ui
            .desktop_picker_receiver
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        let Some(result) = result else {
            return;
        };
        self.ui.desktop_picker_receiver = None;
        match result {
            crate::app::DesktopPickerEvent::RawFile(Some(path)) => self.open_path(path, frame),
            crate::app::DesktopPickerEvent::LibraryFolder(Some(folder)) => {
                self.open_library_folder(folder);
            }
            crate::app::DesktopPickerEvent::LibraryImport {
                folder,
                photos: Some(photos),
            } => {
                // The folder is shown first, so the photos appear as the
                // import's closing refresh lists them.
                self.select_library_folder(folder.clone());
                self.library
                    .import_picked_photos(photos, folder, &self.egui_ctx);
            }
            crate::app::DesktopPickerEvent::CameraProfileFolder(Some(folder)) => {
                self.apply_camera_profile_folder(folder);
            }
            crate::app::DesktopPickerEvent::ExportFolder(Some(folder)) => {
                self.set_export_folder(crate::export_folders::ExportFolder::Folder(folder));
            }
            crate::app::DesktopPickerEvent::EditInFolder(Some(folder)) => {
                self.set_edit_in_folder(crate::export_folders::EditInFolder::Folder(folder));
            }
            crate::app::DesktopPickerEvent::EditorProgram(Some(program)) => {
                self.add_editor_program(&program);
            }
            crate::app::DesktopPickerEvent::OnnxRuntime(Ok(Some((path, sha256)))) => {
                self.ai.manual_runtime = Some((path, sha256));
                self.sync_onnx_runtime_source();
                self.ui.notice = Some(
                    tr("ONNX Runtime selection and SHA-256 pin saved. Restart CalibRaw before generating another subject mask.")
                        .to_owned(),
                );
                self.prompt_restart_for_runtime_change(tr(
                    "ONNX Runtime selection and SHA-256 pin saved.",
                ));
            }
            crate::app::DesktopPickerEvent::OnnxRuntime(Err(error)) => {
                self.report_error(ErrorKind::AiRuntime, error);
            }
            crate::app::DesktopPickerEvent::PresetFiles(Some(paths)) => {
                self.import_preset_files(paths);
            }
            crate::app::DesktopPickerEvent::LutFiles(paths) => {
                self.lut_files_picked(paths);
            }
            crate::app::DesktopPickerEvent::LutFolder(Some(folder)) => {
                self.lut_folder_picked(&folder);
            }
            crate::app::DesktopPickerEvent::WatermarkImage(Some(path)) => {
                self.import_watermark_image(path);
            }
            crate::app::DesktopPickerEvent::EffectGraphic(path) => {
                self.effect_graphic_picked(path);
            }
            crate::app::DesktopPickerEvent::EditPackage(path) => {
                self.edit_package_picked(path);
            }
            _ => {}
        }
    }

    /// Opens the library folder `folder` in Library, as Open Folder does.
    fn open_library_folder(&mut self, folder: PathBuf) {
        self.library.open_folder(folder, &self.egui_ctx);
        self.persist_performance_settings();
        self.activate_tab(AppTab::Library);
    }

    /// Opens what the system asked to open (the command line, "Open with",
    /// a later launch's files) once CalibRaw may open a photo: not while a
    /// batch job owns Develop's document, a modal operation runs, setup is
    /// open or a file dialog is. The newest request wins.
    pub(in crate::app) fn poll_open_requests(&mut self, frame: &eframe::Frame) {
        if std::mem::take(&mut self.ui.focus_after_open_request) {
            self.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if !self.platform.has_open_request() {
            return;
        }
        let busy = self.document_load_is_background()
            || self.foreground_operation_active()
            || self.adjusting_photos()
            || self.ui.setup.is_some()
            || self.ui.desktop_picker_receiver.is_some();
        if busy {
            // Those finish on their own or by the person's choice; check again shortly.
            self.egui_ctx
                .request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }
        let Some(request) = self.platform.take_open_request() else {
            return;
        };
        // Where the window cannot tell (Wayland), restoring is ignored anyway.
        if self
            .egui_ctx
            .input(|input| input.viewport().minimized == Some(true))
        {
            self.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Focus);
        self.ui.focus_after_open_request = true;
        self.egui_ctx.request_repaint();
        match request {
            crate::platform::OpenRequest::Activate => {}
            crate::platform::OpenRequest::Photo(path) => self.open_path(path, frame),
            crate::platform::OpenRequest::Folder(folder) => self.open_library_folder(folder),
            crate::platform::OpenRequest::PhotoNeedsFolder(path) => {
                // Edits cannot be saved beside a single-file grant; as Open
                // does under Flatpak, ask for its folder.
                log::info!("{path:?} needs its folder granted before it opens");
                self.open_library_folder_dialog();
            }
        }
    }

    pub(in crate::app) fn poll_android_picker(&mut self, frame: &eframe::Frame) {
        self.poll_linked_folders();
        // Before the results: a batch's progress always precedes its `BatchImported`.
        if let Some(progress) = self.platform.take_import_progress() {
            self.android.photo_import = Some(PhotoImportStatus::Copying {
                progress,
                cancelling: self.android.photo_import_cancelled(),
            });
        }
        while let Some(result) = self.platform.take_camera_profile_folder_result() {
            match result {
                crate::platform::CameraProfileFolderResult::ImportStarted { label } => {
                    self.android.camera_profile_folder_importing_label = Some(label.clone());
                    self.ui.status =
                        tr_fmt("Importing DCP profiles from {label}…", &[("label", &label)]);
                    self.ui.notice = None;
                }
                crate::platform::CameraProfileFolderResult::Picked {
                    path,
                    label,
                    profiles,
                } => {
                    self.android.picker_pending = false;
                    self.android.camera_profile_folder_importing_label = None;
                    crate::pipeline::invalidate_dcp_profile_index();
                    let previous_folder = self.preferences.camera_profile_folder.replace(path);
                    self.preferences.camera_profile_folder_label = Some(label.clone());
                    self.preferences.camera_profile_auto_detect = false;
                    self.preferences.last_camera_profile = None;
                    self.clear_decoded_raws();
                    if self.persist_performance_settings() {
                        if let Some(previous_folder) = previous_folder {
                            if self.preferences.camera_profile_folder.as_deref()
                                != Some(previous_folder.as_path())
                            {
                                if let Err(error) =
                                    self.platform.remove_camera_profile_mirror(&previous_folder)
                                {
                                    log::warn!("{error}");
                                }
                            }
                        }
                    }
                    self.announce(if profiles == 1 {
                        tr_fmt("Camera profile folder '{label}' imported with {profiles} DCP profile. Reopen the RAW to apply the new profile selection.", &[("label", &label), ("profiles", &profiles)])
                    } else {
                        tr_fmt("Camera profile folder '{label}' imported with {profiles} DCP profiles. Reopen the RAW to apply the new profile selection.", &[("label", &label), ("profiles", &profiles)])
                    });
                }
                crate::platform::CameraProfileFolderResult::Cancelled => {
                    self.android.picker_pending = false;
                    self.android.camera_profile_folder_importing_label = None;
                    self.ui.notice = Some(tr("No camera profile folder selected.").to_owned());
                }
                crate::platform::CameraProfileFolderResult::Failed(error) => {
                    self.android.picker_pending = false;
                    self.android.camera_profile_folder_importing_label = None;
                    self.report_error(
                        ErrorKind::CameraProfile,
                        tr_fmt(
                            "Could not import camera profiles: {error}",
                            &[("error", &error)],
                        ),
                    );
                }
            }
        }

        self.poll_staged_luts();
        self.poll_picked_lut_folder();

        self.poll_staged_presets();

        while let Some(result) = self.platform.take_watermark_image_result() {
            match result {
                crate::platform::StagedFilesResult::Staged { folder, .. } => {
                    self.import_staged_watermark_image(folder);
                }
                crate::platform::StagedFilesResult::Cancelled => {}
                crate::platform::StagedFilesResult::Failed(error) => self.report_error(
                    ErrorKind::Watermark,
                    tr_fmt(
                        "Could not import the watermark image: {error}",
                        &[("error", &error)],
                    ),
                ),
            }
        }

        while let Some(result) = self.platform.take_effect_graphic_result() {
            self.effect_graphic_staged(result);
        }

        while let Some(result) = self.platform.take_edit_package_result() {
            self.edit_package_staged(result);
        }

        while let Some(result) = self.platform.take_document_save_result() {
            self.edit_package_document_saved(result);
        }

        while let Some(result) = self.platform.take_picker_result() {
            self.android.picker_pending = false;
            // A finished import reads there whether it was cancelled.
            if !matches!(result, crate::platform::PickerResult::BatchImported { .. }) {
                self.android.photo_import = None;
            }
            let requested = self.android.requested_photo.take();
            self.handle_android_picker_result(result, requested, frame);
        }
        self.poll_android_external_open(frame);
        if self.android.photo_import == Some(PhotoImportStatus::Loading)
            && !self.library.is_scanning()
        {
            self.android.photo_import = None;
        }
    }

    /// Opens photos other apps sent ("Open with", Share) once no open that
    /// CalibRaw requested is in flight. The picker-result handling below
    /// attributes a result to whichever workflow is pending, so an external
    /// photo must never arrive while one is.
    fn poll_android_external_open(&mut self, frame: &eframe::Frame) {
        if !self.platform.has_external_open_result() {
            return;
        }
        let requested_open_in_flight = self.android.picker_pending
            || self.export.android_batch_load_pending
            || self.android.pending_android_profile_reload.is_some()
            || self.android.pending_android_library_reload.is_some()
            || self.ai.library_mask_refresh.is_some();
        if requested_open_in_flight {
            // Those workflows finish without user input; check again shortly.
            self.egui_ctx
                .request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }
        if let Some(result) = self.platform.take_external_open_result() {
            // Photos other apps send are kept in the media library, never in
            // a linked folder, so the library shows where they went.
            let imported = match &result {
                crate::platform::PickerResult::Picked(_) => true,
                crate::platform::PickerResult::BatchImported { imported, .. } => *imported > 0,
                crate::platform::PickerResult::Cancelled
                | crate::platform::PickerResult::Failed(_) => false,
            };
            if imported && !self.library.android_root().is_empty() {
                self.select_android_library_root(String::new());
            }
            self.handle_android_picker_result(result, None, frame);
        }
        if self.platform.has_external_open_result() {
            self.egui_ctx.request_repaint();
        }
    }

    /// `requested` is the library photo the result answers for; `None` for a
    /// photo picked elsewhere or sent by another app.
    fn handle_android_picker_result(
        &mut self,
        result: crate::platform::PickerResult,
        requested: Option<LibraryPhoto>,
        frame: &eframe::Frame,
    ) {
        // A photo tapped while the platform opened the previous tap opens now,
        // in place of that one.
        let library_open = self.android.library_open.take();
        let opened_from_library = library_open.is_some();
        let next = library_open.and_then(|open| open.next);
        match result {
            crate::platform::PickerResult::Picked(document) => {
                let batch_owned_open = self.export.android_batch_load_pending;
                let profile_reload_owned_open =
                    self.android.pending_android_profile_reload.is_some();
                let reset_reload_owned_open =
                    self.android.pending_android_library_reload.take().is_some();
                let library_refresh_owned_open = !batch_owned_open
                    && !profile_reload_owned_open
                    && !reset_reload_owned_open
                    && self.ai.library_mask_refresh.is_some();
                let keep_library_for_profile_reload =
                    profile_reload_owned_open && self.ui.active_tab == AppTab::Library;
                let keep_library_for_reset =
                    reset_reload_owned_open && self.ui.active_tab == AppTab::Library;
                let interactive_open = !batch_owned_open
                    && !profile_reload_owned_open
                    && !reset_reload_owned_open
                    && !library_refresh_owned_open;
                let sidecar_target = SidecarTarget::Android(LibraryPhoto {
                    raw_uri: document.library_uri,
                    display_name: document.display_name.clone(),
                    copy: requested.and_then(|photo| photo.copy),
                });
                let library_id = crate::ui::library::LibraryAssetId::from(&sidecar_target);
                let source = DocumentSource {
                    path: document.path,
                    label: document.display_name,
                    sidecar_target,
                    delete_after_decode: document.delete_after_decode,
                    raw_fd_guard: document.raw_fd_guard,
                };
                if let Some(next) = next.filter(|_| interactive_open) {
                    // The handed-over photo is discarded unopened: its copy
                    // is deleted and its descriptor closed.
                    if let Some(copy) = source.disposable_copy() {
                        remove_temporary_raw(copy);
                    }
                    drop(source);
                    self.abandon_library_open(Some(next));
                    return;
                }
                // A photo the library lists is not scanned for again; an
                // import is new to it.
                if self.library.filmstrip_index(&library_id).is_none() {
                    self.library.refresh(&self.egui_ctx);
                }
                // Picker completion is owned by the background reload/batch
                // workflow, so avoid interactive tab-exit cancellation hooks.
                self.ui.active_tab = if batch_owned_open
                    || library_refresh_owned_open
                    || keep_library_for_profile_reload
                    || keep_library_for_reset
                {
                    AppTab::Library
                } else if opened_from_library {
                    // The tap showed Develop, which may have been left since.
                    self.ui.active_tab
                } else {
                    AppTab::Develop
                };
                match self.android.pending_android_profile_reload.take() {
                    Some(reload) => self.reopen_with_camera_profile(source, reload, frame),
                    None => self.open_document(source, frame),
                }

                if self.develop.running_load.is_none() {
                    let error = self.ui.notice.clone().unwrap_or_else(|| {
                        tr("The photo decode worker could not be started.").to_owned()
                    });
                    if batch_owned_open {
                        self.export.android_batch_load_pending = false;
                        self.complete_android_library_batch_export_item(Err(error));
                    } else if library_refresh_owned_open {
                        self.complete_android_library_ai_mask_open_failure(error, frame);
                    }
                }
            }
            crate::platform::PickerResult::BatchImported {
                imported,
                failed,
                errors,
            } => {
                let cancelled = self.android.photo_import_cancelled();
                self.develop_ui.loading_thumbnail.clear();
                self.android.pending_android_library_reload = None;
                // Batch import completion updates the visible tab directly;
                // no interactive operation should be cancelled here.
                self.ui.active_tab = AppTab::Library;
                self.library.refresh(&self.egui_ctx);
                // Keep the import popup until the rescan shows the new photos.
                self.android.photo_import = (imported > 0).then_some(PhotoImportStatus::Loading);
                self.ui.status = match (imported, failed) {
                    (0, 0) => tr("No photos were imported.").to_owned(),
                    (_, 0) if imported == 1 => {
                        tr_fmt("Imported {imported} photo.", &[("imported", &imported)])
                    }
                    (_, 0) => tr_fmt("Imported {imported} photos.", &[("imported", &imported)]),
                    _ if imported == 1 => tr_fmt(
                        "Imported {imported} photo; {failed} failed.",
                        &[("imported", &imported), ("failed", &failed)],
                    ),
                    _ => tr_fmt(
                        "Imported {imported} photos; {failed} failed.",
                        &[("imported", &imported), ("failed", &failed)],
                    ),
                };
                if cancelled {
                    self.ui.status = format!("{} {}", tr("Import cancelled."), self.ui.status);
                }
                if failed > 0 {
                    self.report_error(
                        ErrorKind::Import,
                        if errors.is_empty() {
                            tr_fmt(
                                "{failed} selected photo imports failed.",
                                &[("failed", &failed)],
                            )
                        } else {
                            tr_fmt(
                                "Some photos could not be imported:\n{errors}",
                                &[("errors", &errors)],
                            )
                        },
                    );
                } else {
                    // What the notification of an import in the background says.
                    self.ui.notice = Some(self.ui.status.clone());
                }
            }
            crate::platform::PickerResult::Cancelled => {
                self.develop_ui.loading_thumbnail.clear();
                self.android.pending_android_profile_reload = None;
                let library_reload = self.android.pending_android_library_reload.take();
                if self.export.android_batch_load_pending {
                    self.export.android_batch_load_pending = false;
                    self.complete_android_library_batch_export_item(Err(tr(
                        "RAW open was canceled",
                    )
                    .to_owned()));
                } else if self.ai.library_mask_refresh.is_some() {
                    self.complete_android_library_ai_mask_open_failure(
                        tr("RAW open was canceled").to_owned(),
                        frame,
                    );
                } else if let Some(after) = library_reload {
                    let message = match after {
                        ReloadAfter::Reset => tr("The photo could not be reloaded after resetting adjustments. Reopen it from the Library before continuing in Develop."),
                        ReloadAfter::EditImport => tr("The photo could not be reloaded with its imported edit. Reopen it from the Library before continuing in Develop."),
                    };
                    self.report_error(ErrorKind::OpenPhoto, message.to_owned());
                } else {
                    self.ui.notice = Some(tr("No photos selected.").to_owned());
                }
                if opened_from_library {
                    self.abandon_library_open(next);
                }
            }
            crate::platform::PickerResult::Failed(error) => {
                self.develop_ui.loading_thumbnail.clear();
                let was_profile_reload =
                    self.android.pending_android_profile_reload.take().is_some();
                let library_reload = self.android.pending_android_library_reload.take();
                let was_reset_reload = library_reload.is_some();
                if self.export.android_batch_load_pending
                    && !was_profile_reload
                    && !was_reset_reload
                {
                    self.export.android_batch_load_pending = false;
                    self.complete_android_library_batch_export_item(Err(error));
                } else if self.ai.library_mask_refresh.is_some()
                    && !was_profile_reload
                    && !was_reset_reload
                {
                    self.complete_android_library_ai_mask_open_failure(error, frame);
                } else {
                    self.report_error(
                        ErrorKind::OpenPhoto,
                        if was_profile_reload {
                            tr_fmt(
                                "Could not reload RAW for camera profile: {error}",
                                &[("error", &error)],
                            )
                        } else if let Some(after) = library_reload {
                            let message = match after {
                                ReloadAfter::Reset => {
                                    "Could not reload the photo after resetting adjustments: {error}"
                                }
                                ReloadAfter::EditImport => {
                                    "Could not reload the photo with its imported edit: {error}"
                                }
                            };
                            tr_fmt(message, &[("error", &error)])
                        } else {
                            tr_fmt(
                                "Could not import the selected file: {error}",
                                &[("error", &error)],
                            )
                        },
                    );
                }
                if opened_from_library {
                    self.abandon_library_open(next);
                }
            }
        }
    }
}
