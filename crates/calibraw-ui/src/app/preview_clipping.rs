use super::*;
use crate::pipeline::{PreviewClippingGpu, PreviewClippingProgram};

#[derive(Clone, Copy, PartialEq, Eq)]
struct ClippingKey {
    source: egui::TextureId,
    revision: u64,
    shadows: bool,
    highlights: bool,
}

struct ClippingComposite {
    gpu: PreviewClippingGpu,
    texture: egui::TextureId,
    key: Option<ClippingKey>,
}

#[derive(Default)]
pub(crate) struct ClippingState {
    pub(crate) shadows: bool,
    pub(crate) highlights: bool,
    program: super::worker::PreviewToolGpu<PreviewClippingProgram>,
    base: Option<ClippingComposite>,
    detail: Option<ClippingComposite>,
}

impl ClippingState {
    /// Whether the canvas marks clipped pixels.
    pub(crate) fn enabled(&self) -> bool {
        self.shadows || self.highlights
    }
}

fn composite_texture(
    slot: &mut Option<ClippingComposite>,
    program: Option<&PreviewClippingProgram>,
    render: &eframe::egui_wgpu::RenderState,
    source: Option<&PreviewPipeline>,
    shadows: bool,
    highlights: bool,
) -> Option<egui::TextureId> {
    let source = source.filter(|_| shadows || highlights);
    let Some(presented) = source else {
        if let Some(old) = slot.take() {
            render.renderer.write().free_texture(&old.texture);
        }
        return None;
    };
    let source = presented.gpu();
    let key = ClippingKey {
        source: presented.texture(),
        revision: source.output_revision(),
        shadows,
        highlights,
    };
    if slot
        .as_ref()
        .is_some_and(|cached| cached.gpu.size() != [source.width, source.height])
    {
        let old = slot.take().expect("cached composite exists");
        render.renderer.write().free_texture(&old.texture);
    }
    let program = program?;
    let cached = slot.get_or_insert_with(|| {
        let gpu = program.composite(&render.device, source.width, source.height);
        let texture = render.renderer.write().register_native_texture(
            &render.device,
            gpu.view(),
            eframe::wgpu::FilterMode::Linear,
        );
        ClippingComposite {
            gpu,
            texture,
            key: None,
        }
    });
    if cached.key != Some(key) {
        cached
            .gpu
            .update(&render.device, &render.queue, source, shadows, highlights);
        cached.key = Some(key);
    }
    Some(cached.texture)
}

impl CalibRawApp {
    /// Processing runs after canvas layout; refresh textures already used by this frame.
    pub(super) fn refresh_preview_clipping(&mut self, frame: &eframe::Frame) {
        let Some(render) = frame.wgpu_render_state() else {
            return;
        };
        let state = &mut self.preview.clipping;
        for (cached, presented) in [
            (
                &mut state.base,
                self.preview
                    .gpu_pipeline
                    .as_ref()
                    .and_then(FittedPipeline::presented),
            ),
            (
                &mut state.detail,
                self.preview
                    .detail
                    .as_ref()
                    .and_then(|detail| detail.pipeline.presented()),
            ),
        ] {
            let (Some(cached), Some(presented)) = (cached.as_mut(), presented) else {
                continue;
            };
            let Some(previous) = cached.key else { continue };
            // A replaced pipeline is picked up during the next canvas layout.
            if previous.source != presented.texture() {
                continue;
            }
            let source = presented.gpu();
            let key = ClippingKey {
                revision: source.output_revision(),
                shadows: state.shadows,
                highlights: state.highlights,
                ..previous
            };
            if key != previous {
                cached.gpu.update(
                    &render.device,
                    &render.queue,
                    source,
                    key.shadows,
                    key.highlights,
                );
                cached.key = Some(key);
            }
        }
    }

    /// Substitute only the canvas textures. Histogram, picker and export keep the source RGB.
    pub(crate) fn preview_clipping_textures(
        &mut self,
        frame: &eframe::Frame,
    ) -> [Option<egui::TextureId>; 2] {
        let Some(render) = frame.wgpu_render_state() else {
            return [None, None];
        };
        let state = &mut self.preview.clipping;
        let program = if state.enabled() && self.preview.gpu_pipeline.is_some() {
            state
                .program
                .prepare(&self.egui_ctx, &render.device, PreviewClippingProgram::new)
                .map(|program| &*program)
        } else {
            None
        };
        let base_graph = self.preview.gpu_pipeline.as_ref();
        let base = if let Some(graph) = base_graph.filter(|graph| graph.presented().is_none()) {
            state.base.as_ref().and_then(|cached| {
                cached
                    .key
                    .filter(|key| {
                        key.source == graph.source_texture()
                            && key.shadows == state.shadows
                            && key.highlights == state.highlights
                    })
                    .map(|_| cached.texture)
            })
        } else {
            composite_texture(
                &mut state.base,
                program,
                render,
                base_graph.and_then(FittedPipeline::presented),
                state.shadows,
                state.highlights,
            )
        };
        let detail = composite_texture(
            &mut state.detail,
            program,
            render,
            self.preview
                .detail
                .as_ref()
                .filter(|detail| detail.revision == self.preview.revision)
                .and_then(|detail| detail.pipeline.presented()),
            state.shadows,
            state.highlights,
        );
        [base, detail]
    }
}
