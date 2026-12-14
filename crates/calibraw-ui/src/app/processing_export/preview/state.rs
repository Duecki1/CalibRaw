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

    pub(in crate::app) fn fitted_rendering(&self) -> bool {
        self.gpu_pipeline
            .as_ref()
            .is_some_and(|graph| graph.presented().is_none())
    }

    pub(crate) fn processing_pending(&self) -> bool {
        self.fitted_rendering()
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

/// The full-frame pipeline whose tone statistics a zoomed detail crop
/// inherits: the fitted preview while its tone is current, otherwise the
/// navigation preview. Takes fields rather than `&PreviewState` so callers can
/// hold `PreviewState::detail` mutably at the same time.
pub(in crate::app) fn full_frame_tone_pipeline<'a>(
    fitted: Option<&'a PreviewPipeline>,
    navigation: Option<&'a PreviewNavigation>,
    pending_stage: Option<ProcessingStage>,
) -> Option<&'a RawGpuPipeline> {
    let fitted = fitted.map(PreviewPipeline::gpu);
    let navigation = navigation.map(|navigation| navigation.pipeline.gpu());
    let fitted_tone_is_current = !matches!(
        pending_stage,
        Some(ProcessingStage::Raw | ProcessingStage::Tone)
    );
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
    /// model: the idle render shows what the photo was before it, and the
    /// last notice is dismissed.
    pub(in crate::app) fn note_preview_edit(&mut self) {
        self.preview.full_resolution.cancel_running();
        // The edit may need a different graph: a failed crop is tried again.
        self.preview.detail_failed = None;
        self.ui.notice = None;
    }

    pub(crate) fn queue_preview_processing(&mut self, stage: ProcessingStage) {
        self.preview.interactive.note_edit(stage);
        self.note_preview_edit();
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
        self.egui_ctx.request_repaint();
    }

    /// Switches Compare off and ends a touch hold, showing the edit alone.
    pub(crate) fn hide_original_preview(&mut self) {
        self.preview.original_hold = None;
        self.set_compare(false);
        self.refresh_original_preview();
    }

    pub(crate) fn sync_original_preview(&mut self, frame: &eframe::Frame) {
        let preview_masks = self.preview_mask_stack();
        let preview_source = self.develop.loaded_raw.clone();
        let requested_state = (self.preview.original_requested, self.preview.revision);
        if self.preview.original_rendered_state == Some(requested_state) {
            return;
        }

        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };
        let empty_masks = MaskStack::default();
        let exposure = if self.preview.original_requested {
            &self.preview.original_exposure
        } else {
            &self.develop.target_exposure
        };
        let masks = if self.preview.original_requested {
            &empty_masks
        } else {
            &preview_masks
        };
        let look = if self.preview.original_requested {
            None
        } else {
            self.develop.target_look.as_ref()
        };
        // The original shows the photo's own camera profile.
        let previewed_profile = self
            .develop
            .target_profile_color
            .as_ref()
            .filter(|_| !self.preview.original_requested);
        let profile_color = |raw: &'_ LoadedRaw| -> Arc<crate::pipeline::ProfileColor> {
            Arc::clone(previewed_profile.unwrap_or(&raw.profile_color))
        };
        if let Some(full_raw) = preview_source.as_ref() {
            if full_raw.uses_highlight_model(exposure) {
                full_raw.prime_highlight_model(exposure);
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
            let params =
                GpuParams::new_with_profile_color(exposure, masks, raw, &profile_color(raw))
                    .with_vignette_geometry(self.develop.geometry)
                    .with_look_lut(look);
            // The navigation and crop graphs below share these programs and
            // restore the edit synchronously when the original is dismissed.
            if !self.scene_programs_ready(&params) {
                return;
            }
            if self.delegate_fitted_render(&render_state.device, &params) {
                fitted_job = Some(FittedJob {
                    first: ProcessingStage::Raw,
                    params,
                    remove: (!self.preview.original_requested)
                        .then(|| Arc::clone(&self.inpaint.edits)),
                    source: Arc::clone(full_raw),
                    exposure: *exposure,
                });
            } else if self.preview.original_requested {
                pipeline.recompute(&render_state.queue, &render_state.device, &params);
            } else if let Err(error) = pipeline.recompute_with_remove(
                &render_state.queue,
                &render_state.device,
                &params,
                RemoveSceneContext::full_frame(&self.inpaint.edits, full_raw, exposure),
            ) {
                remove_errors.push(tr_fmt(
                    "Could not apply Remove to preview: {error}",
                    &[("error", &format!("{error:#}"))],
                ));
            }
        }
        if let (Some(navigation), Some(full_raw)) =
            (self.preview.navigation.as_ref(), preview_source.as_ref())
        {
            let params = GpuParams::new_with_profile_color(
                exposure,
                masks,
                &navigation.raw,
                &profile_color(&navigation.raw),
            )
            .with_vignette_geometry(self.develop.geometry)
            .with_look_lut(look);
            if self.preview.original_requested {
                navigation.pipeline.gpu().recompute(
                    &render_state.queue,
                    &render_state.device,
                    &params,
                );
            } else if let Err(error) = navigation.pipeline.gpu().recompute_with_remove(
                &render_state.queue,
                &render_state.device,
                &params,
                RemoveSceneContext::full_frame(&self.inpaint.edits, full_raw, exposure),
            ) {
                remove_errors.push(tr_fmt(
                    "Could not apply Remove to navigation preview: {error}",
                    &[("error", &format!("{error:#}"))],
                ));
            }
        }
        // A crop whose graph a worker is rendering is recomputed once it is
        // installed, which forgets `original_rendered_state`.
        if let Some((detail, gpu)) = self
            .preview
            .detail
            .as_ref()
            .filter(|detail| detail.revision == self.preview.revision)
            .and_then(|detail| detail.pipeline.gpu().map(|gpu| (detail, gpu)))
        {
            let mut params = GpuParams::new_for_tile_with_profile_color(
                exposure,
                masks,
                &detail.raw,
                &profile_color(&detail.raw),
                detail.virtual_origin,
                detail.virtual_full_size,
            )
            .with_vignette_geometry(self.develop.geometry)
            .with_look_lut(look);
            if let Some(full_raw) = preview_source.as_ref() {
                params = params.with_mask_uv_rect_and_extent(
                    mask_source_region_uv(
                        detail.mask_source_region,
                        full_raw.width,
                        full_raw.height,
                    ),
                    detail.mask_texture_extent,
                );
            }
            if self.preview.original_requested {
                gpu.recompute(&render_state.queue, &render_state.device, &params);
            } else if let Some(full_raw) = preview_source.as_ref() {
                if let Err(error) = gpu.recompute_with_remove(
                    &render_state.queue,
                    &render_state.device,
                    &params,
                    RemoveSceneContext::new(
                        &self.inpaint.edits,
                        full_raw,
                        exposure,
                        [
                            detail.source_origin[0] as f32,
                            detail.source_origin[1] as f32,
                        ],
                        [detail.source_size[0] as f32, detail.source_size[1] as f32],
                    ),
                ) {
                    remove_errors.push(tr_fmt(
                        "Could not apply Remove to zoomed preview: {error}",
                        &[("error", &format!("{error:#}"))],
                    ));
                }
            }
            detail
                .pipeline
                .show_completed(&render_state.device, &render_state.queue);
        }
        if let Some(job) = fitted_job {
            self.start_fitted_render(job, render_state);
        }
        for error in remove_errors {
            self.report_error(ErrorKind::Preview, error);
        }
        self.preview.original_rendered_state = Some(requested_state);
        self.egui_ctx.request_repaint();
    }
}
