//! Scene depth (`SceneDepth`) from Depth Anything 3 Metric Large
//! (`DA3METRIC-LARGE`, Apache-2.0).
//!
//! One model predicts both canonical metric depth and sky at the chosen
//! quality's resolution (504 / 756 / 1008 px on the longer side), which gives:
//! - an exact pinhole [`SceneCamera`] directly from metric inverse depth,
//!   without any cross-model regression;
//! - clean camera-space 3D surface normals derived from edge-preserving
//!   log-depth filtering and discontinuity-aware 3D tangents, stored in
//!   octahedral encoding (`SceneNormals::new_octahedral`, Cigolle et al. 2014);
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
use rayon::prelude::*;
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
/// Log-depth range sigma for smooth discontinuity-aware 3D tangent weighting
/// (~2.5% step: continuous surfaces average both sides as a central
/// difference while depth jumps smoothly fall back to the continuous side).
const NORMAL_TANGENT_SIGMA: f32 = 0.025;
/// Range sigma in log-depth for the pre-normal bilateral filter (~3.5% step).
const NORMAL_BILATERAL_SIGMA_R: f32 = 0.035;
/// Range sigma in log-depth for the joint bilateral normal filter (~2% step),
/// preventing normals on opposite sides of a silhouette from blending together.
const NORMAL_FILTER_SIGMA_Z: f32 = 0.02;
/// Passes of the joint bilateral normal filter (Tomasi & Manduchi 1998;
/// Jones, Durand & Zwicker 2003). Two passes suppress ViT patch-grid ripples
/// on flat and gently curved faces while keeping sharp corners and silhouettes.
const NORMAL_FILTER_PASSES: usize = 2;
/// Exponent on `max(dot(n, n_j), 0)` in the joint bilateral normal filter so
/// faces meeting at a sharp corner stay distinct.
const NORMAL_FILTER_DOT_POWER: u32 = 4;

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
    let (width, height) = image.dimensions();
    let RawScene {
        width: input_width,
        height: input_height,
        depth: raw_depth,
        sky: sky_coarse,
    } = with_depth_model(model_path, quality, |model| {
        raw_scene(model, quality, image)
    })?;
    check_cancelled()?;

    let focal_35 = focal_length_35mm
        .filter(|focal| focal.is_finite() && *focal > 0.0)
        .unwrap_or(DEFAULT_FOCAL_LENGTH_35MM);
    let focal_tan = FULL_FRAME_HALF_DIAGONAL * width.min(height) as f32
        / (width as f32).hypot(height as f32)
        / focal_35;
    let focal_px = input_width.min(input_height) as f32 / (2.0 * focal_tan);
    let metric_scale = focal_px / DA3_METRIC_FOCAL_SCALE;

    let z_m: Vec<f32> = raw_depth
        .iter()
        .map(|&d| d.max(1e-4) * metric_scale)
        .collect();

    let (camera, inv_z_hi) = build_camera(&z_m, &sky_coarse, focal_tan)?;
    // DA3Metric's depth head predicts finite near-range depths on sky pixels,
    // which upstream `set_sky_regions_to_max_depth` replaces with the farthest
    // non-sky depth. Blend confirmed sky smoothly down to `far_anchor` while
    // leaving non-sky (`sky == 0`) completely untouched.
    let far_anchor = camera.anchors[1];
    let disp_values: Vec<u16> = z_m
        .iter()
        .zip(&sky_coarse)
        .map(|(&z, &s)| {
            let inv = ((1.0 / z) / inv_z_hi).clamp(0.0, 1.0);
            let adjusted = inv + (inv.min(far_anchor) - inv) * s;
            DisparityMap::encode(adjusted)
        })
        .collect();
    let disparity =
        DisparityMap::new(input_width, input_height, disp_values).context("invalid disparity")?;

    let sky = sky_image(&sky_coarse, input_width, input_height)?;

    let normals = derive_normals(
        &z_m,
        &sky_coarse,
        input_width,
        input_height,
        focal_px,
        quality,
    )?;
    check_cancelled()?;

    SceneDepth::new(disparity, sky, normals, camera).context("the depth result has no valid camera")
}

/// The sky of `image` at `quality`'s resolution, exactly as [`scene_depth`]
/// stores it ([`SceneDepth::sky`]), without the depth's own work.
pub(super) fn scene_sky(
    model: &mut FallbackSession,
    quality: SceneDepthQuality,
    image: &ImageBuffer<Rgba<u8>, Vec<u8>>,
) -> Result<MaskImage> {
    let scene = raw_scene(model, quality, image)?;
    sky_image(&scene.sky, scene.width, scene.height)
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
struct RawScene {
    width: u32,
    height: u32,
    /// Canonical metric depth.
    depth: Vec<f32>,
    /// Probability of sky, 0 to 1.
    sky: Vec<f32>,
}

fn raw_scene(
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
    })
}

/// The stored sky of probabilities `sky`.
fn sky_image(sky: &[f32], width: u32, height: u32) -> Result<MaskImage> {
    let pixels = sky
        .iter()
        .map(|&s| (s.clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect();
    MaskImage::new(width, height, pixels).context("invalid sky mask")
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

/// Derives smooth, discontinuity-clean 3D unit normals from metric depth `z_m`
/// and stores them in octahedral encoding (`SceneNormals::new_octahedral`).
fn derive_normals(
    z_m: &[f32],
    sky: &[f32],
    width: u32,
    height: u32,
    focal_px: f32,
    quality: SceneDepthQuality,
) -> Result<SceneNormals> {
    let w = width as usize;
    let h = height as usize;
    let log_z: Vec<f32> = z_m.iter().map(|&z| z.ln()).collect();

    // Edge-preserving bilateral filter on log-depth suppresses ViT patch-grid
    // micro-ripples on flat surfaces while keeping silhouettes sharp.
    let radius: isize = if quality == SceneDepthQuality::High {
        3
    } else {
        2
    };
    let sigma_s = 0.75 * radius as f32;
    let inv_2sigma_s2 = 1.0 / (2.0 * sigma_s * sigma_s);
    let inv_2sigma_r2 = 1.0 / (2.0 * NORMAL_BILATERAL_SIGMA_R * NORMAL_BILATERAL_SIGMA_R);

    let mut smooth_z = vec![0.0f32; w * h];
    smooth_z.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, out) in row.iter_mut().enumerate() {
            let idx = y * w + x;
            if sky[idx] >= 1.0 {
                *out = z_m[idx];
                continue;
            }
            let center = log_z[idx];
            let mut sum_w = 0.0f32;
            let mut sum_v = 0.0f32;
            for dy in -radius..=radius {
                let ny = (y as isize + dy).clamp(0, (h - 1) as isize) as usize;
                for dx in -radius..=radius {
                    let nx = (x as isize + dx).clamp(0, (w - 1) as isize) as usize;
                    let nidx = ny * w + nx;
                    let non_sky = (1.0 - sky[nidx]).clamp(0.0, 1.0);
                    if non_sky <= 0.0 {
                        continue;
                    }
                    let diff = log_z[nidx] - center;
                    let w_s = (-((dx * dx + dy * dy) as f32) * inv_2sigma_s2).exp();
                    let w_r = (-(diff * diff) * inv_2sigma_r2).exp();
                    let weight = non_sky * w_s * w_r;
                    sum_w += weight;
                    sum_v += weight * log_z[nidx];
                }
            }
            let filtered = if sum_w > 0.0 { sum_v / sum_w } else { center };
            *out = filtered.exp();
        }
    });

    let smooth_log: Vec<f32> = smooth_z.iter().map(|&z| z.ln()).collect();
    let cx = 0.5 * w as f32;
    let cy = 0.5 * h as f32;
    let inv_f = 1.0 / focal_px;
    let point_at = |x: usize, y: usize| -> [f32; 3] {
        let z = smooth_z[y * w + x];
        [
            ((x as f32 + 0.5) - cx) * inv_f * z,
            ((y as f32 + 0.5) - cy) * inv_f * z,
            z,
        ]
    };

    let mut raw_normals = vec![[0.0f32, 0.0, -1.0]; w * h];
    let inv_2tangent_sigma2 = 1.0 / (2.0 * NORMAL_TANGENT_SIGMA * NORMAL_TANGENT_SIGMA);
    let tangent_weight = |other_idx: usize, center_log: f32| -> f32 {
        let non_sky = (1.0 - sky[other_idx]).clamp(0.0, 1.0);
        let diff = smooth_log[other_idx] - center_log;
        non_sky * (-(diff * diff) * inv_2tangent_sigma2).exp()
    };
    const FALLBACK_WEIGHT: f32 = 1e-4;

    raw_normals
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, out) in row.iter_mut().enumerate() {
                let idx = y * w + x;
                let s = sky[idx].clamp(0.0, 1.0);
                if s >= 1.0 {
                    continue;
                }
                let lc = smooth_log[idx];
                let p = point_at(x, y);

                // Smoothly weighted tangents: central difference on continuous
                // surfaces, one-sided on the continuous side across depth jumps,
                // front-facing fallback when isolated.
                let mut dx_sum = [FALLBACK_WEIGHT * p[2] * inv_f, 0.0, 0.0];
                let mut dx_w = FALLBACK_WEIGHT;
                if x > 0 {
                    let wt = tangent_weight(idx - 1, lc);
                    let a = point_at(x - 1, y);
                    dx_sum[0] += wt * (p[0] - a[0]);
                    dx_sum[1] += wt * (p[1] - a[1]);
                    dx_sum[2] += wt * (p[2] - a[2]);
                    dx_w += wt;
                }
                if x + 1 < w {
                    let wt = tangent_weight(idx + 1, lc);
                    let b = point_at(x + 1, y);
                    dx_sum[0] += wt * (b[0] - p[0]);
                    dx_sum[1] += wt * (b[1] - p[1]);
                    dx_sum[2] += wt * (b[2] - p[2]);
                    dx_w += wt;
                }
                let dx_vec = [dx_sum[0] / dx_w, dx_sum[1] / dx_w, dx_sum[2] / dx_w];

                let mut dy_sum = [0.0, FALLBACK_WEIGHT * p[2] * inv_f, 0.0];
                let mut dy_w = FALLBACK_WEIGHT;
                if y > 0 {
                    let wt = tangent_weight(idx - w, lc);
                    let a = point_at(x, y - 1);
                    dy_sum[0] += wt * (p[0] - a[0]);
                    dy_sum[1] += wt * (p[1] - a[1]);
                    dy_sum[2] += wt * (p[2] - a[2]);
                    dy_w += wt;
                }
                if y + 1 < h {
                    let wt = tangent_weight(idx + w, lc);
                    let b = point_at(x, y + 1);
                    dy_sum[0] += wt * (b[0] - p[0]);
                    dy_sum[1] += wt * (b[1] - p[1]);
                    dy_sum[2] += wt * (b[2] - p[2]);
                    dy_w += wt;
                }
                let dy_vec = [dy_sum[0] / dy_w, dy_sum[1] / dy_w, dy_sum[2] / dy_w];

                // dy × dx faces the camera (-z) in right-down-away coordinates.
                let n = [
                    dy_vec[1] * dx_vec[2] - dy_vec[2] * dx_vec[1],
                    dy_vec[2] * dx_vec[0] - dy_vec[0] * dx_vec[2],
                    dy_vec[0] * dx_vec[1] - dy_vec[1] * dx_vec[0],
                ];
                let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                if len.is_finite() && len > 1e-8 {
                    let nx = n[0] / len;
                    let ny = n[1] / len;
                    // Keep normals on the camera-facing hemisphere (z <= 0) so
                    // octahedral encoding stays inside the seamless |ex|+|ey|<=1
                    // diamond under GPU bilinear filtering while retaining
                    // ~0.45° angular precision down to grazing angles.
                    let nz = (n[2] / len).min(0.0);
                    let blen = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-8);
                    *out = [nx / blen, ny / blen, nz / blen];
                }
            }
        });

    // Joint bilateral filter in normal space (Tomasi & Manduchi 1998;
    // Jones, Durand & Zwicker 2003): suppresses ViT patch-grid ripples and
    // mottling on flat/curved surfaces while preserving sharp corners (via the
    // dot-product weight) and silhouettes (via the log-depth weight).
    let inv_2filter_z2 = 1.0 / (2.0 * NORMAL_FILTER_SIGMA_Z * NORMAL_FILTER_SIGMA_Z);
    let mut filtered_normals = vec![[0.0f32, 0.0, -1.0]; w * h];
    let mut src_normals = &raw_normals;
    let mut dst_normals = &mut filtered_normals;
    for pass in 0..NORMAL_FILTER_PASSES {
        dst_normals
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, out) in row.iter_mut().enumerate() {
                    let idx = y * w + x;
                    if sky[idx] >= 1.0 {
                        *out = [0.0, 0.0, -1.0];
                        continue;
                    }
                    let nc = src_normals[idx];
                    let lc = smooth_log[idx];
                    let mut acc = [0.0f32; 3];
                    for dy in -radius..=radius {
                        let ny = (y as isize + dy).clamp(0, (h - 1) as isize) as usize;
                        for dx in -radius..=radius {
                            let nx = (x as isize + dx).clamp(0, (w - 1) as isize) as usize;
                            let nidx = ny * w + nx;
                            let non_sky = (1.0 - sky[nidx]).clamp(0.0, 1.0);
                            if non_sky <= 0.0 {
                                continue;
                            }
                            let nn = src_normals[nidx];
                            let dp =
                                (nc[0] * nn[0] + nc[1] * nn[1] + nc[2] * nn[2]).clamp(0.0, 1.0);
                            let mut wn = 1.0f32;
                            for _ in 0..NORMAL_FILTER_DOT_POWER {
                                wn *= dp;
                            }
                            if wn <= 0.0 {
                                continue;
                            }
                            let dz = smooth_log[nidx] - lc;
                            let ws = (-((dx * dx + dy * dy) as f32) * inv_2sigma_s2).exp();
                            let wz = (-(dz * dz) * inv_2filter_z2).exp();
                            let wt = non_sky * ws * wz * wn;
                            acc[0] += wt * nn[0];
                            acc[1] += wt * nn[1];
                            acc[2] += wt * nn[2];
                        }
                    }
                    let len = (acc[0] * acc[0] + acc[1] * acc[1] + acc[2] * acc[2]).sqrt();
                    if len.is_finite() && len > 1e-6 {
                        let nx = acc[0] / len;
                        let ny = acc[1] / len;
                        let nz = (acc[2] / len).min(0.0);
                        let blen = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-8);
                        *out = [nx / blen, ny / blen, nz / blen];
                    } else {
                        *out = nc;
                    }
                }
            });
        if pass + 1 < NORMAL_FILTER_PASSES {
            std::mem::swap(&mut raw_normals, &mut filtered_normals);
            src_normals = &raw_normals;
            dst_normals = &mut filtered_normals;
        }
    }

    let mut enc_x = vec![128u8; w * h];
    let mut enc_y = vec![128u8; w * h];
    enc_x
        .par_chunks_mut(w)
        .zip(enc_y.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, (row_x, row_y))| {
            for x in 0..w {
                let idx = y * w + x;
                let s = sky[idx].clamp(0.0, 1.0);
                if s >= 1.0 {
                    continue;
                }
                let [mut nx, mut ny, mut nz] = filtered_normals[idx];
                if s > 0.0 {
                    // Smoothly blend partial-sky pixels toward camera-facing
                    // (0, 0, -1) so normals stay continuous across the sky edge.
                    nx *= 1.0 - s;
                    ny *= 1.0 - s;
                    nz = nz * (1.0 - s) - s;
                }
                let blen = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-8);
                let [ex, ey] = SceneNormals::encode_octahedral([nx / blen, ny / blen, nz / blen]);
                row_x[x] = ex;
                row_y[x] = ey;
            }
        });

    let nx = MaskImage::new(width, height, enc_x).context("invalid normal x image")?;
    let ny = MaskImage::new(width, height, enc_y).context("invalid normal y image")?;
    SceneNormals::new_octahedral(nx, ny).context("normal components differ in size")
}
