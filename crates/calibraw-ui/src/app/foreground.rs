use super::*;
use crate::i18n::tr;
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

/// The blocking progress dialog: the running phase beside the completed
/// percent, the bar, a line of detail and, for long tasks, a `tip` to read
/// while waiting. Returns whether Cancel was chosen.
pub(super) fn show_processing_dialog(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    progress: &ForegroundProgress,
    cancelling: bool,
    tip: Option<&crate::ui::progress_tips::ProgressTip>,
) -> bool {
    let mut cancel = false;
    moduwu_design::Dialog::new(id, title).show_with_footer(
        ctx,
        |ui| {
            let (fraction, units) = match &progress.value {
                ForegroundProgressValue::Units {
                    completed,
                    total,
                    unit,
                } if *total > 0 => {
                    let units = unit.as_deref().map_or_else(
                        || format!("{completed} / {total}"),
                        |unit| format!("{completed} / {total} {unit}"),
                    );
                    (Some(*completed as f32 / *total as f32), Some(units))
                }
                // The task's units mix as it runs, so only a share of the
                // whole accompanies the bar.
                ForegroundProgressValue::Fraction { fraction } => (Some(*fraction), None),
                ForegroundProgressValue::Units { .. } | ForegroundProgressValue::Indeterminate => {
                    (None, None)
                }
            };
            let fraction = fraction.map(|fraction| fraction.clamp(0.0, 1.0));

            ui.horizontal_top(|ui| {
                let percent = fraction.map(|fraction| {
                    egui::WidgetText::from(
                        egui::RichText::new(format!("{:.0}%", fraction * 100.0)).strong(),
                    )
                    .into_galley(
                        ui,
                        Some(egui::TextWrapMode::Extend),
                        f32::INFINITY,
                        egui::TextStyle::Body,
                    )
                });
                let percent_width = percent
                    .as_ref()
                    .map_or(0.0, |galley| galley.size().x + moduwu_design::SPACE_SM);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width() - percent_width, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| ui.add(egui::Label::new(&progress.phase).wrap()),
                );
                if let Some(percent) = percent {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        ui.add(egui::Label::new(percent));
                    });
                }
            });
            ui.add_space(moduwu_design::SPACE_SM);
            // Dimmed and still while the task stops.
            ui.add_enabled_ui(!cancelling, |ui| {
                moduwu_design::progress_bar(ui, fraction, title);
            });

            let detail = if cancelling {
                Some(tr("Stopping at the next safe point…"))
            } else {
                progress.detail.as_deref().or(units.as_deref())
            };
            if let Some(detail) = detail {
                ui.add_space(moduwu_design::SPACE_XS);
                ui.label(
                    egui::RichText::new(detail)
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
            }

            if let Some(tip) = tip {
                ui.add_space(moduwu_design::SPACE_LG);
                crate::ui::progress_tips::show(ui, tip);
            }
        },
        |ui| {
            cancel = ui
                .add_enabled_ui(!cancelling, |ui| {
                    moduwu_design::secondary_button(ui, tr(tr("Cancel")))
                })
                .inner
                .clicked();
            if !cancel
                && !cancelling
                && moduwu_design::dialog_keyboard_action(
                    ui,
                    moduwu_design::DialogKeyboard::CLOSE_ONLY,
                    false,
                ) == moduwu_design::DialogAction::Cancel
            {
                cancel = true;
            }
        },
    );
    ctx.request_repaint_after(Duration::from_millis(50));
    cancel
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
        let cancelling = operation.cancelling;
        if show_processing_dialog(
            ctx,
            "foreground-operation-progress",
            kind.title(),
            &progress,
            cancelling,
            None,
        ) {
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

    /// A task the person must keep the app open for, where the platform
    /// stops background work; input waits until it finishes. On such a
    /// platform every background process runs in the foreground, so exports,
    /// merges and foreground operations alike hold the UI.
    pub(crate) fn android_foreground_task_active(&self) -> bool {
        self.caps().tasks_need_foreground
            && (self.foreground_operation_active()
                || self.ai.library_mask_refresh.is_some()
                || self.export_task_active()
                || self.library.merge_running()
                || self.adjusting_photos())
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
