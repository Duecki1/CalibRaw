// SPDX-License-Identifier: GPL-3.0-or-later
// Highlight reconstruction includes adaptations from darktable 5.6.0.
// Copyright (C) 2010-2026 darktable developers.
// Copyright (C) 2026 CalibRaw contributors (Rust adaptation).

use super::basicadj::{
    temperature_kelvin_from_offset, temperature_offset_from_kelvin, white_balance_tint_from_offset,
    white_balance_tint_offset, ExposureParams, HighlightReconstructionMethod, WhiteBalance,
    GLOBAL_TEMPERATURE_LIMIT, GLOBAL_TINT_OFFSET_LIMIT,
};
use super::chromatic_aberration::LateralChromaticAberration;
use super::color_profile::CameraProfile;
use super::exif_metadata::{ExifSummary, PreservedExifField};
use super::geometry::LensGeometryMap;
use super::lens_shading::{LensShadingMap, LensVignetting};
use super::noise::NoiseProfile;
use super::source_format::RenderedImageFormat;
use super::white_balance_presets::WhiteBalancePreset;
#[cfg(not(libraw_available))]
use anyhow::anyhow;
use anyhow::{Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::ops::{Index, RangeInclusive};
use std::path::Path;
use std::sync::{Arc, RwLock};

mod binned_sensor;
mod compact_pixel_map;
mod highlight_model;
mod profile_choice;
mod profile_color;
mod raster_clipping;
mod sensor_samples;
mod sensor_saturation;
mod white_balance;
pub use binned_sensor::{BinnedClipping, BinnedSensor};
pub use compact_pixel_map::*;
pub use highlight_model::*;
pub use profile_choice::CameraProfileChoice;
pub use profile_color::{ProfileColor, ProfileColorSource};
pub use raster_clipping::{LinearSampleFormat, RasterClipping};
pub use sensor_samples::SensorSamples;
pub use sensor_saturation::SensorSaturation;

/// A RAW format CalibRaw recognises but never decodes, so the user can be told
/// why instead of being shown the generic "unsupported RAW" notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusedFormat {
    /// Nikon HE/HE* RAW (intoPIX TicoRAW). Its codec is patent-licensed, so
    /// every LibRaw build compiles `packaging/libraw/nikonhe-disabled.cpp` in
    /// place of LibRaw's decoder.
    NikonHighEfficiency,
}

#[derive(Debug)]
struct UnsupportedRawFormat {
    detail: String,
    refused: Option<RefusedFormat>,
}

impl fmt::Display for UnsupportedRawFormat {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.detail)
    }
}

impl std::error::Error for UnsupportedRawFormat {}

/// The error for a file in a format CalibRaw refuses to decode. It also counts
/// as an unsupported format for [`is_unsupported_raw_error`].
pub(super) fn refused_format_error(format: RefusedFormat, detail: String) -> anyhow::Error {
    anyhow::Error::new(UnsupportedRawFormat {
        detail,
        refused: Some(format),
    })
}

/// Reports whether a decoder failure has been explicitly categorized as an
/// unsupported RAW format. Callers should not infer this from display text.
pub fn is_unsupported_raw_error(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.downcast_ref::<UnsupportedRawFormat>().is_some())
}

/// The format CalibRaw refuses to decode, when that is why decoding failed.
pub fn refused_format(error: &anyhow::Error) -> Option<RefusedFormat> {
    error.chain().find_map(|cause| {
        cause
            .downcast_ref::<UnsupportedRawFormat>()
            .and_then(|unsupported| unsupported.refused)
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraProfileMode {
    MatrixOnly,
    DcpProfiles,
    #[default]
    Automatic,
}

impl CameraProfileMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::MatrixOnly => "Embedded matrix only",
            Self::DcpProfiles => "Use DCP profiles",
            Self::Automatic => "Automatic",
        }
    }

    pub const fn cache_key(self) -> &'static str {
        match self {
            Self::MatrixOnly => "matrix",
            Self::DcpProfiles => "dcp",
            Self::Automatic => "auto",
        }
    }

    /// Whether a photo without a chosen profile takes one that matches it.
    pub const fn uses_dcp_by_default(self) -> bool {
        matches!(self, Self::DcpProfiles)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraProfileCandidate {
    /// A DCP or the DNG's own profile.
    pub choice: CameraProfileChoice,
    pub name: String,
}

/// Sensor RAW (and TIFF) extensions. Rendered JPEG/PNG extensions live in
/// [`super::SUPPORTED_RENDERED_EXTENSIONS`]; use
/// [`super::is_supported_image_path`] to ask whether CalibRaw opens a file.
pub const SUPPORTED_RAW_EXTENSIONS: &[&str] = &[
    "3fr", "ari", "arw", "bay", "bmq", "cap", "cine", "cr2", "cr3", "crw", "cs1", "dc2", "dcr",
    "dcs", "dng", "drf", "eip", "erf", "fff", "gpr", "iiq", "k25", "kc2", "kdc", "mdc", "mef",
    "mos", "mrw", "nef", "nefx", "nrw", "obm", "orf", "pef", "ptx", "pxn", "qtk", "raf", "raw",
    "rdc", "rw2", "rwl", "rwz", "sr2", "srf", "srw", "sti", "tif", "tiff",
];

pub fn is_supported_raw_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            SUPPORTED_RAW_EXTENSIONS
                .iter()
                .any(|supported| extension.eq_ignore_ascii_case(supported))
        })
}

/// An sRGB RGBA8 library preview of any supported photo, RAW or rendered.
#[derive(Clone, Debug)]
pub struct RawThumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub const MAX_RAW_EDGE: u32 = 32_768;
/// Largest decoded image of any kind. The 210 MP cap covers high-resolution
/// phone captures; a scene-linear raster costs 12 bytes per pixel in memory.
#[cfg(target_os = "android")]
pub const MAX_RAW_PIXELS: u64 = 210_000_000;
#[cfg(not(target_os = "android"))]
pub const MAX_RAW_PIXELS: u64 = 200_000_000;
#[cfg(all(libraw_available, target_os = "android"))]
const MAX_RAW_FILE_BYTES: u64 = 2_000_000_000;
#[cfg(all(libraw_available, not(target_os = "android")))]
const MAX_RAW_FILE_BYTES: u64 = 8_000_000_000;
#[cfg(all(libraw_available, target_os = "android"))]
const MAX_SENSOR_PIXELS: u64 = 210_000_000;
#[cfg(all(libraw_available, not(target_os = "android")))]
const MAX_SENSOR_PIXELS: u64 = 160_000_000;
#[cfg(libraw_available)]
const MAX_SENSOR_EDGE: u32 = 40_000;

pub fn validate_raw_dimensions(width: u32, height: u32) -> Result<usize> {
    anyhow::ensure!(width > 0 && height > 0, "RAW dimensions must be non-zero");
    anyhow::ensure!(
        width <= MAX_RAW_EDGE && height <= MAX_RAW_EDGE,
        "RAW dimensions {width}x{height} exceed the {MAX_RAW_EDGE}-pixel edge limit"
    );
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .context("RAW pixel count overflow")?;
    anyhow::ensure!(
        pixels <= MAX_RAW_PIXELS,
        "RAW dimensions {width}x{height} contain {pixels} pixels; the limit is {MAX_RAW_PIXELS}"
    );
    usize::try_from(pixels).context("RAW pixel count does not fit this platform")
}

/// The colour filter array over a sensor's photosites.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CfaKind {
    #[default]
    Bayer,
    XTrans,
    /// No colour filters: every photosite records the same unfiltered light
    /// (Leica Monochrom, Ricoh GR IV Monochrome, Pentax K-3 Mark III
    /// Monochrome, Phase One Achromatic). The mosaic repeats every pixel and
    /// every photosite has colour index 1. There is nothing to demosaic and no
    /// colour: the GPU copies each sample to red, green and blue, and the photo
    /// has no white balance and an identity camera matrix, as darktable and
    /// RawTherapee develop such sensors.
    Monochrome,
}

/// The colour index of every photosite of a [`CfaKind::Monochrome`] mosaic:
/// green, the channel white balance and the black and white levels keep at
/// their reference.
pub const MONOCHROME_COLOR_INDEX: u8 = 1;

impl CfaKind {
    /// Photosites per side of the repeating colour pattern.
    pub const fn period(self) -> u32 {
        match self {
            Self::Bayer => 2,
            Self::XTrans => 6,
            Self::Monochrome => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DngColorEndpoint {
    pub cct: Option<f32>,
    pub color_matrix: [[f32; 3]; 4],
    pub calibration: [[f32; 4]; 4],
    pub forward_matrix: Option<[[f32; 4]; 3]>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CameraColorModel {
    Dng {
        endpoints: Box<[DngColorEndpoint; 2]>,
        analog_balance: [[f32; 4]; 4],
    },
    Matrix {
        xyz_to_camera: [[f32; 3]; 4],
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct CameraWhiteBalanceModel {
    pub base_wb: [f32; 4],
    pub cdesc: [u8; 4],
    pub base_cct: f32,
    pub color: CameraColorModel,
}

/// Fixed ranges of the white-balance sliders: temperature in Kelvin and the
/// multiplicative tint of the Y coordinate. Neither depends on the other
/// slider's value.
#[derive(Clone, Debug, PartialEq)]
pub struct WhiteBalanceRanges {
    pub temperature: RangeInclusive<f32>,
    pub tint: RangeInclusive<f32>,
}

impl WhiteBalanceRanges {
    /// Limits each value to its own range, independently of the other.
    pub fn clamp(&self, temperature: f32, tint: f32) -> (f32, f32) {
        (
            temperature.clamp(*self.temperature.start(), *self.temperature.end()),
            tint.clamp(*self.tint.start(), *self.tint.end()),
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct CaptureMetadata {
    /// Original EXIF date/time, subsecond and UTC-offset ASCII tags.
    pub exif_dates: Vec<(u16, String)>,
    pub iso_speed: f32,
    pub shutter_seconds: f32,
    pub flash: Option<u16>,
    /// The exposure in EV the camera withheld from the sensor to keep
    /// highlights and gives back in its own JPEG, as Fujifilm's dynamic range
    /// modes do; 0 when it withheld none or the file's BaselineExposure
    /// accounts for it. New edits render with it added
    /// ([`super::SceneRendering`]).
    pub withheld_exposure_ev: f32,
    pub description: String,
    pub artist: String,
    /// EXIF fields the source carries that CalibRaw does not interpret,
    /// preserved so exports can write them back unchanged.
    pub preserved_exif: Vec<PreservedExifField>,
    /// Where the camera focused, when the file states it.
    pub(super) focus: Option<super::exif_metadata::FocusPoint>,
}

/// How large an embedded preview may be before its pixels are allocated.
#[derive(Clone, Copy, Debug)]
pub(super) struct PreviewLimits {
    pub(super) edge: u32,
    pub(super) decoded_bytes: u64,
}

/// A RAW's largest embedded preview as the file stores it.
#[cfg(libraw_available)]
struct FullPreview {
    image: image::DynamicImage,
    /// What turns `image` upright.
    orientation: image::metadata::Orientation,
    color_space: super::OutputColorSpace,
    /// The upright size of the photo itself, when the header gives one.
    photo_dimensions: Option<[u32; 2]>,
}

/// The photo as its file shows it without developing: upright sRGB, at the
/// largest size the file holds.
pub(super) struct CameraPicture {
    pub(super) image: image::RgbImage,
    /// The upright size of the photo, at least that of `image`.
    pub(super) photo_dimensions: [u32; 2],
}

/// Lightweight metadata available after identifying a RAW, without unpacking
/// its full pixel payload.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawDisplayMetadata {
    pub aperture: f32,
    pub dimensions: [u32; 2],
    pub iso_speed: f32,
    pub shutter_seconds: f32,
    pub focal_length: f32,
    /// When the photo was taken, in seconds since the Unix epoch; 0 when the
    /// file carries no readable capture date. The newest/oldest library sorts
    /// order by this, falling back to the file's own date.
    pub taken_seconds: u64,
    /// The camera and lens as a full load names them
    /// ([`LoadedRaw::camera_make`]); empty where the file names none.
    pub camera_make: String,
    pub camera_model: String,
    pub lens_make: String,
    pub lens_model: String,
}

/// The date a photo was taken, in seconds since the Unix epoch, out of the
/// EXIF date tags a payload carries; 0 when none of them can be read. The
/// original capture date (`0x9003`), the creation date (`0x9004`) and the
/// file's date/time (`0x0132`) are tried in that order, so a photo whose
/// camera wrote only one of them still sorts by that moment.
pub(super) fn taken_seconds(dates: &[(u16, String)]) -> u64 {
    for tag in [0x9003, 0x9004, 0x0132] {
        let seconds = dates
            .iter()
            .filter(|(candidate, _)| *candidate == tag)
            .map(|(_, value)| exif_date_seconds(value))
            .fold(0, |best, seconds| best.max(seconds));
        if seconds != 0 {
            return seconds;
        }
    }
    0
}

/// Seconds since the Unix epoch of an EXIF ASCII date, `YYYY:MM:DD HH:MM:SS`;
/// the `-` date separators and the `T` time marker some cameras write read at
/// the same offsets. Subseconds and UTC offsets are ignored: the camera wrote
/// local wall-clock time, and keeping it as it is means no machine's timezone
/// moves a photo. That is the convention
/// `libraw_loader::capture_dates_from_timestamp` writes the same tags with, so
/// the two round-trip. 0 when the date is missing, unparseable or predates 1970.
pub(super) fn exif_date_seconds(value: &str) -> u64 {
    // Year, month, day, hour, minute and second at their fixed offsets.
    let digits = value.as_bytes();
    let number = |start: usize, width: usize| -> u32 {
        let end = start.saturating_add(width);
        if end > digits.len() {
            return 0;
        }
        let mut field: u32 = 0;
        for digit in digits[start..end].iter() {
            if !digit.is_ascii_digit() {
                return 0;
            }
            field = field * 10 + u32::from(digit - b'0');
        }
        field
    };
    let year = number(0, 4);
    let month = number(5, 2);
    let day = number(8, 2);
    let hour = number(11, 2);
    let minute = number(14, 2);
    let second = number(17, 2);
    if year < 1970
        || month == 0
        || month > 12
        || day == 0
        || day > 31
        || hour > 23
        || minute > 59
        || second > 59
    {
        return 0;
    }
    // Days since 1970-01-01, Howard Hinnant's `days_from_civil`, whose inverse
    // `capture_dates_from_timestamp` uses.
    let shifted_year = year - if month <= 2 { 1 } else { 0 };
    let era = shifted_year / 400;
    let year_of_era = shifted_year - era * 400;
    let shifted_month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    u64::from(days) * 86_400 + u64::from(hour) * 3_600 + u64::from(minute) * 60 + u64::from(second)
}

#[derive(Clone, Debug)]
pub struct AiDenoisedImage {
    pub width: u32,
    pub height: u32,
    pub rgb16f: Arc<[u16]>,
    pub raw_cfa16: Arc<[u16]>,
}

impl AiDenoisedImage {
    pub fn new(width: u32, height: u32, rgb16f: Vec<u16>) -> Result<Self> {
        let expected = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(3))
            .and_then(|elements| usize::try_from(elements).ok())
            .context("AI-denoise image dimensions overflow")?;
        anyhow::ensure!(
            width > 0 && height > 0 && rgb16f.len() == expected,
            "AI-denoise image has {} values, expected {expected} for {width}x{height}",
            rgb16f.len()
        );
        Ok(Self {
            width,
            height,
            rgb16f: rgb16f.into(),
            raw_cfa16: Arc::from([]),
        })
    }

    pub fn new_bayer_cfa(width: u32, height: u32, raw_cfa16: Vec<u16>) -> Result<Self> {
        let expected = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| usize::try_from(pixels).ok())
            .context("AI-denoise Bayer dimensions overflow")?;
        anyhow::ensure!(
            width > 0 && height > 0 && raw_cfa16.len() == expected,
            "AI-denoise Bayer image has {} values, expected {expected} for {width}x{height}",
            raw_cfa16.len()
        );
        Ok(Self {
            width,
            height,
            rgb16f: Arc::from([]),
            raw_cfa16: raw_cfa16.into(),
        })
    }

    pub fn bayer_cfa(&self) -> Option<&[u16]> {
        (!self.raw_cfa16.is_empty()).then_some(self.raw_cfa16.as_ref())
    }

    pub fn camera_rgb16f(&self) -> Option<&[u16]> {
        (!self.rgb16f.is_empty()).then_some(self.rgb16f.as_ref())
    }

    pub fn payload(&self) -> &[u16] {
        if let Some(raw_cfa) = self.bayer_cfa() {
            raw_cfa
        } else {
            self.rgb16f.as_ref()
        }
    }

    pub fn is_valid_for(&self, width: u32, height: u32) -> bool {
        if self.width != width || self.height != height {
            return false;
        }
        let Some(pixels) = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| usize::try_from(pixels).ok())
        else {
            return false;
        };
        (self.raw_cfa16.len() == pixels && self.rgb16f.is_empty())
            || (self.rgb16f.len() == pixels.saturating_mul(3) && self.raw_cfa16.is_empty())
    }
}

/// How a [`LoadedRaw`] holds its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelLayout {
    /// One sample per photosite in `raw_pixels`, demosaiced on the GPU.
    Mosaic,
    /// Co-sited sensor RGB in `binned_sensor`: a reduced view of a mosaic,
    /// processed like one except that it skips demosaicing.
    Binned,
    /// Demosaiced RGB in `scene_linear_raster`.
    Raster,
}

/// A decoded source photo ready for the develop pipeline. Despite the name it
/// holds sensor data (`raw_pixels` + CFA metadata), a reduced sensor view
/// binned to RGB (`binned_sensor`) or, for rendered TIFF/JPEG/PNG photos,
/// a scene-linear Rec.2020 raster; see [`LoadedRaw::pixel_layout`] and
/// [`LoadedRaw::is_display_referred_raster`].
#[derive(Clone, Debug)]
pub struct LoadedRaw {
    pub width: u32,
    pub height: u32,
    /// Width and height of the whole photo at its native resolution. Crops,
    /// proxies and tiles keep their source's value, so effects whose radius
    /// follows the photo's size (`resolution_scale` in common.wgsl) cover the
    /// same part of the photo in a reduced preview as in a full-size export.
    pub source_extent: [u32; 2],
    pub camera_make: String,
    pub camera_model: String,
    pub lens_make: String,
    pub lens_model: String,
    /// The lens the maker note's lens ID names (Pentax, Olympus, OM Digital
    /// and Nikon F-mount), or empty. It also fills an empty `lens_model`;
    /// lens matching tries it after `lens_model`, since a body can name a
    /// lens by a newer version than Lensfun files its profile under. Crops,
    /// proxies and tiles keep their source's.
    pub makernote_lens_model: String,
    pub focal_length: f32,
    pub aperture: f32,
    pub focus_distance: f32,
    pub capture_metadata: CaptureMetadata,
    pub cfa_kind: CfaKind,
    pub raw_pixels: SensorSamples,
    /// The pixels of a reduced sensor view. Such a view keeps the mosaic's
    /// metadata and `cfa_kind`, but its `raw_pixels` are empty and its CFA and
    /// black-level maps are uniform placeholders.
    pub binned_sensor: Option<BinnedSensor>,
    pub scene_linear_raster: Option<Arc<[f32]>>,
    /// Where a camera-linear raster's channels clipped; [`RasterClipping::None`]
    /// for every other source. Crops and tiles keep their source's, and a
    /// reduced proxy records what it averaged.
    pub raster_clipping: RasterClipping,
    /// The raster holds scene radiance whose tones were never rendered, such as a
    /// floating-point HDR or focus-stack master, rather than a developed photo. It may
    /// exceed display white, so it always takes the scene view transform.
    pub scene_referred_raster: bool,
    pub color_indices: CompactPixelMap<u8>,
    /// The as-shot white balance multipliers.
    pub wb_coeffs: [f32; 4],
    pub black_levels: [f32; 4],
    pub black_levels_per_pixel: CompactPixelMap<f32>,
    pub white_levels: [f32; 4],
    /// Where photosites saturate relative to `white_levels`; highlight reconstruction clips
    /// against it. Crops, proxies and tiles keep their source's.
    pub sensor_saturation: SensorSaturation,
    pub noise_profile: NoiseProfile,
    pub profile_color: Arc<ProfileColor>,
    /// What the decode read `profile_color` from; crops, proxies and tiles
    /// keep their source's.
    pub color_source: Option<Arc<ProfileColorSource>>,
    pub available_camera_profiles: Vec<CameraProfileCandidate>,
    pub lens_geometry: Option<Arc<LensGeometryMap>>,
    /// The lens correction the DNG carries (OpcodeList3's WarpRectilinear),
    /// which [`super::LensCorrection::Embedded`] applies. It describes the
    /// whole decode, so views derived from it keep it, and applying it to a
    /// view of another size fails.
    pub embedded_lens_warp: Option<Arc<super::EmbeddedLensWarp>>,
    /// Vignetting gains the GPU applies after highlight reconstruction; only
    /// sensor mosaics and camera-linear rasters carry them, as rendered
    /// rasters take their vignetting in the pixels. Placed over the whole
    /// photo, so crops, proxies and tiles keep them.
    pub lens_shading: Option<LensShadingMap>,
    /// Where red and blue sit relative to green, measured over the whole
    /// photo when it is decoded. Normalized to the photo, so crops, proxies
    /// and tiles keep their source's.
    pub lateral_chromatic_aberration: LateralChromaticAberration,
    /// The Gaussian sigma, in sensor pixels, that blurs the photo's sharpest
    /// detail, measured from the mosaic when it is decoded
    /// ([`super::measure_capture_radius`]). Capture sharpening deconvolves
    /// it while its Radius is 0. Crops, proxies and tiles keep their
    /// source's.
    pub capture_radius: f32,
    pub ai_denoised: Arc<RwLock<Option<AiDenoisedImage>>>,
    /// The highlight models measured from the full sensor source ([`HighlightModel`]), shared
    /// with its crops, proxies and tiles.
    pub highlight_model_cache: HighlightModelCache,
    /// Runtime identity of the full sensor source the highlight model is measured from.
    /// Crops, proxies, and tiles retain this token so shared cache entries cannot cross images.
    pub highlight_source_identity: Arc<u8>,
    /// Only full-source RAWs may measure into the shared highlight-model cache. Derived views
    /// consume it, and reconstruct clipped photosites as neutral on a miss rather than
    /// poisoning it.
    pub highlight_reference_source: bool,
}

impl LoadedRaw {
    /// Builds a sensor-mosaic view of the same capture with new pixels (a crop, proxy, tile or
    /// corrected mosaic). Capture metadata, colour calibration and the noise profile are copied
    /// from `self`, and so is the lens shading, which is placed over the whole photo. The view
    /// has no scene-linear raster, no lens geometry and a fresh, empty AI-denoise slot. It shares `self`'s highlight-model cache and source identity as a
    /// non-reference consumer. Callers override per-view fields with struct update syntax.
    pub fn derive_with(
        &self,
        width: u32,
        height: u32,
        raw_pixels: Vec<u16>,
        color_indices: CompactPixelMap<u8>,
        black_levels_per_pixel: CompactPixelMap<f32>,
    ) -> Self {
        Self {
            width,
            height,
            source_extent: self.source_extent,
            camera_make: self.camera_make.clone(),
            camera_model: self.camera_model.clone(),
            lens_make: self.lens_make.clone(),
            lens_model: self.lens_model.clone(),
            makernote_lens_model: self.makernote_lens_model.clone(),
            focal_length: self.focal_length,
            aperture: self.aperture,
            focus_distance: self.focus_distance,
            capture_metadata: self.capture_metadata.clone(),
            cfa_kind: self.cfa_kind,
            raw_pixels: raw_pixels.into(),
            binned_sensor: None,
            scene_linear_raster: None,
            raster_clipping: RasterClipping::None,
            scene_referred_raster: self.scene_referred_raster,
            color_indices,
            wb_coeffs: self.wb_coeffs,
            black_levels: self.black_levels,
            black_levels_per_pixel,
            white_levels: self.white_levels,
            sensor_saturation: self.sensor_saturation,
            noise_profile: self.noise_profile,
            profile_color: Arc::clone(&self.profile_color),
            color_source: self.color_source.clone(),
            available_camera_profiles: self.available_camera_profiles.clone(),
            lens_geometry: None,
            embedded_lens_warp: self.embedded_lens_warp.clone(),
            lens_shading: self.lens_shading.clone(),
            lateral_chromatic_aberration: self.lateral_chromatic_aberration,
            capture_radius: self.capture_radius,
            ai_denoised: Arc::new(RwLock::new(None)),
            highlight_model_cache: Arc::clone(&self.highlight_model_cache),
            highlight_source_identity: Arc::clone(&self.highlight_source_identity),
            highlight_reference_source: false,
        }
    }

    pub fn from_scene_linear_rec2020(width: u32, height: u32, rgb: Vec<f32>) -> Result<Self> {
        let pixels = validate_raw_dimensions(width, height)?;
        let expected = pixels
            .checked_mul(3)
            .context("scene-linear raster element count overflow")?;
        anyhow::ensure!(
            rgb.len() == expected,
            "scene-linear raster has {} values, expected {expected} for {width}x{height}",
            rgb.len()
        );
        anyhow::ensure!(
            rgb.iter().all(|value| value.is_finite()),
            "scene-linear raster contains NaN or infinity"
        );
        Ok(Self {
            width,
            height,
            source_extent: [width, height],
            camera_make: String::new(),
            camera_model: String::new(),
            lens_make: String::new(),
            lens_model: String::new(),
            makernote_lens_model: String::new(),
            focal_length: 0.0,
            aperture: 0.0,
            focus_distance: 0.0,
            capture_metadata: CaptureMetadata::default(),
            cfa_kind: CfaKind::Bayer,
            raw_pixels: SensorSamples::default(),
            binned_sensor: None,
            scene_linear_raster: Some(rgb.into()),
            raster_clipping: RasterClipping::None,
            scene_referred_raster: false,
            color_indices: CompactPixelMap::repeating(width, height, 1, 1, vec![1]),
            wb_coeffs: [1.0; 4],
            black_levels: [0.0; 4],
            black_levels_per_pixel: CompactPixelMap::repeating(width, height, 1, 1, vec![0.0]),
            white_levels: [1.0; 4],
            sensor_saturation: SensorSaturation::AT_WHITE,
            noise_profile: NoiseProfile::default(),
            profile_color: Arc::default(),
            color_source: None,
            available_camera_profiles: Vec::new(),
            lens_geometry: None,
            embedded_lens_warp: None,
            lens_shading: None,
            lateral_chromatic_aberration: LateralChromaticAberration::NONE,
            capture_radius: super::FALLBACK_CAPTURE_RADIUS,
            ai_denoised: Arc::new(RwLock::new(None)),
            highlight_model_cache: Default::default(),
            highlight_source_identity: Default::default(),
            highlight_reference_source: true,
        })
    }

    /// What the edit's lens correction did to the photo's vignetting.
    pub fn lens_vignetting(&self) -> LensVignetting {
        self.lens_shading
            .as_ref()
            .map(LensShadingMap::vignetting)
            .unwrap_or_default()
    }

    pub fn pixel_layout(&self) -> PixelLayout {
        if self.binned_sensor.is_some() {
            PixelLayout::Binned
        } else if self.is_pre_demosaiced_raster() {
            PixelLayout::Raster
        } else {
            PixelLayout::Mosaic
        }
    }

    pub fn is_pre_demosaiced_raster(&self) -> bool {
        self.raw_pixels.is_empty()
            && self.scene_linear_raster.as_ref().is_some_and(|rgb| {
                rgb.len()
                    == (self.width as usize)
                        .saturating_mul(self.height as usize)
                        .saturating_mul(3)
            })
    }

    /// Whether the photo comes from a sensor without colour filters
    /// ([`CfaKind::Monochrome`]): it is grey, has no white balance and no
    /// camera profile, and colour tools have nothing to change until toning
    /// adds colour. Its crops, proxies and tiles keep the answer.
    pub fn is_monochrome_sensor(&self) -> bool {
        self.cfa_kind == CfaKind::Monochrome
    }

    /// Whether temperature and tint apply to this photo. Rendered photos and
    /// raster TIFFs have no camera white-balance model, nor do RAWs without
    /// usable colour metadata.
    pub fn has_white_balance_model(&self) -> bool {
        self.profile_color.white_balance_model.is_some()
    }

    /// A raster decoded from camera-space LinearRaw samples. Unlike normal
    /// scene rasters, these pixels still need the camera white balance and
    /// camera-to-working transform applied by the GPU.
    pub fn is_camera_linear_raster(&self) -> bool {
        self.is_pre_demosaiced_raster() && self.profile_color.white_balance_model.is_some()
    }

    /// A raster decoded from a rendered photo (JPEG, PNG or rendered
    /// TIFF) whose tones and colours were already developed.
    pub fn is_display_referred_raster(&self) -> bool {
        self.is_pre_demosaiced_raster() && !self.is_camera_linear_raster()
    }

    /// Whether this render starts from an already developed photo. A
    /// scene-linear master or the positive of a negative scan still needs
    /// the scene view transform and its full gamut compression.
    pub fn uses_display_tones(&self, exposure: &ExposureParams) -> bool {
        self.is_display_referred_raster()
            && !self.scene_referred_raster
            && exposure.film.is_positive()
    }

    pub fn scene_linear_raster(&self) -> Option<&[f32]> {
        self.scene_linear_raster.as_deref()
    }

    /// Where the source pixels behind a reduced RGB view clipped: a binned
    /// view's photosites, or a camera-linear raster proxy's averaged pixels.
    /// `None` for every other source, whose own values show where it clipped.
    pub fn averaged_clipping(&self) -> Option<&BinnedClipping> {
        match &self.binned_sensor {
            Some(binned) => binned.clipping(),
            None => self.raster_clipping.averaged(),
        }
    }

    pub fn ai_denoised_image(&self) -> Option<AiDenoisedImage> {
        self.ai_denoised
            .read()
            .ok()
            .and_then(|image| image.as_ref().cloned())
            .filter(|image| image.is_valid_for(self.width, self.height))
    }

    pub fn set_ai_denoised_image(&self, image: AiDenoisedImage) -> Result<()> {
        anyhow::ensure!(
            image.is_valid_for(self.width, self.height),
            "AI-denoise result {}x{} does not match RAW {}x{}",
            image.width,
            image.height,
            self.width,
            self.height
        );
        anyhow::ensure!(
            matches!(self.cfa_kind, CfaKind::Bayer) == image.bayer_cfa().is_some(),
            "AI-denoise payload type does not match the RAW CFA"
        );
        {
            let mut cached = self
                .ai_denoised
                .write()
                .map_err(|_| anyhow::anyhow!("AI-denoise cache lock was poisoned"))?;
            *cached = Some(image);
        }
        if let Ok(mut cache) = self.highlight_model_cache.write() {
            cache.forget_ai_denoised();
        }
        Ok(())
    }

    pub fn clear_ai_denoised_image(&self) {
        if let Ok(mut cached) = self.ai_denoised.write() {
            *cached = None;
        }
        if let Ok(mut cache) = self.highlight_model_cache.write() {
            cache.forget_ai_denoised();
        }
    }

    pub fn iso_speed(&self) -> f32 {
        self.capture_metadata.iso_speed
    }

    /// Gives an edit made before this photo was read the photo's own detail
    /// defaults ([`ExposureParams::detail_pending`]). Returns whether it was
    /// waiting for them.
    pub fn settle_detail(&self, exposure: &mut ExposureParams) -> bool {
        let pending = exposure.detail_pending;
        if pending {
            self.apply_adaptive_detail_defaults(exposure);
        }
        pending
    }

    pub fn apply_adaptive_detail_defaults(&self, exposure: &mut ExposureParams) {
        exposure.detail_pending = false;
        if self.is_display_referred_raster() {
            // Rendered photos were already denoised and sharpened when they
            // were developed; start them untouched, as other editors do.
            exposure.luminance_denoise = 0.0;
            exposure.chroma_denoise = 0.0;
            exposure.sharpen_amount = 0.0;
            return;
        }
        // A noise profile the file declares needs no estimate from the ISO beside it.
        // Neither does a linear DNG, whose white levels are 1 after decoding, not the
        // codes of a sensor, and whose profile was measured from its own pixels.
        let metadata_white_levels = (!self.noise_profile.declared
            && !self.is_camera_linear_raster())
        .then_some(self.white_levels);
        let defaults = self.noise_profile.adaptive_detail_defaults(
            self.capture_metadata.iso_speed,
            metadata_white_levels,
            self.wb_coeffs,
        );
        exposure.luminance_denoise = defaults.luminance_denoise;
        exposure.chroma_denoise = defaults.chroma_denoise;
        exposure.denoise_detail = defaults.denoise_detail;
        exposure.denoise_quality = defaults.denoise_quality;
    }
}

/// Display-referred sources that bypass the sensor decoders and enter the
/// pipeline as scene-linear Rec.2020 rasters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RasterSource {
    Tiff,
    Rendered(RenderedImageFormat),
}

impl RasterSource {
    fn detect(path: &Path) -> Result<Option<Self>> {
        if let Some(format) = RenderedImageFormat::detect(path)? {
            return Ok(Some(Self::Rendered(format)));
        }
        Ok(super::tiff_loader::is_raster_tiff(path)?.then_some(Self::Tiff))
    }

    fn load(self, path: &Path) -> Result<LoadedRaw> {
        let mut raw = match self {
            Self::Tiff => super::tiff_loader::load_raster_tiff(path),
            Self::Rendered(format) => super::rendered_loader::load_rendered_image(path, format),
        }?;
        // These sources carry no sensor data to profile, so the noise model
        // that Detail's denoise and sharpening read is measured from pixels.
        if let Some(rgb) = raw.scene_linear_raster() {
            raw.noise_profile = NoiseProfile::estimate_raster(raw.width, raw.height, rgb);
        }
        raw.lateral_chromatic_aberration = LateralChromaticAberration::estimate(&raw);
        Ok(raw)
    }

    fn thumbnail(self, path: &Path, maximum_edge: u32) -> Result<RawThumbnail> {
        // These decoders interleave small reads with decoding, so in HDD mode
        // the file is read once up front and decoded from the page cache.
        crate::serialized_reads::prefetch_file(path);
        match self {
            Self::Tiff => super::tiff_loader::load_raster_tiff_thumbnail(path, maximum_edge),
            Self::Rendered(format) => {
                super::rendered_loader::load_rendered_thumbnail(path, format, maximum_edge)
            }
        }
    }

    /// The photo's own pixels at their full size.
    fn picture(self, path: &Path) -> Result<CameraPicture> {
        crate::serialized_reads::prefetch_file(path);
        let image = match self {
            Self::Tiff => rgb_image(super::tiff_loader::load_raster_tiff_thumbnail(
                path,
                u32::MAX,
            )?)?,
            Self::Rendered(format) => super::rendered_loader::load_rendered_picture(path, format)?,
        };
        Ok(CameraPicture {
            photo_dimensions: [image.width(), image.height()],
            image,
        })
    }

    fn display_metadata(self, path: &Path) -> Result<RawDisplayMetadata> {
        match self {
            Self::Tiff => {
                let dimensions = super::tiff_loader::load_raster_tiff_dimensions(path)?;
                Ok(ExifSummary::read_tiff_head_or_default(path).display_metadata(dimensions))
            }
            Self::Rendered(format) => {
                super::rendered_loader::load_rendered_display_metadata(path, format)
            }
        }
    }
}

/// Whether `path` decodes as a display-referred raster (a rendered photo or a
/// raster TIFF), which never has a camera white-balance model. Reads the
/// file header.
pub fn decodes_as_raster(path: &Path) -> Result<bool> {
    Ok(RasterSource::detect(path)?.is_some())
}

/// Decodes any supported photo: camera RAW, TIFF, JPEG or PNG.
#[cfg(not(libraw_available))]
pub fn load_raw_file(path: &Path) -> Result<LoadedRaw> {
    if let Some(raster) = RasterSource::detect(path)? {
        return raster.load(path);
    }
    Err(anyhow!(
        "this build was compiled without LibRaw. Install LibRaw and make libraw.pc visible through PKG_CONFIG_PATH, then rebuild CalibRaw."
    ))
}

#[cfg(not(libraw_available))]
pub fn load_raw_embedded_thumbnail(path: &Path, maximum_edge: u32) -> Result<RawThumbnail> {
    if let Some(raster) = RasterSource::detect(path)? {
        return raster.thumbnail(path, maximum_edge);
    }
    Err(anyhow!(
        "this build was compiled without LibRaw, so embedded RAW thumbnails are unavailable"
    ))
}

#[cfg(not(libraw_available))]
pub fn load_raw_small_preview(_path: &Path, _maximum_edge: u32) -> Result<Option<RawThumbnail>> {
    Ok(None)
}

#[cfg(not(libraw_available))]
pub fn load_raw_thumbnail(path: &Path, maximum_edge: u32) -> Result<RawThumbnail> {
    if let Some(raster) = RasterSource::detect(path)? {
        return raster.thumbnail(path, maximum_edge);
    }
    Err(anyhow!(
        "this build was compiled without LibRaw, so RAW thumbnails are unavailable"
    ))
}

/// Loads a thumbnail like [`load_raw_thumbnail`] together with the photo's
/// display metadata, which is `None` when it cannot be read.
#[cfg(not(libraw_available))]
pub fn load_raw_thumbnail_with_display_metadata(
    path: &Path,
    maximum_edge: u32,
) -> Result<(RawThumbnail, Option<RawDisplayMetadata>)> {
    let thumbnail = load_raw_thumbnail(path, maximum_edge)?;
    let display_metadata = crate::serialized_reads::run(|| load_raw_display_metadata(path)).ok();
    Ok((thumbnail, display_metadata))
}

#[cfg(not(libraw_available))]
pub fn load_raw_display_dimensions(path: &Path) -> Result<[u32; 2]> {
    load_raw_display_metadata(path).map(|metadata| metadata.dimensions)
}

#[cfg(not(libraw_available))]
pub fn load_raw_display_metadata(path: &Path) -> Result<RawDisplayMetadata> {
    if let Some(raster) = RasterSource::detect(path)? {
        return raster.display_metadata(path);
    }
    Err(anyhow!(
        "this build was compiled without LibRaw, so RAW display metadata is unavailable"
    ))
}

#[cfg(not(libraw_available))]
pub fn load_raw_file_with_dcp(path: &Path, _profile_path: &Path) -> Result<LoadedRaw> {
    load_raw_file(path)
}

#[cfg(not(libraw_available))]
pub fn load_raw_file_with_profile_config(
    path: &Path,
    _mode: CameraProfileMode,
    _profile_folder: Option<&Path>,
) -> Result<LoadedRaw> {
    load_raw_file(path)
}

#[cfg(not(libraw_available))]
pub fn load_raw_file_with_profile_selection(
    path: &Path,
    _mode: CameraProfileMode,
    _profile_folder: Option<&Path>,
    _choice: &CameraProfileChoice,
) -> Result<LoadedRaw> {
    load_raw_file(path)
}

fn path_is_dng(path: &Path) -> bool {
    match path.extension() {
        Some(extension) => extension.eq_ignore_ascii_case("dng"),
        // Android opens documents as /proc/self/fd/<number>. Those paths lose
        // the display name, so identify DNGs from their container metadata.
        None => super::tiff_loader::has_dng_version(path).unwrap_or(false),
    }
}

/// Replaces the noise estimated from the pixels of the DNG at `path` with the one the
/// file declares, if any.
#[cfg(libraw_available)]
fn apply_declared_noise(path: &Path, raw: &mut LoadedRaw) {
    match crate::serialized_reads::run(|| super::color_profile::dng_noise_profile(path)) {
        Ok(Some(declared)) => raw.noise_profile = raw.noise_profile.with_declared(declared),
        Ok(None) => {}
        Err(error) => log::warn!(
            "could not read the NoiseProfile of {}: {error:#}",
            path.display()
        ),
    }
}

/// Runs `primary`, and `fallback` only when it fails. Both failures are kept
/// in the returned error so the user sees why each backend refused the file.
#[cfg(libraw_available)]
fn try_with_fallback<T>(
    path: &Path,
    operation: &str,
    (primary_name, primary): (&str, impl FnOnce() -> Result<T>),
    (fallback_name, fallback): (&str, impl FnOnce() -> Result<T>),
) -> Result<T> {
    match primary() {
        Ok(value) => Ok(value),
        Err(primary_error) => {
            let primary_detail = format!("{primary_error:#}");
            log::warn!(
                "{primary_name} {operation} failed for {}; falling back to {fallback_name}: {primary_detail}",
                path.display()
            );
            crate::diagnostics::record(format!(
                "{primary_name} {operation} failed; retrying through {fallback_name}: {primary_detail}"
            ));
            fallback().map_err(|fallback_error| {
                // A format CalibRaw refuses is the reason to report, not the
                // fallback that never decoded it.
                if refused_format(&primary_error).is_some() {
                    primary_error.context(format!(
                        "{fallback_name} fallback also failed: {fallback_error:#}"
                    ))
                } else {
                    fallback_error.context(format!(
                        "{primary_name} {operation} failed first ({primary_detail}); {fallback_name} fallback also failed"
                    ))
                }
            })
        }
    }
}

#[cfg(libraw_available)]
fn try_rawler_then_libraw<T>(
    path: &Path,
    operation: &str,
    rawler: impl FnOnce() -> Result<T>,
    libraw: impl FnOnce() -> Result<T>,
) -> Result<T> {
    try_with_fallback(path, operation, ("Rawler", rawler), ("LibRaw", libraw))
}

/// Proprietary RAWs stay on LibRaw; Rawler only covers files LibRaw rejects,
/// such as cameras newer than its colour tables.
#[cfg(libraw_available)]
fn try_libraw_then_rawler<T>(
    path: &Path,
    operation: &str,
    libraw: impl FnOnce() -> Result<T>,
    rawler: impl FnOnce() -> Result<T>,
) -> Result<T> {
    try_with_fallback(path, operation, ("LibRaw", libraw), ("Rawler", rawler))
}

/// Decodes any supported photo: camera RAW, TIFF, JPEG or PNG.
#[cfg(libraw_available)]
pub fn load_raw_file(path: &Path) -> Result<LoadedRaw> {
    load_raw_file_with_profile_config(path, CameraProfileMode::Automatic, None)
}

#[cfg(libraw_available)]
pub fn load_raw_file_with_profile_config(
    path: &Path,
    mode: CameraProfileMode,
    profile_folder: Option<&Path>,
) -> Result<LoadedRaw> {
    load_raw_file_with_profile_selection(
        path,
        mode,
        profile_folder,
        &CameraProfileChoice::Automatic,
    )
}

/// Decodes a photo as [`load_raw_file`] does, a sensor RAW with the camera profile that
/// `choice` asks for: a DCP of `profile_folder`, or what `mode` picks.
#[cfg(libraw_available)]
pub fn load_raw_file_with_profile_selection(
    path: &Path,
    mode: CameraProfileMode,
    profile_folder: Option<&Path>,
    choice: &CameraProfileChoice,
) -> Result<LoadedRaw> {
    if let Some(raster) = RasterSource::detect(path)? {
        raster.load(path)
    } else if path_is_dng(path) {
        let mut raw = try_rawler_then_libraw(
            path,
            "RAW decode",
            || {
                rawler_loader::load_raw_file_with_profile_selection(
                    path,
                    mode,
                    profile_folder,
                    choice,
                )
            },
            || {
                libraw_loader::load_raw_file_with_profile_selection(
                    path,
                    mode,
                    profile_folder,
                    choice,
                )
            },
        )?;
        apply_declared_noise(path, &mut raw);
        Ok(raw)
    } else {
        try_libraw_then_rawler(
            path,
            "RAW decode",
            || {
                libraw_loader::load_raw_file_with_profile_selection(
                    path,
                    mode,
                    profile_folder,
                    choice,
                )
            },
            || {
                rawler_loader::load_proprietary_raw_file_with_profile_selection(
                    path,
                    mode,
                    profile_folder,
                    choice,
                )
            },
        )
    }
}

#[cfg(libraw_available)]
pub fn load_raw_file_with_dcp(path: &Path, profile_path: &Path) -> Result<LoadedRaw> {
    if let Some(raster) = RasterSource::detect(path)? {
        raster.load(path)
    } else if path_is_dng(path) {
        let mut raw = try_rawler_then_libraw(
            path,
            "DCP-backed RAW decode",
            || rawler_loader::load_raw_file_with_dcp(path, profile_path),
            || libraw_loader::load_raw_file_with_dcp(path, profile_path),
        )?;
        apply_declared_noise(path, &mut raw);
        Ok(raw)
    } else {
        try_libraw_then_rawler(
            path,
            "DCP-backed RAW decode",
            || libraw_loader::load_raw_file_with_dcp(path, profile_path),
            || rawler_loader::load_proprietary_raw_file_with_dcp(path, profile_path),
        )
    }
}

#[cfg(libraw_available)]
pub fn load_raw_embedded_thumbnail(path: &Path, maximum_edge: u32) -> Result<RawThumbnail> {
    if let Some(raster) = RasterSource::detect(path)? {
        raster.thumbnail(path, maximum_edge)
    } else if path_is_dng(path) {
        try_rawler_then_libraw(
            path,
            "embedded thumbnail decode",
            || rawler_loader::load_raw_embedded_thumbnail(path, maximum_edge),
            || libraw_loader::load_raw_embedded_thumbnail(path, maximum_edge),
        )
    } else {
        libraw_loader::load_raw_embedded_thumbnail(path, maximum_edge)
    }
}

/// The small preview of a camera RAW, reduced to fit `maximum_edge`, which takes
/// a fraction of the time of its full-size picture. `None` for a RAW without one
/// of about that size, and for a DNG or a rendered photo.
#[cfg(libraw_available)]
pub fn load_raw_small_preview(path: &Path, maximum_edge: u32) -> Result<Option<RawThumbnail>> {
    if path_is_dng(path) || RasterSource::detect(path)?.is_some() {
        return Ok(None);
    }
    libraw_loader::load_small_preview(path, maximum_edge)
}

#[cfg(libraw_available)]
pub fn load_raw_thumbnail(path: &Path, maximum_edge: u32) -> Result<RawThumbnail> {
    if let Some(raster) = RasterSource::detect(path)? {
        raster.thumbnail(path, maximum_edge)
    } else if path_is_dng(path) {
        try_rawler_then_libraw(
            path,
            "thumbnail decode",
            || rawler_loader::load_raw_thumbnail(path, maximum_edge),
            || libraw_loader::load_raw_thumbnail(path, maximum_edge),
        )
    } else {
        libraw_loader::load_raw_thumbnail(path, maximum_edge)
    }
}

/// Loads a thumbnail like [`load_raw_thumbnail`] together with the photo's
/// display metadata, which is `None` when it cannot be read. LibRaw-decoded
/// RAWs take both from one open of the file; DNG and raster files read the
/// metadata separately, as [`load_raw_display_metadata`] does.
#[cfg(libraw_available)]
pub fn load_raw_thumbnail_with_display_metadata(
    path: &Path,
    maximum_edge: u32,
) -> Result<(RawThumbnail, Option<RawDisplayMetadata>)> {
    if RasterSource::detect(path)?.is_some() || path_is_dng(path) {
        let thumbnail = load_raw_thumbnail(path, maximum_edge)?;
        let display_metadata =
            crate::serialized_reads::run(|| load_raw_display_metadata(path)).ok();
        Ok((thumbnail, display_metadata))
    } else {
        libraw_loader::load_raw_thumbnail_with_display_metadata(path, maximum_edge)
    }
}

/// The long edge a RAW's preview is read at when its largest one exceeds the
/// limits given to [`load_camera_picture`] and it cannot be developed either.
#[cfg(libraw_available)]
const REDUCED_PICTURE_EDGE: u32 = 1024;

/// The photo as its file shows it: a rendered photo itself, or a RAW's largest
/// embedded preview. A RAW is developed at half size, without edits, when its
/// preview's long edge is less than `least_scale` of the photo's, when the
/// preview is beyond `limits` and when it has none. Only if that fails is a
/// small preview used.
#[cfg(libraw_available)]
pub(super) fn load_camera_picture(
    path: &Path,
    least_scale: f32,
    limits: PreviewLimits,
) -> Result<CameraPicture> {
    if let Some(raster) = RasterSource::detect(path)? {
        return raster.picture(path);
    }
    let preview = if path_is_dng(path) {
        try_rawler_then_libraw(
            path,
            "embedded preview decode",
            || rawler_loader::load_full_preview(path, limits),
            || libraw_loader::load_full_preview(path, limits),
        )
    } else {
        libraw_loader::load_full_preview(path, limits)
    };
    let preview = preview.and_then(FullPreview::into_picture);
    if let Ok(picture) = &preview {
        if picture.scale() >= least_scale {
            return preview;
        }
    }
    let photo_dimensions = match &preview {
        Ok(picture) => Some(picture.photo_dimensions),
        Err(error) => {
            log::debug!(
                "no usable full-size preview in {}: {error:#}",
                path.display()
            );
            crate::serialized_reads::run(|| load_raw_display_dimensions(path)).ok()
        }
    };
    let developed = libraw_loader::load_processed_thumbnail(path, u32::MAX, limits)
        .and_then(|(thumbnail, _)| rgb_image(thumbnail));
    match (developed, preview) {
        (Ok(image), _) => Ok(CameraPicture::new(image, photo_dimensions)),
        (Err(error), Ok(picture)) => {
            log::debug!("using the small preview of {}: {error:#}", path.display());
            Ok(picture)
        }
        (Err(_), Err(_)) => {
            let image =
                load_raw_embedded_thumbnail(path, REDUCED_PICTURE_EDGE).and_then(rgb_image)?;
            Ok(CameraPicture::new(image, photo_dimensions))
        }
    }
}

#[cfg(not(libraw_available))]
pub(super) fn load_camera_picture(
    path: &Path,
    _least_scale: f32,
    _limits: PreviewLimits,
) -> Result<CameraPicture> {
    RasterSource::detect(path)?
        .ok_or_else(|| anyhow!("this build was compiled without LibRaw"))?
        .picture(path)
}

#[cfg(libraw_available)]
impl FullPreview {
    fn into_picture(self) -> Result<CameraPicture> {
        let mut upright = self.image;
        upright.apply_orientation(self.orientation);
        let mut image = upright.into_rgb8();
        super::display_raster::rgb8_to_srgb(&mut image, self.color_space)?;
        Ok(CameraPicture::new(image, self.photo_dimensions))
    }
}

impl CameraPicture {
    /// The picture's long edge as a fraction of the photo's.
    pub(super) fn scale(&self) -> f32 {
        let long_edge = |[width, height]: [u32; 2]| width.max(height) as f32;
        long_edge([self.image.width(), self.image.height()])
            / long_edge(self.photo_dimensions).max(1.0)
    }

    /// The upright size of what the picture shows: the photo's, or the
    /// picture's own where it is only a part of it. A camera set to take wide
    /// photos stores a wide picture in a RAW that holds the whole sensor.
    pub(super) fn shown_dimensions(&self) -> [u32; 2] {
        let shape = |[width, height]: [u32; 2]| width as f32 / height as f32;
        let own = [self.image.width(), self.image.height()];
        // Previews are cropped by a few pixels differently than their photo.
        if (shape(own) / shape(self.photo_dimensions) - 1.0).abs() <= 0.02 {
            self.photo_dimensions
        } else {
            own
        }
    }

    #[cfg(libraw_available)]
    fn new(image: image::RgbImage, photo_dimensions: Option<[u32; 2]>) -> Self {
        let own = [image.width(), image.height()];
        let photo = photo_dimensions.unwrap_or(own);
        Self {
            image,
            photo_dimensions: [photo[0].max(own[0]), photo[1].max(own[1])],
        }
    }
}

/// `thumbnail` without its opaque alpha.
fn rgb_image(thumbnail: RawThumbnail) -> Result<image::RgbImage> {
    let rgb = thumbnail
        .rgba
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();
    image::RgbImage::from_raw(thumbnail.width, thumbnail.height, rgb)
        .context("photo pixels do not match their dimensions")
}

#[cfg(libraw_available)]
pub fn load_raw_display_dimensions(path: &Path) -> Result<[u32; 2]> {
    load_raw_display_metadata(path).map(|metadata| metadata.dimensions)
}

#[cfg(libraw_available)]
pub fn load_raw_display_metadata(path: &Path) -> Result<RawDisplayMetadata> {
    if let Some(raster) = RasterSource::detect(path)? {
        raster.display_metadata(path)
    } else if path_is_dng(path) {
        try_rawler_then_libraw(
            path,
            "display metadata decode",
            || rawler_loader::load_raw_display_metadata(path),
            || libraw_loader::load_raw_display_metadata(path),
        )
    } else {
        libraw_loader::load_raw_display_metadata(path)
    }
}

#[cfg(libraw_available)]
pub fn invalidate_dcp_profile_index() {
    libraw_loader::invalidate_dcp_profile_index();
}

#[cfg(not(libraw_available))]
pub fn invalidate_dcp_profile_index() {}

/// The profile limit when the index of `folder` stopped at it, returned once per built
/// index so the caller can tell the user that some profiles are missing.
#[cfg(libraw_available)]
pub fn take_dcp_profile_limit_notice(folder: &Path) -> Option<usize> {
    libraw_loader::take_dcp_profile_limit_notice(folder)
}

#[cfg(not(libraw_available))]
pub fn take_dcp_profile_limit_notice(_folder: &Path) -> Option<usize> {
    None
}

/// Whether the DCPs `first` and `second` of `folder` are the same style, such as two
/// cameras' "Camera Muted". A decode selects a requested profile of another camera by
/// this.
#[cfg(libraw_available)]
pub fn profiles_share_style(folder: &Path, first: &Path, second: &Path) -> bool {
    libraw_loader::profiles_share_style(folder, first, second)
}

#[cfg(not(libraw_available))]
pub fn profiles_share_style(_folder: &Path, _first: &Path, _second: &Path) -> bool {
    false
}

#[cfg(libraw_available)]
pub fn prewarm_dcp_profile_index(folder: &Path) {
    libraw_loader::prewarm_dcp_profile_index(folder);
}

#[cfg(not(libraw_available))]
pub fn prewarm_dcp_profile_index(_folder: &Path) {}

#[cfg(libraw_available)]
mod dng_gain_map;
#[cfg(libraw_available)]
mod dng_opcodes;
#[cfg(libraw_available)]
mod dng_stage2;
#[cfg(libraw_available)]
mod libraw_loader;
#[cfg(libraw_available)]
mod makernote_lens;
#[cfg(libraw_available)]
mod rawler_loader;
