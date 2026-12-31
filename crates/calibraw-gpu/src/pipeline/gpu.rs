use super::basicadj::sigmoid_contrast_from_percent;
use super::gpu_cache::PersistentGpuPipelineCache;
use super::sigmoid::{coefficients as sigmoid_coefficients, SigmoidCoefficients};
use crate::pipeline::{
    canonical_remove_scene_to_pipeline_scene, capture_kernel_radius, color_denoise_active_scales,
    color_denoise_support, effect_params, export_mask_atlas_edge_limit, mask_atlas_edge,
    AiDenoisedImage, BinnedSensor, CameraProfile, CfaKind, DenoiseQuality, EffectReach,
    ExposureParams, FilmSource, FilmStock, GeometryMapping, GeometryTransform, HighlightModel,
    HighlightReconstructionMethod, LateralChannel, LensGeometryMap, LoadedRaw, LocalMask,
    MaskEffect, MaskStack, PixelLayout, PointColor, PointCurve, ProcessingStage, ProfileColor,
    ProfileToneCurve, RawThumbnail, RemoveEditState, RemovePatch, SceneDepth, SigmoidParams,
    CAPTURE_EDGE_MASK_REACH, CAPTURE_MASK_BLUR_REACH, CAPTURE_PREPARE_REACH,
    CAPTURE_SHARPEN_SUPPORT, CA_WINDOW_RADIUS, CHROMATIC_ABERRATION_SUPPORT,
    COLOR_DENOISE_SCALE_REACH, COLOR_MIXER_SUPPORT, GLOBAL_TEMPERATURE_LIMIT,
    GLOBAL_TINT_OFFSET_LIMIT, HAZE_BOX_SUPPORT, HAZE_GUIDE_SUPPORT, MASK_DENOISE_LEVEL_REACH,
    MASK_DENOISE_SUPPORT, MAX_EFFECT_COMPONENTS, MAX_LOCAL_MASKS, MAX_POINT_COLORS,
    MAX_POINT_CURVE_POINTS, MAX_RESOLUTION_SCALE, TONE_GUIDE_CELL_SIZE, TONE_GUIDE_SUPPORT,
};
use anyhow::{anyhow, Context, Result};
use bytemuck::{Pod, Zeroable};
use calibraw_core::color_math::{linear_srgb_to_oklab, srgb_decode};
use calibraw_core::luts::{CubeLut, LutId, ResolvedLook};
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::gpu_errors::GpuErrorScopes;
use crate::stage_timing;

mod builder;
mod clipping;
mod construction;
mod diagnostics;
mod effect_inputs;
mod effect_programs;
mod geometry_resample;
mod graphics_atlas;
mod histogram;
mod mask_layers;
mod output_finish;
mod output_parts;
mod preview_budget;
mod program_compile;
mod raw_parts;
mod readback;
mod resources;
mod scene;
mod unrendered;
use scene::{
    LightRead, SceneBake, SceneBakeUniforms, SceneLightKind, SceneLightSet, SceneShadowLight,
    SCENE_BAKE_LAYERS, SCENE_SHADOW_LIGHTS, SCENE_WORKING_LONG_EDGE_MAX,
};
mod defocus;
mod shader_manager;
mod shaders;
mod styled_glow;
use defocus::{
    creative_input_reach, defocus_layout_entries, DefocusRead, DEFOCUS_ENTRIES,
    DEFOCUS_LAYOUT_LABELS, DEFOCUS_PASSES,
};
use styled_glow::{
    styled_glow_layout_entries, STYLED_GLOW_ENTRIES, STYLED_GLOW_LAYOUT_LABELS, STYLED_GLOW_PASSES,
};
mod wait;
mod work;
pub(crate) use work::in_flight_summary;
use work::{
    dispatch_band_entry, DispatchBands, DispatchRect, Pacing, PassDispatch, PassWork, WorkEncoder,
    CHUNK_TARGET, PREVIEW_CHUNK_TARGET,
};

use builder::*;
pub use clipping::{PreviewClippingGpu, PreviewClippingProgram};
use effect_inputs::{
    EffectInputs, FullImageMap, InputBindingSources, InputBoundPass, BROAD_LIGHT_PASSES,
    HAZE_PASSES, SCENE_EMISSION_PASSES,
};
use effect_programs::{EffectModules, EffectPrograms, EffectSet, Readiness};
pub(crate) use geometry_resample::{
    resample_geometry, GeometryFootprint, GeometrySource, LinearRows, ResampledBands,
};
pub use histogram::{PreviewHistogram, PreviewHistogramGpu};
pub(crate) use output_finish::{
    FinishOverlay, FinishProtection, FinishedSamples, NonFiniteOutput, OutputFinish,
    OutputFinishSpec,
};
use output_parts::{
    scene_part_lights, BuildRevision, InheritedInputs, OutputInputs, OutputPart, OutputResume,
    OutputStart, OutputTextures, SharedMapBuilds,
};
pub(crate) use preview_budget::{
    gpu_working_set_is_limited, scale_with_mobile_export_tile, ExportTileShape,
};
pub use preview_budget::{
    preview_mask_layer_capacity, worker_graph_budget_bytes, MobilePreviewRole, PreviewResourceShape,
};
use program_compile::{compile_demands, ProgramDemand};
use raw_parts::{RawInputs, RawPart, RawPlan, RawResume};
pub(crate) use readback::NonFiniteReadback;
use readback::*;
pub(crate) use readback::{PendingSceneReadback, SceneRows, TileImage};
use resources::*;
use shader_manager::ShaderManager;
pub use unrendered::UnrenderedEffect;
use unrendered::{EffectResource, UnrenderedEffects};
pub use wait::GpuWait;
pub(crate) use wait::SLOW_GPU_WAIT;
use wait::{wait_for_submission, GpuWaitError};

#[cfg(test)]
mod layout_contract_tests;
#[cfg(test)]
mod tests;

mod effect_wgsl;
mod mask_params;
mod mixer_hue;
mod params;
mod remove_scene;
mod stage_params;
mod treatment;
use mask_params::*;
pub use params::*;
pub use remove_scene::*;
use stage_params::*;
use treatment::{treated_adjustments, treated_exposure};

const GPU_PARAMS_ABI_VERSION: u32 = 17;
const MASK_EFFECT_ID_SHIFT: u32 = 16;
/// The flag bits of an effect slot's `metadata[3]` that hold its light bake
/// channel plus one (`assign_scene_bake_lights`).
const MASK_SCENE_BAKE_LIGHT_BITS: u32 = 0xf;
pub(super) const FULL_IMAGE_MASK_ATLAS_EDGE: u32 = if cfg!(target_os = "android") {
    256
} else {
    512
};
const GPU_PARAMS_ABI_SIZE_BYTES: u32 = 1_120;
const CAMERA_UNIFORMS_SIZE_BYTES: u32 = 480;
const SCENE_TONE_UNIFORMS_SIZE_BYTES: u32 = 1_936;
const EFFECTS_UNIFORMS_SIZE_BYTES: u32 = 224;
const GPU_STAGE_UNIFORM_SIZE_BYTES: u32 =
    CAMERA_UNIFORMS_SIZE_BYTES + SCENE_TONE_UNIFORMS_SIZE_BYTES + EFFECTS_UNIFORMS_SIZE_BYTES;
const GPU_STAGE_UNIFORM_ALLOCATION_BYTES: u64 =
    512 + (SCENE_TONE_UNIFORMS_SIZE_BYTES as u64).next_multiple_of(256) + 256;
const MAX_RENDER_MASK_SLOTS: usize =
    MAX_LOCAL_MASKS * (MAX_EFFECT_COMPONENTS + 1) + MAX_EFFECT_COMPONENTS;
const MASK_DATA_SIZE_BYTES: u64 = (std::mem::size_of::<MaskData>() * MAX_RENDER_MASK_SLOTS) as u64;
const WORK_FORMAT_MARKER: &str = "rgba16float /* CALIBRAW_WORK_FORMAT */";
const WORKGROUP_EDGE: u32 = 8;
const TONE_STATS_SIZE_BYTES: u64 = 2 * std::mem::size_of::<[f32; 4]>() as u64;
/// Bins of the scene EV histogram (`ToneHistogram` in `tone_analysis.wgsl`).
const TONE_HISTOGRAM_BIN_COUNT: u32 = 256;
/// Android budget that previews are sized against, and the floor of the
/// Android admission cap (see `gpu_working_set_limit_bytes`).
const ANDROID_GPU_WORKING_SET_LIMIT_BYTES: u64 = 384 * 1024 * 1024;
/// Upper bound of the RAM-scaled Android admission cap.
#[cfg(target_os = "android")]
const ANDROID_GPU_WORKING_SET_CEILING_BYTES: u64 = 1_536 * 1024 * 1024;
/// Share of device RAM, as a divisor, of the Android working-set budget
/// previews and export tiles are sized against.
#[cfg(target_os = "android")]
const ANDROID_GPU_WORKING_SET_RAM_DIVISOR: u64 = 8;
/// Share of device RAM, as a divisor, GPU pipelines may reserve together on
/// Android (`gpu_admission_limit_bytes`): 3 GiB of a 12 GiB phone, 1 GiB of a
/// 4 GiB tablet.
#[cfg(target_os = "android")]
const ANDROID_GPU_ADMISSION_RAM_DIVISOR: u64 = 4;
/// Upper bound of the Android admission limit.
#[cfg(target_os = "android")]
const ANDROID_GPU_ADMISSION_CEILING_BYTES: u64 = 3 * 1024 * 1024 * 1024;

const COLOR_DENOISE_ENTRY_POINTS: [&str; 6] = [
    "color_denoise_scale_1",
    "color_denoise_scale_2",
    "color_denoise_scale_4",
    "color_denoise_scale_8",
    "color_denoise_scale_16",
    "color_denoise_scale_32",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProcessingQuality {
    Preview,
    #[default]
    High,
}

fn expected_pass_count(cfa_kind: CfaKind) -> usize {
    StageIndices::plan(cfa_kind).pass_count
}

#[derive(Clone, Copy, Debug)]
struct UploadedStageUniforms {
    camera: CameraUniforms,
    scene_tone: SceneToneUniforms,
    effects: EffectsUniforms,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct RemoveCompositeParams {
    origin: [u32; 2],
    extent: [u32; 2],
}

/// Specializations of `bayer_rcd_output`: demosaic mode (3) × sensor denoise
/// (2), then the same again reading the stored RCD reference, indexed by
/// [`demosaic_variant`]. `bayer_dual_prepare` has those of the reference
/// alone, at mode and denoise 0.
const DEMOSAIC_VARIANT_COUNT: usize = 2 * STORED_REFERENCE_VARIANTS;
/// The first variant that reads the stored RCD reference.
const STORED_REFERENCE_VARIANTS: usize = 6;

const fn demosaic_variant(mode: usize, denoise: bool, stored_reference: bool) -> usize {
    mode * 2 + denoise as usize + stored_reference as usize * STORED_REFERENCE_VARIANTS
}

fn demosaic_variant_for(camera: &CameraUniforms, stored_reference: bool) -> usize {
    let mode = if camera.demosaic_mode >= 1.5 {
        2
    } else {
        usize::from(camera.demosaic_mode >= 0.5)
    };
    demosaic_variant(mode, camera.noise_options[0] > 0.0, stored_reference)
}

// Templates share both compiled programs and deferred programs. Keep the explicit
// layouts so reusing a template never compiles an inactive effect just to get its layout.
struct ComputeProgram {
    device: wgpu::Device,
    shader: Arc<LazyShaderModule>,
    layouts: [wgpu::BindGroupLayout; 3],
    entry: String,
    /// How the program's dispatches are measured and cut (`work`).
    work: PassWork,
    cache: Option<Arc<PersistentGpuPipelineCache>>,
    compiled: OnceLock<wgpu::ComputePipeline>,
    demosaic_variants: [OnceLock<wgpu::ComputePipeline>; DEMOSAIC_VARIANT_COUNT - 1],
    /// The program per effect set, for a program that dispatches effects
    /// (`effect_programs`); `compiled` holds every effect.
    effects: Option<EffectPrograms>,
}

impl ComputeProgram {
    fn get_bind_group_layout(&self, index: u32) -> wgpu::BindGroupLayout {
        self.layouts[index as usize].clone()
    }

    fn get(&self) -> &wgpu::ComputePipeline {
        self.compiled.get_or_init(|| self.compile(0))
    }

    /// Whether the program has the variants of [`demosaic_variant`]; every
    /// other one is its variant 0.
    fn has_demosaic_variants(&self) -> bool {
        matches!(
            self.entry.as_str(),
            "bayer_rcd_output" | "bayer_dual_prepare"
        )
    }

    fn demosaic_variant(&self, variant: usize) -> &wgpu::ComputePipeline {
        if variant == 0 || !self.has_demosaic_variants() {
            return self.get();
        }
        self.demosaic_variants[variant - 1].get_or_init(|| self.compile(variant))
    }

    /// The override constants of `variant` (pass4.wgsl).
    fn variant_constants(&self, variant: usize) -> Vec<(&'static str, f64)> {
        let mut constants = Vec::new();
        if self.has_demosaic_variants() {
            let stored = variant >= STORED_REFERENCE_VARIANTS;
            constants.push(("RCD_STORED_REFERENCE", f64::from(u8::from(stored))));
        }
        if self.entry == "bayer_rcd_output" {
            let variant = variant % STORED_REFERENCE_VARIANTS;
            constants.push(("BAYER_DEMOSAIC_MODE", (variant / 2) as f64));
            constants.push(("BAYER_SENSOR_DENOISE", (variant % 2) as f64));
        }
        constants
    }

    /// Compiles the program's `variant`.
    fn compile(&self, variant: usize) -> wgpu::ComputePipeline {
        let started = std::time::Instant::now();
        let constants = self.variant_constants(variant);
        let layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(&self.entry),
                bind_group_layouts: &self.layouts.each_ref().map(Some),
                immediate_size: 0,
            });
        let pipeline = compile_compute_pipeline(
            &self.device,
            &wgpu::ComputePipelineDescriptor {
                label: Some(&self.entry),
                layout: Some(&layout),
                module: self.shader.get(),
                entry_point: Some(&self.entry),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &constants,
                    ..Default::default()
                },
                cache: self.cache.as_ref().map(|cache| cache.raw()),
            },
        );
        if let Some(cache) = &self.cache {
            cache.note_compiled();
        }
        log::debug!(
            "GPU program {} {constants:?} compiled in {:.3}s",
            self.entry,
            started.elapsed().as_secs_f64()
        );
        pipeline
    }
}

struct Pass {
    pipeline: Arc<ComputeProgram>,
    bindings: PassBindings,
    workgroups: [u32; 3],
}

/// Where a pass takes its group-0 bind group from.
enum PassBindings {
    Fixed(wgpu::BindGroup),
    /// Bound to effect inputs that may be allocated later (`effect_inputs`).
    Inputs(InputBoundPass),
}

impl From<wgpu::BindGroup> for PassBindings {
    fn from(bind_group: wgpu::BindGroup) -> Self {
        Self::Fixed(bind_group)
    }
}

impl From<InputBoundPass> for PassBindings {
    fn from(pass: InputBoundPass) -> Self {
        Self::Inputs(pass)
    }
}

/// Pixels past a tile's core that adding it to a [`FullImageMap`] reads: a box
/// of the haze grid ([`HAZE_BOX_SUPPORT`]) or the contours' Sobel, a pixel
/// apart at the reference scale (`contour_radius` in common.wgsl). The scene
/// bake's working image and the tone histogram read the core alone.
const FULL_IMAGE_MAP_REACH: u32 = if HAZE_BOX_SUPPORT > MAX_RESOLUTION_SCALE {
    HAZE_BOX_SUPPORT
} else {
    MAX_RESOLUTION_SCALE
};

/// Per-pass backward sampling radii of the Bayer RCD chain
/// (`pass1.wgsl`..`pass4.wgsl`) and sensor luminance denoise (`noise.wgsl`,
/// `noise_ca_finish.wgsl`), verified against the shaders by `layout_contract_tests`.
pub(super) const RCD_DIRECTIONAL_REACH: u32 = 4; // pass1.wgsl: `raw_cfa_at` at ±4
pub(super) const RCD_GREEN_FROM_DIRECTIONAL_REACH: u32 = 2; // pass2.wgsl: `tex1_read` at ±2
pub(super) const RCD_CHROMA_FROM_GREEN_REACH: u32 = 2; // pass3.wgsl: `tex2_read` at ±2
pub(super) const RCD_REFERENCE_FROM_CHROMA_REACH: u32 = 3; // pass4.wgsl: `tex3_read` at ±3
pub(super) const RCD_OUTPUT_GUARD_REACH: u32 = 1; // pass4.wgsl: false-colour cross ±1
pub(super) const RCD_OUTPUT_FREQ_CHROMA_REACH: u32 = 6; // pass4.wgsl: `frequency_chroma_at` ±6
pub(super) const SENSOR_DENOISE_REACH_FAST: u32 = 1; // noise.wgsl: scale 0 (radius 1)
pub(super) const SENSOR_DENOISE_REACH_BALANCED: u32 = 2; // noise.wgsl: scale 1 (radius 2 + knight ±2,±1)
pub(super) const SENSOR_DENOISE_REACH_HIGH: u32 = 16; // noise.wgsl: scale 4 (radius 16)

fn denoise_quality_from_uniform(value: f32) -> DenoiseQuality {
    if value < 0.5 {
        DenoiseQuality::Fast
    } else if value < 1.5 {
        DenoiseQuality::Balanced
    } else {
        DenoiseQuality::High
    }
}

/// Parameters for a single compute dispatch through [`RawGpuPipeline::dispatch_pass`].
struct DispatchCall<'a> {
    label: &'a str,
    pipeline: &'a wgpu::ComputePipeline,
    bind_group: &'a wgpu::BindGroup,
    workgroups: [u32; 3],
    work: PassWork,
    variant: u64,
    region: Option<DispatchRect>,
}

/// What the scene tone passes and the tone guide they read cover; `None` for
/// the whole image.
#[derive(Clone, Copy, Debug, Default)]
struct SceneAdjustmentBounds {
    guide: Option<DispatchRect>,
    prepare: Option<DispatchRect>,
    tone: Option<DispatchRect>,
    /// Each noise reduction level of masks, whose result the later ones and
    /// the scene preparation read around the pixels they cover.
    mask_denoise: [Option<DispatchRect>; MASK_DENOISE_LEVELS],
}

/// What the passes up to the creative pass's input cover; `None` for the whole
/// image.
#[derive(Clone, Copy, Debug, Default)]
struct CreativeInputBounds {
    scene: SceneAdjustmentBounds,
    blur: Option<DispatchRect>,
}

/// How far around the pixels an export tile returns the parts from the
/// creative input on read the images left before them, in pixels; `u32::MAX`
/// for the whole tile.
#[derive(Clone, Copy, Debug)]
pub(super) struct CreativeInputReads {
    pub(super) image: u32,
    pub(super) scene: u32,
}

#[derive(Clone, Copy, Debug)]
struct ExportOutputBounds {
    /// Where the creative pass reads the scene bake's lights.
    lights: LightRead,
    view: DispatchRect,
    creative: DispatchRect,
    input: CreativeInputBounds,
}

#[derive(Clone, Copy, Debug, Default)]
struct RawGpuPipelineConfig {
    mask_atlas_edge_override: Option<u32>,
    mask_layer_capacity_override: Option<usize>,
    profile_capacity_bytes: u64,
    short_renders: bool,
}

/// Room for the tables of a camera profile previewed on a graph built for
/// another ([`PipelineOptions::profile_preview`]). The preview budget
/// already reserves it for every preview graph (`preview_budget`); common
/// DCPs need a few hundred kilobytes.
pub const PREVIEWED_PROFILE_BYTES: u64 = 4 * 1024 * 1024;

/// How to build a [`RawGpuPipeline`].
#[derive(Clone, Copy)]
pub struct PipelineOptions<'a> {
    pub quality: ProcessingQuality,
    /// A fixed mask atlas edge (exports and crops). Without one, interactive
    /// previews size the atlas from the image and reserve every mask layer.
    pub mask_atlas_edge: Option<u32>,
    /// A fixed number of mask layers for an interactive preview that sizes
    /// its atlas from the image. A graph with more masks than this must be
    /// rebuilt; see [`RawGpuPipeline::mask_layer_capacity`].
    pub mask_layers: Option<usize>,
    /// Compiled programs to reuse; they must match the CFA layout and quality.
    pub programs: Option<&'a RawGpuProgramTemplate>,
    /// The persistent cache programs compile with when no `programs` are
    /// reused, whose cache is used instead.
    pub pipeline_cache: Option<&'a Arc<PersistentGpuPipelineCache>>,
    /// Reserve [`PREVIEWED_PROFILE_BYTES`] for the tables of other camera
    /// profiles, so parameters with another profile of the same photo
    /// ([`GpuParams::new_with_profile_color`]) render without a rebuild.
    pub profile_preview: bool,
    /// Every render of the pipeline is short on any GPU (the reduced drag
    /// preview, the navigation proxy). A paced one then does not wait after each band of a pass
    /// whose bands a driver limits, only for each tenth of a second of work:
    /// the waits would take longer than the render.
    pub short_renders: bool,
}

impl<'a> PipelineOptions<'a> {
    pub const fn new(quality: ProcessingQuality) -> Self {
        Self {
            quality,
            mask_atlas_edge: None,
            mask_layers: None,
            programs: None,
            pipeline_cache: None,
            profile_preview: false,
            short_renders: false,
        }
    }

    #[must_use]
    pub const fn mask_atlas_edge(mut self, edge: u32) -> Self {
        self.mask_atlas_edge = Some(edge);
        self
    }

    #[must_use]
    pub const fn mask_layers(mut self, layers: usize) -> Self {
        self.mask_layers = Some(layers);
        self
    }

    #[must_use]
    pub const fn programs(mut self, template: &'a RawGpuProgramTemplate) -> Self {
        self.programs = Some(template);
        self
    }

    #[must_use]
    pub const fn pipeline_cache(mut self, cache: &'a Arc<PersistentGpuPipelineCache>) -> Self {
        self.pipeline_cache = Some(cache);
        self
    }

    #[must_use]
    pub const fn profile_preview(mut self, enabled: bool) -> Self {
        self.profile_preview = enabled;
        self
    }

    #[must_use]
    pub const fn short_renders(mut self) -> Self {
        self.short_renders = true;
        self
    }
}

impl StageIndices {
    /// The noise reduction levels of masks that `params` runs in `tier`.
    fn mask_denoise_passes(&self, params: &GpuParams, tier: RenderTier) -> Range<usize> {
        let start = self.mask_denoise_start_index
            + match tier {
                RenderTier::Final => 0,
                RenderTier::Draft => MASK_DENOISE_LEVELS,
            };
        start..start + params.mask_denoise_levels()
    }

    /// The output stage up to the scene effects: the noise reduction of masks,
    /// scene preparation and tone into the second work texture, then only the
    /// passes `params` give work to. The mask tone pass moves the image to the
    /// first work texture and the scene effects pass, which reads it there, back
    /// to the second. Surface then measures the first and moves the image from
    /// the second to it. A pass left out would have copied its input unchanged,
    /// so the image is the same wherever it ends. Returns whether that is the
    /// second work texture.
    fn visit_scene_adjustments(&self, params: &GpuParams, mut visit: impl FnMut(usize)) -> bool {
        self.mask_denoise_passes(params, params.render_tier())
            .for_each(&mut visit);
        visit(self.adjustment_prepare_pass_index);
        visit(self.adjustment_tone_pass_index);
        if !params.needs_intermediate_adjustment_passes() {
            return true;
        }
        let scene_effects = params.needs_scene_effects_pass();
        if scene_effects || params.needs_local_tone_pass() {
            // Without mask tone it copies, which the scene effects pass needs:
            // it and the detail pyramid read the first work texture.
            visit(self.adjustment_local_tone_pass_index);
            if !scene_effects {
                return false;
            }
            if let Some(levels) = params.detail_pyramid_levels() {
                let start = self.detail_pyramid_start_index;
                for index in start..start + levels {
                    visit(index);
                }
            }
            visit(self.adjustment_effects_pass_index);
        }
        let Some(surface_levels) = params.surface_levels() else {
            return true;
        };
        let start = self.surface_start_index;
        (start..start + surface_levels).for_each(&mut visit);
        visit(start + DETAIL_PYRAMID_LEVELS);
        false
    }

    /// The passes whose programs a graph leaves out until an edit asks for
    /// them, and that `params` runs: chromatic aberration and colour denoise
    /// (where the scene has `colour`, as `encode_raw_stage` runs them), capture
    /// sharpening, the scene adjustments and the maps of the whole image. The
    /// effects have their own check
    /// ([`RawGpuProgramTemplate::effect_programs_ready`]), and the demosaic
    /// has variants ([`RawGpuProgramTemplate::pending_edit_programs`]).
    fn visit_optional_passes(
        &self,
        params: &GpuParams,
        colour: bool,
        mut visit: impl FnMut(usize),
    ) {
        if colour && params.needs_chromatic_aberration_passes() {
            visit(self.chromatic_aberration_prepare_pass_index);
            visit(self.chromatic_aberration_fringe_pass_index);
        }
        if colour && params.camera.chroma_denoise > 1e-6 {
            // As `encode_color_denoise` chooses them. Fast ends with the last
            // scale's pass, which copies.
            let start = self.color_denoise_start_index;
            let quality = denoise_quality_from_uniform(params.camera.noise_options[2]);
            (start..start + color_denoise_active_scales(quality)).for_each(&mut visit);
            if quality == DenoiseQuality::Fast {
                visit(start + COLOR_DENOISE_SCALE_REACH.len() - 1);
            }
        }
        if params.capture_iterations() > 0 {
            let start = self.capture_deconvolution_start_index;
            (start..start + CAPTURE_DECONVOLUTION_ENTRIES.len()).for_each(&mut visit);
        }
        self.visit_scene_adjustments(params, &mut visit);
        // A drag starts or ends in the other tier, which should not wait then.
        let other_tier = match params.render_tier() {
            RenderTier::Final => RenderTier::Draft,
            RenderTier::Draft => RenderTier::Final,
        };
        self.mask_denoise_passes(params, other_tier)
            .for_each(&mut visit);
        for map in FullImageMap::ALL {
            if params.needs_full_image_map(map) {
                let passes = self.full_image_map_passes(map);
                visit(passes.accumulate);
                passes.resolve.for_each(&mut visit);
            }
        }
    }
}

#[derive(Clone)]
pub struct RawGpuProgramTemplate {
    cfa_kind: CfaKind,
    processing_quality: ProcessingQuality,
    pipelines: Vec<Arc<ComputeProgram>>,
    pipeline_cache: Option<Arc<PersistentGpuPipelineCache>>,
}

/// Templates share compiled and deferred programs. Construction warms the
/// active passes; optional effects compile only when dispatched. Preparing a
/// selected demosaic variant can take seconds, so call [`Self::compile_for_params`]
/// off the UI thread.
impl RawGpuProgramTemplate {
    /// Whether a pipeline of `quality` for `raw` can be built from these
    /// programs ([`PipelineOptions::programs`]).
    pub fn fits(&self, raw: &LoadedRaw, quality: ProcessingQuality) -> bool {
        self.cfa_kind == raw.cfa_kind
            && self.processing_quality == quality
            && self.pipelines.len() == expected_pass_count(raw.cfa_kind)
    }

    /// Compiles the demosaic variant that rendering `params` selects in a
    /// preview a photo opens with, which stores its RCD reference
    /// (`stores_rcd_reference`).
    pub fn compile_for_params(&self, params: &GpuParams) {
        let variant = demosaic_variant_for(&params.camera, true);
        for program in &self.pipelines {
            if program.entry == "bayer_rcd_output" {
                program.demosaic_variant(variant);
            }
        }
    }

    /// Work for a preview worker when an edit first needs programs the graphs
    /// left out until then: optional passes
    /// (`StageIndices::visit_optional_passes`) and the demosaic variant, which
    /// Luminance denoise changes when it leaves or reaches zero. `raw` is the
    /// photo of the graph that will render `params`.
    /// Checking a shared program never waits, even while another graph compiles
    /// it. The job owns only the missing programs, never the graph or the edit.
    pub fn pending_edit_programs(
        &self,
        params: &GpuParams,
        raw: &LoadedRaw,
    ) -> Option<impl FnOnce() + Send + 'static> {
        let indices = StageIndices::plan(self.cfa_kind);
        let layout = raw.pixel_layout();
        let monochrome = self.cfa_kind == CfaKind::Monochrome;
        let mut missing = Vec::new();
        let mut demand = |demand: ProgramDemand| {
            if !demand.is_compiled() {
                missing.push(demand);
            }
        };
        if layout == PixelLayout::Mosaic && !monochrome {
            // As `encode_demosaic` chooses them.
            let stored = stores_rcd_reference(
                processing_work_format(self.processing_quality),
                [raw.width, raw.height],
            );
            if params.needs_dual_demosaic_passes() {
                let prepare = indices.demosaic_dual_start_index;
                let variant = demosaic_variant(0, false, stored);
                demand(ProgramDemand::demosaic(&self.pipelines[prepare], variant));
                for program in &self.pipelines[prepare + 1..indices.demosaic_dual_end_index] {
                    demand(ProgramDemand::base(program));
                }
            }
            demand(ProgramDemand::demosaic(
                &self.pipelines[indices.demosaic_finish_index],
                demosaic_variant_for(&params.camera, stored),
            ));
        }
        let colour = !monochrome || layout == PixelLayout::Raster;
        indices.visit_optional_passes(params, colour, |index| {
            demand(ProgramDemand::base(&self.pipelines[index]));
        });
        (!missing.is_empty()).then_some(move || {
            for demand in missing {
                demand.compile();
            }
        })
    }

    /// Whether the effect programs that rendering `params` encodes are ready,
    /// so a render of a new effect set compiles none of them on the thread that
    /// encodes: the creative pass and the first Blur stage have a program per
    /// effect set (`effect_programs`), compiled or, in a preview, covered by
    /// the program with every effect while a worker compiles the set's.
    ///
    /// Programs the edit does not render are not asked for. Nothing compiles
    /// them ahead: an optional effect's compile has crashed native drivers.
    pub fn effect_programs_ready(&self, params: &GpuParams) -> bool {
        let set = EffectSet::of_slots(params.mask_slots());
        let quality_readiness = Readiness::of_quality(self.processing_quality);
        self.pipelines.iter().all(|program| {
            // As `encode_creative_part` and `encode_creative_input` choose them.
            let encoded = params.needs_intermediate_adjustment_passes()
                && match program.entry.as_str() {
                    "apply_creative_effects" => params.needs_creative_pass(),
                    "diffuse_mask_blur_0" => params.needs_blur_passes(),
                    _ => false,
                };
            if !encoded {
                return true;
            }
            let readiness = if program.compiled.get().is_some() {
                quality_readiness
            } else {
                Readiness::Wait
            };
            ProgramDemand::effects(program, set, readiness)
                .is_none_or(|demand| demand.is_compiled())
        })
    }

    /// Saves the programs compiled so far to the persistent pipeline cache the
    /// template compiles with, if it has one and a program compiled since its
    /// last save, so the next launch loads them.
    pub fn persist_pipeline_cache(&self) -> Result<()> {
        if let Some(cache) = &self.pipeline_cache {
            cache.persist_if_changed()?;
        }
        Ok(())
    }
}

/// Programs shared by photo workers, keyed by sensor layout and render
/// quality and kept from the first pipeline built for each combination
/// ([`RawGpuPipeline::new_reusing`]).
#[derive(Default)]
pub struct GpuProgramPrewarm {
    pipeline_cache: Option<Arc<PersistentGpuPipelineCache>>,
    /// The UI opens the disk cache on the first photo worker.
    cache_directory: Option<std::path::PathBuf>,
    disk_cache: OnceLock<Option<Arc<PersistentGpuPipelineCache>>>,
    kept: Mutex<Vec<Arc<RawGpuProgramTemplate>>>,
    /// Held while a pipeline is built without a template, so two jobs that
    /// start together compile its programs once.
    building: Mutex<()>,
}

impl GpuProgramPrewarm {
    /// Shares programs that compile with `cache`.
    pub fn with_cache(cache: Option<Arc<PersistentGpuPipelineCache>>) -> Self {
        Self {
            pipeline_cache: cache,
            ..Self::default()
        }
    }

    /// Share programs compiled for actual photos. Opening the library alone
    /// performs no driver compilation or disk-cache initialization.
    pub fn on_demand(cache_directory: Option<std::path::PathBuf>) -> Self {
        Self {
            cache_directory,
            ..Self::default()
        }
    }

    pub(crate) fn load_pipeline_cache(
        &self,
        device: &wgpu::Device,
    ) -> Option<Arc<PersistentGpuPipelineCache>> {
        if let Some(root) = &self.cache_directory {
            return self
                .disk_cache
                .get_or_init(|| {
                    match PersistentGpuPipelineCache::load_or_create(
                        device,
                        &device.adapter_info(),
                        root,
                    ) {
                        Ok(cache) => cache.map(|(cache, _)| cache),
                        Err(error) => {
                            log::warn!("could not load GPU pipeline cache: {error:#}");
                            None
                        }
                    }
                })
                .clone();
        }
        self.pipeline_cache.clone()
    }

    /// The programs a pipeline of `quality` for `raw` can be built from.
    fn template_for(
        &self,
        raw: &LoadedRaw,
        quality: ProcessingQuality,
    ) -> Option<Arc<RawGpuProgramTemplate>> {
        self.kept
            .lock()
            .ok()?
            .iter()
            .find(|template| template.fits(raw, quality))
            .cloned()
    }

    /// Saves the programs compiled so far to the persistent pipeline cache, if
    /// one compiled since its last save.
    pub fn persist_pipeline_cache(&self) -> Result<()> {
        if let Some(cache) = self
            .disk_cache
            .get()
            .and_then(Option::as_ref)
            .or(self.pipeline_cache.as_ref())
        {
            cache.persist_if_changed()?;
        }
        Ok(())
    }
}

pub struct RawGpuPipeline {
    output_revision: std::sync::atomic::AtomicU64,
    pub width: u32,
    pub height: u32,
    tone_guide_extent: [u32; 2],
    cfa_kind: CfaKind,
    processing_quality: ProcessingQuality,
    camera_uniforms_buffer: wgpu::Buffer,
    scene_tone_uniforms_buffer: wgpu::Buffer,
    effects_uniforms_buffer: wgpu::Buffer,
    scene_tone_bind_group: wgpu::BindGroup,
    /// The band origins bound with the scene-tone uniforms (`work`).
    dispatch_bands: DispatchBands,
    /// Whether this pipeline's stages wait for the GPU between chunks
    /// ([`Self::pace_submissions`]).
    paced_submissions: AtomicBool,
    /// [`PipelineOptions::short_renders`].
    short_renders: bool,
    /// Fences for this graph's submitted processing chunks, oldest first.
    pending_submissions: Mutex<VecDeque<wgpu::SubmissionIndex>>,
    effects_bind_group: wgpu::BindGroup,
    remove_composite_pipeline: wgpu::ComputePipeline,
    remove_composite_bind_group: wgpu::BindGroup,
    remove_composite_params_buffer: wgpu::Buffer,
    uploaded_stage_uniforms: Mutex<UploadedStageUniforms>,
    /// The effects of the active slots of the parameters last uploaded
    /// ([`EffectSet::bits`]), which choose the programs of the passes that
    /// dispatch effects (`effect_programs`).
    uploaded_effects: std::sync::atomic::AtomicU32,
    /// Whether a render waits for the program of its effect set. A preview
    /// takes it once a worker has compiled it, so no edit stalls on a
    /// compile. A full-quality graph, which an export renders every tile
    /// with, compiles it while it is built.
    effect_readiness: Readiness,
    mask_data_buffer: wgpu::Buffer,
    /// The slots at the start of `mask_data_buffer`, as last uploaded.
    uploaded_mask_slots: Mutex<Vec<MaskData>>,
    tone_histogram_buffer: wgpu::Buffer,
    tone_stats_buffer: wgpu::Buffer,
    /// The camera profile's tables (`ProfileGpuData`), and room for more, with
    /// the local white-balance grid at its tail.
    profile_buffer: wgpu::Buffer,
    /// Words of `profile_buffer` reserved for camera profile tables.
    profile_table_capacity_words: usize,
    /// Word offset into `profile_buffer` where the local white-balance grid begins.
    local_wb_offset_words: usize,
    /// Words reserved at `local_wb_offset_words` for the local white-balance grid.
    local_wb_capacity_words: usize,
    /// The camera profile whose tables `profile_buffer` holds.
    uploaded_profile: Mutex<Arc<ProfileColor>>,
    /// The local white-balance grid `profile_buffer` currently holds.
    uploaded_local_wb: Mutex<Option<Arc<calibraw_core::pipeline::LocalWhiteBalanceMap>>>,
    /// Relight's surface, the scene shadow map and the full-image maps, allocated
    /// when an effect first reads them. Cropped and zoomed views copy the
    /// full-image maps from the full frame like the tone statistics.
    effect_inputs: EffectInputs,
    /// Whether each full-image map matches the current tone result, indexed
    /// by `FullImageMap`. The tone stage builds a map only when an effect
    /// reads it; otherwise the output stage builds it once one does
    /// (`ensure_full_image_map`).
    full_image_maps_current: [AtomicBool; FullImageMap::ALL.len()],
    /// Where each processing stage starts and ends in `passes`.
    indices: StageIndices,
    color_denoise_scale_8_to_scene_pass: Pass,
    post_blur_glow_passes: Vec<Pass>,
    post_blur_pixelate_blocks_pass: Pass,
    post_blur_render_pass: Pass,
    /// Whether the last output stage left the image in the second work
    /// texture, which the render pass then read; otherwise it read the first
    /// (`post_blur_render_pass`). Point colour samples render from the same one.
    output_image_in_tex2: AtomicBool,
    /// The last preview render of the output stage, which the next starts
    /// after the parts it shares with (`output_parts`). Every method that
    /// writes the work textures outside the output stage, or changes what it
    /// reads other than through its parameters, forgets it.
    output_resume: Mutex<OutputResume>,
    /// The last RAW render, which the next starts from after the parts it
    /// shares with (`raw_parts`). Every method that writes the scene outside
    /// `dispatch_stage`, or changes the source, forgets it.
    raw_resume: Mutex<RawResume>,
    /// Effects whose resources could not be allocated (`unrendered`).
    unrendered: Mutex<UnrenderedEffects>,
    /// This pipeline's tone statistics and full-image maps, built again by
    /// each tone stage; crops that inherit them compare it.
    tone_build: BuildRevision,
    /// The full frame's `tone_build` this pipeline last inherited; 0 before
    /// any.
    inherited_tone: std::sync::atomic::AtomicU64,
    /// What this pipeline last inherited of what the full frame builds in its
    /// output stage.
    inherited_inputs: Mutex<InheritedInputs>,
    /// The raster finish program reading camera RGB from highlight work A: a
    /// binned source's or camera-linear raster's reconstruction, or an X-Trans
    /// photo's AI-denoised scene.
    highlight_finish_pass: Pass,
    passes: Vec<Pass>,
    raw_texture: wgpu::Texture,
    color_texture: wgpu::Texture,
    black_texture: wgpu::Texture,
    lens_shading_texture: wgpu::Texture,
    highlight_model_texture: wgpu::Texture,
    /// The highlight model `highlight_model_texture` holds.
    uploaded_highlight_model: Mutex<Option<Arc<HighlightModel>>>,
    _reconstructed_raw_texture: wgpu::Texture,
    /// Highlight reconstruction scratch. Pipelines with an AI-denoised scene
    /// (X-Trans), which skips reconstruction and demosaicing, keep that scene
    /// here for every RAW stage to start from.
    highlight_work_a: wgpu::Texture,
    /// Whether `highlight_work_a` still holds the AI-denoised scene: a RAW
    /// stage that demosaics, with AI denoise off, overwrites it.
    ai_scene_intact: AtomicBool,
    _highlight_work_b: wgpu::Texture,
    _tex1: wgpu::Texture,
    _tex2: wgpu::Texture,
    _xtrans_homogeneity: Option<wgpu::Texture>,
    _xtrans_complete: Option<wgpu::Texture>,
    /// Whether demosaicing stores the RCD reference for its last passes
    /// ([`stores_rcd_reference`]).
    stores_rcd_reference: bool,
    /// A 16-bit graph's stored RCD reference.
    _rcd_reference: Option<wgpu::Texture>,
    rgb_source_texture: wgpu::Texture,
    binned_ai_texture: wgpu::Texture,
    binned_clipping_texture: wgpu::Texture,
    scene_texture: wgpu::Texture,
    scene_format: wgpu::TextureFormat,
    has_ai_scene: bool,
    /// The layout of the source the graph was built for; uploaded tiles must
    /// share it.
    layout: PixelLayout,
    /// Whether that source is a camera-linear raster (a LinearRaw DNG), whose
    /// RGB the RAW stage treats as sensor RGB, as a binned view's: clipped
    /// channels are rebuilt and the lens shading gains applied. Uploaded tiles
    /// must share it.
    camera_linear_raster: bool,
    /// Whether the RAW stage blends in AI-denoised sensor samples: a Bayer
    /// mosaic's in the raw texture, or a binned view's in its own texture.
    has_ai_cfa: bool,
    display_linear_texture: wgpu::Texture,
    _tone_guide_a: wgpu::Texture,
    _tone_guide_b: wgpu::Texture,
    mask_texture: wgpu::Texture,
    full_image_mask_texture: wgpu::Texture,
    mask_layer_capacity: usize,
    mask_atlas_edge: u32,
    out_texture: wgpu::Texture,
    out_view: wgpu::TextureView,
    pipeline_cache: Option<Arc<PersistentGpuPipelineCache>>,
    setup_times: PipelineSetupTimes,
    _gpu_budget_reservation: GpuBudgetReservation,
}

/// Where [`RawGpuPipeline::new`] spent its time, on the CPU.
#[derive(Clone, Copy, Debug, Default)]
pub struct PipelineSetupTimes {
    /// Textures, buffers, bind group layouts and bind groups.
    pub resources: Duration,
    /// Composing the WGSL and creating the shader modules; none when the
    /// programs come from a template.
    pub shader_modules: Duration,
    /// Compiling the programs these edits use, and the Remove composite.
    /// Programs a template already compiled cost nothing here.
    pub programs: Duration,
}

#[derive(Clone)]
pub struct GpuOutputSnapshot {
    texture: wgpu::Texture,
    width: u32,
    height: u32,
}

impl GpuOutputSnapshot {
    pub fn read_thumbnail_blocking(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        maximum_edge: u32,
    ) -> Result<RawThumbnail> {
        if maximum_edge == 0 {
            return Err(anyhow!("thumbnail edge must be non-zero"));
        }
        let rgba = read_rgba8_texture_region_blocking(
            device,
            queue,
            &self.texture,
            TextureReadbackRegion::full(
                self.width,
                self.height,
                "calibraw developed thumbnail readback",
            ),
        )?;
        let image = image::RgbaImage::from_raw(self.width, self.height, rgba)
            .ok_or_else(|| anyhow!("developed thumbnail readback has an invalid byte count"))?;
        let image = calibraw_core::thumbnail_cache::downscale_to_fit(
            image::DynamicImage::ImageRgba8(image),
            maximum_edge,
        )
        .to_rgba8();
        let (width, height) = image.dimensions();
        Ok(RawThumbnail {
            width,
            height,
            rgba: image.into_raw(),
        })
    }
}

struct RawGpuPipelineBuild<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    program_template: Option<&'a RawGpuProgramTemplate>,
    pipeline_cache: Option<Arc<PersistentGpuPipelineCache>>,
    raw: &'a LoadedRaw,
    params: &'a GpuParams,
    quality: ProcessingQuality,
    config: RawGpuPipelineConfig,
}

impl RawGpuPipeline {
    /// Prepares what the render tier sizes, for a render of `params` from
    /// `start`: Lens Blur's textures and map when it runs the Scene part,
    /// the scene lights when it runs a part that may read them (the Scene or
    /// the Creative part). A part a render leaves as it is keeps what it was
    /// rendered from, in its own tier (`output_parts`). Call after
    /// `upload_params`.
    fn prepare_tiered_effects(&self, queue: &wgpu::Queue, params: &GpuParams, start: OutputPart) {
        self.prepare_tiered_effects_reading(queue, params, start, DefocusRead::Image);
    }

    /// [`Self::prepare_tiered_effects`] for a render that reads `defocus` of
    /// Lens Blur's result.
    fn prepare_tiered_effects_reading(
        &self,
        queue: &wgpu::Queue,
        params: &GpuParams,
        start: OutputPart,
        defocus: DefocusRead,
    ) {
        if start == OutputPart::Scene {
            self.prepare_defocus(queue, params, defocus);
        }
        if start <= OutputPart::Creative {
            self.prepare_scene_lights(queue, params);
        }
    }

    /// Uploads `params` and returns the uniforms as uploaded, which the
    /// pipeline adjusts to what it holds (`effects_for_upload`,
    /// `scene_tone_for_upload`, `without_highlight_model`). What the render
    /// tier sizes is prepared by `prepare_tiered_effects`.
    fn upload_params(&self, queue: &wgpu::Queue, params: &GpuParams) -> UploadedStageUniforms {
        self.upload_profile_tables(queue, &params.profile_color);
        self.prepare_effect_inputs(params);
        let (styled_glow_near, styled_glow_map) = self.prepare_styled_glow(params);
        let effects = params.effects_for_upload(styled_glow_near, styled_glow_map);
        let look_lut_uploaded = match self.prepare_look_lut(queue, params.look_lut()) {
            Ok(()) => true,
            Err(error) => {
                // Callers that must not render without the LUT report this
                // through `prepare_look_lut` before dispatching.
                log::error!("rendering without the LUT: {error:#}");
                false
            }
        };
        let mut camera = params.camera_for_raw_texture(self.has_ai_cfa);
        if !self.upload_highlight_model(queue, params.highlight_model.as_ref()) {
            camera = GpuParams::without_highlight_model(camera);
        }
        camera.local_wb_map =
            self.upload_local_white_balance(queue, params.local_white_balance.as_ref());
        let scene_tone = params.scene_tone_for_upload(look_lut_uploaded);
        match self.uploaded_stage_uniforms.lock() {
            Ok(mut uploaded) => {
                if bytemuck::bytes_of(&uploaded.camera) != bytemuck::bytes_of(&camera) {
                    queue.write_buffer(
                        &self.camera_uniforms_buffer,
                        0,
                        bytemuck::bytes_of(&camera),
                    );
                    uploaded.camera = camera;
                }
                if bytemuck::bytes_of(&uploaded.scene_tone) != bytemuck::bytes_of(&scene_tone) {
                    queue.write_buffer(
                        &self.scene_tone_uniforms_buffer,
                        0,
                        bytemuck::bytes_of(&scene_tone),
                    );
                    uploaded.scene_tone = scene_tone;
                }
                if bytemuck::bytes_of(&uploaded.effects) != bytemuck::bytes_of(&effects) {
                    queue.write_buffer(
                        &self.effects_uniforms_buffer,
                        0,
                        bytemuck::bytes_of(&effects),
                    );
                    uploaded.effects = effects;
                }
            }
            Err(_) => {
                queue.write_buffer(&self.camera_uniforms_buffer, 0, bytemuck::bytes_of(&camera));
                queue.write_buffer(
                    &self.scene_tone_uniforms_buffer,
                    0,
                    bytemuck::bytes_of(&scene_tone),
                );
                queue.write_buffer(
                    &self.effects_uniforms_buffer,
                    0,
                    bytemuck::bytes_of(&effects),
                );
            }
        }
        let slots = self.slots_with_graphics(queue, params);
        self.upload_mask_slots(queue, &slots);
        self.uploaded_effects.store(
            EffectSet::of_slots(params.mask_slots()).bits(),
            Ordering::Release,
        );
        // After the camera uniforms, which tell whether this pipeline renders
        // the whole image.
        self.upload_scene_bake_depth(queue, params);
        UploadedStageUniforms {
            camera,
            scene_tone,
            effects,
        }
    }

    /// `params`' mask slots with the places of their text and images in the
    /// graphics atlas, which is uploaded first. Slots that draw neither are
    /// returned as they are.
    fn slots_with_graphics<'a>(
        &self,
        queue: &wgpu::Queue,
        params: &'a GpuParams,
    ) -> std::borrow::Cow<'a, [MaskData]> {
        match self.prepare_graphic_slots(queue, params) {
            Ok(slots) => slots,
            Err(error) => {
                log::error!("rendering without text and images: {error:#}");
                calibraw_core::diagnostics::record(format!("Graphics atlas failed: {error:#}"));
                std::borrow::Cow::Borrowed(params.mask_slots())
            }
        }
    }

    fn prepare_graphic_slots<'a>(
        &self,
        queue: &wgpu::Queue,
        params: &'a GpuParams,
    ) -> Result<std::borrow::Cow<'a, [MaskData]>> {
        let slots = params.mask_slots();
        if params.graphics().is_empty() {
            self.effect_inputs.clear_graphics();
            return Ok(std::borrow::Cow::Borrowed(slots));
        }
        let mut slots = slots.to_vec();
        self.effect_inputs.prepare_graphics(
            queue,
            &mut slots,
            params.graphics(),
            params.output_frame(),
        )?;
        Ok(std::borrow::Cow::Owned(slots))
    }

    /// Validates and prepares the graphics before an export starts writing.
    pub(crate) fn prepare_export_graphics(
        &self,
        queue: &wgpu::Queue,
        params: &GpuParams,
    ) -> Result<()> {
        self.prepare_graphic_slots(queue, params).map(|_| ())
    }

    /// Uploads `slots`, the mask slots in use, unless the buffer already
    /// starts with them. The shaders read only the slots in use
    /// (`mask_slot_count` in common.wgsl), so the rest of the table stays as
    /// it was.
    fn upload_mask_slots(&self, queue: &wgpu::Queue, slots: &[MaskData]) {
        if slots.is_empty() {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(slots);
        // The record is replaced in one step below, so a panic elsewhere
        // cannot leave it half written.
        let mut uploaded = self
            .uploaded_mask_slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if uploaded
            .get(..slots.len())
            .is_some_and(|held| bytemuck::cast_slice::<MaskData, u8>(held) == bytes)
        {
            return;
        }
        queue.write_buffer(&self.mask_data_buffer, 0, bytes);
        if uploaded.len() < slots.len() {
            uploaded.resize(slots.len(), MaskData::zeroed());
        }
        uploaded[..slots.len()].copy_from_slice(slots);
    }

    pub fn tone_guide_supports_origin(&self, origin_x: i32, origin_y: i32) -> bool {
        let scale = tone_analysis_scale();
        self.tone_guide_extent
            == [
                tone_guide_axis_cell_count(origin_x, self.width, scale),
                tone_guide_axis_cell_count(origin_y, self.height, scale),
            ]
    }

    /// Where building this pipeline spent its time.
    pub const fn setup_times(&self) -> PipelineSetupTimes {
        self.setup_times
    }

    pub const fn mask_atlas_edge(&self) -> u32 {
        self.mask_atlas_edge
    }

    /// The resident GPU bytes this graph reserved against the process budget.
    pub fn resident_bytes(&self) -> u64 {
        self._gpu_budget_reservation.bytes()
    }

    pub const fn mask_layer_capacity(&self) -> usize {
        self.mask_layer_capacity
    }

    pub fn immutable_ai_source_matches(&self, cfa_kind: CfaKind, enabled: bool) -> bool {
        match cfa_kind {
            CfaKind::Bayer => self.has_ai_cfa == enabled,
            CfaKind::XTrans => {
                !enabled || (self.has_ai_scene && self.ai_scene_intact.load(Ordering::Acquire))
            }
            // AI denoise does not apply to a monochrome sensor, so its
            // pipeline holds no AI source whether it is on or off.
            CfaKind::Monochrome => true,
        }
    }

    /// The final display-referred output (`Rgba8Unorm`, sRGB-encoded values),
    /// which presentation layers may sample, e.g. by registering it as an
    /// egui texture. It stays valid for the pipeline's lifetime.
    pub fn output_view(&self) -> &wgpu::TextureView {
        &self.out_view
    }

    /// Copies the output ([`Self::output_view`]) into `destination`, an
    /// `Rgba8Unorm` texture of this pipeline's size made with `COPY_DST`: a
    /// presentation layer that shows only completed renders keeps the copy
    /// while the next render runs. Queued after the work submitted so far.
    pub fn copy_output_to(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        destination: &wgpu::Texture,
    ) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("calibraw copy output to presentation"),
        });
        encoder.copy_texture_to_texture(
            self.out_texture.as_image_copy(),
            destination.as_image_copy(),
            self.out_texture.size(),
        );
        queue.submit(Some(encoder.finish()));
    }

    pub fn recompute(&self, queue: &wgpu::Queue, device: &wgpu::Device, params: &GpuParams) {
        self.upload_params(queue, params);
        self.prepare_tiered_effects(queue, params, OutputPart::Scene);
        let mut encoder = self.work(device, queue, "calibraw complete recompute encoder");
        let timing = stage_timing::begin(device, || self.timed_stage_name("Recompute"));
        encoder.clear_buffer(&self.tone_histogram_buffer, 0, None);
        self.encode_whole_raw_stage(&mut encoder, params, None);
        self.encode_tone_stage(&mut encoder, params);
        self.encode_output_stage(&mut encoder, params, OutputStart::Scene, None);
        encoder.submit(timing);
    }

    /// Renders `stage` of `params`. The RAW and output stages start at the
    /// first of their parts that what changed since this pipeline's last
    /// render of the stage reaches (`raw_parts`, `output_parts`), so a
    /// pipeline must be given every stage an edit affects, as
    /// `affected_stage` names them.
    pub fn dispatch_stage(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        stage: ProcessingStage,
    ) {
        let uploaded = self.upload_params(queue, params);
        let mut encoder = self.work(device, queue, stage.label());

        match stage {
            ProcessingStage::Raw => {
                let inputs = RawInputs::new(params, &uploaded);
                let Some(plan) = self.plan_raw_stage(device, &inputs) else {
                    return;
                };
                let timing =
                    stage_timing::begin(device, || self.timed_stage_name(plan.timing_label()));
                if self.encode_raw_stage(&mut encoder, params, None, &plan) {
                    self.lock_raw_resume().record(inputs, &plan);
                } else {
                    self.forget_raw();
                }
                encoder.submit(timing);
            }
            ProcessingStage::Tone => {
                let timing = stage_timing::begin(device, || self.timed_stage_name("Tone"));
                encoder.clear_buffer(&self.tone_histogram_buffer, 0, None);
                self.encode_tone_stage(&mut encoder, params);
                encoder.submit(timing);
            }
            ProcessingStage::Output => {
                let inputs = OutputInputs::new(params, &uploaded, self.shared_map_builds());
                let mut start = self.lock_output_resume().start(&inputs);
                self.prepare_tiered_effects(queue, params, start.part());
                // An allocation whose outcome changed forgets the last
                // render, which then starts earlier and prepares more.
                let restart = self.lock_output_resume().start(&inputs);
                if restart.part() < start.part() {
                    self.prepare_tiered_effects(queue, params, restart.part());
                    start = restart;
                }
                let timing =
                    stage_timing::begin(device, || self.timed_stage_name(start.timing_label()));
                let textures = self.encode_output_stage(&mut encoder, params, start, None);
                // After encoding, which rebuilt the maps this pipeline owns.
                let inputs = inputs.with_map_builds(self.shared_map_builds());
                self.lock_output_resume().record(inputs, start, textures);
                encoder.submit(timing);
            }
        }
    }

    /// What a RAW render of `inputs` runs ([`RawResume::plan`]), `None` when
    /// the scene is that render's already.
    fn plan_raw_stage(&self, device: &wgpu::Device, inputs: &RawInputs) -> Option<RawPlan> {
        if self.processing_quality != ProcessingQuality::Preview {
            return Some(RawPlan::WHOLE);
        }
        self.lock_raw_resume()
            .plan(inputs, device, &self.scene_texture)
    }

    fn lock_raw_resume(&self) -> std::sync::MutexGuard<'_, RawResume> {
        // The state is replaced whole by each method, so a panic elsewhere
        // cannot leave it half written.
        self.raw_resume
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Forgets the last RAW render, whose scene or source something other
    /// than `dispatch_stage` replaced: the next one is whole.
    fn forget_raw(&self) {
        self.lock_raw_resume().forget();
    }

    /// Encodes the tone stage: the tone statistics and guide, and the
    /// full-image maps `params` reads. Every later stage reads them anew.
    fn encode_tone_stage(&self, encoder: &mut WorkEncoder<'_>, params: &GpuParams) {
        self.forget_output();
        self.tone_build.bump();
        self.encode_pass_range(
            encoder,
            self.indices.tone_prepare_pass_index,
            self.indices.tone_stage_end,
        );
        self.encode_tone_full_image_maps(encoder, params);
    }

    fn lock_output_resume(&self) -> std::sync::MutexGuard<'_, OutputResume> {
        // The state is replaced whole by each method, so a panic elsewhere
        // cannot leave it half written.
        self.output_resume
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Forgets the last output render, whose results something other than
    /// the output stage overwrote or outdated: the next starts at the Scene
    /// part.
    fn forget_output(&self) {
        self.lock_output_resume().forget();
    }

    /// Notes an upload of mask `layer` (`mask_layers`), which the next output
    /// render reads from the first part that reads it.
    fn note_mask_layer_upload(&self, layer: usize) {
        self.lock_output_resume().note_mask_layer(layer);
    }

    /// The builds of the Lens Blur and Glow maps this pipeline reads. Of a map
    /// it shares, the build it was given: the owner may build the map again
    /// while this pipeline renders on a worker, which may have read either.
    fn shared_map_builds(&self) -> SharedMapBuilds {
        let inherited = self.lock_inherited_inputs().maps;
        SharedMapBuilds {
            defocus: if self.effect_inputs.owns_defocus_map() {
                self.effect_inputs.defocus_map_build()
            } else {
                inherited.defocus
            },
            styled_glow: if self.effect_inputs.owns_styled_glow_map() {
                self.effect_inputs.styled_glow_map_build()
            } else {
                inherited.styled_glow
            },
        }
    }

    /// How `stage_timing` names a stage of this pipeline: "Output 652x978".
    fn timed_stage_name(&self, stage: &str) -> String {
        format!("{stage} {}x{}", self.width, self.height)
    }

    /// Whether [`Self::upload_raw_tile`] accepts `raw`: the size, layout and
    /// kind of raster the graph was built for, with a clipping record
    /// ([`LoadedRaw::averaged_clipping`]) only where the graph holds a
    /// full-size clipping texture. A reduced camera-linear raster's graph
    /// holds one only when its first source recorded clipping, so a later
    /// crop of a region that clipped may not fit it.
    pub fn accepts_tile(&self, raw: &LoadedRaw) -> bool {
        [raw.width, raw.height] == [self.width, self.height]
            && raw.pixel_layout() == self.layout
            && raw.is_camera_linear_raster() == self.camera_linear_raster
            && self.holds_clipping_of(raw)
    }

    /// Whether the clipping texture can take `raw`'s clipping record: it has
    /// none, or the texture is full size ([`holds_clipping_texture`]).
    fn holds_clipping_of(&self, raw: &LoadedRaw) -> bool {
        let size = self.binned_clipping_texture.size();
        raw.averaged_clipping().is_none() || [size.width, size.height] == [raw.width, raw.height]
    }

    pub fn upload_raw_tile(&self, queue: &wgpu::Queue, raw: &LoadedRaw) -> Result<()> {
        if raw.width != self.width || raw.height != self.height {
            return Err(anyhow!(
                "tile dimensions {}x{} do not match reusable pipeline {}x{}",
                raw.width,
                raw.height,
                self.width,
                self.height
            ));
        }
        validate_raw(raw)?;
        self.forget_raw();
        self.forget_output();
        anyhow::ensure!(
            raw.pixel_layout() == self.layout,
            "reusable {:?} pipeline received a {:?} tile",
            self.layout,
            raw.pixel_layout()
        );

        anyhow::ensure!(
            raw.is_camera_linear_raster() == self.camera_linear_raster,
            "reusable pipeline received a tile that {} a camera-linear raster, unlike its source",
            if raw.is_camera_linear_raster() {
                "is"
            } else {
                "is not"
            },
        );
        // Checked before anything is uploaded, so a refused tile leaves the
        // graph's sources as they were.
        anyhow::ensure!(
            self.holds_clipping_of(raw),
            "reusable pipeline has no clipping texture for a tile that records clipping"
        );

        if let Some(rgb) = rgb_source_pixels(raw) {
            upload_rgb_texture(queue, &self.rgb_source_texture, self.scene_format, raw, rgb)?;
        }
        match self.layout {
            PixelLayout::Raster => {
                if self.camera_linear_raster {
                    // Without a clipping record the texture keeps the last
                    // tile's content, which `highlight_options.w` disables.
                    if let Some(clipping) = raw.averaged_clipping() {
                        upload_binned_clipping_texture(
                            queue,
                            &self.binned_clipping_texture,
                            raw,
                            clipping,
                        )?;
                    }
                    upload_lens_shading_texture(queue, &self.lens_shading_texture, raw);
                }
                return Ok(());
            }
            PixelLayout::Binned => {
                // Without clipped photosites the texture keeps the last
                // view's content, which `highlight_options.w` disables.
                if let Some(clipping) = raw.averaged_clipping() {
                    upload_binned_clipping_texture(
                        queue,
                        &self.binned_clipping_texture,
                        raw,
                        clipping,
                    )?;
                }
                if self.has_ai_cfa {
                    let ai_rgb = raw
                        .binned_sensor
                        .as_ref()
                        .and_then(BinnedSensor::ai_rgb)
                        .context(
                            "reusable AI-denoise pipeline received a tile without denoised RGB",
                        )?;
                    upload_rgb_texture(
                        queue,
                        &self.binned_ai_texture,
                        self.scene_format,
                        raw,
                        ai_rgb,
                    )?;
                }
            }
            PixelLayout::Mosaic => {
                let ai_image = raw.ai_denoised_image();
                let ai_cfa = if self.has_ai_cfa {
                    Some(
                        ai_image
                            .as_ref()
                            .and_then(AiDenoisedImage::bayer_cfa)
                            .context(
                                "reusable AI-denoise pipeline received a tile without denoised CFA",
                            )?,
                    )
                } else {
                    None
                };
                upload_raw_texture(queue, &self.raw_texture, raw, ai_cfa)?;
                upload_color_texture(queue, &self.color_texture, raw);
                upload_black_texture(queue, &self.black_texture, raw);
            }
        }
        upload_lens_shading_texture(queue, &self.lens_shading_texture, raw);
        if self.has_ai_scene {
            anyhow::ensure!(
                upload_ai_scene_texture(queue, &self.highlight_work_a, self.scene_format, raw)?,
                "reusable AI-denoise pipeline received a tile without derived model output"
            );
            self.ai_scene_intact.store(true, Ordering::Release);
        }
        Ok(())
    }

    pub fn begin_export_tone_analysis(&self, queue: &wgpu::Queue, device: &wgpu::Device) {
        self.forget_output();
        let mut encoder = self.work(device, queue, "calibraw export tone histogram clear");
        encoder.clear_buffer(&self.tone_histogram_buffer, 0, None);
        for map in FullImageMap::ALL {
            if let Some(resources) = self.effect_inputs.full_image_map(map) {
                encoder.clear_buffer(&resources.cells, 0, None);
            }
        }
        if let Some(bake) = self.effect_inputs.scene_bake() {
            bake.outdate_scene();
        }
        encoder.submit(None);
        for map in FullImageMap::ALL {
            self.full_image_map_current(map)
                .store(false, Ordering::Release);
        }
    }

    /// Uploads `lut` for the look LUT pass unless this pipeline already holds
    /// it. The texture is allocated, and reserved against the process GPU
    /// budget, only when a LUT is first uploaded. Parameters with a LUT
    /// upload it themselves; call this first to learn whether it fits.
    pub fn prepare_look_lut(&self, queue: &wgpu::Queue, lut: Option<&CubeLut>) -> Result<()> {
        match lut {
            Some(lut) => self.effect_inputs.upload_look_lut(queue, lut),
            None => Ok(()),
        }
    }

    /// Uploads the tables of `color` unless the profile buffer holds them.
    /// Tables that do not fit are not uploaded.
    fn upload_profile_tables(&self, queue: &wgpu::Queue, color: &Arc<ProfileColor>) {
        let Ok(mut uploaded) = self.uploaded_profile.lock() else {
            return;
        };
        if Arc::ptr_eq(&uploaded, color) {
            return;
        }
        let data = color.camera_profile.gpu_data();
        if let Err(error) = data.validate() {
            log::error!("keeping the previous camera profile tables: {error:#}");
            return;
        }
        if data.words.len() > self.profile_table_capacity_words {
            log::error!(
                "camera profile tables of {} words exceed the graph's {}",
                data.words.len(),
                self.profile_table_capacity_words
            );
            return;
        }
        queue.write_buffer(&self.profile_buffer, 0, bytemuck::cast_slice(&data.words));
        *uploaded = Arc::clone(color);
    }

    /// Uploads `map` into the tail of `profile_buffer` unless already uploaded,
    /// returning the `CameraUniforms::local_wb_map` descriptor `[w, h, offset, 0]`.
    fn upload_local_white_balance(
        &self,
        queue: &wgpu::Queue,
        map: Option<&Arc<calibraw_core::pipeline::LocalWhiteBalanceMap>>,
    ) -> [u32; 4] {
        let Some(map) = map else {
            return [0; 4];
        };
        if map.word_count() > self.local_wb_capacity_words {
            log::error!(
                "local white balance map of {} words exceeds the graph's {}",
                map.word_count(),
                self.local_wb_capacity_words
            );
            return [0; 4];
        }
        let Ok(mut uploaded) = self.uploaded_local_wb.lock() else {
            return [0; 4];
        };
        if !uploaded
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, map))
        {
            let words = map.gpu_words();
            let byte_offset = (self.local_wb_offset_words * std::mem::size_of::<[f32; 4]>()) as u64;
            queue.write_buffer(
                &self.profile_buffer,
                byte_offset,
                bytemuck::cast_slice(&words),
            );
            *uploaded = Some(Arc::clone(map));
        }
        [
            map.width(),
            map.height(),
            self.local_wb_offset_words as u32,
            0,
        ]
    }

    /// Uploads `model` unless the pipeline holds it already. Returns whether the highlight
    /// pass may read it: false without a model, and for one that does not fit the texture.
    fn upload_highlight_model(
        &self,
        queue: &wgpu::Queue,
        model: Option<&Arc<HighlightModel>>,
    ) -> bool {
        let Some(model) = model else {
            return false;
        };
        let Ok(mut uploaded) = self.uploaded_highlight_model.lock() else {
            return false;
        };
        if uploaded
            .as_ref()
            .is_some_and(|uploaded| Arc::ptr_eq(uploaded, model))
        {
            return true;
        }
        if !upload_highlight_model_texture(queue, &self.highlight_model_texture, model) {
            log::error!(
                "highlight model of {:?} cells does not fit the pipeline's {}x{} texture",
                model.cells(),
                self.highlight_model_texture.width(),
                self.highlight_model_texture.height()
            );
            return false;
        }
        *uploaded = Some(Arc::clone(model));
        true
    }

    /// Allocates the effect inputs `params` reads (`effect_inputs`).
    fn prepare_effect_inputs(&self, params: &GpuParams) {
        if params.needs_scene_emission() {
            self.effect_inputs.allocate_scene_emission();
        }
        for map in FullImageMap::ALL {
            if params.needs_full_image_map(map) {
                self.effect_inputs.allocate_full_image_map(map);
            }
        }
    }

    fn full_image_map_current(&self, map: FullImageMap) -> &AtomicBool {
        &self.full_image_maps_current[map as usize]
    }

    /// Builds `map` from this pipeline's whole image, after the tone
    /// statistics it is resolved against.
    fn encode_full_image_map(&self, encoder: &mut WorkEncoder<'_>, map: FullImageMap) {
        self.effect_inputs.allocate_full_image_map(map);
        if let Some(resources) = self.effect_inputs.full_image_map(map) {
            encoder.clear_buffer(&resources.cells, 0, None);
        }
        let passes = self.indices.full_image_map_passes(map);
        self.encode_pass(encoder, passes.accumulate, None);
        self.encode_pass_range(encoder, passes.resolve.start, passes.resolve.end);
        self.full_image_map_current(map)
            .store(true, Ordering::Release);
    }

    /// Full-image maps for a new tone result: built when an effect reads
    /// them, otherwise left for `ensure_full_image_map`, which most edits
    /// never need.
    fn encode_tone_full_image_maps(&self, encoder: &mut WorkEncoder<'_>, params: &GpuParams) {
        self.outdate_scene_bake();
        for map in FullImageMap::ALL {
            if params.needs_full_image_map(map) {
                self.encode_full_image_map(encoder, map);
            } else {
                self.full_image_map_current(map)
                    .store(false, Ordering::Release);
            }
        }
    }

    /// Builds `map` if the current tone result has none yet. The scene and
    /// tone statistics it reads stay valid until the next raw or tone stage.
    fn ensure_full_image_map(&self, encoder: &mut WorkEncoder<'_>, map: FullImageMap) {
        if !self.full_image_map_current(map).load(Ordering::Acquire) {
            self.encode_full_image_map(encoder, map);
        }
    }

    /// Whether a view of part of this whole image takes the maps and the scene
    /// bake `params` reads as they are ([`Self::inherit_full_frame_tone`],
    /// [`Self::inherit_tone_statistics`]). Otherwise the inheritance builds
    /// them first, which can take seconds on a slow GPU; this pipeline's own
    /// render of `params` builds them too.
    pub fn holds_shared_inputs(&self, params: &GpuParams) -> bool {
        FullImageMap::ALL.into_iter().all(|map| {
            !params.needs_full_image_map(map)
                || self.full_image_map_current(map).load(Ordering::Acquire)
        }) && self.scene_bake_current(params)
    }

    /// Takes the full frame's maps that `params` reads, so a cropped or
    /// zoomed view sees the lights and haze outside its region.
    fn inherit_full_image_maps(
        &self,
        encoder: &mut WorkEncoder<'_>,
        full_frame: &Self,
        params: &GpuParams,
    ) {
        for map in FullImageMap::ALL {
            if !params.needs_full_image_map(map) {
                self.full_image_map_current(map)
                    .store(false, Ordering::Release);
                continue;
            }
            full_frame.ensure_full_image_map(encoder, map);
            self.effect_inputs.allocate_full_image_map(map);
            let (Some(source), Some(destination)) = (
                full_frame.effect_inputs.full_image_map(map),
                self.effect_inputs.full_image_map(map),
            ) else {
                continue;
            };
            for (source, destination) in source.textures.iter().zip(&destination.textures) {
                encoder.copy_texture_to_texture(
                    source.as_image_copy(),
                    destination.as_image_copy(),
                    destination.size(),
                );
            }
            for (source, destination) in source.buffers.iter().zip(&destination.buffers) {
                encoder.copy_buffer_to_buffer(source, 0, destination, 0, destination.size());
            }
            self.full_image_map_current(map)
                .store(true, Ordering::Release);
        }
        self.inherit_scene_bake(encoder, full_frame, params);
        // The full frame builds its Glow map in its output stage whenever a
        // Glow is active, whatever its spread.
        if params.styled_glow_slots() > 0 {
            if let Some(map) = full_frame.effect_inputs.styled_glow_map() {
                self.effect_inputs.share_styled_glow_map(&map);
            }
        }
        // And its Lens Blur map, whenever a Lens Blur reaches it.
        if params.needs_defocus_map() {
            if let Some(map) = full_frame.effect_inputs.defocus_map() {
                self.effect_inputs.share_defocus_map(&map);
            }
        }
        let reads_defocus_map = params.needs_defocus_map();
        let reads_styled_glow_map = params.needs_styled_glow_map();
        let built = full_frame.shared_map_builds();
        let bake = full_frame.effect_inputs.scene_bake();
        *self.lock_inherited_inputs() = InheritedInputs {
            maps: SharedMapBuilds {
                defocus: built.defocus.filter(|_| reads_defocus_map),
                styled_glow: built.styled_glow.filter(|_| reads_styled_glow_map),
            },
            reads_defocus_map,
            reads_styled_glow_map,
            scene_bake: bake.as_ref().map(Arc::downgrade),
            reads_scene_bake: params.needs_scene_bake(),
        };
    }

    fn lock_inherited_inputs(&self) -> std::sync::MutexGuard<'_, InheritedInputs> {
        // Replaced whole, so a panic elsewhere cannot leave it half written.
        self.inherited_inputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether `full_frame` has built what this view of part of it reads from
    /// it in its output stage (the Lens Blur and Glow maps, the scene bake)
    /// since the view last took it ([`Self::inherit_full_frame_tone`],
    /// [`Self::inherit_tone_statistics`]). Taking it again and rendering the
    /// output stage brings the view up to date. Call on the thread that
    /// renders `full_frame`, as the inheritance.
    pub fn shows_outdated_inputs_of(&self, full_frame: &Self) -> bool {
        let maps = full_frame.shared_map_builds();
        let inherited = self.lock_inherited_inputs();
        // Compared with the bake that was given, not the one the view has: a
        // view that covers the whole image replaces it with its own.
        let given = inherited.scene_bake.as_ref().map(std::sync::Weak::as_ptr);
        let bake_replaced = || {
            let bake = full_frame.effect_inputs.scene_bake();
            bake.is_some_and(|bake| given != Some(Arc::as_ptr(&bake)))
        };
        (inherited.reads_defocus_map && inherited.maps.defocus != maps.defocus)
            || (inherited.reads_styled_glow_map && inherited.maps.styled_glow != maps.styled_glow)
            || (inherited.reads_scene_bake && bake_replaced())
    }

    pub fn dispatch_stage_with_remove(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        stage: ProcessingStage,
        remove: RemoveSceneContext<'_>,
    ) -> Result<()> {
        self.dispatch_stage(queue, device, params, stage);
        if stage == ProcessingStage::Raw {
            self.upload_remove_scene_patches(queue, device, remove)?;
        }
        Ok(())
    }

    /// Runs the RAW stage for an export tile whose downstream stages only need
    /// `needed_scene` (in tile-local pixels) of `scene_texture` to be valid,
    /// shrinking `demosaic_finish`, `chromatic_aberration`, `color_denoise`
    /// and `capture_deconvolution` to the exact support footprint of that rect.
    pub(super) fn dispatch_raw_stage_for_region_with_remove(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        remove: RemoveSceneContext<'_>,
        needed_scene: Option<[u32; 4]>,
    ) -> Result<()> {
        let Some(needed_scene) = needed_scene else {
            return self.dispatch_stage_with_remove(
                queue,
                device,
                params,
                ProcessingStage::Raw,
                remove,
            );
        };
        let _uploaded = self.upload_params(queue, params);
        let mut encoder = self.work(device, queue, ProcessingStage::Raw.label());
        let timing = stage_timing::begin(device, || self.timed_stage_name("Raw"));
        self.encode_whole_raw_stage(&mut encoder, params, Some(needed_scene));
        encoder.submit(timing);
        self.upload_remove_scene_patches(queue, device, remove)?;
        Ok(())
    }

    pub fn recompute_with_remove(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        remove: RemoveSceneContext<'_>,
    ) -> Result<()> {
        for stage in [
            ProcessingStage::Raw,
            ProcessingStage::Tone,
            ProcessingStage::Output,
        ] {
            self.dispatch_stage_with_remove(queue, device, params, stage, remove)?;
        }
        Ok(())
    }

    pub fn dispatch_tone_guide_with_inherited_statistics(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        full_frame: &Self,
    ) {
        self.inherit_full_frame_tone(queue, device, params, full_frame);
        self.dispatch_inherited_tone_guide(queue, device);
    }

    /// The first half of [`Self::dispatch_tone_guide_with_inherited_statistics`]:
    /// copies `full_frame`'s tone statistics and full-image maps into this
    /// crop, building a map `full_frame` lacks. It reads and may encode work on
    /// `full_frame`, so it runs on the thread that renders `full_frame`. Call
    /// after this crop's RAW stage, which writes none of what it copies.
    pub fn inherit_full_frame_tone(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        full_frame: &Self,
    ) {
        self.upload_params(queue, params);
        self.forget_output();
        self.inherited_tone
            .store(full_frame.tone_build.get(), Ordering::Release);
        let mut encoder = self.work(
            device,
            queue,
            "calibraw crop inherits full-frame statistics",
        );
        encoder.clear_buffer(&self.tone_histogram_buffer, 0, None);
        encoder.copy_buffer_to_buffer(
            &full_frame.tone_stats_buffer,
            0,
            &self.tone_stats_buffer,
            0,
            TONE_STATS_SIZE_BYTES,
        );
        self.inherit_full_image_maps(&mut encoder, full_frame, params);
        encoder.submit(None);
    }

    /// The second half of [`Self::dispatch_tone_guide_with_inherited_statistics`]:
    /// the tone guide passes, which read what [`Self::inherit_full_frame_tone`]
    /// copied and the parameters it uploaded. Call it next, with nothing
    /// encoded on this crop in between; it uploads nothing, because uploading
    /// again after the inheritance could upload other Glow inputs than the
    /// passes read when they ran in one go. Touches only this crop, so a
    /// worker thread may run it.
    pub fn dispatch_inherited_tone_guide(&self, queue: &wgpu::Queue, device: &wgpu::Device) {
        let mut encoder = self.work(
            device,
            queue,
            "calibraw crop tone guide with full-frame statistics",
        );
        self.encode_pass_range(
            &mut encoder,
            self.indices.tone_prepare_pass_index,
            self.indices.tone_reduce_pass_index,
        );
        encoder.submit(None);
    }

    pub fn inherit_tone_statistics(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        full_frame: &Self,
    ) {
        // New scene depth outdates the scene map, so it is uploaded before
        // the map is inherited rather than after.
        self.upload_params(queue, params);
        // Statistics and maps of a tone stage the full frame rendered since
        // the last inheritance change what every part of the output reads.
        let tone = full_frame.tone_build.get();
        if self.inherited_tone.swap(tone, Ordering::AcqRel) != tone {
            self.forget_output();
        }
        let mut encoder = self.work(device, queue, "calibraw inherit full-frame tone statistics");
        encoder.copy_buffer_to_buffer(
            &full_frame.tone_stats_buffer,
            0,
            &self.tone_stats_buffer,
            0,
            TONE_STATS_SIZE_BYTES,
        );
        self.inherit_full_image_maps(&mut encoder, full_frame, params);
        encoder.submit(None);
    }

    /// Adds an export tile's core to the tone statistics and the shared
    /// full-image maps. The RAW stage covers only `needed_scene` (tile-local
    /// pixels, holding the tile's core) and what those maps read around the core.
    pub(super) fn accumulate_export_tone_tile_for_region_with_remove(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        remove: RemoveSceneContext<'_>,
        needed_scene: Option<[u32; 4]>,
    ) -> Result<()> {
        let bounded = needed_scene.map(|r| {
            if FullImageMap::ALL
                .iter()
                .any(|&map| params.needs_full_image_map(map))
            {
                self.expand_local_rect(r, FULL_IMAGE_MAP_REACH)
            } else {
                r
            }
        });
        self.dispatch_raw_stage_for_region_with_remove(queue, device, params, remove, bounded)?;
        self.upload_params(queue, params);
        let mut encoder = self.work(device, queue, "calibraw Remove-aware export tone tile");
        let timing = stage_timing::begin(device, || self.timed_stage_name("Export tone"));
        self.encode_pass(&mut encoder, self.indices.tone_prepare_pass_index, None);
        // Each tile adds its core to the shared full-image maps. Without a
        // receiver a map stays empty and the tiles skip reading it all again.
        for map in FullImageMap::ALL {
            if params.needs_full_image_map(map) {
                self.effect_inputs.allocate_full_image_map(map);
                self.encode_pass(
                    &mut encoder,
                    self.indices.full_image_map_passes(map).accumulate,
                    None,
                );
            }
        }
        if params.needs_scene_bake() {
            if let Some(bake) = self.own_scene_bake(queue, params) {
                self.accumulate_scene_working_image(&mut encoder, &bake);
            }
        }
        encoder.submit(timing);
        Ok(())
    }

    pub fn finish_export_tone_analysis(&self, queue: &wgpu::Queue, device: &wgpu::Device) {
        self.forget_output();
        self.tone_build.bump();
        let mut encoder = self.work(device, queue, "calibraw export tone histogram reduction");
        let timing = stage_timing::begin(device, || self.timed_stage_name("Export tone reduce"));
        self.encode_pass(&mut encoder, self.indices.tone_reduce_pass_index, None);
        // Tiles accumulated a map only if an effect reads it, which allocated
        // its grid.
        let allocated =
            FullImageMap::ALL.map(|map| self.effect_inputs.full_image_map(map).is_some());
        for (map, allocated) in FullImageMap::ALL.into_iter().zip(allocated) {
            if allocated {
                let resolve = self.indices.full_image_map_passes(map).resolve;
                self.encode_pass_range(&mut encoder, resolve.start, resolve.end);
            }
        }
        // Tiles accumulated the bake's working image only if an effect reads
        // the bake, which allocated it.
        if let Some(bake) = self.effect_inputs.scene_bake() {
            self.encode_scene_bake(&mut encoder, &bake);
        }
        encoder.submit(timing);
        // Resolved from every tile's accumulation; tiles must not rebuild them
        // from their own region.
        for (map, allocated) in FullImageMap::ALL.into_iter().zip(allocated) {
            self.full_image_map_current(map)
                .store(allocated, Ordering::Release);
        }
    }

    /// The texture `image` lies in.
    fn tile_image_texture(&self, image: TileImage) -> &wgpu::Texture {
        match image {
            TileImage::Scene => &self.scene_texture,
            TileImage::CreativeInput { in_tex2: false } => &self._tex1,
            TileImage::CreativeInput { in_tex2: true } => &self._tex2,
        }
    }

    /// Bytes of one texel of `image`, in which
    /// [`Self::begin_tile_image_readback`] reads and
    /// [`Self::write_tile_image`] writes.
    pub(crate) fn tile_image_texel_bytes(&self, image: TileImage) -> u32 {
        self.tile_image_texture(image)
            .format()
            .block_copy_size(None)
            .unwrap_or(16)
    }

    /// Writes texels an earlier pass of this export left
    /// ([`Self::begin_tile_image_readback`]) into the region at `origin`
    /// (pixels of this graph) of `extent`, so that the tile renders without
    /// the passes before `image`. `texels` holds the region's rows, each
    /// starting `bytes_per_row` bytes after the previous.
    pub(crate) fn write_tile_image(
        &self,
        queue: &wgpu::Queue,
        image: TileImage,
        texels: &[u8],
        bytes_per_row: u32,
        origin: [u32; 2],
        extent: [u32; 2],
    ) -> Result<()> {
        let [width, height] = extent;
        anyhow::ensure!(
            width > 0
                && height > 0
                && origin[0]
                    .checked_add(width)
                    .is_some_and(|right| right <= self.width)
                && origin[1]
                    .checked_add(height)
                    .is_some_and(|bottom| bottom <= self.height),
            "{image:?} region {width}x{height} at {origin:?} lies outside the {}x{} graph",
            self.width,
            self.height
        );
        self.forget_raw();
        self.forget_output();
        let row_bytes = u64::from(width) * u64::from(self.tile_image_texel_bytes(image));
        let required = u64::from(bytes_per_row) * u64::from(height - 1) + row_bytes;
        anyhow::ensure!(
            u64::from(bytes_per_row) >= row_bytes && texels.len() as u64 >= required,
            "{image:?} region texels are shorter than {width}x{height}"
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: self.tile_image_texture(image),
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: origin[0],
                    y: origin[1],
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        Ok(())
    }

    /// Renders the tone and output stages of an export tile whose scene the
    /// RAW stage, or [`Self::write_tile_image`], already holds.
    pub fn dispatch_export_tile_from_scene(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
    ) {
        self.dispatch_export_region_from_scene(queue, device, params, None);
    }

    /// With a readback region, only its downstream sampling footprint needs
    /// Lens Blur. Diagnostic callers can still render the entire padded tile.
    pub(super) fn dispatch_export_region_from_scene(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        region: Option<crate::pipeline::NativeRect>,
    ) {
        self.dispatch_export_region(queue, device, params, region, OutputStart::Scene);
    }

    /// Renders `region` of an export tile from its creative input, which
    /// [`Self::write_tile_image`] put back as far as
    /// [`Self::creative_input_reads`] says, with the scene the RAW stage left.
    pub(super) fn dispatch_export_region_from_creative_input(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        region: crate::pipeline::NativeRect,
    ) {
        let start = OutputStart::Creative {
            input_in_tex2: self.creative_input_in_tex2(params),
            styled_glow_fresh: false,
        };
        self.dispatch_export_region(queue, device, params, Some(region), start);
    }

    fn dispatch_export_region(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        region: Option<crate::pipeline::NativeRect>,
        start: OutputStart,
    ) {
        let read = region.map_or(DefocusRead::Image, |r| {
            DefocusRead::for_export_region(params, r)
        });
        let bounds = region
            .and_then(|r| self.local_rect_from_global(params, [r.x, r.y, r.right(), r.bottom()]))
            .map(|local_part| self.export_output_bounds(params, local_part, read));
        self.upload_params(queue, params);
        self.prepare_tiered_effects_reading(queue, params, start.part(), read);
        let mut encoder = self.work(device, queue, "calibraw Remove-aware tiled export encoder");
        let timing = stage_timing::begin(device, || self.timed_stage_name("Export tile"));
        self.forget_output();
        // A diagnostic render of the full padded tile keeps the complete pass
        // sequence. A normal export with no tone consumer also skips its guide,
        // and only the Scene part reads it.
        if start.part() == OutputPart::Scene
            && (region.is_none() || params.needs_export_tone_prepass())
        {
            self.encode_tone_guide(&mut encoder, bounds.and_then(|b| b.input.scene.guide));
        }
        self.encode_output_stage(&mut encoder, params, start, bounds);
        encoder.submit(timing);
    }

    /// Encodes every part of the RAW stage outside `dispatch_stage`, for the
    /// part of the scene `needed_scene` names or all of it.
    fn encode_whole_raw_stage(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        needed_scene: Option<[u32; 4]>,
    ) {
        self.forget_raw();
        self.encode_raw_stage(encoder, params, needed_scene, &RawPlan::WHOLE);
    }

    /// Encodes the parts of the RAW stage `plan` runs. A plan other than
    /// [`RawPlan::WHOLE`] renders the whole scene (`needed_scene` is `None`).
    /// Returns whether the scene is the render's: an AI-denoised source that
    /// was overwritten leaves it as it is.
    fn encode_raw_stage(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        needed_scene: Option<[u32; 4]>,
        plan: &RawPlan,
    ) -> bool {
        self.forget_output();
        let monochrome = self.cfa_kind == CfaKind::Monochrome;
        let needed_after_cd =
            needed_scene.map(|r| self.raw_rect_before_capture_deconvolution(params, r));
        let needed_after_ca = needed_after_cd.map(|r| {
            if monochrome {
                r
            } else {
                self.raw_rect_before_color_denoise(params, r)
            }
        });
        let needed_after_demosaic = needed_after_ca.map(|r| {
            if monochrome || !params.needs_chromatic_aberration_passes() {
                r
            } else {
                self.expand_local_rect(r, CHROMATIC_ABERRATION_SUPPORT)
            }
        });

        if let Some((_, scene)) = &plan.resume {
            copy_whole_texture(encoder, scene, &self.scene_texture);
        } else if !self.encode_reconstruction(encoder, params, needed_after_demosaic) {
            return false;
        }
        // A grey scene has no colour to align or denoise: shifting red and
        // blue would tint its edges.
        let colour = !monochrome || self.layout == PixelLayout::Raster;
        for part in [
            RawPart::ChromaticAberration,
            RawPart::ColorDenoise,
            RawPart::CaptureSharpening,
            RawPart::Remove,
        ] {
            if part < plan.start() {
                continue;
            }
            if let Some((_, copy)) = plan.keep.as_ref().filter(|(kept, _)| *kept == part) {
                copy_whole_texture(encoder, &self.scene_texture, copy);
            }
            match part {
                RawPart::ChromaticAberration if colour => {
                    self.encode_chromatic_aberration(encoder, params, needed_after_ca);
                }
                RawPart::ColorDenoise if colour => {
                    self.encode_color_denoise(encoder, params, needed_after_cd);
                }
                RawPart::CaptureSharpening => {
                    self.encode_capture_deconvolution(encoder, params, needed_scene);
                }
                // The caller composites the patches after the stage.
                RawPart::Remove
                | RawPart::Reconstruction
                | RawPart::ChromaticAberration
                | RawPart::ColorDenoise => {}
            }
        }
        true
    }

    /// Encodes [`RawPart::Reconstruction`] of the source into the scene, for
    /// `needed` of it. Returns whether it did ([`Self::encode_raw_stage`]).
    fn encode_reconstruction(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        needed: Option<[u32; 4]>,
    ) -> bool {
        let finish_rect = needed.map(|r| self.dispatch_bands.rect_for(r, self.width, self.height));
        if self.layout == PixelLayout::Raster {
            if self.camera_linear_raster {
                // Highlight reconstruction writes highlight work A, which the
                // raster finish program then reads.
                self.ai_scene_intact.store(false, Ordering::Release);
                self.encode_pass(encoder, self.indices.raster_highlight_pass_index, None);
                self.encode_bound_pass(
                    encoder,
                    &self.highlight_finish_pass,
                    "camera raster finish",
                    finish_rect,
                );
            } else {
                self.encode_pass(encoder, self.indices.raster_finish_pass_index, finish_rect);
            }
            return true;
        }
        if self.has_ai_scene && params.uses_ai_denoise() {
            // A source overwritten by demosaicing leaves the scene as it is;
            // `immutable_ai_source_matches` asks for a new pipeline then.
            let intact = self.ai_scene_intact.load(Ordering::Acquire);
            if intact {
                // The model's demosaiced camera RGB in highlight work A takes
                // the binned finish: the profiled luminance denoise on the way
                // into the scene, a plain copy at zero. It only reads
                // highlight work A, which stays intact for the next render.
                self.encode_bound_pass(
                    encoder,
                    &self.highlight_finish_pass,
                    "AI scene finish",
                    finish_rect,
                );
            }
            return intact;
        }
        // Highlight reconstruction and demosaicing write highlight work A.
        self.ai_scene_intact.store(false, Ordering::Release);
        if self.layout == PixelLayout::Binned {
            self.encode_pass(encoder, self.indices.binned_highlight_pass_index, None);
            self.encode_bound_pass(
                encoder,
                &self.highlight_finish_pass,
                "binned finish",
                finish_rect,
            );
        } else if self.cfa_kind == CfaKind::Monochrome {
            // The sensor's photosites go to highlight work A as camera RGB
            // with R = G = B, which the binned finish takes into the scene.
            self.encode_pass(encoder, self.indices.demosaic_start_index, None);
            self.encode_bound_pass(
                encoder,
                &self.highlight_finish_pass,
                "monochrome finish",
                finish_rect,
            );
        } else {
            self.encode_demosaic(encoder, params, needed);
        }
        true
    }

    /// Reconstructs a mosaic's highlights and demosaics it into the scene.
    fn encode_demosaic(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        finish_rect: Option<[u32; 4]>,
    ) {
        if let Some(r_out) = finish_rect.filter(|_| {
            matches!(self.cfa_kind, CfaKind::Bayer) && !params.needs_dual_demosaic_passes()
        }) {
            let mode_pad = if params.camera.demosaic_mode >= 0.5 {
                RCD_OUTPUT_FREQ_CHROMA_REACH
            } else {
                RCD_OUTPUT_GUARD_REACH
            };
            let denoise_pad = if params.camera.noise_options[0] > 1e-6 {
                match denoise_quality_from_uniform(params.camera.noise_options[2]) {
                    DenoiseQuality::Fast => SENSOR_DENOISE_REACH_FAST,
                    DenoiseQuality::Balanced => SENSOR_DENOISE_REACH_BALANCED,
                    DenoiseQuality::High => SENSOR_DENOISE_REACH_HIGH,
                }
            } else {
                0
            };
            let r_ref = self.expand_local_rect(r_out, mode_pad.max(denoise_pad));
            let rect = |r: [u32; 4]| Some(self.dispatch_bands.rect_for(r, self.width, self.height));
            let d = self.indices.demosaic_start_index;
            // Cumulative backward footprints from the RCD reference pass
            // (`pass1.wgsl`..`pass4.wgsl`); `pad_highlight` also covers direct
            // `raw_cfa_at` reads in green (+4), chroma (+3) and reference PPG (+3).
            let pad_chroma = RCD_REFERENCE_FROM_CHROMA_REACH;
            let pad_green = pad_chroma + RCD_CHROMA_FROM_GREEN_REACH;
            let pad_directional = pad_green + RCD_GREEN_FROM_DIRECTIONAL_REACH;
            let pad_highlight = pad_directional + RCD_DIRECTIONAL_REACH;
            self.encode_pass(
                encoder,
                self.indices.highlight_pass_index,
                rect(self.expand_local_rect(r_ref, pad_highlight)),
            );
            self.encode_pass(
                encoder,
                d,
                rect(self.expand_local_rect(r_ref, pad_directional)),
            );
            self.encode_pass(
                encoder,
                d + 1,
                rect(self.expand_local_rect(r_ref, pad_green)),
            );
            self.encode_pass(
                encoder,
                d + 2,
                rect(self.expand_local_rect(r_ref, pad_chroma)),
            );
            if self.stores_rcd_reference {
                self.encode_pass(encoder, self.indices.rcd_reference_pass_index, rect(r_ref));
            }
        } else {
            self.encode_pass(encoder, self.indices.highlight_pass_index, None);
            self.encode_pass_range(
                encoder,
                self.indices.demosaic_start_index,
                self.indices.demosaic_dual_start_index,
            );
            if matches!(self.cfa_kind, CfaKind::Bayer) && self.stores_rcd_reference {
                self.encode_pass(encoder, self.indices.rcd_reference_pass_index, None);
            }
            if params.needs_dual_demosaic_passes() {
                let prepare = self.indices.demosaic_dual_start_index;
                self.encode_demosaic_variant(
                    encoder,
                    &self.passes[prepare],
                    "dual demosaic prepare",
                    demosaic_variant(0, false, self.stores_rcd_reference),
                    None,
                );
                self.encode_pass_range(encoder, prepare + 1, self.indices.demosaic_dual_end_index);
            }
        }
        self.encode_demosaic_variant(
            encoder,
            &self.passes[self.indices.demosaic_finish_index],
            "calibraw demosaic finish",
            demosaic_variant_for(&params.camera, self.stores_rcd_reference),
            finish_rect.map(|r| self.dispatch_bands.rect_for(r, self.width, self.height)),
        );
    }

    /// Encodes `pass` with its program's `variant` ([`demosaic_variant`]).
    fn encode_demosaic_variant(
        &self,
        encoder: &mut WorkEncoder<'_>,
        pass: &Pass,
        label: &str,
        variant: usize,
        region: Option<DispatchRect>,
    ) {
        if let Some(demands) = encoder.program_demands() {
            demands.push(ProgramDemand::demosaic(&pass.pipeline, variant));
            return;
        }
        self.dispatch_pass(
            encoder,
            DispatchCall {
                label,
                pipeline: pass.pipeline.demosaic_variant(variant),
                bind_group: &self.pass_bind_group(pass),
                workgroups: pass.workgroups,
                work: pass.pipeline.work,
                variant: variant as u64,
                region,
            },
        );
    }

    /// Moves red and blue onto green and removes colour fringes in the scene
    /// when Chromatic Aberration is on.
    fn encode_chromatic_aberration(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        needed_after_ca: Option<[u32; 4]>,
    ) {
        if params.needs_chromatic_aberration_passes() {
            let prepare_rect = needed_after_ca.map(|r| {
                self.dispatch_bands.rect_for(
                    self.expand_local_rect(r, CA_WINDOW_RADIUS),
                    self.width,
                    self.height,
                )
            });
            let fringe_rect =
                needed_after_ca.map(|r| self.dispatch_bands.rect_for(r, self.width, self.height));
            self.encode_pass(
                encoder,
                self.indices.chromatic_aberration_prepare_pass_index,
                prepare_rect,
            );
            self.encode_pass(
                encoder,
                self.indices.chromatic_aberration_fringe_pass_index,
                fringe_rect,
            );
        }
    }

    /// Sharpens the scene in place by Richardson-Lucy deconvolution when
    /// capture sharpening deconvolves (capture_deconvolution.wgsl): the mask,
    /// the separable divide/multiply iterations, then the result stored back
    /// into the scene.
    fn encode_capture_deconvolution(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        needed_after_deconv: Option<[u32; 4]>,
    ) {
        let iterations = params.capture_iterations();
        if iterations == 0 {
            return;
        }
        let start = self.indices.capture_deconvolution_start_index;
        let kr = capture_kernel_radius(params.camera.capture_sharpening[0]);
        let mask_pad = if params.camera.capture_sharpening[2] > 1e-6 {
            CAPTURE_EDGE_MASK_REACH
        } else {
            0
        };
        let r_after_apply = needed_after_deconv.map(|r| self.expand_local_rect(r, mask_pad));
        let r_mask_v = r_after_apply.map(|r| self.expand_local_rect(r, 2 * kr * iterations));
        let rect = |r: [u32; 4]| self.dispatch_bands.rect_for(r, self.width, self.height);

        self.encode_pass(
            encoder,
            start + CAPTURE_PREPARE_PASS,
            r_mask_v.map(|r| rect(self.expand_local_rect(r, CAPTURE_MASK_BLUR_REACH))),
        );
        self.encode_pass(
            encoder,
            start + CAPTURE_PREPARE_PASS + 1,
            r_mask_v.map(|r| rect(self.expand_local_rect_xy(r, 0, CAPTURE_MASK_BLUR_REACH))),
        );
        self.encode_pass(
            encoder,
            start + CAPTURE_PREPARE_PASS + 2,
            r_mask_v.map(rect),
        );
        for iter in 0..iterations {
            let rem = iterations - 1 - iter;
            self.encode_pass(
                encoder,
                start + CAPTURE_DIVIDE_H_PASS,
                r_after_apply.map(|r| {
                    rect(self.expand_local_rect_xy(r, kr * (2 * rem + 1), kr * (2 * rem + 2)))
                }),
            );
            self.encode_pass(
                encoder,
                start + CAPTURE_DIVIDE_V_PASS,
                r_after_apply.map(|r| rect(self.expand_local_rect(r, kr * (2 * rem + 1)))),
            );
            self.encode_pass(
                encoder,
                start + CAPTURE_MULTIPLY_H_PASS,
                r_after_apply.map(|r| {
                    rect(self.expand_local_rect_xy(r, kr * (2 * rem), kr * (2 * rem + 1)))
                }),
            );
            self.encode_pass(
                encoder,
                start + CAPTURE_MULTIPLY_V_PASS,
                r_after_apply.map(|r| rect(self.expand_local_rect(r, kr * (2 * rem)))),
            );
        }
        let apply_rect = needed_after_deconv.map(rect);
        for pass_index in
            (start + CAPTURE_APPLY_PASS)..(start + CAPTURE_DECONVOLUTION_ENTRIES.len())
        {
            self.encode_pass(encoder, pass_index, apply_rect);
        }
    }

    /// Filters the scene's colour noise in place when Color denoise is on,
    /// dispatching only the scales enabled by `DenoiseQuality`:
    /// - Fast: scale 1 (`scene -> tex1`) plus scale 32's no-op copy (`tex1 -> scene`).
    /// - Balanced: scales 1, 2, 4, and scale 8 bound directly back to `scene`
    ///   (skipping the disabled scales 16 and 32 completely).
    /// - High: all 6 scales.
    fn encode_color_denoise(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        needed_after_cd: Option<[u32; 4]>,
    ) {
        if params.camera.chroma_denoise <= 1e-6 {
            return;
        }
        let start = self.indices.color_denoise_start_index;
        let quality = denoise_quality_from_uniform(params.camera.noise_options[2]);
        let active = color_denoise_active_scales(quality);
        // Output of scale `scale` must cover the cumulative reach of all later
        // active scales (`COLOR_DENOISE_SCALE_REACH[scale + 1..active]`).
        let rect_after_scale = |scale: usize| {
            needed_after_cd.map(|r| {
                let pad: u32 = COLOR_DENOISE_SCALE_REACH[scale + 1..active].iter().sum();
                self.dispatch_bands.rect_for(
                    self.expand_local_rect(r, pad),
                    self.width,
                    self.height,
                )
            })
        };
        match quality {
            DenoiseQuality::Fast => {
                let region = rect_after_scale(0);
                self.encode_pass(encoder, start, region);
                self.encode_pass(encoder, start + 5, region);
            }
            DenoiseQuality::Balanced => {
                for scale in 0..3 {
                    self.encode_pass(encoder, start + scale, rect_after_scale(scale));
                }
                self.encode_bound_pass(
                    encoder,
                    &self.color_denoise_scale_8_to_scene_pass,
                    "color_denoise_scale_8",
                    rect_after_scale(3),
                );
            }
            DenoiseQuality::High => {
                for scale in 0..COLOR_DENOISE_SCALE_REACH.len() {
                    self.encode_pass(encoder, start + scale, rect_after_scale(scale));
                }
            }
        }
    }

    /// Encodes the output stage from `start` ([`OutputStart`]): the parts
    /// before it are left as the last render made them. Returns where each
    /// part's input is afterwards.
    fn encode_output_stage(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        start: OutputStart,
        bounds: Option<ExportOutputBounds>,
    ) -> OutputTextures {
        self.output_revision
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let lights = match bounds {
            // An effect of the Scene part would read them further out.
            Some(bounds) if scene_part_lights(params) == LightRead::Nothing => bounds.lights,
            _ => LightRead::Image,
        };
        self.ensure_output_inputs(encoder, params, lights);
        let textures = match start {
            OutputStart::View {
                input_in_tex2,
                creative_input_in_tex2,
            } => OutputTextures {
                creative_input_in_tex2,
                view_input_in_tex2: input_in_tex2,
            },
            OutputStart::Scene | OutputStart::Creative { .. } => {
                if params.needs_scene_emission() {
                    // Rebuilt for every render that reaches the Creative part:
                    // it follows the emitters' settings and masks, which change
                    // without a new tone result.
                    let start = self.indices.scene_emission_pass_index;
                    self.encode_pass_range(encoder, start, start + SCENE_EMISSION_PASSES);
                }
                let (creative_input_in_tex2, styled_glow_fresh) = match start {
                    OutputStart::Creative {
                        input_in_tex2,
                        styled_glow_fresh,
                    } => (input_in_tex2, styled_glow_fresh),
                    _ => (
                        self.encode_creative_input(
                            encoder,
                            params,
                            bounds.map(|b| b.input).unwrap_or_default(),
                        ),
                        false,
                    ),
                };
                self.encode_creative_part(
                    encoder,
                    params,
                    creative_input_in_tex2,
                    styled_glow_fresh,
                    bounds.map(|b| b.creative),
                )
            }
        };
        self.output_image_in_tex2
            .store(textures.view_input_in_tex2, Ordering::Release);
        self.encode_render_pass(encoder, textures.view_input_in_tex2, bounds.map(|b| b.view));
        textures
    }

    /// The Creative part of the output stage from the creative input, in the
    /// second work texture when `creative_input_in_tex2`: the Glow passes,
    /// Pixelate's blocks and the creative pass. Each pass
    /// that transforms the image reads it from one work texture and writes
    /// the other; the Glow passes write the other and display_linear.
    fn encode_creative_part(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        creative_input_in_tex2: bool,
        styled_glow_fresh: bool,
        creative_rect: Option<DispatchRect>,
    ) -> OutputTextures {
        let mut image_in_tex2 = creative_input_in_tex2;
        if params.needs_intermediate_adjustment_passes() {
            if params.styled_glow_slots() > 0 && !styled_glow_fresh {
                self.encode_styled_glow(encoder, params, image_in_tex2);
            }
            if params.needs_glow_passes() {
                if image_in_tex2 {
                    for (index, pass) in self.post_blur_glow_passes.iter().enumerate() {
                        self.encode_bound_pass(
                            encoder,
                            pass,
                            &format!("post-Blur Glow pass {}", index + 1),
                            None,
                        );
                    }
                } else {
                    self.encode_pass(encoder, self.indices.glow_prepare_pass_index, None);
                    self.encode_pass_range(
                        encoder,
                        self.indices.glow_blur_start_index,
                        self.indices.glow_blur_end_index,
                    );
                }
            }
            if params.needs_pixelate_block_pass() {
                if image_in_tex2 {
                    self.encode_bound_pass(
                        encoder,
                        &self.post_blur_pixelate_blocks_pass,
                        "post-Blur Pixelate block pass",
                        None,
                    );
                } else {
                    self.encode_pass(encoder, self.indices.pixelate_blocks_pass_index, None);
                }
            }
            if params.needs_creative_pass() {
                // It writes the other work texture, so the creative input stays.
                self.encode_effects_pass(
                    encoder,
                    self.indices.adjustment_creative_pass_index,
                    &mut image_in_tex2,
                    creative_rect,
                );
            }
        }
        OutputTextures {
            creative_input_in_tex2,
            view_input_in_tex2: image_in_tex2,
        }
    }

    /// The full-image maps and the scene bake the output stage reads, its
    /// lights where `lights` says.
    fn ensure_output_inputs(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        lights: LightRead,
    ) {
        for map in FullImageMap::ALL {
            if params.needs_full_image_map(map) {
                self.ensure_full_image_map(encoder, map);
            }
        }
        self.ensure_scene_bake(encoder, params, lights);
    }

    /// The output stage up to the creative pass's input: the scene
    /// adjustments, and with intermediate passes the scene effects and the
    /// blurs. Returns whether the image ends in the second work
    /// texture rather than the first.
    fn encode_creative_input(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        bounds: CreativeInputBounds,
    ) -> bool {
        let mut image_in_tex2 = self.encode_scene_adjustments(encoder, params, bounds.scene);
        if !params.needs_intermediate_adjustment_passes() {
            return image_in_tex2;
        }
        if params.needs_blur_passes() {
            self.encode_blur_stage_input(encoder, image_in_tex2);
            if params.defocus_slots() > 0 {
                self.encode_defocus(encoder, params);
            }
            let start = self.indices.mask_blur_start_index;
            let end = if params.needs_progressive_blur_passes() {
                self.indices.mask_blur_end_index
            } else {
                start + 1
            };
            for index in start..end {
                self.encode_pass(encoder, index, bounds.blur);
            }
            image_in_tex2 = true;
        }
        image_in_tex2
    }

    /// The creative pass's input of `params`, the same for every tile of an
    /// export.
    pub(crate) fn creative_input_image(&self, params: &GpuParams) -> TileImage {
        TileImage::CreativeInput {
            in_tex2: self.creative_input_in_tex2(params),
        }
    }

    /// What [`Self::encode_creative_input`] returns for `params`.
    fn creative_input_in_tex2(&self, params: &GpuParams) -> bool {
        let blurred = params.needs_intermediate_adjustment_passes() && params.needs_blur_passes();
        blurred || self.indices.visit_scene_adjustments(params, |_| {})
    }

    fn encode_scene_adjustments(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        bounds: SceneAdjustmentBounds,
    ) -> bool {
        let denoise_levels = params.mask_denoise_levels();
        self.indices.visit_scene_adjustments(params, |index| {
            if index == self.indices.adjustment_prepare_pass_index && denoise_levels > 0 {
                let pass = &self.passes[index];
                self.dispatch_program(
                    encoder,
                    pass,
                    &pass.pipeline.entry,
                    &self
                        .effect_inputs
                        .bind_group(InputBoundPass::ScenePreparationDenoised),
                    bounds.prepare,
                );
                return;
            }
            let denoise_level = index
                .checked_sub(self.indices.mask_denoise_start_index)
                .filter(|pass| *pass < MASK_DENOISE_ENTRIES.len())
                .map(|pass| pass % MASK_DENOISE_LEVELS);
            let rect = if let Some(level) = denoise_level {
                bounds.mask_denoise[level]
            } else if index == self.indices.adjustment_prepare_pass_index {
                bounds.prepare
            } else if index == self.indices.adjustment_tone_pass_index
                || index == self.indices.adjustment_local_tone_pass_index
            {
                bounds.tone
            } else {
                None
            };
            self.encode_pass(encoder, index, rect);
        })
    }

    /// The tone guide's cells and their blur, without the statistics, over
    /// `region` of its texels.
    fn encode_tone_guide(&self, encoder: &mut WorkEncoder<'_>, region: Option<DispatchRect>) {
        for index in self.indices.tone_prepare_pass_index..self.indices.tone_reduce_pass_index {
            self.encode_pass(encoder, index, region);
        }
    }

    /// Puts the image in the first work texture, where the first Blur stage
    /// and Lens Blur's passes read it.
    fn encode_blur_stage_input(&self, encoder: &mut WorkEncoder<'_>, image_in_tex2: bool) {
        if image_in_tex2 {
            self.encode_pass(
                encoder,
                self.indices.adjustment_effects_copy_pass_index,
                None,
            );
        }
    }

    /// Encodes the display transform from the work texture holding the image.
    fn encode_render_pass(
        &self,
        encoder: &mut WorkEncoder<'_>,
        image_in_tex2: bool,
        region: Option<DispatchRect>,
    ) {
        if image_in_tex2 {
            self.encode_pass(encoder, self.indices.adjustment_render_pass_index, region);
        } else {
            self.encode_bound_pass(
                encoder,
                &self.post_blur_render_pass,
                "post-Blur render pass",
                region,
            );
        }
    }

    /// Encodes the pass of effects at `index` from the work texture holding the
    /// image into the other.
    fn encode_effects_pass(
        &self,
        encoder: &mut WorkEncoder<'_>,
        index: usize,
        image_in_tex2: &mut bool,
        region: Option<DispatchRect>,
    ) {
        let pass = &self.passes[index];
        let input = if *image_in_tex2 {
            InputBoundPass::EffectsFromTex2
        } else {
            InputBoundPass::EffectsFromTex1
        };
        self.dispatch_program(
            encoder,
            pass,
            &pass.pipeline.entry,
            &self.effect_inputs.bind_group(input),
            region,
        );
        *image_in_tex2 = !*image_in_tex2;
    }

    fn encode_pass(
        &self,
        encoder: &mut WorkEncoder<'_>,
        index: usize,
        region: Option<DispatchRect>,
    ) {
        let pass = &self.passes[index];
        self.encode_bound_pass(encoder, pass, &pass.pipeline.entry, region);
    }

    fn encode_bound_pass(
        &self,
        encoder: &mut WorkEncoder<'_>,
        pass_record: &Pass,
        label: &str,
        region: Option<DispatchRect>,
    ) {
        let bind_group = self.pass_bind_group(pass_record);
        self.dispatch_program(encoder, pass_record, label, &bind_group, region);
    }

    /// Encodes `pass` over `bind_group` with the program for the effects
    /// last uploaded ([`Self::effect_program`]).
    fn dispatch_program(
        &self,
        encoder: &mut WorkEncoder<'_>,
        pass: &Pass,
        label: &str,
        bind_group: &wgpu::BindGroup,
        region: Option<DispatchRect>,
    ) {
        if let Some(demands) = encoder.program_demands() {
            demands.extend(ProgramDemand::effects(
                &pass.pipeline,
                self.uploaded_effect_set(),
                self.effect_readiness_of(pass),
            ));
            return;
        }
        let effect_program = self.effect_program(pass);
        // Each program has its own cost: 1 + the effects it holds, 0 for the
        // program with every effect.
        let variant = effect_program
            .as_ref()
            .map_or(0, |(_, held)| 1 + u64::from(held.bits()));
        self.dispatch_pass(
            encoder,
            DispatchCall {
                label,
                pipeline: effect_program
                    .as_ref()
                    .map_or_else(|| pass.pipeline.get(), |(program, _)| program),
                bind_group,
                workgroups: pass.workgroups,
                work: pass.pipeline.work,
                variant,
                region,
            },
        );
    }

    /// Encodes one pass of this pipeline: `bind_group` in group 0, the
    /// scene-tone uniforms with the dispatch band in 1, the effects uniforms
    /// in 2.
    fn dispatch_pass(&self, encoder: &mut WorkEncoder<'_>, call: DispatchCall<'_>) {
        encoder.dispatch(PassDispatch {
            label: call.label,
            pipeline: call.pipeline,
            bind_groups: &[
                call.bind_group,
                &self.scene_tone_bind_group,
                &self.effects_bind_group,
            ],
            workgroups: call.workgroups,
            bands: &self.dispatch_bands,
            region: call.region,
            work: call.work,
            variant: call.variant,
        });
    }

    /// Converts global bounds `[x0, y0, x1, y1]` to a clamped tile-local
    /// `[x, y, width, height]` rectangle.
    fn local_rect_from_global(
        &self,
        params: &GpuParams,
        [gx0, gy0, gx1, gy1]: [u32; 4],
    ) -> Option<[u32; 4]> {
        let ox = i64::from(params.camera.tile_origin_x);
        let oy = i64::from(params.camera.tile_origin_y);
        let x0 = (i64::from(gx0) - ox).clamp(0, i64::from(self.width)) as u32;
        let y0 = (i64::from(gy0) - oy).clamp(0, i64::from(self.height)) as u32;
        let x1 = (i64::from(gx1) - ox).clamp(0, i64::from(self.width)) as u32;
        let y1 = (i64::from(gy1) - oy).clamp(0, i64::from(self.height)) as u32;
        (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
    }

    fn expand_local_rect(&self, rect: [u32; 4], pad: u32) -> [u32; 4] {
        self.expand_local_rect_xy(rect, pad, pad)
    }

    fn expand_local_rect_xy(&self, [rx, ry, rw, rh]: [u32; 4], pad_x: u32, pad_y: u32) -> [u32; 4] {
        let x0 = rx.saturating_sub(pad_x).min(self.width);
        let y0 = ry.saturating_sub(pad_y).min(self.height);
        let x1 = rx.saturating_add(rw).saturating_add(pad_x).min(self.width);
        let y1 = ry.saturating_add(rh).saturating_add(pad_y).min(self.height);
        [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
    }

    fn raw_rect_before_capture_deconvolution(
        &self,
        params: &GpuParams,
        needed_after: [u32; 4],
    ) -> [u32; 4] {
        let iterations = params.capture_iterations();
        if iterations == 0 {
            return needed_after;
        }
        let kr = capture_kernel_radius(params.camera.capture_sharpening[0]);
        let mask_pad = if params.camera.capture_sharpening[2] > 1e-6 {
            CAPTURE_EDGE_MASK_REACH
        } else {
            0
        };
        let total =
            mask_pad + 2 * kr * iterations + CAPTURE_MASK_BLUR_REACH + CAPTURE_PREPARE_REACH;
        self.expand_local_rect(needed_after, total)
    }

    fn raw_rect_before_color_denoise(
        &self,
        params: &GpuParams,
        needed_after: [u32; 4],
    ) -> [u32; 4] {
        if params.camera.chroma_denoise <= 1e-6 {
            return needed_after;
        }
        let quality = denoise_quality_from_uniform(params.camera.noise_options[2]);
        self.expand_local_rect(needed_after, color_denoise_support(quality))
    }

    /// The part of the scene tone passes' result that `needed` pixels of the
    /// creative pass's input read, or `None` for all of it: the scene effects
    /// pass (its detail pyramid) and Lens Blur (its fill pyramid) run over the
    /// whole tile. `needed` holds the reach of the Blur stages around what is
    /// read of them, as [`DefocusRead`] gives it.
    fn scene_tone_rect(&self, params: &GpuParams, needed: [u32; 4]) -> Option<[u32; 4]> {
        if params.needs_scene_effects_pass() || params.defocus_slots() > 0 {
            return None;
        }
        // The focus blurs of the first Blur stage read its input around them.
        let focus = params
            .mask_slots()
            .iter()
            .filter_map(MaskData::active_effect)
            .map(|effect| match effect.reach() {
                EffectReach::FocusBlur(pixels) => pixels,
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        Some(self.expand_local_rect(needed, focus))
    }

    /// What the scene tone passes and the tone guide cover so that `tone`
    /// (tile-local pixels) of the scene tone passes' result is rendered.
    fn scene_adjustment_bounds(&self, tone: [u32; 4]) -> SceneAdjustmentBounds {
        let rect = |r: [u32; 4]| Some(self.dispatch_bands.rect_for(r, self.width, self.height));
        // The guide's texels are cells of a grid over the full image, which a
        // tile's first pixel may cut; one cell more on each side covers it.
        let cell = TONE_GUIDE_CELL_SIZE;
        let [x, y, width, height] =
            self.expand_local_rect(tone, TONE_GUIDE_SUPPORT + TONE_GUIDE_CELL_SIZE);
        let [first_x, first_y] = [x / cell, y / cell];
        let guide = [
            first_x,
            first_y,
            (x + width).div_ceil(cell) + 1 - first_x,
            (y + height).div_ceil(cell) + 1 - first_y,
        ];
        let prepare = self.expand_local_rect(tone, CAPTURE_SHARPEN_SUPPORT);
        SceneAdjustmentBounds {
            guide: Some(self.dispatch_bands.rect_for(
                guide,
                self.width.div_ceil(cell) + 1,
                self.height.div_ceil(cell) + 1,
            )),
            prepare: rect(prepare),
            tone: rect(tone),
            mask_denoise: std::array::from_fn(|level| {
                let later: u32 = MASK_DENOISE_LEVEL_REACH[level + 1..].iter().sum();
                rect(self.expand_local_rect(prepare, HAZE_GUIDE_SUPPORT + later))
            }),
        }
    }

    /// What the passes up to the creative pass's input cover in a render that
    /// reads `read` of the first Blur stage's result, and without one of the
    /// scene tone passes'.
    fn creative_input_bounds(&self, params: &GpuParams, read: DefocusRead) -> CreativeInputBounds {
        let Some(needed) = read.rect() else {
            return CreativeInputBounds::default();
        };
        CreativeInputBounds {
            scene: self
                .scene_tone_rect(params, needed)
                .map(|tone| self.scene_adjustment_bounds(tone))
                .unwrap_or_default(),
            blur: Some(
                self.dispatch_bands
                    .rect_for(needed, self.width, self.height),
            ),
        }
    }

    /// Tile-local `scene_texture` rect needed to render export `region` when
    /// the tone guide is skipped (no-tone-prepass export).
    pub(super) fn export_raw_needed_scene(
        &self,
        params: &GpuParams,
        region: crate::pipeline::NativeRect,
    ) -> Option<[u32; 4]> {
        if params.needs_export_tone_prepass() {
            return None;
        }
        let needed = DefocusRead::for_export_region(params, region).rect()?;
        let tone = self.scene_tone_rect(params, needed)?;
        let haze_pad = if params.needs_haze() {
            HAZE_GUIDE_SUPPORT
        } else {
            0
        };
        let denoise_pad = if params.mask_denoise_levels() > 0 {
            MASK_DENOISE_SUPPORT
        } else {
            0
        };
        Some(self.expand_local_rect(tone, CAPTURE_SHARPEN_SUPPORT + haze_pad + denoise_pad))
    }

    /// What the Creative and View parts of an export tile read around the
    /// pixels it returns.
    pub(super) fn creative_input_reads(params: &GpuParams) -> CreativeInputReads {
        CreativeInputReads {
            image: if params.renders_whole_image() {
                u32::MAX
            } else {
                creative_input_reach(params)
            },
            // The depth effects read the unedited scene at the pixel they
            // render (`scene_unedited_at` in scene/geometry.wgsl), and the
            // scene emission passes run over the whole tile.
            scene: if params.needs_scene_emission() {
                u32::MAX
            } else {
                COLOR_MIXER_SUPPORT
            },
        }
    }

    /// What the output stage covers to render `local_part`, for which it reads
    /// `read` of the creative pass's input.
    fn export_output_bounds(
        &self,
        params: &GpuParams,
        local_part: [u32; 4],
        read: DefocusRead,
    ) -> ExportOutputBounds {
        let rect = |r| self.dispatch_bands.rect_for(r, self.width, self.height);
        let creative = self.expand_local_rect(local_part, COLOR_MIXER_SUPPORT);
        ExportOutputBounds {
            lights: LightRead::Pixels(creative),
            view: rect(local_part),
            creative: rect(creative),
            input: self.creative_input_bounds(params, read),
        }
    }

    /// A stage's work, whose chunks go to `queue` as they close and the last
    /// one with `WorkEncoder::submit`.
    fn work<'a>(
        &'a self,
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        label: &'static str,
    ) -> WorkEncoder<'a> {
        let pacing = match self.paced_submissions.load(Ordering::Acquire) {
            false => Pacing::None,
            true if self.short_renders => Pacing::Chunks,
            true => Pacing::Bands,
        };
        // Previews are rendered while a control may be dragged; an export's
        // tiles are cut only as the driver and the UI's liveness require.
        let chunk = match self.processing_quality {
            ProcessingQuality::Preview if pacing != Pacing::None => PREVIEW_CHUNK_TARGET,
            ProcessingQuality::Preview | ProcessingQuality::High => CHUNK_TARGET,
        };
        WorkEncoder::new(
            device,
            queue,
            label,
            &self.pending_submissions,
            pacing,
            chunk,
        )
    }

    /// Makes this pipeline's stages wait for the GPU whenever a short piece of
    /// their work is outstanding (a thirtieth of a second for a preview, a
    /// tenth for an export's tiles), so that the UI's frames reach the GPU in
    /// between. For pipelines rendered on a worker thread; the UI thread must
    /// not wait.
    pub fn pace_submissions(&self, paced: bool) {
        self.paced_submissions.store(paced, Ordering::Release);
    }

    /// The program of `pass` that holds only the effects of the parameters
    /// last uploaded, for a pass that dispatches effects, with the effects it
    /// holds; `None` to encode the pass's own program, which holds every
    /// effect (`effect_programs`). Both compute the same image.
    fn effect_program(&self, pass: &Pass) -> Option<(wgpu::ComputePipeline, EffectSet)> {
        let effects = pass.pipeline.effects.as_ref()?;
        effects.program(self.uploaded_effect_set(), self.effect_readiness_of(pass))
    }

    /// The effects of the active slots of the parameters last uploaded.
    fn uploaded_effect_set(&self) -> EffectSet {
        EffectSet::from_bits(self.uploaded_effects.load(Ordering::Acquire))
    }

    /// Whether encoding `pass` waits for its effect set's program.
    fn effect_readiness_of(&self, pass: &Pass) -> Readiness {
        // The asynchronous path needs an already usable fallback. Compiling
        // every effect just to cover the first specialized compile has crashed
        // native drivers and blocks the preview longer than the smaller program.
        if pass.pipeline.compiled.get().is_some() {
            self.effect_readiness
        } else {
            Readiness::Wait
        }
    }

    fn pass_bind_group(&self, pass_record: &Pass) -> wgpu::BindGroup {
        match &pass_record.bindings {
            PassBindings::Fixed(bind_group) => bind_group.clone(),
            PassBindings::Inputs(pass) => self.effect_inputs.bind_group(*pass),
        }
    }

    fn encode_pass_range(&self, encoder: &mut WorkEncoder<'_>, start: usize, end: usize) {
        for index in start..end {
            self.encode_pass(encoder, index, None);
        }
    }
}
