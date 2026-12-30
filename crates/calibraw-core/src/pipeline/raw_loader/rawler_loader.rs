// SPDX-License-Identifier: GPL-3.0-or-later
//! Rawler backend. DNGs decode here first; proprietary RAWs reach it only as
//! a fallback when LibRaw cannot load them (for example a camera LibRaw has no
//! colour matrix or level metadata for). Rawler owns container and pixel decoding; CalibRaw owns
//! validation and adapts the result to its existing colour pipeline.

use super::dng_stage2::{MosaicSamples, Stage2Corrections, Stage2Layout};
use super::libraw_loader as shared;
use super::{
    exif_date_seconds, validate_raw_dimensions, CameraProfileCandidate, CameraProfileChoice,
    CameraProfileMode, CaptureMetadata, CfaKind, CompactPixelMap, FullPreview, LinearSampleFormat,
    LoadedRaw, PreviewLimits, ProfileColorSource, RasterClipping, RawDisplayMetadata, RawThumbnail,
    SensorSaturation, MAX_RAW_FILE_BYTES, MAX_SENSOR_EDGE, MAX_SENSOR_PIXELS,
    MONOCHROME_COLOR_INDEX,
};
use crate::pipeline::display_raster::{dng_preview_color_space, preview_to_srgb};
use crate::pipeline::{
    color_profile::DcpProfile, noise::NoiseProfile, FramePlacement, LateralChromaticAberration,
    OutputColorSpace,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use image::metadata::Orientation as ImageOrientation;
use rawler::decoders::{
    Decoder, FormatHint, Orientation, RawDecodeParams, RawMetadata, WellKnownIFD,
};
use rawler::formats::tiff::{CompressionMethod, Entry, PhotometricInterpretation, Value, IFD};
use rawler::imgop::develop::RawDevelop;
use rawler::imgop::xyz::{FlatColorMatrix, Illuminant};
use rawler::lens::LensDescription;
use rawler::rawimage::{RawImage, RawImageData, RawPhotometricInterpretation};
use rawler::rawsource::RawSource;
use rawler::tags::{DngTag, TiffCommonTag};
use std::{
    collections::HashMap,
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    rc::Rc,
    sync::Arc,
};

const TIFF_TAG_PLANAR_CONFIGURATION: u16 = 284;
pub(super) const TIFF_COMPRESSION_LOSSLESS_JPEG: usize = 7;
const MAX_RAWLER_THUMBNAIL_FALLBACK_EDGE: usize = 2048;

/// Whether a lossless-JPEG strip or tile declares a non-zero restart interval
/// (DRI). Rawler 0.8 ignores DRI: it decodes the RSTn markers as entropy data
/// without resetting the predictors and returns drifting samples instead of an
/// error (Samsung Galaxy S24 LinearRaw DNGs restart every 16 rows). Only the
/// header segments before SOS are read; malformed headers are left to Rawler.
pub(super) fn ljpeg_has_restart_interval(stream: &[u8]) -> bool {
    if !stream.starts_with(&[0xFF, 0xD8]) {
        return false;
    }
    let mut pos = 2;
    while let Some(&[0xFF, marker, high, low]) = stream.get(pos..pos + 4) {
        match marker {
            0xDD => return stream.get(pos + 4..pos + 6).is_some_and(|ri| ri != [0, 0]),
            0xDA | 0xD9 => return false,
            _ => pos += 2 + usize::from(u16::from_be_bytes([high, low])),
        }
    }
    false
}

fn rawler_thumbnail_fallback_allowed(width: usize, height: usize) -> bool {
    width <= MAX_RAWLER_THUMBNAIL_FALLBACK_EDGE && height <= MAX_RAWLER_THUMBNAIL_FALLBACK_EDGE
}

pub(super) fn guarded<T>(operation: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(operation))
        .map_err(|_| anyhow!("Rawler encountered malformed or unsupported RAW data"))?
}

fn entry(ifd: &IFD, tag: u16) -> Option<&Entry> {
    ifd.entries.get(&tag)
}

fn number(ifd: &IFD, tag: u16) -> Result<Option<usize>> {
    entry(ifd, tag)
        .map(|e| {
            ensure!(
                e.value.count() == 1,
                "invalid value count for RAW tag {tag}"
            );
            Ok(e.force_usize(0))
        })
        .transpose()
}

fn values<const N: usize>(raw: &IFD, root: &IFD, tag: DngTag) -> Result<Option<[f32; N]>> {
    entry(raw, tag as u16)
        .or_else(|| entry(root, tag as u16))
        .map(|e| {
            ensure!(
                e.value.count() == N,
                "unsupported {:?} component count",
                tag
            );
            let result = std::array::from_fn(|i| e.force_f32(i));
            ensure!(result.iter().all(|v| v.is_finite()), "non-finite {:?}", tag);
            Ok(result)
        })
        .transpose()
}

fn sensor_dimensions(width: usize, height: usize) -> Result<usize> {
    ensure!(
        width > 0
            && height > 0
            && width <= MAX_SENSOR_EDGE as usize
            && height <= MAX_SENSOR_EDGE as usize,
        "Rawler sensor dimensions {width}x{height} exceed the sensor edge limit"
    );
    let pixels = width
        .checked_mul(height)
        .context("sensor pixel count overflow")?;
    ensure!(
        pixels as u64 <= MAX_SENSOR_PIXELS,
        "Rawler sensor dimensions exceed the {MAX_SENSOR_PIXELS}-pixel limit"
    );
    Ok(pixels)
}

#[derive(Clone, Copy)]
struct Geometry {
    sensor_width: usize,
    sensor_height: usize,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    /// `[top, left, bottom, right]` of the DNG ActiveArea in sensor pixels,
    /// the extent of the stage-2 image; the whole sensor without one.
    active_area: [usize; 4],
    orientation: Orientation,
}

impl Geometry {
    fn from_ifds(raw: &IFD, root: &IFD) -> Result<Self> {
        let sensor_width =
            number(raw, TiffCommonTag::ImageWidth as u16)?.context("missing RAW width")?;
        let sensor_height =
            number(raw, TiffCommonTag::ImageLength as u16)?.context("missing RAW height")?;
        sensor_dimensions(sensor_width, sensor_height)?;
        let integer = |v: f32| -> Result<usize> {
            ensure!(
                v >= 0.0 && v.fract() == 0.0 && v <= MAX_SENSOR_EDGE as f32,
                "unsupported fractional or invalid DNG crop"
            );
            Ok(v as usize)
        };
        let [top, left, bottom, right] = values::<4>(raw, raw, DngTag::ActiveArea)?.unwrap_or([
            0.0,
            0.0,
            sensor_height as f32,
            sensor_width as f32,
        ]);
        let (top, left, bottom, right) = (
            integer(top)?,
            integer(left)?,
            integer(bottom)?,
            integer(right)?,
        );
        ensure!(
            left < right && top < bottom && right <= sensor_width && bottom <= sensor_height,
            "DNG active area is outside sensor bounds"
        );
        let origin = values::<2>(raw, raw, DngTag::DefaultCropOrigin)?.unwrap_or([0.0; 2]);
        let size = values::<2>(raw, raw, DngTag::DefaultCropSize)?
            .unwrap_or([(right - left) as f32, (bottom - top) as f32]);
        let (x, y, width, height) = (
            left + integer(origin[0])?,
            top + integer(origin[1])?,
            integer(size[0])?,
            integer(size[1])?,
        );
        ensure!(
            x.checked_add(width).is_some_and(|v| v <= right)
                && y.checked_add(height).is_some_and(|v| v <= bottom),
            "DNG default crop is outside the active area"
        );
        validate_raw_dimensions(width as u32, height as u32)?;
        let orientation = number(root, TiffCommonTag::Orientation as u16)?.unwrap_or(1);
        ensure!(
            (1..=8).contains(&orientation),
            "unsupported DNG orientation {orientation}"
        );
        Ok(Self {
            sensor_width,
            sensor_height,
            x,
            y,
            width,
            height,
            active_area: [top, left, bottom, right],
            orientation: Orientation::from_u16(orientation as u16),
        })
    }

    /// Geometry of a proprietary RAW from Rawler's header-only decode. `crop`
    /// is `(x, y, width, height)` in sensor pixels; `orientation` is the EXIF
    /// tag, because proprietary decoders leave `RawImage::orientation` unset.
    fn from_sensor_crop(
        sensor_width: usize,
        sensor_height: usize,
        crop: Option<(usize, usize, usize, usize)>,
        orientation: Option<u16>,
    ) -> Result<Self> {
        sensor_dimensions(sensor_width, sensor_height)?;
        let (x, y, width, height) = crop.unwrap_or((0, 0, sensor_width, sensor_height));
        ensure!(
            x.checked_add(width).is_some_and(|v| v <= sensor_width)
                && y.checked_add(height).is_some_and(|v| v <= sensor_height),
            "Rawler crop is outside the sensor bounds"
        );
        validate_raw_dimensions(width as u32, height as u32)?;
        let orientation = orientation
            .filter(|value| (1..=8).contains(value))
            .unwrap_or(1);
        Ok(Self {
            sensor_width,
            sensor_height,
            x,
            y,
            width,
            height,
            active_area: [0, 0, sensor_height, sensor_width],
            orientation: Orientation::from_u16(orientation),
        })
    }

    fn dimensions(self) -> [u32; 2] {
        if self.orientation.to_flips().0 {
            [self.height as u32, self.width as u32]
        } else {
            [self.width as u32, self.height as u32]
        }
    }

    // Output -> uncropped sensor coordinates. Using the same mapping for pixels,
    // CFA indices and black levels preserves phase after odd crops and rotations.
    fn source(self, x: usize, y: usize) -> (usize, usize) {
        let (transpose, horizontal, vertical) = self.orientation.to_flips();
        let (x, y) = if transpose { (y, x) } else { (x, y) };
        (
            self.x + if horizontal { self.width - 1 - x } else { x },
            self.y + if vertical { self.height - 1 - y } else { y },
        )
    }

    /// Reads OpcodeList2 `bytes` for the ActiveArea. `channel_at` gives the
    /// CFA channel of a sensor position.
    fn stage2_corrections(
        self,
        bytes: &[u8],
        layout: Stage2Layout,
        channel_at: impl Fn(usize, usize) -> u8,
    ) -> Stage2Corrections {
        let [top, left, bottom, right] = self.active_area;
        Stage2Corrections::read(bytes, [right - left, bottom - top], layout, |x, y| {
            channel_at(left + x, top + y)
        })
    }

    /// The stage-2 column and row of an output pixel.
    fn stage2_source(self, x: usize, y: usize) -> (usize, usize) {
        let [top, left, ..] = self.active_area;
        let (x, y) = self.source(x, y);
        (x - left, y - top)
    }

    /// [`Self::stage2_source`] for a position normalized to the output's
    /// pixel-centre extent.
    fn stage2_position(self, u: f64, v: f64) -> (f64, f64) {
        let [top, left, ..] = self.active_area;
        let [width, height] = self.dimensions();
        let (x, y) = self.source_position(u * f64::from(width - 1), v * f64::from(height - 1));
        (x - left as f64, y - top as f64)
    }

    /// Where the photo lies in the ActiveArea, the DNG's stage-3 image.
    fn frame_placement(self) -> FramePlacement {
        let [top, left, bottom, right] = self.active_area;
        let (transpose, mirror_x, mirror_y) = self.orientation.to_flips();
        FramePlacement {
            frame: [(right - left) as u32, (bottom - top) as u32],
            crop_origin: [(self.x - left) as u32, (self.y - top) as u32],
            crop_size: [self.width as u32, self.height as u32],
            transpose,
            mirror_x,
            mirror_y,
        }
    }

    /// [`Self::source`] for a position between pixel centres.
    fn source_position(self, x: f64, y: f64) -> (f64, f64) {
        let (transpose, horizontal, vertical) = self.orientation.to_flips();
        let (x, y) = if transpose { (y, x) } else { (x, y) };
        let last = [(self.width - 1) as f64, (self.height - 1) as f64];
        (
            self.x as f64 + if horizontal { last[0] - x } else { x },
            self.y as f64 + if vertical { last[1] - y } else { y },
        )
    }
}

struct Input {
    source: RawSource,
    decoder: Box<dyn Decoder>,
    raw: Rc<IFD>,
    root: Rc<IFD>,
    geometry: Geometry,
}

fn open(path: &Path) -> Result<Input> {
    shared::validate_input_file(path, MAX_RAW_FILE_BYTES, "Rawler input")?;
    // `RawSource::new` maps the file with MAP_POPULATE, which reads it whole on
    // Linux; elsewhere the mapping faults pages in later, outside the gate.
    let source =
        crate::serialized_reads::run(|| RawSource::new(path)).context("open Rawler source")?;
    let decoder = rawler::get_decoder(&source).context("identify Rawler input")?;
    // Proprietary decoders do not consistently expose pre-decode sensor bounds
    // through this API. Leave those formats to LibRaw rather than bypass limits.
    ensure!(
        decoder.format_hint() == FormatHint::DNG,
        "Rawler DNG backend supports DNG containers only"
    );
    let raw = decoder
        .ifd(WellKnownIFD::Raw)?
        .context("Rawler has no RAW image header")?;
    let root = decoder
        .ifd(WellKnownIFD::Root)?
        .context("Rawler has no root image header")?;
    let geometry = Geometry::from_ifds(&raw, &root)?;
    Ok(Input {
        source,
        decoder,
        raw,
        root,
        geometry,
    })
}

/// Which decoder supplies the pixel samples. Rawler always provides the
/// metadata and the adaptation to `LoadedRaw`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SampleDecoder {
    Rawler,
    /// Lossless JPEG with restart markers, see [`ljpeg_has_restart_interval`].
    LibRaw,
}

/// Whether the DNG's raw image is LinearRaw of one sample: a sensor without
/// colour filters, as Leica Monochrom, Ricoh GR IV Monochrome and Pentax K-3
/// Mark III Monochrome DNGs store it. The DNG specification requires no
/// colour matrix for these; darktable recognizes them by the same tags.
fn is_monochrome_dng(raw: &IFD) -> Result<bool> {
    Ok(
        number(raw, TiffCommonTag::PhotometricInt as u16)?.map(|value| value as u64)
            == Some(crate::pipeline::tiff_loader::PHOTOMETRIC_LINEAR_RAW)
            && number(raw, TiffCommonTag::SamplesPerPixel as u16)? == Some(1),
    )
}

/// The raw image's opcode lists 1 to 3, each empty when absent.
struct OpcodeLists<'a>([&'a [u8]; 3]);

impl<'a> OpcodeLists<'a> {
    const NONE: Self = Self([&[]; 3]);

    fn of(raw: &'a IFD) -> Result<Self> {
        let mut lists: [&[u8]; 3] = [&[]; 3];
        let tags = [
            DngTag::OpcodeList1,
            DngTag::OpcodeList2,
            DngTag::OpcodeList3,
        ];
        for (list, tag) in lists.iter_mut().zip(tags) {
            match entry(raw, tag as u16).map(|e| &e.value) {
                None => {}
                Some(Value::Undefined(bytes) | Value::Byte(bytes)) => *list = bytes,
                _ => bail!("DNG {tag:?} is not a byte list"),
            }
        }
        Ok(Self(lists))
    }
}

fn validate_layout(input: &Input) -> Result<SampleDecoder> {
    let raw = &*input.raw;
    let cpp =
        number(raw, TiffCommonTag::SamplesPerPixel as u16)?.context("missing sample count")?;
    let photometric = number(raw, TiffCommonTag::PhotometricInt as u16)?
        .context("missing photometric interpretation")? as u64;
    ensure!(
        (photometric == crate::pipeline::tiff_loader::PHOTOMETRIC_CFA && cpp == 1)
            || (photometric == crate::pipeline::tiff_loader::PHOTOMETRIC_LINEAR_RAW
                && (cpp == 1 || cpp == 3)),
        "unsupported DNG photometric interpretation {photometric} with {cpp} channels"
    );
    ensure!(
        number(raw, TIFF_TAG_PLANAR_CONFIGURATION)?.unwrap_or(1) == 1,
        "planar DNG samples are unsupported"
    );
    ensure!(
        number(raw, DngTag::CFALayout as u16)?.unwrap_or(1) == 1,
        "non-rectangular DNG CFA layout is unsupported"
    );
    if let Some(colors) = values::<3>(raw, raw, DngTag::CFAPlaneColor)? {
        ensure!(
            colors == [0.0, 1.0, 2.0],
            "non-RGB DNG CFA planes are unsupported"
        );
    }
    if let Some(scale) = values::<2>(raw, raw, DngTag::DefaultScale)? {
        ensure!(
            scale[0] > 0.0 && scale[1] > 0.0 && (scale[0] - scale[1]).abs() < 1e-6,
            "non-square DNG pixels are unsupported"
        );
    }
    // Keep LibRaw's crop and bad-pixel handling for sensor DNGs that need
    // this fallback; the LibRaw decode also reads OpcodeList3's built-in
    // lens correction. Both backends apply OpcodeList2 to the active area.
    // LibRaw does not decode demosaiced images, so those stay here with
    // whatever lists they carry.
    if cpp == 1 {
        for tag in [DngTag::OpcodeList1, DngTag::OpcodeList3] {
            ensure!(
                entry(raw, tag as u16).is_none(),
                "Rawler cannot apply DNG correction {:?}",
                tag
            );
        }
    }
    for tag in [DngTag::BlackLevelDeltaH, DngTag::BlackLevelDeltaV] {
        ensure!(
            entry(raw, tag as u16).is_none(),
            "Rawler cannot apply DNG black-level correction {:?}",
            tag
        );
    }
    let width = input.geometry.sensor_width;
    let height = input.geometry.sensor_height;
    let (offset_tag, count_tag, count) = if entry(raw, TiffCommonTag::TileOffsets as u16).is_some()
    {
        let tw = number(raw, TiffCommonTag::TileWidth as u16)?.context("missing tile width")?;
        let th = number(raw, TiffCommonTag::TileLength as u16)?.context("missing tile height")?;
        sensor_dimensions(tw, th)?;
        let columns = width.div_ceil(tw);
        let rows = height.div_ceil(th);
        sensor_dimensions(
            columns.checked_mul(tw).context("tile width overflow")?,
            rows.checked_mul(th).context("tile height overflow")?,
        )?;
        (
            TiffCommonTag::TileOffsets,
            TiffCommonTag::TileByteCounts,
            columns * rows,
        )
    } else {
        let rows = number(raw, TiffCommonTag::RowsPerStrip as u16)?.unwrap_or(height);
        ensure!(
            rows > 0 && rows <= MAX_SENSOR_EDGE as usize,
            "invalid DNG strip height"
        );
        (
            TiffCommonTag::StripOffsets,
            TiffCommonTag::StripByteCounts,
            height.div_ceil(rows),
        )
    };
    let offsets = raw.get_entry(offset_tag).context("missing pixel offsets")?;
    let counts = raw
        .get_entry(count_tag)
        .context("missing pixel byte counts")?;
    ensure!(
        offsets.value.count() == count && counts.value.count() == count,
        "invalid DNG strip/tile count"
    );
    let lossless_jpeg =
        number(raw, TiffCommonTag::Compression as u16)? == Some(TIFF_COMPRESSION_LOSSLESS_JPEG);
    let file = input.source.buf();
    let mut samples = SampleDecoder::Rawler;
    for i in 0..count {
        let offset = offsets.force_usize(i);
        let bytes = counts.force_usize(i);
        let end = offset
            .checked_add(bytes)
            .filter(|&end| bytes > 0 && end <= file.len())
            .context("DNG pixel payload is outside the file")?;
        if lossless_jpeg && ljpeg_has_restart_interval(&file[offset..end]) {
            samples = SampleDecoder::LibRaw;
        }
    }
    Ok(samples)
}

/// Decodes the validated main image. LibRaw-supplied samples replace Rawler's
/// after its decode, which Rawler 0.8 cannot skip for DNGs.
fn decode(path: &Path, input: &Input, samples: SampleDecoder) -> Result<RawImage> {
    let mut image = input
        .decoder
        .raw_image(&input.source, &RawDecodeParams::default(), false)
        .context("decode DNG with Rawler")?;
    if samples == SampleDecoder::LibRaw {
        let data = shared::unpack_dng_samples(path, [image.width, image.height], image.cpp)
            .context("decode lossless JPEG restart intervals with LibRaw")?;
        image.data = RawImageData::Integer(data);
        crate::diagnostics::record(
            "DNG lossless JPEG uses restart markers; pixel samples decoded through LibRaw",
        );
    }
    if number(&input.raw, TiffCommonTag::Compression as u16)?
        == Some(CompressionMethod::LossyJPEG as usize)
    {
        saturate_lossy_dng(input, &mut image.data)?;
    }
    start_patterns_at_sensor_corner(&mut image, input.geometry.active_area);
    Ok(image)
}

/// DNG starts the filter and black-level patterns at the top-left corner of the
/// ActiveArea (DNG 1.6, PhotometricInterpretation and BlackLevel); a `RawImage`
/// is read from the sensor's corner. Rawler 0.8 leaves the black levels where
/// they are. It moves the filters by the area's offset, but the wrong way, which
/// twice the offset undoes: nothing for Bayer. Drop that factor with a Rawler
/// whose `DngDecoder::get_cfa` subtracts the offset.
fn start_patterns_at_sensor_corner(image: &mut RawImage, active_area: [usize; 4]) {
    let [top, left, ..] = active_area;
    let back = |offset: usize, period: usize| (period - offset % period) % period;
    if let RawPhotometricInterpretation::Cfa(config) = &mut image.photometric {
        let cfa = &config.cfa;
        if cfa.width > 0 && cfa.height > 0 {
            config.cfa = cfa.shift(back(2 * left, cfa.width), back(2 * top, cfa.height));
        }
    }
    let black = &image.blacklevel;
    if black.width > 0 && black.height > 0 {
        image.blacklevel = black.shift(back(left, black.width), back(top, black.height));
    }
}

/// Rawler 0.8 narrows dithered LinearizationTable values to u16 without
/// saturation. Probe the two ends of its 11-bit dither range for each JPEG
/// code. Only tables whose maximum wraps below their minimum need a second
/// decode. Keep every other sample, including the original dither, intact.
fn saturate_lossy_dng(input: &Input, data: &mut RawImageData) -> Result<()> {
    let tag = DngTag::LinearizationTable as u16;
    let Some(Value::Short(points)) = entry(&input.raw, tag).map(|e| &e.value) else {
        return Ok(());
    };
    if points.is_empty() {
        return Ok(());
    }
    // Compression 34892 uses 8-bit JPEG. Short tables repeat the last entry.
    let table = rawler::bits::LookupTable::new_with_bits(points, 8);
    let minimum: [u16; 256] = std::array::from_fn(|i| {
        let low = table.dither(i as u16, &mut 0);
        let high = table.dither(i as u16, &mut 2047);
        if high < low {
            low
        } else {
            0
        }
    });
    if minimum == [0; 256] {
        return Ok(());
    }

    // Only the original code distinguishes a wrapped highlight from a real
    // shadow. Remove the table from a private copy of the IFD, not the file.
    let mut raw = (*input.raw).clone();
    raw.entries.remove(&tag);
    let codes = rawler::decoders::plain_image_from_ifd(&raw, &input.source)
        .context("read lossy DNG codes before linearization")?;
    let (RawImageData::Integer(samples), RawImageData::Integer(codes)) = (data, codes) else {
        bail!("expected integer JPEG samples");
    };
    ensure!(
        samples.len() == codes.len(),
        "lossy DNG sample counts differ"
    );
    for (sample, code) in samples.iter_mut().zip(codes) {
        let code = u8::try_from(code).context("invalid 8-bit JPEG code")?;
        if *sample < minimum[usize::from(code)] {
            *sample = u16::MAX;
        }
    }
    Ok(())
}

fn embedded_profile(path: &Path, input: &Input) -> Result<DcpProfile> {
    let mut profile = shared::read_optional_profile(path)?.unwrap_or_default();
    for (i, (color, calibration, forward, illuminant)) in [
        (
            DngTag::ColorMatrix1,
            DngTag::CameraCalibration1,
            DngTag::ForwardMatrix1,
            DngTag::CalibrationIlluminant1,
        ),
        (
            DngTag::ColorMatrix2,
            DngTag::CameraCalibration2,
            DngTag::ForwardMatrix2,
            DngTag::CalibrationIlluminant2,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let set = &mut profile.matrices[i];
        if let Some(v) = values::<9>(&input.raw, &input.root, color)? {
            set.color_matrix = Some([
                v[0..3].try_into()?,
                v[3..6].try_into()?,
                v[6..9].try_into()?,
                [0.0; 3],
            ]);
        }
        if let Some(v) = values::<9>(&input.raw, &input.root, calibration)? {
            let mut matrix = identity();
            for row in 0..3 {
                matrix[row][..3].copy_from_slice(&v[row * 3..row * 3 + 3]);
            }
            set.camera_calibration = Some(matrix);
        }
        if let Some(v) = values::<9>(&input.raw, &input.root, forward)? {
            set.forward_matrix = Some(std::array::from_fn(|r| {
                [v[r * 3], v[r * 3 + 1], v[r * 3 + 2], 0.0]
            }));
        }
        if let Some(v) = values::<1>(&input.raw, &input.root, illuminant)? {
            set.illuminant = Some(v[0] as u16);
        }
    }
    ensure!(
        profile.matrices.iter().any(|s| s.color_matrix.is_some()),
        "DNG has no supported RGB camera color matrix"
    );
    Ok(profile)
}

/// Colour metadata consumed by [`adapt`]. DNGs carry it in tags; proprietary
/// RAWs take it from Rawler's camera database.
struct CameraColor {
    embedded: DcpProfile,
    analog_balance: [[f32; 4]; 4],
    baseline_exposure: Option<f32>,
    /// A DNG that declares AsShotNeutral must not fall back to a derived
    /// white balance when the declared one is unusable.
    declares_as_shot_neutral: bool,
    /// The DNG's AsShotWhiteXY chromaticity.
    as_shot_white_xy: Option<[f32; 2]>,
    /// The sensor has no colour filters ([`CfaKind::Monochrome`]); the
    /// other fields then hold no colour, only the baseline exposure.
    monochrome: bool,
}

impl CameraColor {
    /// The colour of a sensor without colour filters, which has none.
    fn monochrome(baseline_exposure: Option<f32>) -> Self {
        Self {
            embedded: DcpProfile::default(),
            analog_balance: identity(),
            baseline_exposure,
            declares_as_shot_neutral: false,
            as_shot_white_xy: None,
            monochrome: true,
        }
    }

    fn from_dng(path: &Path, input: &Input) -> Result<Self> {
        // DNG defines a missing BaselineExposure as zero, including monochrome.
        let [ev] = values::<1>(&input.raw, &input.root, DngTag::BaselineExposure)?.unwrap_or([0.0]);
        let baseline_exposure = Some(ev);
        if is_monochrome_dng(&input.raw)? {
            return Ok(Self::monochrome(baseline_exposure));
        }
        let embedded = embedded_profile(path, input)?;
        let mut analog_balance = identity();
        if let Some(v) = values::<3>(&input.raw, &input.root, DngTag::AnalogBalance)? {
            ensure!(v.iter().all(|v| *v > 0.0), "invalid DNG analog balance");
            for c in 0..3 {
                analog_balance[c][c] = v[c];
            }
        }
        Ok(Self {
            embedded,
            analog_balance,
            baseline_exposure,
            declares_as_shot_neutral: entry(&input.root, DngTag::AsShotNeutral as u16)
                .or_else(|| entry(&input.raw, DngTag::AsShotNeutral as u16))
                .is_some(),
            as_shot_white_xy: values::<2>(&input.raw, &input.root, DngTag::AsShotWhiteXY)?,
            monochrome: false,
        })
    }

    /// Builds a two-illuminant profile from Rawler's XYZ-to-camera matrices
    /// (Adobe ColorMatrix convention). The A/D65 pair is preferred because the
    /// DNG interpolation is calibrated for it; other illuminants follow in
    /// code order so the selection does not depend on `HashMap` iteration.
    fn from_camera_database(matrices: &HashMap<Illuminant, FlatColorMatrix>) -> Result<Self> {
        let mut usable = matrices
            .iter()
            .filter(|(_, matrix)| matrix.len() == 9 && matrix.iter().all(|v| v.is_finite()))
            .collect::<Vec<_>>();
        usable.sort_by_key(|(illuminant, _)| {
            (
                !matches!(illuminant, Illuminant::A | Illuminant::D65),
                u16::from(**illuminant),
            )
        });
        let mut embedded = DcpProfile::default();
        for (set, (illuminant, m)) in embedded.matrices.iter_mut().zip(usable) {
            set.illuminant = Some(u16::from(*illuminant));
            set.color_matrix = Some([
                [m[0], m[1], m[2]],
                [m[3], m[4], m[5]],
                [m[6], m[7], m[8]],
                [0.0; 3],
            ]);
        }
        ensure!(
            embedded.matrices[0].color_matrix.is_some(),
            "Rawler has no RGB colour matrix for this camera"
        );
        Ok(Self {
            embedded,
            analog_balance: identity(),
            baseline_exposure: None,
            declares_as_shot_neutral: false,
            as_shot_white_xy: None,
            monochrome: false,
        })
    }
}

fn identity() -> [[f32; 4]; 4] {
    std::array::from_fn(|r| std::array::from_fn(|c| if r == c { 1.0 } else { 0.0 }))
}
fn positive(value: Option<rawler::formats::tiff::Rational>) -> f32 {
    value
        .map(|v| v.as_f32())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(0.0)
}

fn capture_metadata(path: &Path, md: &RawMetadata) -> CaptureMetadata {
    let exif = &md.exif;
    let mut capture = shared::read_exif_capture_metadata_or_default(path);
    if capture.exif_dates.is_empty() {
        capture.exif_dates = [
            (0x9003, &exif.date_time_original),
            (0x9004, &exif.create_date),
            (0x0132, &exif.modify_date),
        ]
        .into_iter()
        .filter_map(|(tag, value)| value.clone().map(|v| (tag, v)))
        .collect();
    }
    capture.iso_speed = exif
        .iso_speed
        .or(exif.iso_speed_ratings.map(u32::from))
        .unwrap_or(0) as f32;
    capture.shutter_seconds = positive(exif.exposure_time);
    capture.flash = capture.flash.or(exif.flash);
    capture.artist = exif.artist.clone().unwrap_or_default();
    capture
}

/// Names the lens of a Pentax DNG from the maker note it carries in
/// `DNGPrivateData`, which Rawler's DNG decoder does not read.
fn record_pentax_dng_lens(loaded: &mut LoadedRaw, root: &IFD) {
    if !loaded.makernote_lens_model.is_empty() {
        return;
    }
    let lens = pentax_dng_lens(root, loaded.focal_length);
    super::makernote_lens::record(loaded, lens);
}

fn pentax_dng_lens(root: &IFD, focal_length: f32) -> Option<&'static LensDescription> {
    match &root.get_entry(DngTag::DNGPrivateData)?.value {
        Value::Byte(data) | Value::Undefined(data) => {
            super::makernote_lens::from_pentax_dng_private_data(data, focal_length)
        }
        _ => None,
    }
}

fn metadata(decoder: &dyn Decoder, source: &RawSource) -> RawMetadata {
    decoder
        .raw_metadata(source, &RawDecodeParams::default())
        .unwrap_or_else(|error| {
            log::warn!("Rawler capture metadata unavailable: {error}");
            RawMetadata::default()
        })
}

/// The camera profile a decode applies, `None` for the photo's own matrices, and the
/// `embedded` one it was chosen beside.
struct ChosenProfile {
    embedded: shared::EmbeddedProfile,
    applied: Option<shared::AppliedProfile>,
}

fn adapt(
    image: RawImage,
    geometry: Geometry,
    opcodes: OpcodeLists<'_>,
    color: CameraColor,
    md: RawMetadata,
    path: &Path,
    chosen: ChosenProfile,
) -> Result<LoadedRaw> {
    ensure!(
        image.width == geometry.sensor_width && image.height == geometry.sensor_height,
        "Rawler decoded dimensions differ from the validated header"
    );
    ensure!(
        image.fuji_rotation_width.is_none(),
        "rotated sensor geometry is unsupported"
    );
    let sensor_pixels = sensor_dimensions(image.width, image.height)?;
    let expected = sensor_pixels
        .checked_mul(image.cpp)
        .context("RAW sample count overflow")?;
    let sample_len = match &image.data {
        RawImageData::Integer(v) => v.len(),
        RawImageData::Float(v) => v.len(),
    };
    ensure!(
        sample_len == expected,
        "Rawler sample count differs from its dimensions"
    );
    let black = &image.blacklevel;
    ensure!(
        black.cpp == image.cpp
            && black.width > 0
            && black.height > 0
            && black.width <= image.width
            && black.height <= image.height,
        "invalid DNG black-level pattern"
    );
    ensure!(
        black
            .width
            .checked_mul(black.height)
            .and_then(|n| n.checked_mul(black.cpp))
            == Some(black.levels.len()),
        "invalid black-level sample count"
    );
    let black_values = black.as_vec();
    ensure!(
        black_values.iter().all(|v| v.is_finite()),
        "invalid DNG black levels"
    );
    let white = image.whitelevel.as_vec();
    ensure!(
        white.len() == image.cpp && white.iter().all(|v| v.is_finite() && *v > 0.0),
        "unsupported DNG white levels"
    );
    for (i, b) in black_values.iter().enumerate() {
        ensure!(
            white[i % image.cpp] > *b,
            "DNG white level must exceed black level"
        );
    }
    let black_at = |x: usize, y: usize, channel: usize| {
        black_values[((y % black.height) * black.width + x % black.width) * image.cpp + channel]
    };

    let monochrome = color.monochrome;
    let (wb_coeffs, decoder_color, chosen) = if monochrome {
        // No colour: no white balance and no camera profile.
        (
            [1.0; 4],
            shared::DecoderColor::Monochrome {
                baseline_exposure: color.baseline_exposure,
            },
            ChosenProfile {
                applied: None,
                ..chosen
            },
        )
    } else {
        let embedded = color.embedded;
        let xyz_to_cam = embedded
            .matrices
            .iter()
            .find_map(|s| s.color_matrix)
            .context("missing color matrix")?;
        let mut wb = image.wb_coeffs;
        if let Some(xy) = color
            .as_shot_white_xy
            .filter(|_| !color.declares_as_shot_neutral)
        {
            // Rawler converts AsShotWhiteXY through the D65 ColorMatrix alone;
            // the DNG SDK interpolates the matrices, CameraCalibration included,
            // at the white's temperature. The colour model does not depend on
            // the multipliers it is built with.
            let converted = shared::camera_to_working_matrix_from_profiles(
                xyz_to_cam,
                [1.0; 4],
                *b"RGBG",
                Some(&embedded),
                chosen.applied.as_ref().map(|applied| &applied.dcp),
                color.analog_balance,
            )
            .ok()
            .and_then(|(_, _, model)| shared::xy_white_balance(&model?, xy));
            match converted {
                Some(converted) => wb = converted,
                None => crate::diagnostics::record(format!(
                    "DNG AsShotWhiteXY {xy:?} gives no usable white balance; keeping Rawler's"
                )),
            }
        }
        if !wb[..3].iter().all(|v| v.is_finite() && *v > 0.0) {
            // Missing as-shot WB uses the embedded matrix's daylight neutral.
            ensure!(
                !color.declares_as_shot_neutral,
                "invalid DNG as-shot neutral"
            );
            for c in 0..3 {
                wb[c] = 1.0
                    / (xyz_to_cam[c][0] * 0.9504559
                        + xyz_to_cam[c][1]
                        + xyz_to_cam[c][2] * 1.0890578);
            }
            ensure!(
                wb[..3].iter().all(|v| v.is_finite() && *v > 0.0),
                "cannot derive a valid DNG white balance"
            );
        }
        let wb = shared::white_balance(wb, *b"RGB\0");
        let wb_coeffs = [wb[0], wb[1], wb[2], wb[1]];
        let decoder_color = shared::DecoderColor::Rawler(Box::new(shared::RawlerColorInputs {
            xyz_to_cam,
            wb_coeffs,
            embedded,
            analog_balance: color.analog_balance,
            baseline_exposure: color.baseline_exposure,
        }));
        (wb_coeffs, decoder_color, chosen)
    };
    let color_source =
        ProfileColorSource::new(&image.make, &image.model, chosen.embedded, decoder_color);
    let profile_color = color_source.resolve(chosen.applied)?;
    let capture_metadata = capture_metadata(path, &md);
    let [width, height] = geometry.dimensions();
    let pixels = validate_raw_dimensions(width, height)?;
    let mut loaded = LoadedRaw {
        width,
        height,
        source_extent: [width, height],
        camera_make: image.make.clone(),
        camera_model: image.model.clone(),
        lens_make: md.exif.lens_make.clone().unwrap_or_default(),
        lens_model: md.exif.lens_model.clone().unwrap_or_default(),
        makernote_lens_model: String::new(),
        focal_length: positive(md.exif.focal_length),
        aperture: positive(md.exif.fnumber),
        focus_distance: positive(md.exif.subject_distance),
        capture_metadata,
        cfa_kind: CfaKind::Bayer,
        raw_pixels: Default::default(),
        binned_sensor: None,
        scene_linear_raster: None,
        raster_clipping: RasterClipping::None,
        scene_referred_raster: false,
        color_indices: CompactPixelMap::repeating(width, height, 1, 1, vec![1]),
        wb_coeffs,
        black_levels: [0.0; 4],
        black_levels_per_pixel: CompactPixelMap::repeating(width, height, 1, 1, vec![0.0]),
        white_levels: [1.0; 4],
        sensor_saturation: SensorSaturation::AT_WHITE,
        noise_profile: NoiseProfile::default(),
        profile_color: Arc::new(profile_color),
        color_source: Some(Arc::new(color_source)),
        available_camera_profiles: Vec::new(),
        lens_geometry: None,
        embedded_lens_warp: None,
        lens_shading: None,
        lateral_chromatic_aberration: LateralChromaticAberration::NONE,
        capture_radius: crate::pipeline::FALLBACK_CAPTURE_RADIUS,
        ai_denoised: Default::default(),
        highlight_model_cache: Default::default(),
        highlight_source_identity: Default::default(),
        highlight_reference_source: true,
    };
    // Rawler's PEF and ORF decoders resolve the maker note's lens ID.
    super::makernote_lens::record(&mut loaded, md.lens.as_ref());
    match &image.photometric {
        RawPhotometricInterpretation::Cfa(config) => {
            ensure!(image.cpp == 1, "unsupported multi-channel CFA");
            let RawImageData::Integer(data) = &image.data else {
                bail!("floating-point CFA DNG is not supported by the integer GPU sensor path");
            };
            let cfa = &config.cfa;
            let period = match (cfa.width, cfa.height) {
                (2, 2) => 2,
                (6, 6) => 6,
                _ => bail!("unsupported DNG CFA pattern"),
            };
            let mut counts = [0; 3];
            for y in 0..period {
                for x in 0..period {
                    let c = cfa.color_at(y, x);
                    ensure!(c < 3, "non-RGB CFA colors are unsupported");
                    counts[c] += 1;
                }
            }
            ensure!(
                (period == 2 && counts == [1, 2, 1]) || (period == 6 && counts == [8, 20, 8]),
                "unsupported Bayer/X-Trans pattern"
            );
            if period == 2 {
                ensure!(
                    cfa.color_at(0, 0) != cfa.color_at(0, 1)
                        && cfa.color_at(0, 0) != cfa.color_at(1, 0),
                    "non-Bayer 2x2 CFA"
                );
            }
            loaded.cfa_kind = if period == 2 {
                CfaKind::Bayer
            } else {
                CfaKind::XTrans
            };
            let green_position = (0..period * period)
                .find(|i| cfa.color_at(i / period, i % period) == 1)
                .expect("the colour counts checked above include green sites");
            let channel_at = |x: usize, y: usize| -> u8 {
                let c = cfa.color_at(y, x);
                if period == 2 && c == 1 && (y % 2) * 2 + x % 2 != green_position {
                    3
                } else {
                    c as u8
                }
            };
            let (tile_w, tile_h) = (period.min(width as usize), period.min(height as usize));
            let mut indices = Vec::with_capacity(tile_w * tile_h);
            for y in 0..tile_h {
                for x in 0..tile_w {
                    let (sx, sy) = geometry.source(x, y);
                    indices.push(channel_at(sx, sy));
                }
            }
            loaded.color_indices =
                CompactPixelMap::repeating(width, height, tile_w as u32, tile_h as u32, indices);
            let stage2 = geometry.stage2_corrections(
                opcodes.0[1],
                Stage2Layout::Mosaic(loaded.cfa_kind),
                channel_at,
            );
            loaded.black_levels_per_pixel =
                oriented_black_levels(geometry, [black.width, black.height], |x, y| {
                    black_at(x, y, 0)
                })?;
            let mut sums = [0.0; 4];
            let mut n = [0usize; 4];
            for y in 0..black.height.max(period) {
                for x in 0..black.width.max(period) {
                    let c = channel_at(x, y) as usize;
                    sums[c] += black_at(x, y, 0);
                    n[c] += 1;
                }
            }
            loaded.black_levels = std::array::from_fn(|i| {
                if n[i] > 0 {
                    sums[i] / n[i] as f32
                } else {
                    sums[1] / n[1].max(1) as f32
                }
            });
            loaded.white_levels = [white[0]; 4];
            let samples = oriented_samples(geometry, data, image.width, pixels)?;
            take_mosaic(&mut loaded, samples, geometry, &stage2)?;
            loaded.noise_profile = NoiseProfile::estimate(
                width,
                height,
                &loaded.raw_pixels,
                &loaded.color_indices,
                &loaded.black_levels_per_pixel,
                loaded.white_levels,
                loaded.capture_metadata.iso_speed,
                period as u32,
            );
        }
        // A sensor without colour filters: LinearRaw of one sample in a DNG,
        // a monochrome image from Rawler's proprietary decoders.
        RawPhotometricInterpretation::LinearRaw | RawPhotometricInterpretation::BlackIsZero
            if image.cpp == 1 && monochrome =>
        {
            let RawImageData::Integer(data) = &image.data else {
                bail!(
                    "floating-point monochrome DNG is not supported by the integer GPU sensor path"
                );
            };
            let stage2 = geometry.stage2_corrections(
                opcodes.0[1],
                Stage2Layout::Mosaic(CfaKind::Monochrome),
                |_, _| MONOCHROME_COLOR_INDEX,
            );
            loaded.cfa_kind = CfaKind::Monochrome;
            loaded.color_indices =
                CompactPixelMap::repeating(width, height, 1, 1, vec![MONOCHROME_COLOR_INDEX]);
            loaded.black_levels_per_pixel =
                oriented_black_levels(geometry, [black.width, black.height], |x, y| {
                    black_at(x, y, 0)
                })?;
            let pattern = black.width * black.height;
            let mean_black = (0..pattern)
                .map(|i| black_at(i % black.width, i / black.width, 0))
                .sum::<f32>()
                / pattern as f32;
            loaded.black_levels = [mean_black; 4];
            loaded.white_levels = [white[0]; 4];
            let samples = oriented_samples(geometry, data, image.width, pixels)?;
            take_mosaic(&mut loaded, samples, geometry, &stage2)?;
            loaded.noise_profile = NoiseProfile::estimate(
                width,
                height,
                &loaded.raw_pixels,
                &loaded.color_indices,
                &loaded.black_levels_per_pixel,
                loaded.white_levels,
                loaded.capture_metadata.iso_speed,
                CfaKind::Monochrome.period(),
            );
        }
        RawPhotometricInterpretation::LinearRaw => {
            ensure!(
                image.cpp == 3,
                "only three-channel RGB LinearRaw is supported"
            );
            let [list_1, list_2, list_3] = opcodes.0;
            // Its bad pixels were part of the mosaic the converter read.
            super::dng_opcodes::report_unapplied(list_1, 1);
            let stage2 = geometry.stage2_corrections(list_2, Stage2Layout::Rgb, |_, _| 0);
            loaded.lens_shading = stage2.lens_shading(|u, v| geometry.stage2_position(u, v))?;
            loaded.embedded_lens_warp = super::dng_opcodes::built_in_lens_warp(
                list_3,
                geometry.frame_placement(),
                CfaKind::Bayer,
            );
            let mut rgb = Vec::new();
            rgb.try_reserve_exact(pixels.checked_mul(3).context("RGB size overflow")?)?;
            for y in 0..height as usize {
                for x in 0..width as usize {
                    let (sx, sy) = geometry.source(x, y);
                    let index = (sy * image.width + sx) * 3;
                    for (c, w) in white.iter().enumerate() {
                        let sample = match &image.data {
                            RawImageData::Integer(v) => v[index + c] as f32,
                            RawImageData::Float(v) => v[index + c],
                        };
                        let b = black_at(sx, sy, c);
                        let value = (sample - b) / (w - b);
                        ensure!(value.is_finite(), "non-finite LinearRaw sample");
                        rgb.push(value.max(0.0));
                    }
                }
            }
            stage2.apply_to_rgb(&mut rgb, width as usize, |x, y| {
                geometry.stage2_source(x, y)
            });
            // A linear DNG keeps no sensor mosaic to profile, so Detail's
            // denoise reads a noise model measured from the RGB itself.
            let code_range: [f32; 3] =
                std::array::from_fn(|c| (white[c] - black_at(0, 0, c)).max(1.0));
            loaded.noise_profile = NoiseProfile::estimate_camera_rgb(
                width,
                height,
                &rgb,
                loaded.capture_metadata.iso_speed,
                code_range,
            );
            loaded.raster_clipping = RasterClipping::of_linear_raw(
                &rgb,
                match &image.data {
                    RawImageData::Integer(_) => LinearSampleFormat::Integer,
                    RawImageData::Float(_) => LinearSampleFormat::Float,
                },
            );
            loaded.scene_linear_raster = Some(Arc::from(rgb));
        }
        _ => bail!("unsupported Rawler photometric interpretation"),
    }
    loaded.lateral_chromatic_aberration = LateralChromaticAberration::estimate(&loaded);
    loaded.capture_radius = super::super::measure_capture_radius(&loaded);
    Ok(loaded)
}

/// Offers `candidates` as the photo's camera profiles; a monochrome sensor
/// takes none ([`shared::DecoderColor::Monochrome`]).
fn set_profile_candidates(loaded: &mut LoadedRaw, candidates: Vec<CameraProfileCandidate>) {
    if loaded.cfa_kind != CfaKind::Monochrome {
        loaded.available_camera_profiles = candidates;
    }
}

/// The black level of each photosite of the oriented image, as a map
/// repeating the DNG's black-level pattern (`[width, height]` in sensor
/// photosites, `black_at` reading it at a sensor position), so the pattern
/// keeps its phase after odd crops and rotations.
fn oriented_black_levels(
    geometry: Geometry,
    [pattern_width, pattern_height]: [usize; 2],
    black_at: impl Fn(usize, usize) -> f32,
) -> Result<CompactPixelMap<f32>> {
    let [width, height] = geometry.dimensions();
    let (bw, bh) = if geometry.orientation.to_flips().0 {
        (pattern_height, pattern_width)
    } else {
        (pattern_width, pattern_height)
    };
    let (bw, bh) = (bw.min(width as usize), bh.min(height as usize));
    let mut levels = Vec::new();
    levels.try_reserve_exact(bw * bh)?;
    for y in 0..bh {
        for x in 0..bw {
            let (sx, sy) = geometry.source(x, y);
            levels.push(black_at(sx, sy));
        }
    }
    Ok(CompactPixelMap::repeating(
        width, height, bw as u32, bh as u32, levels,
    ))
}

/// Gives `loaded` its mosaic: `samples` after the operations of `stage2`,
/// which read and may rescale the levels already set, and its lens shading.
fn take_mosaic(
    loaded: &mut LoadedRaw,
    mut samples: Vec<u16>,
    geometry: Geometry,
    stage2: &Stage2Corrections,
) -> Result<()> {
    loaded.lens_shading = stage2.lens_shading(|u, v| geometry.stage2_position(u, v))?;
    stage2.apply_to_mosaic(
        MosaicSamples {
            width: loaded.width as usize,
            samples: &mut samples,
            color_indices: &loaded.color_indices,
            black_levels: &mut loaded.black_levels,
            black_levels_per_pixel: &mut loaded.black_levels_per_pixel,
            white_levels: &mut loaded.white_levels,
        },
        |x, y| geometry.stage2_source(x, y),
    );
    loaded.raw_pixels = samples.into();
    Ok(())
}

/// The `pixels` samples of the oriented, cropped image, out of one sample
/// per photosite of a sensor `sensor_width` wide.
fn oriented_samples(
    geometry: Geometry,
    data: &[u16],
    sensor_width: usize,
    pixels: usize,
) -> Result<Vec<u16>> {
    let [width, height] = geometry.dimensions();
    let mut samples = Vec::new();
    samples.try_reserve_exact(pixels)?;
    for y in 0..height as usize {
        for x in 0..width as usize {
            let (sx, sy) = geometry.source(x, y);
            samples.push(data[sy * sensor_width + sx]);
        }
    }
    Ok(samples)
}

pub(super) fn load_raw_file_with_profile_selection(
    path: &Path,
    mode: CameraProfileMode,
    folder: Option<&Path>,
    choice: &CameraProfileChoice,
) -> Result<LoadedRaw> {
    guarded(|| {
        let input = open(path)?;
        let samples = validate_layout(&input)?;
        let opcodes = OpcodeLists::of(&input.raw)?;
        let image = decode(path, &input, samples)?;
        let (embedded, selection) =
            shared::resolve_camera_profiles(path, mode, folder, choice, &image.make, &image.model)?;
        let color = CameraColor::from_dng(path, &input)?;
        let md = metadata(&*input.decoder, &input.source);
        let chosen = ChosenProfile {
            embedded,
            applied: selection.applied,
        };
        let mut loaded = adapt(image, input.geometry, opcodes, color, md, path, chosen)?;
        record_pentax_dng_lens(&mut loaded, &input.root);
        set_profile_candidates(&mut loaded, selection.candidates);
        crate::diagnostics::record("RAW decode completed through Rawler backend");
        Ok(loaded)
    })
}

/// Decodes a proprietary (non-DNG) RAW through Rawler and its camera
/// database. The router calls this only after LibRaw has failed.
pub(super) fn load_proprietary_raw_file_with_profile_selection(
    path: &Path,
    mode: CameraProfileMode,
    folder: Option<&Path>,
    choice: &CameraProfileChoice,
) -> Result<LoadedRaw> {
    guarded(|| {
        let (image, geometry, color, md) = decode_proprietary(path)?;
        let (embedded, selection) =
            shared::resolve_camera_profiles(path, mode, folder, choice, &image.make, &image.model)?;
        let chosen = ChosenProfile {
            embedded,
            applied: selection.applied,
        };
        let mut loaded = adapt(image, geometry, OpcodeLists::NONE, color, md, path, chosen)?;
        set_profile_candidates(&mut loaded, selection.candidates);
        crate::diagnostics::record("RAW decode completed through Rawler fallback backend");
        Ok(loaded)
    })
}

/// Decodes a proprietary RAW through Rawler with an explicitly chosen DCP.
/// The router calls this only after LibRaw has failed.
pub(super) fn load_proprietary_raw_file_with_dcp(
    path: &Path,
    profile_path: &Path,
) -> Result<LoadedRaw> {
    guarded(|| {
        let (applied, candidate, embedded) = shared::read_selected_dcp_profile(path, profile_path)?;
        let (image, geometry, color, md) = decode_proprietary(path)?;
        let chosen = ChosenProfile {
            embedded,
            applied: Some(applied),
        };
        let mut loaded = adapt(image, geometry, OpcodeLists::NONE, color, md, path, chosen)?;
        set_profile_candidates(&mut loaded, vec![candidate]);
        crate::diagnostics::record(
            "DCP-backed RAW decode completed through Rawler fallback backend",
        );
        Ok(loaded)
    })
}

/// Decodes a proprietary (non-DNG) RAW with the colour of Rawler's camera
/// database, enforcing the sensor limits before any pixels are allocated.
fn decode_proprietary(path: &Path) -> Result<(RawImage, Geometry, CameraColor, RawMetadata)> {
    shared::validate_input_file(path, MAX_RAW_FILE_BYTES, "Rawler input")?;
    let source = RawSource::new(path).context("open Rawler source")?;
    let decoder = rawler::get_decoder(&source).context("identify Rawler input")?;
    ensure!(
        decoder.format_hint() != FormatHint::DNG,
        "DNG containers use the Rawler DNG backend"
    );
    let params = RawDecodeParams::default();
    // Proprietary decoders expose no sensor bounds through IFDs. A dummy
    // decode parses the headers without allocating pixels, so the sensor
    // limits are enforced before the real decode.
    let header = decoder
        .raw_image(&source, &params, true)
        .context("read RAW header with Rawler")?;
    let md = metadata(&*decoder, &source);
    let crop = header
        .crop_area
        .or(header.active_area)
        .map(|area| (area.x(), area.y(), area.width(), area.height()));
    let geometry =
        Geometry::from_sensor_crop(header.width, header.height, crop, md.exif.orientation)?;
    let image = decoder
        .raw_image(&source, &params, false)
        .context("decode RAW with Rawler")?;
    let color = if image.photometric == RawPhotometricInterpretation::BlackIsZero {
        // A monochrome sensor (Pentax K-3 Mark III Monochrome), which the
        // camera database gives no colour matrix.
        CameraColor::monochrome(None)
    } else {
        CameraColor::from_camera_database(&image.color_matrix)?
    };
    Ok((image, geometry, color, md))
}

pub(super) fn load_raw_file_with_dcp(path: &Path, profile_path: &Path) -> Result<LoadedRaw> {
    guarded(|| {
        shared::validate_input_file(profile_path, 64 * 1024 * 1024, "DCP profile")?;
        let mut profile =
            DcpProfile::from_path(profile_path)?.context("not a DNG camera profile")?;
        let input = open(path)?;
        let samples = validate_layout(&input)?;
        let opcodes = OpcodeLists::of(&input.raw)?;
        let color = CameraColor::from_dng(path, &input)?;
        profile.camera_calibration_signature = color.embedded.camera_calibration_signature.clone();
        let name = profile.name.clone().unwrap_or_else(|| {
            profile_path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
        let image = decode(path, &input, samples)?;
        let md = metadata(&*input.decoder, &input.source);
        let choice = CameraProfileChoice::Dcp(profile_path.to_owned());
        let chosen = ChosenProfile {
            embedded: shared::EmbeddedProfile::Read(Some(Arc::new(color.embedded.clone()))),
            applied: Some(shared::AppliedProfile {
                dcp: profile,
                choice: choice.clone(),
            }),
        };
        let mut loaded = adapt(image, input.geometry, opcodes, color, md, path, chosen)?;
        record_pentax_dng_lens(&mut loaded, &input.root);
        set_profile_candidates(&mut loaded, vec![CameraProfileCandidate { choice, name }]);
        Ok(loaded)
    })
}

pub(super) fn load_raw_display_metadata(path: &Path) -> Result<RawDisplayMetadata> {
    guarded(|| {
        let input = open(path)?;
        let md = input
            .decoder
            .raw_metadata(&input.source, &RawDecodeParams::default())
            .unwrap_or_default();
        // As Rawler names the camera of a full decode, from the same directory.
        let camera = |tag| {
            input
                .root
                .get_entry(tag)
                .and_then(|entry| entry.as_string())
                .cloned()
                .unwrap_or_default()
        };
        let mut metadata = RawDisplayMetadata {
            dimensions: input.geometry.dimensions(),
            aperture: positive(md.exif.fnumber),
            focal_length: positive(md.exif.focal_length),
            iso_speed: md
                .exif
                .iso_speed
                .or(md.exif.iso_speed_ratings.map(u32::from))
                .unwrap_or(0) as f32,
            shutter_seconds: positive(md.exif.exposure_time),
            // Rawler's own fields for the same tags `taken_seconds` prefers: the
            // original capture date first, then creation, then the file's date.
            taken_seconds: [
                md.exif.date_time_original,
                md.exif.create_date,
                md.exif.modify_date,
            ]
            .iter()
            .map(|value| match value {
                Some(date) => exif_date_seconds(date),
                None => 0,
            })
            .find(|seconds| *seconds != 0)
            .unwrap_or(0),
            camera_make: camera(TiffCommonTag::Make),
            camera_model: camera(TiffCommonTag::Model),
            lens_make: md.exif.lens_make.unwrap_or_default(),
            lens_model: md.exif.lens_model.unwrap_or_default(),
        };
        let lens = pentax_dng_lens(&input.root, metadata.focal_length);
        super::makernote_lens::record_display(&mut metadata, lens);
        Ok(metadata)
    })
}

fn thumbnail_from_dynamic_image(
    preview: image::DynamicImage,
    maximum_edge: u32,
    orientation: Orientation,
) -> Result<RawThumbnail> {
    ensure!(maximum_edge > 0, "thumbnail edge must be non-zero");
    let resized =
        crate::thumbnail_cache::downscale_to_fit(preview, maximum_edge.min(8192)).into_rgba8();
    ensure!(
        resized.width() > 0 && resized.height() > 0,
        "DNG preview has invalid dimensions"
    );
    let geometry = Geometry {
        sensor_width: resized.width() as usize,
        sensor_height: resized.height() as usize,
        x: 0,
        y: 0,
        width: resized.width() as usize,
        height: resized.height() as usize,
        active_area: [0, 0, resized.height() as usize, resized.width() as usize],
        orientation,
    };
    let [width, height] = geometry.dimensions();
    let byte_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .context("DNG thumbnail allocation overflow")?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(byte_len)?;
    for y in 0..height as usize {
        for x in 0..width as usize {
            let (sx, sy) = geometry.source(x, y);
            rgba.extend_from_slice(&resized.get_pixel(sx as u32, sy as u32).0);
        }
    }
    Ok(RawThumbnail {
        width,
        height,
        rgba,
    })
}

/// A reduced-resolution image a DNG embeds (NewSubFileType 1): the root
/// IFD's thumbnail or a preview SubIFD.
struct DngPreview<'a> {
    dimensions: [u32; 2],
    color_space: OutputColorSpace,
    source: DngPreviewSource<'a>,
}

/// How a [`DngPreview`] decodes.
enum DngPreviewSource<'a> {
    /// One 8-bit JPEG strip, a complete JPEG stream decoded within the
    /// embedded thumbnail limits.
    JpegStrip(&'a IFD),
    /// The root IFD's image, through Rawler's `thumbnail_image`.
    RawlerThumbnail,
    /// The first preview SubIFD, through Rawler's `preview_image`.
    RawlerPreview,
}

impl DngPreview<'_> {
    fn decode(&self, input: &Input, limits: PreviewLimits) -> Result<image::DynamicImage> {
        let params = RawDecodeParams::default();
        match self.source {
            DngPreviewSource::JpegStrip(ifd) => shared::decode_embedded_jpeg(
                ifd.singlestrip_data_rawsource(&input.source)
                    .context("read DNG preview JPEG")?,
                limits,
            ),
            DngPreviewSource::RawlerThumbnail => input
                .decoder
                .thumbnail_image(&input.source, &params)?
                .context("Rawler found no DNG thumbnail"),
            DngPreviewSource::RawlerPreview => input
                .decoder
                .preview_image(&input.source, &params)?
                .context("Rawler found no DNG preview"),
        }
    }
}

/// The thumbnail and previews of the DNG whose root IFD is `root` that can be
/// decoded, in file order. Rawler decodes only the root's image and the first
/// preview SubIFD, into 16-bit samples; JPEG strips decode here instead, so
/// any preview can be chosen and a large one stays within the thumbnail
/// limits.
fn dng_previews(root: &IFD) -> Vec<DngPreview<'_>> {
    let reduced = |ifd: &IFD| {
        ifd.get_entry(TiffCommonTag::NewSubFileType)
            .map(|entry| entry.force_u32(0))
            == Some(1)
    };
    let sub_previews = root
        .get_sub_ifd_all(TiffCommonTag::SubIFDs)
        .into_iter()
        .flatten()
        .filter(|ifd| reduced(ifd))
        .enumerate()
        .map(|(index, ifd)| (ifd, (index == 0).then_some(DngPreviewSource::RawlerPreview)));
    reduced(root)
        .then_some((root, Some(DngPreviewSource::RawlerThumbnail)))
        .into_iter()
        .chain(sub_previews)
        .filter_map(|(ifd, rawler)| {
            let dimension = |tag| {
                ifd.get_entry(tag)
                    .map(|entry| entry.force_u32(0))
                    .filter(|&edge| edge > 0)
            };
            let dimensions = [
                dimension(TiffCommonTag::ImageWidth)?,
                dimension(TiffCommonTag::ImageLength)?,
            ];
            let source = if is_jpeg_strip(ifd) {
                DngPreviewSource::JpegStrip(ifd)
            } else {
                rawler?
            };
            let color_space = ifd
                .get_entry(DngTag::PreviewColorSpace)
                .and_then(|entry| dng_preview_color_space(entry.force_u32(0)))
                .unwrap_or_default();
            Some(DngPreview {
                dimensions,
                color_space,
                source,
            })
        })
        .collect()
}

/// Whether `ifd` stores its image as one 8-bit JPEG strip of YCbCr or grey
/// samples, the form of a DNG's lossy previews.
fn is_jpeg_strip(ifd: &IFD) -> bool {
    let value = |tag| ifd.get_entry(tag).map(|entry| entry.force_u16(0));
    value(TiffCommonTag::Compression) == Some(CompressionMethod::ModernJPEG as u16)
        && value(TiffCommonTag::BitsPerSample) == Some(8)
        && matches!(
            value(TiffCommonTag::PhotometricInt),
            Some(photometric) if photometric == PhotometricInterpretation::YCbCr as u16
                || photometric == PhotometricInterpretation::BlackIsZero as u16
        )
        && ifd.contains_singlestrip_image()
}

/// Decodes the smallest of the DNG's thumbnail and previews whose long edge
/// covers `maximum_edge` (with the largest's aspect ratio, so a letterboxed
/// thumbnail is not taken), or the largest when none does. The image is not
/// yet upright, and in the returned colour space.
fn embedded_preview(
    input: &Input,
    maximum_edge: u32,
    limits: PreviewLimits,
) -> Result<(image::DynamicImage, OutputColorSpace)> {
    let previews = dng_previews(&input.root);
    let Some((largest, largest_preview)) = previews
        .iter()
        .enumerate()
        .max_by_key(|(_, preview)| preview.dimensions.map(u64::from).iter().product::<u64>())
    else {
        bail!("DNG has no usable embedded thumbnail or preview")
    };
    let chosen = shared::smaller_covering_preview_index(
        largest_preview.dimensions,
        previews.iter().map(|preview| Some(preview.dimensions)),
        maximum_edge,
    )
    .unwrap_or(largest);
    let preview = &previews[chosen];
    let [width, height] = preview.dimensions;
    let image = preview
        .decode(input, limits)
        .with_context(|| format!("decode the {width}x{height} DNG preview"))?;
    Ok((image, preview.color_space))
}

fn embedded_thumbnail(input: &Input, maximum_edge: u32) -> Result<RawThumbnail> {
    let (image, color_space) = embedded_preview(input, maximum_edge, shared::THUMBNAIL_LIMITS)?;
    let thumbnail = thumbnail_from_dynamic_image(image, maximum_edge, input.geometry.orientation)?;
    preview_to_srgb(thumbnail, color_space)
}

/// Decodes the DNG's largest thumbnail or preview at its full size.
pub(super) fn load_full_preview(path: &Path, limits: PreviewLimits) -> Result<FullPreview> {
    guarded(|| {
        let input = open(path)?;
        let (image, color_space) = embedded_preview(&input, u32::MAX, limits)?;
        Ok(FullPreview {
            image,
            orientation: match input.geometry.orientation {
                Orientation::Normal | Orientation::Unknown => ImageOrientation::NoTransforms,
                Orientation::HorizontalFlip => ImageOrientation::FlipHorizontal,
                Orientation::Rotate180 => ImageOrientation::Rotate180,
                Orientation::VerticalFlip => ImageOrientation::FlipVertical,
                Orientation::Transpose => ImageOrientation::Rotate90FlipH,
                Orientation::Rotate90 => ImageOrientation::Rotate90,
                Orientation::Transverse => ImageOrientation::Rotate270FlipH,
                Orientation::Rotate270 => ImageOrientation::Rotate270,
            },
            color_space,
            photo_dimensions: Some(input.geometry.dimensions()),
        })
    })
}

pub(super) fn load_raw_embedded_thumbnail(path: &Path, maximum_edge: u32) -> Result<RawThumbnail> {
    guarded(|| {
        ensure!(maximum_edge > 0, "thumbnail edge must be non-zero");
        embedded_thumbnail(&open(path)?, maximum_edge)
    })
}

pub(super) fn load_raw_thumbnail(path: &Path, maximum_edge: u32) -> Result<RawThumbnail> {
    guarded(|| {
        ensure!(maximum_edge > 0, "thumbnail edge must be non-zero");
        let input = open(path)?;
        let orientation = input.geometry.orientation;

        match embedded_thumbnail(&input, maximum_edge) {
            Ok(thumbnail) => Ok(thumbnail),
            Err(embedded_error) => {
                // Rawler has no scaled-develop API. Only use its full intermediate
                // for genuinely small sources; larger files return an error so the
                // shared router can use LibRaw's half-size fallback instead.
                ensure!(
                    rawler_thumbnail_fallback_allowed(
                        input.geometry.sensor_width,
                        input.geometry.sensor_height
                    ),
                    "DNG has no embedded preview and is too large for the bounded Rawler thumbnail fallback"
                );
                let _render_permit = crate::thumbnail_cache::acquire_rendered_thumbnail_worker();
                let samples = validate_layout(&input)?;
                let raw = decode(path, &input, samples)
                    .context("decode small DNG for thumbnail fallback")?;
                let developed = RawDevelop::default()
                    .develop_intermediate(&raw)
                    .context("develop small DNG thumbnail fallback")?
                    .to_dynamic_image()
                    .context("Rawler could not convert developed DNG thumbnail to an image")?;
                thumbnail_from_dynamic_image(developed, maximum_edge, orientation).with_context(
                    || format!("embedded DNG preview failed first: {embedded_error:#}"),
                )
            }
        }
    })
}
