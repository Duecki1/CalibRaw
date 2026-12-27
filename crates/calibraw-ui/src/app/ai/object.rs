use super::*;
use crate::app::AreaOwner;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{MaskComponent, ObjectSource};
use calibraw_ai::{AiDownloads, AiFeature};

const OBJECT_JOB: ForegroundOperationKind = ForegroundOperationKind::Ai(AiFeature::Object);

/// Where an object selection's prompt strokes are and its mask goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ObjectTarget {
    /// A mask's Object component, or an Object area of the subject refinement.
    Edit(ObjectSource),
    /// A part of the Remove draft.
    RemoveDraft { part: usize },
}

/// The object selection a running job makes a mask for.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum ObjectJobTarget {
    /// A mask component, found again by its geometry if masks moved.
    Mask(AiMaskTarget),
    /// A refinement area or a Remove draft part, with its geometry when the
    /// job started: the mask is kept only while the geometry is unchanged.
    Area {
        target: ObjectTarget,
        geometry: MaskGeometry,
    },
}

impl CalibRawApp {
    /// Start a new submask when drawing after a completed object selection.
    pub(crate) fn prepare_object_mask_for_stroke(
        &mut self,
        mask_index: usize,
        component_index: usize,
    ) -> Option<usize> {
        let new_index =
            self.masks
                .stack
                .prepare_object_stroke(mask_index, component_index, &mask_names())?;
        self.masks.overlay_blink = None;
        self.masks.thumbnail_component_mask = None;
        self.masks.brush_mode = BrushMode::Paint;
        Some(new_index)
    }

    /// The component that holds `target`'s prompt strokes and mask.
    pub(crate) fn object_component(&self, target: ObjectTarget) -> Option<&MaskComponent> {
        match target {
            ObjectTarget::Edit(ObjectSource::Mask {
                mask_index,
                component_index,
            }) => self
                .masks
                .stack
                .masks
                .get(mask_index)?
                .components
                .get(component_index),
            ObjectTarget::Edit(ObjectSource::Refinement { area_index }) => self
                .masks
                .stack
                .subject_refinement
                .areas
                .get(area_index)
                .map(|area| &area.part),
            ObjectTarget::RemoveDraft { part } => self.inpaint.draft.parts().get(part),
        }
    }

    fn object_component_mut(&mut self, target: ObjectTarget) -> Option<&mut MaskComponent> {
        match target {
            ObjectTarget::Edit(ObjectSource::Mask {
                mask_index,
                component_index,
            }) => self
                .masks
                .stack
                .masks
                .get_mut(mask_index)?
                .components
                .get_mut(component_index),
            ObjectTarget::Edit(ObjectSource::Refinement { area_index }) => self
                .masks
                .stack
                .subject_refinement
                .areas
                .get_mut(area_index)
                .map(|area| &mut area.part),
            ObjectTarget::RemoveDraft { part } => self.inpaint.draft.parts_mut().get_mut(part),
        }
    }

    /// Redraws what shows `target` after its mask arrived.
    fn object_mask_changed(&mut self, target: ObjectTarget) {
        match target {
            ObjectTarget::Edit(ObjectSource::Mask { mask_index, .. }) => {
                self.mark_mask_geometry_dirty(mask_index);
                self.blink_selected_component();
            }
            ObjectTarget::Edit(ObjectSource::Refinement { .. }) => {
                self.mark_all_mask_layers_dirty();
            }
            ObjectTarget::RemoveDraft { .. } => self.note_remove_draft_changed(),
        }
    }

    /// Clears the prompt of an object selection that ended without a mask, as its
    /// strokes would join the next prompt, and in Remove's area hold up Fill. An AI
    /// update keeps the prompts it makes masks from again.
    pub(super) fn drop_unanswered_object_prompt(&mut self, target: ObjectTarget) {
        if self.ai.update.is_some() {
            return;
        }
        let Some(component) = self
            .object_component_mut(target)
            .filter(|component| component.awaits_object_selection())
        else {
            return;
        };
        if let MaskGeometry::Object { strokes, .. } = &mut component.geometry {
            strokes.clear();
        }
        match target {
            ObjectTarget::Edit(ObjectSource::Mask { mask_index, .. }) => {
                self.mark_mask_geometry_dirty(mask_index);
            }
            ObjectTarget::Edit(ObjectSource::Refinement { .. }) => {
                self.mark_all_mask_layers_dirty();
                self.remove_emptied_object_parts(AreaOwner::Refine);
            }
            ObjectTarget::RemoveDraft { .. } => {
                self.note_remove_draft_changed();
                self.remove_emptied_object_parts(AreaOwner::Remove);
            }
        }
    }

    /// Removes the parts at the end of `owner`'s area whose prompt was cleared: they are
    /// nothing without it. One before other parts stays, empty, as a job or a stroke may
    /// know those by their index.
    fn remove_emptied_object_parts(&mut self, owner: AreaOwner) {
        loop {
            let parts = self.area_parts(owner);
            let emptied = parts.last().is_some_and(|part| {
                matches!(
                    &part.geometry,
                    MaskGeometry::Object { mask: None, strokes, .. } if strokes.is_empty()
                )
            });
            if !emptied {
                return;
            }
            let last = parts.len() - 1;
            self.remove_area_part(owner, last);
        }
    }

    /// Clears the prompts in Remove's area that no selection will answer any more.
    pub(in crate::app) fn drop_unanswered_remove_prompts(&mut self) {
        for part in (0..self.inpaint.draft.parts().len()).rev() {
            self.drop_unanswered_object_prompt(ObjectTarget::RemoveDraft { part });
        }
    }

    /// Whether an object prompt has yet to get its mask: it waits for the mask source or
    /// for an answer about the model's download, or its selection runs.
    pub(in crate::app) fn object_waits_for_mask(&self) -> bool {
        self.object_job_staged_or_running() || self.objects_wait_for_mask_source()
    }

    fn object_job_staged_or_running(&self) -> bool {
        self.foreground_operation_is(OBJECT_JOB) || self.ai_consent_is_for(AiFeature::Object)
    }

    /// Whether the staged or running selection is for `target`.
    fn object_job_is_for(&self, target: ObjectTarget) -> bool {
        let running = self.foreground_operation.as_ref().and_then(|operation| {
            let ForegroundOperationContext::Object { target, .. } = &operation.context else {
                return None;
            };
            Some(match target {
                ObjectJobTarget::Mask(target) => ObjectTarget::Edit(ObjectSource::Mask {
                    mask_index: target.mask_index,
                    component_index: target.component_index,
                }),
                ObjectJobTarget::Area { target, .. } => *target,
            })
        });
        running.or(self.ai.object_pending_target) == Some(target)
    }

    /// Selects the next object painted while the selection of another one ran.
    fn select_waiting_object(&mut self) {
        while !self.ai.objects_waiting.is_empty() && !self.object_job_staged_or_running() {
            let target = self.ai.objects_waiting.remove(0);
            self.request_object_mask(target);
        }
    }

    /// Clears the prompts of the objects that wait for one that got no mask.
    pub(super) fn drop_waiting_objects(&mut self) {
        for target in std::mem::take(&mut self.ai.objects_waiting) {
            self.drop_unanswered_object_prompt(target);
        }
    }

    pub(crate) fn request_object_mask(&mut self, target: ObjectTarget) {
        self.ui.error_dialogs.dismiss_kind(ErrorKind::AiMask);
        let Some(component) = self.object_component(target) else {
            return;
        };
        let crate::pipeline::MaskGeometry::Object { strokes, .. } = &component.geometry else {
            return;
        };
        if !strokes
            .iter()
            .any(|stroke| stroke.positive && !stroke.points.is_empty())
        {
            self.ui.notice =
                Some(tr("Paint inside an object before generating its mask.").to_owned());
            return;
        }
        if self.masks.source_cache.is_none() {
            self.queue_mask_source(MaskSourceUse::Object(target));
            return;
        }
        // Another object waits for its turn; the same one with more strokes starts again.
        if self.ai.update.is_none()
            && self.object_job_staged_or_running()
            && !self.object_job_is_for(target)
        {
            if !self.ai.objects_waiting.contains(&target) {
                self.ai.objects_waiting.push(target);
            }
            return;
        }
        if self.foreground_operation_active() {
            if self.foreground_operation_is(OBJECT_JOB) {
                self.ai.object_pending_target = Some(target);
                self.cancel_foreground_operation();
            } else {
                self.ui.notice =
                    Some(tr("Finish or cancel the current editing operation first.").to_owned());
                self.drop_unanswered_object_prompt(target);
            }
            return;
        }

        self.ai.object_pending_target = Some(target);
        self.request_content_job(AiFeature::Object);
    }

    pub(in crate::app) fn start_object_worker(
        &mut self,
        target: ObjectTarget,
        models: ObjectModels,
        downloads: AiDownloads,
    ) {
        if self.foreground_operation_active() {
            if self.foreground_operation_is(OBJECT_JOB) {
                self.ai.object_pending_target = Some(target);
                self.cancel_foreground_operation();
            }
            return;
        }

        let Some(source) = self.masks.source_cache.clone() else {
            self.report_error(
                ErrorKind::AiMask,
                tr("The original image source is unavailable for object selection.").to_owned(),
            );
            self.drop_unanswered_object_prompt(target);
            return;
        };
        let (strokes, brush_size, edge_refine) = {
            let Some(component) = self.object_component(target) else {
                return;
            };
            let crate::pipeline::MaskGeometry::Object {
                strokes,
                brush_size,
                edge_refine,
                ..
            } = &component.geometry
            else {
                return;
            };
            let captured_brush_size = strokes
                .iter()
                .filter_map(|stroke| (stroke.brush_size > 0.0).then_some(stroke.brush_size))
                .fold(0.0f32, f32::max);
            (
                strokes.clone(),
                if captured_brush_size > 0.0 {
                    captured_brush_size
                } else {
                    *brush_size
                },
                *edge_refine,
            )
        };
        let cache = self
            .ai
            .object_cache
            .as_ref()
            .filter(|(cached, _)| *cached == target)
            .map(|(_, cache)| cache.clone());
        let request = ObjectMaskRequest {
            source_width: source.width,
            source_height: source.height,
            source_rgba: source.rgba.to_vec(),
            strokes,
            brush_size,
            edge_refine,
            cache,
        };
        let job_target = match target {
            ObjectTarget::Edit(ObjectSource::Mask {
                mask_index,
                component_index,
            }) => self
                .masks
                .capture_ai_target(mask_index, component_index)
                .map(ObjectJobTarget::Mask),
            _ => self
                .object_component(target)
                .map(|component| ObjectJobTarget::Area {
                    target,
                    geometry: component.geometry.clone(),
                }),
        };
        let Some(job_target) = job_target else {
            self.report_error(
                ErrorKind::AiMask,
                tr("The selected object mask is no longer available.").to_owned(),
            );
            return;
        };
        self.ai.object_pending_target = None;
        // The consent gate checked the models just before: a download was
        // allowed exactly when they were missing.
        let needs_download = downloads.models.may_download();
        let cancellation = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let receiver = spawn_object_mask(ObjectMaskWorkerRequest {
            models,
            downloads,
            inference: request,
            cancellation: Arc::clone(&cancellation),
        });
        let progress = ForegroundProgress::indeterminate(if needs_download {
            tr("Preparing object-mask models…")
        } else {
            tr("Encoding the image and generating the object mask…")
        });
        self.begin_foreground_operation(ForegroundOperation {
            kind: OBJECT_JOB,
            document_id: self.persistence.document_generation,
            cancellation,
            progress,
            cancelling: false,
            receiver: ForegroundOperationReceiver::Object(receiver),
            context: ForegroundOperationContext::Object {
                target: job_target,
                inference_started: false,
                for_update: self.ai.update.is_some(),
            },
        });
    }

    pub(in crate::app) fn poll_object_worker(&mut self) {
        if !self.foreground_operation_is(OBJECT_JOB) {
            return;
        }
        let Some(mut operation) = self.foreground_operation.take() else {
            return;
        };
        let ForegroundOperationReceiver::Object(receiver) = &operation.receiver else {
            self.foreground_operation = Some(operation);
            return;
        };
        let finished = poll_ai_job(
            self.platform.as_ref(),
            receiver,
            || tr("The object-mask worker stopped unexpectedly.").to_owned(),
            |update| match update {
                AiJobUpdate::Download(progress) => {
                    operation.progress = model_download_progress(progress);
                }
                AiJobUpdate::Progress(ObjectMaskProgress::Inferencing { decoder_only }) => {
                    if let ForegroundOperationContext::Object {
                        inference_started, ..
                    } = &mut operation.context
                    {
                        *inference_started = true;
                    }
                    operation.progress = ForegroundProgress::indeterminate(if decoder_only {
                        tr("Updating the object mask…")
                    } else {
                        tr("Encoding the image and generating the object mask…")
                    });
                }
            },
        );
        let Some(result) = finished else {
            self.foreground_operation = Some(operation);
            return;
        };

        let (target, for_update) = match &operation.context {
            ForegroundOperationContext::Object {
                target, for_update, ..
            } => (Some(target.clone()), *for_update),
            _ => (None, false),
        };
        let updating_all = self.ai.update.is_some() && target.is_some();
        let cancelled = operation.is_cancelled();
        let stale = !operation.is_for_document(self.persistence.document_generation);

        let mut succeeded = false;
        let mut error_message = None;
        // An area selection whose strokes changed while the job ran.
        let mut resegment = None;
        if !cancelled && !stale {
            match (&target, result) {
                (Some(target), Ok(result)) => {
                    let calibraw_ai::models::object::ObjectMaskResult {
                        width,
                        height,
                        mask: pixels,
                        cache,
                    } = result;
                    match MaskImage::new(width, height, pixels) {
                        None => {
                            error_message = Some(
                                tr("Object selection returned malformed dimensions or pixel data.")
                                    .to_owned(),
                            );
                        }
                        Some(mask) => match self.apply_object_mask(target, mask) {
                            Ok(Some(applied)) => {
                                self.ai.object_cache = Some((applied, cache));
                                self.object_mask_changed(applied);
                                succeeded = true;
                            }
                            Ok(None) => {
                                if let ObjectJobTarget::Area { target, .. } = target {
                                    resegment = self.object_component(*target).map(|_| *target);
                                }
                            }
                            Err(error) => error_message = Some(error),
                        },
                    }
                }
                (_, Ok(_)) => {}
                (_, Err(error)) => {
                    error_message = Some(tr_fmt(
                        "Object selection failed: {error}",
                        &[("error", &error)],
                    ));
                }
            }
        }

        if updating_all {
            let pending_target = self.ai.object_pending_target.take();
            if !succeeded {
                self.skip_remaining_object_updates();
            }
            self.advance_ai_update(succeeded, cancelled || stale, error_message);
            if cancelled && !stale {
                if let Some(target) = pending_target {
                    self.request_object_mask(target);
                }
            }
        } else if cancelled || stale {
            if let Some(target) = self.ai.object_pending_target.take() {
                self.request_object_mask(target);
            } else if let Some(target) = target.filter(|_| !stale && !for_update) {
                self.drop_unanswered_job_prompt(&target);
            }
        } else if let Some(target) = resegment {
            self.request_object_mask(target);
        } else if !succeeded {
            let message = error_message.unwrap_or_else(|| {
                if stale {
                    tr("Object selection became stale before inference completed.").to_owned()
                } else {
                    tr("Object selection did not produce a mask.").to_owned()
                }
            });
            self.report_error(ErrorKind::AiMask, message);
            if let Some(target) = target.filter(|_| !for_update) {
                self.drop_unanswered_job_prompt(&target);
            }
        } else {
            self.select_waiting_object();
        }
        self.egui_ctx.request_repaint();
    }
}

impl CalibRawApp {
    /// Where the object selection a job was started for is now; `None` for an
    /// area selection whose strokes changed since, or that was taken back.
    fn find_object_job_target(
        &self,
        target: &ObjectJobTarget,
    ) -> std::result::Result<Option<ObjectTarget>, String> {
        match target {
            ObjectJobTarget::Mask(target) => {
                let (mask_index, component_index) = self.masks.resolve_ai_target(target)?;
                Ok(Some(ObjectTarget::Edit(ObjectSource::Mask {
                    mask_index,
                    component_index,
                })))
            }
            ObjectJobTarget::Area { target, geometry } => Ok(self
                .object_component(*target)
                .filter(|component| component.geometry == *geometry)
                .map(|_| *target)),
        }
    }

    /// [`Self::drop_unanswered_object_prompt`] for a job, if its selection is still as
    /// the job found it, and for the objects waiting for it.
    fn drop_unanswered_job_prompt(&mut self, target: &ObjectJobTarget) {
        self.drop_waiting_objects();
        if let Ok(Some(target)) = self.find_object_job_target(target) {
            self.drop_unanswered_object_prompt(target);
        }
    }

    /// Puts `mask` into the object selection the job made it for, and
    /// returns where that is now; `None` for an area selection whose strokes
    /// changed since, which needs segmenting again.
    fn apply_object_mask(
        &mut self,
        target: &ObjectJobTarget,
        mask: MaskImage,
    ) -> std::result::Result<Option<ObjectTarget>, String> {
        let Some(target) = self.find_object_job_target(target)? else {
            return Ok(None);
        };
        match self
            .object_component_mut(target)
            .map(|component| &mut component.geometry)
        {
            Some(MaskGeometry::Object {
                mask: generated_mask,
                ..
            }) => {
                *generated_mask = Some(mask);
                Ok(Some(target))
            }
            _ => {
                Err(tr("The target component changed type before inference completed.").to_owned())
            }
        }
    }
}
