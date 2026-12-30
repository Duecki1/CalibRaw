//! Rendering only the parts of the RAW stage an edit reaches.
//!
//! The RAW stage runs in parts ([`RawPart`]), each of which takes the scene
//! the part before left in `scene_texture` and leaves its own there. A drag of
//! a sharpening or denoise control changes what a late part reads and nothing
//! before it, yet demosaicing costs as much as most of the later parts
//! together.
//!
//! [`RawGpuPipeline::dispatch_stage`] compares what a RAW render reads
//! ([`RawInputs`]) with what the pipeline's last one read. The first render an
//! edit makes different from some part on keeps a copy of the scene that part
//! starts from; the ones after it start from the copy, and one that reads the
//! same as the last leaves the scene as it is. The passes that run are the
//! ones of a whole render, on the same input, so the scene is the same.
//!
//! The copy has a texture of its own ([`SceneCopy`]), as the work textures
//! that are free after the RAW stage are scratch of the output stage. It is
//! allocated for the first render that keeps a scene, stays with the graph,
//! and is refused rather than exceeding the GPU budget; renders are then
//! whole. Only previews resume: an export renders each tile once.
//!
//! Which part reads a value is decided by the shaders that read it: chroma
//! denoise's amount by color_denoise.wgsl alone, the chromatic aberration
//! amount and the lateral coefficients by chromatic_aberration.wgsl, the
//! capture sharpening settings by capture_deconvolution.wgsl. Everything else
//! in the camera uniforms counts as read by reconstruction, the noise model
//! and Denoise Quality among it, which color denoise reads too.
//! `raw_inputs_left_out_of_a_part_are_not_read_by_it` checks this.
//!
//! Anything else that writes the scene or changes the source the RAW stage
//! reads (a new tile, an export's region, a scene read back) forgets the last
//! render ([`RawResume::forget`]).

use super::output_parts::{bytes_equal, same_arc};
use super::*;

/// A part of the RAW stage, in pass order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum RawPart {
    /// Highlight reconstruction and demosaicing with the profiled luminance
    /// denoise, or a raster's or binned view's finish.
    Reconstruction,
    ChromaticAberration,
    ColorDenoise,
    CaptureSharpening,
    /// The Remove patches composited into the scene (`remove_scene`), by the
    /// caller of the stage.
    Remove,
}

/// What a RAW render runs.
pub(super) struct RawPlan {
    /// The part to start at and the texture holding the scene it takes;
    /// `None` to start at reconstruction.
    pub(super) resume: Option<(RawPart, wgpu::Texture)>,
    /// A part later than the first whose input is kept on the way, and the
    /// texture it is copied to.
    pub(super) keep: Option<(RawPart, wgpu::Texture)>,
}

impl RawPlan {
    /// Every part, keeping nothing.
    pub(super) const WHOLE: Self = Self {
        resume: None,
        keep: None,
    };

    /// The first part that runs.
    pub(super) fn start(&self) -> RawPart {
        self.resume
            .as_ref()
            .map_or(RawPart::Reconstruction, |(part, _)| *part)
    }

    /// How `stage_timing` names the render: "Raw", or the part it starts at.
    pub(super) fn timing_label(&self) -> &'static str {
        match self.start() {
            RawPart::Reconstruction => "Raw",
            RawPart::ChromaticAberration => "Raw from Chromatic aberration",
            RawPart::ColorDenoise => "Raw from Color denoise",
            RawPart::CaptureSharpening => "Raw from Capture sharpening",
            RawPart::Remove => "Raw from Remove",
        }
    }
}

/// What a RAW render reads besides the source: the camera uniforms as
/// uploaded, the highlight model they describe and how many iterations of
/// capture sharpening run.
#[derive(Clone)]
pub(super) struct RawInputs {
    camera: CameraUniforms,
    highlight_model: Option<Arc<HighlightModel>>,
    capture_iterations: u32,
}

impl RawInputs {
    pub(super) fn new(params: &GpuParams, uploaded: &UploadedStageUniforms) -> Self {
        let mut camera = uploaded.camera;
        // No RAW pass reads `local_wb_map`; only Tone and Output do.
        camera.local_wb_map = [0; 4];
        Self {
            camera,
            highlight_model: params.highlight_model.clone(),
            capture_iterations: params.capture_iterations(),
        }
    }

    /// The first part whose inputs differ between these and `next`, `None`
    /// when both render the same scene.
    fn first_changed_part(&self, next: &Self) -> Option<RawPart> {
        let same = |before: fn(&CameraUniforms) -> CameraUniforms| {
            bytes_equal(&before(&self.camera), &before(&next.camera))
        };
        if !same(camera_before_chromatic_aberration)
            || !same_arc(self.highlight_model.as_ref(), next.highlight_model.as_ref())
        {
            Some(RawPart::Reconstruction)
        } else if !same(camera_before_color_denoise) {
            Some(RawPart::ChromaticAberration)
        } else if !same(camera_before_capture_sharpening) {
            Some(RawPart::ColorDenoise)
        } else if !bytes_equal(&self.camera, &next.camera)
            || self.capture_iterations != next.capture_iterations
        {
            Some(RawPart::CaptureSharpening)
        } else {
            None
        }
    }
}

/// The last RAW render of a pipeline, to start the next one from.
pub(super) struct RawResume {
    /// What the scene was rendered from.
    scene: Option<RenderedScene>,
    /// What `copy` holds.
    kept: Option<KeptScene>,
    copy: Option<SceneCopy>,
    /// Whether the copy's texture could not be allocated, so renders do not
    /// ask for it again until the source changes.
    copy_refused: bool,
}

struct RenderedScene {
    inputs: RawInputs,
    /// Whether Remove patches were composited into it since.
    patched: bool,
}

/// The scene a part starts from.
struct KeptScene {
    part: RawPart,
    /// The inputs of the render it was copied in.
    inputs: RawInputs,
}

/// A texture of the scene's format and size.
struct SceneCopy {
    texture: wgpu::Texture,
    _reservation: GpuBudgetReservation,
}

impl SceneCopy {
    fn allocate(device: &wgpu::Device, scene: &wgpu::Texture) -> Result<Self> {
        let (size, format) = (scene.size(), scene.format());
        let bytes = texture_allocation_bytes(size.width, size.height, 1, 1, format)?;
        allocate_effect_resources(
            device,
            "kept RAW scene",
            [size.width, size.height],
            1,
            0,
            bytes,
            |reservation| Self {
                texture: create_processing_texture(
                    device,
                    size,
                    format,
                    wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                    "calibraw kept RAW scene",
                ),
                _reservation: reservation,
            },
        )
    }
}

impl RawResume {
    pub(super) const fn new() -> Self {
        Self {
            scene: None,
            kept: None,
            copy: None,
            copy_refused: false,
        }
    }

    /// What a render of `next` into `scene` runs, `None` when the scene is
    /// that render's already.
    pub(super) fn plan(
        &mut self,
        next: &RawInputs,
        device: &wgpu::Device,
        scene: &wgpu::Texture,
    ) -> Option<RawPlan> {
        let Some(rendered) = &self.scene else {
            return Some(RawPlan::WHOLE);
        };
        let changed = match rendered.inputs.first_changed_part(next) {
            Some(part) => part,
            // The caller composites the patches anew, which must not find the
            // last ones.
            None if rendered.patched => RawPart::Remove,
            None => return None,
        };
        let resume = self
            .kept
            .as_ref()
            .filter(|kept| {
                kept.part <= changed
                    && kept
                        .inputs
                        .first_changed_part(next)
                        .is_none_or(|part| part >= kept.part)
            })
            .map(|kept| kept.part)
            .zip(self.copy.as_ref().map(|copy| copy.texture.clone()));
        let start = resume
            .as_ref()
            .map_or(RawPart::Reconstruction, |(part, _)| *part);
        let keep = (changed > start)
            .then(|| self.copy_texture(device, scene))
            .flatten()
            .map(|texture| (changed, texture));
        Some(RawPlan { resume, keep })
    }

    /// The copy's texture, allocated on first use, `None` without memory for
    /// it.
    fn copy_texture(
        &mut self,
        device: &wgpu::Device,
        scene: &wgpu::Texture,
    ) -> Option<wgpu::Texture> {
        if self.copy.is_none() && !self.copy_refused {
            match SceneCopy::allocate(device, scene) {
                Ok(copy) => self.copy = Some(copy),
                Err(error) => {
                    log::info!("every edit renders the whole RAW stage: {error:#}");
                    self.copy_refused = true;
                }
            }
        }
        self.copy.as_ref().map(|copy| copy.texture.clone())
    }

    /// Remembers a render of `inputs` that ran `plan`.
    pub(super) fn record(&mut self, inputs: RawInputs, plan: &RawPlan) {
        if let Some((part, _)) = plan.keep {
            self.kept = Some(KeptScene {
                part,
                inputs: inputs.clone(),
            });
        }
        self.scene = Some(RenderedScene {
            inputs,
            patched: false,
        });
    }

    /// Notes that Remove patches were composited into the scene.
    pub(super) fn note_patched(&mut self) {
        if let Some(scene) = &mut self.scene {
            scene.patched = true;
        }
    }

    /// Forgets the last render and what the copy holds: the next render is
    /// whole.
    pub(super) fn forget(&mut self) {
        self.scene = None;
        self.kept = None;
        self.copy_refused = false;
    }
}

/// `camera` without what only capture sharpening (or later stages) read.
pub(super) fn camera_before_capture_sharpening(camera: &CameraUniforms) -> CameraUniforms {
    CameraUniforms {
        capture_sharpening: [0.0; 4],
        capture_clip: [0.0; 4],
        local_wb_map: [0; 4],
        ..*camera
    }
}

/// `camera` without what only color denoise and the parts after it read.
pub(super) fn camera_before_color_denoise(camera: &CameraUniforms) -> CameraUniforms {
    CameraUniforms {
        chroma_denoise: 0.0,
        ..camera_before_capture_sharpening(camera)
    }
}

/// `camera` without what only the chromatic aberration passes and the parts
/// after them read. The neutral gains beside the amount stay: capture
/// sharpening and color denoise read them too.
pub(super) fn camera_before_chromatic_aberration(camera: &CameraUniforms) -> CameraUniforms {
    let [_amount, red, green, blue] = camera.chromatic_aberration;
    CameraUniforms {
        chromatic_aberration: [0.0, red, green, blue],
        lateral_ca_red: [0.0; 4],
        lateral_ca_blue: [0.0; 4],
        ..camera_before_color_denoise(camera)
    }
}
