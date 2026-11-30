use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{FilmSettlement, FilmSource, WhiteBalance};
use crate::ui::library::LibraryLocator;

/// Settings to apply to one or more photos.
#[derive(Clone, Copy)]
pub(crate) enum EditTransfer<'a> {
    /// Adjustments copied from another photo with Copy adjustments.
    Paste {
        clipboard: &'a AdjustmentClipboard,
        mode: AdjustmentPasteMode,
    },
    Preset(&'a crate::presets::Preset),
    /// How the photos are read: as they are, or as film negatives to
    /// estimate ([`FilmSource::NegativeToEstimate`]).
    Film(FilmSource),
}

impl EditTransfer<'_> {
    /// `destination`, the open photo's edit, as `self` would leave it, for
    /// previews that do not change the edit (`raw` is the open photo).
    pub(in crate::app) fn preview_on_open(
        self,
        destination: &mut SidecarEditState,
        raw: &LoadedRaw,
    ) {
        self.apply(destination, TransferDestination::Open(raw));
    }

    fn selection(self) -> EditSelection {
        match self {
            Self::Paste { clipboard, .. } => clipboard.selection,
            Self::Preset(preset) => preset.selection(),
            Self::Film(_) => EditSelection {
                raw_processing: true,
                ..EditSelection::default()
            },
        }
    }

    /// Whether every category is rewritten, selected or not.
    fn replaces_all_categories(self) -> bool {
        matches!(
            self,
            Self::Paste {
                mode: AdjustmentPasteMode::Replace,
                ..
            }
        )
    }

    /// Applies the transfer to the edits of `photo`, whose white balance then
    /// takes the form that photo keeps (`LoadedRaw::resolve_white_balance`).
    /// A photo without a white-balance model shows no white-balance controls
    /// and renders none, so it stays as shot instead of carrying a hidden
    /// white balance into later copies. A film negative to estimate is
    /// estimated on an open photo, and when a closed one is next decoded.
    fn apply(
        self,
        destination: &mut SidecarEditState,
        photo: TransferDestination<'_>,
    ) -> FilmSettlement {
        match self {
            Self::Paste { clipboard, mode } => crate::sidecar::transfer_edits(
                destination,
                &clipboard.edits,
                clipboard.selection,
                mode,
            ),
            Self::Preset(preset) => preset.apply_to(destination),
            Self::Film(film) => {
                // Mask sources develop the positive
                // (`ExposureParams::source_reference`).
                if destination.exposure.film != film
                    && !destination.masks.content_dependencies().is_empty()
                {
                    destination.ai_masks_need_update = true;
                }
                destination.exposure.film = film;
            }
        }
        let exposure = &mut destination.exposure;
        let settlement = match photo {
            TransferDestination::Open(raw) => {
                exposure.white_balance = raw.resolve_white_balance(exposure.white_balance);
                exposure.settle_film(raw, destination.geometry)
            }
            TransferDestination::Closed { raster: true } => {
                exposure.white_balance = WhiteBalance::AsShot;
                FilmSettlement::Unchanged
            }
            // Resolved when the photo is opened.
            TransferDestination::Closed { raster: false } => FilmSettlement::Unchanged,
        };
        // A camera look matches a camera RAW developed as a positive; a
        // rendered photo or a film negative takes no pasted one.
        let camera_match_applies = match photo {
            TransferDestination::Open(raw) => {
                crate::app::camera_match::camera_match_applies(raw, &destination.exposure)
            }
            TransferDestination::Closed { raster } => {
                !raster && destination.exposure.film.is_positive()
            }
        };
        if self.selection().camera_match && !camera_match_applies {
            destination.camera_match = crate::pipeline::camera_look::CameraMatch::Off;
        }
        settlement
    }
}

/// The photo an [`EditTransfer`] is applied to.
#[derive(Clone, Copy)]
enum TransferDestination<'a> {
    Open(&'a LoadedRaw),
    /// A photo that is not open. `raster` when it is certainly a rendered
    /// photo or raster TIFF, which has no white-balance model.
    Closed {
        raster: bool,
    },
}

/// Where an edit transfer started. Changing the camera profile reopens the
/// photo; a Library action keeps the Library on screen while that happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditTransferOrigin {
    Library,
    Develop,
}

/// The result of applying an [`EditTransfer`] to several Library photos.
#[derive(Debug, Default)]
pub(crate) struct LibraryEditTransferOutcome {
    pub(crate) completed: usize,
    /// Photos whose new edit has AI masks that must be regenerated, or AI
    /// denoise without a result.
    pub(crate) ai_refresh: Vec<crate::ui::library::LibraryAsset>,
    pub(crate) failures: Vec<String>,
}

impl CalibRawApp {
    /// Applies `transfer` to the open photo as one undoable edit. Returns
    /// whether AI masks must be regenerated.
    pub(crate) fn apply_edit_transfer_to_current(
        &mut self,
        transfer: EditTransfer<'_>,
        origin: EditTransferOrigin,
        frame: &eframe::Frame,
    ) -> Result<bool, String> {
        let Some(raw) = self
            .develop
            .loaded_raw
            .clone()
            .filter(|_| self.persistence.sidecar_target.is_some())
        else {
            return Err(tr("The destination image is not loaded.").to_owned());
        };

        self.finish_mask_geometry_interaction();
        self.commit_edit_history_now();
        let mut merged = self.capture_sidecar_edit_state();
        let film = transfer.apply(&mut merged, TransferDestination::Open(&raw));
        if film == FilmSettlement::NotFound {
            self.report_error(
                ErrorKind::Sampling,
                tr_fmt(
                    "Could not find a negative to invert in {photo}, so it is shown as it is.",
                    &[(
                        "photo",
                        &self
                            .develop
                            .current_label
                            .as_deref()
                            .unwrap_or(tr("the open photo")),
                    )],
                ),
            );
        }

        let previous_camera_profile = self.develop.selected_camera_profile.clone();
        let pasted_camera_profile = merged.camera_profile.as_ref().and_then(|relative| {
            self.preferences
                .camera_profile_folder
                .as_ref()
                .map(|root| root.join(relative))
        });

        let selection = transfer.selection();
        let replacing = transfer.replaces_all_categories();
        let adjustments_changed = selection.includes_exposure() || replacing;
        let geometry_changed = selection.geometry || replacing;
        let camera_profile_category_changed = selection.camera_profile || replacing;
        let look_lut_changed =
            (selection.lut || replacing) && merged.look_lut != self.develop.look_lut;
        let camera_match_changed = merged.camera_match != self.develop.camera_match;
        let pipeline_adjustments_changed =
            adjustments_changed || geometry_changed || camera_profile_category_changed;
        let masks_changed = selection.includes_masks() || replacing;
        let lens_category_changed = selection.lens_correction || replacing;
        let lens_changed = lens_category_changed
            && (self.develop.lens_correction.enabled != merged.lens.enabled
                || self.develop.lens_correction.selected_maker != merged.lens.maker
                || self.develop.lens_correction.selected_model != merged.lens.model
                || self.develop.lens_correction.corrections != merged.lens.corrections()
                || self.develop.lens_correction.manual != merged.lens.manual);

        if masks_changed {
            crate::sidecar::preflight_mask_change(&merged.masks).map_err(|error| {
                tr_fmt(
                    "The adjustments were not applied because the resulting edit could not be saved: {error}",
                    &[("error", &error)],
                )
            })?;
        }

        let ai_denoise_was_enabled = self.develop.exposure.ai_denoise_enabled;
        if adjustments_changed {
            if merged.exposure.film != self.develop.exposure.film {
                // The mask source develops the positive.
                self.masks.source_cache = None;
            }
            self.develop.exposure = merged.exposure;
            self.develop.exposure.sanitize_tone_curves();
        }
        if !ai_denoise_was_enabled && self.develop.exposure.ai_denoise_enabled {
            // Ask about applying the pasted AI denoise once the image is shown.
            self.ai.denoise_resume_pending = true;
        }
        if geometry_changed {
            self.develop.geometry = merged.geometry.sanitized();
            self.develop_ui.crop_constraint_reference = None;
            self.note_geometry_changed();
        }
        if camera_profile_category_changed {
            self.develop.selected_camera_profile = pasted_camera_profile.clone();
        }
        if look_lut_changed {
            self.install_look_lut(merged.look_lut.clone());
            self.note_edit_changed();
        }
        if camera_match_changed {
            self.install_camera_match(merged.camera_match.clone());
            self.note_edit_changed();
        }
        if pipeline_adjustments_changed {
            self.note_edit_changed();
            self.ai.update_needed |= merged.ai_masks_need_update;
        }

        if masks_changed {
            self.masks.stack = Arc::unwrap_or_clone(merged.masks);
            self.ai.update_needed = merged.ai_masks_need_update;
            self.rehydrate_restored_mask_state();
            self.ai.update_needed |= merged.ai_masks_need_update;
            self.mark_all_mask_layers_dirty();
        }

        if lens_category_changed {
            self.develop.lens_correction.enabled = merged.lens.enabled;
            self.develop.lens_correction.corrections = merged.lens.corrections();
            self.develop.lens_correction.selected_maker = merged.lens.maker;
            self.develop.lens_correction.selected_model = merged.lens.model;
            self.develop.lens_correction.manual = merged.lens.manual;
            if lens_changed {
                self.note_lens_correction_changed_for_masks();
                self.ai.update_needed |= merged.ai_masks_need_update;
                self.mark_lens_correction_dirty();
            }
        }

        if pipeline_adjustments_changed && !lens_changed {
            self.mark_pipeline_dirty();
        }

        self.commit_edit_history_now();
        self.queue_explicit_sidecar_save();
        let needs_ai_refresh = self.ai_update_needed();
        if camera_profile_category_changed && previous_camera_profile != pasted_camera_profile {
            let edit_override = self.capture_sidecar_edit_state();
            self.reload_current_after_edit_transfer(
                frame,
                pasted_camera_profile,
                edit_override,
                origin,
            );
        }
        Ok(needs_ai_refresh)
    }

    fn reload_current_after_edit_transfer(
        &mut self,
        frame: &eframe::Frame,
        profile_selection: Option<PathBuf>,
        edit_override: SidecarEditState,
        origin: EditTransferOrigin,
    ) {
        let Some(sidecar_target) = self.persistence.sidecar_target.clone() else {
            return;
        };
        let reload = ProfileReload {
            camera_profile: profile_selection,
            edits: edit_override,
            view: None,
        };

        match sidecar_target {
            crate::sidecar::SidecarTarget::Desktop { raw_path } => {
                self.reopen_desktop_with_camera_profile(raw_path, reload, frame);
            }
            crate::sidecar::SidecarTarget::Android {
                raw_uri,
                display_name,
            } => match self.platform.open_library_document(&raw_uri, &display_name) {
                Ok(()) => {
                    self.android.pending_android_profile_reload = Some(reload);
                    self.android.picker_pending = true;
                }
                Err(error) => {
                    self.report_error(ErrorKind::LibraryAdjustments, tr_fmt(
                        "The adjustments were applied, but the camera profile could not be reloaded: {error}",
                        &[("error", &error)],
                    ));
                    return;
                }
            },
        }

        if origin == EditTransferOrigin::Library {
            // Reload in the background without the interactive tab-exit side
            // effects of leaving Develop.
            self.ui.active_tab = AppTab::Library;
        }
    }

    pub(in crate::app) fn library_asset_is_current(
        &self,
        asset: &crate::ui::library::LibraryAsset,
    ) -> bool {
        match &asset.locator {
            LibraryLocator::Desktop(path) => {
                self.develop.current_path.as_deref() == Some(path.as_path())
                    && self.develop.loaded_raw.is_some()
            }
            LibraryLocator::Android { uri } => {
                matches!(
                    self.persistence.sidecar_target.as_ref(),
                    Some(crate::sidecar::SidecarTarget::Android {
                        raw_uri: current_uri,
                        display_name: current_name,
                    }) if current_uri == uri && current_name == &asset.display_name
                ) && self.develop.loaded_raw.is_some()
            }
        }
    }

    fn library_asset_edit_state(
        &mut self,
        asset: &crate::ui::library::LibraryAsset,
    ) -> Result<SidecarEditState, String> {
        let persisted = match &asset.locator {
            LibraryLocator::Desktop(path) => desktop_library_sidecar_edits(path)?,
            LibraryLocator::Android { uri } => self
                .platform
                .load_sidecar(uri, &asset.display_name)
                .map_err(|error| error.to_string())?
                .map(|loaded| loaded.edits),
        };

        if self.library_asset_is_current(asset) {
            self.finish_mask_geometry_interaction();
            self.commit_edit_history_now();
            if persisted.is_none() && !self.can_undo_edit() {
                // Untouched, with the Camera match it opened with.
                return Ok(SidecarEditState {
                    camera_match: self.develop.camera_match.clone(),
                    ..crate::sidecar::default_edit_state()
                });
            }
            return Ok(self.capture_sidecar_edit_state());
        }
        Ok(persisted.unwrap_or_else(|| self.first_open_edit_state(asset)))
    }

    /// The edits of a photo without a sidecar, as its first open would give
    /// them: the defaults, with Camera match pending at the default amount
    /// while the setting is on and the photo is not a rendered one, so a copy
    /// carries it and a paste or preset keeps it.
    fn first_open_edit_state(&self, asset: &crate::ui::library::LibraryAsset) -> SidecarEditState {
        let mut edits = crate::sidecar::default_edit_state();
        if self.camera_match_enabled() && !library_asset_is_raster(asset) {
            edits.camera_match = crate::pipeline::camera_look::CameraMatch::PENDING_DEFAULT;
        }
        edits
    }

    fn save_library_asset_edit_state(
        &mut self,
        asset: &crate::ui::library::LibraryAsset,
        edits: SidecarEditState,
    ) -> Result<(), String> {
        // The open photo records the start Develop holds; others keep theirs.
        let current_start = self
            .library_asset_is_current(asset)
            .then(|| self.document_sidecar_start(&edits))
            .transpose()
            .map_err(|error| error.to_string())?;
        let saved = match &asset.locator {
            LibraryLocator::Desktop(path) => {
                let saved = match current_start {
                    Some(start) => crate::sidecar::save_desktop_with_editing_time(
                        path,
                        edits,
                        self.raw_editing_time_ms(),
                        start,
                    ),
                    None => crate::sidecar::save_desktop(path, edits),
                }
                .map_err(|error| error.to_string())?;
                crate::sidecar::invalidate_developed_thumbnail_cache(path)?;
                saved
            }
            LibraryLocator::Android { uri } => match current_start {
                Some(start) => self.platform.save_sidecar_with_review_and_editing_time(
                    uri,
                    &asset.display_name,
                    edits,
                    self.develop.review,
                    self.raw_editing_time_ms(),
                    start,
                ),
                None => self.platform.save_sidecar(uri, &asset.display_name, edits),
            }
            .map_err(|error| error.to_string())?,
        };
        self.library.show_saved_edit_state(&asset.id, saved.edited);
        Ok(())
    }

    pub(crate) fn library_adjustment_edit_count(
        &mut self,
        assets: &[crate::ui::library::LibraryAsset],
    ) -> (usize, Vec<String>) {
        let mut edited = 0usize;
        let mut failures = Vec::new();
        for asset in assets {
            match self.library_asset_edit_state(asset) {
                Ok(state) => {
                    if crate::sidecar::edit_state_has_adjustments(&state) {
                        edited += 1;
                    }
                }
                Err(error) => failures.push(format!("{}: {error}", asset.display_name)),
            }
        }
        (edited, failures)
    }

    pub(crate) fn copy_library_adjustments(
        &mut self,
        asset: &crate::ui::library::LibraryAsset,
    ) -> Result<(), String> {
        let edits = self.library_asset_edit_state(asset)?;
        self.library
            .install_adjustment_clipboard(edits, self.preferences.adjustment_copy_settings.into());
        Ok(())
    }

    /// Opens the dialog that chooses which settings of `asset` to copy.
    pub(crate) fn open_library_adjustment_copy_dialog(
        &mut self,
        asset: &crate::ui::library::LibraryAsset,
    ) -> Result<(), String> {
        let edits = self.library_asset_edit_state(asset)?;
        self.library.open_adjustment_copy_dialog(
            asset.clone(),
            edits,
            self.preferences.adjustment_copy_settings.into(),
        );
        Ok(())
    }

    /// Applies `transfer` to every photo in `assets`, saving each sidecar.
    pub(crate) fn apply_edit_transfer_to_library_assets(
        &mut self,
        assets: &[crate::ui::library::LibraryAsset],
        transfer: EditTransfer<'_>,
        frame: &eframe::Frame,
    ) -> LibraryEditTransferOutcome {
        let mut outcome = LibraryEditTransferOutcome::default();

        // The open photo reloads when its camera profile changes, so it goes last.
        let mut ordered_assets = assets.to_vec();
        ordered_assets.sort_by_key(|asset| self.library_asset_is_current(asset));

        for asset in &ordered_assets {
            let result = if self.library_asset_is_current(asset) {
                self.apply_edit_transfer_to_current(transfer, EditTransferOrigin::Library, frame)
                    .map(|needs_ai_refresh| {
                        needs_ai_refresh || self.open_photo_ai_denoise_missing()
                    })
            } else {
                (|| {
                    let mut destination = self.library_asset_edit_state(asset)?;
                    let raster = library_asset_is_raster(asset);
                    transfer.apply(&mut destination, TransferDestination::Closed { raster });
                    let needs_ai_refresh = destination.ai_masks_need_update
                        || (destination.exposure.ai_denoise_enabled
                            && !raster
                            && self.library_asset_ai_denoise_missing(asset));
                    self.save_library_asset_edit_state(asset, destination)?;
                    Ok(needs_ai_refresh)
                })()
            };

            match result {
                Ok(needs_ai_refresh) => {
                    outcome.completed += 1;
                    if needs_ai_refresh {
                        outcome.ai_refresh.push(asset.clone());
                    }
                }
                Err(error) => outcome
                    .failures
                    .push(format!("{}: {error}", asset.display_name)),
            }
        }
        outcome
    }

    pub(crate) fn paste_library_adjustments(
        &mut self,
        assets: &[crate::ui::library::LibraryAsset],
        mode: AdjustmentPasteMode,
        frame: &eframe::Frame,
    ) -> LibraryEditTransferOutcome {
        let Some(clipboard) = self.library.adjustment_clipboard.clone() else {
            return LibraryEditTransferOutcome {
                failures: vec![tr("Copy adjustments from an image first.").to_owned()],
                ..LibraryEditTransferOutcome::default()
            };
        };
        self.apply_edit_transfer_to_library_assets(
            assets,
            EditTransfer::Paste {
                clipboard: &clipboard,
                mode,
            },
            frame,
        )
    }
}

/// Whether a photo that is not open is a rendered photo or raster TIFF, and
/// so has no camera white-balance model. Android documents are judged by
/// name, so a raster TIFF there, like a RAW without colour metadata, has
/// its white balance reset when it is opened.
fn library_asset_is_raster(asset: &crate::ui::library::LibraryAsset) -> bool {
    match &asset.locator {
        LibraryLocator::Desktop(path) => {
            crate::pipeline::decodes_as_raster(path).unwrap_or_else(|error| {
                log::warn!("Could not identify {}: {error:#}", path.display());
                false
            })
        }
        LibraryLocator::Android { .. } => crate::pipeline::RenderedImageFormat::from_path(
            std::path::Path::new(&asset.display_name),
        )
        .is_some(),
    }
}

pub(super) fn desktop_library_sidecar_edits(
    raw_path: &std::path::Path,
) -> Result<Option<SidecarEditState>, String> {
    match crate::sidecar::load_desktop(raw_path) {
        Ok(loaded) => Ok(loaded.map(|loaded| loaded.edits)),
        Err(crate::sidecar::SidecarError::Invalid(error)) => {
            log::warn!(
                "ignoring invalid sidecar while handling library adjustments for {}: {error}",
                raw_path.display()
            );
            Ok(None)
        }
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn complete_library_ai_mask_refresh_item(state: &mut LibraryAiMaskRefreshState) {
    if let Some(job) = state.current.take() {
        state.completed += 1;
        state.mask_completed += job.ai_runs();
    }
}

impl CalibRawApp {
    pub(crate) fn can_start_library_ai_mask_refresh(&self) -> bool {
        let ready = self.ai.library_mask_refresh.is_none()
            && !self.foreground_operation_active()
            && !self.sidecar_save_in_progress();
        ready && !self.android.picker_pending
    }

    pub(crate) fn library_ai_mask_refresh_status(
        &self,
    ) -> Option<(usize, usize, usize, Option<String>)> {
        self.ai.library_mask_refresh.as_ref().map(|state| {
            let current_mask_progress = state.current.as_ref().map_or(0, |job| match state.phase {
                LibraryAiMaskRefreshPhase::Loading => 0,
                LibraryAiMaskRefreshPhase::Updating
                    if self.ai_update_needed() && !self.ai_update_busy() =>
                {
                    0
                }
                LibraryAiMaskRefreshPhase::Updating => job
                    .mask_targets
                    .saturating_sub(self.ai_update_remaining_runs()),
                LibraryAiMaskRefreshPhase::Denoising => job.mask_targets,
                LibraryAiMaskRefreshPhase::Saving => job.ai_runs(),
            });
            let current = state.current.as_ref().map(|job| job.photo.name());
            (
                state.mask_completed + current_mask_progress,
                state.mask_total,
                state.failures.len(),
                current,
            )
        })
    }

    pub(crate) fn start_library_ai_mask_refresh_paths(
        &mut self,
        paths: Vec<PathBuf>,
        frame: &eframe::Frame,
    ) {
        self.start_library_ai_mask_refresh(
            paths.into_iter().map(LibraryJobPhoto::File).collect(),
            frame,
        );
    }

    pub(crate) fn start_library_ai_mask_refresh_android(
        &mut self,
        targets: Vec<(String, String)>,
        frame: &eframe::Frame,
    ) {
        self.start_library_ai_mask_refresh(
            targets
                .into_iter()
                .map(|(uri, display_name)| {
                    LibraryJobPhoto::MediaLibrary(AndroidLibraryExportTarget { uri, display_name })
                })
                .collect(),
            frame,
        );
    }

    fn start_library_ai_mask_refresh(
        &mut self,
        photos: Vec<LibraryJobPhoto>,
        frame: &eframe::Frame,
    ) {
        if photos.is_empty() {
            return;
        }
        if !self.can_start_library_ai_mask_refresh() {
            self.ui.notice = Some(
                tr("Finish the current editing operation or sidecar save before refreshing AI masks.")
                    .to_owned(),
            );
            return;
        }
        let pending = photos
            .into_iter()
            .map(|photo| LibraryAiMaskRefreshJob {
                photo,
                mask_targets: 0,
                denoise: false,
            })
            .collect::<VecDeque<_>>();
        let total = pending.len();
        self.ai.library_mask_refresh = Some(LibraryAiMaskRefreshState {
            pending,
            current: None,
            phase: LibraryAiMaskRefreshPhase::Loading,
            total,
            completed: 0,
            mask_total: 0,
            mask_completed: 0,
            failures: Vec::new(),
            cancel_requested: false,
        });
        self.start_next_library_ai_mask_refresh(frame);
        self.egui_ctx.request_repaint();
    }

    pub(super) fn start_next_library_ai_mask_refresh(&mut self, frame: &eframe::Frame) {
        loop {
            let next = {
                let Some(state) = self.ai.library_mask_refresh.as_mut() else {
                    return;
                };
                if state.current.is_some() {
                    return;
                }
                (if state.cancel_requested {
                    state.pending.clear();
                    None
                } else {
                    state.pending.pop_front()
                })
                .inspect(|job| {
                    state.current = Some(job.clone());
                    state.phase = LibraryAiMaskRefreshPhase::Loading;
                })
            };

            let Some(job) = next else {
                self.finish_library_ai_mask_refresh();
                return;
            };

            match &job.photo {
                LibraryJobPhoto::File(source) => {
                    self.open_path(source.clone(), frame);
                    // AI mask refresh owns this transition; activating interactively
                    // would cancel the refresh's document-bound operation.
                    self.ui.active_tab = AppTab::Library;
                    if self.develop.load_receiver.is_some() {
                        return;
                    }

                    if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                        state.failures.push(tr_fmt(
                            "{photo}: could not start photo load",
                            &[("photo", &source.display())],
                        ));
                        complete_library_ai_mask_refresh_item(state);
                    }
                }
                // The platform opens the photo; its picker result continues the refresh.
                LibraryJobPhoto::MediaLibrary(target) => {
                    match self
                        .platform
                        .open_library_document(&target.uri, &target.display_name)
                    {
                        Ok(()) => {
                            self.android.picker_pending = true;
                            self.ui.notice = None;
                            self.ui.status =
                                tr_fmt("Opening {name}…", &[("name", &target.display_name)]);
                            // AI mask refresh owns this transition; activating interactively
                            // would cancel the refresh's document-bound operation.
                            self.ui.active_tab = AppTab::Library;
                            return;
                        }
                        Err(error) => {
                            if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                                state
                                    .failures
                                    .push(format!("{}: {error}", target.display_name));
                                complete_library_ai_mask_refresh_item(state);
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn on_library_ai_mask_refresh_load_finished(
        &mut self,
        success: bool,
        frame: &eframe::Frame,
    ) {
        let Some(state) = self.ai.library_mask_refresh.as_ref() else {
            return;
        };
        let Some(current) = state.current.as_ref() else {
            return;
        };

        let cancel_requested = self
            .ai
            .library_mask_refresh
            .as_ref()
            .is_some_and(|state| state.cancel_requested);
        if cancel_requested {
            if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                state.current = None;
            }
            self.start_next_library_ai_mask_refresh(frame);
            return;
        }

        if !success {
            let label = current.photo.label();
            if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                state
                    .failures
                    .push(tr_fmt("{label}: photo load failed", &[("label", &label)]));
                complete_library_ai_mask_refresh_item(state);
            }
            self.start_next_library_ai_mask_refresh(frame);
            return;
        }

        let mask_targets = self.masks.stack.content_dependencies().ai_run_count();
        let denoise = self.open_photo_ai_denoise_missing();
        if let Some(state) = self.ai.library_mask_refresh.as_mut() {
            let previous_runs = state
                .current
                .as_ref()
                .map_or(0, LibraryAiMaskRefreshJob::ai_runs);
            state.mask_total = state.mask_total.saturating_sub(previous_runs);
            if let Some(current) = state.current.as_mut() {
                current.mask_targets = mask_targets;
                current.denoise = denoise;
                state.mask_total = state.mask_total.saturating_add(current.ai_runs());
            }
            state.phase = LibraryAiMaskRefreshPhase::Updating;
        }
        self.request_ai_update(frame);
        // Completion is a background transition; skip the interactive
        // tab-exit side effects of `activate_tab`.
        self.ui.active_tab = AppTab::Library;
    }

    pub(super) fn complete_android_library_ai_mask_open_failure(
        &mut self,
        error: String,
        frame: &eframe::Frame,
    ) {
        let label = self
            .ai
            .library_mask_refresh
            .as_ref()
            .and_then(|state| state.current.as_ref())
            .map(|job| job.photo.label())
            .unwrap_or_else(|| tr("image").to_owned());
        if let Some(state) = self.ai.library_mask_refresh.as_mut() {
            if state.cancel_requested {
                state.current = None;
            } else {
                state.failures.push(format!("{label}: {error}"));
                complete_library_ai_mask_refresh_item(state);
            }
        }
        self.start_next_library_ai_mask_refresh(frame);
    }

    pub(crate) fn cancel_library_ai_mask_refresh(&mut self) {
        if let Some(state) = self.ai.library_mask_refresh.as_mut() {
            state.cancel_requested = true;
            state.pending.clear();
        }
        if self.content_job_active() || self.ai_denoise_running() {
            self.cancel_foreground_operation();
        }
        if self.ai_consent_is_for(calibraw_ai::AiFeature::Denoise) {
            self.ai.consent = None;
        }
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn poll_library_ai_mask_refresh(&mut self, frame: &eframe::Frame) {
        let cancel_now = self
            .ai
            .library_mask_refresh
            .as_ref()
            .is_some_and(|state| state.cancel_requested && state.current.is_none());
        if cancel_now {
            self.finish_library_ai_mask_refresh();
            return;
        }
        let phase = self
            .ai
            .library_mask_refresh
            .as_ref()
            .and_then(|state| state.current.as_ref().map(|_| state.phase));
        let Some(phase) = phase else {
            return;
        };
        let cancel_after_phase = self
            .ai
            .library_mask_refresh
            .as_ref()
            .is_some_and(|state| state.cancel_requested);
        let phase_idle = match phase {
            LibraryAiMaskRefreshPhase::Updating => !self.ai_update_busy(),
            LibraryAiMaskRefreshPhase::Denoising => !self.ai_denoise_running(),
            LibraryAiMaskRefreshPhase::Loading | LibraryAiMaskRefreshPhase::Saving => false,
        };
        if cancel_after_phase && phase_idle {
            if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                state.current = None;
            }
            self.start_next_library_ai_mask_refresh(frame);
            return;
        }

        let label = self
            .ai
            .library_mask_refresh
            .as_ref()
            .and_then(|state| state.current.as_ref())
            .map(|job| job.photo.label())
            .unwrap_or_else(|| tr("image").to_owned());

        match phase {
            LibraryAiMaskRefreshPhase::Loading => (),
            LibraryAiMaskRefreshPhase::Updating => {
                if self.ai_update_busy() {
                    return;
                }

                if self.ai_update_needed() {
                    let reason = self
                        .ui
                        .notice
                        .clone()
                        .unwrap_or_else(|| tr("AI results still need an update").to_owned());
                    if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                        state.failures.push(format!("{label}: {reason}"));
                        complete_library_ai_mask_refresh_item(state);
                    }
                    self.start_next_library_ai_mask_refresh(frame);
                    return;
                }

                let denoise = self
                    .ai
                    .library_mask_refresh
                    .as_ref()
                    .and_then(|state| state.current.as_ref())
                    .is_some_and(|job| job.denoise);
                if denoise && self.open_photo_ai_denoise_missing() {
                    if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                        state.phase = LibraryAiMaskRefreshPhase::Denoising;
                    }
                    // The user asked for the refresh, so a saved result or
                    // installed models start without a prompt; a download
                    // still asks first.
                    self.enable_ai_denoise(frame, AiJobOrigin::Requested);
                    self.ui.active_tab = AppTab::Library;
                    return;
                }
                self.save_library_ai_refresh();
            }
            LibraryAiMaskRefreshPhase::Denoising => {
                if self.ai_denoise_running()
                    || self.ai_consent_is_for(calibraw_ai::AiFeature::Denoise)
                {
                    return;
                }
                // A failed or declined run turns AI denoise off.
                if !self.develop.exposure.ai_denoise_enabled || self.open_photo_ai_denoise_missing()
                {
                    let reason = tr("AI denoise was not applied").to_owned();
                    if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                        state.failures.push(format!("{label}: {reason}"));
                        complete_library_ai_mask_refresh_item(state);
                    }
                    self.start_next_library_ai_mask_refresh(frame);
                    return;
                }
                self.save_library_ai_refresh();
            }
            LibraryAiMaskRefreshPhase::Saving => {
                if self.sidecar_save_in_progress() {
                    return;
                }

                let revision = self.edit_commit_revision();
                if self.persistence.sidecar_failed_revision == Some(revision) {
                    let reason =
                        self.ui.notice.clone().unwrap_or_else(|| {
                            tr("could not save regenerated AI masks").to_owned()
                        });
                    if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                        state.failures.push(format!("{label}: {reason}"));
                    }
                }

                if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                    complete_library_ai_mask_refresh_item(state);
                }
                self.start_next_library_ai_mask_refresh(frame);
            }
        }
    }

    fn save_library_ai_refresh(&mut self) {
        self.commit_edit_history_now();
        self.queue_explicit_sidecar_save();
        if let Some(state) = self.ai.library_mask_refresh.as_mut() {
            state.phase = LibraryAiMaskRefreshPhase::Saving;
        }
    }

    pub(super) fn finish_library_ai_mask_refresh(&mut self) {
        let Some(state) = self.ai.library_mask_refresh.take() else {
            return;
        };
        let cancelled = state.cancel_requested;
        let succeeded = state.completed.saturating_sub(state.failures.len());
        self.ui.active_tab = AppTab::Library;
        self.library.refresh(&self.egui_ctx);
        let summary = if cancelled {
            tr_fmt(
                "AI refresh cancelled after {completed}/{total} images.",
                &[("completed", &state.completed), ("total", &state.total)],
            )
        } else if state.failures.is_empty() {
            if succeeded == 1 {
                tr_fmt(
                    "Regenerated AI results for {count} image.",
                    &[("count", &succeeded)],
                )
            } else {
                tr_fmt(
                    "Regenerated AI results for {count} images.",
                    &[("count", &succeeded)],
                )
            }
        } else {
            tr_fmt(
                "Regenerated AI results for {succeeded} of {total} images. {failures}",
                &[
                    ("succeeded", &succeeded),
                    ("total", &state.total),
                    ("failures", &state.failures.join(" · ")),
                ],
            )
        };
        self.library.set_status(summary.clone());
        if state.failures.is_empty() {
            self.ui.notice = Some(summary);
        } else {
            self.report_error(ErrorKind::AiMaskRefresh, summary);
        }
        self.egui_ctx.request_repaint();
    }
}
