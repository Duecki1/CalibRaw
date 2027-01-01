use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::photo_label::{photo_label, photo_name};
use crate::pipeline::{AdjustmentGroup, FilmSettlement, FilmSource, PixelLayout, WhiteBalance};
use crate::sidecar::{BatchEdit, LensEditState, LensSource, PhotoFile, SidecarTarget};
use crate::ui::library::{LibraryAsset, LibraryAssetId};
use crate::ui::progress_dialog::{ProgressCancel, ProgressDialog, TaskDone};

/// Settings to apply to one or more photos.
#[derive(Clone, Copy)]
pub(crate) enum EditTransfer<'a> {
    /// Adjustments copied from another photo with Copy adjustments.
    Paste {
        clipboard: &'a AdjustmentClipboard,
        mode: AdjustmentPasteMode,
    },
    /// A preset at `amount` of its effect.
    Preset {
        preset: &'a crate::presets::Preset,
        amount: PresetAmount,
    },
    /// How the photos are read: as they are, or as film negatives to
    /// estimate ([`FilmSource::NegativeToEstimate`]).
    Film(FilmSource),
    /// The changes chosen with Batch edit.
    Batch(&'a BatchEdit),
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
            Self::Preset { preset, .. } => preset.selection(),
            Self::Film(_) => EditSelection {
                raw_processing: true,
                ..EditSelection::default()
            },
            Self::Batch(edit) => edit.selection(),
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
    /// white balance into later copies. A film negative to estimate and
    /// pasted detail settings that wait for a photo's own are settled on an
    /// open photo, and when a closed one is next decoded.
    fn apply(
        self,
        destination: &mut SidecarEditState,
        photo: TransferDestination<'_>,
    ) -> TransferApplied {
        // A preset's amount fades its edit between these two ends.
        let preset_start = matches!(self, Self::Preset { .. }).then(|| destination.clone());
        match self {
            Self::Paste { clipboard, mode } => crate::sidecar::transfer_edits(
                destination,
                &clipboard.edits,
                clipboard.selection,
                mode,
            ),
            Self::Preset { preset, .. } => preset.apply_to(destination),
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
            Self::Batch(edit) => edit.apply_to(destination, photo.has_sensor_data()),
        }
        let exposure = &mut destination.exposure;
        let settlement = match photo {
            TransferDestination::Open(raw) => {
                exposure.white_balance = raw.resolve_white_balance(exposure.white_balance);
                raw.settle_detail(exposure);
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
        if destination.exposure.film.negative().is_some() {
            destination.local_white_balance = None;
        }
        // Fading last leaves the other categories as the full transfer set
        // them. A closed photo has no `raw`, so its faded custom white
        // balance keeps the preset's (`ExposureParams::faded_from`).
        let preset = match (self, preset_start) {
            (Self::Preset { preset, amount }, Some(before)) => {
                let endpoints = PresetEndpoints {
                    before,
                    full: destination.clone(),
                };
                if !amount.is_full() {
                    let raw = match photo {
                        TransferDestination::Open(raw) => Some(raw),
                        TransferDestination::Closed { .. } => None,
                    };
                    *destination = fade_preset_edits(preset, &endpoints, amount, raw);
                }
                Some(endpoints)
            }
            _ => None,
        };
        TransferApplied { settlement, preset }
    }
}

/// What applying an [`EditTransfer`] left to settle or keep.
struct TransferApplied {
    settlement: FilmSettlement,
    /// The ends of a preset transfer, for its amount to change afterwards.
    preset: Option<PresetEndpoints>,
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

impl TransferDestination<'_> {
    /// Whether the photo has undemosaiced pixels, as far as is known of one
    /// that is not open.
    fn has_sensor_data(self) -> bool {
        match self {
            Self::Open(raw) => raw.pixel_layout() == PixelLayout::Mosaic,
            Self::Closed { raster } => !raster,
        }
    }
}

/// Where an edit transfer started. Changing the camera profile reopens the
/// photo; a Library action keeps the Library on screen while that happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditTransferOrigin {
    Library,
    Develop,
}

/// A Library photo with AI results to regenerate.
#[derive(Clone, Debug)]
pub(crate) struct AiRefreshPhoto {
    pub(crate) asset: LibraryAsset,
    /// Its AI masks or scene depth are among them, not its AI denoise alone.
    pub(crate) masks_needed: bool,
}

/// The result of applying an [`EditTransfer`] to several Library photos.
#[derive(Debug, Default)]
pub(crate) struct LibraryEditTransferOutcome {
    pub(crate) completed: usize,
    pub(crate) saved: Vec<(LibraryAssetId, bool)>,
    /// Photos whose new edit has AI masks that must be regenerated, or AI
    /// denoise without a result.
    pub(crate) ai_refresh: Vec<AiRefreshPhoto>,
    pub(crate) failures: Vec<String>,
    /// The person stopped it, perhaps after the last photo.
    pub(crate) cancelled: bool,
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
        let TransferApplied {
            settlement: film,
            preset: preset_endpoints,
        } = transfer.apply(&mut merged, TransferDestination::Open(&raw));
        merged.lens = self.develop.lens_correction.settled(merged.lens);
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
        let pasted_camera_profile = CameraProfileChoice::from_saved(
            merged.camera_profile.as_deref(),
            self.preferences.camera_profile_folder.as_deref(),
        );

        let selection = transfer.selection();
        let replacing = transfer.replaces_all_categories();
        let adjustments_changed = selection.includes_exposure() || replacing;
        let geometry_changed = selection.geometry || replacing;
        let camera_profile_category_changed = selection.camera_profile || replacing;
        let look_lut_changed =
            (selection.lut || replacing) && merged.look_lut != self.develop.look_lut;
        let camera_match_changed = merged.camera_match != self.develop.camera_match;
        let local_wb_changed = merged.local_white_balance != self.develop.local_white_balance;
        let pipeline_adjustments_changed =
            adjustments_changed || geometry_changed || camera_profile_category_changed;
        let masks_changed = selection.includes_masks() || replacing;
        let lens_category_changed = selection.lens_correction || replacing;
        let lens_changed = lens_category_changed
            && (self.develop.lens_correction.enabled != merged.lens.enabled
                || self.develop.lens_correction.selected_maker != merged.lens.maker
                || self.develop.lens_correction.selected_model != merged.lens.model
                || self.develop.lens_correction.corrections != merged.lens.corrections()
                || self.develop.lens_correction.source != merged.lens.source);

        if masks_changed {
            let snapshots = self.persistence.snapshots.stored();
            crate::sidecar::preflight_mask_change(&merged.masks, snapshots).map_err(|error| {
                tr_fmt(
                    "The adjustments were not applied because the resulting edit could not be saved: {error}",
                    &[("error", &error)],
                )
            })?;
        }

        let ai_denoise_was_enabled = self.develop.exposure.ai_denoise_enabled;
        if adjustments_changed {
            if merged.exposure.source_reference() != self.develop.exposure.source_reference() {
                // The mask source renders the canonical edit.
                self.masks.forget_source();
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
        if local_wb_changed {
            self.install_local_white_balance(merged.local_white_balance.clone());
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
            self.develop.lens_correction.source = merged.lens.source;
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
        if let (EditTransfer::Preset { preset, .. }, Some(endpoints)) =
            (transfer, &preset_endpoints)
        {
            self.begin_preset_amount(preset, endpoints);
        }
        Ok(needs_ai_refresh)
    }

    /// Opens the photo again with its new camera profile and `edit_override`.
    pub(in crate::app) fn reload_current_after_edit_transfer(
        &mut self,
        frame: &eframe::Frame,
        profile_selection: CameraProfileChoice,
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
            custom_match: self.develop.custom_match.clone(),
        };

        match sidecar_target {
            SidecarTarget::Desktop(photo) => {
                self.reopen_desktop_with_camera_profile(photo, reload, frame);
            }
            SidecarTarget::Android(photo) => match self.request_library_document(&photo) {
                Ok(()) => self.android.pending_android_profile_reload = Some(reload),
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

    pub(crate) fn library_asset_is_current(&self, asset: &LibraryAsset) -> bool {
        self.photo_is_open(&asset.locator) && self.develop.loaded_raw.is_some()
    }

    /// Snapshot the open editor on its owning thread. The worker reads whether
    /// a sidecar exists, including edits that arrived from a linked folder.
    pub(crate) fn library_edit_reader(&mut self, assets: &[LibraryAsset]) -> LibraryEditReader {
        let open = assets
            .iter()
            .find(|asset| self.library_asset_is_current(asset))
            .map(|asset| {
                self.finish_mask_geometry_interaction();
                self.commit_edit_history_now();
                OpenEdit {
                    id: asset.id.clone(),
                    edits: self.capture_sidecar_edit_state(),
                    has_history: self.can_undo_edit(),
                }
            });
        LibraryEditReader {
            platform: Arc::clone(&self.platform),
            camera_match: self.camera_match_enabled(),
            automatic_lens: self.preferences.automatic_lens_correction,
            last_camera_profile: self.preferences.last_camera_profile.clone(),
            new_photo_preset: self
                .new_photo_preset()
                .cloned()
                .map(|preset| (preset, self.preset_amount())),
            open,
        }
    }
}

struct OpenEdit {
    id: LibraryAssetId,
    edits: SidecarEditState,
    has_history: bool,
}

pub(crate) struct LibraryEditReader {
    platform: Arc<dyn Platform>,
    camera_match: bool,
    automatic_lens: AutomaticLensCorrection,
    /// The camera profile a first open asks for, in its saved form.
    last_camera_profile: Option<PathBuf>,
    /// The preset a first open applies, at its amount.
    new_photo_preset: Option<(crate::presets::Preset, PresetAmount)>,
    open: Option<OpenEdit>,
}

impl LibraryEditReader {
    pub(crate) fn read(&mut self, asset: &LibraryAsset) -> Result<SidecarEditState, String> {
        let persisted = match &asset.locator {
            SidecarTarget::Desktop(photo) => desktop_library_sidecar_edits(photo)?,
            SidecarTarget::Android(photo) => self
                .platform
                .load_sidecar(photo)
                .map_err(|error| error.to_string())?
                .map(|loaded| loaded.edits),
        };
        if let Some(open) = self.open.take_if(|open| open.id == asset.id) {
            if persisted.is_none() && !open.has_history {
                return Ok(SidecarEditState {
                    camera_match: open.edits.camera_match,
                    ..crate::sidecar::default_edit_state()
                });
            }
            return Ok(open.edits);
        }
        Ok(persisted.unwrap_or_else(|| {
            let mut edits = crate::sidecar::default_edit_state();
            if self.camera_match && !library_asset_is_raster(asset) {
                edits.camera_match = crate::pipeline::camera_look::CameraMatch::PENDING_DEFAULT;
            }
            edits
        }))
    }

    /// The caller applies the open photo on the UI thread after these saves.
    pub(crate) fn transfer(
        &mut self,
        assets: Vec<LibraryAsset>,
        transfer: EditTransfer<'_>,
        steps: &JobSteps,
    ) -> LibraryEditTransferOutcome {
        let mut outcome = LibraryEditTransferOutcome::default();
        for asset in steps.each(assets) {
            let saved = (|| {
                let edits = self.read(&asset)?;
                let raster = library_asset_is_raster(&asset);
                let changed = self.transfer_to_closed(transfer, &edits, raster);
                let result = changed.as_ref().unwrap_or(&edits);
                let denoise_missing = result.exposure.ai_denoise_enabled
                    && !raster
                    && library_asset_ai_denoise_missing(&*self.platform, &asset);
                let masks_stale = result.ai_masks_need_update;
                let refresh = (masks_stale || denoise_missing)
                    .then(|| masks_stale || result.masks.scene_depth_missing());
                let Some(edits) = changed else {
                    return Ok((refresh, None));
                };
                let saved = match &asset.locator {
                    SidecarTarget::Desktop(photo) => {
                        let saved = crate::sidecar::save_desktop(photo, edits)
                            .map_err(|error| error.to_string())?;
                        crate::sidecar::invalidate_developed_thumbnail_cache(photo)?;
                        saved
                    }
                    SidecarTarget::Android(photo) => self
                        .platform
                        .save_sidecar(photo, edits)
                        .map_err(|error| error.to_string())?,
                };
                Ok::<_, String>((refresh, Some(saved.edited)))
            })();
            match saved {
                Ok((refresh, edited)) => {
                    outcome.completed += 1;
                    if let Some(edited) = edited {
                        outcome.saved.push((asset.id.clone(), edited));
                    }
                    if let Some(masks_needed) = refresh {
                        outcome.ai_refresh.push(AiRefreshPhoto {
                            asset,
                            masks_needed,
                        });
                    }
                }
                Err(error) => outcome
                    .failures
                    .push(format!("{}: {error}", photo_name(&asset.locator))),
            }
        }
        outcome.cancelled = steps.cancelled();
        outcome
    }

    /// `edits`, the edit of a photo that is not open, as `transfer` leaves it,
    /// or `None` when a batch edit changes nothing there. A batch edit goes on
    /// top of the photo's first-open defaults; what a paste, preset or film
    /// choice leaves is filled with them.
    fn transfer_to_closed(
        &self,
        transfer: EditTransfer<'_>,
        edits: &SidecarEditState,
        raster: bool,
    ) -> Option<SidecarEditState> {
        let photo = TransferDestination::Closed { raster };
        if let EditTransfer::Batch(edit) = transfer {
            let opened = self.as_first_opened(edits.clone(), photo);
            let mut changed = opened.clone();
            transfer.apply(&mut changed, photo);
            // A chosen lens correction is kept even where the photo would open
            // with it: the setting for new photos may change until then.
            let lens_chosen = edit.lens.is_some() && changed.lens != edits.lens;
            return (lens_chosen || changed != opened).then_some(changed);
        }
        let first_open = FirstOpenDefaults::awaited_by(edits, self.automatic_lens);
        let mut changed = edits.clone();
        transfer.apply(&mut changed, photo);
        // Without edits the photo would still open as if for the first time.
        if crate::sidecar::edit_state_has_adjustments(&changed) {
            first_open.leave_to_open(&mut changed, transfer.selection());
        }
        Some(changed)
    }

    /// `edits` with what the photo's first open adds. What depends on its file
    /// stays marked for that open ([`FirstOpenDefaults`]).
    fn as_first_opened(
        &self,
        mut edits: SidecarEditState,
        photo: TransferDestination<'_>,
    ) -> SidecarEditState {
        let unopened = !crate::sidecar::edit_state_has_adjustments(&edits);
        FirstOpenDefaults::awaited_by(&edits, self.automatic_lens)
            .leave_to_open(&mut edits, EditSelection::default());
        if !unopened {
            return edits;
        }
        // Only a RAW has camera profiles.
        if photo.has_sensor_data() {
            edits.camera_profile = self.last_camera_profile.clone();
        }
        if let Some((preset, amount)) = &self.new_photo_preset {
            let amount = *amount;
            EditTransfer::Preset { preset, amount }.apply(&mut edits, photo);
        }
        // Neither profile was chosen for this photo.
        edits.camera_profile_unchecked = edits.camera_profile.is_some();
        edits
    }
}

/// What a photo still takes from its first open, because it depends on the
/// file, which the Library does not decode: all of it while the photo has no
/// edits, afterwards what earlier transfers left.
struct FirstOpenDefaults {
    /// The automatic lens correction ([`LensSource::Automatic`]).
    lens: Option<LensEditState>,
    /// The detail defaults of its camera and ISO
    /// (`ExposureParams::detail_pending`).
    detail: bool,
}

impl FirstOpenDefaults {
    fn awaited_by(edits: &SidecarEditState, automatic_lens: AutomaticLensCorrection) -> Self {
        let unopened = !crate::sidecar::edit_state_has_adjustments(edits);
        Self {
            lens: if unopened {
                Some(automatic_lens.unopened_edit())
            } else {
                (edits.lens.source == LensSource::Automatic).then(|| edits.lens.clone())
            },
            detail: unopened || edits.exposure.detail_pending,
        }
    }

    /// Leaves to the photo's first open what `selection`, just transferred to
    /// `edits`, did not set.
    fn leave_to_open(self, edits: &mut SidecarEditState, selection: EditSelection) {
        if let Some(lens) = self.lens.filter(|_| !selection.lens_correction) {
            edits.lens = lens;
        }
        if self.detail
            && !selection
                .adjustment_groups
                .contains(AdjustmentGroup::Detail)
        {
            edits.exposure.detail_pending = true;
        }
    }
}

fn library_asset_ai_denoise_missing(platform: &dyn Platform, asset: &LibraryAsset) -> bool {
    match &asset.locator {
        SidecarTarget::Desktop(photo) => {
            platform.caps().has_folders()
                && !crate::sidecar::ai_denoise_path_for_raw(photo).is_file()
        }
        SidecarTarget::Android(photo) => platform
            .photo_companion_exists(photo, crate::sidecar::PhotoCompanion::AiDenoise)
            .map(|exists| !exists)
            .unwrap_or_else(|error| {
                log::warn!("{error}");
                false
            }),
    }
}

/// Whether a photo that is not open is a rendered photo or raster TIFF, and
/// so has no camera white-balance model. Android documents are judged by
/// name, so a raster TIFF there, like a RAW without colour metadata, has
/// its white balance reset when it is opened.
fn library_asset_is_raster(asset: &crate::ui::library::LibraryAsset) -> bool {
    match &asset.locator {
        SidecarTarget::Desktop(photo) => crate::pipeline::decodes_as_raster(photo.path())
            .unwrap_or_else(|error| {
                log::warn!("Could not identify {}: {error:#}", photo.path().display());
                false
            }),
        SidecarTarget::Android(_) => crate::pipeline::RenderedImageFormat::from_path(
            std::path::Path::new(&asset.display_name),
        )
        .is_some(),
    }
}

pub(super) fn desktop_library_sidecar_edits(
    photo: &PhotoFile,
) -> Result<Option<SidecarEditState>, String> {
    match crate::sidecar::load_desktop(photo) {
        Ok(loaded) => Ok(loaded.map(|loaded| loaded.edits)),
        Err(crate::sidecar::SidecarError::Invalid(error)) => {
            log::warn!(
                "ignoring invalid sidecar while handling library adjustments for {}: {error}",
                photo.path().display()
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
            let current = state.current.as_ref().map(|job| photo_name(&job.photo));
            (
                state.mask_completed + current_mask_progress,
                state.mask_total,
                state.failures.len(),
                current,
            )
        })
    }

    pub(crate) fn start_library_ai_mask_refresh(
        &mut self,
        photos: &[AiRefreshPhoto],
        frame: &eframe::Frame,
    ) {
        if photos.is_empty() {
            return;
        }
        if !self.can_start_library_ai_mask_refresh() {
            self.announce(
                tr("Finish the current editing operation or sidecar save before refreshing AI masks.")
                    .to_owned(),
            );
            return;
        }
        let pending = photos
            .iter()
            .map(|photo| LibraryAiMaskRefreshJob {
                photo: photo.asset.locator.clone(),
                masks_needed: photo.masks_needed,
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
            denoise_left_out: false,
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
                SidecarTarget::Desktop(source) => {
                    self.open_photo_file(source.clone(), None, frame);
                    // AI mask refresh owns this transition; activating interactively
                    // would cancel the refresh's document-bound operation.
                    self.ui.active_tab = AppTab::Library;
                    if self.develop.running_load.is_some() {
                        return;
                    }

                    if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                        state.failures.push(tr_fmt(
                            "{photo}: could not start photo load",
                            &[("photo", &photo_label(&job.photo))],
                        ));
                        complete_library_ai_mask_refresh_item(state);
                    }
                }
                // The platform opens the photo; its picker result continues the refresh.
                SidecarTarget::Android(target) => {
                    match self.request_library_document(target) {
                        Ok(()) => {
                            self.ui.notice = None;
                            self.ui.status =
                                tr_fmt("Opening {name}…", &[("name", &photo_name(&job.photo))]);
                            // AI mask refresh owns this transition; activating interactively
                            // would cancel the refresh's document-bound operation.
                            self.ui.active_tab = AppTab::Library;
                            return;
                        }
                        Err(error) => {
                            if let Some(state) = self.ai.library_mask_refresh.as_mut() {
                                state
                                    .failures
                                    .push(format!("{}: {error}", photo_name(&job.photo)));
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
            let label = photo_label(&current.photo);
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
            let denoise = denoise && !state.denoise_left_out;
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
            .map(|job| photo_label(&job.photo))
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
            .map(|job| photo_label(&job.photo))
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
                    self.enable_ai_denoise(AiJobOrigin::Requested);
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
                // A failed run turns AI denoise off; a declined one leaves it
                // without its result.
                if !self.develop.exposure.ai_denoise_enabled || self.open_photo_ai_denoise_missing()
                {
                    // The download was declined or failed, and the next photo
                    // would ask for it again.
                    if self.ai_download_needed(calibraw_ai::AiFeature::Denoise) {
                        self.leave_denoise_out_of_library_refresh(frame);
                        return;
                    }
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

    /// Goes on with the AI masks alone. This photo and those left keep AI
    /// denoise without its result until they are shown in Develop, and those
    /// that wait for nothing else are not opened now.
    fn leave_denoise_out_of_library_refresh(&mut self, frame: &eframe::Frame) {
        // The failed download turned it off here alone.
        if !self.develop.exposure.ai_denoise_enabled {
            self.develop.exposure.ai_denoise_enabled = true;
            self.develop.target_exposure.ai_denoise_enabled =
                self.preview_exposure().ai_denoise_enabled;
            self.note_edit_changed();
        }
        let Some(state) = self.ai.library_mask_refresh.as_mut() else {
            return;
        };
        state.denoise_left_out = true;
        state.pending.retain(|job| job.masks_needed);
        if let Some(job) = state.current.as_mut().filter(|job| job.masks_needed) {
            state.mask_total = state.mask_total.saturating_sub(usize::from(job.denoise));
            job.denoise = false;
            self.save_library_ai_refresh();
            return;
        }
        let dropped_runs = state.current.take().map_or(0, |job| job.ai_runs());
        state.mask_total = state.mask_total.saturating_sub(dropped_runs);
        self.start_next_library_ai_mask_refresh(frame);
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
        let failed = !state.failures.is_empty();
        let succeeded = state.completed.saturating_sub(state.failures.len());
        let mut missing = state.failures;
        if state.denoise_left_out {
            missing.push(tr("AI denoise was not applied").to_owned());
        }
        self.ui.active_tab = AppTab::Library;
        // The photo left open is not loaded again when it is shown in Develop,
        // which then asks for the result it lacks.
        self.ai.denoise_resume_pending |= self.open_photo_ai_denoise_missing();
        self.library.refresh(&self.egui_ctx);
        let summary = if cancelled {
            tr_fmt(
                "AI refresh cancelled after {completed}/{total} images.",
                &[("completed", &state.completed), ("total", &state.total)],
            )
        } else if missing.is_empty() {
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
                    ("failures", &missing.join(" · ")),
                ],
            )
        };
        self.library.set_status(summary.clone());
        if failed {
            self.report_error(ErrorKind::AiMaskRefresh, summary);
        } else {
            self.announce(summary);
        }
        self.egui_ctx.request_repaint();
    }
}

/// What a library job does, which its progress dialog says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LibraryJob {
    /// Reads and writes edits.
    Adjust,
    CreateFolder,
    /// Adds virtual copies.
    VirtualCopy,
    Rename,
    Delete,
    /// Stops showing a linked folder.
    Unlink,
    ClearThumbnails,
}

impl LibraryJob {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Adjust => tr("Adjustments"),
            Self::CreateFolder | Self::VirtualCopy | Self::Rename | Self::Delete | Self::Unlink => {
                tr("Library")
            }
            Self::ClearThumbnails => tr("Thumbnail cache"),
        }
    }

    pub(super) fn status(self) -> &'static str {
        match self {
            Self::Adjust => tr("Saving edits…"),
            Self::CreateFolder => tr("Creating folder…"),
            Self::VirtualCopy => tr("Creating virtual copy…"),
            Self::Rename => tr("Renaming…"),
            Self::Delete => tr("Deleting…"),
            Self::Unlink => tr("Unlinking folder…"),
            Self::ClearThumbnails => tr("Clearing…"),
        }
    }

    /// What the finished job is called, and where it says what it did. That can
    /// be that some or all of it failed, except for a job whose failure is an
    /// error dialog.
    pub(super) fn done(self) -> TaskDone {
        match self {
            Self::Adjust => TaskDone::LibraryStatus(tr("Adjustments finished")),
            Self::CreateFolder => TaskDone::LibraryStatus(tr("Folder creation finished")),
            Self::VirtualCopy => TaskDone::LibraryStatus(tr("Virtual copy creation finished")),
            Self::Rename => TaskDone::LibraryStatus(tr("Renaming finished")),
            Self::Delete => TaskDone::LibraryStatus(tr("Deletion finished")),
            Self::Unlink => TaskDone::LibraryStatus(tr("Library")),
            Self::ClearThumbnails => TaskDone::Notice(tr("Thumbnail cache cleared")),
        }
    }
}

/// A library job and what its dialog shows of it.
pub(super) struct RunningLibraryJob {
    job: LibraryJob,
    /// The photos of a job that can stop between them. One photo is changed in
    /// a step that cannot be stopped.
    steps: Option<JobSteps>,
    state: AdjustmentJob,
}

type FinishAdjustment = Box<dyn FnOnce(&mut CalibRawApp, &eframe::Frame, &egui::Context) + Send>;
type ReadAdjustments = Box<dyn FnOnce() -> FinishAdjustment + Send>;

enum AdjustmentJob {
    AfterSaves(ReadAdjustments),
    Running(mpsc::Receiver<FinishAdjustment>),
}

impl CalibRawApp {
    pub(crate) fn adjusting_photos(&self) -> bool {
        self.adjustment_job.is_some()
    }

    /// Older saves must reach the provider before a read/modify/write. Poll them
    /// between frames so Pause can still be acknowledged while the provider runs.
    pub(crate) fn queue_adjustment_job<T: Send + 'static>(
        &mut self,
        frame: &eframe::Frame,
        read: impl FnOnce() -> T + Send + 'static,
        finish: impl FnOnce(&mut CalibRawApp, &eframe::Frame, &egui::Context, T) + Send + 'static,
    ) {
        if self.caps().has_folders() {
            finish(self, frame, &self.egui_ctx.clone(), read());
            return;
        }
        self.start_library_job(LibraryJob::Adjust, read, finish);
    }

    /// [`Self::start_library_steps`], except that a single photo of a folder is
    /// done right away: several would hold up the frame on any storage.
    pub(crate) fn queue_library_steps<T: Send + 'static>(
        &mut self,
        job: LibraryJob,
        frame: &eframe::Frame,
        photos: usize,
        work: impl FnOnce(&JobSteps) -> T + Send + 'static,
        finish: impl FnOnce(&mut CalibRawApp, &eframe::Frame, &egui::Context, T) + Send + 'static,
    ) {
        if photos > 1 || !self.caps().has_folders() {
            self.start_library_steps(job, photos, work, finish);
        } else {
            let result = work(&JobSteps::new(photos));
            finish(self, frame, &self.egui_ctx.clone(), result);
        }
    }

    /// Runs `work` on a worker once the saves queued so far have been written,
    /// then `finish` with its result between two frames. A dialog says what
    /// `job` does and blocks the app until then.
    pub(crate) fn start_library_job<T: Send + 'static>(
        &mut self,
        job: LibraryJob,
        work: impl FnOnce() -> T + Send + 'static,
        finish: impl FnOnce(&mut CalibRawApp, &eframe::Frame, &egui::Context, T) + Send + 'static,
    ) {
        self.install_library_job(job, None, work, finish);
    }

    /// [`Self::start_library_job`] for a job that `work` does on `photos`
    /// photos with the steps it gets. With several, the dialog counts them and
    /// offers Cancel; `finish` runs also after that, with what was done.
    pub(crate) fn start_library_steps<T: Send + 'static>(
        &mut self,
        job: LibraryJob,
        photos: usize,
        work: impl FnOnce(&JobSteps) -> T + Send + 'static,
        finish: impl FnOnce(&mut CalibRawApp, &eframe::Frame, &egui::Context, T) + Send + 'static,
    ) {
        let steps = JobSteps::new(photos);
        let shown = (photos > 1).then(|| steps.clone());
        self.install_library_job(job, shown, move || work(&steps), finish);
    }

    fn install_library_job<T: Send + 'static>(
        &mut self,
        job: LibraryJob,
        steps: Option<JobSteps>,
        work: impl FnOnce() -> T + Send + 'static,
        finish: impl FnOnce(&mut CalibRawApp, &eframe::Frame, &egui::Context, T) + Send + 'static,
    ) {
        let state = AdjustmentJob::AfterSaves(Box::new(move || {
            let result = work();
            Box::new(move |app, frame, ctx| finish(app, frame, ctx, result))
        }));
        self.adjustment_job = Some(RunningLibraryJob { job, steps, state });
        // The status the job leaves is its own report (`LibraryJob::done`).
        self.library.set_status("");
        self.egui_ctx.request_repaint();
    }

    pub(super) fn poll_adjustment_job(&mut self, frame: &eframe::Frame) {
        match self.adjustment_job.as_ref() {
            Some(RunningLibraryJob {
                state: AdjustmentJob::AfterSaves(_),
                ..
            }) if !self.library.review_saves_pending()
                && self.persistence.sidecar_in_flight.is_none()
                && self.persistence.sidecar_pending.is_empty() =>
            {
                let Some(RunningLibraryJob {
                    job,
                    steps,
                    state: AdjustmentJob::AfterSaves(work),
                }) = self.adjustment_job.take()
                else {
                    return;
                };
                self.adjustment_job = Some(RunningLibraryJob {
                    job,
                    steps,
                    state: AdjustmentJob::Running(spawn_ui_worker(&self.egui_ctx, work)),
                });
            }
            Some(RunningLibraryJob {
                job,
                state: AdjustmentJob::Running(receiver),
                ..
            }) => {
                let job = *job;
                let result = receiver.try_recv();
                if matches!(result, Err(mpsc::TryRecvError::Empty)) {
                    return;
                }
                self.adjustment_job = None;
                match result {
                    Ok(finish) => finish(self, frame, &self.egui_ctx.clone()),
                    Err(_) => self.report_error(
                        ErrorKind::LibraryAdjustments,
                        tr_fmt(
                            "The {action} worker stopped unexpectedly.",
                            &[("action", &job.title())],
                        ),
                    ),
                }
            }
            _ => {}
        }
    }

    /// The blocking dialog of the running library job.
    pub(super) fn show_library_job_dialog(&mut self, ctx: &egui::Context) {
        let Some(RunningLibraryJob { job, steps, .. }) = self.adjustment_job.as_ref() else {
            return;
        };
        let (job, steps) = (*job, steps.clone());
        let (progress, cancel) = match &steps {
            Some(steps) => {
                let (done, total) = steps.done();
                (
                    ForegroundProgress::units(done as u64, total as u64, None, job.status()),
                    if steps.cancelled() {
                        ProgressCancel::Stopping
                    } else {
                        ProgressCancel::Offered
                    },
                )
            }
            None => (
                ForegroundProgress::indeterminate(job.status()),
                ProgressCancel::Unavailable,
            ),
        };
        let tip = self.progress_tip(ctx);
        let cancelled = ProgressDialog {
            id: "library-adjustment-progress",
            title: job.title(),
            tiles: None,
            progress: &progress,
            cancel,
            warning: None,
            tip,
            done: job.done(),
        }
        .show(ctx);
        if let Some(steps) = steps.filter(|_| cancelled) {
            steps.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_media_adjustments_leave_frames_free_until_the_worker_finishes() {
        let ctx = egui::Context::default();
        let caps = PlatformCaps::ANDROID;
        let mut app = CalibRawApp::from_performance_settings(
            &ctx,
            None,
            crate::performance_settings::PerformanceSettings::default_for(caps),
            crate::platform::fake::FakePlatform::new(caps),
        );
        let frame = eframe::Frame::_new_kittest();
        let (entered, running) = mpsc::channel();
        let (release, provider) = mpsc::channel();
        let (applied, completion) = mpsc::channel();
        let ui_thread = std::thread::current().id();
        app.queue_adjustment_job(
            &frame,
            move || {
                entered.send(std::thread::current().id()).unwrap();
                provider.recv_timeout(Duration::from_secs(5))
            },
            move |_, _, _, result| {
                applied
                    .send((std::thread::current().id(), result.unwrap()))
                    .unwrap();
            },
        );
        app.poll_adjustment_job(&frame);
        assert_ne!(
            running.recv_timeout(Duration::from_secs(5)).unwrap(),
            ui_thread
        );
        app.poll_adjustment_job(&frame);
        assert!(app.adjusting_photos());
        assert!(matches!(
            completion.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        release.send(42).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.adjusting_photos() && Instant::now() < deadline {
            app.poll_adjustment_job(&frame);
            std::thread::yield_now();
        }
        assert_eq!(completion.try_recv().unwrap(), (ui_thread, 42));
        assert!(!app.adjusting_photos());
    }
}
