use super::worker::megabytes_detail;
use super::*;
use crate::i18n::{tr, tr_fmt};
use calibraw_ai::models::denoise::{AiDenoiseJob, AiDenoiseProgress};
use calibraw_ai::{AiDownloads, AiFeature};
use std::{
    path::PathBuf,
    sync::{atomic::AtomicBool, Arc},
};

const DENOISE_JOB: ForegroundOperationKind = ForegroundOperationKind::Ai(AiFeature::Denoise);

impl CalibRawApp {
    pub(crate) fn ai_denoise_running(&self) -> bool {
        self.foreground_operation_is(DENOISE_JOB)
    }

    pub(crate) fn set_ai_denoise_quality(
        &mut self,
        quality: calibraw_ai::models::denoise::AiDenoiseQuality,
    ) {
        self.ai.ai_denoise_quality = quality;
        self.persist_performance_settings();
    }

    /// The AI-denoise result saved next to the RAW. `None` when the RAW has no
    /// writable location, e.g. an Android URI outside CalibRaw's library.
    pub(crate) fn ai_denoise_result_path_for_target(
        &self,
        target: &crate::sidecar::SidecarTarget,
    ) -> Option<PathBuf> {
        match target {
            // Folder storage keeps the result beside the RAW.
            crate::sidecar::SidecarTarget::Desktop { raw_path } => self
                .caps()
                .has_folders()
                .then(|| crate::sidecar::ai_denoise_path_for_raw(raw_path)),
            crate::sidecar::SidecarTarget::Android {
                raw_uri,
                display_name,
            } => self
                .platform
                .ai_denoise_result_path(raw_uri, display_name)
                .map_err(|error| log::warn!("{error}"))
                .ok(),
        }
    }

    /// AI denoise is on for the open photo but its result is not installed.
    pub(crate) fn open_photo_ai_denoise_missing(&self) -> bool {
        self.develop.exposure.ai_denoise_enabled
            && self.develop.loaded_raw.as_ref().is_some_and(|raw| {
                !raw.is_pre_demosaiced_raster()
                    && !raw.is_monochrome_sensor()
                    && raw.ai_denoised_image().is_none()
            })
    }

    pub(in crate::app) fn ai_denoise_result_path(&self) -> Option<PathBuf> {
        self.persistence
            .sidecar_target
            .as_ref()
            .and_then(|target| self.ai_denoise_result_path_for_target(target))
    }

    pub(crate) fn set_ai_denoise_enabled(&mut self, enabled: bool) {
        if !enabled {
            if self.ai_consent_is_for(AiFeature::Denoise) {
                self.ai.consent = None;
            }
            self.cancel_foreground_operation_if(DENOISE_JOB);
            let changed = self.develop.exposure.ai_denoise_enabled;
            self.develop.exposure.ai_denoise_enabled = false;
            self.develop.target_exposure.ai_denoise_enabled = false;
            self.preview.quality_dirty = true;
            self.discard_auxiliary_previews();
            self.preview.pending_stage = None;
            self.preview.detail_pending_stage = None;
            self.preview.navigation_pending_stage = None;
            if changed {
                self.note_edit_changed();
            }
            self.egui_ctx.request_repaint();
            return;
        }
        self.enable_ai_denoise(AiJobOrigin::Requested);
    }

    pub(in crate::app) fn enable_ai_denoise(&mut self, origin: AiJobOrigin) {
        if self.foreground_operation_active() {
            self.ui.notice =
                Some(tr("Finish or cancel the current editing operation first.").to_owned());
            return;
        }
        if self.develop.loaded_raw.is_none() {
            self.develop.exposure.ai_denoise_enabled = false;
            self.develop.target_exposure.ai_denoise_enabled = false;
            self.ui.notice = Some(tr("Open a photo before enabling AI denoise.").to_owned());
            self.egui_ctx.request_repaint();
            return;
        }
        if let Some(raw) = self
            .develop
            .loaded_raw
            .as_ref()
            .filter(|raw| raw.is_pre_demosaiced_raster() || raw.is_monochrome_sensor())
        {
            let notice = if raw.is_monochrome_sensor() {
                tr("AI denoise isn’t available for monochrome sensors yet. Use Luminance noise reduction instead.")
            } else if raw.is_camera_linear_raster() {
                tr("AI denoise isn’t available for linear DNGs: the camera demosaiced this file before saving it, as phones do. Use Luminance and Color noise reduction instead.")
            } else {
                tr("AI denoise works on sensor RAW data; rendered photos (JPEG, PNG, TIFF) use the standard Detail controls.")
            };
            self.develop.exposure.ai_denoise_enabled = false;
            self.develop.target_exposure.ai_denoise_enabled = false;
            self.ui.notice = Some(notice.to_owned());
            self.egui_ctx.request_repaint();
            return;
        }
        // Restoring an edit always honours its saved pixels. An explicit
        // toggle requests the selected model: it reuses a result only when
        // that model made it, and runs it again for an older saved edit.
        let restore = origin == AiJobOrigin::Restore;
        let selected = Some(self.ai.ai_denoise_quality);
        if self
            .develop
            .loaded_raw
            .as_ref()
            .is_some_and(|raw| raw.ai_denoised_image().is_some())
            && (restore || self.ai_denoise_result_quality() == selected)
        {
            self.develop.exposure.ai_denoise_enabled = true;
            self.note_edit_changed();
            self.preview.quality_dirty = true;
            self.discard_auxiliary_previews();
            return;
        }
        let saved = self.ai_denoise_result_path().filter(|path| {
            path.is_file()
                && (restore || calibraw_ai::models::denoise::saved_result_quality(path) == selected)
        });
        if saved.is_some() || self.ai_job_may_start_from(AiFeature::Denoise, origin) {
            self.start_ai_denoise(AiDownloads::NONE, saved);
        }
    }

    /// The model that made the open photo's AI-denoise result: this
    /// session's run, or else what the saved result records. `None` for a
    /// result saved before results recorded their model.
    fn ai_denoise_result_quality(&self) -> Option<calibraw_ai::models::denoise::AiDenoiseQuality> {
        match self.ai.denoise_run {
            Some((document, quality)) if document == self.persistence.document_generation => {
                Some(quality)
            }
            _ => self
                .ai_denoise_result_path()
                .and_then(|path| calibraw_ai::models::denoise::saved_result_quality(&path)),
        }
    }

    pub(in crate::app) fn start_ai_denoise(
        &mut self,
        downloads: AiDownloads,
        restore: Option<PathBuf>,
    ) {
        if self.foreground_operation_active() {
            return;
        }
        let Some(raw) = self.develop.loaded_raw.as_ref().map(Arc::clone) else {
            self.ui.notice = Some(tr("Open a photo before enabling AI denoise.").to_owned());
            return;
        };
        let saved_result_exists = restore.is_some();
        if self.caps().configurable_ai_runtime
            && !saved_result_exists
            && !self.validate_onnx_runtime_for_ai()
        {
            self.develop.exposure.ai_denoise_enabled = false;
            return;
        }
        // A built-in runtime is loaded before the worker starts.
        if !self.caps().configurable_ai_runtime && !saved_result_exists {
            // Mobile links the runtime in: nothing downloads.
            if let Err(error) = calibraw_ai::runtime::initialize_runtime(false) {
                self.develop.exposure.ai_denoise_enabled = false;
                self.develop.target_exposure.ai_denoise_enabled = false;
                self.report_error(
                    ErrorKind::AiDenoise,
                    tr_fmt(
                        "Could not initialize Android AI denoise: {error}",
                        &[("error", &format!("{error:#}"))],
                    ),
                );
                calibraw_core::diagnostics::record(format!(
                    "Android Greycard runtime initialization failed before worker start: {error:#}"
                ));
                self.egui_ctx.request_repaint();
                return;
            }
        }
        raw.clear_ai_denoised_image();
        // Constrained memory frees the whole preview for the denoise worker.
        if self.caps().constrained_memory() {
            let previous_pipeline = self.take_preview_pipeline_and_release_textures();
            drop(previous_pipeline);
        } else {
            self.discard_auxiliary_previews();
        }
        self.preview.pending_stage = None;
        self.preview.detail_pending_stage = None;
        self.preview.navigation_pending_stage = None;
        self.preview.detail_urgent = false;
        self.preview.quality_dirty = false;
        let cancellation = Arc::new(AtomicBool::new(false));
        let job = match restore {
            Some(path) => AiDenoiseJob::Restore { path },
            None => AiDenoiseJob::Infer {
                quality: self.ai.ai_denoise_quality,
                save_to: self.ai_denoise_result_path(),
                downloads,
            },
        };
        self.ai.denoise_run = (!saved_result_exists).then_some((
            self.persistence.document_generation,
            self.ai.ai_denoise_quality,
        ));
        let receiver = calibraw_ai::models::denoise::spawn_ai_denoise(
            calibraw_ai::models::denoise::model_cache_dir(),
            raw,
            job,
            Arc::clone(&cancellation),
        );
        if self.ai_consent_is_for(AiFeature::Denoise) {
            self.ai.consent = None;
        }
        let progress = ForegroundProgress::indeterminate(if saved_result_exists {
            tr("Restoring saved AI denoise…")
        } else {
            tr("Preparing Greycard models…")
        });
        self.begin_foreground_operation(ForegroundOperation {
            kind: DENOISE_JOB,
            document_id: self.persistence.document_generation,
            cancellation,
            progress,
            cancelling: false,
            receiver: ForegroundOperationReceiver::AiDenoise(receiver),
            context: ForegroundOperationContext::AiDenoise,
        });
        let changed = !self.develop.exposure.ai_denoise_enabled;
        self.develop.exposure.ai_denoise_enabled = true;
        self.develop.target_exposure.ai_denoise_enabled =
            self.preview_exposure().ai_denoise_enabled;
        if changed {
            self.note_edit_changed();
        }
        calibraw_core::diagnostics::record(format!(
            "Greycard worker started for document {} on {}",
            self.persistence.document_generation,
            if self.caps().is_mobile() {
                "Android"
            } else {
                "desktop"
            }
        ));
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn poll_ai_denoise_worker(&mut self) {
        if !self.ai_denoise_running() {
            return;
        }
        let Some(mut operation) = self.foreground_operation.take() else {
            return;
        };
        let ForegroundOperationReceiver::AiDenoise(receiver) = &operation.receiver else {
            self.foreground_operation = Some(operation);
            return;
        };
        let mut saved_result_unusable = false;
        let mut save_error = None;
        let finished = poll_ai_job(
            self.platform.as_ref(),
            receiver,
            || tr("Greycard worker stopped unexpectedly.").to_owned(),
            |update| match update {
                AiJobUpdate::Progress(AiDenoiseProgress::SavedResultUnusable) => {
                    saved_result_unusable = true;
                }
                AiJobUpdate::Progress(AiDenoiseProgress::ResultNotSaved(error)) => {
                    save_error = Some(error);
                }
                AiJobUpdate::Download(progress) => {
                    operation.progress = ForegroundProgress::units(
                        progress.downloaded,
                        progress.total,
                        Some("bytes".to_owned()),
                        tr("Downloading verified Greycard model package"),
                    )
                    .with_detail(megabytes_detail(progress))
                    .for_data_sync();
                }
                AiJobUpdate::Progress(AiDenoiseProgress::Phase {
                    phase,
                    completed,
                    total,
                }) => {
                    operation.progress = if total > 0 {
                        ForegroundProgress::units(
                            completed as u64,
                            total as u64,
                            Some(tr("tiles").to_owned()),
                            phase,
                        )
                    } else {
                        ForegroundProgress::indeterminate(format!("{phase}…"))
                    };
                }
            },
        );
        let Some(result) = finished else {
            self.foreground_operation = Some(operation);
            return;
        };
        let stale = !operation.is_for_document(self.persistence.document_generation);
        if stale {
            return;
        }
        self.preview.quality_dirty = true;
        self.discard_auxiliary_previews();
        self.preview.pending_stage = None;
        self.preview.detail_pending_stage = None;
        self.preview.navigation_pending_stage = None;
        self.preview.detail_urgent = false;
        match result {
            // A cancelled Library refresh keeps the photo's AI denoise for
            // its next open.
            _ if operation.is_cancelled() && self.document_load_is_background() => {}
            Ok(image) if self.develop.exposure.ai_denoise_enabled && !operation.is_cancelled() => {
                let install = self
                    .develop
                    .loaded_raw
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!(tr("the RAW was closed")))
                    .and_then(|raw| raw.set_ai_denoised_image(image));
                match install {
                    Ok(()) => match save_error {
                        Some(error) => self.report_error(
                            ErrorKind::AiDenoiseNotSaved,
                            super::photo_companions::ai_denoise_not_saved_message(&error),
                        ),
                        None => {
                            self.ui.notice = Some(
                                    tr("AI denoise applied locally. Standard denoise values were preserved.")
                                        .to_owned(),
                                );
                            self.publish_open_photo_companion(
                                crate::sidecar::PhotoCompanion::AiDenoise,
                            );
                        }
                    },
                    Err(error) => {
                        let changed = self.develop.exposure.ai_denoise_enabled;
                        self.develop.exposure.ai_denoise_enabled = false;
                        self.develop.target_exposure.ai_denoise_enabled = false;
                        if changed {
                            self.note_edit_changed();
                        }
                        self.report_error(
                            ErrorKind::AiDenoise,
                            tr_fmt(
                                "Could not install AI denoise: {error}",
                                &[("error", &format!("{error:#}"))],
                            ),
                        );
                    }
                }
            }
            Ok(_) => {
                self.develop.exposure.ai_denoise_enabled = false;
                self.develop.target_exposure.ai_denoise_enabled = false;
            }
            Err(_) if saved_result_unusable && !operation.is_cancelled() => {
                // The saved result no longer matches this RAW. Keep the edit and
                // ask before running the model again.
                self.ai.denoise_resume_pending = true;
            }
            Err(error) => {
                let changed = self.develop.exposure.ai_denoise_enabled;
                self.develop.exposure.ai_denoise_enabled = false;
                self.develop.target_exposure.ai_denoise_enabled = false;
                if changed {
                    self.note_edit_changed();
                }
                if !error.contains("cancelled") {
                    self.report_error(
                        ErrorKind::AiDenoise,
                        tr_fmt("AI denoise failed: {error}", &[("error", &error)]),
                    );
                }
            }
        }
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn abandon_ai_denoise_worker(&mut self) {
        self.cancel_foreground_operation_if(DENOISE_JOB);
        if self.ai_consent_is_for(AiFeature::Denoise) {
            self.ai.consent = None;
        }
    }

    pub(crate) fn resume_persisted_ai_denoise(&mut self) {
        self.ai.denoise_resume_pending = false;
        if self.develop.exposure.ai_denoise_enabled && self.develop.loaded_raw.is_some() {
            if self.foreground_operation_active() {
                self.ai.denoise_resume_pending = true;
                return;
            }
            if self
                .develop
                .loaded_raw
                .as_ref()
                .is_some_and(|raw| raw.ai_denoised_image().is_some())
            {
                self.develop.target_exposure.ai_denoise_enabled =
                    self.preview_exposure().ai_denoise_enabled;
                calibraw_core::diagnostics::record(
                    "Restored the persisted AI-denoise scene without rerunning Greycard",
                );
                return;
            }
            // Background opens (batch export, library AI refresh) must not stop
            // for a prompt; the result is restored the next time the image is
            // opened interactively.
            if self.document_load_is_background() {
                return;
            }
            self.enable_ai_denoise(AiJobOrigin::Restore);
        }
    }

    /// Restores AI denoise that an undo or paste turned on, once the image is
    /// on screen so the prompt clearly refers to it.
    pub(crate) fn resume_pending_ai_denoise(&mut self) {
        if self.ai.denoise_resume_pending && self.ui.active_tab == AppTab::Develop {
            self.resume_persisted_ai_denoise();
        }
    }
}
