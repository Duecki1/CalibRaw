use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::MaskEffect;

impl CalibRawApp {
    pub(in crate::app) fn interactive_detail_mask_edit(&self) -> bool {
        self.preview.zoom > DETAIL_ZOOM_START
            && self.masks.interaction_dirty_layer.is_some()
            && self.egui_ctx.input(|input| input.pointer.primary_down())
    }

    /// Whether the fitted preview waits for the end of the current drag, which
    /// something else follows: the reduced preview of a dragged control
    /// (`interactive`), or, zoomed in, the sharp crop. It keeps its pending
    /// work until the pointer lifts.
    ///
    /// The crop takes its tone statistics from a full-frame preview. The
    /// fitted one has them unless the drag moves them; then the navigation
    /// proxy follows the drag and supplies them. Its full-image maps would
    /// differ from the fitted preview's, so an edit that reads them renders
    /// the fitted preview as well.
    pub(in crate::app) fn defer_background_preview_processing(&self) -> bool {
        self.interactive_following()
            || (self.crop_follows_drag()
                && (self.preview.fitted_tone_is_current()
                    || (self.preview.navigation.is_some() && !self.edit_reads_full_image_maps())))
    }

    /// Whether the previews render full-image maps for the edit.
    fn edit_reads_full_image_maps(&self) -> bool {
        reads_full_image_maps(&self.develop.target_exposure, &self.preview_mask_stack())
    }

    /// Whether the navigation proxy waits for the end of the current drag. It
    /// only supplies the tone statistics of the crop, sharp or reduced, that
    /// follows the drag, so it waits unless the drag moves them.
    pub(in crate::app) fn defer_navigation_preview(&self) -> bool {
        if !self.preview.zoomed_in() {
            return self.interactive_following();
        }
        (self.interactive_following() || self.crop_follows_drag())
            && !self.preview.navigation_owes_statistics()
    }

    /// Whether a control or a mask is dragged while the sharp crop covers the
    /// view.
    fn crop_follows_drag(&self) -> bool {
        self.preview.zoomed_in()
            && self.egui_ctx.input(|input| input.pointer.primary_down())
            && self.preview_detail_is_current()
    }

    /// Queues the previews for the edited exposure. One whose highlight model
    /// is not cached waits for its fit, and the previews render it once it is
    /// fitted (`HighlightModelFit`).
    pub(crate) fn mark_pipeline_dirty(&mut self) {
        self.note_edit_changed();
        self.sync_preview_local_white_balance();
        let next_exposure = self.preview_exposure();
        if self.preview.gpu_pipeline.is_none() {
            self.develop.target_exposure = next_exposure;
            return;
        }
        let admitted = match self.develop.loaded_raw.as_ref() {
            Some(source) => self.preview.highlight_fit.admit(
                &self.egui_ctx,
                source,
                &self.develop.target_exposure,
                next_exposure,
            ),
            None => Some(next_exposure),
        };
        match admitted {
            Some(exposure) => self.render_exposure(exposure),
            None => self.note_preview_edit(),
        }
    }

    /// Renders the edit a highlight-model fit has made ready since the last
    /// frame (`HighlightModelFit::advance`). Runs before the previews take
    /// this frame's edits, so they render it in this frame.
    pub(in crate::app) fn render_fitted_exposure(&mut self) {
        if self.preview.gpu_pipeline.is_none() {
            return;
        }
        let Some(source) = self.develop.loaded_raw.as_ref() else {
            return;
        };
        if let Some(exposure) = self.preview.highlight_fit.advance(
            &self.egui_ctx,
            source,
            &self.develop.target_exposure,
        ) {
            self.render_exposure(exposure);
        }
    }

    /// Makes `exposure` what the previews render, queueing the stages it
    /// reaches.
    fn render_exposure(&mut self, exposure: ExposureParams) {
        let before = self.develop.target_exposure;
        if let Some(stage) = affected_stage(&before, &exposure) {
            self.develop.target_exposure = exposure;
            let keeps_statistics = keeps_tone_statistics(&before, &exposure)
                && !self.preview_mask_stack().has_any_active_effect();
            self.queue_preview_edit(stage, !keeps_statistics);
        }
    }

    pub(crate) fn apply_white_balance_area(&mut self, area: [[f32; 2]; 2]) -> bool {
        let preview_source = self.develop.loaded_raw.clone();
        let result = preview_source.as_ref().and_then(|raw| {
            raw.white_balance_offsets_from_area(
                area[0],
                area[1],
                self.develop.exposure.black_point,
                &self.develop.exposure.film,
            )
            .and_then(|offsets| raw.white_balance_from_offsets(offsets))
        });
        self.develop_ui.cancel_area_picker();
        let Some(white_balance) = result else {
            self.report_error(ErrorKind::Sampling, tr("Could not estimate white balance there. Choose a brighter, unclipped neutral area.")
                    .to_owned(),);
            self.egui_ctx.request_repaint();
            return false;
        };
        self.develop.exposure.white_balance = white_balance;
        self.develop.local_white_balance = None;
        self.ui.notice = Some(tr("White balance sampled from the selected image area.").to_owned());
        self.mark_pipeline_dirty();
        true
    }

    /// Renders the crop's next pending stage here, or has a worker render all
    /// of them (`delegate_preview_render`), and `before` ahead of them.
    pub(super) fn advance_zoomed_processing(
        &mut self,
        frame: &eframe::Frame,
        before: Option<OriginalCapture>,
    ) {
        let preview_masks = self.preview_mask_stack();
        let preview_source = self.develop.loaded_raw.clone();
        let Some(stage) = self.preview.detail_pending_stage else {
            return;
        };
        // A worker is rendering the next crop from the edit as it was when it
        // started: what is pending waits for the crop it installs, also when
        // the shown crop kept its graph, or the new crop would replace that
        // render with the older edit.
        if self
            .preview
            .detail_rebuild
            .as_ref()
            .is_some_and(DetailRebuild::rendering)
        {
            return;
        }
        let Some(detail) = self
            .preview
            .detail
            .as_ref()
            .filter(|detail| detail.revision == self.preview.revision)
        else {
            return;
        };
        // A worker is rendering the next crop with the graph: what is
        // pending waits for the crop it installs.
        let Some(gpu) = detail.pipeline.gpu() else {
            return;
        };
        if gpu.mask_layer_capacity() < preview_masks.masks.len().max(1) {
            if let Some(detail) = self.preview.detail.as_mut() {
                detail.revision = self.preview.revision.wrapping_sub(1);
            }
            self.preview.detail_pending_stage = None;
            self.preview.detail_urgent = true;
            self.preview.motion_at = Some(Instant::now());
            self.egui_ctx.request_repaint();
            return;
        }
        let Some(full_raw) = preview_source.as_ref() else {
            self.preview.detail_pending_stage = None;
            return;
        };
        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };

        let interactive = self.interactive_detail_mask_edit();
        let mask_region = detail_mask_update_region(
            &preview_masks,
            detail.source_origin,
            detail.source_size,
            [full_raw.width, full_raw.height],
            Some(detail.mask_source_region),
            interactive,
        );
        let mask_extent =
            detail_mask_texture_extent(mask_region, gpu.mask_atlas_edge(), interactive);
        let mapping_changed =
            detail.mask_source_region != mask_region || detail.mask_texture_extent != mask_extent;
        let render_tier = self.sharp_render_tier();
        let params = DetailPlacement {
            mask_region,
            mask_extent,
            ..detail.placement()
        }
        .params(
            &self.develop.target_exposure,
            &preview_masks,
            self.develop.geometry,
            &detail.raw,
            self.preview_profile_color(&detail.raw),
        )
        .with_look_lut(self.develop.target_look.as_ref())
        .with_local_white_balance(self.develop.target_local_white_balance.as_ref())
        .with_render_tier(render_tier);
        let delegated = self.delegate_preview_render(&render_state.device, &params, Batch::Detail);
        if !delegated && !self.edit_programs_ready(&params, &detail.raw) {
            return;
        }
        let fitted_follows =
            self.preview.pending_stage.is_some() && !self.defer_background_preview_processing();
        if fitted_follows
            && params.needs_defocus_map()
            && self.preview.fitted_tone_is_current()
            && !self.crop_is_outdated()
        {
            // The crop shares the Lens Blur map the fitted preview builds anew
            // in its output stage. Two crops need not wait for it: one that
            // does not show the fitted preview's last render yet, or edits in
            // quick succession would hold it back until the last of them; and
            // one whose edit moves the tone statistics, which takes the map of
            // the navigation proxy, rendered with the edit, and renders again
            // with the fitted preview's statistics.
            return;
        }
        if self.preview.pending_stage.is_some() && (delegated || fitted_follows) {
            // The fitted preview's own render builds what the full frame lacks,
            // on its worker where it has one. The crop would have the maps
            // built on this thread, and would render without a scene bake,
            // which only that render allocates.
            let lacking = self
                .preview
                .full_frame()
                .is_some_and(|full_frame| !full_frame.holds_shared_inputs(&params));
            if lacking {
                return;
            }
        }
        self.note_sharp_render_tier(&params, render_tier);
        if delegated {
            let dirty = std::mem::replace(
                &mut self.masks.detail_dirty_layers,
                [false; MAX_LOCAL_MASKS],
            );
            self.preview.detail_pending_stage = None;
            self.preview.detail_urgent = false;
            self.start_crop_edit_render(
                frame,
                CropEdit {
                    first: stage,
                    params,
                    masks: preview_masks,
                    mask_region,
                    mask_extent,
                    dirty_layers: if mapping_changed {
                        Some([true; MAX_LOCAL_MASKS])
                    } else {
                        dirty.contains(&true).then_some(dirty)
                    },
                    remove: Arc::clone(&self.inpaint.edits),
                    exposure: self.develop.target_exposure,
                    before,
                    shows_original: false,
                },
            );
            return;
        }

        let full_frame = full_frame_tone_pipeline(
            self.preview
                .gpu_pipeline
                .as_ref()
                .and_then(FittedPipeline::presented),
            self.preview.navigation.as_ref(),
            self.preview.fitted_tone_is_current(),
        );
        let Some(detail) = self.preview.detail.as_mut() else {
            return;
        };
        let Some(gpu) = detail.pipeline.gpu() else {
            return;
        };
        if let Some(before) = before {
            before.render(gpu, &render_state.device, &render_state.queue);
        }
        if mapping_changed
            || (stage == ProcessingStage::Output
                && self.masks.detail_dirty_layers.iter().any(|dirty| *dirty))
        {
            if let Err(error) = Self::upload_detail_masks(
                gpu,
                &render_state.queue,
                &preview_masks,
                full_raw,
                mask_region,
                mask_extent,
                (!mapping_changed).then_some(&self.masks.detail_dirty_layers),
            ) {
                self.report_error(ErrorKind::Preview, error);
                self.preview.detail_pending_stage = None;
                return;
            }
            detail.mask_source_region = mask_region;
            detail.mask_texture_extent = mask_extent;
            self.masks.detail_dirty_layers.fill(false);
        }

        if let Err(error) = dispatch_detail_stage(
            gpu,
            &render_state.queue,
            &render_state.device,
            &params,
            stage,
            full_frame,
            detail.remove_scene(&self.inpaint.edits, full_raw, &self.develop.target_exposure),
        ) {
            self.report_error(
                ErrorKind::Preview,
                tr_fmt(
                    "Could not apply Remove to zoomed preview: {error}",
                    &[("error", &format!("{error:#}"))],
                ),
            );
            self.preview.detail_pending_stage = None;
            return;
        }
        if stage == ProcessingStage::Output {
            // The crop is complete: the canvas paints it from now on.
            detail
                .pipeline
                .show_completed(&render_state.device, &render_state.queue);
        }
        self.preview.detail_pending_stage = match stage {
            ProcessingStage::Raw => Some(ProcessingStage::Tone),
            ProcessingStage::Tone => Some(ProcessingStage::Output),
            ProcessingStage::Output => None,
        };
        if self.preview.detail_pending_stage.is_none() {
            detail.revision = self.preview.revision;
            self.preview.detail_urgent = false;
        }
        self.egui_ctx.request_repaint();
    }

    /// Submits the pending work of every preview as one batch, once the
    /// previous batch has finished on the GPU (`PreviewDispatchGate`).
    pub(in crate::app) fn advance_preview_dispatch(&mut self, frame: &eframe::Frame) {
        self.poll_navigation_preview();
        if self.preview.fitted_rendering()
            || self.preview.navigation_rendering()
            || self.preview.interactive.rendering()
        {
            return;
        }
        self.refresh_outdated_crop();
        self.report_unrendered_effects();
        // Every preview reads the highlight model of the edited exposure from
        // the source's cache, and would measure or fit it here on a miss. Asked
        // before the gate, so the fit overlaps the batch the GPU still runs.
        if self.preview.dispatch_progress().any() && !self.highlight_model_ready() {
            return;
        }
        let render_state = frame.wgpu_render_state();
        if render_state
            .is_some_and(|render_state| !self.preview.dispatch_gate.poll_open(&render_state.device))
        {
            // Edits keep updating target_exposure; the gate requests the
            // frame that renders the newest value.
            return;
        }
        let before = self.preview.dispatch_progress();
        let started = Instant::now();
        self.advance_navigation_preview(frame);
        if self.preview.navigation_rendering() {
            // The crop takes its tone statistics from it.
            return;
        }
        self.advance_processing(frame);
        // Every dispatch advances or clears a pending stage, so an unchanged
        // state means nothing was submitted and the gate can stay open.
        if let Some(render_state) = render_state {
            let after = self.preview.dispatch_progress();
            if after != before
                && !self.preview.fitted_rendering()
                && !self.preview.interactive.rendering()
            {
                // What the batch is timed as is what the user waits for: the
                // reduced preview while it follows a drag, else the sharp
                // preview that is shown.
                let batch = if after.interactive() != before.interactive() {
                    Batch::Interactive
                } else if self.preview.zoomed_in() {
                    // A worker times the crop it renders itself.
                    if before.detail().is_some()
                        && after.detail() != before.detail()
                        && !self.preview.crop_edit_rendering()
                    {
                        Batch::Detail
                    } else {
                        Batch::Other
                    }
                } else if before.fitted().is_some() && after.fitted() != before.fitted() {
                    Batch::Fitted
                } else {
                    Batch::Other
                };
                self.preview.dispatch_gate.close_until_idle(
                    &render_state.queue,
                    &self.egui_ctx,
                    batch,
                    started,
                );
            }
        }
    }

    /// Whether the previews can render the edited exposure without measuring
    /// or fitting its highlight model on this thread (`HighlightModelFit`).
    pub(super) fn highlight_model_ready(&mut self) -> bool {
        let Some(source) = self.develop.loaded_raw.as_ref() else {
            return true;
        };
        self.preview
            .highlight_fit
            .ready(&self.egui_ctx, source, &self.develop.target_exposure)
    }

    /// Shows an error for each effect a preview started to render without
    /// because the GPU could not hold its resources (`UnrenderedEffect`); the
    /// preview shows the photo without it.
    fn report_unrendered_effects(&mut self) {
        let pipelines = [
            self.preview.pipeline(),
            self.preview
                .detail
                .as_ref()
                .and_then(|detail| detail.pipeline.gpu()),
            self.preview
                .navigation
                .as_ref()
                .and_then(PreviewNavigation::gpu),
            self.preview.interactive.gpu(),
        ];
        let mut effects = Vec::new();
        for pipeline in pipelines.into_iter().flatten() {
            for effect in pipeline.take_unrendered_effects() {
                if !effects.contains(&effect) {
                    effects.push(effect);
                }
            }
        }
        for effect in effects {
            self.report_error(
                ErrorKind::GpuMemory,
                tr_fmt(
                    "{effect} is not shown in the preview: there is not enough GPU memory for it.",
                    &[("effect", &tr(effect.label()))],
                ),
            );
        }
    }

    /// Renders every pending stage of the zoomed crop and the fitted
    /// preview, so each batch ends in a displayed update.
    fn advance_processing(&mut self, frame: &eframe::Frame) {
        let zoomed = self.preview.zoom > DETAIL_ZOOM_START;
        // Decided before the crop renders, which can make it current.
        let defer_fitted = self.defer_background_preview_processing();
        let following_drag = self.interactive_following();
        let preview_masks = self.preview_mask_stack();
        // A crop shares the fitted preview's Glow map, which the fitted
        // preview builds in its output stage: it waits for it.
        let crop_waits_for_fitted = zoomed
            && !defer_fitted
            && self.preview.pending_stage.is_some()
            && preview_masks.has_active(MaskEffect::StyledGlow);
        // The reduced preview follows a drag in the sharp one's place, which
        // keeps what it owes until the drag ends.
        if zoomed && !following_drag && !crop_waits_for_fitted {
            self.drain_zoomed_processing(frame);
        }
        if following_drag {
            self.drain_pending_stages(
                |preview| preview.interactive.pending_stage(),
                |app| app.advance_interactive_stage(frame),
            );
        }
        // A crop a worker renders is what the view shows: the fitted preview
        // leaves the GPU to it.
        if defer_fitted || (zoomed && self.preview.crop_edit_rendering()) {
            return;
        }
        // The fitted preview follows while zoomed too: panning can expose any
        // part of it.
        let preview_source = self.develop.loaded_raw.clone();
        self.drain_pending_stages(
            |preview| preview.pending_stage,
            |app| app.advance_main_processing_stage(frame, &preview_masks, &preview_source),
        );
        // Full-frame tone statistics supersede the temporary statistics
        // used by a zoomed crop, so finish that small downstream refresh too.
        if zoomed && !self.preview.fitted_rendering() {
            self.refresh_outdated_crop();
            self.drain_zoomed_processing(frame);
        }
    }

    /// Has the crop render again if the fitted preview, with every edit
    /// rendered, has since built what the crop shares with it: after a drag
    /// the fitted preview waited for, or when the crop took it from the
    /// navigation proxy while a worker had the fitted graph.
    fn refresh_outdated_crop(&mut self) {
        if self.preview.pending_stage.is_none() && self.crop_is_outdated() {
            self.queue_crop_refresh(ProcessingStage::Output);
        }
    }

    /// Whether the fitted preview has built what the crop shares with it since
    /// the crop last took it. False while a worker has either graph.
    fn crop_is_outdated(&self) -> bool {
        self.preview
            .detail
            .as_ref()
            .and_then(|detail| detail.pipeline.gpu())
            .zip(self.preview.pipeline())
            .is_some_and(|(crop, fitted)| crop.shows_outdated_inputs_of(fitted))
    }

    fn drain_zoomed_processing(&mut self, frame: &eframe::Frame) {
        self.drain_pending_stages(
            |preview| preview.detail_pending_stage,
            |app| app.advance_zoomed_processing(frame, None),
        );
    }

    /// Renders the fitted preview's pending stages now, outside the dispatch
    /// gate, as the dispatch would render them.
    pub(super) fn render_fitted_pending_now(&mut self, frame: &eframe::Frame) {
        let preview_masks = self.preview_mask_stack();
        let preview_source = self.develop.loaded_raw.clone();
        self.drain_pending_stages(
            |preview| preview.pending_stage,
            |app| app.advance_main_processing_stage(frame, &preview_masks, &preview_source),
        );
    }

    /// Renders `before` and then the zoomed crop's pending stages now, outside
    /// the dispatch gate, as the dispatch would render them.
    pub(super) fn render_crop_pending_now(
        &mut self,
        frame: &eframe::Frame,
        before: OriginalCapture,
    ) {
        self.advance_zoomed_processing(frame, Some(before));
        self.drain_zoomed_processing(frame);
    }

    /// Runs `advance` until the stage `pending` reads is done or stops
    /// changing, at most once per stage (Raw, Tone, Output).
    fn drain_pending_stages(
        &mut self,
        pending: impl Fn(&PreviewState) -> Option<ProcessingStage>,
        mut advance: impl FnMut(&mut Self),
    ) {
        const STAGES: usize = 3;
        for _ in 0..STAGES {
            let before = pending(&self.preview);
            if before.is_none() {
                break;
            }
            advance(self);
            if pending(&self.preview) == before {
                break;
            }
        }
    }

    fn advance_main_processing_stage(
        &mut self,
        frame: &eframe::Frame,
        preview_masks: &Arc<MaskStack>,
        preview_source: &Option<Arc<LoadedRaw>>,
    ) {
        if self.preview.fitted_rendering() {
            return;
        }
        let Some(stage) = self.preview.pending_stage else {
            return;
        };
        if self.fitted_mask_capacity_stale() {
            // Dispatching would read mask layers the graph does not have. Keep
            // the last frame until the rebuilt graph, which renders every
            // pending change, replaces it.
            self.preview.quality_dirty = true;
            self.egui_ctx.request_repaint();
            return;
        }
        let (Some(raw), Some(pipeline)) = (&self.develop.preview_raw, self.preview.pipeline())
        else {
            self.preview.pending_stage = None;
            return;
        };
        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };

        let render_tier = self.sharp_render_tier();
        let params = GpuParams::new_with_profile_color(
            &self.develop.target_exposure,
            preview_masks,
            raw,
            self.preview_profile_color(raw),
        )
        .with_vignette_geometry(self.develop.geometry)
        .with_look_lut(self.develop.target_look.as_ref())
        .with_local_white_balance(self.develop.target_local_white_balance.as_ref())
        .with_render_tier(render_tier);
        let delegated = self.delegate_preview_render(&render_state.device, &params, Batch::Fitted);
        if !delegated && !self.edit_programs_ready(&params, raw) {
            return;
        }
        if stage == ProcessingStage::Output
            && !delegated
            && self.masks.dirty_layers.iter().any(|dirty| *dirty)
        {
            if let Err(error) = Self::upload_dirty_preview_masks(
                pipeline,
                &render_state.queue,
                preview_masks,
                raw,
                &mut self.masks.dirty_layers,
            ) {
                self.report_error(ErrorKind::Preview, error);
                self.preview.pending_stage = None;
                return;
            }
        }

        let Some(full_raw) = preview_source.as_ref() else {
            self.preview.pending_stage = None;
            return;
        };
        let look_lut_failure = pipeline
            .prepare_look_lut(&render_state.queue, params.look_lut())
            .err();
        if delegated {
            let masks = DirtyMasks::take(&mut self.masks.dirty_layers, preview_masks, raw);
            let job = FittedJob {
                first: stage,
                params,
                source: Arc::clone(full_raw),
                remove: Some(Arc::clone(&self.inpaint.edits)),
                exposure: self.develop.target_exposure,
                masks,
                before: None,
            };
            self.note_sharp_render_tier(&job.params, render_tier);
            self.start_fitted_render(job, render_state);
        } else {
            if let Err(error) = pipeline.dispatch_stage_with_remove(
                &render_state.queue,
                &render_state.device,
                &params,
                stage,
                RemoveSceneContext::full_frame(
                    &self.inpaint.edits,
                    full_raw,
                    &self.develop.target_exposure,
                ),
            ) {
                self.report_error(
                    ErrorKind::Preview,
                    tr_fmt(
                        "Could not apply Remove to preview: {error}",
                        &[("error", &format!("{error:#}"))],
                    ),
                );
                self.preview.pending_stage = None;
                return;
            }
            self.note_sharp_render_tier(&params, render_tier);
        }
        if stage == ProcessingStage::Tone || (delegated && stage == ProcessingStage::Raw) {
            // Once full-frame statistics are ready, replace the temporary
            // navigation statistics in the crop without repeating RAW processing.
            self.queue_crop_refresh(ProcessingStage::Tone);
        }
        self.preview.pending_stage = if delegated {
            None
        } else {
            match stage {
                ProcessingStage::Raw => Some(ProcessingStage::Tone),
                ProcessingStage::Tone => Some(ProcessingStage::Output),
                ProcessingStage::Output => None,
            }
        };
        if let Some(error) = look_lut_failure {
            self.report_look_lut_upload_failure(&error);
        }
    }
}

impl CalibRawApp {
    /// Has the crop in view, if there is one, render again from `stage` on.
    pub(super) fn queue_crop_refresh(&mut self, stage: ProcessingStage) {
        let preview = &mut self.preview;
        if preview
            .detail
            .as_ref()
            .is_some_and(|detail| detail.revision == preview.revision)
        {
            preview.detail_pending_stage = Some(
                preview
                    .detail_pending_stage
                    .map_or(stage, |pending| pending.min(stage)),
            );
        }
    }

    /// Whether a render of a sharp preview with `params`, timed as `batch`,
    /// goes to a worker, to keep a slow one off the event loop. Effects with a
    /// Draft path and scene light bakes are costly even with warm programs on a
    /// shared GPU; how long any other edit takes is measured.
    /// The workers pace their submissions so presentation can use the GPU
    /// between chunks.
    pub(super) fn delegate_preview_render(
        &self,
        device: &wgpu::Device,
        params: &GpuParams,
        batch: Batch,
    ) -> bool {
        self.caps().constrained_memory()
            || super::fitted_render::pace_heavy_edit(device, params)
            || self.preview.dispatch_gate.holds_up_frames(batch)
            || self
                .preview
                .program_template
                .as_ref()
                .is_some_and(|template| !template.effect_programs_ready(params))
    }
}

/// Renders `stage` of a zoomed crop's graph. The crop takes its tone
/// statistics from a full-frame graph (`full_frame`) when there is one, so the
/// tone does not depend on the part of the photo in view.
pub(in crate::app) fn dispatch_detail_stage(
    pipeline: &RawGpuPipeline,
    queue: &wgpu::Queue,
    device: &wgpu::Device,
    params: &GpuParams,
    stage: ProcessingStage,
    full_frame: Option<&RawGpuPipeline>,
    remove: RemoveSceneContext<'_>,
) -> anyhow::Result<()> {
    if stage == ProcessingStage::Tone {
        match full_frame {
            Some(full_frame) => pipeline
                .dispatch_tone_guide_with_inherited_statistics(queue, device, params, full_frame),
            None => pipeline.dispatch_stage(queue, device, params, ProcessingStage::Tone),
        }
        return Ok(());
    }
    if stage == ProcessingStage::Output {
        if let Some(full_frame) = full_frame {
            pipeline.inherit_tone_statistics(queue, device, params, full_frame);
        }
    }
    pipeline.dispatch_stage_with_remove(queue, device, params, stage, remove)
}
