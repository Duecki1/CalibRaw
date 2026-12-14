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

use super::*;

/// The copies of the original; see the module documentation.
#[derive(Default)]
pub(crate) struct OriginalPictures {
    fitted: Option<(FittedKey, ShownTexture)>,
    crop: Option<OriginalCrop>,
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

struct OriginalCrop {
    key: CropKey,
    texture: ShownTexture,
    /// Where the crop sits in the photo and which part of its texture shows
    /// it, as `PreviewDetail::uv_rect` and `texture_uv_rect`.
    uv_rect: PreviewUvRect,
    texture_uv_rect: PreviewUvRect,
}

/// The original of part of the photo, painted over the whole one.
pub(crate) struct OriginalCropPicture {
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
    pub(crate) fn crop(&self, revision: u64) -> Option<OriginalCropPicture> {
        self.crop
            .as_ref()
            .filter(|crop| crop.key.revision == revision)
            .map(|crop| OriginalCropPicture {
                texture: crop.texture.texture(),
                texture_uv: crop.texture_uv_rect,
                source_uv: crop.uv_rect,
            })
    }

    /// Releases the pictures; their textures are retired.
    fn clear(&mut self) {
        self.fitted = None;
        self.crop = None;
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
        // While a touch hold shows the original, the graphs hold no edit to
        // render again; the pictures follow once it ends.
        if self.preview.original_requested {
            return;
        }
        let revision = self.preview.revision;
        let fitted_key = self
            .preview
            .gpu_pipeline
            .as_ref()
            .and_then(FittedPipeline::presented)
            .map(|presented| FittedKey {
                revision,
                texture: presented.texture(),
            });
        let crop_key = self
            .preview
            .detail
            .as_ref()
            .filter(|detail| detail.revision == revision && detail.pipeline.gpu().is_some())
            .map(CropKey::of);
        let pictures = &self.preview.compare_original;
        let fitted_due = fitted_key
            .is_some_and(|key| pictures.fitted.as_ref().map(|(shown, _)| *shown) != Some(key));
        let crop_due =
            crop_key.is_some_and(|key| pictures.crop.as_ref().map(|crop| crop.key) != Some(key));
        if !fitted_due && !crop_due {
            return;
        }
        // The edit renders again right after the original, as the dispatch
        // renders it: wait, as the dispatch does, for its highlight model and
        // for a fitted graph that holds every mask.
        if !self.highlight_model_ready() || (fitted_due && self.fitted_mask_capacity_stale()) {
            return;
        }
        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };
        let Some(full_raw) = self.develop.loaded_raw.clone() else {
            return;
        };
        // Both pictures must be ready before overwriting the crop. Its edit
        // has to render again in this same frame.
        if self.caps().is_mobile() && crop_due {
            let Some(detail) = self.preview.detail.as_ref() else {
                return;
            };
            let params = detail.placement().params(
                &self.develop.target_exposure,
                &self.preview_mask_stack(),
                self.develop.geometry,
                &detail.raw,
                self.preview_profile_color(&detail.raw),
            );
            if !self.scene_programs_ready(&params) {
                return;
            }
        }
        let original = self.preview.original_exposure;
        if full_raw.uses_highlight_model(&original) {
            full_raw.prime_highlight_model(&original);
        }
        let no_masks = MaskStack::default();
        let geometry = self.develop.geometry;
        let (device, queue) = (&render_state.device, &render_state.queue);

        if let (true, Some(key), Some(raw), Some(presented)) = (
            fitted_due,
            fitted_key,
            self.develop.preview_raw.as_ref(),
            self.preview
                .gpu_pipeline
                .as_ref()
                .and_then(FittedPipeline::presented),
        ) {
            let gpu = presented.gpu();
            // The photo's own camera profile, as Full view shows it.
            let params =
                GpuParams::new_with_profile_color(&original, &no_masks, raw, &raw.profile_color)
                    .with_vignette_geometry(geometry);
            gpu.recompute(queue, device, &params);
            let size = [gpu.width, gpu.height];
            let texture = match self.preview.compare_original.fitted.take() {
                Some((_, texture)) if texture.size() == size => texture,
                _ => ShownTexture::new(
                    size,
                    device,
                    &mut render_state.renderer.write(),
                    &self.preview.retired_textures,
                ),
            };
            texture.show(gpu, device, queue);
            self.preview.compare_original.fitted = Some((key, texture));
            self.preview.pending_stage = Some(ProcessingStage::Raw);
            self.render_fitted_pending_now(frame);
        }

        let crop = self
            .preview
            .detail
            .as_ref()
            .and_then(|detail| detail.pipeline.gpu().map(|gpu| (detail, gpu)));
        if let (true, Some(key), Some((detail, gpu))) = (crop_due, crop_key, crop) {
            let params = detail.placement().params(
                &original,
                &no_masks,
                geometry,
                &detail.raw,
                &detail.raw.profile_color,
            );
            gpu.recompute(queue, device, &params);
            let size = detail.pipeline.size();
            let texture = match self.preview.compare_original.crop.take() {
                Some(crop) if crop.texture.size() == size => crop.texture,
                _ => ShownTexture::new(
                    size,
                    device,
                    &mut render_state.renderer.write(),
                    &self.preview.retired_textures,
                ),
            };
            texture.show(gpu, device, queue);
            self.preview.compare_original.crop = Some(OriginalCrop {
                key,
                texture,
                uv_rect: detail.uv_rect,
                texture_uv_rect: detail.texture_uv_rect,
            });
            // The canvas keeps painting the crop's last completed edit until
            // this render of it completes.
            self.preview.detail_pending_stage = Some(ProcessingStage::Raw);
            self.render_crop_pending_now(frame);
        }
        self.egui_ctx.request_repaint();
    }
}
