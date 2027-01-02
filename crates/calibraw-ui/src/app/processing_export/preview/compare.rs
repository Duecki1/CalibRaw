//! The original that Compare's Split view and Side by side paint beside the
//! edit (`CalibRawApp::compare_paints_original`).
//!
//! The fitted preview and the zoomed crop render the photo once without its
//! edit, as Full view renders it (`sync_original_preview`), keep a copy of
//! that output and render the edit again in the same frame, before the canvas
//! paints, so the edit never shows the original. The original depends on the
//! source and the part of it a graph covers, not on the edit: a picture is
//! rendered again only for another source (`PreviewState::revision`), another
//! fitted graph or another crop, never while the edit changes.
//!
//! Where the previews render on workers (`delegate_preview_render`), the job
//! that renders the edit again renders the original first
//! ([`OriginalCapture`]), and the canvas keeps what it paints until then.

use super::*;

/// The copies of the original; see the module documentation.
#[derive(Default)]
pub(crate) struct OriginalPictures {
    fitted: Option<(FittedKey, ShownTexture)>,
    crop: Option<(OriginalCrop, ShownTexture)>,
    /// The pictures being rendered.
    fitted_due: Option<(FittedKey, mpsc::Receiver<ShownTexture>)>,
    crop_due: Option<(OriginalCrop, mpsc::Receiver<ShownTexture>)>,
}

/// A render of the original into a picture of it, made in a graph whose own
/// render follows.
pub(in crate::app) struct OriginalCapture {
    params: GpuParams,
    picture: ShownTexture,
    rendered: mpsc::Sender<ShownTexture>,
}

impl OriginalCapture {
    /// The capture, and where its picture arrives.
    fn new(params: GpuParams, picture: ShownTexture) -> (Self, mpsc::Receiver<ShownTexture>) {
        let (rendered, receiver) = mpsc::channel();
        let capture = Self {
            params,
            picture,
            rendered,
        };
        (capture, receiver)
    }

    pub(super) fn render(self, gpu: &RawGpuPipeline, device: &wgpu::Device, queue: &wgpu::Queue) {
        gpu.recompute(queue, device, &self.params);
        self.picture.show(gpu, device, queue);
        // Compare may have ended meanwhile; the picture then goes.
        let _ = self.rendered.send(self.picture);
    }
}

/// What the fitted picture shows: the source of `revision` through the graph
/// `texture` is the registration of, new for every graph.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FittedKey {
    revision: u64,
    texture: egui::TextureId,
}

/// What a crop's picture shows: the part of the source of `revision` the
/// crop's graph covers, at its size.
#[derive(Clone, Copy, PartialEq, Eq)]
struct CropKey {
    revision: u64,
    source_origin: [u32; 2],
    source_size: [u32; 2],
    virtual_origin: [i32; 2],
    virtual_full_size: [u32; 2],
    size: [u32; 2],
}

impl CropKey {
    fn of(detail: &PreviewDetail<CropPipeline>) -> Self {
        Self {
            revision: detail.revision,
            source_origin: detail.source_origin,
            source_size: detail.source_size,
            virtual_origin: detail.virtual_origin,
            virtual_full_size: detail.virtual_full_size,
            size: detail.pipeline.size(),
        }
    }
}

#[derive(Clone, Copy)]
struct OriginalCrop {
    key: CropKey,
    /// Where the crop sits in the photo and which part of its texture shows
    /// it, as `PreviewDetail::uv_rect` and `texture_uv_rect`.
    uv_rect: PreviewUvRect,
    texture_uv_rect: PreviewUvRect,
}

/// A picture of part of the photo, painted over that of the whole one.
#[derive(Clone, Copy)]
pub(crate) struct CropPicture {
    pub(crate) texture: egui::TextureId,
    pub(crate) texture_uv: PreviewUvRect,
    pub(crate) source_uv: PreviewUvRect,
}

impl OriginalPictures {
    /// The original of the whole photo, while it shows the source of
    /// `revision`; `None` until it is rendered.
    pub(crate) fn fitted(&self, revision: u64) -> Option<egui::TextureId> {
        self.fitted
            .as_ref()
            .filter(|(key, _)| key.revision == revision)
            .map(|(_, texture)| texture.texture())
    }

    /// The original of the last zoomed crop of the source of `revision`. It
    /// stays correct for its part of the photo while the view moves on.
    pub(crate) fn crop(&self, revision: u64) -> Option<CropPicture> {
        self.crop
            .as_ref()
            .filter(|(crop, _)| crop.key.revision == revision)
            .map(|(crop, texture)| CropPicture {
                texture: texture.texture(),
                texture_uv: crop.texture_uv_rect,
                source_uv: crop.uv_rect,
            })
    }

    /// Releases the pictures; their textures are retired.
    fn clear(&mut self) {
        *self = Self::default();
    }

    /// Takes the pictures that have been rendered.
    fn receive(&mut self) {
        fn take<K: Copy>(
            due: &mut Option<(K, mpsc::Receiver<ShownTexture>)>,
            shown: &mut Option<(K, ShownTexture)>,
        ) {
            if let Some((key, receiver)) = due {
                match receiver.try_recv() {
                    Ok(texture) => *shown = Some((*key, texture)),
                    Err(mpsc::TryRecvError::Empty) => return,
                    // Its graph was replaced before the render.
                    Err(mpsc::TryRecvError::Disconnected) => {}
                }
                *due = None;
            }
        }
        take(&mut self.fitted_due, &mut self.fitted);
        take(&mut self.crop_due, &mut self.crop);
    }
}

impl CalibRawApp {
    /// Renders the original pictures Compare paints that are missing or no
    /// longer match the graphs, and releases them while Compare does not
    /// paint the original. Call after the zoomed crop is installed and before
    /// the dispatch.
    pub(in crate::app) fn sync_compare_original(&mut self, frame: &eframe::Frame) {
        if !self.compare_paints_original() {
            self.preview.compare_original.clear();
            return;
        }
        self.preview.compare_original.receive();
        // While a touch hold shows the original, the graphs hold no edit to
        // render again; the pictures follow once it ends.
        if self.preview.original_requested {
            return;
        }
        let revision = self.preview.revision;
        let pictures = &self.preview.compare_original;
        let fitted_key = self
            .preview
            .gpu_pipeline
            .as_ref()
            .and_then(FittedPipeline::presented)
            .map(|presented| FittedKey {
                revision,
                texture: presented.texture(),
            })
            .filter(|key| pictures.fitted.as_ref().map(|(shown, _)| shown) != Some(key));
        let crop = self
            .preview
            .detail
            .as_ref()
            .filter(|detail| detail.revision == revision && detail.pipeline.gpu().is_some())
            .map(|detail| OriginalCrop {
                key: CropKey::of(detail),
                uv_rect: detail.uv_rect,
                texture_uv_rect: detail.texture_uv_rect,
            })
            .filter(|due| pictures.crop.as_ref().map(|(shown, _)| shown.key) != Some(due.key));
        if fitted_key.is_none() && crop.is_none() {
            return;
        }
        // The edit renders again right after the original, as the dispatch
        // renders it: wait, as the dispatch does, for its highlight model and
        // for a fitted graph that holds every mask.
        if !self.highlight_model_ready()
            || (fitted_key.is_some() && self.fitted_mask_capacity_stale())
        {
            return;
        }
        let Some(full_raw) = self.develop.loaded_raw.clone() else {
            return;
        };
        if !self.preview.highlight_fit.ready(
            &self.egui_ctx,
            &full_raw,
            &self.preview.original_exposure,
        ) {
            return;
        }
        if let Some(key) = fitted_key {
            self.capture_fitted_original(key, &full_raw, frame);
        }
        // The crop's edit may wait for what the fitted preview owes
        // (`advance_zoomed_processing`), and would leave the original
        // unrendered: its picture then follows in a later frame.
        let fitted_follows = self.preview.fitted_rendering()
            || (self.preview.pending_stage.is_some()
                && !self.defer_background_preview_processing());
        if let Some(crop) = crop.filter(|_| !fitted_follows) {
            self.capture_crop_original(crop, frame);
        }
        // What was rendered on this thread is there already.
        self.preview.compare_original.receive();
        self.egui_ctx.request_repaint();
    }

    /// Renders the original in the fitted graph into its picture, and the edit
    /// again after it.
    fn capture_fitted_original(
        &mut self,
        key: FittedKey,
        full_raw: &Arc<LoadedRaw>,
        frame: &eframe::Frame,
    ) {
        let masks = self.preview_mask_stack();
        let (Some(render_state), Some(raw), Some(gpu)) = (
            frame.wgpu_render_state(),
            self.develop.preview_raw.as_ref(),
            self.preview.pipeline(),
        ) else {
            return;
        };
        let device = &render_state.device;
        // The photo's own camera profile, as Full view shows it.
        let params = GpuParams::new_with_profile_color(
            &self.preview.original_exposure,
            &MaskStack::default(),
            raw,
            &raw.profile_color,
        )
        .with_vignette_geometry(self.develop.geometry);
        let mut edit = self.whole_fitted_job(&masks, raw, Arc::clone(full_raw));
        let delegated = self.delegate_preview_render(device, &edit.params, Batch::Fitted);
        let picture = self.new_picture([gpu.width, gpu.height], render_state);
        let (capture, rendered) = OriginalCapture::new(params, picture);
        if delegated {
            edit.masks = DirtyMasks::take(&mut self.masks.dirty_layers, &masks, raw);
            edit.before = Some(Prelude::Original(Box::new(capture)));
            self.preview.pending_stage = None;
            self.start_fitted_render(edit, render_state);
            self.queue_crop_refresh(ProcessingStage::Tone);
        } else {
            capture.render(gpu, device, &render_state.queue);
            self.preview.pending_stage = Some(ProcessingStage::Raw);
            self.render_fitted_pending_now(frame);
        }
        self.preview.compare_original.fitted_due = Some((key, rendered));
    }

    /// Renders the original in the graph of `crop`, the one in view, into its
    /// picture, and the edit again after it. The canvas keeps painting the
    /// crop's last completed edit until then.
    fn capture_crop_original(&mut self, crop: OriginalCrop, frame: &eframe::Frame) {
        let (Some(render_state), Some(params)) =
            (frame.wgpu_render_state(), self.original_crop_params())
        else {
            return;
        };
        let picture = self.new_picture(crop.key.size, render_state);
        let (capture, rendered) = OriginalCapture::new(params, picture);
        self.preview.detail_pending_stage = Some(ProcessingStage::Raw);
        self.render_crop_pending_now(frame, capture);
        self.preview.compare_original.crop_due = Some((crop, rendered));
    }

    /// A texture to keep what a graph shows in.
    pub(super) fn new_picture(
        &self,
        size: [u32; 2],
        render_state: &eframe::egui_wgpu::RenderState,
    ) -> ShownTexture {
        ShownTexture::new(
            size,
            &render_state.device,
            &mut render_state.renderer.write(),
            &self.preview.retired_textures,
        )
    }

    /// The parameters that render the original in the crop in view.
    fn original_crop_params(&self) -> Option<GpuParams> {
        let detail = self
            .preview
            .detail
            .as_ref()
            .filter(|detail| detail.revision == self.preview.revision)?;
        Some(detail.placement().params(
            &self.preview.original_exposure,
            &MaskStack::default(),
            self.develop.geometry,
            &detail.raw,
            &detail.raw.profile_color,
        ))
    }

    /// Shows the original in the crop in view, on a worker where the previews
    /// render on one. A crop whose graph a worker holds shows it once it is
    /// installed, which forgets `original_rendered_state`.
    pub(super) fn show_original_crop(&mut self, frame: &eframe::Frame) {
        let (Some(render_state), Some(params), Some(detail)) = (
            frame.wgpu_render_state(),
            self.original_crop_params(),
            self.preview.detail.as_ref(),
        ) else {
            return;
        };
        let Some(gpu) = detail.pipeline.gpu() else {
            return;
        };
        let (device, queue) = (&render_state.device, &render_state.queue);
        if !self.delegate_preview_render(device, &params, Batch::Detail) {
            gpu.recompute(queue, device, &params);
            detail.pipeline.show_completed(device, queue);
            return;
        }
        let edit = CropEdit {
            first: ProcessingStage::Raw,
            params,
            masks: Arc::default(),
            mask_region: detail.mask_source_region,
            mask_extent: detail.mask_texture_extent,
            dirty_layers: None,
            remove: Arc::default(),
            exposure: self.preview.original_exposure,
            before: None,
            shows_original: true,
        };
        self.start_crop_edit_render(frame, edit);
    }
}
