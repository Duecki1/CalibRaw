use super::*;
use crate::i18n::tr;
use crate::ui::progress_dialog::{ProgressCancel, ProgressDialog, TaskDone};
use calibraw_ai::AiFeature;
use std::sync::atomic::Ordering;

fn try_install_foreground_operation(
    slot: &mut Option<ForegroundOperation>,
    mut operation: ForegroundOperation,
) -> bool {
    if slot.is_some() {
        operation.cancel();
        return false;
    }
    *slot = Some(operation);
    true
}

impl ForegroundOperation {
    fn cancel(&mut self) {
        self.cancellation.store(true, Ordering::Release);
        self.cancelling = true;
        self.progress = ForegroundProgress::indeterminate(tr(tr("Cancelling…")));
    }

    pub(in crate::app) fn is_cancelled(&self) -> bool {
        self.cancelling || self.cancellation.load(Ordering::Acquire)
    }

    /// Whether the operation started on the document `generation` identifies.
    pub(in crate::app) fn is_for_document(&self, generation: u64) -> bool {
        self.document_id == generation
    }

    pub(in crate::app) fn accepts_result(&self, generation: u64) -> bool {
        self.is_for_document(generation) && !self.is_cancelled()
    }
}

impl CalibRawApp {
    pub(crate) fn foreground_operation_kind(&self) -> Option<ForegroundOperationKind> {
        self.foreground_operation
            .as_ref()
            .map(|operation| operation.kind)
    }

    pub(crate) fn foreground_operation_is(&self, kind: ForegroundOperationKind) -> bool {
        self.foreground_operation_kind() == Some(kind)
    }

    pub(crate) fn foreground_operation_active(&self) -> bool {
        self.foreground_operation.is_some()
    }

    pub(crate) fn begin_foreground_operation(&mut self, operation: ForegroundOperation) -> bool {
        let started = try_install_foreground_operation(&mut self.foreground_operation, operation);
        if started {
            self.egui_ctx.request_repaint();
        }
        started
    }

    pub(crate) fn cancel_foreground_operation(&mut self) -> bool {
        let Some(operation) = self.foreground_operation.as_mut() else {
            return false;
        };
        operation.cancel();
        self.egui_ctx.request_repaint();
        true
    }

    pub(crate) fn cancel_foreground_operation_if(&mut self, kind: ForegroundOperationKind) -> bool {
        if self.foreground_operation_is(kind) {
            self.cancel_foreground_operation()
        } else {
            false
        }
    }

    pub(crate) fn show_foreground_operation_dialog(&mut self, ctx: &egui::Context) {
        if self.ai.library_mask_refresh.is_some() {
            return;
        }
        let Some(operation) = self.foreground_operation.as_ref() else {
            return;
        };
        let kind = operation.kind;
        let progress = operation.progress.clone();
        let cancel = if operation.cancelling {
            ProgressCancel::Stopping
        } else {
            ProgressCancel::Offered
        };
        // An update runs one operation after another.
        let done = if self.ai.update.is_some() {
            tr("AI results updated")
        } else {
            kind.done_title()
        };
        let tip = self.progress_tip(ctx);
        if (ProgressDialog {
            id: "foreground-operation-progress",
            title: kind.title(),
            tiles: None,
            progress: &progress,
            cancel,
            warning: None,
            tip,
            done: TaskDone::OpenPhoto(done),
        })
        .show(ctx)
        {
            self.cancel_foreground_operation();
        }
    }
}

impl CalibRawApp {
    pub(in crate::app) fn poll_foreground_operation(&mut self, frame: &eframe::Frame) {
        match self.foreground_operation_kind() {
            Some(ForegroundOperationKind::Ai(
                AiFeature::Subject | AiFeature::Sky | AiFeature::SceneDepth,
            )) => self.poll_ai_mask_worker(),
            Some(ForegroundOperationKind::Ai(AiFeature::Object)) => self.poll_object_worker(),
            Some(ForegroundOperationKind::Ai(AiFeature::People)) => self.poll_people_worker(),
            Some(ForegroundOperationKind::Ai(AiFeature::Denoise)) => self.poll_ai_denoise_worker(),
            Some(ForegroundOperationKind::Ai(AiFeature::AutoWhiteBalance)) => {
                self.poll_auto_wb_worker()
            }
            Some(ForegroundOperationKind::LensCorrection) => {
                self.poll_lens_correction_worker(frame)
            }
            Some(ForegroundOperationKind::AutoGeometry(kind)) => {
                self.poll_auto_geometry_worker(kind)
            }
            Some(ForegroundOperationKind::CameraMatch) => self.poll_camera_match_worker(),
            Some(ForegroundOperationKind::Ai(AiFeature::Remove)) | None => {}
        }
    }

    pub(super) fn cancel_document_bound_foreground_operation(&mut self) {
        self.cancel_foreground_operation();
    }

    /// A long task holds the UI in a dialog where tasks run in a service, so
    /// input waits until it finishes: exports, merges, the Library's file
    /// actions and foreground operations alike. The person may leave the app meanwhile.
    pub(crate) fn android_foreground_task_active(&self) -> bool {
        self.caps().tasks_run_in_service
            && (self.foreground_operation_active()
                || self.ai.library_mask_refresh.is_some()
                || self.export_task_active()
                || self.library.merge_running()
                || self.library.file_action_running()
                || self.adjusting_photos())
    }

    /// Whether Back leaves the app rather than going back in it: a running
    /// task holds the UI, and goes on without the window.
    pub(in crate::app) fn back_leaves_task_running(&self) -> bool {
        self.android_foreground_task_active()
            && !self.adjusting_photos()
            && !self.ui.error_dialogs.is_open()
            && !self.ui.guide.slides_open()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_operation(document_id: u64) -> ForegroundOperation {
        let (_sender, receiver) = mpsc::channel::<AiMaskEvent>();
        ForegroundOperation {
            kind: ForegroundOperationKind::Ai(AiFeature::Subject),
            document_id,
            cancellation: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            progress: ForegroundProgress::indeterminate("Testing…"),
            cancelling: false,
            receiver: ForegroundOperationReceiver::AiMask(receiver),
            context: ForegroundOperationContext::AiMask,
        }
    }

    #[test]
    fn foreground_cancellation_rejects_late_results() {
        let mut operation = test_operation(7);
        operation.cancel();
        assert!(operation.is_cancelled());
        assert!(!operation.accepts_result(7));
    }

    #[test]
    fn stale_foreground_results_are_rejected_after_document_change() {
        let operation = test_operation(7);
        assert!(operation.accepts_result(7));
        assert!(!operation.accepts_result(8));
    }
}
