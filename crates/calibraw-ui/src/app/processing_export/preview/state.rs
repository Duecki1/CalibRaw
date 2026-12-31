use super::*;
use crate::i18n::tr_fmt;

impl PreviewState {
    /// The GPU pipeline of the fitted (full-image) preview, if one is shown.
    pub(crate) fn pipeline(&self) -> Option<&RawGpuPipeline> {
        self.gpu_pipeline
            .as_ref()
            .and_then(FittedPipeline::presented)
            .map(PreviewPipeline::gpu)
    }

    pub(in crate::app) fn source_viewport_pixels(&self) -> [u32; 2] {
        if self.source_axes_swapped {
            [self.viewport_pixels[1], self.viewport_pixels[0]]
        } else {
            self.viewport_pixels
        }
    }

    /// The screen the zoomed crop is rendered for: the canvas, and how many
    /// physical pixels the part of the image in view covers along each
    /// source axis. A photo that does not fill the canvas (a landscape photo
    /// on a portrait phone) covers fewer than the canvas has, so sizing the
    /// crop from the canvas would ask for texels the screen cannot show.
    pub(in crate::app) fn detail_view(&self, full_size: [u32; 2]) -> DetailView {
        let canvas_pixels = self.source_viewport_pixels();
        let screen_per_source = self
            .native_zoom
            .filter(|native| native.is_finite() && *native > 0.0)
            .map(|native| f64::from(self.zoom / native));
        let visible_pixels = match screen_per_source {
            Some(screen_per_source) => [0, 1].map(|axis| {
                let span = f64::from((self.visible_uv.max[axis] - self.visible_uv.min[axis]).abs());
                (span * f64::from(full_size[axis]) * screen_per_source)
                    .ceil()
                    .clamp(1.0, f64::from(u32::MAX)) as u32
            }),
            None => canvas_pixels,
        };
        DetailView {
            canvas_pixels,
            visible_pixels,
        }
    }

    /// What dispatching preview work changes: every dispatch advances or
    /// clears a pending stage or creates the navigation proxy.
    pub(in crate::app) fn dispatch_progress(&self) -> DispatchProgress {
        DispatchProgress {
            stages: [
                self.pending_stage,
                self.detail_pending_stage,
                self.navigation_pending_stage,
                self.interactive.pending_stage(),
            ],
            navigation_exists: self.navigation.is_some(),
        }
    }

    /// Whether the view is zoomed in far enough for a sharp crop to cover it.
    pub(in crate::app) fn zoomed_in(&self) -> bool {
        self.zoom > DETAIL_ZOOM_START
    }

    /// The graph a crop takes its tone statistics and maps from
    /// (`full_frame_tone_pipeline`).
    pub(super) fn full_frame(&self) -> Option<&RawGpuPipeline> {
        full_frame_tone_pipeline(
            self.gpu_pipeline
                .as_ref()
                .and_then(FittedPipeline::presented),
            self.navigation.as_ref(),
            self.fitted_tone_is_current(),
        )
    }

    /// Whether the fitted preview has rendered every edit that moves its tone
    /// statistics.
    pub(super) fn fitted_tone_is_current(&self) -> bool {
        !owes_tone(self.pending_stage) || !self.tone_statistics_moved
    }

    /// Whether the navigation proxy owes an edit that moves the tone
    /// statistics.
    pub(super) fn navigation_owes_statistics(&self) -> bool {
        owes_tone(self.navigation_pending_stage) && self.tone_statistics_moved
    }

    /// Whether a worker renders an edit in the graph of the crop in view.
    pub(in crate::app) fn crop_edit_rendering(&self) -> bool {
        self.detail_rebuild
            .as_ref()
            .is_some_and(DetailRebuild::rendering_edit)
    }

    /// Whether a worker renders an edit of one of the previews.
    pub(in crate::app) fn worker_rendering(&self) -> bool {
        self.fitted_rendering()
            || self.navigation_rendering()
            || self.crop_edit_rendering()
            || self.interactive.rendering()
    }

    /// Whether a worker has the fitted graph.
    pub(in crate::app) fn fitted_rendering(&self) -> bool {
        self.gpu_pipeline
            .as_ref()
            .is_some_and(FittedPipeline::rendering)
    }

    /// Whether the fitted graph is released, or will be once its worker is
    /// done with it: its last picture stands in until it is built again.
    pub(in crate::app) fn fitted_released(&self) -> bool {
        self.gpu_pipeline
            .as_ref()
            .is_some_and(FittedPipeline::released)
    }

    pub(crate) fn processing_pending(&self) -> bool {
        self.worker_rendering()
            || self.detail_pending_stage.is_some()
            || self.navigation_pending_stage.is_some()
            || self.pending_stage.is_some()
    }

    pub(crate) fn original_visible(&self) -> bool {
        self.original_requested
    }

    /// Whether a long press showed the original during the current touch.
    /// Canvas tools ignore that touch until it lifts.
    pub(crate) fn original_hold_owns_touch(&self) -> bool {
        self.original_hold
            .is_some_and(|hold| hold.phase != crate::app::AndroidOriginalHoldPhase::Waiting)
    }
}

/// See [`PreviewState::dispatch_progress`].
#[derive(Debug, PartialEq, Eq)]
pub(in crate::app) struct DispatchProgress {
    stages: [Option<ProcessingStage>; 4],
    navigation_exists: bool,
}

impl DispatchProgress {
    /// Whether any preview has a stage pending.
    pub(in crate::app) fn any(&self) -> bool {
        self.stages.iter().any(Option::is_some)
    }

    /// The stage the fitted preview has pending.
    pub(in crate::app) fn fitted(&self) -> Option<ProcessingStage> {
        self.stages[0]
    }

    /// The stage the zoomed crop has pending.
    pub(in crate::app) fn detail(&self) -> Option<ProcessingStage> {
        self.stages[1]
    }

    /// The stage the reduced preview has pending.
    pub(in crate::app) fn interactive(&self) -> Option<ProcessingStage> {
        self.stages[3]
    }
}

/// Whether a preview with this stage pending has its tone statistics to render.
fn owes_tone(pending: Option<ProcessingStage>) -> bool {
    pending.is_some_and(|stage| stage <= ProcessingStage::Tone)
}

/// The full-frame pipeline whose tone statistics a zoomed detail crop
/// inherits: the fitted preview while its tone is current
/// (`PreviewState::fitted_tone_is_current`), otherwise the navigation
/// preview. Takes fields rather than `&PreviewState` so callers can
/// hold `PreviewState::detail` mutably at the same time.
pub(in crate::app) fn full_frame_tone_pipeline<'a>(
    fitted: Option<&'a PreviewPipeline>,
    navigation: Option<&'a PreviewNavigation>,
    fitted_tone_is_current: bool,
) -> Option<&'a RawGpuPipeline> {
    let fitted = fitted.map(PreviewPipeline::gpu);
    let navigation = navigation.and_then(PreviewNavigation::gpu);
    if fitted_tone_is_current {
        fitted.or(navigation)
    } else {
        navigation.or(fitted)
    }
}

impl CalibRawApp {
    /// What the zoomed crop's graph is sized for: the masks it renders, and
    /// what the fitted graph that is resident has reserved.
    pub(in crate::app) fn detail_graph(&self) -> DetailGraph {
        DetailGraph {
            mask_count: self.preview_mask_stack().masks.len(),
            fitted_resident_bytes: self
                .preview
                .pipeline()
                .map_or(0, RawGpuPipeline::resident_bytes),
        }
    }

    /// The halo of the preview's detail tiles, which render the tone guide.
    pub(in crate::app) fn preview_detail_halo(&self) -> u32 {
        let preview_masks = self.preview_mask_stack();
        let guide = crate::pipeline::ToneGuide::Runs;
        if self.preview.original_requested {
            crate::pipeline::required_export_tile_halo(
                &self.preview.original_exposure,
                &MaskStack::default(),
                guide,
            )
        } else {
            crate::pipeline::required_export_tile_halo(
                &self.develop.target_exposure,
                &preview_masks,
                guide,
            )
        }
    }

    pub(in crate::app) fn preview_detail_is_current(&self) -> bool {
        self.preview.detail.as_ref().is_some_and(|detail| {
            let halo = self.preview_detail_halo();
            let requested = PreviewDetailPlan::new(
                detail.full_source_size,
                detail.raw.cfa_kind,
                self.preview.visible_uv,
                self.preview.detail_view(detail.full_source_size),
                self.preview.quality,
                halo,
                self.detail_graph(),
            );
            detail.revision == self.preview.revision
                && detail.processing_halo >= halo
                && !detail.needs_native_refinement(&requested)
                && detail_covers_view(
                    detail.uv_rect,
                    detail.pipeline.size(),
                    detail.source_size,
                    self.preview.visible_uv,
                    &requested,
                )
        })
    }

    pub(crate) fn note_preview_motion(&mut self) {
        // Navigation changes the requested region, not the developed pixels.
        // Keep the last sharp crop visible while its replacement is prepared.
        // A crop being prepared is for a view that is gone: stop it, so the
        // crop for this one starts as soon as the view settles.
        self.preview.cancel_detail_rebuild();
        self.preview.full_resolution.cancel_running();
        self.preview.motion_at = Some(Instant::now());
        self.egui_ctx
            .request_repaint_after(zoom_detail_idle_delay());
    }

    /// What an edit changes at once, also while it waits for its highlight
    /// model: the idle render shows what the photo was before it, the
    /// original no longer covers the edit, and the last notice is dismissed.
    pub(in crate::app) fn note_preview_edit(&mut self) {
        if !self.preview.original_requested {
            self.preview.original_fade.clear();
        }
        self.preview.full_resolution.cancel_running();
        // The edit may need a different graph: a failed crop is tried again.
        self.preview.detail_failed = None;
        self.ui.notice = None;
    }

    /// Queues the previews from `stage` on.
    pub(crate) fn queue_preview_processing(&mut self, stage: ProcessingStage) {
        self.queue_preview_edit(stage, owes_tone(Some(stage)));
    }

    /// Queues the previews from `stage` on for an edit that moves the tone
    /// statistics of the whole photo or not.
    pub(super) fn queue_preview_edit(&mut self, stage: ProcessingStage, moves_statistics: bool) {
        let preview = &mut self.preview;
        let owed = owes_tone(preview.pending_stage) || owes_tone(preview.navigation_pending_stage);
        preview.tone_statistics_moved = moves_statistics || (owed && preview.tone_statistics_moved);
        self.preview.interactive.note_edit(stage);
        self.note_preview_edit();
        if self.preview.fitted_released() {
            // The graph that replaces it renders the whole edit.
            self.preview.quality_dirty = true;
            self.egui_ctx.request_repaint();
            return;
        }
        self.preview.pending_stage = Some(match self.preview.pending_stage {
            Some(existing) => existing.min(stage),
            None => stage,
        });

        if self.preview.zoom > DETAIL_ZOOM_START {
            self.preview.detail_pending_stage = Some(match self.preview.detail_pending_stage {
                Some(existing) => existing.min(stage),
                None => stage,
            });
            self.preview.detail_urgent = true;
        }

        if self.preview.zoom > DETAIL_ZOOM_START {
            self.preview.navigation_pending_stage =
                Some(match self.preview.navigation_pending_stage {
                    Some(existing) => existing.min(stage),
                    None => stage,
                });
        }

        self.egui_ctx.request_repaint();
    }

    /// Shows the original while Compare shows it in Full view or a touch
    /// hold shows it ([`crate::app::AndroidOriginalHoldPhase::ShowingOriginal`]),
    /// after either changed.
    pub(crate) fn refresh_original_preview(&mut self) {
        let held = self.preview.original_hold.is_some_and(|hold| {
            hold.phase == crate::app::AndroidOriginalHoldPhase::ShowingOriginal
        });
        let requested = self.preview.original_toggled || held;
        if self.preview.original_requested == requested {
            return;
        }
        self.preview.original_requested = requested;
        self.preview.original_rendered_state = None;
        self.preview.original_fade.switch();
        self.egui_ctx.request_repaint();
    }

    /// Switches Compare off and ends a touch hold, showing the edit alone.
    pub(crate) fn hide_original_preview(&mut self) {
        self.preview.original_hold = None;
        self.set_compare(false);
        self.refresh_original_preview();
    }

    /// The render of every stage of what the fitted preview shows, in the
    /// graph of `raw`: the original while it is requested, else the edit with
    /// `edit_masks`, whose layers the graph holds.
    pub(super) fn whole_fitted_job(
        &self,
        edit_masks: &MaskStack,
        raw: &LoadedRaw,
        source: Arc<LoadedRaw>,
    ) -> FittedJob {
        let (params, remove, exposure) = if self.preview.original_requested {
            // The original shows the photo's own camera profile.
            let exposure = self.preview.original_exposure;
            let params = GpuParams::new_with_profile_color(
                &exposure,
                &MaskStack::default(),
                raw,
                &raw.profile_color,
            );
            (params, None, exposure)
        } else {
            let exposure = self.develop.target_exposure;
            let params = GpuParams::new_with_profile_color(
                &exposure,
                edit_masks,
                raw,
                self.preview_profile_color(raw),
            )
            .with_look_lut(self.develop.target_look.as_ref())
            .with_local_white_balance(self.develop.target_local_white_balance.as_ref());
            (params, Some(Arc::clone(&self.inpaint.edits)), exposure)
        };
        FittedJob {
            params: params.with_vignette_geometry(self.develop.geometry),
            first: ProcessingStage::Raw,
            remove,
            source,
            exposure,
            masks: None,
            before: None,
        }
    }

    /// Renders the original or the edit after Compare switched between them.
    /// Returns whether that waits a frame for the fade's copy of what shows,
    /// in which nothing else may render into the graphs or read them.
    #[must_use]
    pub(crate) fn sync_original_preview(&mut self, frame: &eframe::Frame) -> bool {
        let preview_masks = self.preview_mask_stack();
        let preview_source = self.develop.loaded_raw.clone();
        let requested_state = (self.preview.original_requested, self.preview.revision);
        if self.preview.original_rendered_state == Some(requested_state) {
            return false;
        }

        let Some(render_state) = frame.wgpu_render_state() else {
            return false;
        };
        if self.begin_original_fade(frame) {
            self.egui_ctx.request_repaint();
            return true;
        }
        let original = self.preview.original_requested;
        let exposure = if original {
            &self.preview.original_exposure
        } else {
            &self.develop.target_exposure
        };
        if let Some(full_raw) = preview_source.as_ref() {
            if !self
                .preview
                .highlight_fit
                .ready(&self.egui_ctx, full_raw, exposure)
            {
                return false;
            }
        }
        let mut fitted_job = None;
        // Reported once the borrows of `exposure` and the pipelines end.
        let mut remove_errors = Vec::new();
        if let (Some(raw), Some(pipeline), Some(full_raw)) = (
            &self.develop.preview_raw,
            self.preview.pipeline(),
            &preview_source,
        ) {
            let job = self.whole_fitted_job(&preview_masks, raw, Arc::clone(full_raw));
            let delegated =
                self.delegate_preview_render(&render_state.device, &job.params, Batch::Fitted);
            if delegated {
                fitted_job = Some(job);
            } else if original {
                pipeline.recompute(&render_state.queue, &render_state.device, &job.params);
            } else if let Err(error) = pipeline.recompute_with_remove(
                &render_state.queue,
                &render_state.device,
                &job.params,
                RemoveSceneContext::full_frame(&self.inpaint.edits, full_raw, exposure),
            ) {
                remove_errors.push(tr_fmt(
                    "Could not apply Remove to preview: {error}",
                    &[("error", &format!("{error:#}"))],
                ));
            }
        }
        if original {
            self.show_original_crop(frame);
        } else {
            // The navigation proxy always shows the edit, and the dispatch
            // renders it and the crop with the full frame's statistics.
            if self.preview.navigation.is_some() {
                self.preview.navigation_pending_stage = Some(ProcessingStage::Raw);
            }
            self.queue_crop_refresh(ProcessingStage::Raw);
        }
        if let Some(mut job) = fitted_job {
            if let (false, false, Some(raw)) = (
                original,
                self.fitted_mask_capacity_stale(),
                &self.develop.preview_raw,
            ) {
                // It renders every change of the edit that is pending.
                job.masks = DirtyMasks::take(&mut self.masks.dirty_layers, &preview_masks, raw);
                self.preview.pending_stage = None;
            }
            self.start_fitted_render(job, render_state);
        }
        for error in remove_errors {
            self.report_error(ErrorKind::Preview, error);
        }
        self.preview.original_rendered_state = Some(requested_state);
        self.egui_ctx.request_repaint();
        false
    }
}
