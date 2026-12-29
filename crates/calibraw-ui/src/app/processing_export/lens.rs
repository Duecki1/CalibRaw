use super::*;
use crate::i18n::{tr, tr_fmt};

impl CalibRawApp {
    pub(crate) fn mark_lens_correction_dirty(&mut self) {
        self.persistence.snapshots.forget_unapplied_lens();
        self.note_edit_changed();
        if self.develop.original_raw.is_some() {
            self.develop.lens_correction_dirty = true;
            self.cancel_foreground_operation_if(ForegroundOperationKind::LensCorrection);
            self.ui.notice = None;
            self.egui_ctx.request_repaint();
        }
    }

    /// Records a lens-correction edit made in the Lens Corrections card, the
    /// manual-correction dialog or the missing-profile prompt. The photo is corrected again unless it
    /// already shows what the edit asks for: the original geometry, with no
    /// correction applied or on its way.
    pub(crate) fn lens_correction_edited(&mut self) {
        let lens = &self.develop.lens_correction;
        let showing_request = lens.applied().is_none()
            && !self.lens_correction_busy()
            && lens.requested_correction().is_none();
        if showing_request {
            self.develop.lens_correction.note_applied(None);
            self.note_edit_changed();
        } else {
            self.mark_lens_correction_dirty();
        }
    }

    pub(in crate::app) fn apply_pending_lens_correction(&mut self, frame: &eframe::Frame) {
        self.queue_pending_lens_correction(frame);
    }

    /// Starts the task that prepares the source again when the lens correction
    /// changed (`lens_correction_dirty`) or the source no longer has the hot
    /// pixel removal the edit asks for, which an edit in the Detail card, an
    /// undo, a paste, a preset or the card's switch changes.
    pub(in crate::app) fn queue_pending_lens_correction(&mut self, frame: &eframe::Frame) {
        self.poll_lens_correction_worker(frame);
        let hot_pixels = self.requested_hot_pixel_removal();
        if hot_pixels == self.develop.hot_pixels_removed {
            self.develop.hot_pixels_failed = None;
        }
        let purpose = if self.develop.lens_correction_dirty {
            SourceTask::Lens
        } else if self.hot_pixel_removal_stale() {
            SourceTask::HotPixels {
                removed: hot_pixels,
            }
        } else {
            return;
        };
        if self.foreground_operation_active() {
            return;
        }

        let Some(original_raw) = self.develop.original_raw.as_ref().map(Arc::clone) else {
            self.develop.lens_correction_dirty = false;
            return;
        };
        // Switched on without a profile, the card removes chromatic
        // aberration alone and the photo keeps its geometry.
        let corrections = SourceCorrections {
            hot_pixels,
            lens: self.develop.lens_correction.requested_correction(),
        };

        // Constrained memory keeps the last sources prepared with and without
        // a lens correction, so switching it does not prepare them again.
        let cached_raws = if self.caps().constrained_memory() {
            self.preview
                .prepared_source(&corrections, self.preview.quality)
        } else {
            None
        };

        let preview_proxy_edge = self.preview.quality.proxy_edge_for_fitted_source(
            self.preview.fitted_viewport_pixels,
            original_raw.width,
            original_raw.height,
            self.develop.geometry,
            original_raw.cfa_kind,
            self.preview_mask_stack().masks.len(),
        );
        self.develop.lens_correction_dirty = false;
        self.start_lens_correction_task(LensCorrectionTaskRequest {
            original_raw,
            corrections,
            purpose,
            preview_quality: self.preview.quality,
            preview_proxy_edge,
            cached_raws,
        });
    }

    pub(in crate::app) fn start_lens_correction_task(
        &mut self,
        request: LensCorrectionTaskRequest,
    ) {
        if self.foreground_operation_active() {
            // A hot pixel removal is noticed again (`hot_pixel_removal_stale`).
            if request.purpose == SourceTask::Lens {
                self.develop.lens_correction_dirty = true;
            }
            return;
        }
        let cancellation = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_cancellation = Arc::clone(&cancellation);
        let purpose = request.purpose;
        let progress = match purpose {
            SourceTask::Lens => {
                let lens = request.corrections.lens.as_ref();
                let status_label = lens
                    .map(lens_correction_label)
                    .unwrap_or_else(|| tr("original geometry").to_owned());
                self.develop.lens_correction.catalog.status = if lens.is_some() {
                    tr_fmt(
                        "Applying {status_label}…",
                        &[("status_label", &status_label)],
                    )
                } else {
                    tr("Disabling lens correction…").to_owned()
                };
                ForegroundProgress::indeterminate(if lens.is_some() {
                    tr("Applying lens profile…")
                } else {
                    tr("Restoring original geometry…")
                })
            }
            SourceTask::HotPixels { .. } => {
                ForegroundProgress::indeterminate(tr("Updating hot pixel removal…"))
            }
        };

        let repaint = self.egui_ctx.clone();
        let exposure = self.preview_exposure();
        let (sender, receiver) = mpsc::channel();
        let spawn_result = std::thread::Builder::new()
            .name("calibraw-lens-correction".to_owned())
            .spawn(move || {
                use std::sync::atomic::Ordering;
                let result = (|| -> Result<PreparedLensCorrection, String> {
                    if worker_cancellation.load(Ordering::Acquire) {
                        return Err("foreground operation cancelled".to_owned());
                    }
                    let (full_raw, preview_raw) = if let Some(cached_raws) = request.cached_raws {
                        cached_raws
                    } else {
                        let full_raw = request
                            .corrections
                            .apply_shared(&request.original_raw)
                            .map_err(|error| {
                                // Only the lens correction fails.
                                let selection = request
                                    .corrections
                                    .lens
                                    .as_ref()
                                    .map(LensCorrection::label)
                                    .unwrap_or_default();
                                tr_fmt(
                                    "Could not apply {selection}: {error}",
                                    &[("selection", &selection), ("error", &format!("{error:#}"))],
                                )
                            })?;
                        if worker_cancellation.load(Ordering::Acquire) {
                            return Err("foreground operation cancelled".to_owned());
                        }
                        let _ = sender.send(LensCorrectionEvent::Progress(
                            tr("Building preview proxy…").to_owned(),
                        ));
                        repaint.request_repaint();
                        let preview_spec = ProxySpec {
                            max_edge: request.preview_proxy_edge,
                        };
                        let preview_raw =
                            if full_raw.width.max(full_raw.height) <= preview_spec.max_edge {
                                Arc::clone(&full_raw)
                            } else {
                                Arc::new(build_proxy(&full_raw, preview_spec))
                            };
                        (full_raw, preview_raw)
                    };
                    if worker_cancellation.load(Ordering::Acquire) {
                        return Err("foreground operation cancelled".to_owned());
                    }
                    // The previews find the model in the cache they share.
                    if full_raw.uses_highlight_model(&exposure) {
                        full_raw.prime_highlight_model(&exposure);
                    }
                    Ok(PreparedLensCorrection {
                        full_raw,
                        preview_raw,
                        corrections: request.corrections,
                        preview_quality: request.preview_quality,
                    })
                })();
                let _ = sender.send(LensCorrectionEvent::Finished(result));
                repaint.request_repaint();
            });
        match spawn_result {
            Ok(_) => {
                self.begin_foreground_operation(ForegroundOperation {
                    kind: ForegroundOperationKind::LensCorrection,
                    document_id: self.persistence.document_generation,
                    cancellation,
                    progress,
                    cancelling: false,
                    receiver: ForegroundOperationReceiver::LensCorrection(receiver),
                    context: ForegroundOperationContext::LensCorrection(purpose),
                });
                self.egui_ctx
                    .request_repaint_after(Duration::from_millis(50));
            }
            Err(error) => {
                let message = tr_fmt(
                    "Could not start lens correction: {error}",
                    &[("error", &error)],
                );
                self.source_task_failed(purpose, message);
            }
        }
    }

    /// Whether the source is being prepared again, or will be: for the lens
    /// correction or for the hot pixel removal.
    pub(crate) fn lens_correction_busy(&self) -> bool {
        self.develop.lens_correction_dirty
            || self.hot_pixel_removal_stale()
            || self.foreground_operation_is(ForegroundOperationKind::LensCorrection)
    }

    /// Whether the source is being prepared for a changed lens edit, and the
    /// task was not cancelled.
    pub(in crate::app) fn lens_edit_being_applied(&self) -> bool {
        self.foreground_operation.as_ref().is_some_and(|operation| {
            !operation.is_cancelled()
                && matches!(
                    operation.context,
                    ForegroundOperationContext::LensCorrection(SourceTask::Lens)
                )
        })
    }

    /// Whether the open photo's hot pixels can be repaired, which the Detail
    /// card offers (`hot_pixel_removal_applies`).
    pub(crate) fn hot_pixel_removal_available(&self) -> bool {
        self.develop
            .original_raw
            .as_deref()
            .is_some_and(hot_pixel_removal_applies)
    }

    /// Whether the edit asks for the photo's hot pixels repaired
    /// (`source_removes_hot_pixels`).
    fn requested_hot_pixel_removal(&self) -> bool {
        self.develop
            .original_raw
            .as_deref()
            .is_some_and(|raw| source_removes_hot_pixels(&self.develop.exposure, raw))
    }

    /// Whether the source must be prepared again for the edit's hot pixel
    /// removal: the edit asks for the other than it was prepared with, which
    /// has not failed to be prepared.
    fn hot_pixel_removal_stale(&self) -> bool {
        let requested = self.requested_hot_pixel_removal();
        requested != self.develop.hot_pixels_removed
            && self.develop.hot_pixels_failed != Some(requested)
    }

    /// Reports a source the task for `purpose` could not prepare or install.
    /// The lens edit returns to the one the photo shows, and a hot pixel
    /// removal is not tried again until the edit asks for the other
    /// (`hot_pixel_removal_stale`).
    fn source_task_failed(&mut self, purpose: SourceTask, message: String) {
        match purpose {
            SourceTask::Lens => {
                let restored = self.restore_applied_lens_correction();
                self.develop
                    .lens_correction
                    .catalog
                    .status
                    .clone_from(&message);
                self.report_error(ErrorKind::LensCorrection, message);
                if let Some(restored) = restored {
                    self.announce(restored);
                }
            }
            SourceTask::HotPixels { removed } => {
                self.develop.hot_pixels_failed = Some(removed);
                self.report_error(ErrorKind::Preview, message);
            }
        }
    }

    /// Where memory is constrained, keeps the installed source and its preview
    /// proxy at `quality` (`PreviewState::keep_prepared_source`).
    pub(in crate::app) fn keep_installed_source(&mut self, quality: PreviewQuality) {
        if !self.caps().constrained_memory() {
            return;
        }
        let (Some(full_raw), Some(preview_raw)) = (
            self.develop.loaded_raw.clone(),
            self.develop.preview_raw.clone(),
        ) else {
            return;
        };
        let lens = &self.develop.lens_correction;
        self.preview.keep_prepared_source(PreparedSource {
            corrections: SourceCorrections {
                hot_pixels: self.develop.hot_pixels_removed,
                lens: lens.applied().cloned(),
            },
            quality,
            full_raw,
            preview_raw,
        });
    }

    pub(in crate::app) fn poll_lens_correction_worker(&mut self, frame: &eframe::Frame) {
        // Installing the prepared source needs the fitted graph back from its job.
        if self.preview.fitted_rendering() {
            return;
        }
        if !self.foreground_operation_is(ForegroundOperationKind::LensCorrection) {
            return;
        }
        let Some(mut operation) = self.foreground_operation.take() else {
            return;
        };
        let ForegroundOperationReceiver::LensCorrection(receiver) = &operation.receiver else {
            self.foreground_operation = Some(operation);
            return;
        };
        let (events, disconnected) = drain_worker_events(Some(receiver), |event| {
            matches!(event, LensCorrectionEvent::Finished(_))
        });

        let mut finished = None;
        for event in events {
            match event {
                LensCorrectionEvent::Progress(phase) => {
                    operation.progress = ForegroundProgress::indeterminate(phase);
                }
                LensCorrectionEvent::Finished(result) => finished = Some(result),
            }
        }
        if finished.is_none() && disconnected {
            finished = Some(Err(
                tr("Lens-correction worker stopped unexpectedly.").to_owned()
            ));
        }
        let Some(result) = finished else {
            self.foreground_operation = Some(operation);
            return;
        };

        if !operation.is_for_document(self.persistence.document_generation) {
            return;
        }
        // The task starts with its purpose as the context.
        let purpose = match operation.context {
            ForegroundOperationContext::LensCorrection(purpose) => purpose,
            _ => SourceTask::Lens,
        };
        if operation.is_cancelled() {
            // A newer lens edit cancels the task too, and is prepared next.
            if purpose == SourceTask::Lens && !self.develop.lens_correction_dirty {
                let restored = self.restore_applied_lens_correction();
                // It may tell of the undo that was called off.
                self.ui.notice = None;
                if let Some(restored) = restored {
                    self.announce(restored);
                }
            }
            return;
        }
        let prepared = match result {
            Ok(prepared) => prepared,
            Err(error) => {
                match purpose {
                    SourceTask::Lens => {
                        let restored = self.restore_applied_lens_correction();
                        self.develop.lens_correction.catalog.status = error;
                        self.report_error(
                            ErrorKind::LensCorrection,
                            restored.unwrap_or_else(|| {
                                tr("Lens correction failed; restored the previous preview.")
                                    .to_owned()
                            }),
                        );
                    }
                    SourceTask::HotPixels { .. } => self.source_task_failed(purpose, error),
                }
                return;
            }
        };
        if let Err(message) = self.install_prepared_source(prepared, purpose, frame) {
            self.source_task_failed(purpose, message);
        }
    }

    /// Has the preview show the source the task prepared for `purpose`. Fails
    /// when it cannot, keeping the previous one.
    fn install_prepared_source(
        &mut self,
        prepared: PreparedLensCorrection,
        purpose: SourceTask,
        frame: &eframe::Frame,
    ) -> Result<(), String> {
        let Some(render_state) = frame.wgpu_render_state() else {
            return Err(tr("eframe is not running with the wgpu backend.").to_owned());
        };
        // Constrained memory updates the current preview in place instead of
        // building a second pipeline next to it, unless there is none since
        // the preview was released, or the pipeline cannot take the corrected
        // proxy: one that now records clipping its graph was built without, or
        // lacks the AI-denoised samples its graph was built with.
        let in_place = self.caps().constrained_memory()
            && !self.preview.fitted_released()
            && self
                .preview
                .pipeline()
                .is_none_or(|pipeline| pipeline.accepts_tile(&prepared.preview_raw));
        if in_place {
            let Some(pipeline) = self.preview.pipeline() else {
                return Err(tr("The preview pipeline is unavailable.").to_owned());
            };
            pipeline
                .upload_raw_tile(&render_state.queue, &prepared.preview_raw)
                .map_err(|error| {
                    tr_fmt(
                        "Could not update the lens-corrected preview pixels: {error}",
                        &[("error", &format!("{error:#}"))],
                    )
                })?;
            self.preview.keep_prepared_source(PreparedSource {
                corrections: prepared.corrections.clone(),
                quality: prepared.preview_quality,
                full_raw: Arc::clone(&prepared.full_raw),
                preview_raw: Arc::clone(&prepared.preview_raw),
            });
        } else {
            let masks = self.preview_mask_stack();
            let params = GpuParams::new(&self.preview_exposure(), &masks, &prepared.preview_raw)
                .with_vignette_geometry(self.develop.geometry)
                .with_look_lut(self.preview_look().as_ref());
            self.replace_fitted_graph(
                params,
                &masks,
                &prepared.preview_raw,
                &prepared.full_raw,
                None,
                render_state,
            )?;
        }

        match purpose {
            SourceTask::Lens => {
                let returned = self.persistence.snapshots.unapplied_ai_masks_need_update();
                self.persistence.snapshots.forget_unapplied_lens();
                self.rehydrate_restored_mask_state();
                self.note_lens_correction_changed_for_masks();
                if returned == Some(false) {
                    // The edit returned to a state whose masks were made with
                    // this correction.
                    self.ai.update_needed = false;
                    self.masks.restore_generated_caches();
                }
                self.preview.reset_view();
                self.develop.lens_correction.catalog.status =
                    applied_lens_status(prepared.corrections.lens.as_ref());
            }
            SourceTask::HotPixels { .. } => {
                // The geometry stays, and with it the view; what was shown of
                // the previous source is made again from this one.
                self.note_mask_source_changed();
                self.discard_auxiliary_previews();
                self.preview.drop_detail_rebuild();
                self.preview.revision = self.preview.revision.wrapping_add(1);
            }
        }
        // The masks of a graph updated in place follow the new geometry too.
        self.masks.dirty_layers = [in_place; MAX_LOCAL_MASKS];
        self.masks.detail_dirty_layers = [false; MAX_LOCAL_MASKS];
        self.masks.navigation_dirty_layers = [false; MAX_LOCAL_MASKS];
        self.develop.loaded_raw = Some(prepared.full_raw);
        self.develop.preview_raw = Some(prepared.preview_raw);
        self.develop.hot_pixels_removed = prepared.corrections.hot_pixels;
        self.develop
            .lens_correction
            .note_applied(prepared.corrections.lens);
        self.preview.detail_pending_stage = None;
        self.preview.navigation_pending_stage = None;
        self.preview.detail_urgent = false;
        self.develop.target_exposure = self.preview_exposure();
        self.develop.target_look = self.preview_look();
        // The dispatch renders a graph updated in place, on the worker, with
        // its last picture shown until then.
        self.preview.pending_stage = in_place.then_some(ProcessingStage::Raw);
        self.ui.notice = None;
        self.resume_persisted_ai_denoise();
        self.egui_ctx.request_repaint();
        Ok(())
    }
}

/// The status line of a photo that shows `correction`.
pub(in crate::app) fn applied_lens_status(correction: Option<&LensCorrection>) -> String {
    correction.map_or_else(
        || tr("Lens correction disabled; using the original geometry.").to_owned(),
        |correction| {
            tr_fmt(
                "Applied {label}",
                &[("label", &lens_correction_label(correction))],
            )
        },
    )
}

/// The name of a lens correction shown in the status line. A lens profile is
/// named from its metadata; the other corrections' names are translated here.
pub(in crate::app) fn lens_correction_label(correction: &LensCorrection) -> String {
    match correction {
        LensCorrection::Profile(lens) => lens.label(),
        LensCorrection::Manual(_) => tr("manual lens correction").to_owned(),
        LensCorrection::Embedded => tr("built-in lens correction").to_owned(),
    }
}
