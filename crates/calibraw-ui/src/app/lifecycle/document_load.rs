//! Worker-thread half of opening a RAW document: read the sidecar, decode,
//! restore saved lens correction and AI-denoise results, and render the first
//! GPU preview. The UI-thread half lives in `documents.rs`.

use super::*;
use crate::app::camera_match::{CustomMatch, MatchSource, OpenPhotoFit};
use crate::app::processing_export::lens_correction_label;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::camera_look::{CameraLook, CameraMatch};
use crate::pipeline::{CardSwitch, FilmSettlement};
use crate::sidecar::{PhotoFile, SidecarStart, SidecarTarget};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

/// The load notice for edits migrated to the current sidecar format. It is
/// informational; every other load warning reports a problem.
pub(super) fn sidecar_migrated_notice() -> &'static str {
    tr("Loaded edits were migrated to the current sidecar format.")
}

/// A RAW file to open in Develop.
pub(crate) struct DocumentSource {
    pub(crate) path: PathBuf,
    pub(crate) label: String,
    pub(crate) sidecar_target: SidecarTarget,
    /// `path` is a private copy (an Android import) to delete once decoded.
    pub(crate) delete_after_decode: bool,
    /// Keeps a descriptor-backed `path` readable until decoding finishes.
    pub(crate) raw_fd_guard: Option<std::fs::File>,
}

impl DocumentSource {
    pub(crate) fn desktop(photo: PhotoFile, label: String) -> Self {
        Self {
            path: photo.path().to_owned(),
            sidecar_target: SidecarTarget::Desktop(photo),
            label,
            delete_after_decode: false,
            raw_fd_guard: None,
        }
    }

    /// The decoded file to delete afterwards, when `path` is a disposable copy.
    pub(super) fn disposable_copy(&self) -> Option<&Path> {
        (self.delete_after_decode && self.raw_fd_guard.is_none()).then_some(&self.path)
    }

    /// A path that stays valid after decoding, for later reloads.
    pub(super) fn persistent_path(&self) -> Option<PathBuf> {
        (!self.delete_after_decode && self.raw_fd_guard.is_none()).then(|| self.path.clone())
    }
}

/// Reopens the current document with a different camera profile while keeping
/// its in-memory edits instead of the saved sidecar.
pub(crate) struct ProfileReload {
    pub(crate) camera_profile: CameraProfileChoice,
    pub(crate) edits: SidecarEditState,
    /// The view the reopened document is shown at; the UI thread keeps it
    /// and the decode worker ignores it.
    pub(crate) view: Option<KeptView>,
    /// The Custom image tab of the Camera match card, which the photo keeps.
    pub(crate) custom_match: CustomMatch,
}

pub(super) struct CameraProfileSettings {
    pub(super) mode: CameraProfileMode,
    pub(super) folder: Option<PathBuf>,
    pub(super) last_used: Option<PathBuf>,
}

/// GPU programs that can be reused instead of compiling the preview anew.
/// Only the programs are carried: the previous document's graph is released
/// before this one's is allocated.
pub(super) struct PreviewProgramSources {
    pub(super) retained_template: Option<RawGpuProgramTemplate>,
    pub(super) shared_programs: Option<Arc<crate::pipeline::GpuProgramPrewarm>>,
}

/// Everything the decode worker needs, captured on the UI thread.
pub(super) struct DocumentLoadJob {
    pub(super) wait_for_save: Option<mpsc::Receiver<()>>,
    pub(super) source: DocumentSource,
    pub(super) profile_reload: Option<ProfileReload>,
    /// Editing time carried over when a profile reload replaces the sidecar
    /// edits of the document that is already open.
    pub(super) editing_time_override_ms: Option<u64>,
    pub(super) decoded_raws: DecodedRawCache,
    pub(super) decode_gate: Arc<RwLock<()>>,
    pub(super) document_generation: u64,
    pub(super) initial_exposure: ExposureParams,
    pub(super) preview_quality: PreviewQuality,
    pub(super) fitted_viewport_pixels: [u32; 2],
    pub(super) camera_profiles: CameraProfileSettings,
    /// Reads the edit's LUT; `None` without a LUT library.
    pub(super) luts: Option<crate::luts::LutSources>,
    /// A LUT that `luts` lacks is looked for in the linked folder once the
    /// photo is open, which reports it if it is not there either.
    pub(super) look_lut_sought: bool,
    /// Fit a camera look to photos that open without a sidecar.
    pub(super) camera_match: bool,
    pub(super) automatic_lens: AutomaticLensCorrection,
    pub(super) ai_denoise_result_path: Option<PathBuf>,
    pub(super) people_analysis_path: Option<PathBuf>,
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
    pub(super) programs: PreviewProgramSources,
    pub(super) platform: Arc<dyn Platform>,
    /// Set when another open replaced this one (`RunningLoad`).
    pub(super) cancelled: Arc<AtomicBool>,
}

/// The error of a decode given up because its open was replaced.
#[derive(Debug)]
struct LoadCancelled;

impl std::fmt::Display for LoadCancelled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("photo open was replaced")
    }
}

impl std::error::Error for LoadCancelled {}

/// Why the worker's steps after the decode stopped.
enum Stop {
    /// Another open replaced this one.
    Cancelled,
    Failed(String),
}

impl From<String> for Stop {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// Ends a replaced load before its decoded file is released: the Android
/// copy is deleted and the descriptor closed with `source`. Nothing receives
/// the failure, as the replaced load's receiver was dropped.
fn replaced_before_decode_finished(source: DocumentSource, open_started: Instant) -> LoadFailure {
    if let Some(copy) = source.disposable_copy() {
        remove_temporary_raw(copy);
    }
    replaced(source.label, open_started)
}

fn replaced(label: String, open_started: Instant) -> LoadFailure {
    calibraw_core::diagnostics::record(format!(
        "RAW open worker replaced after {:.3}s",
        open_started.elapsed().as_secs_f64()
    ));
    LoadFailure {
        label,
        message: LoadCancelled.to_string(),
        unsupported: None,
    }
}

type SidecarLookup = Result<Option<crate::sidecar::LoadedSidecar>, crate::sidecar::SidecarError>;

pub(super) fn run_document_load(job: DocumentLoadJob) -> Result<LoadedPreview, LoadFailure> {
    let open_started = Instant::now();
    let DocumentLoadJob {
        wait_for_save,
        source,
        profile_reload,
        editing_time_override_ms,
        decoded_raws,
        decode_gate,
        document_generation,
        initial_exposure,
        preview_quality,
        fitted_viewport_pixels,
        camera_profiles,
        luts,
        look_lut_sought,
        camera_match,
        automatic_lens,
        ai_denoise_result_path,
        people_analysis_path,
        device,
        queue,
        programs,
        platform,
        cancelled,
    } = job;
    let cancelled = || cancelled.load(Ordering::Acquire);
    // A load replaced while it waited for the load slot ends here.
    if cancelled() {
        return Err(replaced_before_decode_finished(source, open_started));
    }

    if let Some(wait) = wait_for_save {
        while let Err(mpsc::RecvTimeoutError::Timeout) =
            wait.recv_timeout(Duration::from_millis(50))
        {
            if cancelled() {
                return Err(replaced_before_decode_finished(source, open_started));
            }
        }
        if cancelled() {
            return Err(replaced_before_decode_finished(source, open_started));
        }
    }
    let sidecar_started = Instant::now();
    let loaded_sidecar = load_sidecar_for_target(&source.sidecar_target, &*platform);
    calibraw_core::diagnostics::record(format!(
        "RAW sidecar lookup finished in {:.3}s",
        sidecar_started.elapsed().as_secs_f64()
    ));
    let sidecar_review = loaded_sidecar
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .map(|loaded| loaded.review);
    // The photo may take its review from XMP.
    let review = match &source.sidecar_target {
        SidecarTarget::Desktop(file) => {
            crate::sidecar::xmp_review::resolve_photo_review(file, sidecar_review)
        }
        SidecarTarget::Android(photo) => {
            platform.resolve_photo_review(photo, sidecar_review, Some(&source.path))
        }
    };
    let (reload_profile, reload_edits, mut custom_match) = match profile_reload {
        Some(reload) => (
            Some(reload.camera_profile),
            Some(reload.edits),
            reload.custom_match,
        ),
        None => (None, None, CustomMatch::default()),
    };
    let profile_request =
        CameraProfileRequest::resolve(reload_profile, &loaded_sidecar, &camera_profiles);
    if cancelled() {
        return Err(replaced_before_decode_finished(source, open_started));
    }

    let decode_started = Instant::now();
    let decoded = decode_cached(
        &decoded_raws,
        &source,
        decode_request(profile_request.choice.clone(), &camera_profiles),
        &decode_gate,
        DecodePriority::Interactive,
        &cancelled,
    );
    // A decode that finished stays cached, so opening the photo again is
    // instant; one given up at the gate returned `LoadCancelled`.
    if cancelled() {
        return Err(replaced_before_decode_finished(source, open_started));
    }
    let unsupported_format = decoded.as_ref().err().and_then(UnsupportedFormat::of);
    match &decoded {
        Ok(decoded) => {
            calibraw_core::diagnostics::record(format!(
                "RAW decode ready in {:.3}s",
                decode_started.elapsed().as_secs_f64()
            ));
            calibraw_core::diagnostics::record_raw("Decoded RAW", &decoded.original);
        }
        Err(error) => calibraw_core::diagnostics::record(format!(
            "RAW decode failed after {:.3}s: {error:#}",
            decode_started.elapsed().as_secs_f64()
        )),
    }
    let source_path = source.persistent_path();
    // Photos that already have a sidecar are never matched automatically;
    // an unreadable one is replaced on save, but its edits were not this
    // version's to decide.
    let automatic_camera_match =
        camera_match && reload_edits.is_none() && matches!(loaded_sidecar, Ok(None));
    // Fitted whatever the setting: a match a reset or a paste turned on, and,
    // after a change of camera profile, the photo's match, whose look no
    // longer matches.
    let saved_pending_match = reload_edits.is_none()
        && matches!(&loaded_sidecar, Ok(Some(loaded)) if loaded.edits.camera_match.is_pending());
    let camera_match_refit = saved_pending_match
        || reload_edits
            .as_ref()
            .is_some_and(|edits| !edits.camera_match.is_off());
    let matches_image = match (&reload_edits, &loaded_sidecar) {
        (Some(edits), _) => Some(edits),
        (None, Ok(Some(loaded))) => Some(&loaded.edits),
        (None, _) => None,
    }
    .is_some_and(|edits| edits.camera_match.reference_image().is_some());
    // The embedded preview is read while the file is: for a fit to it as the
    // photo opens, and for one by hand later when the file will be gone.
    let camera_preview = decoded
        .as_ref()
        .ok()
        .filter(|decoded| !decoded.original.is_display_referred_raster())
        .filter(|_| {
            automatic_camera_match
                || (camera_match_refit && !matches_image)
                || source_path.is_none()
        })
        .and_then(|_| crate::app::camera_match::read_camera_preview(&source.path));
    if let Some(copy) = source.disposable_copy() {
        remove_temporary_raw(copy);
    }
    let DocumentSource {
        label,
        sidecar_target,
        raw_fd_guard,
        ..
    } = source;
    drop(raw_fd_guard);

    let snapshots = reload_edits.is_none().then(|| match &loaded_sidecar {
        Ok(Some(loaded)) => loaded.snapshots.clone(),
        Ok(None) | Err(_) => crate::sidecar::Snapshots::default(),
    });
    let (mut history, history_incomplete) = match (&loaded_sidecar, &decoded) {
        (Ok(Some(loaded)), Ok(_)) if reload_edits.is_none() && !loaded.history.is_empty() => {
            crate::app::edit_history::RestoredHistory::read(loaded, cancelled)
        }
        _ => (None, false),
    };
    let known_edits = reload_edits.is_none().then(|| match &loaded_sidecar {
        _ if history_incomplete => crate::sidecar::KnownEdits::incomplete_history(),
        Ok(Some(loaded)) => crate::sidecar::KnownEdits::new(loaded.stored),
        _ => crate::sidecar::KnownEdits::default(),
    });
    let sidecar_unreadable = loaded_sidecar
        .as_ref()
        .err()
        .filter(|_| reload_edits.is_none())
        .map(ToString::to_string);
    let edits = InitialEdits::resolve(
        reload_edits,
        editing_time_override_ms,
        loaded_sidecar,
        initial_exposure,
    );
    let result = (|| -> Result<LoadedPreview, Stop> {
        let stop_if_replaced = || {
            if cancelled() {
                Err(Stop::Cancelled)
            } else {
                Ok(())
            }
        };
        let decoded = decoded.map_err(|error| format!("{error:#}"))?;
        let original_raw = Arc::clone(&decoded.original);
        let InitialEdits {
            mut exposure,
            mut masks,
            remove,
            look_lut,
            local_white_balance,
            saved_lens,
            ai_masks_need_update,
            geometry,
            editing_time_ms,
            mut sidecar_warning,
            mut sidecar_needs_rewrite,
            starts_unedited,
            start,
            mut camera_match,
        } = edits;
        if history_incomplete {
            append_notice(
                &mut sidecar_warning,
                tr("Some history steps could not be restored."),
            );
        }
        original_raw.settle_detail(&mut exposure);
        // The form this photo keeps (`LoadedRaw::resolve_white_balance`): as
        // shot without a white-balance model, where older versions left pasted
        // shifts hidden, and a custom white balance limited to this camera.
        // Saved again when it changes.
        // migration: remove in v2.0.0 the conversion of offsets saved up to
        // v1.3 that also happens here (`WhiteBalance::LegacyOffset`).
        let white_balance = original_raw.resolve_white_balance(exposure.white_balance);
        if white_balance != exposure.white_balance {
            exposure.white_balance = white_balance;
            sidecar_needs_rewrite = true;
        }
        record_edit_state(&exposure, &masks);
        stop_if_replaced()?;
        // The edit's programs compile beside the corrections, analyses and
        // proxy below; the preview pipeline then finds them compiled or
        // waits for the ones still compiling. Not on constrained devices:
        // its second proxy and graph beside the open's would compete for
        // their small memory, and they render the preview on a worker anyway.
        if !platform.caps().constrained_memory() {
            compile_preview_programs_ahead(PreviewProgramsAhead {
                device: &device,
                queue: &queue,
                programs: &programs,
                original: &original_raw,
                preview_quality,
                fitted_viewport_pixels,
                exposure: exposure.applied(true),
                masks: &masks,
                geometry,
            });
        }

        let selected_camera_profile =
            profile_request.applied_profile(&camera_profiles, &original_raw);
        if profile_request.from_sidecar
            && profile_request.choice != CameraProfileChoice::Automatic
            && selected_camera_profile == CameraProfileChoice::Automatic
        {
            sidecar_needs_rewrite = true;
            append_notice(
                &mut sidecar_warning,
                tr("The saved camera profile was not found or did not match this camera; automatic profile selection was used instead."),
            );
        }

        // A missing LUT stays in the edit, so it applies again once the LUT is
        // imported; the photo renders without it.
        let look_lut_table =
            look_lut
                .as_ref()
                .and_then(|look| match luts.as_ref().map(|luts| luts.load(look)) {
                    Some(Ok(table)) => Some(table),
                    Some(Err(crate::luts::LutLibraryError::NotFound(_))) if look_lut_sought => None,
                    Some(Err(crate::luts::LutLibraryError::NotFound(_))) | None => {
                        append_notice(&mut sidecar_warning, &missing_look_lut_notice(look));
                        None
                    }
                    Some(Err(error)) => {
                        append_notice(
                            &mut sidecar_warning,
                            &tr_fmt(
                                "Could not read the LUT “{name}”: {error}",
                                &[("name", &look.name), ("error", &error)],
                            ),
                        );
                        None
                    }
                });
        let creative_look = look_lut
            .as_ref()
            .zip(look_lut_table.as_ref())
            .map(|(look, table)| {
                crate::luts::ResolvedLook::creative(Arc::clone(table), look.amount)
            });

        let (saved_lens, automatic_lens) = lens_to_open(saved_lens, automatic_lens);
        let lens_state_saved = saved_lens.is_some();
        let hot_pixels_removed = source_removes_hot_pixels(&exposure, &original_raw);
        stop_if_replaced()?;
        let (lens_correction, full_raw) = apply_saved_source_corrections(
            &decoded,
            hot_pixels_removed,
            saved_lens,
            automatic_lens,
            &mut sidecar_warning,
        );
        if let Some(history) = &mut history {
            history.settle(&original_raw, &lens_correction);
        }
        // A film negative the Library marked is estimated from this photo as
        // the Film negative card's Auto would, and saved.
        match exposure.settle_film(&full_raw, geometry) {
            FilmSettlement::Unchanged => {}
            FilmSettlement::Estimated => sidecar_needs_rewrite = true,
            FilmSettlement::NotFound => {
                sidecar_needs_rewrite = true;
                append_notice(
                    &mut sidecar_warning,
                    tr("No film negative was found to invert, so the photo is shown as it is."),
                );
            }
        }
        let lens_profile_missing = !lens_state_saved
            && automatic_lens.enabled
            && lens_correction.mode() != LensMode::BuiltIn
            && lens_correction.catalog.available
            && lens_correction.catalog.auto_match.is_none()
            && is_camera_raw_source(&original_raw, &label);
        stop_if_replaced()?;
        if let SidecarTarget::Android(photo) = &sidecar_target {
            use crate::sidecar::PhotoCompanion;
            for (companion, needed) in [
                (PhotoCompanion::AiDenoise, exposure.ai_denoise_enabled),
                (PhotoCompanion::PeopleAnalysis, masks.has_people_masks()),
            ] {
                if !needed {
                    continue;
                }
                if let Err(error) = platform.fetch_photo_companion(photo, companion) {
                    append_notice(
                        &mut sidecar_warning,
                        &tr_fmt(
                            "A saved AI result could not be read from the photo's folder ({error}). It will be made again if needed.",
                            &[("error", &error)],
                        ),
                    );
                }
            }
        }
        restore_ai_denoise_result(&full_raw, &exposure, ai_denoise_result_path.as_deref())?;
        let people_analysis =
            load_people_analysis(people_analysis_path.as_deref(), &masks, &full_raw, &remove);
        // The preview shows the edit with its switched-off cards at rest, as
        // every renderer does; the document keeps the edit as stored.
        let rendered_exposure = exposure.applied(lens_correction.enabled);
        let rendered_look = |creative: Option<crate::luts::ResolvedLook>,
                             camera: Option<&CameraLook>| {
            crate::luts::ResolvedLook::of_edit(
                creative.filter(|_| exposure.card_on(CardSwitch::Lut)),
                camera.filter(|_| exposure.card_on(CardSwitch::CameraMatch)),
            )
        };
        stop_if_replaced()?;
        prepare_highlight_analysis(&full_raw, &rendered_exposure);
        // A first open matches at the default amount, a refit at the amount
        // the photo had; either way the photo is fitted anew.
        if automatic_camera_match && starts_unedited {
            camera_match = CameraMatch::PENDING_DEFAULT;
        } else if camera_match_refit {
            camera_match = camera_match.awaiting_refit();
        }
        let match_source = MatchSource::of(camera_match.reference());
        let compared = (camera_match.is_pending()
            && crate::app::camera_match::camera_match_applies(&full_raw, &exposure))
        .then(|| {
            crate::app::camera_match::match_preview(camera_match.reference(), || {
                camera_preview.clone()
            })
        });
        if matches!(compared, Some(Ok(_))) {
            prepare_highlight_analysis(&full_raw, &exposure.source_reference());
        }

        stop_if_replaced()?;
        let preview_raw = build_preview_proxy(
            &full_raw,
            preview_quality,
            fitted_viewport_pixels,
            geometry,
            masks.masks.len(),
        );
        let rendered_local_wb = local_white_balance
            .as_ref()
            .filter(|_| exposure.card_on(CardSwitch::Color));
        let initial_look = rendered_look(creative_look.clone(), camera_match.look());
        let initial_params = GpuParams::new(&rendered_exposure, &masks, &preview_raw)
            .with_vignette_geometry(geometry)
            .with_look_lut(initial_look.as_ref())
            .with_local_white_balance(rendered_local_wb);
        stop_if_replaced()?;
        let pipeline = create_preview_pipeline(
            &device,
            &queue,
            &preview_raw,
            &initial_params,
            programs,
            masks.masks.len(),
        )?;
        stop_if_replaced()?;
        let fit = compared.map(|compared| {
            let preview = match compared {
                Ok(preview) => preview,
                Err(message) => return OpenPhotoFit::NotMatched(message),
            };
            let fit_started = Instant::now();
            let fit = crate::app::camera_match::fit_outcome(
                crate::app::camera_match::fit_on_pipeline(
                    &device,
                    &queue,
                    &pipeline,
                    &preview_raw,
                    &exposure,
                    &preview,
                    &cancelled,
                ),
                match_source,
            );
            calibraw_core::diagnostics::record(format!(
                "Camera match finished in {:.3}s",
                fit_started.elapsed().as_secs_f64()
            ));
            fit
        });
        // A photo without a look to match (no usable preview, a rendered
        // photo, a negative, a fit the guard rejects) is left without one; a
        // refit the guard rejects too, as the old profile's look no longer
        // matches.
        let (settled_match, match_report) =
            crate::app::camera_match::settle_opened_match(camera_match, fit, &mut custom_match);
        camera_match = settled_match;
        if let Some(report) = match_report {
            append_notice(&mut sidecar_warning, &report);
        }
        // The sidecar still says pending.
        sidecar_needs_rewrite |= saved_pending_match && !camera_match.is_pending();
        let look = rendered_look(creative_look, camera_match.look());
        stop_if_replaced()?;
        let mask_source = if needs_canonical_mask_source(&masks) {
            Some(reconstruct_canonical_mask_source(
                &pipeline,
                &device,
                &queue,
                &full_raw,
                &preview_raw,
                &exposure,
                &mut masks,
            )?)
        } else {
            None
        };
        let switched_masks = masks.has_cards_off().then(|| {
            let mut switched = masks.clone();
            switched.apply_card_switches();
            switched
        });
        let rendered_masks = switched_masks.as_ref().unwrap_or(&masks);
        stop_if_replaced()?;
        let mask_upload_started = Instant::now();
        CalibRawApp::upload_preview_masks(&pipeline, &queue, rendered_masks, &preview_raw)?;
        calibraw_core::diagnostics::record(format!(
            "Preview masks rasterized/uploaded in {:.3}s",
            mask_upload_started.elapsed().as_secs_f64()
        ));
        let params = GpuParams::new(&rendered_exposure, rendered_masks, &preview_raw)
            .with_vignette_geometry(geometry)
            .with_look_lut(look.as_ref())
            .with_local_white_balance(rendered_local_wb);
        stop_if_replaced()?;
        let render_started = Instant::now();
        pipeline
            .recompute_with_remove(
                &queue,
                &device,
                &params,
                RemoveSceneContext::full_frame(&remove, &full_raw, &rendered_exposure),
            )
            .map_err(|error| {
                tr_fmt(
                    "initial Remove scene integration failed: {error}",
                    &[("error", &format!("{error:#}"))],
                )
            })?;
        calibraw_core::diagnostics::record(format!(
            "Initial GPU preview dispatch submitted in {:.3}s",
            render_started.elapsed().as_secs_f64()
        ));
        calibraw_core::diagnostics::record(format!(
            "RAW open worker finished in {:.3}s",
            open_started.elapsed().as_secs_f64()
        ));

        // Kept only where the file cannot be read again later.
        let camera_preview = camera_preview.filter(|_| source_path.is_none());
        Ok(LoadedPreview {
            source_path,
            label: label.clone(),
            original_raw,
            full_raw,
            preview_raw,
            pipeline,
            review,
            exposure,
            masks,
            remove,
            ai_masks_need_update,
            mask_source,
            people_analysis,
            lens_correction,
            lens_profile_missing,
            hot_pixels_removed,
            sidecar_target,
            document_generation,
            sidecar_unreadable,
            sidecar_warning,
            // Opening a partially readable archive must not replace it with
            // just the steps we managed to restore.
            sidecar_needs_rewrite: sidecar_needs_rewrite && !history_incomplete,
            editing_time_ms,
            selected_camera_profile,
            look_lut,
            look_lut_table,
            local_white_balance,
            camera_match,
            custom_match,
            camera_preview,
            geometry,
            starts_unedited,
            start,
            known_edits,
            history,
            snapshots,
        })
    })();

    result.map_err(|stop| match stop {
        Stop::Cancelled => replaced(label, open_started),
        Stop::Failed(message) => {
            calibraw_core::diagnostics::record(format!(
                "RAW open worker failed after {:.3}s: {message}",
                open_started.elapsed().as_secs_f64()
            ));
            LoadFailure {
                label,
                message,
                unsupported: unsupported_format,
            }
        }
    })
}

/// What preparing a document ahead of its open needs, captured on the UI thread.
pub(super) struct AheadOfOpen {
    pub(super) platform: Arc<dyn Platform>,
    pub(super) decoded_raws: DecodedRawCache,
    pub(super) decode_gate: Arc<RwLock<()>>,
    pub(super) camera_profiles: CameraProfileSettings,
    pub(super) automatic_lens: AutomaticLensCorrection,
    pub(super) initial_exposure: ExposureParams,
    pub(super) program_template: Option<RawGpuProgramTemplate>,
}

/// Runs the work opening `photo` would wait for and the caches
/// keep: the decode, lens correction, highlight analysis and the GPU program
/// its edits select. It follows [`run_document_load`] step by step, so the
/// later open finds exactly what it asks for. `cancelled` is checked between
/// steps.
pub(super) fn prepare_ahead_of_open(
    context: &AheadOfOpen,
    photo: PhotoFile,
    cancelled: impl Fn() -> bool,
) -> anyhow::Result<()> {
    let source = DocumentSource::desktop(photo, String::new());
    let loaded_sidecar = load_sidecar_for_target(&source.sidecar_target, &*context.platform);
    let profile_request =
        CameraProfileRequest::resolve(None, &loaded_sidecar, &context.camera_profiles);
    let decoded = decode_cached(
        &context.decoded_raws,
        &source,
        decode_request(profile_request.choice, &context.camera_profiles),
        &context.decode_gate,
        DecodePriority::Background,
        &cancelled,
    )?;
    if cancelled() {
        return Ok(());
    }

    let InitialEdits {
        mut exposure,
        saved_lens,
        ..
    } = InitialEdits::resolve(None, None, loaded_sidecar, context.initial_exposure);
    decoded.original.settle_detail(&mut exposure);
    let (saved_lens, automatic_lens) = lens_to_open(saved_lens, context.automatic_lens);
    let (lens_correction, full_raw) = apply_saved_source_corrections(
        &decoded,
        source_removes_hot_pixels(&exposure, &decoded.original),
        saved_lens,
        automatic_lens,
        &mut None,
    );
    if cancelled() {
        return Ok(());
    }

    // As the open renders it, with its switched-off cards at rest.
    let rendered = exposure.applied(lens_correction.enabled);
    // With AI denoise the analysis reads the denoised image, which only the
    // open installs.
    if !exposure.ai_denoise_enabled {
        prepare_highlight_analysis(&full_raw, &rendered);
    }
    if let Some(template) = &context.program_template {
        template.compile_for_params(&GpuParams::new(&rendered, &MaskStack::default(), &full_raw));
    }
    Ok(())
}

/// The camera profile to request from the decoder.
struct CameraProfileRequest {
    choice: CameraProfileChoice,
    /// The document's sidecar holds a profile chosen for the photo, so a
    /// mismatch is reported.
    from_sidecar: bool,
}

impl CameraProfileRequest {
    fn resolve(
        reload_profile: Option<CameraProfileChoice>,
        sidecar: &SidecarLookup,
        settings: &CameraProfileSettings,
    ) -> Self {
        let folder = settings.folder.as_deref();
        if let Some(choice) = reload_profile {
            return Self {
                choice,
                from_sidecar: false,
            };
        }
        match sidecar {
            Ok(Some(loaded))
                if !loaded.history.is_empty()
                    || crate::sidecar::edit_state_has_adjustments(&loaded.edits) =>
            {
                Self {
                    choice: CameraProfileChoice::from_saved(
                        loaded.edits.camera_profile.as_deref(),
                        folder,
                    ),
                    from_sidecar: loaded.edits.camera_profile.is_some()
                        && !loaded.edits.camera_profile_unchecked,
                }
            }
            // No sidecar, or one without adjustments: start like a first import.
            Ok(_) => Self {
                choice: CameraProfileChoice::from_saved(settings.last_used.as_deref(), folder),
                from_sidecar: false,
            },
            Err(_) => Self {
                choice: CameraProfileChoice::Automatic,
                from_sidecar: false,
            },
        }
    }

    /// The choice as the decoder applied it to `raw`: automatic when it found no such
    /// profile for the camera.
    fn applied_profile(
        &self,
        settings: &CameraProfileSettings,
        raw: &LoadedRaw,
    ) -> CameraProfileChoice {
        let used = &raw.profile_color.profile_choice;
        let applied = match (&self.choice, used) {
            // The decoder substitutes the same-named profile of this camera for one saved
            // with another camera (`position_of_same_style`).
            (CameraProfileChoice::Dcp(requested), CameraProfileChoice::Dcp(used))
                if requested != used =>
            {
                settings.folder.as_deref().is_some_and(|root| {
                    crate::pipeline::profiles_share_style(root, requested, used)
                })
            }
            (requested, used) => requested == used,
        };
        if applied {
            used.clone()
        } else {
            CameraProfileChoice::Automatic
        }
    }
}

/// The decoder inputs that a camera profile `choice` resolves to.
pub(super) fn decode_request(
    choice: CameraProfileChoice,
    settings: &CameraProfileSettings,
) -> DecodeRequest {
    DecodeRequest {
        mode: settings.mode,
        folder: settings.folder.clone(),
        profile: choice,
    }
}

/// A decode of the document and the RAW it opens with: the decode with the
/// camera profile the document's request chooses.
struct RequestedDecode {
    decoded: Arc<DecodedRaw>,
    request: DecodeRequest,
    original: Arc<LoadedRaw>,
}

/// Whether a decode is the one the user waits for, or background work.
#[derive(Clone, Copy)]
enum DecodePriority {
    /// Runs alone under the decode gate.
    Interactive,
    /// Shares the decode gate with thumbnail decodes and yields to interactive ones.
    Background,
}

/// The decoded RAW for `source` and `request`, from the cache or decoded now.
/// A cached decode serves another camera-profile request without decoding
/// again, as long as it can match DCPs when `request` needs that.
fn decode_cached(
    cache: &DecodedRawCache,
    source: &DocumentSource,
    request: DecodeRequest,
    decode_gate: &RwLock<()>,
    priority: DecodePriority,
    cancelled: &dyn Fn() -> bool,
) -> anyhow::Result<RequestedDecode> {
    let key = DecodeKey::new(raw_cache_key_for_target(&source.sidecar_target), &request);
    // A decode that can match DCPs also serves the embedded matrix.
    let matching = DecodeKey {
        matches_dcps: true,
        ..key.clone()
    };
    let ready = (!key.matches_dcps)
        .then(|| cache.get_ready(&matching))
        .flatten();
    let decoded = match ready {
        Some(decoded) => decoded,
        None => cache.get_or_decode(&key, &request, || {
            let decode = || {
                let started = Instant::now();
                let raw = load_raw_file_with_profile_selection(
                    &source.path,
                    request.mode,
                    request.folder.as_deref(),
                    &request.profile,
                );
                calibraw_core::diagnostics::record(format!(
                    "RAW decoded in {:.3}s",
                    started.elapsed().as_secs_f64()
                ));
                raw
            };
            let poisoned = || anyhow::anyhow!(tr("RAW decode gate was poisoned"));
            // A replaced open gives up before and right after waiting for the
            // gate; its reservation is then removed and a caller waiting for
            // the same photo decodes itself (`get_or_decode`). A decode that
            // has started runs to the end: LibRaw's C API and Rawler have no
            // way to interrupt one.
            let give_up = || {
                if cancelled() {
                    Err(anyhow::Error::new(LoadCancelled))
                } else {
                    Ok(())
                }
            };
            give_up()?;
            match priority {
                DecodePriority::Interactive => {
                    let _exclusive = decode_gate.write().map_err(|_| poisoned())?;
                    give_up()?;
                    decode()
                }
                DecodePriority::Background => {
                    let _shared = decode_gate.read().map_err(|_| poisoned())?;
                    give_up()?;
                    decode()
                }
            }
        })?,
    };
    let original = decoded.original_for(&request)?;
    Ok(RequestedDecode {
        decoded,
        request,
        original,
    })
}

/// Runs the full-resolution highlight analysis `exposure` needs. Its result is
/// cached in `full_raw`, so preparing it ahead of an open is reused there.
fn prepare_highlight_analysis(full_raw: &LoadedRaw, exposure: &ExposureParams) {
    if full_raw.uses_highlight_model(exposure) {
        let highlight_started = Instant::now();
        full_raw.prime_highlight_model(exposure);
        calibraw_core::diagnostics::record(format!(
            "Full-resolution highlight analysis finished in {:.3}s",
            highlight_started.elapsed().as_secs_f64()
        ));
    }
}

/// The edit state a document opens with: a profile reload's in-memory edits,
/// the saved sidecar, or defaults.
struct InitialEdits {
    /// Documents without saved edits, and those the Library edited unread,
    /// still take the photo's own detail defaults (`LoadedRaw::settle_detail`).
    exposure: ExposureParams,
    masks: MaskStack,
    remove: RemoveEditState,
    look_lut: Option<crate::luts::LookLut>,
    local_white_balance: Option<Arc<crate::pipeline::LocalWhiteBalanceMap>>,
    saved_lens: Option<crate::sidecar::LensEditState>,
    ai_masks_need_update: bool,
    geometry: GeometryTransform,
    editing_time_ms: u64,
    sidecar_warning: Option<String>,
    sidecar_needs_rewrite: bool,
    starts_unedited: bool,
    /// `None` for a reload, which keeps the open photo's start.
    start: Option<DocumentStart>,
    camera_match: CameraMatch,
}

impl InitialEdits {
    fn resolve(
        reload_edits: Option<SidecarEditState>,
        editing_time_override_ms: Option<u64>,
        sidecar: SidecarLookup,
        default_exposure: ExposureParams,
    ) -> Self {
        if let Some(edits) = reload_edits {
            return Self {
                start: None,
                ..Self::from_edits(edits, editing_time_override_ms.unwrap_or(0), None, true)
            };
        }
        match sidecar {
            // A sidecar without adjustments (written by a rating or a reset)
            // opens like a first import, so per-camera defaults still apply.
            // It keeps the Camera match such a sidecar may hold (a reset's).
            Ok(Some(loaded))
                if loaded.history.is_empty()
                    && !crate::sidecar::edit_state_has_adjustments(&loaded.edits) =>
            {
                Self {
                    editing_time_ms: loaded.editing_time_ms,
                    sidecar_needs_rewrite: loaded.migrated,
                    camera_match: loaded.edits.camera_match,
                    ..Self::defaults(default_exposure)
                }
            }
            Ok(Some(loaded)) => {
                let warning = loaded
                    .migrated
                    .then(|| sidecar_migrated_notice().to_owned());
                // The look an unedited photo waits for is part of its start.
                let start = if !loaded.edited && loaded.edits.camera_match.is_pending() {
                    DocumentStart::Opening
                } else {
                    let start = loaded.start.map_or(SidecarStart::Keep, SidecarStart::Set);
                    DocumentStart::Settled(start)
                };
                Self {
                    start: Some(start),
                    ..Self::from_edits(
                        loaded.edits,
                        loaded.editing_time_ms,
                        warning,
                        loaded.migrated,
                    )
                }
            }
            Ok(None) => Self::defaults(default_exposure),
            // Saving replaces the unreadable sidecar, whose start is lost.
            Err(_) => Self {
                starts_unedited: false,
                start: Some(DocumentStart::Settled(SidecarStart::Keep)),
                ..Self::defaults(default_exposure)
            },
        }
    }

    fn from_edits(
        edits: SidecarEditState,
        editing_time_ms: u64,
        sidecar_warning: Option<String>,
        sidecar_needs_rewrite: bool,
    ) -> Self {
        // What the Library left to the first open is saved as settled.
        let settles_on_open = edits.exposure.detail_pending
            || edits.camera_profile_unchecked
            || edits.lens.source == crate::sidecar::LensSource::Automatic;
        Self {
            exposure: edits.exposure,
            masks: Arc::unwrap_or_clone(edits.masks),
            remove: Arc::unwrap_or_clone(edits.remove),
            look_lut: edits.look_lut,
            local_white_balance: edits.local_white_balance,
            camera_match: edits.camera_match,
            saved_lens: Some(edits.lens),
            ai_masks_need_update: edits.ai_masks_need_update,
            geometry: edits.geometry.sanitized(),
            editing_time_ms,
            sidecar_warning,
            sidecar_needs_rewrite: sidecar_needs_rewrite || settles_on_open,
            starts_unedited: false,
            start: Some(DocumentStart::Settled(SidecarStart::Keep)),
        }
    }

    fn defaults(exposure: ExposureParams) -> Self {
        Self {
            exposure: ExposureParams {
                detail_pending: true,
                ..exposure
            },
            masks: MaskStack::default(),
            remove: RemoveEditState::default(),
            look_lut: None,
            local_white_balance: None,
            camera_match: CameraMatch::Off,
            saved_lens: None,
            ai_masks_need_update: false,
            geometry: GeometryTransform::default(),
            editing_time_ms: 0,
            sidecar_warning: None,
            sidecar_needs_rewrite: false,
            starts_unedited: true,
            start: Some(DocumentStart::Opening),
        }
    }
}

fn record_edit_state(exposure: &ExposureParams, masks: &MaskStack) {
    calibraw_core::diagnostics::record(format!(
        "Edit state: exposure={:.3} white_balance={:?} saturation={:.3} \
         vibrance={:.3} luminance_nr={:.1} color_nr={:.1} demosaic={:?} highlight={:?} masks={}",
        exposure.exposure,
        exposure.white_balance,
        exposure.saturation,
        exposure.vibrance,
        exposure.luminance_denoise,
        exposure.chroma_denoise * 100.0,
        exposure.demosaic_mode,
        exposure.highlight_method,
        masks.masks.len(),
    ));
}

/// The lens edit to restore and the automatic correction of a photo without
/// one. An edit the Library left automatic is none to restore: the photo opens
/// as if for the first time, under the choice the edit holds instead of the
/// `settings`'.
fn lens_to_open(
    saved: Option<crate::sidecar::LensEditState>,
    settings: AutomaticLensCorrection,
) -> (
    Option<crate::sidecar::LensEditState>,
    AutomaticLensCorrection,
) {
    match saved
        .as_ref()
        .and_then(AutomaticLensCorrection::of_unopened_edit)
    {
        Some(automatic) => (None, automatic),
        None => (saved, settings),
    }
}

/// Restores the sidecar's lens selection and applies it at full resolution,
/// after repairing the hot pixels when `hot_pixels` (`SourceCorrections`).
/// Photos without a saved lens state follow the automatic-correction setting.
/// Returns the lens state and the RAW to develop, which is the original when
/// neither correction applies, and keeps its hot pixels repaired when the lens
/// correction fails.
fn apply_saved_source_corrections(
    decoded: &RequestedDecode,
    hot_pixels: bool,
    saved_lens: Option<crate::sidecar::LensEditState>,
    automatic_lens: AutomaticLensCorrection,
    sidecar_warning: &mut Option<String>,
) -> (LensCorrectionState, Arc<LoadedRaw>) {
    let lens_started = Instant::now();
    let mut lens_correction = LensCorrectionState::automatic(
        decoded.decoded.lens_catalog(),
        automatic_lens,
        decoded.original.embedded_lens_warp.is_some(),
    );
    calibraw_core::diagnostics::record(format!(
        "Lensfun catalog lookup finished in {:.3}s",
        lens_started.elapsed().as_secs_f64()
    ));
    if let Some(saved) = saved_lens {
        lens_correction.source = saved.source;
        let wants_profile = lens_correction.mode() == LensMode::Profile && !saved.model.is_empty();
        lens_correction.corrections = saved.corrections();
        lens_correction.selected_maker = saved.maker;
        lens_correction.selected_model = saved.model;
        // The card's switch, which also gates chromatic aberration removal;
        // a profile without the catalog is not applied (`requested_correction`).
        lens_correction.enabled = saved.enabled;
        if saved.enabled && wants_profile && !lens_correction.catalog.available {
            append_notice(
                sidecar_warning,
                tr("The saved lens correction is unavailable in this build."),
            );
        }
    }
    let selection = lens_correction.requested_correction();
    let without_lens = SourceCorrections {
        hot_pixels,
        lens: None,
    };
    // Without a lens correction the corrections cannot fail.
    let corrected_without_lens = || {
        decoded
            .decoded
            .corrected_for(&decoded.request, &without_lens)
            .unwrap_or_else(|_| Arc::clone(&decoded.original))
    };
    let full_raw = match selection {
        None => corrected_without_lens(),
        Some(selection) => {
            let apply_started = Instant::now();
            let corrections = SourceCorrections {
                lens: Some(selection.clone()),
                ..without_lens.clone()
            };
            match decoded
                .decoded
                .corrected_for(&decoded.request, &corrections)
            {
                Ok(corrected) => {
                    calibraw_core::diagnostics::record(format!(
                        "Lensfun full-resolution correction ready in {:.3}s",
                        apply_started.elapsed().as_secs_f64()
                    ));
                    lens_correction.applied = true;
                    lens_correction.catalog.status = tr_fmt(
                        "Automatically applied {selection} from RAW metadata",
                        &[("selection", &lens_correction_label(&selection))],
                    );
                    corrected
                }
                Err(error) => {
                    calibraw_core::diagnostics::record(format!(
                        "Lensfun full-resolution correction failed after {:.3}s",
                        apply_started.elapsed().as_secs_f64()
                    ));
                    lens_correction.enabled = false;
                    lens_correction.applied = false;
                    lens_correction.catalog.status = tr_fmt(
                        "Matched {selection}, but correction failed: {error}",
                        &[
                            ("selection", &lens_correction_label(&selection)),
                            ("error", &format!("{error:#}")),
                        ],
                    );
                    append_notice(
                        sidecar_warning,
                        tr("The saved lens correction failed; the original geometry is shown."),
                    );
                    corrected_without_lens()
                }
            }
        }
    };
    calibraw_core::diagnostics::record(format!(
        "Lensfun catalog/correction prepared in {:.3}s",
        lens_started.elapsed().as_secs_f64()
    ));
    (lens_correction, full_raw)
}

/// Installs the Greycard result saved next to the RAW when AI denoise is
/// enabled, or drops any installed result when it is not. A result that no
/// longer matches the RAW is deleted; after the open the user is asked before
/// the model runs again.
fn restore_ai_denoise_result(
    raw: &LoadedRaw,
    exposure: &ExposureParams,
    result_path: Option<&Path>,
) -> Result<(), String> {
    if !exposure.ai_denoise_enabled {
        raw.clear_ai_denoised_image();
        return Ok(());
    }
    if raw.ai_denoised_image().is_some() {
        return Ok(());
    }
    let Some(result_path) = result_path else {
        return Ok(());
    };
    let restore_started = Instant::now();
    match calibraw_ai::models::denoise::load_saved_result(result_path, raw) {
        Ok(Some(image)) => {
            raw.set_ai_denoised_image(image).map_err(|error| {
                tr_fmt(
                    "could not install saved AI-denoise result: {error}",
                    &[("error", &format!("{error:#}"))],
                )
            })?;
            calibraw_core::diagnostics::record(format!(
                "AI-denoise result restored in {:.3}s from {}",
                restore_started.elapsed().as_secs_f64(),
                result_path.display()
            ));
        }
        Ok(None) => calibraw_core::diagnostics::record(
            "No saved AI-denoise result; the user is asked after open",
        ),
        Err(error) => {
            log::warn!(
                "discarding invalid AI-denoise result {}: {error:#}",
                result_path.display()
            );
            calibraw_core::diagnostics::record(format!("AI-denoise result rejected: {error:#}"));
            match std::fs::remove_file(result_path) {
                Err(remove_error) if remove_error.kind() != std::io::ErrorKind::NotFound => {
                    log::warn!(
                        "could not remove invalid AI-denoise result {}: {remove_error}",
                        result_path.display()
                    );
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// The people analysis kept beside the photo, when its edit has a people
/// mask and the analysis is of the content the photo has now. One that cannot
/// be read is only a cache: the people are found again when a mask needs them.
fn load_people_analysis(
    path: Option<&Path>,
    masks: &MaskStack,
    raw: &LoadedRaw,
    remove: &RemoveEditState,
) -> Option<PeopleAnalysis> {
    let path = path.filter(|path| path.is_file() && masks.has_people_masks())?;
    let started = Instant::now();
    let loaded = calibraw_ai::models::people::content_fingerprint(raw, remove)
        .and_then(|content| PeopleAnalysis::load(path, content));
    match loaded {
        Ok(Some(analysis)) => {
            calibraw_core::diagnostics::record(format!(
                "People analysis restored in {:.3}s from {}",
                started.elapsed().as_secs_f64(),
                path.display()
            ));
            Some(analysis)
        }
        Ok(None) => {
            calibraw_core::diagnostics::record(
                "The saved people analysis is of other content; people are found again",
            );
            None
        }
        Err(error) => {
            log::warn!("ignoring the people analysis {}: {error:#}", path.display());
            calibraw_core::diagnostics::record(format!("People analysis rejected: {error:#}"));
            None
        }
    }
}

fn build_preview_proxy(
    full_raw: &Arc<LoadedRaw>,
    quality: PreviewQuality,
    fitted_viewport_pixels: [u32; 2],
    geometry: GeometryTransform,
    mask_count: usize,
) -> Arc<LoadedRaw> {
    let spec = ProxySpec {
        max_edge: quality.proxy_edge_for_fitted_source(
            fitted_viewport_pixels,
            full_raw.width,
            full_raw.height,
            geometry,
            full_raw.cfa_kind,
            mask_count,
        ),
    };
    let proxy_started = Instant::now();
    let preview_raw = if full_raw.width.max(full_raw.height) <= spec.max_edge {
        Arc::clone(full_raw)
    } else {
        Arc::new(build_proxy(full_raw, spec))
    };
    calibraw_core::diagnostics::record(format!(
        "Preview proxy prepared in {:.3}s: {}x{} -> {}x{}",
        proxy_started.elapsed().as_secs_f64(),
        full_raw.width,
        full_raw.height,
        preview_raw.width,
        preview_raw.height
    ));
    calibraw_core::diagnostics::record_raw("Preview proxy", &preview_raw);
    preview_raw
}

/// What [`compile_preview_programs_ahead`] compiles for.
struct PreviewProgramsAhead<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    programs: &'a PreviewProgramSources,
    /// The decoded photo, before the corrections that keep its layout.
    original: &'a Arc<LoadedRaw>,
    preview_quality: PreviewQuality,
    fitted_viewport_pixels: [u32; 2],
    /// The edit as rendered, with the lens card taken as on: its card only
    /// resets what it switches off.
    exposure: ExposureParams,
    masks: &'a MaskStack,
    geometry: GeometryTransform,
}

/// Starts compiling the preview programs of the edit on a thread of its own,
/// into the programs [`create_preview_pipeline`] reuses, while the open
/// corrects and analyses the photo. The programs the RAW stage uses depend on
/// the preview proxy's layout, so the thread builds a proxy as the open does
/// (from the decoded photo, without its corrections, which keep the layout) and
/// compiles with a 64 px tile of it (`compile_programs_for_edits`). The look
/// is not resolved yet: the pipeline compiles its program itself. Nothing
/// waits for the thread; a failure is only recorded, and the pipeline then
/// compiles what is missing.
fn compile_preview_programs_ahead(ahead: PreviewProgramsAhead<'_>) {
    let PreviewProgramsAhead {
        device,
        queue,
        programs,
        original,
        preview_quality,
        fitted_viewport_pixels,
        exposure,
        masks,
        geometry,
    } = ahead;
    let mask_count = masks.masks.len();
    let quality = fitted_pipeline_options(mask_count).quality;
    let retained = programs
        .retained_template
        .clone()
        .filter(|template| template.fits(original, quality));
    let shared = programs.shared_programs.clone();
    if retained.is_none() && shared.is_none() {
        return;
    }
    let device = device.clone();
    let queue = queue.clone();
    let original = Arc::clone(original);
    let masks = masks.clone();
    let spawned = std::thread::Builder::new()
        .name("calibraw-open-program-compile".to_owned())
        .spawn(move || {
            let started = Instant::now();
            let spec = ProxySpec {
                max_edge: preview_quality.proxy_edge_for_fitted_source(
                    fitted_viewport_pixels,
                    original.width,
                    original.height,
                    geometry,
                    original.cfa_kind,
                    mask_count,
                ),
            };
            let (proxy, full_dimensions) = if original.width.max(original.height) <= spec.max_edge {
                (original, None)
            } else {
                // Only a 64 px tile is needed to compile the edit's programs;
                // binning a matching corner region gives the same binned layout
                // without binning the entire photo a second time beside open.
                let max_edge = spec.max_edge.max(1);
                let scale = f64::from(max_edge) / f64::from(original.width.max(original.height));
                let full_w = (f64::from(original.width) * scale).round().max(1.0) as u32;
                let full_h = (f64::from(original.height) * scale).round().max(1.0) as u32;
                let region_w =
                    ((64.0 / scale).ceil() as u32).clamp(65.min(original.width), original.width);
                let region_h =
                    ((64.0 / scale).ceil() as u32).clamp(65.min(original.height), original.height);
                let sample = crate::pipeline::build_region_proxy(
                    &original,
                    0,
                    0,
                    region_w,
                    region_h,
                    ProxySpec { max_edge: 64 },
                );
                (Arc::new(sample), Some([full_w, full_h]))
            };
            let target = match (&retained, &shared) {
                (Some(template), _) => crate::pipeline::EditPrograms::Template(template),
                (None, Some(prewarm)) => crate::pipeline::EditPrograms::Shared(prewarm),
                (None, None) => return,
            };
            let result = crate::pipeline::compile_programs_for_edits(
                &device,
                &queue,
                target,
                &proxy,
                quality,
                crate::pipeline::ProgramEdits {
                    exposure: &exposure,
                    masks: &masks,
                    geometry,
                    look: None,
                    full_dimensions,
                },
            );
            calibraw_core::diagnostics::record(match result {
                Ok(()) => format!(
                    "Preview programs of the opening edit compiled ahead in {:.3}s",
                    started.elapsed().as_secs_f64()
                ),
                Err(error) => {
                    format!("Preview programs could not be compiled ahead: {error:#}")
                }
            });
        });
    if let Err(error) = spawned {
        calibraw_core::diagnostics::record(format!(
            "Preview program compile thread could not start: {error}"
        ));
    }
}

/// Builds the preview pipeline, reusing compiled programs from the previous
/// document or from another render of this sensor layout.
fn create_preview_pipeline(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    preview_raw: &LoadedRaw,
    params: &GpuParams,
    programs: PreviewProgramSources,
    mask_count: usize,
) -> Result<RawGpuPipeline, String> {
    let PreviewProgramSources {
        retained_template,
        shared_programs,
    } = programs;
    let options =
        fitted_pipeline_options(mask_count).profile_preview(reserves_profile_preview(preview_raw));
    // Programs that fit are not compiled again when the build fails with
    // them: admission, allocation and device errors stay, and another
    // attempt would only allocate again.
    let template = retained_template.filter(|template| template.fits(preview_raw, options.quality));
    let pipeline_started = Instant::now();
    let pipeline = match &template {
        Some(template) => RawGpuPipeline::new(
            device,
            queue,
            preview_raw,
            params,
            options.programs(template),
        ),
        None => RawGpuPipeline::new_reusing(
            device,
            queue,
            preview_raw,
            params,
            options,
            shared_programs.as_deref(),
        ),
    }
    .map_err(|error| {
        tr_fmt(
            "GPU preview setup failed: {error}",
            &[("error", &format!("{error:#}"))],
        )
    })?;
    if template.is_some() {
        calibraw_core::diagnostics::record("GPU preview reused precompiled programs");
    }
    calibraw_core::diagnostics::record(format!(
        "GPU preview pipeline created in {:.3}s",
        pipeline_started.elapsed().as_secs_f64()
    ));
    Ok(pipeline)
}

/// Whether `raw` came from a camera RAW, the only source the missing lens
/// profile prompt is for. Sensor mosaics always do; a camera-linear raster
/// does only when `label` (the file name) names a camera RAW such as a linear
/// DNG, since rendered TIFFs and other rasters can carry camera colour too.
fn is_camera_raw_source(raw: &LoadedRaw, label: &str) -> bool {
    !raw.is_pre_demosaiced_raster()
        || (raw.is_camera_linear_raster()
            && crate::pipeline::is_camera_raw_path(std::path::Path::new(label)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaced_open_gives_up_at_the_decode_gate() {
        let cache = DecodedRawCache::new(2);
        let gate = RwLock::new(());
        let cancelled = AtomicBool::new(false);
        // A missing file: a decode that ran would fail to read it instead.
        let source = DocumentSource::desktop(
            PhotoFile::original(std::env::temp_dir().join("calibraw-replaced-open-missing.dng")),
            String::new(),
        );
        let request = DecodeRequest {
            mode: CameraProfileMode::Automatic,
            folder: None,
            profile: CameraProfileChoice::Automatic,
        };
        let held = gate.write().unwrap();
        let result = std::thread::scope(|scope| {
            let decode = scope.spawn(|| {
                decode_cached(
                    &cache,
                    &source,
                    request.clone(),
                    &gate,
                    DecodePriority::Interactive,
                    &|| cancelled.load(Ordering::Acquire),
                )
                .map(|_| ())
            });
            cancelled.store(true, Ordering::Release);
            drop(held);
            decode.join().unwrap()
        });
        assert!(result.unwrap_err().is::<LoadCancelled>());
        let key = DecodeKey::new(raw_cache_key_for_target(&source.sidecar_target), &request);
        assert!(cache.get_ready(&key).is_none());
    }
}
