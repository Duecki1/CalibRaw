use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::sidecar::{LibraryPhoto, PhotoFile, SidecarTarget};

impl CalibRawApp {
    /// The current document was opened by a batch job (library AI refresh or
    /// batch export) rather than by the user.
    pub(in crate::app) fn document_load_is_background(&self) -> bool {
        self.ai.library_mask_refresh.is_some() || self.export.batch.is_some()
    }

    /// A photo is opening: it loads, or the platform is still handing its
    /// file over for a tap in the library.
    pub(crate) fn photo_is_opening(&self) -> bool {
        self.develop.running_load.is_some() || self.android.library_open.is_some()
    }

    /// Opens `photo` in Develop for the user.
    pub(crate) fn open_photo(&mut self, photo: SidecarTarget, frame: &eframe::Frame) {
        match photo {
            SidecarTarget::Desktop(photo) => self.open_photo_file(photo, None, frame),
            SidecarTarget::Android(photo) => self.open_android_library_document(photo),
        }
    }

    /// Whether `photo` is the one open in Develop.
    pub(crate) fn photo_is_open(&self, photo: &SidecarTarget) -> bool {
        self.persistence.sidecar_target.as_ref() == Some(photo)
    }

    /// Asks the platform for the file of a media-library photo, which arrives
    /// as a picker result and opens the virtual copy `photo` names.
    pub(in crate::app) fn request_library_document(
        &mut self,
        photo: &LibraryPhoto,
    ) -> Result<(), String> {
        self.platform
            .open_library_document(&photo.raw_uri, &photo.display_name)?;
        self.android.picker_pending = true;
        self.android.requested_photo = Some(photo.clone());
        Ok(())
    }

    /// Opens the media-library photo a tap asks for. Develop shows it opening
    /// from the tap on, before the platform has handed its file over.
    pub(crate) fn open_android_library_document(&mut self, requested: LibraryPhoto) {
        if self.start_opening_library_document(requested) {
            self.activate_tab(AppTab::Develop);
        }
    }

    /// Starts opening a media-library photo and keeps the tab. Returns whether
    /// it opens, perhaps after the one the platform hands over now.
    fn start_opening_library_document(&mut self, requested: LibraryPhoto) -> bool {
        if self.android_foreground_task_active() {
            self.report_error(ErrorKind::OpenPhoto, tr_fmt("{display_name} cannot be opened while an export or another foreground operation is running. Wait for it to finish or cancel it first.", &[("display_name", &requested.display_name)]));
            self.egui_ctx.request_repaint();
            return false;
        }
        let target = SidecarTarget::Android(requested.clone());
        if self.android.picker_pending {
            // The platform is still opening an earlier tap's file, which can
            // mean copying all of it. The latest tap opens once it answers;
            // other workflows own the picker, and the tap is dropped.
            let Some(open) = self.android.library_open.as_mut() else {
                return false;
            };
            open.next = (open.requested != requested).then_some(requested);
            self.prepare_develop_loading_thumbnail(&target);
            return true;
        }

        let already_loaded = self.develop.loaded_raw.is_some()
            && self.develop.preview_raw.is_some()
            && self.preview.gpu_pipeline.is_some()
            && self.photo_is_open(&target);
        let already_opening = self
            .develop
            .running_load
            .as_ref()
            .is_some_and(|load| *load.target() == target);
        if already_loaded || already_opening {
            self.ui.notice = None;
            self.refresh_status();
            self.egui_ctx.request_repaint();
            return true;
        }

        if self
            .develop
            .running_load
            .as_ref()
            .is_some_and(RunningLoad::background)
        {
            // A batch export or a library AI-mask refresh waits for its load.
            self.announce(tr("Wait for the current photo to finish opening.").to_owned());
            return false;
        }
        self.request_android_library_document(requested)
    }

    /// Opens `photo` again, which was closed for a library action and is still
    /// there. Keeps the tab.
    pub(crate) fn reopen_photo(&mut self, photo: SidecarTarget, frame: &eframe::Frame) {
        match photo {
            SidecarTarget::Desktop(photo) => {
                let label = photo.path().display().to_string();
                self.open_document(DocumentSource::desktop(photo, label), frame);
            }
            SidecarTarget::Android(photo) => {
                self.start_opening_library_document(photo);
            }
        }
    }

    /// Asks the platform for the file of a media-library photo and closes the
    /// open photo, as the load that follows does. Keeps the tab; returns
    /// whether the platform took the request.
    fn request_android_library_document(&mut self, requested: LibraryPhoto) -> bool {
        self.export.android_batch_load_pending = false;
        if let Err(error) = self.request_library_document(&requested) {
            self.report_error(ErrorKind::OpenPhoto, error);
            return false;
        }
        self.abandon_document_load();
        self.close_document(&requested.display_name);
        self.prepare_develop_loading_thumbnail(&SidecarTarget::Android(requested.clone()));
        self.ui.notice = None;
        self.refresh_status();
        self.android.library_open = Some(LibraryOpen {
            requested,
            next: None,
        });
        true
    }

    /// The library photo Develop shows opening does not open, as the platform
    /// could not hand it over or another was tapped meanwhile: opens that
    /// `next` one, or goes back to the library.
    pub(super) fn abandon_library_open(&mut self, next: Option<LibraryPhoto>) {
        let opens_next = next.is_some_and(|next| self.request_android_library_document(next));
        if !opens_next && self.ui.active_tab == AppTab::Develop {
            self.activate_tab(AppTab::Library);
        }
    }

    /// Opens `photo` again once its saved edit was replaced, for the reason
    /// `after` gives.
    pub(crate) fn reload_library_photo(
        &mut self,
        photo: SidecarTarget,
        after: ReloadAfter,
        frame: &eframe::Frame,
    ) {
        match photo {
            photo @ SidecarTarget::Desktop(_) => self.reopen_photo(photo, frame),
            SidecarTarget::Android(photo) => self.reload_android_library_document(&photo, after),
        }
    }

    fn reload_android_library_document(&mut self, photo: &LibraryPhoto, after: ReloadAfter) {
        let display_name = photo.display_name.as_str();
        if self.android.picker_pending {
            let message = match after {
                ReloadAfter::Reset => tr_fmt("Could not reload {display_name} after resetting adjustments because another Android document operation is still pending.", &[("display_name", &display_name)]),
                ReloadAfter::EditImport => tr_fmt("Could not reload {display_name} with its imported edit because another Android document operation is still pending.", &[("display_name", &display_name)]),
            };
            self.report_error(ErrorKind::OpenPhoto, message);
            return;
        }
        self.export.android_batch_load_pending = false;
        self.android.pending_android_library_reload = Some(after);
        match self.request_library_document(photo) {
            Ok(()) => {
                self.ui.notice = None;
                self.ui.status = match after {
                    ReloadAfter::Reset => tr_fmt(
                        "Reloading {display_name} after reset…",
                        &[("display_name", &display_name)],
                    ),
                    ReloadAfter::EditImport => tr_fmt(
                        "Reloading {display_name} with its imported edit…",
                        &[("display_name", &display_name)],
                    ),
                };
            }
            Err(error) => {
                self.android.pending_android_library_reload = None;
                let message = match after {
                    ReloadAfter::Reset => tr_fmt(
                        "Could not reload {display_name} after resetting adjustments: {error}",
                        &[("display_name", &display_name), ("error", &error)],
                    ),
                    ReloadAfter::EditImport => tr_fmt(
                        "Could not reload {display_name} with its imported edit: {error}",
                        &[("display_name", &display_name), ("error", &error)],
                    ),
                };
                self.report_error(ErrorKind::OpenPhoto, message);
            }
        }
    }

    /// Opens the photo at `path` with its own edits.
    pub(crate) fn open_path(&mut self, path: PathBuf, frame: &eframe::Frame) {
        self.open_photo_file(PhotoFile::original(path), None, frame);
    }

    /// [`Self::open_photo`] from Develop's filmstrip or its previous/next
    /// shortcuts: a folder photo opens at the current zoom and position.
    pub(crate) fn switch_to_photo(&mut self, photo: SidecarTarget, frame: &eframe::Frame) {
        match photo {
            SidecarTarget::Desktop(photo) => {
                // While a photo opens, the view it opens at is the one kept.
                let view = if self.develop.running_load.is_some() {
                    self.develop.loading_view
                } else {
                    self.preview.kept_view()
                };
                self.open_photo_file(photo, view, frame);
            }
            SidecarTarget::Android(photo) => self.open_android_library_document(photo),
        }
    }

    pub(in crate::app) fn open_photo_file(
        &mut self,
        photo: PhotoFile,
        view: Option<KeptView>,
        frame: &eframe::Frame,
    ) {
        let target = SidecarTarget::Desktop(photo.clone());
        // A user's open of the photo that is open or opening shows it in
        // Develop as it is, with its history. A library AI-mask refresh
        // needs the real reload.
        let open_already = match &self.develop.running_load {
            Some(load) => *load.target() == target,
            None => self.photo_is_open(&target) && self.preview.gpu_pipeline.is_some(),
        };
        if open_already && !self.document_load_is_background() {
            self.activate_tab(AppTab::Develop);
            return;
        }
        if self.ai.library_mask_refresh.is_some() {
            // Background refresh temporarily opens each document in Develop.
            // Preserve that loading context without interactive AI cancellation.
            self.ui.active_tab = AppTab::Develop;
        } else {
            self.activate_tab(AppTab::Develop);
        }
        let label = photo.path().display().to_string();
        self.start_document_load(DocumentSource::desktop(photo, label), None, view, frame);
    }

    pub(crate) fn open_document(&mut self, source: DocumentSource, frame: &eframe::Frame) {
        self.start_document_load(source, None, None, frame);
    }

    /// Reopens a document with another camera profile, keeping the edits in
    /// `reload` instead of reading its sidecar.
    pub(in crate::app) fn reopen_with_camera_profile(
        &mut self,
        source: DocumentSource,
        reload: ProfileReload,
        frame: &eframe::Frame,
    ) {
        let view = reload.view;
        self.start_document_load(source, Some(reload), view, frame);
    }

    /// Reopens the current desktop document with the label it is shown under.
    pub(in crate::app) fn reopen_desktop_with_camera_profile(
        &mut self,
        photo: PhotoFile,
        reload: ProfileReload,
        frame: &eframe::Frame,
    ) {
        let label = self
            .develop
            .current_label
            .clone()
            .unwrap_or_else(|| photo.path().display().to_string());
        self.reopen_with_camera_profile(DocumentSource::desktop(photo, label), reload, frame);
    }

    /// `view` is the view to show the document at once loaded; `None` fits it.
    fn start_document_load(
        &mut self,
        source: DocumentSource,
        profile_reload: Option<ProfileReload>,
        view: Option<KeptView>,
        frame: &eframe::Frame,
    ) {
        let background = self.document_load_is_background()
            || (self.caps().has_media_library() && self.export.android_batch_load_pending);
        if let Some(running) = &self.develop.running_load {
            // A batch export or a library AI-mask refresh waits for its load,
            // and a background open never replaces a user's.
            if running.background() || background {
                if let Some(copy) = source.disposable_copy() {
                    remove_temporary_raw(copy);
                }
                let reason = tr("Wait for the current photo to finish opening.").to_owned();
                if background {
                    self.ui.notice = Some(reason);
                } else {
                    self.announce(reason);
                }
                return;
            }
            self.abandon_document_load();
        }
        let Some(render_state) = frame.wgpu_render_state() else {
            if let Some(copy) = source.disposable_copy() {
                remove_temporary_raw(copy);
            }
            self.report_error(
                ErrorKind::OpenPhoto,
                tr("eframe is not running with the wgpu backend.").to_owned(),
            );
            self.refresh_status();
            return;
        };
        self.prepare_loading_thumbnail_for(&source.sidecar_target);
        self.library.prepare_for_develop();

        calibraw_core::diagnostics::record(format!(
            "RAW open requested: label=\"{}\" preview_quality={}",
            source.label,
            self.preview.quality.label()
        ));
        let editing_time_override_ms = (profile_reload.is_some()
            && self.persistence.sidecar_target.as_ref() == Some(&source.sidecar_target))
        .then(|| self.raw_editing_time_ms());
        let initial_exposure = self.close_document(&source.label);
        let document_generation = self.persistence.document_generation;
        let programs = PreviewProgramSources {
            retained_template: self.preview.program_template.clone(),
            shared_programs: self.export.gpu_prewarm.clone(),
        };

        let label = source.label.clone();
        let source_cleanup_on_spawn_failure = source.disposable_copy().map(Path::to_path_buf);
        let (sender, receiver) = mpsc::channel();
        let (running_load, cancelled) =
            RunningLoad::new(receiver, source.sidecar_target.clone(), background);
        let job = DocumentLoadJob {
            wait_for_save: self.wait_for_photo_save(&source.sidecar_target),
            decoded_raws: self.develop.decoded_raws.clone(),
            decode_gate: self.library.decode_gate(),
            document_generation,
            initial_exposure,
            preview_quality: self.preview.quality,
            fitted_viewport_pixels: self.preview.fitted_viewport_pixels,
            camera_profiles: self.camera_profile_settings(),
            // An open never waits for the linked LUT folder; a batch export
            // needs the LUT before it renders the photo.
            luts: if background {
                self.luts.sources()
            } else {
                self.luts.held()
            },
            look_lut_sought: !background && self.luts.linked_folder().is_some(),
            camera_match: self.camera_match_enabled(),
            automatic_lens: self.preferences.automatic_lens_correction,
            ai_denoise_result_path: self.ai_denoise_result_path_for_target(&source.sidecar_target),
            people_analysis_path: self.people_analysis_path_for_target(&source.sidecar_target),
            device: render_state.device.clone(),
            queue: render_state.queue.clone(),
            programs,
            platform: Arc::clone(&self.platform),
            source,
            profile_reload,
            editing_time_override_ms,
            cancelled,
        };
        let repaint = self.egui_ctx.clone();
        let load_slot = Arc::clone(&self.develop.load_slot);
        self.develop.running_load = Some(running_load);
        self.develop.loading_label = Some(label);
        self.develop.loading_view = view;
        self.ui.notice = None;
        self.ui.unsupported_file_dialog = None;
        self.refresh_status();

        let spawn_result = std::thread::Builder::new()
            .name("calibraw-decode-preview".to_owned())
            .spawn(move || {
                // Held until the result is sent or, for a replaced load
                // whose receiver is gone, dropped, so the next load's graph
                // is never allocated beside this one's.
                let slot = load_slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let result = run_document_load(job);
                let _ = sender.send(LoadEvent::Finished(result));
                drop(slot);
                repaint.request_repaint();
            });
        if let Err(error) = spawn_result {
            if let Some(path) = source_cleanup_on_spawn_failure {
                remove_temporary_raw(&path);
            }
            self.develop.running_load = None;
            self.develop.loading_label = None;
            self.develop.loading_view = None;
            self.develop_ui.loading_thumbnail.clear();
            self.report_error(
                ErrorKind::OpenPhoto,
                tr_fmt(
                    "could not start the photo decode worker: {error}",
                    &[("error", &error)],
                ),
            );
            self.refresh_status();
        }
    }

    /// Stops the running load for an open that replaces it, or for a library
    /// action on its photo. Its worker stops at its next check and its result
    /// is never received.
    pub(in crate::app) fn abandon_document_load(&mut self) {
        if let Some(label) = self.develop.loading_label.take() {
            calibraw_core::diagnostics::record(format!("RAW open replaced: label=\"{label}\""));
        }
        self.develop.running_load = None;
        self.develop.loading_view = None;
    }

    fn prepare_loading_thumbnail_for(&mut self, target: &SidecarTarget) {
        match target {
            SidecarTarget::Desktop(_) => {
                if self.ui.active_tab == AppTab::Develop {
                    self.prepare_develop_loading_thumbnail(target);
                } else {
                    self.develop_ui.loading_thumbnail.clear();
                }
            }
            // The library prepared the thumbnail before asking the platform
            // to open the photo; keep it if this is that photo.
            SidecarTarget::Android(_) => {
                if self.develop_ui.loading_thumbnail.photo.as_ref() != Some(target) {
                    self.develop_ui.loading_thumbnail.clear();
                }
            }
        }
    }

    pub(super) fn camera_profile_settings(&self) -> CameraProfileSettings {
        CameraProfileSettings {
            mode: self.preferences.camera_profile_mode,
            folder: self.preferences.camera_profile_folder.clone(),
            last_used: self.preferences.last_camera_profile.clone(),
        }
    }

    /// Saves and closes the open photo to make way for the one called `label`,
    /// and returns the adjustments the new one starts with. The media library
    /// closes it as the platform is asked for the file, and the load that
    /// follows finds none open.
    fn close_document(&mut self, label: &str) -> ExposureParams {
        // The document reads its review from the sidecar and saves it back.
        self.settle_library_review_saves();
        self.cancel_neighbour_prefetch();
        self.cancel_document_bound_foreground_operation();
        self.abandon_ai_denoise_worker();
        self.preview.fitted_rebuild = None;
        self.preview.drop_detail_rebuild();
        self.begin_sidecar_open();
        crate::app::preview_visibility::PreviewVisibility::clear(&self.egui_ctx);
        // The previous graph goes now, keeping its programs
        // (`program_template`), so the new graph is never allocated beside it.
        drop(self.take_preview_pipeline_and_release_textures());
        let initial_exposure = self.new_image_exposure();
        self.reset_document_state(label, initial_exposure);
        initial_exposure
    }

    /// Clears everything tied to the previous document before a new one loads.
    fn reset_document_state(&mut self, label: &str, initial_exposure: ExposureParams) {
        self.develop.original_raw = None;
        self.develop.loaded_raw = None;
        self.develop.preview_raw = None;
        self.develop_ui.point_color = Default::default();
        self.develop_ui.mask_point_color = Default::default();
        self.develop_ui.mask_point_color_mask = None;
        self.develop_ui.cancel_area_picker();
        self.develop.current_path = None;
        self.develop.current_label = None;
        self.develop.selected_camera_profile = CameraProfileChoice::Automatic;
        self.develop.camera_match = crate::pipeline::camera_look::CameraMatch::Off;
        self.develop.custom_match = Default::default();
        self.develop.camera_preview = None;
        self.develop.camera_match_requested = None;
        self.install_loaded_look_lut(None, None);
        self.develop.local_white_balance = None;
        self.develop.target_local_white_balance = None;
        self.develop.image_status = tr_fmt("Loading {label}…", &[("label", &label)]);
        self.preview.original_exposure = initial_exposure;
        self.preview.original_requested = false;
        self.preview.original_toggled = false;
        self.preview.original_fade.clear();
        self.compare_new_document();
        self.preview.original_rendered_state = None;
        self.clear_android_original_hold();
        self.develop.exposure = initial_exposure;
        self.develop.target_exposure = initial_exposure;
        self.preview.highlight_fit.forget_edits();
        self.masks.stack.clear();
        self.reset_inpainting_state();
        self.masks.reset_transient_state();
        self.ai.people.forget();
        self.ai.update_needed = false;
        self.ai.wanted.clear();
        self.reset_ai_update_state();
        self.preview.pending_stage = None;
        self.preview.detail_pending_stage = None;
        self.preview.navigation_pending_stage = None;
        self.preview.detail_urgent = false;
        self.preview.reset_view();
        self.develop.lens_correction = LensCorrectionState::default();
        self.develop.lens_correction_dirty = false;
        self.develop.hot_pixels_removed = false;
        self.develop.hot_pixels_failed = None;
        self.preview.lens_original_cache = None;
        self.preview.lens_corrected_cache = None;
        self.reset_edit_history();
    }

    pub(in crate::app) fn poll_load_worker(&mut self, frame: &eframe::Frame) {
        let received = self
            .develop
            .running_load
            .as_ref()
            .map(RunningLoad::try_recv);
        let event = match received {
            Some(Ok(event)) => Some(event),
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.develop.running_load = None;
                self.develop.loading_label = None;
                self.develop.loading_view = None;
                self.develop_ui.loading_thumbnail.clear();
                self.report_error(
                    ErrorKind::OpenPhoto,
                    tr("The photo decode worker stopped unexpectedly.").to_owned(),
                );
                self.on_library_ai_mask_refresh_load_finished(false, frame);
                if self.take_batch_owned_load() {
                    self.on_library_batch_load_finished(false, frame);
                }
                None
            }
            Some(Err(mpsc::TryRecvError::Empty)) | None => None,
        };
        let Some(LoadEvent::Finished(result)) = event else {
            return;
        };

        self.develop.running_load = None;
        self.develop.loading_label = None;
        let kept_view = self.develop.loading_view.take();
        self.develop_ui.loading_thumbnail.clear();
        let batch_owned_load = self.take_batch_owned_load();

        match result {
            Ok(loaded) => {
                let Some(render_state) = frame.wgpu_render_state() else {
                    self.report_error(
                        ErrorKind::OpenPhoto,
                        tr("eframe is not running with the wgpu backend.").to_owned(),
                    );
                    self.on_library_ai_mask_refresh_load_finished(false, frame);
                    if batch_owned_load {
                        self.on_library_batch_load_finished(false, frame);
                    }
                    return;
                };
                drop(self.take_preview_pipeline_and_release_textures());

                let full_width = loaded.full_raw.width;
                let full_height = loaded.full_raw.height;
                let preview_width = loaded.preview_raw.width;
                let preview_height = loaded.preview_raw.height;
                let profile_label = loaded
                    .full_raw
                    .profile_color
                    .camera_profile
                    .name
                    .as_deref()
                    .map(|name| tr_fmt(", profile {name}", &[("name", &name)]))
                    .unwrap_or_default();
                self.develop.image_status = tr_fmt("{camera_make} {camera_model} — full {full_width}×{full_height}, preview {preview_width}×{preview_height} ({quality}{profile_label})", &[("camera_make", &loaded.full_raw.camera_make), ("camera_model", &loaded.full_raw.camera_model), ("full_width", &full_width), ("full_height", &full_height), ("preview_width", &preview_width), ("preview_height", &preview_height), ("quality", &self.preview.quality.label()), ("profile_label", &profile_label)]);
                self.develop.current_path = loaded.source_path;
                self.develop.current_label = Some(loaded.label.clone());
                self.develop.selected_camera_profile = loaded.selected_camera_profile.clone();
                self.develop.camera_match = loaded.camera_match;
                self.develop.custom_match = loaded.custom_match;
                self.develop.camera_preview = loaded.camera_preview;
                self.install_loaded_look_lut(loaded.look_lut, loaded.look_lut_table);
                self.develop.local_white_balance = loaded.local_white_balance;
                self.develop.original_raw = Some(loaded.original_raw);
                self.develop.loaded_raw = Some(loaded.full_raw);
                self.develop.preview_raw = Some(loaded.preview_raw);
                self.install_raw_edit_timer(loaded.editing_time_ms);
                self.preview.program_template = Some(loaded.pipeline.program_template());
                self.preview.gpu_pipeline =
                    Some(self.present_pipeline(loaded.pipeline, render_state).into());
                self.develop.review = loaded.review;
                self.develop.exposure = loaded.exposure;
                self.develop.geometry = loaded.geometry.sanitized();
                self.develop_ui.crop_constraint_reference = None;
                self.develop_ui.set_crop_tool(CropTool::Crop);
                self.develop_ui.perspective_guides.clear();
                self.develop.geometry_revision = 0;
                self.export.carousel.reset_for_new_photo();
                self.masks.stack = loaded.masks;
                self.install_remove_edits(Arc::new(loaded.remove));
                self.ai.update_needed = loaded.ai_masks_need_update;
                // A photo reopened with another camera profile is another
                // image to the models.
                self.masks.clear_generated_caches();
                self.masks.quality_changed = calibraw_ai::AiFeatureSet::EMPTY;
                self.rehydrate_restored_mask_state();
                self.ai.update_needed |= loaded.ai_masks_need_update;
                if loaded.mask_source.is_some() {
                    self.masks.source_cache = loaded.mask_source;
                }
                self.ai.people.analysis = loaded.people_analysis;
                self.preview.reset_view_keeping(kept_view);
                self.preview.original_rendered_state = None;
                self.preview.detail = None;
                self.preview.navigation = None;
                self.preview.detail_pending_stage = None;
                self.preview.navigation_pending_stage = None;
                self.preview.detail_urgent = false;
                self.masks.detail_dirty_layers.fill(false);
                self.masks.navigation_dirty_layers.fill(false);
                self.masks.dirty_layers.fill(false);
                self.develop.lens_correction = loaded.lens_correction;
                self.develop.lens_correction_dirty = false;
                self.develop.hot_pixels_removed = loaded.hot_pixels_removed;
                self.develop.hot_pixels_failed = None;
                self.ui.missing_lens_profile_prompt = None;
                self.develop_ui.manual_lens_dialog = None;
                if loaded.lens_profile_missing && !self.document_load_is_background() {
                    if let Some(raw) = self.develop.original_raw.clone() {
                        self.prompt_for_missing_lens_profile(&raw);
                    }
                }
                self.preview.lens_original_cache = None;
                self.preview.lens_corrected_cache = None;
                self.keep_installed_source(self.preview.quality);
                // The open worker rendered the edit with its switches applied.
                // The look is taken again now that the photo's own switches are
                // in place: installing the LUT above read the Camera match and
                // LUT switches of the photo open before.
                self.develop.target_exposure = self.preview_exposure();
                self.develop.target_look = self.preview_look();
                self.develop.target_local_white_balance = self.preview_local_white_balance();
                self.preview.pending_stage = None;
                // The batch that opened the photo asked about its edits, or
                // reports them.
                let batch_photo = batch_owned_load && self.caps().has_media_library();
                let mut warning = loaded
                    .sidecar_unreadable
                    .as_ref()
                    .filter(|_| !batch_photo)
                    .map(|error| {
                        tr_fmt(
                            "Could not load this RAW's sidecar; using default edits: {error}",
                            &[("error", error)],
                        )
                    });
                if let Some(other) = &loaded.sidecar_warning {
                    append_notice(&mut warning, other);
                }
                match warning {
                    Some(warning) if warning != sidecar_migrated_notice() => {
                        self.report_error(ErrorKind::PhotoOpenedWithProblems, warning);
                    }
                    warning => self.ui.notice = warning,
                }
                self.report_camera_profile_limit();
                crate::app::preview_visibility::PreviewVisibility::edit_installed(&self.egui_ctx);
                self.reset_edit_history();
                if let Some(history) = loaded.history {
                    self.persistence.history.install_saved(history);
                }
                if let Some(start) = loaded.start {
                    self.persistence.document_start = start;
                }
                if let Some(known) = loaded.known_edits {
                    self.persistence.known_edits = known;
                }
                if let Some(snapshots) = loaded.snapshots {
                    self.persistence.snapshots.install(snapshots);
                }
                self.install_sidecar_target(
                    loaded.sidecar_target,
                    loaded.document_generation,
                    loaded.sidecar_needs_rewrite,
                );
                self.cancel_document_bound_foreground_operation();
                self.resume_persisted_ai_denoise();
                if loaded.starts_unedited && !self.document_load_is_background() {
                    self.apply_new_photo_preset(frame);
                }
                self.settle_document_start();
                log::info!("loaded RAW preview for {}", loaded.label);
                if self.caps().has_folders() && !self.document_load_is_background() {
                    self.queue_neighbour_prefetch();
                }
                self.on_library_ai_mask_refresh_load_finished(true, frame);
                if batch_owned_load {
                    self.on_library_batch_photo_opened(loaded.sidecar_unreadable.as_deref(), frame);
                }
            }
            Err(error) => {
                self.report_error(
                    ErrorKind::OpenPhoto,
                    tr_fmt(
                        "Failed to decode or render the photo: {message}",
                        &[("message", &error.message)],
                    ),
                );
                let interactive_open = !self.document_load_is_background();
                if let Some(format) = error.unsupported.filter(|_| interactive_open) {
                    self.ui.unsupported_file_dialog = Some(UnsupportedFileDialog {
                        label: error.label.clone(),
                        detail: error.message.clone(),
                        format,
                    });
                }
                log::error!("RAW load failed: {}", error.message);
                self.on_library_ai_mask_refresh_load_finished(false, frame);
                if batch_owned_load {
                    self.on_library_batch_load_finished(false, frame);
                }
            }
        }
        // The decode's intermediate buffers and the previous document are freed.
        self.platform.release_free_memory();
    }

    /// Whether a finished load belongs to the library batch export. Folder
    /// batches check their own progress; a media-library batch marks the open
    /// it requested from the platform.
    fn take_batch_owned_load(&mut self) -> bool {
        if self.caps().has_media_library() {
            std::mem::take(&mut self.export.android_batch_load_pending)
        } else {
            true
        }
    }
}

impl CalibRawApp {
    pub(in crate::app) fn show_unsupported_file_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.ui.unsupported_file_dialog.clone() else {
            return;
        };

        let (title, explanation) = match dialog.format {
            UnsupportedFormat::Unknown => (
                tr("Unsupported RAW file"),
                tr(
                    "CalibRaw could not decode this file with the available RAW decoders. \
                    The camera or RAW variant may not be supported yet.",
                ),
            ),
            UnsupportedFormat::NikonHighEfficiency => (
                tr("Nikon HE and HE* not supported"),
                tr(
                    "CalibRaw cannot open Nikon HE and HE* RAW files because their format is \
                    patent-licensed. Photos saved as lossless compressed or uncompressed RAW \
                    open normally.",
                ),
            ),
        };
        let mut close = false;
        moduwu_design::Dialog::new("unsupported-file", title)
            .size(moduwu_design::DialogSize::Wide)
            .show_with_footer(
                ctx,
                |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(&dialog.label).strong()).wrap());
                    ui.label(explanation);
                    let details = tr("Technical details");
                    moduwu_design::disclosure(ui, details, details, false, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(&dialog.detail).monospace())
                                .wrap()
                                .selectable(true),
                        );
                    });
                },
                |ui| {
                    close |= moduwu_design::secondary_button(ui, tr("Close")).clicked();
                    if !close
                        && moduwu_design::dialog_keyboard_action(
                            ui,
                            moduwu_design::DialogKeyboard::CLOSE_ONLY,
                            false,
                        ) == moduwu_design::DialogAction::Cancel
                    {
                        close = true;
                    }
                },
            );

        if close {
            self.ui.unsupported_file_dialog = None;
        }
    }
}
