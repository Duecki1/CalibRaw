use super::*;
use crate::pipeline::{PreviewHistogram, PreviewHistogramGpu};

const UPDATE_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, PartialEq)]
struct HistogramKey {
    /// The fitted preview's texture, which names the image even while the
    /// reduced preview is the one read.
    texture: egui::TextureId,
    output_revision: u64,
    /// The reduced preview is the one read (`shown_pipeline`).
    reduced: bool,
    geometry: GeometryTransform,
    original: bool,
}

#[derive(Default)]
pub(crate) struct HistogramState {
    pub(crate) visible_this_frame: bool,
    /// The last one read, which belongs to the photo while `displayed` does.
    data: Option<PreviewHistogram>,
    pub(crate) error: bool,
    gpu: super::worker::PreviewToolGpu<PreviewHistogramGpu>,
    requested: Option<HistogramKey>,
    displayed: Option<HistogramKey>,
    pending: bool,
    last_request: Option<Instant>,
}

impl CalibRawApp {
    fn histogram_key(&self) -> Option<HistogramKey> {
        let presented = self
            .preview
            .gpu_pipeline
            .as_ref()
            .and_then(FittedPipeline::presented)?;
        let shown = shown_pipeline(Some(presented), &self.preview.interactive)?;
        Some(HistogramKey {
            texture: presented.texture(),
            output_revision: shown.gpu().output_revision(),
            reduced: !std::ptr::eq(shown, presented),
            geometry: self.develop.geometry,
            original: self.preview.original_requested,
        })
    }

    /// Whether the histogram of `key` is one of the photo as it is shown, also
    /// while a worker renders the preview.
    fn histogram_shows_view(&self, key: HistogramKey) -> bool {
        self.preview.gpu_pipeline.as_ref().is_some_and(|graph| {
            key.texture == graph.source_texture()
                && key.geometry == self.develop.geometry
                && key.original == self.preview.original_requested
        })
    }

    pub(crate) fn current_preview_histogram(&self) -> Option<&PreviewHistogram> {
        self.preview
            .histogram
            .displayed
            .filter(|displayed| self.histogram_shows_view(*displayed))
            .and(self.preview.histogram.data.as_ref())
    }

    /// The histogram last shown, also once its photo is gone.
    pub(crate) fn last_preview_histogram(&self) -> Option<&PreviewHistogram> {
        self.preview.histogram.data.as_ref()
    }

    pub(super) fn update_preview_histogram(&mut self, frame: &eframe::Frame) {
        let visible = std::mem::take(&mut self.preview.histogram.visible_this_frame);
        let key = self.histogram_key();
        // The canvas shows a copy of the last picture, and so the histogram stays.
        let rendering = self.preview.fitted_rendering()
            || self.preview.fitted_released()
            || self.preview.interactive.rendering();
        let requested_is_shown = self
            .preview
            .histogram
            .requested
            .is_some_and(|requested| self.histogram_shows_view(requested));
        let state = &mut self.preview.histogram;
        let Some(render_state) = frame.wgpu_render_state() else {
            return;
        };

        // Drain an already-submitted readback even if the panel has just closed.
        if let Some(result) = state
            .gpu
            .ready()
            .and_then(|gpu| gpu.poll(&render_state.device))
        {
            state.pending = false;
            if requested_is_shown {
                match result {
                    Ok(data) => {
                        state.data = Some(data);
                        state.displayed = state.requested;
                        state.error = false;
                    }
                    Err(error) => {
                        log::warn!("Preview histogram readback failed: {error:#}");
                        state.error = true;
                    }
                }
                self.egui_ctx.request_repaint();
            }
        }
        let Some(key) = key else {
            if rendering {
                return;
            }
            state.displayed = None;
            state.requested = None;
            state.error = false;
            return;
        };
        if state.pending {
            self.egui_ctx
                .request_repaint_after(Duration::from_millis(16));
            return;
        }
        if !visible || state.requested == Some(key) {
            return;
        }
        if let Some(last) = state.last_request {
            let remaining = UPDATE_INTERVAL.saturating_sub(last.elapsed());
            if !remaining.is_zero() {
                self.egui_ctx.request_repaint_after(remaining);
                return;
            }
        }
        let Some(gpu) = state.gpu.prepare(
            &self.egui_ctx,
            &render_state.device,
            PreviewHistogramGpu::new,
        ) else {
            return;
        };
        let source = shown_pipeline(
            self.preview
                .gpu_pipeline
                .as_ref()
                .and_then(FittedPipeline::presented),
            &self.preview.interactive,
        )
        .map(PreviewPipeline::gpu)
        .expect("histogram source exists");
        if gpu.request(
            &render_state.device,
            &render_state.queue,
            source,
            key.geometry,
        ) {
            state.requested = Some(key);
            state.pending = true;
            state.last_request = Some(Instant::now());
            state.error = false;
            self.egui_ctx
                .request_repaint_after(Duration::from_millis(16));
        }
    }
}
