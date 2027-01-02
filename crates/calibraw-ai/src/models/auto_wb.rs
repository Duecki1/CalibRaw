//! Automatic white balance ("Neutralize") and mixed-lighting correction from a
//! dual-stream ConvNeXt-Nano + linear-physics network predicting per-pixel
//! linear-sRGB illuminant log-chroma `(u, v)` and calibrated angular
//! uncertainty `sigma`.
//!
//! Runs on CPU (`~52 ms` warm, `~216 ms` cold session load at `256 × 256`) on
//! an as-shot linear sRGB grid sampled directly from the loaded RAW, then
//! chooses between:
//! - `AlreadyBalanced` / `Uncertain`: leave the photo untouched;
//! - `Global`: set Temperature and Tint;
//! - `Mixed`: set Temperature and Tint plus a smooth `32 × 32` local colour
//!   residual map.
//!
//! The network estimates the light that makes grey exactly grey. Removing all
//! of it overshoots what looks right: open shade turns olive. Temperature,
//! Tint towards green and every place of the local map therefore move only part
//! of the way, and corrections fade in with the cast's size relative to the
//! model's uncertainty instead of switching on at a threshold. Only the guards
//! for dark, uniform and coloured-light frames are all or nothing.
//!
//! Primary references:
//! - Finlayson & Zakizadeh (2014), "Reproduction angular error: An improved
//!   performance metric for illuminant estimation", BMVC 2014.
//! - James & Stein (1961), "Estimation with quadratic loss", Proc. Fourth
//!   Berkeley Symp. (empirical Bayes shrinkage `s² / (s² + c·σ²)`).
//! - Baranchik (1964), "Multiple regression and estimation of the mean of a
//!   multivariate normal distribution", Stanford Univ. (positive-part shrinkage
//!   `max(0, 1 − c·σ²/s²)`).
//! - ITU-R BT.709 / IEC 61966-2-1 linear sRGB luminance `(0.2126, 0.7152, 0.0722)`.

use crate::jobs::{spawn_job, AiDownloads, AiJobEvent, JobKind};
use crate::models::sigmoid_probability;
use crate::registry::install::ModelPresence;
use crate::registry::{AiModel, ModelInfo};
use crate::slot::{with_model_session, ModelRetention};
use anyhow::{Context, Result};
use calibraw_core::pipeline::{
    LoadedRaw, LocalWhiteBalanceMap, WhiteBalance, LOCAL_WHITE_BALANCE_MAX_EDGE,
};
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, mpsc, Arc};

/// Published metadata of the Auto white balance model.
pub const MODEL: ModelInfo = AiModel::AutoWhiteBalance.spec().info();
/// License terms for the shipped Auto white balance model weights.
pub const MODEL_LICENSE: &str = "GPL-3.0-or-later";

const INPUT_EDGE: u32 = AiModel::AutoWhiteBalance.spec().input.edge();
const MAP_GRID_EDGE: u32 = LOCAL_WHITE_BALANCE_MAX_EDGE;

/// Safety factor on the model's raw predicted `sigma`, which Stage-2 training
/// calibrated to the actual angular error on held-out Open Images V7 and Cube++
/// scenes (1.53° vs 1.52° on strict neutral, 2.04° vs 2.10° on Cube++ neutral,
/// 3.72° vs 3.86° on bad WB).
const SIGMA_SCALE: f32 = 1.9;

/// Cast (linear sRGB degrees) up to which a certain model leaves the photo
/// alone.
const MIN_CAST_DEG: f32 = 2.0;
/// Corrections weaker than this (linear sRGB degrees) are not applied: nobody
/// would see them.
const MIN_APPLIED_DEG: f32 = 0.5;
/// Largest calibrated sigma (linear sRGB degrees) at which an unchanged photo
/// counts as balanced instead of undecided, and a cast above any whose
/// correction stays under `MIN_APPLIED_DEG` at that sigma.
const BALANCED_MAX_SIGMA_DEG: f32 = 6.0;
const BALANCED_MAX_CAST_DEG: f32 = 5.0;

/// Share of a trusted cast that is removed, and how much of it (linear sRGB
/// degrees) may stay before larger casts raise the share: half of a 26° camera
/// error would leave 13°. Four manual edits by one photographer (casts of
/// 9-14°) went 38-76 % of the way to the model's neutral temperature.
const CAST_SHARE: f32 = 0.5;
const CAST_MAX_LEFT_DEG: f32 = 6.0;
/// The same for Tint towards green. Tint towards magenta, which removes a green
/// cast, is only shrunk by uncertainty.
const GREEN_TINT_SHARE: f32 = 0.25;
const GREEN_TINT_MAX_LEFT_DEG: f32 = 3.0;

/// Hard uncertainty ceiling (calibrated degrees): when mean predicted sigma
/// exceeds this (e.g. colored stage/neon LEDs or unrecoverable scenes), always
/// abstain regardless of predicted shift magnitude.
const MAX_SIGMA_CEILING_DEG: f32 = 13.5;
/// Spatial spread (90th percentile residual) at which a local mixed-light map
/// is half applied: the larger of this many linear sRGB degrees and
/// `MIXED_SNR * mean_sigma`.
const MIXED_P90_DEG: f32 = 4.5;
const MIXED_SNR: f32 = 0.70;
/// The map fades in over this range of spread relative to that threshold.
const MIXED_FADE: [f32; 2] = [0.8, 1.2];
/// James-Stein shrinkage constants `c` in `s^2 / (s^2 + c * sigma^2)`.
const GLOBAL_JS_C: f32 = 0.25;
const LOCAL_JS_C: f32 = 0.35;
/// Monochromatic / uniform-surface safety guard: if midtone log-chroma spread
/// is below this and uncertainty is elevated, avoid guessing a colour cast.
const MONO_CHROMA_STD_THRESHOLD: f32 = 0.12;
const MONO_SIGMA_THRESHOLD_DEG: f32 = 5.0;
/// Dark-frame abstention guard: abstain before allocating/normalizing the
/// input tensor if the linear sRGB image lacks usable signal (prevents
/// amplifying black-level noise on pitch-black frames while still allowing
/// legitimate dark exposure brackets to reach the model).
const MIN_USABLE_P75_LUM: f32 = 0.0015;
const MIN_USABLE_PIXEL_LUM: f32 = 0.002;
const MIN_USABLE_PIXEL_FRACTION: f32 = 0.01;

const AUTO_WB_JOB: JobKind = JobKind {
    thread: "calibraw-auto-wb",
    worker: "Auto white balance worker",
    panicked: "Auto white balance panicked",
    cancelled: "Auto white balance cancelled",
};

/// Stages reported while Auto white balance runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoWbProgress {
    PreparingInput,
    RunningModel,
}

/// Decision reached by Auto white balance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoWbMode {
    /// The model is fairly certain that the as-shot white balance is right.
    AlreadyBalanced,
    /// Model uncertainty or low chromatic cues prevented a confident estimate,
    /// or only a correction too weak to see was left.
    Uncertain,
    /// Single dominant illuminant: move Temperature and Tint towards it.
    Global,
    /// Multiple illuminants: set Temperature, Tint and a local colour map.
    Mixed,
}

/// Output of a completed Auto white balance job.
#[derive(Clone, Debug)]
pub struct AutoWbResult {
    pub mode: AutoWbMode,
    pub white_balance: Option<WhiteBalance>,
    pub local_map: Option<Arc<LocalWhiteBalanceMap>>,
    pub global_shift_deg: f32,
    pub mean_sigma_deg: f32,
    pub mixed_p90_deg: f32,
}

/// Inputs for one background Auto white balance run.
pub struct AutoWbRequest {
    pub raw: Arc<LoadedRaw>,
    pub model_root: PathBuf,
    pub downloads: AiDownloads,
    pub cancellation: Arc<AtomicBool>,
}

/// Path where the Auto white balance ONNX model is cached under `model_root`.
pub fn model_path(model_root: &Path) -> PathBuf {
    model_root.join(MODEL.cache_filename)
}

/// Whether the Auto white balance model file is present under `model_root`
/// (metadata check only, safe on the UI thread).
pub fn model_presence(model_root: &Path) -> ModelPresence {
    AiModel::AutoWhiteBalance
        .spec()
        .presence(&model_path(model_root))
}

/// Starts Auto white balance on a background worker thread.
pub fn spawn_auto_wb(
    request: AutoWbRequest,
) -> mpsc::Receiver<AiJobEvent<AutoWbResult, AutoWbProgress>> {
    let cancellation = Arc::clone(&request.cancellation);
    spawn_job(&AUTO_WB_JOB, cancellation, move |job| {
        let spec = AiModel::AutoWhiteBalance.spec();
        let path = model_path(&request.model_root);
        job.install(spec, &path, request.downloads.models)?;
        job.ensure_not_cancelled()?;

        crate::runtime::initialize_runtime(request.downloads.runtime)?;
        job.ensure_not_cancelled()?;

        job.progress(AutoWbProgress::PreparingInput);
        let linear_srgb = request
            .raw
            .as_shot_linear_srgb_grid(INPUT_EDGE, INPUT_EDGE)
            .context(
                "Auto white balance requires a colour RAW image with white-balance metadata",
            )?;
        let Some(EncodedInput {
            tensor_data,
            reliability,
            midtone_chroma_std,
        }) = encode_input_tensor(&linear_srgb, INPUT_EDGE as usize, INPUT_EDGE as usize)
        else {
            calibraw_core::diagnostics::record(
                "Auto white balance: dark frame abstain before tensor encoding",
            );
            return Ok(AutoWbResult {
                mode: AutoWbMode::Uncertain,
                white_balance: None,
                local_map: None,
                global_shift_deg: 0.0,
                mean_sigma_deg: 99.0,
                mixed_p90_deg: 0.0,
            });
        };
        job.ensure_not_cancelled()?;

        job.progress(AutoWbProgress::RunningModel);
        let (pred_uv, pred_sigma) = run_model(&path, tensor_data)?;
        job.ensure_not_cancelled()?;

        let result = decide_and_build(
            &request.raw,
            &pred_uv,
            &pred_sigma,
            &reliability,
            midtone_chroma_std,
            INPUT_EDGE as usize,
            INPUT_EDGE as usize,
        );
        calibraw_core::diagnostics::record(format!(
            "Auto white balance: mode={:?} global_shift={:.2}deg mean_sigma={:.2}deg mixed_p90={:.2}deg chroma_std={:.3}",
            result.mode,
            result.global_shift_deg,
            result.mean_sigma_deg,
            result.mixed_p90_deg,
            midtone_chroma_std,
        ));
        Ok(result)
    })
}

struct EncodedInput {
    tensor_data: Vec<f32>,
    reliability: Vec<f32>,
    midtone_chroma_std: f32,
}

/// Encodes `[H * W]` linear sRGB (`>= 0`) into `[1, 6, H, W]` matching the
/// training contract, returning `None` before allocating the tensor if the
/// frame is too dark to carry usable colour signal:
/// - channels 0..3: `ln(1 + 8 * rgb_norm) / ln(9)`
/// - channels 3..5: `clamp(ln((R+1e-3)/(G+1e-3)), -3, 3) / 3` and B/G
/// - channel 5: smooth dark/highlight reliability weight
fn encode_input_tensor(
    linear_srgb: &[[f32; 3]],
    width: usize,
    height: usize,
) -> Option<EncodedInput> {
    let n = width * height;
    let mut bright_lums = Vec::with_capacity(n);
    let mut lum_sum = 0.0f64;
    let mut usable_count = 0usize;
    for &[r, g, b] in linear_srgb {
        let r = r.max(0.0);
        let g = g.max(0.0);
        let b = b.max(0.0);
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        lum_sum += f64::from(lum);
        if lum > 1e-4 {
            bright_lums.push(lum);
        }
        if lum > MIN_USABLE_PIXEL_LUM {
            usable_count += 1;
        }
    }
    let usable_fraction = if n > 0 {
        usable_count as f32 / n as f32
    } else {
        0.0
    };

    let p75 = if bright_lums.len() >= 64 {
        percentile_in_place(&mut bright_lums, 0.75)
    } else if n > 0 {
        (lum_sum / n as f64) as f32
    } else {
        0.0
    };
    if p75 < MIN_USABLE_P75_LUM || usable_fraction < MIN_USABLE_PIXEL_FRACTION {
        return None;
    }
    let scale = 0.25 / p75.max(1e-4);
    let inv_ln9 = 1.0 / 9.0_f32.ln();

    let mut tensor_data = vec![0.0f32; 6 * n];
    let mut reliability = vec![0.0f32; n];
    let mut sum_rg = 0.0f64;
    let mut sum_bg = 0.0f64;
    let mut sum_rg2 = 0.0f64;
    let mut sum_bg2 = 0.0f64;
    let mut midtone_count = 0u64;

    for (i, &[r, g, b]) in linear_srgb.iter().enumerate() {
        let rn = (r.max(0.0) * scale).clamp(0.0, 16.0);
        let gn = (g.max(0.0) * scale).clamp(0.0, 16.0);
        let bn = (b.max(0.0) * scale).clamp(0.0, 16.0);

        tensor_data[i] = (8.0 * rn).ln_1p() * inv_ln9;
        tensor_data[n + i] = (8.0 * gn).ln_1p() * inv_ln9;
        tensor_data[2 * n + i] = (8.0 * bn).ln_1p() * inv_ln9;

        let raw_rg = ((rn + 1e-3) / (gn + 1e-3)).ln().clamp(-3.0, 3.0);
        let raw_bg = ((bn + 1e-3) / (gn + 1e-3)).ln().clamp(-3.0, 3.0);
        tensor_data[3 * n + i] = raw_rg / 3.0;
        tensor_data[4 * n + i] = raw_bg / 3.0;

        let lum_norm = 0.2126 * rn + 0.7152 * gn + 0.0722 * bn;
        let max_ch = rn.max(gn).max(bn);
        let rel = sigmoid_probability((lum_norm - 0.015) * 120.0)
            * sigmoid_probability((3.5 - max_ch) * 2.0);
        tensor_data[5 * n + i] = rel;
        reliability[i] = rel;

        if rel > 0.5 {
            sum_rg += f64::from(raw_rg);
            sum_bg += f64::from(raw_bg);
            sum_rg2 += f64::from(raw_rg) * f64::from(raw_rg);
            sum_bg2 += f64::from(raw_bg) * f64::from(raw_bg);
            midtone_count += 1;
        }
    }

    let midtone_chroma_std = if midtone_count >= 16 {
        let inv = 1.0 / midtone_count as f64;
        let mean_rg = sum_rg * inv;
        let mean_bg = sum_bg * inv;
        let var_rg = (sum_rg2 * inv - mean_rg * mean_rg).max(0.0);
        let var_bg = (sum_bg2 * inv - mean_bg * mean_bg).max(0.0);
        (var_rg + var_bg).sqrt() as f32
    } else {
        0.0
    };

    Some(EncodedInput {
        tensor_data,
        reliability,
        midtone_chroma_std,
    })
}

fn run_model(model_path: &Path, input_data: Vec<f32>) -> Result<(Vec<f32>, Vec<f32>)> {
    let edge = INPUT_EDGE as usize;
    let input = Tensor::from_array(([1usize, 6, edge, edge], input_data))
        .context("create Auto white balance input tensor")?;
    with_model_session(
        AiModel::AutoWhiteBalance,
        model_path,
        AiModel::AutoWhiteBalance.session_options(),
        ModelRetention::OneShot,
        |session| {
            session.run_with_fallback("Auto white balance ONNX inference", |ort_session, _| {
                let outputs = ort_session
                    .run(ort::inputs!["input" => &input])
                    .context("run Auto white balance ONNX inference")?;
                let uv_out = outputs
                    .get("uv")
                    .context("Auto white balance returned no `uv` output")?;
                let (uv_shape, uv_slice) = uv_out
                    .try_extract_tensor::<f32>()
                    .context("read Auto white balance `uv` tensor")?;
                anyhow::ensure!(
                    uv_shape.as_ref() == [1, 2, edge as i64, edge as i64],
                    "unexpected Auto white balance `uv` shape {uv_shape:?}"
                );
                let sigma_out = outputs
                    .get("sigma")
                    .context("Auto white balance returned no `sigma` output")?;
                let (sigma_shape, sigma_slice) = sigma_out
                    .try_extract_tensor::<f32>()
                    .context("read Auto white balance `sigma` tensor")?;
                anyhow::ensure!(
                    sigma_shape.as_ref() == [1, 1, edge as i64, edge as i64],
                    "unexpected Auto white balance `sigma` shape {sigma_shape:?}"
                );
                Ok((uv_slice.to_vec(), sigma_slice.to_vec()))
            })
        },
    )
}

/// Reproduction angular distance from neutral `[1, 1, 1]` in degrees for
/// log-chroma `(u, v) = (ln(L_R/L_G), ln(L_B/L_G))`.
fn uv_to_repro_deg(u: f32, v: f32) -> f32 {
    let mx = u.max(v).max(0.0);
    let r = f64::from((u - mx).exp());
    let g = f64::from((-mx).exp());
    let b = f64::from((v - mx).exp());
    let norm = (r * r + g * g + b * b).sqrt();
    let cos = ((r + g + b) / (norm * 3.0_f64.sqrt())).clamp(-1.0, 1.0);
    cos.acos().to_degrees() as f32
}

fn decide_and_build(
    raw: &LoadedRaw,
    pred_uv: &[f32],
    pred_sigma: &[f32],
    reliability: &[f32],
    midtone_chroma_std: f32,
    width: usize,
    height: usize,
) -> AutoWbResult {
    let n = width * height;
    let u_plane = &pred_uv[..n];
    let v_plane = &pred_uv[n..2 * n];

    let mut w_sum = 0.0f64;
    let mut u_sum = 0.0f64;
    let mut v_sum = 0.0f64;
    let mut sig_sum = 0.0f64;
    let mut rel_sum = 0.0f64;
    let mut arith_sig_sum = 0.0f64;
    for i in 0..n {
        let rel = f64::from(reliability[i]);
        let sig = (pred_sigma[i] * SIGMA_SCALE).max(0.25);
        let w = rel / f64::from(sig * sig).max(0.25);
        w_sum += w;
        u_sum += f64::from(u_plane[i]) * w;
        v_sum += f64::from(v_plane[i]) * w;
        sig_sum += f64::from(sig) * w;
        rel_sum += rel;
        arith_sig_sum += f64::from(sig) * rel;
    }

    if w_sum < 1e-6 || rel_sum < 1e-6 {
        return AutoWbResult {
            mode: AutoWbMode::Uncertain,
            white_balance: None,
            local_map: None,
            global_shift_deg: 0.0,
            mean_sigma_deg: 99.0,
            mixed_p90_deg: 0.0,
        };
    }

    let global_u = (u_sum / w_sum) as f32;
    let global_v = (v_sum / w_sum) as f32;
    let mean_sigma = (sig_sum / w_sum) as f32;
    let arith_mean_sigma = (arith_sig_sum / rel_sum) as f32;
    let global_shift_deg = uv_to_repro_deg(global_u, global_v);

    let mut valid_resid_deg = Vec::with_capacity(n);
    let mut resid_deg = vec![0.0f32; n];
    for i in 0..n {
        let du = u_plane[i] - global_u;
        let dv = v_plane[i] - global_v;
        let deg = uv_to_repro_deg(du, dv);
        resid_deg[i] = deg;
        if reliability[i] > 0.3 {
            valid_resid_deg.push(deg);
        }
    }
    let mixed_p90 = if valid_resid_deg.is_empty() {
        0.0
    } else {
        percentile_in_place(&mut valid_resid_deg, 0.90)
    };

    // Hard uncertainty ceiling: check reliability-weighted arithmetic mean
    // sigma (not inverse-variance mean, which by Cauchy-Schwarz lets a small
    // low-sigma spotlight mask an otherwise 40°+ neon frame) so extreme-sigma
    // scenes always abstain regardless of predicted shift magnitude.
    if arith_mean_sigma > MAX_SIGMA_CEILING_DEG {
        return AutoWbResult {
            mode: AutoWbMode::Uncertain,
            white_balance: None,
            local_map: None,
            global_shift_deg,
            mean_sigma_deg: arith_mean_sigma,
            mixed_p90_deg: mixed_p90,
        };
    }

    // Guard against uniform/monochromatic close-ups where the model has few
    // chromatic cues and elevated uncertainty.
    if midtone_chroma_std < MONO_CHROMA_STD_THRESHOLD && mean_sigma > MONO_SIGMA_THRESHOLD_DEG {
        return AutoWbResult {
            mode: AutoWbMode::Uncertain,
            white_balance: None,
            local_map: None,
            global_shift_deg,
            mean_sigma_deg: mean_sigma,
            mixed_p90_deg: mixed_p90,
        };
    }

    let confidence = cast_confidence(global_shift_deg, mean_sigma);
    let white_balance =
        partial_global_white_balance(raw, [global_u, global_v], confidence, mean_sigma);

    let mixed_share = mixed_light_share(mixed_p90, mean_sigma);
    if mixed_share > 0.0 {
        // Each place goes part of the way to its own light. A full-strength map
        // on top of a partial global correction would push places whose light
        // differs from the average past neutral.
        let trusted_global = [global_u * confidence, global_v * confidence];
        let partial_global = partial_cast(trusted_global);
        let mut shrunk_resid = Vec::with_capacity(n);
        for i in 0..n {
            let sig = (pred_sigma[i] * SIGMA_SCALE).max(0.25);
            let shrink = mixed_share * js_shrink(resid_deg[i], sig, LOCAL_JS_C);
            let partial = partial_cast([
                trusted_global[0] + (u_plane[i] - global_u) * shrink,
                trusted_global[1] + (v_plane[i] - global_v) * shrink,
            ]);
            shrunk_resid.push([
                partial[0] - partial_global[0],
                partial[1] - partial_global[1],
            ]);
        }
        let local_map = downsample_residual_grid(&shrunk_resid, width, height, MAP_GRID_EDGE)
            .filter(|map| {
                map.uv()
                    .iter()
                    .any(|&[u, v]| uv_to_repro_deg(u, v) >= MIN_APPLIED_DEG)
            })
            .map(Arc::new);

        if local_map.is_some() {
            return AutoWbResult {
                mode: AutoWbMode::Mixed,
                white_balance: Some(white_balance.unwrap_or(WhiteBalance::AsShot)),
                local_map,
                global_shift_deg,
                mean_sigma_deg: mean_sigma,
                mixed_p90_deg: mixed_p90,
            };
        }
    }

    let mode = if white_balance.is_some() {
        AutoWbMode::Global
    } else if global_shift_deg < BALANCED_MAX_CAST_DEG && mean_sigma <= BALANCED_MAX_SIGMA_DEG {
        AutoWbMode::AlreadyBalanced
    } else {
        AutoWbMode::Uncertain
    };
    AutoWbResult {
        mode,
        white_balance,
        local_map: None,
        global_shift_deg,
        mean_sigma_deg: mean_sigma,
        mixed_p90_deg: mixed_p90,
    }
}

/// Empirical-Bayes James-Stein shrinkage factor `s^2 / (s^2 + c * sigma^2)`.
fn js_shrink(signal_deg: f32, sigma_deg: f32, c: f32) -> f32 {
    let s2 = signal_deg * signal_deg;
    s2 / (s2 + c * sigma_deg * sigma_deg + 1e-6)
}

/// How much of a cast of `cast_deg` to trust, from 0 to 1: the positive part
/// of James-Stein shrinkage, which reaches zero continuously at the cast that
/// `MIN_CAST_DEG` and the model's own error explain.
fn cast_confidence(cast_deg: f32, sigma_deg: f32) -> f32 {
    let explained = MIN_CAST_DEG * MIN_CAST_DEG + GLOBAL_JS_C * sigma_deg * sigma_deg;
    (1.0 - explained / (cast_deg * cast_deg).max(1e-6)).max(0.0)
}

/// Share of a cast of `cast_deg` to remove: `share`, or more where that would
/// leave over `max_left_deg`.
fn removed_share(cast_deg: f32, share: f32, max_left_deg: f32) -> f32 {
    share.max(1.0 - max_left_deg / cast_deg.max(1e-3))
}

/// The part of the cast `uv` to remove.
fn partial_cast(uv: [f32; 2]) -> [f32; 2] {
    let share = removed_share(uv_to_repro_deg(uv[0], uv[1]), CAST_SHARE, CAST_MAX_LEFT_DEG);
    [uv[0] * share, uv[1] * share]
}

/// Strength of the local mixed-light map, from 0 to 1.
fn mixed_light_share(mixed_p90_deg: f32, sigma_deg: f32) -> f32 {
    let [start, end] = MIXED_FADE;
    let spread = mixed_p90_deg / MIXED_P90_DEG.max(MIXED_SNR * sigma_deg);
    ((spread - start) / (end - start)).clamp(0.0, 1.0)
}

/// The [`WhiteBalance`] that removes the part of the predicted light `uv` worth
/// removing, or `None` where that would not be visible.
///
/// Temperature and Tint move separately, as the offsets the sliders store
/// (mired, and tint with positive greener), each by its own size. A large
/// temperature shift makes the whole estimate trustworthy, but not the small
/// tint shift beside it, so Tint is also shrunk by its own size against
/// `mean_sigma`.
fn partial_global_white_balance(
    raw: &LoadedRaw,
    uv: [f32; 2],
    confidence: f32,
    mean_sigma: f32,
) -> Option<WhiteBalance> {
    if confidence <= 0.0 {
        return None;
    }
    let neutral = raw.white_balance_from_as_shot_srgb_illuminant(uv)?;
    let (neutral_temperature, neutral_tint) = raw.white_balance_offsets(neutral);

    // An angle that cannot be measured counts as small: the least correction.
    let temperature_deg =
        offsets_shift_deg(raw, (0.0, 0.0), (neutral_temperature, 0.0)).unwrap_or(0.0);
    let temperature = neutral_temperature
        * confidence
        * removed_share(temperature_deg, CAST_SHARE, CAST_MAX_LEFT_DEG);

    let tint_deg = offsets_shift_deg(
        raw,
        (neutral_temperature, 0.0),
        (neutral_temperature, neutral_tint),
    )
    .unwrap_or(0.0);
    let mut tint = neutral_tint * js_shrink(tint_deg, mean_sigma, GLOBAL_JS_C).min(confidence);
    if tint > 0.0 {
        tint *= removed_share(tint_deg, GREEN_TINT_SHARE, GREEN_TINT_MAX_LEFT_DEG);
    }

    if offsets_shift_deg(raw, (0.0, 0.0), (temperature, tint))
        .is_some_and(|applied_deg| applied_deg < MIN_APPLIED_DEG)
    {
        return None;
    }
    raw.white_balance_from_offsets((temperature, tint))
}

/// Reproduction angular difference (degrees, linear sRGB) between the white
/// balances of two pairs of temperature and tint offsets under `raw`'s camera
/// model.
fn offsets_shift_deg(raw: &LoadedRaw, from: (f32, f32), to: (f32, f32)) -> Option<f32> {
    let (wb_from, cam_to_working, _) =
        raw.adjusted_white_balance_and_camera_transform(from.0, from.1);
    let (wb_to, _, _) = raw.adjusted_white_balance_and_camera_transform(to.0, to.1);
    let green = |wb: [f32; 4]| {
        if raw.noise_profile.green2_present {
            0.5 * (wb[1] + wb[3])
        } else {
            wb[1]
        }
    };
    let [rf, gf, bf] = [wb_from[0], green(wb_from), wb_from[2]];
    let [rt, gt, bt] = [wb_to[0], green(wb_to), wb_to[2]];
    if [rf, gf, bf, rt, gt, bt]
        .iter()
        .any(|&v| !v.is_finite() || v <= 1e-6)
    {
        return None;
    }
    let m: [[f32; 3]; 3] = cam_to_working.map(|row| [row[0], row[1], row[2]]);
    let rec2020 = calibraw_core::matrix::transform(m, [rf / rt, gf / gt, bf / bt]);
    let srgb = calibraw_core::color_math::rec2020_to_linear_srgb(rec2020);
    if srgb.iter().any(|&v| !v.is_finite() || v <= 1e-6) {
        return None;
    }
    Some(uv_to_repro_deg(
        (srgb[0] / srgb[1]).ln(),
        (srgb[2] / srgb[1]).ln(),
    ))
}

/// Box-averages a `[width × height]` residual `(u, v)` field into a smooth
/// `[grid_edge × grid_edge]` [`LocalWhiteBalanceMap`].
fn downsample_residual_grid(
    resid: &[[f32; 2]],
    width: usize,
    height: usize,
    grid_edge: u32,
) -> Option<LocalWhiteBalanceMap> {
    let gw = grid_edge as usize;
    let gh = grid_edge as usize;
    let mut cells = Vec::with_capacity(gw * gh);
    for gy in 0..gh {
        let y0 = (gy * height) / gh;
        let y1 = (((gy + 1) * height) / gh).max(y0 + 1).min(height);
        for gx in 0..gw {
            let x0 = (gx * width) / gw;
            let x1 = (((gx + 1) * width) / gw).max(x0 + 1).min(width);
            let mut sum_u = 0.0f64;
            let mut sum_v = 0.0f64;
            let mut count = 0u64;
            for y in y0..y1 {
                let row = y * width;
                for x in x0..x1 {
                    let [u, v] = resid[row + x];
                    sum_u += f64::from(u);
                    sum_v += f64::from(v);
                    count += 1;
                }
            }
            let inv = if count > 0 { 1.0 / count as f64 } else { 0.0 };
            cells.push([(sum_u * inv) as f32, (sum_v * inv) as f32]);
        }
    }
    LocalWhiteBalanceMap::new(grid_edge, grid_edge, cells)
}

/// Linear-interpolated quantile matching `numpy.percentile` / `torch.quantile`.
fn percentile_in_place(values: &mut [f32], q: f32) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_unstable_by(f32::total_cmp);
    let pos = q.clamp(0.0, 1.0) * (values.len() - 1) as f32;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f32;
    values[lo] * (1.0 - frac) + values[hi] * frac
}
