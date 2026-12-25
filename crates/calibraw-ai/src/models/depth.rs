//! Scene depth (`SceneDepth`) from Depth Anything 3 Metric Large
//! (`DA3METRIC-LARGE`, Apache-2.0).
//!
//! One model predicts both canonical metric depth and sky at the chosen
//! quality's resolution (504 / 756 / 1008 px on the longer side), which gives:
//! - an exact pinhole [`SceneCamera`] directly from metric inverse depth,
//!   without any cross-model regression;
//! - camera-space surface normals of the depth
//!   ([`SceneNormals::of_inverse_depth`]);
//! - native-resolution 16-bit disparity and smooth sky probability without
//!   CPU upsampling or hard edge snapping, so the GPU scene bake
//!   (`bake_coverage.wgsl`) and photo-guided Depth Range masks refine edges
//!   smoothly at full photo resolution.

use super::masks::mask_model_retention;
use super::{fitted_input_size, normalized_rgb_input};
use crate::config::{MemoryClass, CAPABILITIES};
use crate::placement::{FallbackSession, SessionOptions};
use crate::registry::{AiModel, InputShape, ModelInfo};
use crate::slot::with_model_session;
use anyhow::{Context, Result};
use calibraw_core::pipeline::{DisparityMap, MaskImage, SceneCamera, SceneDepth, SceneNormals};
use image::{imageops::FilterType, ImageBuffer, Rgba};
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use std::path::Path;

const MIB: u64 = 1 << 20;

pub const MODEL: ModelInfo = AiModel::Depth.spec().info();
const INPUT_MULTIPLE: u32 = match MODEL.input {
    InputShape::Fitted { multiple, .. } => multiple,
    InputShape::Square { .. }
    | InputShape::Tiled { .. }
    | InputShape::Prompted { .. }
    | InputShape::Stretched { .. } => panic!("the depth model keeps the photo's aspect ratio"),
};

/// DA3Metric canonical focal scale (`depth_anything_3/utils/alignment.py`,
/// `apply_metric_scaling`, `scale_factor = 300.0`).
const DA3_METRIC_FOCAL_SCALE: f32 = 300.0;
/// Raw `sky` (`relu` output) ramp to sky probability [0, 1]. Upstream
/// `depth_anything_3/api.py` (`compute_sky_mask`) classifies `sky < 0.3` as
/// non-sky, so [0.30, 0.70] keeps non-sky surfaces (snow, bright rocks, walls)
/// cleanly at 0 and transitions smoothly into confirmed sky (median 0.83–1.03).
const SKY_RAW_LOW: f32 = 0.30;
const SKY_RAW_HIGH: f32 = 0.70;
/// Share of non-sky surface samples beyond each anchor so stray outliers do
/// not set the scene's depth range.
const ANCHOR_TAIL: f64 = 0.005;
/// Fewest non-sky samples used to anchor the depth range before falling back
/// to all pixels (e.g. a photo of almost pure sky).
const MIN_SURFACE_SAMPLES: usize = 64;
/// Half the diagonal of the 35 mm frame, mm.
const FULL_FRAME_HALF_DIAGONAL: f32 = 21.633;
/// Default 35 mm-equivalent focal length when a photo carries no EXIF focal
/// length. Relative distance ratios (`frame_relief`, linear and control depth)
/// are invariant to focal length; only lateral unprojection uses it.
const DEFAULT_FOCAL_LENGTH_35MM: f32 = 35.0;

/// Which inference resolution DA3Metric-Large runs at. Serialized in the
/// performance settings; keep the names stable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneDepthQuality {
    /// 504 px on the longer side (~1.0 GiB CPU RAM, ~2.0 GiB GPU VRAM).
    #[default]
    Low,
    /// 756 px on the longer side (~1.2 GiB CPU RAM, ~2.6 GiB GPU VRAM).
    Medium,
    /// 1008 px on the longer side (~1.5 GiB CPU RAM, ~3.6 GiB GPU VRAM).
    High,
}

impl SceneDepthQuality {
    /// The qualities this device offers. All qualities share the same single
    /// DA3Metric-Large model file.
    pub const AVAILABLE: &'static [Self] = Self::available(CAPABILITIES.memory);

    const fn available(memory: MemoryClass) -> &'static [Self] {
        match memory {
            MemoryClass::Constrained => &[Self::Low, Self::Medium],
            MemoryClass::Standard => &[Self::Low, Self::Medium, Self::High],
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }

    /// Longer-edge inference size, a multiple of the 14-pixel ViT patch size.
    pub const fn edge(self) -> u32 {
        match self {
            Self::Low => 504,
            Self::Medium => 756,
            Self::High => 1008,
        }
    }

    /// Measured WebGPU peak memory at this quality's input size (RTX 4070 Ti,
    /// Vulkan, bucket cache: 1976 / 2522 / 3550 MiB, rounded up to 100 MiB).
    pub(crate) const fn gpu_memory_bytes(self) -> u64 {
        match self {
            Self::Low => 2000 * MIB,
            Self::Medium => 2600 * MIB,
            Self::High => 3600 * MIB,
        }
    }

    /// Total system-RAM peak on a shared-memory GPU (host-side fp16→fp32
    /// weight unfolding plus WebGPU buffers, both drawn from system RAM:
    /// measured 3862 MiB at 504 px on Intel Iris Xe WebGPU).
    pub(crate) const fn shared_memory_gpu_bytes(self) -> u64 {
        match self {
            Self::Low => 3800 * MIB,
            Self::Medium => 4600 * MIB,
            Self::High => 5600 * MIB,
        }
    }

    /// Measured CPU peak RAM above idle with unfolded float16 weights
    /// (1015 / 1213 / 1545 MiB, rounded up to 100 MiB).
    pub(crate) const fn cpu_memory_bytes(self) -> u64 {
        match self {
            Self::Low => 1100 * MIB,
            Self::Medium => 1300 * MIB,
            Self::High => 1600 * MIB,
        }
    }

    /// Session options for `AiModel::Depth` at this quality's resolution.
    pub(crate) const fn session_options(self) -> SessionOptions {
        AiModel::Depth
            .session_options()
            .with_gpu_memory(self.gpu_memory_bytes())
            .with_shared_memory_gpu_memory(self.shared_memory_gpu_bytes())
            .with_cpu_memory(self.cpu_memory_bytes())
    }
}

/// Whether the depth model is on disk, without hashing it
/// (`ModelSpec::is_present`).
pub fn depth_model_is_present(path: &Path) -> bool {
    AiModel::Depth.spec().is_present(path)
}

/// The depth result of `image`, the whole photo. `focal_length_35mm` is the
/// photo's 35 mm-equivalent focal length when known.
pub(super) fn scene_depth(
    model_path: &Path,
    quality: SceneDepthQuality,
    image: &ImageBuffer<Rgba<u8>, Vec<u8>>,
    focal_length_35mm: Option<f32>,
    check_cancelled: impl Fn() -> Result<()>,
) -> Result<SceneDepth> {
    let scene = with_depth_model(model_path, quality, |model| {
        raw_scene(model, quality, image)
    })?;
    check_cancelled()?;
    let depth = scene.depth(focal_length_35mm)?;
    check_cancelled()?;
    Ok(depth)
}

/// The sky of `image` at `quality`'s resolution, exactly as [`scene_depth`]
/// stores it ([`SceneDepth::sky`]), without the depth's own work.
pub(super) fn scene_sky(
    model: &mut FallbackSession,
    quality: SceneDepthQuality,
    image: &ImageBuffer<Rgba<u8>, Vec<u8>>,
) -> Result<MaskImage> {
    raw_scene(model, quality, image)?.sky()
}

/// Runs `run` with the model, loaded for `quality`, the largest size it runs
/// at.
pub(super) fn with_depth_model<T>(
    model_path: &Path,
    quality: SceneDepthQuality,
    run: impl FnOnce(&mut FallbackSession) -> Result<T>,
) -> Result<T> {
    with_model_session(
        AiModel::Depth,
        model_path,
        quality.session_options(),
        mask_model_retention(true),
        run,
    )
}

/// What the model predicts for a photo, by row at its input size.
pub(super) struct RawScene {
    width: u32,
    height: u32,
    /// Canonical metric depth.
    depth: Vec<f32>,
    /// Probability of sky, 0 to 1.
    sky: Vec<f32>,
    /// The photo's width and height.
    source: (u32, u32),
}

impl RawScene {
    /// The sky as [`SceneDepth::sky`] stores it.
    pub(super) fn sky(&self) -> Result<MaskImage> {
        let pixels = self
            .sky
            .iter()
            .map(|&s| (s.clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect();
        MaskImage::new(self.width, self.height, pixels).context("invalid sky mask")
    }

    /// The depth result of the photo, whose 35 mm-equivalent focal length is
    /// `focal_length_35mm` when known.
    pub(super) fn depth(&self, focal_length_35mm: Option<f32>) -> Result<SceneDepth> {
        let (width, height) = (self.width, self.height);
        let focal_35 = focal_length_35mm
            .filter(|focal| focal.is_finite() && *focal > 0.0)
            .unwrap_or(DEFAULT_FOCAL_LENGTH_35MM);
        let (source_width, source_height) = self.source;
        let focal_tan = FULL_FRAME_HALF_DIAGONAL * source_width.min(source_height) as f32
            / (source_width as f32).hypot(source_height as f32)
            / focal_35;
        let focal_px = width.min(height) as f32 / (2.0 * focal_tan);
        let metric_scale = focal_px / DA3_METRIC_FOCAL_SCALE;

        let z_m: Vec<f32> = self
            .depth
            .iter()
            .map(|&d| d.max(1e-4) * metric_scale)
            .collect();

        let (camera, inv_z_hi) = build_camera(&z_m, &self.sky, focal_tan)?;
        // DA3Metric's depth head predicts finite near-range depths on sky pixels,
        // which upstream `set_sky_regions_to_max_depth` replaces with the farthest
        // non-sky depth. Blend confirmed sky smoothly down to `far_anchor` while
        // leaving non-sky (`sky == 0`) completely untouched.
        let far_anchor = camera.anchors[1];
        let disp_values: Vec<u16> = z_m
            .iter()
            .zip(&self.sky)
            .map(|(&z, &s)| {
                let inv = ((1.0 / z) / inv_z_hi).clamp(0.0, 1.0);
                let adjusted = inv + (inv.min(far_anchor) - inv) * s;
                DisparityMap::encode(adjusted)
            })
            .collect();
        let disparity =
            DisparityMap::new(width, height, disp_values).context("invalid disparity")?;

        // From the model's own depth: the 16-bit disparity is coarse far away.
        let inverse_depth: Vec<f32> = z_m.iter().map(|z| z.recip()).collect();
        let normals =
            SceneNormals::of_inverse_depth(&inverse_depth, &self.sky, width, height, focal_tan)
                .context("the depth result has no normals")?;

        SceneDepth::new(disparity, self.sky()?, normals, camera)
            .context("the depth result has no valid camera")
    }
}

pub(super) fn raw_scene(
    model: &mut FallbackSession,
    quality: SceneDepthQuality,
    image: &ImageBuffer<Rgba<u8>, Vec<u8>>,
) -> Result<RawScene> {
    let (source_width, source_height) = image.dimensions();
    anyhow::ensure!(
        source_width > 0 && source_height > 0,
        "empty depth-mask input"
    );
    let (width, height) =
        fitted_input_size(quality.edge(), INPUT_MULTIPLE, source_width, source_height);
    let coarse_rgb = image::imageops::resize(image, width, height, FilterType::Lanczos3);
    let (depth, raw_sky) = infer_da3(model, quality, &coarse_rgb, source_width, source_height)?;
    let sky = raw_sky
        .iter()
        .map(|&s| ((s - SKY_RAW_LOW) / (SKY_RAW_HIGH - SKY_RAW_LOW)).clamp(0.0, 1.0))
        .collect();
    Ok(RawScene {
        width,
        height,
        depth,
        sky,
        source: (source_width, source_height),
    })
}

/// Runs `DA3METRIC-LARGE` on `resized` and returns raw `predicted_depth` and
/// `sky` at `(input_width, input_height)`.
fn infer_da3(
    model: &mut FallbackSession,
    quality: SceneDepthQuality,
    resized: &ImageBuffer<Rgba<u8>, Vec<u8>>,
    source_width: u32,
    source_height: u32,
) -> Result<(Vec<f32>, Vec<f32>)> {
    let (input_width, input_height) = resized.dimensions();
    let pixels = normalized_rgb_input(resized)?;
    let input = Tensor::from_array((
        [1usize, 3, input_height as usize, input_width as usize],
        pixels,
    ))
    .context("create depth input tensor")?;
    let started = std::time::Instant::now();
    let (depth, sky) = model.run_with_fallback("depth ONNX inference", |ort_session, _| {
        let outputs = ort_session
            .run(ort::inputs!["pixel_values" => &input])
            .context("run depth inference")?;
        let (depth_shape, depth_values) = outputs
            .get("predicted_depth")
            .context("depth model returned no predicted_depth output")?
            .try_extract_tensor::<f32>()
            .context("read predicted_depth tensor")?;
        let (sky_shape, sky_values) = outputs
            .get("sky")
            .context("depth model returned no sky output")?
            .try_extract_tensor::<f32>()
            .context("read sky tensor")?;
        Ok(validate_outputs(
            depth_shape,
            depth_values,
            sky_shape,
            sky_values,
            input_width,
            input_height,
        )
        .map(|()| (depth_values.to_vec(), sky_values.to_vec())))
    })??;
    calibraw_core::diagnostics::record(format!(
        "AI {} ({}): {source_width}x{source_height} source, {input_width}x{input_height} depth in {:.3}s",
        MODEL.name,
        quality.label(),
        started.elapsed().as_secs_f64()
    ));
    Ok((depth, sky))
}

fn validate_outputs(
    depth_shape: &[i64],
    depth_values: &[f32],
    sky_shape: &[i64],
    sky_values: &[f32],
    input_width: u32,
    input_height: u32,
) -> Result<()> {
    let expected = [1, i64::from(input_height), i64::from(input_width)];
    anyhow::ensure!(
        depth_shape == expected && sky_shape == expected,
        "depth outputs {depth_shape:?} and {sky_shape:?} do not match the {input_width}x{input_height} input"
    );
    let count = (input_width as usize) * (input_height as usize);
    anyhow::ensure!(
        depth_values.len() == count && sky_values.len() == count,
        "depth output size does not match its shape"
    );
    anyhow::ensure!(
        depth_values.iter().all(|v| v.is_finite() && *v > 0.0),
        "depth output contains non-finite or non-positive depth values"
    );
    anyhow::ensure!(
        sky_values.iter().all(|v| v.is_finite()),
        "depth sky output contains non-finite values"
    );
    Ok(())
}

/// Builds the exact analytical [`SceneCamera`] directly from metric depths
/// `z_m` and returns `(camera, inv_z_hi)` where normalized disparity is
/// `(1 / z_m) / inv_z_hi` so `D(i) = 1 / (inv_z_hi * i) == z_m`.
fn build_camera(z_m: &[f32], sky: &[f32], focal_tan: f32) -> Result<(SceneCamera, f32)> {
    let mut inv_surface: Vec<f64> = z_m
        .iter()
        .zip(sky)
        .filter_map(|(&z, &s)| (s < 0.5 && z.is_finite() && z > 0.0).then_some(1.0 / f64::from(z)))
        .collect();
    if inv_surface.len() < MIN_SURFACE_SAMPLES {
        inv_surface = z_m
            .iter()
            .filter_map(|&z| (z.is_finite() && z > 0.0).then_some(1.0 / f64::from(z)))
            .collect();
    }
    anyhow::ensure!(
        !inv_surface.is_empty(),
        "depth model produced no valid surface depths"
    );
    let inv_max = inv_surface.iter().copied().fold(0.0_f64, f64::max);
    let inv_far = quantile(&mut inv_surface, ANCHOR_TAIL);
    let inv_near = quantile(&mut inv_surface, 1.0 - ANCHOR_TAIL);
    anyhow::ensure!(
        inv_far.is_finite() && inv_near.is_finite() && inv_far > 0.0,
        "depth model produced invalid depth anchors"
    );
    // Guard flat scenes so `anchors[0] > anchors[1]` and `frame_relief > 0`.
    let inv_near = if inv_near <= inv_far * (1.0 + 1e-4) {
        inv_far * 1.01
    } else {
        inv_near
    };
    let inv_hi = inv_max.min(inv_near * 1.5).max(inv_near * 1.02);
    let near = (inv_near / inv_hi) as f32;
    let far = (inv_far / inv_hi) as f32;
    let frame_relief = ((inv_near / inv_far) - 1.0).max(1e-3) as f32;
    let camera = SceneCamera {
        focal_tan,
        fit: [inv_hi as f32, 0.0],
        anchors: [near, far],
        frame_relief,
    };
    anyhow::ensure!(camera.is_valid(), "derived scene camera is invalid");
    Ok((camera, inv_hi as f32))
}

fn quantile(values: &mut [f64], share: f64) -> f64 {
    let index = ((values.len() - 1) as f64 * share).round() as usize;
    *values.select_nth_unstable_by(index, f64::total_cmp).1
}
