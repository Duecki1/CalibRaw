use super::*;
use crate::i18n::{tr, tr_fmt};
use calibraw_ai::models::remove::RemoveProgress;
use calibraw_ai::{AiDownloads, AiFeature};

impl InpaintState {
    pub(crate) fn reset_for_document(&mut self) {
        self.cancel_processing();
        self.edits = Arc::new(RemoveEditState::default());
        self.source_point = None;
        self.aligned_offset = None;
        self.clear_draft();
        self.latest_sources = None;
        self.hovered_stroke = None;
        self.selected_strokes.clear();
        self.picking_strokes = false;
        self.stroke_opacity_edit_pending = false;
    }

    fn cancel_processing(&mut self) {
        if let Some(cancellation) = self.cancellation.take() {
            cancellation.store(true, std::sync::atomic::Ordering::Release);
        }
        self.source_pick_active = false;
        self.source_placement_press = false;
        self.active_points.clear();
        self.last_brush_uv = None;
        self.area_pointer = AreaPointer::default();
        self.pending_remove = None;
        self.pending_brush = None;
        self.pending_retouch = None;
        self.pending_source_switch = None;
        self.job = None;
        self.processing_progress = None;
    }

    /// Drops the Remove draft; the next selection starts afresh.
    pub(crate) fn clear_draft(&mut self) {
        if self.draft.is_empty() {
            return;
        }
        self.draft = Area::default();
        self.draft_revision = self.draft_revision.wrapping_add(1);
        self.draft_overlay = None;
    }

    pub(crate) fn worker_active(&self) -> bool {
        self.job.is_some()
    }
}

impl CalibRawApp {
    pub(crate) fn set_ai_remove_quality(
        &mut self,
        quality: calibraw_ai::models::remove::RemoveQuality,
    ) {
        self.ai.ai_remove_quality = quality;
        self.persist_performance_settings();
    }

    /// Whether exporting the open edit marks it as AI-edited.
    pub(crate) fn exports_marked_ai_edited(&mut self) -> bool {
        let Some(raw) = self.develop.loaded_raw.as_ref() else {
            return false;
        };
        self.inpaint
            .ai_edit_mark
            .marked(&self.inpaint.edits, raw, self.develop.geometry)
    }

    pub(crate) fn reset_inpainting_state(&mut self) {
        self.inpaint.reset_for_document();
        if self.ai_consent_is_for(AiFeature::Remove) {
            self.ai.consent = None;
        }
    }

    pub(crate) fn inpaint_processing(&self) -> bool {
        self.inpaint.worker_active() || self.ai_consent_is_for(AiFeature::Remove)
    }

    pub(crate) fn install_remove_edits(&mut self, edits: Arc<RemoveEditState>) {
        self.cancel_remove_processing();
        self.inpaint.edits = edits;
        self.inpaint.hovered_stroke = None;
        self.inpaint.selected_strokes.clear();
        self.inpaint.stroke_opacity_edit_pending = false;
        self.stop_picking_without_strokes();
    }

    pub(crate) fn cancel_remove_processing(&mut self) {
        self.inpaint.cancel_processing();
        if self.ai_consent_is_for(AiFeature::Remove) {
            self.ai.consent = None;
        }
    }

    pub(crate) fn clear_inpainting_tool(&mut self) {
        self.finish_inpaint_stroke_opacity_edit();
        self.cancel_remove_processing();
        let tool = self.inpaint.tool;
        if !self
            .inpaint
            .edits
            .strokes
            .iter()
            .any(|stroke| tool.matches_stroke_tool(stroke.retouch.map(|retouch| retouch.tool)))
        {
            return;
        }
        Arc::make_mut(&mut self.inpaint.edits)
            .strokes
            .retain(|stroke| !tool.matches_stroke_tool(stroke.retouch.map(|retouch| retouch.tool)));
        self.inpaint.hovered_stroke = None;
        self.inpaint.selected_strokes.clear();
        self.stop_picking_without_strokes();
        self.note_remove_edit_changed();
        self.egui_ctx.request_repaint();
    }

    /// The strokes of the current tool, as indices into the edit's strokes
    /// in the order they were made: the stroke history's rows and what Select
    /// picks from on the photo.
    pub(crate) fn inpaint_tool_strokes(&self) -> Vec<usize> {
        let tool = self.inpaint.tool;
        self.inpaint
            .edits
            .strokes
            .iter()
            .enumerate()
            .filter(|(_, stroke)| {
                tool.matches_stroke_tool(stroke.retouch.map(|retouch| retouch.tool))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// The latest stroke of the current tool that covers the point `x`, `y`
    /// in native pixels: the one on top there.
    pub(crate) fn inpaint_stroke_at(&self, x: f32, y: f32) -> Option<usize> {
        self.inpaint_tool_strokes()
            .into_iter()
            .rev()
            .find(|index| self.inpaint.edits.strokes[*index].covers(x, y))
    }

    /// Applies a click on the stroke at `index` (or, with `None`, on the
    /// photo beside every stroke) to the selection.
    pub(crate) fn click_inpaint_stroke(&mut self, index: Option<usize>, gesture: SelectGesture) {
        self.finish_inpaint_stroke_opacity_edit();
        match index {
            Some(index) => {
                let order = self.inpaint_tool_strokes();
                self.inpaint.selected_strokes.click(index, gesture, &order);
            }
            // A plain click beside the strokes clears the selection; one
            // that adds keeps it.
            None if gesture == SelectGesture::Only => self.inpaint.selected_strokes.clear(),
            None => {}
        }
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn select_all_inpaint_strokes(&mut self) {
        self.finish_inpaint_stroke_opacity_edit();
        let order = self.inpaint_tool_strokes();
        self.inpaint.selected_strokes.select_all(&order);
        self.egui_ctx.request_repaint();
    }

    /// Turns Select on or off. On, a click on the photo selects strokes
    /// instead of painting or placing a source.
    pub(crate) fn set_picking_inpaint_strokes(&mut self, picking: bool) {
        self.inpaint.picking_strokes = picking;
        if picking {
            self.inpaint.source_pick_active = false;
            self.inpaint.active_points.clear();
            self.inpaint.last_brush_uv = None;
            self.inpaint.area_pointer = AreaPointer::default();
        }
        self.inpaint.hovered_stroke = None;
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn delete_inpaint_stroke(&mut self, index: usize) {
        self.delete_inpaint_strokes(&[index]);
    }

    pub(crate) fn delete_selected_inpaint_strokes(&mut self) {
        let selected = self.inpaint.selected_strokes.items().collect::<Vec<_>>();
        self.delete_inpaint_strokes(&selected);
    }

    /// Deletes the strokes at `indices` as one undo step.
    fn delete_inpaint_strokes(&mut self, indices: &[usize]) {
        self.finish_inpaint_stroke_opacity_edit();
        let count = self.inpaint.edits.strokes.len();
        if !indices.iter().any(|index| *index < count) {
            return;
        }
        self.cancel_remove_processing();
        let mut position = 0;
        Arc::make_mut(&mut self.inpaint.edits).strokes.retain(|_| {
            let keep = !indices.contains(&position);
            position += 1;
            keep
        });
        self.inpaint.hovered_stroke = None;
        self.inpaint.selected_strokes.clear();
        self.stop_picking_without_strokes();
        self.note_remove_edit_changed();
        self.egui_ctx.request_repaint();
    }

    /// Ends Select once the current tool has no strokes left, since the
    /// history that turns it off hides then.
    fn stop_picking_without_strokes(&mut self) {
        if self.inpaint.picking_strokes && self.inpaint_tool_strokes().is_empty() {
            self.inpaint.picking_strokes = false;
        }
    }

    /// Sets the opacity of every selected stroke; the change becomes an undo
    /// step once `finish_inpaint_stroke_opacity_edit` runs.
    pub(crate) fn set_selected_inpaint_strokes_opacity(&mut self, opacity: f32) {
        if self.inpaint_processing() || !opacity.is_finite() {
            return;
        }
        let opacity = opacity.clamp(0.0, 1.0);
        let strokes = &self.inpaint.edits.strokes;
        let changes = self.inpaint.selected_strokes.items().any(|index| {
            strokes
                .get(index)
                .is_some_and(|stroke| (stroke.opacity - opacity).abs() > f32::EPSILON)
        });
        if !changes {
            return;
        }
        let strokes = &mut Arc::make_mut(&mut self.inpaint.edits).strokes;
        for index in self.inpaint.selected_strokes.items() {
            if let Some(stroke) = strokes.get_mut(index) {
                stroke.opacity = opacity;
            }
        }
        self.inpaint.stroke_opacity_edit_pending = true;
        self.queue_preview_processing(ProcessingStage::Raw);
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn finish_inpaint_stroke_opacity_edit(&mut self) {
        if !std::mem::take(&mut self.inpaint.stroke_opacity_edit_pending) {
            return;
        }
        self.note_remove_edit_changed();
    }

    pub(in crate::app) fn start_remove_request(
        &mut self,
        frame: &eframe::Frame,
        existing: RemoveEditState,
        selection: RemoveSelection,
        downloads: AiDownloads,
    ) -> bool {
        let Some(raw) = self.develop.loaded_raw.as_ref().cloned() else {
            self.ui.notice = Some(tr("Open a photo before using Remove.").to_owned());
            return false;
        };
        let Some(render_state) = frame.wgpu_render_state() else {
            self.report_error(
                ErrorKind::Retouch,
                tr("GPU rendering is unavailable for Remove.").to_owned(),
            );
            return false;
        };
        let cancellation = Arc::new(AtomicBool::new(false));
        let request = RemoveRequest {
            device: render_state.device.clone(),
            queue: render_state.queue.clone(),
            raw,
            geometry: self.develop.geometry.sanitized(),
            exposure: self.develop.exposure,
            masks: self.masks.stack.clone(),
            existing,
            selection: selection.clone(),
            opacity: self.inpaint.brush_opacity,
            model_root: self.ai_model_root(),
            quality: self.ai.ai_remove_quality,
            downloads,
            program_prewarm: self.export.gpu_prewarm.clone(),
            cancellation: Arc::clone(&cancellation),
        };
        self.inpaint.pending_remove = Some(selection);
        self.inpaint.pending_brush = None;
        self.inpaint.pending_retouch = None;
        self.inpaint.pending_source_switch = None;
        self.inpaint.processing_progress = Some(ForegroundProgress::indeterminate(tr(
            "Preparing local context…",
        )));
        self.inpaint.cancellation = Some(cancellation);
        self.inpaint.job = Some(InpaintJob::Remove(spawn_remove(request)));
        self.egui_ctx
            .request_repaint_after(Duration::from_millis(30));
        true
    }

    /// Fills the Remove draft. The draft stays until the fill succeeds.
    pub(crate) fn commit_remove_draft(&mut self, frame: &eframe::Frame) {
        if self.inpaint_processing() || !self.inpaint.draft.is_initialized() {
            return;
        }
        // An object part still waiting for its selection would fill nothing.
        if self.inpaint.draft.parts().iter().any(|part| {
            matches!(
                &part.geometry,
                crate::pipeline::MaskGeometry::Object { mask: None, strokes, .. } if !strokes.is_empty()
            )
        }) {
            self.ui.notice = Some(tr("Wait for the object selection to finish.").to_owned());
            return;
        }
        self.inpaint.area_pointer = AreaPointer::default();
        self.inpaint.pending_remove = Some(RemoveSelection::Area(self.inpaint.draft.clone()));
        self.inpaint.pending_retouch = None;
        if self.ai_job_may_start(AiFeature::Remove) {
            self.start_ai_job(AiFeature::Remove, AiDownloads::NONE, frame);
        }
    }

    /// Takes back the latest part of the Remove draft.
    pub(crate) fn undo_remove_draft_part(&mut self) {
        if self.inpaint_processing() {
            return;
        }
        if let Some(last) = self.inpaint.draft.parts().len().checked_sub(1) {
            self.inpaint.area_pointer = AreaPointer::default();
            self.remove_area_part(AreaOwner::Remove, last);
        }
    }

    /// Drops the whole Remove draft.
    pub(crate) fn cancel_remove_draft(&mut self) {
        if self.inpaint_processing() || self.inpaint.draft.is_empty() {
            return;
        }
        self.inpaint.area_pointer = AreaPointer::default();
        self.forget_object_target(ObjectTarget::RemoveDraft { part: 0 });
        self.inpaint.clear_draft();
        self.egui_ctx.request_repaint();
    }

    /// Starts a retouch job that adds a stroke, from `source`.
    pub(crate) fn start_retouch_worker(
        &mut self,
        frame: &eframe::Frame,
        brush: RemoveBrushStroke,
        retouch: RetouchStroke,
        source: RetouchSource,
    ) {
        let existing = self.inpaint.edits.as_ref().clone();
        self.spawn_retouch_job(frame, existing, brush, retouch, source, None);
    }

    /// The sources the latest stroke can switch to, while the current tool
    /// is its tool.
    fn latest_stroke_sources(&self) -> Option<&FoundSources> {
        let strokes = &self.inpaint.edits.strokes;
        let tool = strokes.last()?.retouch?.tool;
        if self.inpaint.tool.retouch() != Some(tool) {
            return None;
        }
        self.inpaint.latest_sources.as_ref()?.of_latest(strokes)
    }

    /// Whether the latest stroke can switch to another found source now.
    pub(crate) fn next_retouch_source_available(&self) -> bool {
        !self.inpaint_processing()
            && self
                .latest_stroke_sources()
                .is_some_and(|found| found.advanced().is_some())
    }

    /// Makes the latest stroke again from the next source found for it, as
    /// Lightroom's Heal tool samples another area.
    pub(crate) fn switch_to_next_retouch_source(&mut self, frame: &eframe::Frame) {
        if self.inpaint_processing() {
            return;
        }
        let Some(next) = self
            .latest_stroke_sources()
            .and_then(FoundSources::advanced)
        else {
            return;
        };
        let Some((latest, earlier)) = self.inpaint.edits.strokes.split_last() else {
            return;
        };
        let Some(retouch) = latest.retouch else {
            return;
        };
        let retouch = RetouchStroke {
            alignment: RetouchAlignment::None,
            source: next.current(),
            // The stroke keeps the opacity it was given since.
            opacity: latest.opacity,
            ..retouch
        };
        let Some(brush) = latest.area.brush().cloned() else {
            return;
        };
        let existing = RemoveEditState {
            strokes: earlier.to_vec(),
        };
        self.spawn_retouch_job(
            frame,
            existing,
            brush,
            retouch,
            RetouchSource::Placed,
            Some(next),
        );
    }

    /// Starts a retouch job over the `existing` strokes. With a `switch`,
    /// its stroke replaces the latest one, which `existing` leaves out.
    fn spawn_retouch_job(
        &mut self,
        frame: &eframe::Frame,
        existing: RemoveEditState,
        brush: RemoveBrushStroke,
        retouch: RetouchStroke,
        source: RetouchSource,
        switch: Option<FoundSources>,
    ) {
        if self.inpaint_processing() || brush.points.is_empty() {
            return;
        }
        let Some(raw) = self.develop.loaded_raw.as_ref().cloned() else {
            self.ui.notice = Some(tr("Open a photo before using retouch brushes.").to_owned());
            return;
        };
        let Some(render_state) = frame.wgpu_render_state() else {
            self.report_error(
                ErrorKind::Retouch,
                tr("GPU rendering is unavailable for retouch brushes.").to_owned(),
            );
            return;
        };
        let cancellation = Arc::new(AtomicBool::new(false));
        let request = RetouchRequest {
            device: render_state.device.clone(),
            queue: render_state.queue.clone(),
            raw,
            geometry: self.develop.geometry.sanitized(),
            exposure: self.develop.exposure,
            masks: self.masks.stack.clone(),
            existing,
            brush: brush.clone(),
            retouch,
            source,
            program_prewarm: self.export.gpu_prewarm.clone(),
            cancellation: Arc::clone(&cancellation),
        };
        self.inpaint.pending_remove = None;
        self.inpaint.pending_brush = Some(brush);
        self.inpaint.pending_retouch = Some(retouch);
        self.inpaint.pending_source_switch = switch;
        self.inpaint.processing_progress = Some(ForegroundProgress::indeterminate(tr_fmt(
            "Applying {tool} locally…",
            &[("tool", &tr(retouch.tool.label()))],
        )));
        self.inpaint.cancellation = Some(cancellation);
        self.inpaint.job = Some(InpaintJob::Retouch(spawn_retouch(request)));
        self.egui_ctx
            .request_repaint_after(Duration::from_millis(16));
    }

    pub(crate) fn show_remove_progress_dialog(&mut self, ctx: &egui::Context) {
        if !matches!(self.inpaint.job, Some(InpaintJob::Remove(_))) {
            return;
        }
        let Some(progress) = self.inpaint.processing_progress.clone() else {
            return;
        };
        let tip = self.progress_tip(ctx);
        if (crate::ui::progress_dialog::ProgressDialog {
            id: "remove-operation-progress",
            title: tr("Applying Remove"),
            tiles: None,
            progress: &progress,
            cancel: crate::ui::progress_dialog::ProgressCancel::Offered,
            warning: None,
            tip,
        })
        .show(ctx)
        {
            self.cancel_remove_processing();
        }
    }

    pub(crate) fn advance_remove_worker(&mut self, _frame: &eframe::Frame) {
        let Some(job) = self.inpaint.job.as_ref() else {
            return;
        };
        let mut updated = false;
        let mut progress = None;
        let finished = match job {
            InpaintJob::Remove(receiver) => poll_ai_job(
                self.platform.as_ref(),
                receiver,
                || tr("The Remove worker stopped unexpectedly.").to_owned(),
                |update| {
                    updated = true;
                    progress = Some(match update {
                        AiJobUpdate::Download(download) => model_download_progress(download),
                        // A stroke is filled in one or more passes; show which.
                        AiJobUpdate::Progress(RemoveProgress { completed, total }) if total > 1 => {
                            ForegroundProgress::units(
                                completed as u64,
                                total as u64,
                                Some(tr("areas").to_owned()),
                                tr_fmt(
                                    "Applying {model}",
                                    &[("model", &self.ai.ai_remove_quality.label())],
                                ),
                            )
                        }
                        AiJobUpdate::Progress(RemoveProgress { .. }) => {
                            ForegroundProgress::indeterminate(tr_fmt(
                                "Applying {model}…",
                                &[("model", &self.ai.ai_remove_quality.label())],
                            ))
                        }
                    });
                },
            )
            .map(|result| {
                result.map(|stroke| RetouchOutcome {
                    stroke,
                    found_sources: Vec::new(),
                })
            }),
            InpaintJob::Retouch(receiver) => poll_ai_job(
                self.platform.as_ref(),
                receiver,
                || tr("The Remove worker stopped unexpectedly.").to_owned(),
                |_| updated = true,
            ),
        };
        if let Some(progress) = progress {
            self.inpaint.processing_progress = Some(progress);
        }
        if !updated && finished.is_none() {
            self.egui_ctx
                .request_repaint_after(Duration::from_millis(50));
            return;
        }
        if let Some(result) = finished {
            self.inpaint.job = None;
            self.inpaint.cancellation = None;
            let pending_remove = self.inpaint.pending_remove.take();
            self.inpaint.pending_brush = None;
            let pending_retouch = self.inpaint.pending_retouch.take();
            let source_switch = self.inpaint.pending_source_switch.take();
            self.inpaint.processing_progress = None;
            match result {
                Ok(RetouchOutcome {
                    stroke,
                    found_sources,
                }) => {
                    let applied_tool = stroke
                        .retouch
                        .map(|retouch| tr(retouch.tool.label()))
                        .unwrap_or(tr("Remove"));
                    let notice = match &source_switch {
                        Some(found) => {
                            let (number, count) = found.position();
                            tr_fmt(
                                "Source {number} of {count}",
                                &[("number", &number), ("count", &count)],
                            )
                        }
                        None => tr_fmt("{tool} applied.", &[("tool", &applied_tool)]),
                    };
                    let strokes = &mut Arc::make_mut(&mut self.inpaint.edits).strokes;
                    let found = match source_switch {
                        // Nothing changes the strokes while a job runs: undo,
                        // restores and deletions cancel it first.
                        Some(found) => {
                            strokes.pop();
                            Some(found)
                        }
                        None => FoundSources::found(found_sources),
                    };
                    let filled_draft = stroke.retouch.is_none();
                    strokes.push(stroke);
                    self.inpaint.latest_sources = found
                        .zip(strokes.last())
                        .and_then(|(found, stroke)| LatestStrokeSources::new(stroke, found));
                    self.inpaint.selected_strokes.clear();
                    self.inpaint.hovered_stroke = None;
                    self.note_remove_edit_changed();
                    self.ui.notice = Some(notice);
                    if filled_draft {
                        self.inpaint.clear_draft();
                    }
                }
                Err(error) => {
                    if error.contains("consent to its download again") {
                        self.inpaint.pending_remove = pending_remove;
                        let runtime_download_needed = self.automatic_onnx_runtime_download_needed();
                        self.ai.consent = Some(AiConsent {
                            feature: AiFeature::Remove,
                            model_download_needed: self.model_download_needed(AiFeature::Remove),
                            runtime_download_needed,
                            origin: AiJobOrigin::Requested,
                            requester: AiConsentRequester::Editor,
                        });
                        self.ui.notice = Some(
                            tr_fmt("{model} needs to be installed or re-verified before Remove can continue.", &[("model", &self.ai.ai_remove_quality.label())]),
                        );
                    } else if !error.contains("cancelled") {
                        let tool = pending_retouch
                            .map(|retouch| tr(retouch.tool.label()))
                            .unwrap_or(tr("Remove"));
                        self.report_error(
                            ErrorKind::Retouch,
                            tr_fmt(
                                "{tool} failed: {error}",
                                &[("tool", &tool), ("error", &error)],
                            ),
                        );
                        calibraw_core::diagnostics::record(format!("{tool} failed: {error}"));
                        log::error!("{tool} failed: {error}");
                    }
                }
            }
        }
        self.egui_ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn cancellation_reset_and_restore_reject_late_strokes_and_preserve_their_edit_state() {
        for transition in ["cancel", "reset", "restore"] {
            let mut app = CalibRawApp::empty(&egui::Context::default());
            let cancellation = Arc::new(AtomicBool::new(false));
            let (sender, receiver) = mpsc::channel();
            let edits = Arc::new(RemoveEditState {
                strokes: vec![crate::pipeline::RemoveStroke::default()],
            });
            let restored = Arc::new(RemoveEditState::default());
            app.inpaint.edits = Arc::clone(&edits);
            app.inpaint.job = Some(InpaintJob::Remove(receiver));
            app.inpaint.cancellation = Some(Arc::clone(&cancellation));
            app.inpaint.pending_remove = Some(RemoveSelection::Brush(RemoveBrushStroke::default()));
            app.inpaint.active_points.push(RemoveBrushPoint::default());
            app.inpaint.processing_progress = Some(ForegroundProgress::indeterminate("Testing"));
            app.inpaint.last_brush_uv = Some([0.3, 0.4]);
            app.inpaint.source_point = Some([0.1, 0.2]);
            app.inpaint.aligned_offset = Some([0.2, 0.2]);
            app.inpaint.source_pick_active = true;
            app.inpaint.selected_strokes.select_all(&[0]);
            app.ai.consent = Some(AiConsent {
                feature: AiFeature::Remove,
                model_download_needed: false,
                runtime_download_needed: false,
                origin: AiJobOrigin::Requested,
                requester: AiConsentRequester::Editor,
            });

            match transition {
                "cancel" => app.cancel_remove_processing(),
                "reset" => app.reset_inpainting_state(),
                "restore" => app.install_remove_edits(Arc::clone(&restored)),
                _ => unreachable!(),
            }

            assert!(cancellation.load(Ordering::Acquire));
            assert!(sender
                .send(RemoveEvent::Finished(Ok(
                    crate::pipeline::RemoveStroke::default()
                )))
                .is_err());
            assert!(!app.inpaint_processing());
            assert!(app.inpaint.pending_remove.is_none());
            assert!(app.inpaint.active_points.is_empty());
            assert!(app.inpaint.processing_progress.is_none());
            assert!(app.inpaint.last_brush_uv.is_none());
            assert!(!app.inpaint.source_pick_active);
            if transition == "reset" {
                assert!(app.inpaint.edits.strokes.is_empty());
                assert!(app.inpaint.source_point.is_none());
                assert!(app.inpaint.aligned_offset.is_none());
            } else {
                assert!(Arc::ptr_eq(
                    &app.inpaint.edits,
                    if transition == "cancel" {
                        &edits
                    } else {
                        &restored
                    },
                ));
                assert_eq!(app.inpaint.source_point, Some([0.1, 0.2]));
                assert_eq!(app.inpaint.aligned_offset, Some([0.2, 0.2]));
            }
            assert_eq!(
                app.inpaint.selected_strokes.contains(0),
                transition == "cancel"
            );
        }
    }
}
