//! White balance models: daylight, temperature/tint ranges and conversions.
//!
//! Temperature locates the balanced white along the Planckian locus. Tint
//! measures its distance along the isotherm (see `cct.rs`). Positive tint
//! balances a greenish white by adding magenta.
//!
//! As in the DNG SDK, a dual-illuminant profile's matrices depend on the
//! white: every conversion between a white and camera responses uses the
//! matrices interpolated at that white's own temperature.

use super::*;
use std::cell::RefCell;
use std::thread::LocalKey;

/// The latest model's value of one quantity derived from it, per thread,
/// keyed on the model's full contents and the quantity's arguments so a
/// changed model is never served a stale value.
type ModelMemo<K, V> = RefCell<Option<(CameraWhiteBalanceModel, K, V)>>;

fn memoized<K: PartialEq, V: Clone>(
    memo: &'static LocalKey<ModelMemo<K, V>>,
    model: &CameraWhiteBalanceModel,
    key: K,
    compute: impl FnOnce() -> V,
) -> V {
    let cached = memo.with_borrow(|last| {
        last.as_ref()
            .filter(|(cached_model, cached_key, _)| cached_model == model && *cached_key == key)
            .map(|(_, _, value)| value.clone())
    });
    if let Some(value) = cached {
        return value;
    }
    // Computed outside the borrow, since one quantity derives from another.
    let value = compute();
    memo.set(Some((model.clone(), key, value.clone())));
    value
}

/// `AnalogBalance * CameraCalibration * ColorMatrix` interpolated at `weight`.
fn dng_xyz_to_camera(
    endpoints: &[DngColorEndpoint; 2],
    analog_balance: [[f32; 4]; 4],
    weight: f32,
) -> [[f32; 3]; 4] {
    let profile = interpolate_endpoints(endpoints, weight);
    matrix::multiply(
        matrix::multiply(analog_balance, profile.calibration),
        profile.color_matrix,
    )
}

/// XYZ to camera for a white at `temperature` (K), as the DNG SDK's
/// `FindXYZtoCamera`: AnalogBalance * CameraCalibration * ColorMatrix with
/// both interpolated in mired at that temperature. Single-matrix models have
/// one matrix for every white.
fn xyz_to_camera_at(color: &CameraColorModel, temperature: f32) -> [[f32; 3]; 4] {
    match color {
        CameraColorModel::Dng {
            endpoints,
            analog_balance,
        } => dng_xyz_to_camera(
            endpoints,
            *analog_balance,
            endpoint_weight(endpoints, temperature),
        ),
        CameraColorModel::Matrix { xyz_to_camera } => *xyz_to_camera,
    }
}

pub(in crate::pipeline::raw_loader) fn daylight_white_balance(
    model: &CameraWhiteBalanceModel,
) -> Option<[f32; 3]> {
    let xyz_to_camera = xyz_to_camera_at(&model.color, 6504.0);
    let physical = matrix::transform(xyz_to_camera, D65_XYZ);
    let mut sums = [0.0f32; 3];
    let mut counts = [0u32; 3];
    for (index, response) in physical.into_iter().enumerate() {
        let Some(channel) = logical_rgb_channel(model.cdesc, index) else {
            continue;
        };
        if response.is_finite() && response > 1e-8 {
            sums[channel] += response;
            counts[channel] += 1;
        }
    }
    let response = std::array::from_fn(|channel| {
        (counts[channel] > 0).then(|| sums[channel] / counts[channel] as f32)
    });
    let [Some(red), Some(green), Some(blue)] = response else {
        return None;
    };
    let wb = [green / red, 1.0, green / blue];
    wb.into_iter()
        .all(|value| value.is_finite() && value > 0.0)
        .then_some(wb)
}

/// The endpoints of a parsed DNG/DCP profile, each `None` when its colour
/// matrix is unusable. `fallback_calibration` stands in for missing
/// CameraCalibration matrices.
pub(super) fn parsed_dng_endpoints(
    profile: &DcpProfile,
    fallback_calibration: [[[f32; 4]; 4]; 2],
    calibration_compatible: bool,
) -> [Option<DngColorEndpoint>; 2] {
    std::array::from_fn(|index| {
        let set = &profile.matrices[index];
        Some(DngColorEndpoint {
            cct: set.illuminant.and_then(calibration_illuminant_cct),
            color_matrix: set
                .color_matrix
                .filter(|matrix| matrix4x3_is_valid(*matrix))?,
            calibration: parsed_calibration(
                set,
                fallback_calibration[index],
                calibration_compatible,
            ),
            forward_matrix: set
                .forward_matrix
                .filter(|matrix| matrix3x4_is_valid(*matrix)),
        })
    })
}

/// The endpoints of LibRaw's DNG colour data, each `None` when its colour
/// matrix is unusable.
pub(super) fn libraw_dng_endpoints(
    color: &LibRawColor,
    calibration_compatible: bool,
) -> [Option<DngColorEndpoint>; 2] {
    std::array::from_fn(|index| {
        let set = &color.dng_color[index];
        matrix4x3_is_valid(set.colormatrix).then(|| DngColorEndpoint {
            cct: calibration_illuminant_cct(set.illuminant),
            color_matrix: set.colormatrix,
            calibration: if calibration_compatible {
                identity_fallback_4x4(set.calibration)
            } else {
                identity_4x4()
            },
            forward_matrix: matrix3x4_is_valid(set.forwardmatrix).then_some(set.forwardmatrix),
        })
    })
}

/// The colour model of DNG `endpoints`; a single usable matrix serves both
/// ends. `None` without a usable matrix.
pub(super) fn dng_color_model(
    endpoints: [Option<DngColorEndpoint>; 2],
    analog_balance: [[f32; 4]; 4],
) -> Option<CameraColorModel> {
    let endpoints = match endpoints {
        [Some(a), Some(b)] => [a, b],
        [Some(a), None] => [a, a],
        [None, Some(b)] => [b, b],
        [None, None] => return None,
    };
    Some(CameraColorModel::Dng {
        endpoints: Box::new(endpoints),
        analog_balance,
    })
}

pub(super) fn cct_from_profile_weight(color: &CameraColorModel, weight: f32) -> Option<f32> {
    let CameraColorModel::Dng { endpoints, .. } = color else {
        return None;
    };
    let first = 1_000_000.0 / endpoints[0].cct?.max(1.0);
    let second = 1_000_000.0 / endpoints[1].cct?.max(1.0);
    Some(1_000_000.0 / (first + (second - first) * weight.clamp(0.0, 1.0)))
}

/// The profile a photo loads with for its as-shot white `wb_coeffs`, from
/// DNG `endpoints` (each `None` when unusable). Two matrices are
/// interpolated at the temperature of the white the camera records as
/// neutral, found by the same search (`neutral_white_xyz`) that gives the
/// white-balance controls their as-shot white, so `profile_at_white`
/// continues from the loaded colours. One usable matrix keeps the weight of
/// its own endpoint. `None` without a usable matrix, or for two whose
/// illuminants are unknown.
pub(super) fn as_shot_dng_profile(
    endpoints: [Option<DngColorEndpoint>; 2],
    analog_balance: [[f32; 4]; 4],
    wb_coeffs: [f32; 4],
) -> Option<InterpolatedDngProfile> {
    let single = |only: DngColorEndpoint, weight| InterpolatedDngProfile {
        color_matrix: only.color_matrix,
        calibration: only.calibration,
        forward_matrix: only.forward_matrix,
        weight,
    };
    let endpoints = match endpoints {
        [Some(first), Some(second)] => [first, second],
        [Some(only), None] => return Some(single(only, 0.0)),
        [None, Some(only)] => return Some(single(only, 1.0)),
        [None, None] => return None,
    };
    let (Some(first_cct), Some(second_cct)) = (endpoints[0].cct, endpoints[1].cct) else {
        return None;
    };
    let color = CameraColorModel::Dng {
        endpoints: Box::new(endpoints),
        analog_balance,
    };
    // A camera neutral that gives no white takes the illuminants' geometric
    // mean. `as_shot_temperature_tint` then falls back to the same white
    // through `base_cct`, which follows from this weight.
    let temperature = temperature_tint_from_coefficients(&color, wb_coeffs).map_or_else(
        || (first_cct * second_cct).sqrt(),
        |(temperature, _)| temperature,
    );
    Some(interpolate_endpoints(
        &endpoints,
        endpoint_weight(&endpoints, temperature),
    ))
}

/// Temperature and tint of the camera's as-shot white.
pub(in crate::pipeline::raw_loader) fn as_shot_temperature_tint(
    model: &CameraWhiteBalanceModel,
) -> (f32, f32) {
    // Asked for many times per frame; the white search makes up to
    // `MAX_NEUTRAL_PASSES` passes.
    thread_local! {
        static LAST: ModelMemo<(), (f32, f32)> = const { RefCell::new(None) };
    }
    memoized(&LAST, model, (), || {
        temperature_tint_from_coefficients(&model.color, model.base_wb)
            .unwrap_or((model.base_cct, 0.0))
    })
}

/// What renders a white set by offsets from the as-shot white.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::pipeline::raw_loader) struct AdjustedWhiteBalance {
    /// Canonical CFA white-balance multipliers.
    pub(in crate::pipeline::raw_loader) coefficients: [f32; 4],
    /// Camera-to-working transform and hue/saturation table weight for the
    /// white (`profile_at_white`), or `None` to keep the as-shot ones.
    pub(in crate::pipeline::raw_loader) profile: Option<([[f32; 4]; 3], f32)>,
}

/// The white balance rendering `temperature` and `tint` offsets from the
/// as-shot white. `as_shot_weight` is the profile weight the photo loaded
/// with, kept by profiles whose weight cannot follow the white.
pub(in crate::pipeline::raw_loader) fn adjusted_white_balance(
    model: &CameraWhiteBalanceModel,
    temperature: f32,
    tint: f32,
    as_shot_weight: f32,
) -> Option<AdjustedWhiteBalance> {
    // Every render stage and tile asks again for the same white.
    thread_local! {
        static LAST: ModelMemo<[f32; 3], Option<AdjustedWhiteBalance>> =
            const { RefCell::new(None) };
    }
    memoized(&LAST, model, [temperature, tint, as_shot_weight], || {
        let (base_cct, base_tint) = as_shot_temperature_tint(model);
        let (target_cct, target_tint) = rendered_white_balance_temperature_tint(
            model,
            temperature_kelvin_from_offset(base_cct, temperature),
            white_balance_tint_from_offset(base_tint, tint),
        )?;
        let target_wb = temperature_tint_to_coefficients(model, target_cct, target_tint)?;
        Some(AdjustedWhiteBalance {
            coefficients: canonicalize_f32x4(target_wb, canonical_cfa_map(model.cdesc).ok()?),
            profile: profile_at_white(model, target_cct, target_wb, as_shot_weight),
        })
    })
}

/// Camera-to-working transform and hue/saturation table weight for a white
/// at `temperature` (K) that the physical multipliers `white_balance`
/// balance, as the DNG SDK's `dng_color_spec::SetWhiteXY`: the
/// dual-illuminant matrices and the table weight are interpolated in mired
/// at the white's temperature, and the transform takes that white to the
/// PCS white. Endpoints sharing one illuminant keep `as_shot_weight`.
///
/// `None`, keeping the as-shot transform and weight, for a single-matrix
/// model and for endpoints without known illuminants, which give the white
/// no weight to follow.
fn profile_at_white(
    model: &CameraWhiteBalanceModel,
    temperature: f32,
    white_balance: [f32; 4],
    as_shot_weight: f32,
) -> Option<([[f32; 4]; 3], f32)> {
    let CameraColorModel::Dng {
        endpoints,
        analog_balance,
    } = &model.color
    else {
        return None;
    };
    let (Some(first), Some(second)) = (endpoints[0].cct, endpoints[1].cct) else {
        return None;
    };
    let weight = if first == second {
        as_shot_weight
    } else {
        mired_interpolation_weight(temperature, first, second)
    };
    let transform = dng_camera_to_working(
        interpolate_endpoints(endpoints, weight),
        *analog_balance,
        white_balance,
        white_balance,
        model.cdesc,
    )
    .ok()?;
    Some((transform, weight))
}

/// XYZ with Y = 1 of the white at `temperature` (K) and `tint`, each first
/// limited to its supported range.
fn white_xyz(temperature: f32, tint: f32) -> Option<[f32; 3]> {
    uv_to_xyz(temperature_tint_uv(
        f64::from(temperature.clamp(MIN_TEMPERATURE_KELVIN, MAX_TEMPERATURE_KELVIN)),
        f64::from(tint.clamp(MIN_WHITE_BALANCE_TINT, MAX_WHITE_BALANCE_TINT)),
    ))
}

// Keep slider endpoints strictly inside the positive camera-response domain.
// Rounding inward to the displayed precision also prevents a drag/typed value
// from rounding onto a white beyond the usable limits.
const MIN_WB_CAMERA_RESPONSE: f32 = 1e-8;
/// Tint ticks per unit for a slider displaying whole tint values.
const TINT_PRECISION: f64 = 1.0;

/// Largest ratio between the strongest and the weakest channel gain that the
/// temperature/tint controls produce. Gains are reciprocal camera responses,
/// so where a channel's response approaches zero (the magenta end on most
/// sensors) its gain grows without bound long before the response turns
/// negative. Measured across ten cameras, as-shot whites stay below 3 and
/// 1901-25000 K on the daylight/blackbody curve below 7, while the unlimited
/// magenta end reached several thousand.
pub(super) const MAX_WB_GAIN_RATIO: f64 = 8.0;

/// Margin kept above an as-shot white that already exceeds `MAX_WB_GAIN_RATIO`
/// (IR-converted bodies, unusual lamps), so the image stays adjustable around
/// its own white instead of sitting on the limit.
const AS_SHOT_GAIN_RATIO_HEADROOM: f64 = 1.25;

fn missing_second_green(model: &CameraWhiteBalanceModel, index: usize, row: [f32; 3]) -> bool {
    index == 3 && matches!(model.cdesc[index] as char, 'G' | 'g') && row == [0.0; 3]
}

/// Fixed slider ranges for this camera and as-shot white. Each is the usable
/// interval through the as-shot white with the other value held at its
/// as-shot setting, so neither range depends on the other slider.
pub(in crate::pipeline::raw_loader) fn white_balance_ranges(
    model: &CameraWhiteBalanceModel,
) -> Option<WhiteBalanceRanges> {
    // The UI asks for the ranges many times per frame (display, presets) and
    // every render asks again, but they only change with the model, and the
    // one-Kelvin temperature scan takes about 2 ms.
    thread_local! {
        static LAST: ModelMemo<(), Option<WhiteBalanceRanges>> = const { RefCell::new(None) };
    }
    memoized(&LAST, model, (), || {
        UsableWhiteBalance::new(model).slider_ranges()
    })
}

/// The white rendered for a selected temperature (K) and tint. Each value is
/// first limited to its own slider range. In the corners where both ranges
/// meet whites the camera cannot balance, the tint is then limited to the
/// usable whites at that temperature. Only the render is limited; the stored
/// selection stays as the user set it.
pub(in crate::pipeline::raw_loader) fn rendered_white_balance_temperature_tint(
    model: &CameraWhiteBalanceModel,
    temperature: f32,
    tint: f32,
) -> Option<(f32, f32)> {
    let (temperature, tint) = white_balance_ranges(model)?.clamp(temperature, tint);
    let (low, high) = UsableWhiteBalance::new(model).tint_bounds(temperature)?;
    Some((temperature, tint.clamp(low as f32, high as f32)))
}

/// Whites whose white-balance gains are usable: every balanced channel
/// responds positively and no gain exceeds another by more than
/// `max_gain_ratio`.
struct UsableWhiteBalance<'a> {
    model: &'a CameraWhiteBalanceModel,
    /// Camera channels that receive a white-balance gain.
    balanced: [bool; 4],
    max_gain_ratio: f64,
    as_shot: (f32, f32),
}

impl<'a> UsableWhiteBalance<'a> {
    fn new(model: &'a CameraWhiteBalanceModel) -> Self {
        let as_shot = as_shot_temperature_tint(model);
        let xyz_to_camera = xyz_to_camera_at(&model.color, as_shot.0);
        let balanced = std::array::from_fn(|index| {
            logical_rgb_channel(model.cdesc, index).is_some()
                && !missing_second_green(model, index, xyz_to_camera[index])
        });
        let mut usable = Self {
            model,
            balanced,
            max_gain_ratio: MAX_WB_GAIN_RATIO,
            as_shot,
        };
        if let Some(ratio) = usable.gain_ratio(as_shot.0, as_shot.1) {
            usable.max_gain_ratio = usable
                .max_gain_ratio
                .max(ratio * AS_SHOT_GAIN_RATIO_HEADROOM);
        }
        usable
    }

    fn balanced_rows(&self) -> impl Iterator<Item = usize> + '_ {
        (0..4).filter(|&index| self.balanced[index])
    }

    /// Ratio between the largest and the smallest gain balancing the white at
    /// `temperature` and `tint`, or `None` when a balanced channel does not
    /// respond positively.
    fn gain_ratio(&self, temperature: f32, tint: f32) -> Option<f64> {
        let xyz = white_xyz(temperature, tint)?;
        let camera = matrix::transform(xyz_to_camera_at(&self.model.color, temperature), xyz);
        let mut weakest = f64::INFINITY;
        let mut strongest = 0.0f64;
        for index in self.balanced_rows() {
            let response = camera[index];
            if !(response.is_finite() && response > MIN_WB_CAMERA_RESPONSE) {
                return None;
            }
            weakest = weakest.min(f64::from(response));
            strongest = strongest.max(f64::from(response));
        }
        (strongest > 0.0).then(|| strongest / weakest)
    }

    fn is_usable_at(&self, temperature: f32, tint: f32) -> bool {
        self.gain_ratio(temperature, tint)
            .is_some_and(|ratio| ratio <= self.max_gain_ratio)
    }

    fn slider_ranges(&self) -> Option<WhiteBalanceRanges> {
        let (temperature, tint) = self.as_shot;
        let (low, high) = self.tint_bounds(temperature)?;
        // The tolerance avoids losing a tick to the f32 representation of a
        // hard limit.
        let tick = (1.0 / TINT_PRECISION) as f32;
        let mut low = ((low * TINT_PRECISION - 1e-4).ceil() / TINT_PRECISION) as f32;
        let mut high = ((high * TINT_PRECISION + 1e-4).floor() / TINT_PRECISION) as f32;
        if !self.is_usable_at(temperature, low) {
            low += tick;
        }
        if !self.is_usable_at(temperature, high) {
            high -= tick;
        }
        if low > high
            || !self.is_usable_at(temperature, low)
            || !self.is_usable_at(temperature, high)
        {
            return None;
        }
        Some(WhiteBalanceRanges {
            temperature: self.temperature_range(temperature, tint)?,
            tint: low..=high,
        })
    }

    /// Exact bounds of the usable tints at `temperature`.
    fn tint_bounds(&self, temperature: f32) -> Option<(f64, f64)> {
        let temperature = temperature.clamp(MIN_TEMPERATURE_KELVIN, MAX_TEMPERATURE_KELVIN);
        // Every white at one temperature shares its matrix.
        let xyz_to_camera = xyz_to_camera_at(&self.model.color, temperature);
        let temperature = f64::from(temperature);
        // The uv of the white is affine in the tint, and so is XYZ scaled by
        // 2v: (3u, 2v, 4 - u - 10v). Row i then responds (P_i + Q_i t) / S(t)
        // with S(t) = 2v > 0, so every requirement on the responses becomes
        // a linear inequality a*t + b > 0.
        let neutral = temperature_tint_uv(temperature, 0.0);
        let unit = temperature_tint_uv(temperature, 1.0);
        let scaled_xyz = |[u, v]: [f64; 2]| [3.0 * u, 2.0 * v, 4.0 - u - 10.0 * v];
        let at_neutral = scaled_xyz(neutral);
        let per_tint: [f64; 3] =
            std::array::from_fn(|axis| scaled_xyz(unit)[axis] - at_neutral[axis]);
        let affine = |xyz: [f64; 3]| {
            xyz_to_camera.map(|row| {
                row.iter()
                    .zip(xyz)
                    .map(|(&weight, value)| f64::from(weight) * value)
                    .sum::<f64>()
            })
        };
        let responses = affine(at_neutral);
        let response_slopes = affine(per_tint);
        let (scale, scale_slope) = (at_neutral[1], per_tint[1]);
        let mut bounds = (
            f64::from(MIN_WHITE_BALANCE_TINT),
            f64::from(MAX_WHITE_BALANCE_TINT),
        );
        if !limit_tint(&mut bounds, scale_slope, scale) {
            return None;
        }
        let min_response = f64::from(MIN_WB_CAMERA_RESPONSE);
        for row in self.balanced_rows() {
            let (p, q) = (responses[row], response_slopes[row]);
            // Response above the minimum: P + Q t > min * S(t).
            if !limit_tint(
                &mut bounds,
                q - min_response * scale_slope,
                p - min_response * scale,
            ) {
                return None;
            }
            // Gain ratio limit: max_gain_ratio * response(row) > response(other).
            for other in self.balanced_rows().filter(|&other| other != row) {
                let (other_p, other_q) = (responses[other], response_slopes[other]);
                let ratio = self.max_gain_ratio;
                if !limit_tint(&mut bounds, ratio * q - other_q, ratio * p - other_p) {
                    return None;
                }
            }
        }
        (bounds.0 <= bounds.1).then_some(bounds)
    }

    /// Whole-Kelvin temperatures connected to `temperature` whose whites at
    /// `tint` are usable.
    fn temperature_range(&self, temperature: f32, tint: f32) -> Option<RangeInclusive<f32>> {
        if !self.is_usable_at(temperature, tint) {
            return None;
        }
        let usable = |kelvin: f32| {
            debug_assert_eq!(kelvin, kelvin.round());
            self.is_usable_at(kelvin, tint)
        };
        // Check the connected interval at the slider's one-Kelvin precision,
        // so the slider never crosses a hole in the usable whites.
        let mut low = temperature;
        let mut next = temperature.ceil() - 1.0;
        while next >= MIN_TEMPERATURE_KELVIN && usable(next) {
            low = next;
            next -= 1.0;
        }
        let mut high = temperature;
        next = temperature.floor() + 1.0;
        while next <= MAX_TEMPERATURE_KELVIN && usable(next) {
            high = next;
            next += 1.0;
        }
        Some(low..=high)
    }
}

/// Narrows `bounds` to the tints t with a*t + b > 0. Returns `false` when no
/// tint satisfies it.
fn limit_tint(bounds: &mut (f64, f64), a: f64, b: f64) -> bool {
    if !a.is_finite() || !b.is_finite() {
        return false;
    }
    if a > 0.0 {
        bounds.0 = bounds.0.max(-b / a);
    } else if a < 0.0 {
        bounds.1 = bounds.1.min(-b / a);
    } else if b <= 0.0 {
        return false;
    }
    true
}

pub(in crate::pipeline::raw_loader) fn temperature_tint_to_coefficients(
    model: &CameraWhiteBalanceModel,
    temperature: f32,
    tint: f32,
) -> Option<[f32; 4]> {
    let temperature = temperature.clamp(MIN_TEMPERATURE_KELVIN, MAX_TEMPERATURE_KELVIN);
    white_coefficients(model, temperature, white_xyz(temperature, tint)?)
}

/// Multipliers, in the model's channel order, that balance the white of
/// chromaticity `xy` (a DNG's AsShotWhiteXY), as the DNG SDK's
/// `dng_color_spec::SetWhiteXY` and `CameraWhite`: the camera's response
/// to the white through the matrices interpolated at the white's own
/// temperature. `None` for a chromaticity outside the CIE triangle or a
/// white the camera cannot balance.
pub(in crate::pipeline::raw_loader) fn xy_white_balance(
    model: &CameraWhiteBalanceModel,
    [x, y]: [f32; 2],
) -> Option<[f32; 4]> {
    if !(x.is_finite() && y.is_finite() && x > 0.0 && y > 0.0 && x + y < 1.0) {
        return None;
    }
    let xyz = [x / y, 1.0, (1.0 - x - y) / y];
    let (temperature, _) = uv_temperature_tint(xyz_to_uv(xyz)?)?;
    white_coefficients(model, temperature as f32, xyz)
}

/// Multipliers balancing the XYZ white `xyz` (Y = 1) through the matrices
/// at `temperature` (K), the white's own.
fn white_coefficients(
    model: &CameraWhiteBalanceModel,
    temperature: f32,
    xyz: [f32; 3],
) -> Option<[f32; 4]> {
    let matrix = xyz_to_camera_at(&model.color, temperature);
    let camera = matrix::transform(matrix, xyz);
    let mut coefficients = [1.0; 4];
    for index in 0..4 {
        if logical_rgb_channel(model.cdesc, index).is_none() {
            coefficients[index] = model.base_wb[index];
        } else if camera[index].is_finite() && camera[index] > MIN_WB_CAMERA_RESPONSE {
            coefficients[index] = 1.0 / camera[index];
        } else if missing_second_green(model, index, matrix[index]) {
            coefficients[index] = coefficients[1];
        } else {
            return None;
        }
    }
    Some(white_balance(coefficients, model.cdesc))
}

/// Temperature and tint of the white that `coefficients` balance.
pub(in crate::pipeline::raw_loader) fn temperature_tint_from_coefficients(
    color: &CameraColorModel,
    coefficients: [f32; 4],
) -> Option<(f32, f32)> {
    let mut camera_neutral = [0.0; 4];
    for index in 0..4 {
        let coefficient = coefficients[index];
        camera_neutral[index] = if coefficient.is_finite() && coefficient > 1e-8 {
            1.0 / coefficient
        } else {
            0.0
        };
    }
    xyz_temperature_tint(neutral_white_xyz(color, camera_neutral)?)
}

/// Passes of the white search in `neutral_white_xyz`, the DNG SDK's limit.
const MAX_NEUTRAL_PASSES: usize = 30;
/// Upper bound on bisection steps for `bisect_dual_illuminant_white_uv`
/// (terminates earlier once `mid as f32` hits an endpoint at `f32` ULP).
const MAX_WEIGHT_BISECTION_PASSES: usize = 32;

/// The XYZ white (Y = 1) that the camera records as `camera_neutral`, as the
/// DNG SDK's `dng_color_spec::NeutralToXY`. The matrices depend on the white,
/// so the search starts at D50 and moves to the white that the matrices at
/// the last white's temperature give, until it stops moving.
///
/// Fixed-point iteration can diverge into a 2-cycle when a dual-illuminant
/// DNG's two `ColorMatrix` entries have strongly different channel ratios
/// (for example, smartphone DNGs where `dg/dw <= -1`). Averaging the two
/// oscillating iterates in CIE 1960 `uv` chords across the curved Planckian
/// locus, adding a large spurious green tint and breaking the inverse of
/// `temperature_tint_to_coefficients`. When fixed-point iteration does not
/// converge, solve the scalar fixed point `g(w) = w` on `w in [0, 1]` by
/// bisection, which brackets a root whenever `g` is continuous on `[0, 1]`,
/// falling back to a coarse scan if an endpoint is singular.
fn neutral_white_xyz(color: &CameraColorModel, camera_neutral: [f32; 4]) -> Option<[f32; 3]> {
    // The SDK's tolerance on |dx| + |dy|, applied to CIE 1960 uv.
    const TOLERANCE: f64 = 1e-7;
    let white_for = |uv: [f64; 2]| {
        let (temperature, _) = uv_temperature_tint(uv)?;
        let camera_to_xyz = pseudoinverse(xyz_to_camera_at(color, temperature as f32));
        xyz_to_uv(matrix::transform(camera_to_xyz, camera_neutral))
    };
    let mut last = xyz_to_uv(DNG_PCS_D50_XYZ)?;
    let mut next = last;
    for _ in 0..MAX_NEUTRAL_PASSES {
        let Some(candidate) = white_for(last) else {
            return bisect_dual_illuminant_white_uv(color, camera_neutral).and_then(uv_to_xyz);
        };
        if (candidate[0] - last[0]).abs() + (candidate[1] - last[1]).abs() < TOLERANCE {
            return uv_to_xyz(candidate);
        }
        next = candidate;
        std::mem::swap(&mut last, &mut next);
    }
    if let Some(uv) = bisect_dual_illuminant_white_uv(color, camera_neutral) {
        return uv_to_xyz(uv);
    }
    // `last` and `next` hold the final two iterates (swapped at end of pass).
    uv_to_xyz([0.5 * (last[0] + next[0]), 0.5 * (last[1] + next[1])])
}

/// Solves `mired_weight(mired(M(w)^+ * camera_neutral)) = w` on `w in [0, 1]`
/// by bisection for a dual-illuminant DNG whose fixed-point iteration
/// oscillates.
fn bisect_dual_illuminant_white_uv(
    color: &CameraColorModel,
    camera_neutral: [f32; 4],
) -> Option<[f64; 2]> {
    const BRACKET_STEPS: usize = 16;
    const WEIGHT_TOLERANCE: f64 = 1e-7;
    let CameraColorModel::Dng {
        endpoints,
        analog_balance,
    } = color
    else {
        return None;
    };
    let (Some(first_cct), Some(second_cct)) = (endpoints[0].cct, endpoints[1].cct) else {
        return None;
    };
    let first_mired = 1_000_000.0 / f64::from(first_cct.max(1.0));
    let second_mired = 1_000_000.0 / f64::from(second_cct.max(1.0));
    let denom = second_mired - first_mired;
    if denom.abs() < 1e-8 {
        return None;
    }
    // Evaluate in mired via `uv_mired_tint` so whites bluer than infinite
    // Kelvin (`mired <= 0`) saturate cleanly to the hot endpoint instead of
    // leaving a `None` hole in `[0, 1]`.
    let eval = |weight: f64| -> Option<([f64; 2], f64)> {
        let xyz_to_camera = dng_xyz_to_camera(endpoints, *analog_balance, weight as f32);
        let uv = xyz_to_uv(matrix::transform(
            pseudoinverse(xyz_to_camera),
            camera_neutral,
        ))?;
        let (mired, _) = uv_mired_tint(uv)?;
        let next_weight = ((mired.max(0.0) - first_mired) / denom).clamp(0.0, 1.0);
        Some((uv, next_weight - weight))
    };

    // Prefer the full `[0, 1]` bracket when both endpoints evaluate, which
    // guarantees `residual(0) >= 0 >= residual(1)`. Fall back to a coarse scan
    // only if an endpoint is singular.
    let bracket = match (eval(0.0), eval(1.0)) {
        (Some((uv_lo, r_lo)), _) if r_lo.abs() < WEIGHT_TOLERANCE => return Some(uv_lo),
        (_, Some((uv_hi, r_hi))) if r_hi.abs() < WEIGHT_TOLERANCE => return Some(uv_hi),
        (Some((uv_lo, r_lo)), Some((uv_hi, r_hi))) if (r_lo > 0.0) != (r_hi > 0.0) => {
            Some(((0.0, uv_lo, r_lo), (1.0, uv_hi, r_hi)))
        }
        _ => {
            let mut prev: Option<(f64, [f64; 2], f64)> = None;
            let mut found = None;
            for step in 0..=BRACKET_STEPS {
                let weight = step as f64 / BRACKET_STEPS as f64;
                let Some((uv, residual)) = eval(weight) else {
                    prev = None;
                    continue;
                };
                if residual.abs() < WEIGHT_TOLERANCE {
                    return Some(uv);
                }
                if let Some((pw, puv, pr)) = prev {
                    if (pr > 0.0) != (residual > 0.0) {
                        found = Some(((pw, puv, pr), (weight, uv, residual)));
                        break;
                    }
                }
                prev = Some((weight, uv, residual));
            }
            found
        }
    };

    let ((mut lo, mut lo_uv, mut lo_res), (mut hi, mut hi_uv, mut hi_res)) = bracket?;
    for _ in 0..MAX_WEIGHT_BISECTION_PASSES {
        let mid = 0.5 * (lo + hi);
        if mid as f32 == lo as f32 || mid as f32 == hi as f32 {
            break;
        }
        let Some((uv_mid, residual)) = eval(mid) else {
            break;
        };
        if residual.abs() < WEIGHT_TOLERANCE {
            return Some(uv_mid);
        }
        if (residual > 0.0) == (lo_res > 0.0) {
            lo = mid;
            lo_uv = uv_mid;
            lo_res = residual;
        } else {
            hi = mid;
            hi_uv = uv_mid;
            hi_res = residual;
        }
    }
    Some(if lo_res.abs() <= hi_res.abs() {
        lo_uv
    } else {
        hi_uv
    })
}

/// Temperature (K) and tint of an XYZ white, each limited to its supported
/// range.
pub(in crate::pipeline::raw_loader) fn xyz_temperature_tint(xyz: [f32; 3]) -> Option<(f32, f32)> {
    if !xyz.iter().all(|value| value.is_finite()) {
        return None;
    }
    let (temperature, tint) = uv_temperature_tint(xyz_to_uv(xyz)?)?;
    Some((
        (temperature as f32).clamp(MIN_TEMPERATURE_KELVIN, MAX_TEMPERATURE_KELVIN),
        (tint as f32).clamp(MIN_WHITE_BALANCE_TINT, MAX_WHITE_BALANCE_TINT),
    ))
}
