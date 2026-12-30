//! Automatic white balance and mixed-lighting correction (`calibraw_ai::models::auto_wb`).
//!
//! Runs off the UI thread on the open RAW's as-shot linear sRGB grid and
//! polls the result each frame without blocking. If the photo is already
//! well-balanced or uncertain, nothing changes; one illuminant sets
//! Temperature and Tint; mixed lighting also installs a smooth spatial
//! colour residual map saved with the edit.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{AdjustmentGroup, CardSwitch, LocalWhiteBalanceMap, WhiteBalance};
use calibraw_ai::models::auto_wb::{
    spawn_auto_wb, AutoWbMode, AutoWbProgress, AutoWbRequest, AutoWbResult,
};
use calibraw_ai::{AiDownloads, AiFeature};

const AUTO_WB_JOB: ForegroundOperationKind =
    ForegroundOperationKind::Ai(AiFeature::AutoWhiteBalance);

impl CalibRawApp {
    /// Whether Auto white balance can run on the open photo right now: a
    /// colour RAW with white-balance metadata, developed as a positive, with
    /// no other foreground operation active.
    pub(crate) fn auto_wb_available(&self) -> bool {
        !self.foreground_operation_active()
            && self.develop.exposure.film.is_positive()
            && self.develop.loaded_raw.as_ref().is_some_and(|raw| {
                !raw.is_display_referred_raster()
                    && !raw.is_monochrome_sensor()
                    && raw.has_white_balance_model()
            })
    }

    /// The spatial local white-balance map the previews render: respects a
    /// hovered history state, hovered Color presets (which clear it), and the
    /// Color card switch.
    pub(in crate::app) fn preview_local_white_balance(&self) -> Option<Arc<LocalWhiteBalanceMap>> {
        if let Some(local_wb) = self.previewed_edit_state_local_white_balance() {
            return local_wb;
        }
        if self.previewed_preset().is_some_and(|preset| {
            preset
                .selection()
                .adjustment_groups
                .contains(AdjustmentGroup::Color)
        }) {
            return None;
        }
        self.develop
            .local_white_balance
            .clone()
            .filter(|_| self.preview_exposure().card_on(CardSwitch::Color))
    }

    /// Brings the previews' local white-balance map up to date, re-rendering
    /// from the Tone stage when it changes (the RAW stage does not read it).
    pub(in crate::app) fn sync_preview_local_white_balance(&mut self) {
        let next = self.preview_local_white_balance();
        if self.develop.target_local_white_balance != next {
            self.develop.target_local_white_balance = next;
            self.queue_preview_processing(ProcessingStage::Tone);
        }
    }

    /// Replaces the open photo's local mixed-light white-balance map and syncs
    /// previews.
    pub(crate) fn install_local_white_balance(
        &mut self,
        local_wb: Option<Arc<LocalWhiteBalanceMap>>,
    ) {
        if self.develop.local_white_balance == local_wb {
            return;
        }
        self.develop.local_white_balance = local_wb;
        self.sync_preview_local_white_balance();
    }

    /// Starts Auto white balance through the shared local-AI consent gate.
    pub(crate) fn request_auto_wb(&mut self) {
        if !self.auto_wb_available() {
            return;
        }
        self.develop_ui.cancel_area_picker();
        if self.ai_job_may_start(AiFeature::AutoWhiteBalance) {
            self.start_auto_wb(self.installed_models(AiFeature::AutoWhiteBalance));
        }
    }

    pub(in crate::app) fn start_auto_wb(&mut self, downloads: AiDownloads) {
        let Some(raw) = self.develop.loaded_raw.clone() else {
            return;
        };
        let cancellation = Arc::new(AtomicBool::new(false));
        let receiver = spawn_auto_wb(AutoWbRequest {
            raw,
            model_root: self.ai_model_root(),
            downloads,
            cancellation: Arc::clone(&cancellation),
        });
        let started = self.begin_foreground_operation(ForegroundOperation {
            kind: AUTO_WB_JOB,
            document_id: self.persistence.document_generation,
            cancellation,
            progress: ForegroundProgress::indeterminate(tr("Analyzing lighting…")),
            cancelling: false,
            receiver: ForegroundOperationReceiver::AutoWhiteBalance(receiver),
            context: ForegroundOperationContext::AutoWhiteBalance,
        });
        if started {
            self.egui_ctx.request_repaint();
        }
    }

    pub(in crate::app) fn poll_auto_wb_worker(&mut self) {
        let Some(operation) = self.foreground_operation.as_mut() else {
            return;
        };
        if operation.kind != AUTO_WB_JOB {
            return;
        }
        let ForegroundOperationReceiver::AutoWhiteBalance(receiver) = &operation.receiver else {
            return;
        };
        let mut progress_update = None;
        let finished = poll_ai_job(
            self.platform.as_ref(),
            receiver,
            || tr("The Auto white balance worker stopped unexpectedly.").to_owned(),
            |update| match update {
                AiJobUpdate::Download(progress) => {
                    progress_update = Some(model_download_progress(progress));
                }
                AiJobUpdate::Progress(stage) => {
                    progress_update = Some(ForegroundProgress::indeterminate(match stage {
                        AutoWbProgress::PreparingInput => tr("Sampling RAW image…"),
                        AutoWbProgress::RunningModel => tr("Estimating lighting…"),
                    }));
                }
            },
        );
        if let Some(progress) = progress_update {
            operation.progress = progress;
            self.egui_ctx.request_repaint();
        }
        let Some(finished) = finished else {
            return;
        };
        let Some(operation) = self.foreground_operation.take() else {
            return;
        };
        if !operation.accepts_result(self.persistence.document_generation) {
            self.egui_ctx.request_repaint();
            return;
        }
        match finished {
            Ok(result) => self.apply_auto_wb_result(result),
            Err(error) => {
                self.report_error(
                    ErrorKind::AiMask,
                    tr_fmt("Auto white balance failed: {error}", &[("error", &error)]),
                );
            }
        }
        self.egui_ctx.request_repaint();
    }

    fn apply_auto_wb_result(&mut self, result: AutoWbResult) {
        match result.mode {
            AutoWbMode::AlreadyBalanced => {
                let already_as_shot = self.develop.exposure.white_balance == WhiteBalance::AsShot
                    && self.develop.local_white_balance.is_none();
                if already_as_shot {
                    self.ui.notice = Some(tr("White balance already looks good.").to_owned());
                } else {
                    self.develop.exposure.white_balance = WhiteBalance::AsShot;
                    self.develop.local_white_balance = None;
                    self.mark_pipeline_dirty();
                    self.ui.notice = Some(tr("Applied Auto white balance.").to_owned());
                }
            }
            AutoWbMode::Uncertain => {
                self.ui.notice =
                    Some(tr("Auto white balance was uncertain; left unchanged.").to_owned());
            }
            AutoWbMode::Global => {
                let Some(wb) = result.white_balance else {
                    self.ui.notice =
                        Some(tr("Auto white balance was uncertain; left unchanged.").to_owned());
                    return;
                };
                self.develop.exposure.white_balance = wb;
                self.develop.local_white_balance = None;
                self.mark_pipeline_dirty();
                self.ui.notice = Some(tr("Applied Auto white balance.").to_owned());
            }
            AutoWbMode::Mixed => {
                self.develop.exposure.white_balance =
                    result.white_balance.unwrap_or(WhiteBalance::AsShot);
                self.develop.local_white_balance = result.local_map;
                self.mark_pipeline_dirty();
                self.ui.notice = Some(
                    tr("Applied Auto white balance with local mixed-light correction.").to_owned(),
                );
            }
        }
    }
}
