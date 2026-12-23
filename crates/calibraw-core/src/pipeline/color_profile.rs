use anyhow::{anyhow, bail, Context, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::LazyLock;

mod dcp;
mod icc;

use crate::color_math::{
    linear_srgb_to_oklab, linear_srgb_to_rec2020, oklab_to_linear_srgb, rec2020_to_linear_srgb,
    srgb_encode,
};
use crate::matrix::transform;
use dcp::{
    as_shot_white_xy_from_tags, noise_profile_from_main_image, profile_from_tags,
    profile_identity_from_tags, TiffReader,
};

const PROFILE_TONE_LUT_SIZE: usize = 4096;
const MAX_DCP_TAG_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DCP_MAP_ENTRIES: usize = 1_000_000;
const MAX_DCP_TONE_POINTS: usize = 65_536;
pub(super) use icc::{convert_input_rgb_to_rec2020, input_transfer_table};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProfileEncoding {
    #[default]
    Linear,
    Srgb,
}

impl ProfileEncoding {
    fn from_tag(value: Option<u32>) -> Result<Self> {
        match value {
            None | Some(0) => Ok(Self::Linear),
            Some(1) => Ok(Self::Srgb),
            Some(other) => bail!("unsupported DCP profile-table encoding {other}"),
        }
    }

    pub fn shader_value(self) -> u32 {
        match self {
            Self::Linear => 0,
            Self::Srgb => 1,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HsvMap {
    pub divisions: [u32; 3],
    pub entries: Vec<[f32; 3]>,
    pub encoding: ProfileEncoding,
}

impl HsvMap {
    pub fn new(
        divisions: [u32; 3],
        entries: Vec<[f32; 3]>,
        encoding: ProfileEncoding,
    ) -> Result<Self> {
        let expected = checked_map_len(divisions)?;
        if entries.len() != expected {
            bail!(
                "DCP HSV map contains {} entries, expected {} for {:?}",
                entries.len(),
                expected,
                divisions
            );
        }
        if divisions[0] < 1 || divisions[1] < 2 || divisions[2] < 1 {
            bail!("invalid DCP HSV map dimensions {divisions:?}");
        }
        if entries.iter().flatten().any(|v| !v.is_finite()) {
            bail!("DCP HSV map contains a non-finite value");
        }
        let [hue_count, saturation_count, value_count] = divisions;
        for value in 0..value_count {
            for hue in 0..hue_count {
                let index = ((value * hue_count + hue) * saturation_count) as usize;
                if (entries[index][2] - 1.0).abs() > 1e-5 {
                    bail!(
                        "DCP HSV map zero-saturation entry has value scale {}, expected 1",
                        entries[index][2]
                    );
                }
            }
        }
        Ok(Self {
            divisions,
            entries,
            encoding,
        })
    }

    fn interpolate(a: &Self, b: &Self, weight: f32) -> Option<Self> {
        if a.divisions != b.divisions || a.encoding != b.encoding {
            return None;
        }
        let t = weight.clamp(0.0, 1.0);
        let entries = a
            .entries
            .iter()
            .zip(&b.entries)
            .map(|(left, right)| {
                [
                    left[0] + (right[0] - left[0]) * t,
                    left[1] + (right[1] - left[1]) * t,
                    left[2] + (right[2] - left[2]) * t,
                ]
            })
            .collect();
        Some(Self {
            divisions: a.divisions,
            entries,
            encoding: a.encoding,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct ToneCurve {
    pub points: Vec<[f32; 2]>,
}

impl ToneCurve {
    pub fn new(points: Vec<[f32; 2]>) -> Result<Self> {
        if points.iter().flatten().any(|v| !v.is_finite()) {
            bail!("DCP tone curve contains a non-finite value");
        }
        if points.len() < 2 {
            bail!("DCP tone curve needs at least two points");
        }
        if points
            .iter()
            .any(|point| !(0.0..=1.0).contains(&point[0]) || !(0.0..=1.0).contains(&point[1]))
        {
            bail!("DCP tone-curve coordinates must be in the 0..1 range");
        }
        if points.windows(2).any(|pair| pair[1][0] <= pair[0][0]) {
            bail!("DCP tone-curve x coordinates must be stored in strictly increasing order");
        }
        Ok(Self { points })
    }

    pub fn sampled_lut(&self, size: usize) -> Vec<f32> {
        let size = size.max(2);
        let points = &self.points;
        let second_derivatives = natural_cubic_second_derivatives(points);
        (0..size)
            .map(|index| {
                let x = index as f32 / (size - 1) as f32;
                sample_natural_cubic(points, &second_derivatives, x)
            })
            .collect()
    }
}

#[derive(Clone, Debug, Default)]
pub struct DcpMatrixSet {
    pub illuminant: Option<u16>,
    pub color_matrix: Option<[[f32; 3]; 4]>,
    pub camera_calibration: Option<[[f32; 4]; 4]>,
    pub forward_matrix: Option<[[f32; 4]; 3]>,
}

#[derive(Clone, Debug, Default)]
pub struct DcpProfileIdentity {
    pub name: Option<String>,
    pub camera_model: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct DcpProfile {
    pub name: Option<String>,
    pub camera_model: Option<String>,
    pub camera_calibration_signature: Option<String>,
    pub calibration_signature: Option<String>,
    pub matrices: [DcpMatrixSet; 2],
    pub hue_sat_maps: [Option<HsvMap>; 2],
    pub look_table: Option<HsvMap>,
    pub tone_curve: Option<ToneCurve>,
    pub baseline_exposure_offset: f32,
}

impl DcpProfile {
    pub fn identity_from_path(path: &Path) -> Result<Option<DcpProfileIdentity>> {
        let Some(mut tiff) = open_profile_tiff(path)? else {
            return Ok(None);
        };
        let tags = tiff.read_primary_ifd()?;
        let Some((name, camera_model)) = profile_identity_from_tags(&mut tiff, &tags)? else {
            return Ok(None);
        };
        Ok(Some(DcpProfileIdentity { name, camera_model }))
    }

    pub fn from_path(path: &Path) -> Result<Option<Self>> {
        let Some(mut tiff) = open_profile_tiff(path)? else {
            return Ok(None);
        };
        let tags = tiff.read_primary_ifd()?;
        profile_from_tags(&mut tiff, &tags)
    }

    pub fn calibration_is_compatible(&self) -> bool {
        self.camera_calibration_signature
            .as_deref()
            .unwrap_or_default()
            == self.calibration_signature.as_deref().unwrap_or_default()
    }

    /// Whether it renders a photo otherwise than its matrices alone do.
    pub fn has_look(&self) -> bool {
        self.hue_sat_maps.iter().any(Option::is_some)
            || self.look_table.is_some()
            || self.tone_curve.is_some()
            || self.baseline_exposure_offset != 0.0
    }

    pub fn interpolated_hue_sat_map(&self, weight: f32) -> Option<HsvMap> {
        match (&self.hue_sat_maps[0], &self.hue_sat_maps[1]) {
            (Some(a), Some(b)) => HsvMap::interpolate(a, b, weight)
                .or_else(|| Some(if weight < 0.5 { a.clone() } else { b.clone() })),
            (Some(map), None) | (None, Some(map)) => Some(map.clone()),
            (None, None) => None,
        }
    }
}

/// The AsShotWhiteXY chromaticity of the DNG at `path`, read with the same
/// primary-IFD parser as its embedded profile; `None` for a file without
/// the tag or that is not a TIFF.
pub(crate) fn dng_as_shot_white_xy(path: &Path) -> Result<Option<[f32; 2]>> {
    let Some(mut tiff) = open_profile_tiff(path)? else {
        return Ok(None);
    };
    let tags = tiff.read_primary_ifd()?;
    as_shot_white_xy_from_tags(&mut tiff, &tags)
}

/// The NoiseProfile the DNG at `path` declares for its main image
/// ([`noise_profile_from_main_image`]); `None` for a file without a usable one or that
/// is not a TIFF.
pub(crate) fn dng_noise_profile(path: &Path) -> Result<Option<[(f32, f32); 3]>> {
    let Some(mut tiff) = open_profile_tiff(path)? else {
        return Ok(None);
    };
    noise_profile_from_main_image(&mut tiff)
}

fn open_profile_tiff(path: &Path) -> Result<Option<TiffReader>> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut signature = [0u8; 4];
    if file.read_exact(&mut signature).is_err() {
        return Ok(None);
    }
    if !matches!(
        &signature,
        b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+" | b"IIRC" | b"MMCR"
    ) {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(0))?;
    TiffReader::new(file).map(Some)
}

#[derive(Clone, Debug, Default)]
pub struct CameraProfile {
    pub name: Option<String>,
    pub profile_exposure_offset_ev: f32,
    pub default_exposure_ev: f32,
    pub hue_sat_maps: [Option<HsvMap>; 2],
    pub look_table: Option<HsvMap>,
    pub tone_curve: Option<ToneCurve>,
    pub interpolation_weight: f32,
    pub embedded_camera_icc: Option<Vec<u8>>,
}

impl CameraProfile {
    pub fn from_dcp(dcp: DcpProfile, interpolation_weight: f32) -> Self {
        let maps_are_compatible = match (&dcp.hue_sat_maps[0], &dcp.hue_sat_maps[1]) {
            (Some(first), Some(second)) => {
                first.divisions == second.divisions && first.encoding == second.encoding
            }
            _ => true,
        };
        let fallback_map = (!maps_are_compatible)
            .then(|| dcp.interpolated_hue_sat_map(interpolation_weight))
            .flatten();
        let hue_sat_maps = if maps_are_compatible {
            dcp.hue_sat_maps
        } else {
            [fallback_map, None]
        };
        Self {
            name: dcp.name,
            profile_exposure_offset_ev: dcp.baseline_exposure_offset,
            default_exposure_ev: dcp.baseline_exposure_offset,
            hue_sat_maps,
            look_table: dcp.look_table,
            tone_curve: dcp.tone_curve,
            interpolation_weight: interpolation_weight.clamp(0.0, 1.0),
            embedded_camera_icc: None,
        }
    }

    pub fn gpu_layout(&self) -> ProfileGpuLayout {
        ProfileGpuLayout::new(self)
    }

    pub fn gpu_data(&self) -> ProfileGpuData {
        ProfileGpuData::new(self)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ProfileGpuLayout {
    pub hue_sat: [u32; 4],
    pub hue_sat_2: [u32; 4],
    pub look: [u32; 4],
    pub tone: [u32; 4],
    pub flags: [u32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct CameraCharacterizationGpuStage {
    pub hue_sat: [u32; 4],
    pub hue_sat_2: [u32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct OptionalLookGpuStage {
    pub look_table: [u32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct ViewTransformGpuStage {
    pub profile_tone: [u32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct ProfileGpuStages {
    pub characterization: CameraCharacterizationGpuStage,
    pub optional_look: OptionalLookGpuStage,
    pub view: ViewTransformGpuStage,
}

impl ProfileGpuLayout {
    pub fn stages(self) -> ProfileGpuStages {
        ProfileGpuStages {
            characterization: CameraCharacterizationGpuStage {
                hue_sat: self.hue_sat,
                hue_sat_2: self.hue_sat_2,
            },
            optional_look: OptionalLookGpuStage {
                look_table: self.look,
            },
            view: ViewTransformGpuStage {
                profile_tone: self.tone,
            },
        }
    }

    fn new(profile: &CameraProfile) -> Self {
        let mut offset = 1u32;
        let hue_sat = if let Some(map) = &profile.hue_sat_maps[0] {
            let out = [map.divisions[0], map.divisions[1], map.divisions[2], offset];
            offset += map.entries.len() as u32;
            out
        } else if let Some(map) = &profile.hue_sat_maps[1] {
            let out = [map.divisions[0], map.divisions[1], map.divisions[2], offset];
            offset += map.entries.len() as u32;
            out
        } else {
            [0; 4]
        };
        let hue_sat_2 = if profile.hue_sat_maps[0].is_some() {
            if let Some(map) = &profile.hue_sat_maps[1] {
                let out = [map.divisions[0], map.divisions[1], map.divisions[2], offset];
                offset += map.entries.len() as u32;
                out
            } else {
                [0; 4]
            }
        } else {
            [0; 4]
        };
        let look = if let Some(map) = &profile.look_table {
            let out = [map.divisions[0], map.divisions[1], map.divisions[2], offset];
            offset += map.entries.len() as u32;
            out
        } else {
            [0; 4]
        };
        let tone = if profile.tone_curve.is_some() {
            [PROFILE_TONE_LUT_SIZE as u32, offset, 0, 0]
        } else {
            [0; 4]
        };
        let flags = [
            profile
                .hue_sat_maps
                .iter()
                .flatten()
                .next()
                .map_or(0, |map| map.encoding.shader_value()),
            profile
                .look_table
                .as_ref()
                .map_or(0, |map| map.encoding.shader_value()),
            profile.default_exposure_ev.to_bits(),
            0,
        ];
        Self {
            hue_sat,
            hue_sat_2,
            look,
            tone,
            flags,
        }
    }
}

pub struct ProfileGpuData {
    pub layout: ProfileGpuLayout,
    pub words: Vec<[f32; 4]>,
}

impl ProfileGpuData {
    fn new(profile: &CameraProfile) -> Self {
        let layout = profile.gpu_layout();
        let mut words = Vec::new();
        words.push(layout.hue_sat_2.map(f32::from_bits));
        if let Some(map) = profile.hue_sat_maps[0]
            .as_ref()
            .or(profile.hue_sat_maps[1].as_ref())
        {
            words.extend(
                map.entries
                    .iter()
                    .map(|entry| [entry[0], entry[1], entry[2], 0.0]),
            );
        }
        if profile.hue_sat_maps[0].is_some() {
            if let Some(map) = &profile.hue_sat_maps[1] {
                words.extend(
                    map.entries
                        .iter()
                        .map(|entry| [entry[0], entry[1], entry[2], 0.0]),
                );
            }
        }
        if let Some(map) = &profile.look_table {
            words.extend(
                map.entries
                    .iter()
                    .map(|entry| [entry[0], entry[1], entry[2], 0.0]),
            );
        }
        if let Some(curve) = &profile.tone_curve {
            words.extend(
                curve
                    .sampled_lut(PROFILE_TONE_LUT_SIZE)
                    .into_iter()
                    .map(|value| [value, 0.0, 0.0, 0.0]),
            );
        }
        Self { layout, words }
    }

    pub fn validate(&self) -> Result<()> {
        if self.words.is_empty() {
            bail!("GPU profile buffer must contain its metadata word");
        }

        let mut cursor = 1usize;
        cursor = validate_profile_map_region(
            "primary HueSat map",
            self.layout.hue_sat,
            cursor,
            self.words.len(),
        )?;
        cursor = validate_profile_map_region(
            "secondary HueSat map",
            self.layout.hue_sat_2,
            cursor,
            self.words.len(),
        )?;
        cursor =
            validate_profile_map_region("look table", self.layout.look, cursor, self.words.len())?;

        if self.layout.tone[0] == 0 {
            if self.layout.tone != [0; 4] {
                bail!("disabled profile tone curve has non-zero layout metadata");
            }
        } else {
            let offset = self.layout.tone[1] as usize;
            let count = self.layout.tone[0] as usize;
            if offset != cursor {
                bail!("profile tone curve starts at {offset}, expected {cursor}");
            }
            cursor = cursor
                .checked_add(count)
                .ok_or_else(|| anyhow!("profile tone curve range overflows"))?;
            if cursor > self.words.len() {
                bail!("profile tone curve extends past the packed GPU buffer");
            }
        }

        if cursor != self.words.len() {
            bail!(
                "packed GPU profile contains {} words; layout requires {cursor}",
                self.words.len()
            );
        }
        Ok(())
    }
}

fn validate_profile_map_region(
    label: &str,
    layout: [u32; 4],
    expected_offset: usize,
    total_words: usize,
) -> Result<usize> {
    if layout[0..3] == [0, 0, 0] {
        if layout[3] != 0 {
            bail!("disabled {label} has a non-zero offset");
        }
        return Ok(expected_offset);
    }
    if layout[0..3].contains(&0) {
        bail!("{label} has a zero dimension");
    }
    let offset = layout[3] as usize;
    if offset != expected_offset {
        bail!("{label} starts at {offset}, expected {expected_offset}");
    }
    let count = checked_map_len([layout[0], layout[1], layout[2]])?;
    let end = offset
        .checked_add(count)
        .ok_or_else(|| anyhow!("{label} range overflows"))?;
    if end > total_words {
        bail!("{label} extends past the packed GPU buffer");
    }
    Ok(end)
}

fn checked_map_len(divisions: [u32; 3]) -> Result<usize> {
    let entries = divisions
        .into_iter()
        .try_fold(1usize, |acc, value| acc.checked_mul(value as usize))
        .ok_or_else(|| anyhow!("DCP HSV map dimensions overflow"))?;
    if entries > MAX_DCP_MAP_ENTRIES {
        bail!("DCP HSV map contains {entries} entries; the safe limit is {MAX_DCP_MAP_ENTRIES}");
    }
    Ok(entries)
}

fn natural_cubic_second_derivatives(points: &[[f32; 2]]) -> Vec<f64> {
    let count = points.len();
    let mut second = vec![0.0f64; count];
    if count <= 2 {
        return second;
    }

    let mut rhs = vec![0.0f64; count];
    for index in 1..count - 1 {
        let x_prev = points[index - 1][0] as f64;
        let x = points[index][0] as f64;
        let x_next = points[index + 1][0] as f64;
        let span = x_next - x_prev;
        let sigma = (x - x_prev) / span;
        let pivot = sigma * second[index - 1] + 2.0;
        second[index] = (sigma - 1.0) / pivot;

        let slope_next = (points[index + 1][1] as f64 - points[index][1] as f64) / (x_next - x);
        let slope_prev = (points[index][1] as f64 - points[index - 1][1] as f64) / (x - x_prev);
        rhs[index] = (6.0 * (slope_next - slope_prev) / span - sigma * rhs[index - 1]) / pivot;
    }

    for index in (0..count - 1).rev() {
        second[index] = second[index] * second[index + 1] + rhs[index];
    }
    second
}

fn sample_natural_cubic(points: &[[f32; 2]], second: &[f64], x: f32) -> f32 {
    if x <= points[0][0] {
        return points[0][1];
    }
    let last = points.len() - 1;
    if x >= points[last][0] {
        return points[last][1];
    }

    let upper = points.partition_point(|point| point[0] <= x);
    let lower = upper.saturating_sub(1).min(last - 1);
    let upper = lower + 1;
    let x0 = points[lower][0] as f64;
    let x1 = points[upper][0] as f64;
    let width = x1 - x0;
    let a = (x1 - x as f64) / width;
    let b = (x as f64 - x0) / width;
    let value = a * points[lower][1] as f64
        + b * points[upper][1] as f64
        + ((a * a * a - a) * second[lower] + (b * b * b - b) * second[upper]) * width * width / 6.0;
    value as f32
}

/// [`gamut_reach`] of sRGB.
static SRGB_REACH: LazyLock<[f32; 3]> = LazyLock::new(|| gamut_reach(rec2020_to_linear_srgb));

/// Linear Rec.2020 as non-negative linear sRGB of any brightness, its chroma
/// moved into sRGB by [`compress_gamut_distances`].
/// [`unlimited_srgb_to_linear_rec2020`] undoes it.
pub(super) fn linear_rec2020_to_unlimited_srgb(rgb: [f32; 3]) -> [f32; 3] {
    compress_gamut_distances(rec2020_to_linear_srgb(rgb), *SRGB_REACH)
}

/// Undoes [`linear_rec2020_to_unlimited_srgb`].
pub(super) fn unlimited_srgb_to_linear_rec2020(rgb: [f32; 3]) -> [f32; 3] {
    linear_srgb_to_rec2020(expand_gamut_distances(rgb, *SRGB_REACH))
}

/// Encodes display-linear Rec.2020 as sRGB: compressed into the sRGB cube by
/// [`compress_display_brightness`] and then [`compress_gamut_distances`], and
/// encoded and clamped to `[0, 1]`. Brightness comes first because it reads
/// the colour's OKLab lightness, which lifting a negative channel would raise,
/// whitening bright saturated light; the distance compression never raises
/// the largest channel, so the colour stays within white. Mirrors
/// `apply_output_encoding` in profile.wgsl so exports match the preview.
pub(super) fn display_linear_rec2020_to_linear_srgb(rgb: [f32; 3]) -> [f32; 3] {
    let within_white = compress_display_brightness(rec2020_to_linear_srgb(rgb), rgb_fits_display);
    compress_gamut_distances(within_white, *SRGB_REACH)
}

pub(super) fn display_linear_rec2020_to_srgb(rgb: [f32; 3]) -> [f32; 3] {
    display_linear_rec2020_to_linear_srgb(rgb).map(srgb_encode)
}

/// Channel distances from the achromatic axis up to this are kept exactly by
/// [`compress_gamut_distances`]: colours whose smallest channel is at least a
/// tenth of their largest.
const DISPLAY_GAMUT_THRESHOLD: f32 = 0.9;
/// Distances this far past the threshold already map to the limit in f32; the
/// cap keeps the cube of the excess finite when the largest channel is nearly
/// zero.
const DISPLAY_GAMUT_MAX_EXCESS: f32 = 1.0e4;

/// The farthest a non-negative Rec.2020 colour lies from the achromatic axis
/// in each channel of a target RGB space: the largest `(max - c) / max` over
/// the Rec.2020 gamut, at least 1. `rec2020_to_target` is the linear map into
/// the target. The distance does not change with brightness and, while one
/// channel stays the largest, is a ratio of linear functions, so over the cone
/// of Rec.2020 primaries it peaks at a primary or where two target channels tie
/// on an edge between primaries; only those points are evaluated.
pub(super) fn gamut_reach(rec2020_to_target: impl Fn([f32; 3]) -> [f32; 3]) -> [f32; 3] {
    let primaries = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(&rec2020_to_target);
    let pairs = [(0, 1), (0, 2), (1, 2)];
    let ties = pairs.into_iter().flat_map(|(start, end)| {
        pairs.into_iter().filter_map(move |(a, b)| {
            let from = primaries[start][a] - primaries[start][b];
            let to = primaries[end][a] - primaries[end][b];
            let along = from / (from - to);
            (from != to && along > 0.0 && along < 1.0).then(|| {
                std::array::from_fn(|c| {
                    primaries[start][c] + along * (primaries[end][c] - primaries[start][c])
                })
            })
        })
    });
    let mut reach = [1.0_f32; 3];
    for rgb in primaries.into_iter().chain(ties) {
        let achromatic = rgb[0].max(rgb[1]).max(rgb[2]);
        if achromatic > 0.0 {
            for (limit, value) in reach.iter_mut().zip(rgb) {
                *limit = limit.max((achromatic - value) / achromatic);
            }
        }
    }
    reach
}

/// Moves the out-of-gamut chroma of linear RGB `rgb` into its unit cube's
/// non-negative range, with the curve of ACES Reference Gamut Compression
/// (Academy, ACES RGC specification). Each channel's distance from the largest
/// channel, `d = (max - c) / max`, is 0 on the achromatic axis and 1 on the
/// boundary. Distances up to [`DISPLAY_GAMUT_THRESHOLD`] `t` are kept exactly;
/// larger ones follow `t + s·x / (1 + x³)^(1/3)` with `x = (d - t) / s`, where
/// `s` maps the channel's `reach` ([`gamut_reach`]) to 1. Every distance is
/// then scaled by the smallest ratio any channel's curve asks for, so the
/// colour moves straight towards the grey of its largest channel, as when
/// white light is added, and keeps its dominant wavelength; the whole Rec.2020
/// gamut lands inside and keeps its saturation order. The power 3 matches the
/// scene compression (`compress_scene_gamut` in color.wgsl).
///
/// Moving each channel by its own curve, as ACES does, turns cyan, azure and
/// green by up to 23° of OKLab hue. A map at constant OKLab hue is
/// ill-conditioned at the cube's corners: next to sRGB blue its largest chroma
/// at a given lightness halves within 5° of hue, so noise around the hue of a
/// neon blue flips pixels between saturated blue and dull teal. Lines to the
/// grey meet the cube's faces without corners, and Rec.2020 blue renders at
/// sRGB blue's hue. The largest channel is kept, and the map is scale
/// invariant.
pub(super) fn compress_gamut_distances(rgb: [f32; 3], reach: [f32; 3]) -> [f32; 3] {
    let achromatic = rgb[0].max(rgb[1]).max(rgb[2]);
    // Without a positive channel there is no colour to keep.
    if achromatic <= 0.0 {
        return rgb;
    }
    let distances = rgb.map(|value| (achromatic - value) / achromatic);
    let factor = distances
        .into_iter()
        .zip(reach)
        .filter(|&(distance, _)| distance > DISPLAY_GAMUT_THRESHOLD)
        .map(|(distance, limit)| compress_gamut_distance(distance, limit) / distance)
        .fold(1.0_f32, f32::min);
    if factor >= 1.0 {
        return rgb;
    }
    distances.map(|distance| achromatic - factor * distance * achromatic)
}

/// Undoes [`compress_gamut_distances`] for a non-negative `rgb`. That map scales
/// all distances by the smallest ratio a channel's curve asks for. The channel
/// that set the ratio lies on its curve and every other one at or below its own,
/// so the largest ratio the inverse curves ask for is the reciprocal.
fn expand_gamut_distances(rgb: [f32; 3], reach: [f32; 3]) -> [f32; 3] {
    let achromatic = rgb[0].max(rgb[1]).max(rgb[2]);
    if achromatic <= 0.0 {
        return rgb;
    }
    let distances = rgb.map(|value| (achromatic - value) / achromatic);
    let factor = distances
        .into_iter()
        .zip(reach)
        .filter(|&(distance, _)| distance > DISPLAY_GAMUT_THRESHOLD)
        .map(|(distance, limit)| expand_gamut_distance(distance, limit) / distance)
        .fold(1.0_f32, f32::max);
    if factor <= 1.0 {
        return rgb;
    }
    distances.map(|distance| achromatic - factor * distance * achromatic)
}

/// The scale `s` of [`compress_gamut_distances`]' curve that takes `limit`,
/// above 1, to 1.
fn gamut_curve_scale(limit: f32) -> f32 {
    // Solving t + span / (1 + (span / s)³)^(1/3) = 1 for s, span = limit - t.
    let span = limit - DISPLAY_GAMUT_THRESHOLD;
    span / ((span / (1.0 - DISPLAY_GAMUT_THRESHOLD)).powi(3) - 1.0).cbrt()
}

/// Undoes [`compress_gamut_distance`] for a distance up to 1, which it takes to
/// `limit`.
fn expand_gamut_distance(distance: f32, limit: f32) -> f32 {
    let threshold = DISPLAY_GAMUT_THRESHOLD;
    if distance <= threshold || limit <= 1.0 + 1e-6 {
        return distance;
    }
    let scale = gamut_curve_scale(limit);
    let compressed = (distance.min(1.0) - threshold) / scale;
    (threshold + scale * compressed / (1.0 - compressed.powi(3)).cbrt()).min(limit)
}

/// One channel's distance through [`compress_gamut_distances`]' curve, which
/// takes `limit` to 1. A limit of 1 (a channel no Rec.2020 colour leaves)
/// keeps every distance.
fn compress_gamut_distance(distance: f32, limit: f32) -> f32 {
    let threshold = DISPLAY_GAMUT_THRESHOLD;
    if distance <= threshold || limit <= 1.0 + 1e-6 {
        return distance;
    }
    let scale = gamut_curve_scale(limit);
    let excess = ((distance - threshold) / scale).min(DISPLAY_GAMUT_MAX_EXCESS);
    threshold + scale * excess / (1.0 + excess.powi(3)).cbrt()
}

/// Rolls colours brighter than a display (a channel above 1) back into it, for
/// linear sRGB `rgb`; `fits` reports whether a linear sRGB colour stays at or
/// below 1 in every channel of the display. They keep their OKLab lightness
/// (clamped to `[0, 1]`) and hue while their chroma rolls off softly towards
/// the boundary from a knee at 0.90 of it, so colours that fit with room to
/// spare up to the knee are returned unchanged. Negative channels are left to
/// [`compress_gamut_distances`]. The result is linear sRGB, possibly outside
/// sRGB's own gamut when the display's is wider.
pub(super) fn compress_display_brightness(
    rgb: [f32; 3],
    fits: impl Fn([f32; 3]) -> bool,
) -> [f32; 3] {
    let lab = linear_srgb_to_oklab(rgb);
    let lightness = lab[0].clamp(0.0, 1.0);
    let chroma = lab[1].hypot(lab[2]);
    if chroma <= 1e-9 {
        return oklab_to_linear_srgb([lightness, 0.0, 0.0]);
    }
    let hue = [lab[1] / chroma, lab[2] / chroma];
    let knee_chroma = chroma / 0.90;
    let knee_probe = oklab_to_linear_srgb([lightness, hue[0] * knee_chroma, hue[1] * knee_chroma]);
    if (lightness - lab[0]).abs() <= 1e-7 && fits(rgb) && fits(knee_probe) {
        return rgb;
    }
    let boundary = display_brightness_boundary(lightness, hue, knee_chroma, &fits);
    let compressed = perceptual_soft_chroma(chroma, boundary);
    oklab_to_linear_srgb([lightness, hue[0] * compressed, hue[1] * compressed])
}

/// Whether no channel of linear RGB `rgb` exceeds 1. Negative channels are
/// [`compress_gamut_distances`]' concern, and the encoders clamp what is left.
pub(super) fn rgb_fits_display(rgb: [f32; 3]) -> bool {
    rgb[0].max(rgb[1]).max(rgb[2]) <= 1.000_000_1
}

fn perceptual_soft_chroma(requested: f32, boundary: f32) -> f32 {
    if boundary <= 1e-8 {
        return 0.0;
    }
    let chroma = requested.max(0.0);
    let knee = boundary * 0.90;
    if chroma <= knee {
        return chroma;
    }
    let span = (boundary - knee).max(1e-8);
    (knee + span * (1.0 - (-(chroma - knee) / span).exp())).min(boundary * 0.999_95)
}

/// The chroma at `lightness` and `hue` where a colour stops fitting the
/// display, searched by bisection below `knee_chroma`: the caller compresses
/// only colours whose knee probe does not fit, so the boundary lies below it.
/// The grey at the clamped lightness always fits.
fn display_brightness_boundary(
    lightness: f32,
    hue: [f32; 2],
    knee_chroma: f32,
    fits: &impl Fn([f32; 3]) -> bool,
) -> f32 {
    let mut low = 0.0;
    let mut high = knee_chroma;
    for _ in 0..12 {
        let middle = 0.5 * (low + high);
        let probe = oklab_to_linear_srgb([lightness, hue[0] * middle, hue[1] * middle]);
        if fits(probe) {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}
