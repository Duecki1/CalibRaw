//! Refreshing everything an edit derives from image content (AI masks, scene
//! depth for masks and effects, and range-mask sources) after that image
//! changed. Updates only run when the user asks for one; source changes,
//! loads and pastes just mark the results stale. A result that an edit newly
//! needs, such as scene depth for a first depth effect, comes from the cache or
//! is made at once, or as soon as the running job ends.

use super::*;
use crate::i18n::tr;
use crate::pipeline::{ContentDependencies, ObjectSource};
use calibraw_ai::AiFeature;

/// One pass over every content result, run one model job at a time.
pub(crate) struct AiUpdate {
    steps: VecDeque<AiUpdateStep>,
    failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AiUpdateStep {
    /// A shared result: one subject, sky or scene-depth run serves every user.
    Generated(AiMaskModel),
    Object(ObjectSource),
    /// Every people mask: one people detection, then one body-part
    /// segmentation per person.
    People,
}

impl AiUpdate {
    pub(in crate::app) fn planned(dependencies: &ContentDependencies) -> Self {
        Self {
            steps: AiUpdateStep::plan(dependencies),
            failed: false,
        }
    }
}

impl AiUpdateStep {
    fn plan(dependencies: &ContentDependencies) -> VecDeque<Self> {
        // The depth after the sky, whose model may already have made it
        // (`AiMaskResult::Sky`).
        let generated = [
            (dependencies.subject, AiMaskModel::Subject),
            (dependencies.sky, AiMaskModel::Sky),
            (dependencies.scene_depth, AiMaskModel::Depth),
        ];
        generated
            .into_iter()
            .filter_map(|(needed, model)| needed.then_some(Self::Generated(model)))
            .chain(dependencies.objects.iter().copied().map(Self::Object))
            .chain(dependencies.people.then_some(Self::People))
            .collect()
    }

    fn still_needed(self, dependencies: &ContentDependencies) -> bool {
        match self {
            Self::Generated(AiMaskModel::Subject) => dependencies.subject,
            Self::Generated(AiMaskModel::Sky) => dependencies.sky,
            Self::Generated(AiMaskModel::Depth) => dependencies.scene_depth,
            Self::Object(source) => dependencies.objects.contains(&source),
            Self::People => dependencies.people,
        }
    }
}

impl CalibRawApp {
    /// Content results the edit depends on are stale, or something requires
    /// scene depth that the image does not have yet.
    pub(crate) fn ai_update_needed(&self) -> bool {
        (self.ai.update_needed && !self.masks.stack.content_dependencies().is_empty())
            || self.masks.stack.scene_depth_missing()
    }

    /// Whether the edit holds anything derived from the image. Scene depth
    /// stays with it after the last effect that used it is gone.
    pub(in crate::app) fn holds_content_results(&self) -> bool {
        self.masks.stack.scene_depth.is_some()
            || !self.masks.stack.content_dependencies().is_empty()
    }

    pub(crate) fn ai_update_busy(&self) -> bool {
        self.ai.update.is_some()
            || self.content_job_active()
            || self.content_consent_open()
            || self.mask_source_pending()
    }

    /// Model runs left in the current update, including the one in flight.
    pub(crate) fn ai_update_remaining_runs(&self) -> usize {
        let Some(update) = self.ai.update.as_ref() else {
            return 0;
        };
        let in_flight = self.content_job_active()
            || self.content_consent_open()
            || self.ai.object_pending_target.is_some()
            || !self.ai.people.pending.is_empty();
        update.steps.len() + usize::from(in_flight)
    }

    pub(crate) fn request_ai_update(&mut self, frame: &eframe::Frame) {
        if self.ai_update_busy() {
            self.announce(tr("Wait for the current AI operation to finish.").to_owned());
            return;
        }
        let dependencies = self.masks.stack.content_dependencies();
        if dependencies.is_empty() {
            self.save_completed_ai_update();
            return;
        }
        if self.caps().configurable_ai_runtime
            && dependencies.needs_ai()
            && !self.validate_onnx_runtime_for_ai()
        {
            return;
        }

        // People found before stay: they are forgotten as soon as the
        // content changes, so any still known were found in this content.
        self.masks.source_cache = None;
        self.masks.clear_generated_caches();
        self.ai.object_cache = None;
        if self.mask_source_ready(MaskSourceUse::AiUpdate, frame) {
            self.start_ai_update();
        }
    }

    /// Updates every content result from the mask source just captured.
    pub(super) fn start_ai_update(&mut self) {
        let dependencies = self.masks.stack.content_dependencies();
        self.set_range_mask_sources(|_| true);

        if !dependencies.needs_ai() {
            self.save_completed_ai_update();
            self.ui.notice =
                Some(tr("AI results were refreshed for the current image.").to_owned());
            self.egui_ctx.request_repaint();
            return;
        }
        self.ai.update = Some(AiUpdate::planned(&dependencies));
        self.continue_ai_update();
    }

    /// Gives range components made without a mask source the photo's, once it
    /// is there.
    pub(in crate::app) fn request_range_mask_sources(&mut self, frame: &eframe::Frame) {
        if self.mask_source_ready(MaskSourceUse::Ranges, frame) {
            self.fill_range_mask_sources();
        }
    }

    pub(super) fn fill_range_mask_sources(&mut self) {
        if let Some(source) = &self.masks.source_cache {
            self.persistence
                .history
                .resolve_range_sources(&self.develop.lens_correction, source);
        }
        self.set_range_mask_sources(Option::is_none);
    }

    /// Gives the range components whose source `replaces` the captured one.
    fn set_range_mask_sources(&mut self, replaces: impl Fn(&Option<MaskRgbImage>) -> bool) {
        let source = self.masks.source_cache.clone();
        let mut changed_layers = Vec::new();
        for (mask_index, mask) in self.masks.stack.masks.iter_mut().enumerate() {
            let mut changed = false;
            for component in &mut mask.components {
                if let MaskGeometry::LuminanceRange { source: target, .. }
                | MaskGeometry::ColorRange { source: target, .. }
                | MaskGeometry::DepthRange { source: target, .. } = &mut component.geometry
                {
                    if replaces(target) {
                        *target = source.clone();
                        changed = true;
                    }
                }
            }
            if changed {
                changed_layers.push(mask_index);
            }
        }
        for mask_index in changed_layers {
            self.mark_mask_geometry_dirty(mask_index);
        }
    }

    /// Starts the next step once the previous job and its consent are done.
    pub(in crate::app) fn continue_ai_update(&mut self) {
        while !self.content_job_active() && !self.content_consent_open() {
            let dependencies = self.masks.stack.content_dependencies();
            let Some(step) = self
                .ai
                .update
                .as_mut()
                .and_then(|update| update.steps.pop_front())
            else {
                break;
            };
            if !step.still_needed(&dependencies) {
                continue;
            }
            let feature = match step {
                AiUpdateStep::Generated(model) => {
                    // The update cleared the caches: an earlier step made it.
                    if let Some(result) = self.masks.generated_cache(model) {
                        self.apply_generated_mask(model, result);
                        continue;
                    }
                    generated_feature(model)
                }
                AiUpdateStep::Object(source) => {
                    self.ai.object_pending_target = Some(ObjectTarget::Edit(source));
                    AiFeature::Object
                }
                AiUpdateStep::People => {
                    self.queue_all_people_masks();
                    AiFeature::People
                }
            };
            self.request_content_job(feature);
            if self.content_job_active() || self.content_consent_open() {
                return;
            }
            // The job could not start and reported why; abandoning it may also
            // have ended the update.
            let Some(update) = self.ai.update.as_mut() else {
                return;
            };
            update.failed = true;
        }
        if !self.content_job_active() && !self.content_consent_open() {
            self.finish_ai_update();
        }
    }

    /// Records how a content job that belongs to the running update ended.
    pub(in crate::app) fn advance_ai_update(
        &mut self,
        succeeded: bool,
        interrupted: bool,
        error_message: Option<String>,
    ) {
        if interrupted {
            self.cancel_ai_update();
            return;
        }
        if let Some(update) = self.ai.update.as_mut() {
            update.failed |= !succeeded;
        }
        if let Some(message) = error_message {
            self.report_error(ErrorKind::AiUpdate, message);
        }
        self.continue_ai_update();
    }

    /// Skips the remaining objects after one failed: they would fail the same way.
    pub(in crate::app) fn skip_remaining_object_updates(&mut self) {
        if let Some(update) = self.ai.update.as_mut() {
            update
                .steps
                .retain(|step| !matches!(step, AiUpdateStep::Object(_)));
        }
    }

    fn finish_ai_update(&mut self) {
        let Some(update) = self.ai.update.take() else {
            return;
        };
        if update.failed {
            self.ai.update_needed = true;
            self.report_error(
                ErrorKind::AiUpdate,
                tr("Some AI results could not be updated. The update stays available.").to_owned(),
            );
        } else {
            self.save_completed_ai_update();
            self.ui.notice =
                Some(tr("AI results were refreshed for the current image.").to_owned());
        }
        self.egui_ctx.request_repaint();
    }

    fn save_completed_ai_update(&mut self) {
        self.ai.update_needed = false;
        // Nothing marks scene depth as stale from here on. What no effect
        // uses was not refreshed, and is made again when one needs it.
        if self.masks.stack.scene_depth != self.masks.depth_cache
            && !self.masks.stack.content_dependencies().scene_depth
        {
            self.masks.stack.set_scene_depth(None);
            self.mark_mask_adjustments_dirty();
        }
        // Refreshing may reproduce identical pixels, leaving the edit revision
        // unchanged. Still persist the cleared flag, including after a pending
        // save that captured the old flag.
        self.queue_explicit_sidecar_save();
    }

    pub(in crate::app) fn cancel_ai_update(&mut self) {
        self.ai.update = None;
        self.ai.wanted.clear();
        self.ai.object_pending_target = None;
        self.ai.people.pending.clear();
        self.ai.update_needed = true;
        self.ui.notice = Some(tr("AI update canceled.").to_owned());
        self.egui_ctx.request_repaint();
    }

    /// Forgets update progress and staged content jobs, e.g. when the document
    /// or its mask stack is replaced.
    pub(in crate::app) fn reset_ai_update_state(&mut self) {
        self.ai.update = None;
        self.masks.source_capture = None;
        if self.content_consent_open() {
            self.ai.consent = None;
        }
        self.ai.object_pending_target = None;
        self.ai.objects_waiting.clear();
        self.ai.object_cache = None;
        self.ai.people.pending.clear();
    }

    /// A `model` job outside an update made its result. Where the edit derives
    /// nothing else from the image, nothing is stale any more.
    pub(super) fn note_content_refreshed(&mut self, model: AiMaskModel) {
        let stack = &self.masks.stack;
        let mut others = stack.content_dependencies();
        match model {
            AiMaskModel::Subject => others.subject = false,
            AiMaskModel::Sky => others.sky = false,
            // Depth Range masks also read the photo, which the job left as is.
            AiMaskModel::Depth => {
                others.scene_depth = stack
                    .masks
                    .iter()
                    .flat_map(|mask| &mask.components)
                    .any(|component| component.kind == MaskKind::DepthRange);
            }
        }
        if self.ai.update_needed && others.is_empty() {
            self.save_completed_ai_update();
        }
    }

    /// Requests content an edit newly depends on, such as scene depth after
    /// depth fog is turned on, now or once the running job ends. Results that
    /// were already required are left to the update flow, so reloads and
    /// pastes never start a model.
    pub(crate) fn request_new_content_dependencies(
        &mut self,
        before: &ContentDependencies,
        frame: &eframe::Frame,
    ) {
        let now = self.masks.stack.content_dependencies();
        let newly_required = [
            (now.subject && !before.subject, AiMaskModel::Subject),
            (now.sky && !before.sky, AiMaskModel::Sky),
            (now.scene_depth && !before.scene_depth, AiMaskModel::Depth),
        ];
        for (new, model) in newly_required {
            if new
                && self.generated_result_missing(model)
                && !self.generated_mask_requested(model)
                && !self.ai.wanted.contains(&model)
            {
                self.ai.wanted.push_back(model);
            }
        }
        self.request_wanted_content(frame);
    }

    /// Requests the results edits came to depend on, unless a job runs that
    /// has to end first. Each is asked for once: declined or failed, it is
    /// left to the update flow.
    pub(in crate::app) fn request_wanted_content(&mut self, frame: &eframe::Frame) {
        while !self.ai_update_busy() && !self.foreground_operation_active() {
            let Some(model) = self.ai.wanted.pop_front() else {
                return;
            };
            // The edit may be undone by now, or another job have made it.
            let needed = AiUpdateStep::Generated(model)
                .still_needed(&self.masks.stack.content_dependencies());
            if needed && self.generated_result_missing(model) {
                let _ = self.request_generated_mask(model, frame);
            }
        }
    }

    /// Whether `model`'s job runs or waits for its source or the consent.
    fn generated_mask_requested(&self, model: AiMaskModel) -> bool {
        let feature = generated_feature(model);
        self.foreground_operation_is(ForegroundOperationKind::Ai(feature))
            || self.ai_consent_is_for(feature)
            || self.generated_mask_waits_for_source(model)
    }

    /// Whether the edit has no result of `model` for the image as it is.
    fn generated_result_missing(&self, model: AiMaskModel) -> bool {
        if model == AiMaskModel::Depth {
            // The edit's own may be stale, or of another quality: it stays
            // when the last effect that used it is gone.
            return self.masks.depth_cache.is_none()
                || self.masks.depth_cache != self.masks.stack.scene_depth;
        }
        self.masks
            .stack
            .masks
            .iter()
            .flat_map(|mask| &mask.components)
            .any(|component| {
                generated_mask_model(component.kind) == Some(model)
                    && matches!(component.geometry, MaskGeometry::Ai { mask: None, .. })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::MaskEffect;
    use calibraw_ai::pipeline::{DisparityMap, SceneCamera, SceneDepth, SceneNormals};
    use moduwu_design::ScreenLayout;

    /// A depth effect takes the photo's depth where it was made from the photo
    /// as it is, also after an undo, and has it made otherwise: also when a job
    /// runs as the effect is added, or the edit still holds older depth.
    #[test]
    fn a_new_depth_effect_gets_depth_of_the_photo_as_it_is() {
        let map = MaskImage::new(2, 1, vec![128, 128]).unwrap();
        let depth = SceneDepth::new(
            DisparityMap::new(2, 1, vec![20_000, 65_535]).unwrap(),
            map.clone(),
            SceneNormals::new_octahedral(map.clone(), map).unwrap(),
            SceneCamera {
                focal_tan: 0.4,
                fit: [1.0, 0.0],
                anchors: [1.0, 0.3],
                frame_relief: 2.0,
            },
        )
        .unwrap();
        let frame = eframe::Frame::_new_kittest();
        let mut app = CalibRawApp::empty(&egui::Context::default());
        let add_relight = |app: &mut CalibRawApp| {
            app.masks.stack.global_effects.clear();
            let before = app.masks.stack.content_dependencies();
            assert!(app.add_global_effect(MaskEffect::Relight, ScreenLayout::Horizontal));
            app.request_new_content_dependencies(&before, &frame);
        };

        let (_sender, receiver) = mpsc::channel::<AiMaskEvent>();
        assert!(app.begin_foreground_operation(ForegroundOperation {
            kind: ForegroundOperationKind::Ai(AiFeature::Subject),
            document_id: app.persistence.document_generation,
            cancellation: Arc::new(AtomicBool::new(false)),
            progress: ForegroundProgress::indeterminate("Testing"),
            cancelling: false,
            receiver: ForegroundOperationReceiver::AiMask(receiver),
            context: ForegroundOperationContext::AiMask,
        }));
        add_relight(&mut app);
        assert!(!app.mask_source_pending(), "a job runs");
        app.foreground_operation = None;
        app.request_wanted_content(&frame);
        assert!(app.generated_mask_requested(AiMaskModel::Depth));

        // The result joins the step that added the effect: one undo takes both
        // back, and the photo's depth is there for the next effect.
        app.masks.forget_source();
        app.commit_edit_history_now();
        assert!(
            app.apply_generated_mask(AiMaskModel::Depth, AiMaskResult::SceneDepth(depth.clone()))
        );
        app.commit_edit_history_now();
        app.undo_edit();
        assert!(app.masks.stack.global_effects.is_empty());
        add_relight(&mut app);
        assert_eq!(app.masks.stack.scene_depth.as_ref(), Some(&depth));
        assert!(!app.generated_mask_requested(AiMaskModel::Depth));

        app.masks.stack.global_effects.clear();
        app.note_mask_source_changed();
        add_relight(&mut app);
        assert!(app.generated_mask_requested(AiMaskModel::Depth));
    }

    /// Once a quality setting changes, a result an undo brings back into the
    /// edit stays there, but the next request runs the model at the new quality
    /// instead of sharing it.
    #[test]
    fn a_changed_quality_does_not_reuse_the_results_of_an_undone_edit() {
        use calibraw_ai::models::depth::SceneDepthQuality;
        use calibraw_ai::models::sky::SkyMaskQuality;
        use calibraw_ai::models::subject::SubjectMaskQuality;
        let map = MaskImage::new(2, 1, vec![128, 128]).unwrap();
        let depth = SceneDepth::new(
            DisparityMap::new(2, 1, vec![20_000, 65_535]).unwrap(),
            map.clone(),
            SceneNormals::new_octahedral(map.clone(), map.clone()).unwrap(),
            SceneCamera {
                focal_tan: 0.4,
                fit: [1.0, 0.0],
                anchors: [1.0, 0.3],
                frame_relief: 2.0,
            },
        )
        .unwrap();
        let frame = eframe::Frame::_new_kittest();
        for (model, kind) in [
            (AiMaskModel::Subject, MaskKind::Subject),
            (AiMaskModel::Sky, MaskKind::Sky),
            (AiMaskModel::Depth, MaskKind::DepthRange),
        ] {
            for changes_quality in [false, true] {
                let mut app = CalibRawApp::empty(&egui::Context::default());
                app.commit_edit_history_now();
                app.masks.stack.add_mask(kind, &mask_names()).unwrap();
                let result = match model {
                    AiMaskModel::Subject => AiMaskResult::Probability(map.clone()),
                    AiMaskModel::Sky => AiMaskResult::Sky {
                        mask: map.clone(),
                        depth: None,
                    },
                    AiMaskModel::Depth => AiMaskResult::SceneDepth(depth.clone()),
                };
                assert!(app.apply_generated_mask(model, result));
                app.commit_edit_history_now();
                app.masks.stack.clear();
                app.commit_edit_history_now();
                if changes_quality {
                    app.set_subject_mask_quality(SubjectMaskQuality::Low);
                    app.set_sky_mask_quality(SkyMaskQuality::High);
                    app.set_scene_depth_quality(SceneDepthQuality::Medium);
                }

                app.undo_edit();
                assert_eq!(app.masks.stack.masks.len(), 1);
                assert!(app.request_generated_mask(model, &frame));
                assert_eq!(app.generated_mask_requested(model), changes_quality);
            }
        }
    }
}
