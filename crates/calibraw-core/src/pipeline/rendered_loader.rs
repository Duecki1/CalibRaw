//! Rendered photos (JPEG, PNG, HEIC/HEIF) decoded into the same scene-linear
//! Rec.2020 raster path that rendered TIFFs use. The pixels stay
//! display-referred, so an unedited photo renders as it was captured.
//!
//! HEIC/HEIF is HEVC-coded, a patent-licensed codec, so its decoder is built
//! only with the `heic` feature. Without it those files are still recognised
//! and fail as [`ExcludedFormat::Heic`](super::raw_loader::ExcludedFormat).

use super::display_raster::{
    encoded_rgb_to_scene_linear_rec2020, ensure_finite, oriented_dimensions,
    scene_linear_thumbnail, EncodedColorSpace, Primaries, Transfer,
};
use super::exif_metadata::ExifSummary;
use super::processing::AreaFilter;
#[cfg(feature = "heic")]
use super::raw_loader::MAX_RAW_PIXELS;
use super::raw_loader::{
    validate_raw_dimensions, LoadedRaw, RawDisplayMetadata, RawThumbnail, MAX_RAW_EDGE,
};
use super::source_format::RenderedImageFormat;
use crate::matrix::transform;
use crate::thumbnail_cache::thumbnail_dimensions;
use anyhow::{anyhow, Context, Result};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat};
use rayon::iter::{IndexedParallelIterator, ParallelIterator};
use rayon::slice::ParallelSliceMut;
use std::fs::File;
use std::io::BufReader;
#[cfg(feature = "heic")]
use std::io::Read;
use std::path::Path;

#[cfg(target_os = "android")]
const MAX_DECODE_BYTES: u64 = 768 * 1024 * 1024;
#[cfg(not(target_os = "android"))]
const MAX_DECODE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
#[cfg(feature = "heic")]
const MAX_HEIF_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// HEIF metadata (`ftyp` + `meta`) precedes the coded data in practice, so
/// probing a prefix avoids reading whole files while indexing a library.
#[cfg(feature = "heic")]
const HEIF_PROBE_PREFIX_BYTES: u64 = 1024 * 1024;

pub(super) fn load_rendered_image(path: &Path, format: RenderedImageFormat) -> Result<LoadedRaw> {
    let decoded = decode(path, format)?;
    let (width, height) = (decoded.pixels.width(), decoded.pixels.height());
    let rgb = decoded.into_scene_linear_rec2020(path)?;
    let mut raw = LoadedRaw::from_scene_linear_rec2020(width, height, rgb)?;
    ExifSummary::read_or_default(path).apply_to(&mut raw);
    Ok(raw)
}

pub(super) fn load_rendered_thumbnail(
    path: &Path,
    format: RenderedImageFormat,
    maximum_edge: u32,
) -> Result<RawThumbnail> {
    anyhow::ensure!(maximum_edge > 0, "thumbnail edge must be non-zero");
    let decoded = decode(path, format)?;
    let pixels = &decoded.pixels;
    let size = thumbnail_dimensions(pixels.width(), pixels.height(), maximum_edge);
    let [width, height] = size;
    let rgb = if size == [pixels.width(), pixels.height()] {
        decoded.into_scene_linear_rec2020(path)?
    } else if let Some(samples) = pixels.as_flat_samples_u8() {
        decoded.reduce(path, size, samples.samples)?
    } else if let Some(samples) = pixels.as_flat_samples_u16() {
        decoded.reduce(path, size, samples.samples)?
    } else {
        return Err(anyhow!("unsupported rendered thumbnail sample type"));
    };
    Ok(scene_linear_thumbnail(width, height, &rgb, true))
}

pub(super) fn load_rendered_display_metadata(
    path: &Path,
    format: RenderedImageFormat,
) -> Result<RawDisplayMetadata> {
    let dimensions = match format {
        RenderedImageFormat::Heif => heif_dimensions(path)?,
        RenderedImageFormat::Jpeg | RenderedImageFormat::Png => {
            let mut decoder = open_decoder(path, format)?;
            let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
            oriented_dimensions(decoder.dimensions(), orientation)
        }
    };
    validate_raw_dimensions(dimensions[0], dimensions[1])?;
    Ok(ExifSummary::read_or_default(path).display_metadata(dimensions))
}

/// Upright pixels, still in their encoded form, and how to read their colour.
struct DecodedImage {
    pixels: DynamicImage,
    color: SourceColor,
}

struct SourceColor {
    icc: Option<Vec<u8>>,
    // Used directly or as the fallback for an unsupported matrix/TRC profile.
    primaries: Primaries,
    transfer: Transfer,
}

impl SourceColor {
    const SRGB: Self = Self {
        icc: None,
        primaries: Primaries::Srgb,
        transfer: Transfer::Srgb,
    };
}

impl DecodedImage {
    /// Decode the transfer before filtering. The only float RGB allocation
    /// scales with the thumbnail, even for a large tagged JPEG or 16-bit PNG.
    fn reduce<T: image::Primitive + Into<usize> + Sync>(
        &self,
        path: &Path,
        [width, height]: [u32; 2],
        samples: &[T],
    ) -> Result<Vec<f32>> {
        let max_code = T::DEFAULT_MAX_VALUE.into();
        let profile = self.color.icc.as_deref().and_then(|bytes| {
            super::color_profile::input_transfer_table(bytes, max_code)
                .map_err(|error| warn_unsupported_icc(path, error))
                .ok()
        });
        let (table, matrix) = if let Some((table, matrix)) = profile {
            (table, Some(matrix))
        } else {
            let curve = self.color.transfer;
            let table = (0..=max_code)
                .map(|code| [curve.decode(code as f32 / max_code as f32); 3])
                .collect();
            (table, self.color.primaries.to_rec2020())
        };
        let stride = usize::from(self.pixels.color().channel_count());
        // Match into_rgb32f: replicate grey and discard alpha. DynamicImage
        // stores interleaved rows with no padding.
        let offsets = if stride < 3 { [0; 3] } else { [0, 1, 2] };
        let source_width = self.pixels.width();
        let area = AreaFilter::new([source_width, self.pixels.height()], [width, height]);
        let mut rgb = vec![0.0; width as usize * height as usize * 3];
        rgb.par_chunks_exact_mut(width as usize * 3)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, pixel) in row.chunks_exact_mut(3).enumerate() {
                    let mean = area.average(x, y, |sx, sy| {
                        let start = (sy * source_width as usize + sx) * stride;
                        std::array::from_fn(|i| table[samples[start + offsets[i]].into()][i])
                    });
                    pixel.copy_from_slice(&matrix.map_or(mean, |m| transform(m, mean)));
                }
            });
        ensure_finite(&rgb)?;
        Ok(rgb)
    }

    fn into_scene_linear_rec2020(self, path: &Path) -> Result<Vec<f32>> {
        let mut rgb = self.pixels.into_rgb32f().into_raw();
        let coded = EncodedColorSpace::Coded {
            primaries: self.color.primaries,
            transfer: self.color.transfer,
        };
        let space = self
            .color
            .icc
            .as_deref()
            .map_or(coded, EncodedColorSpace::Icc);
        if let Err(error) = encoded_rgb_to_scene_linear_rec2020(&mut rgb, space) {
            warn_unsupported_icc(path, error);
            encoded_rgb_to_scene_linear_rec2020(&mut rgb, coded)?;
        }
        ensure_finite(&rgb)?;
        Ok(rgb)
    }
}

fn warn_unsupported_icc(path: &Path, error: anyhow::Error) {
    let message = format!(
        "embedded ICC profile in {} is not supported; using fallback colour information: {error:#}",
        path.display()
    );
    log::warn!("{message}");
    crate::diagnostics::record(message);
}

fn decode(path: &Path, format: RenderedImageFormat) -> Result<DecodedImage> {
    match format {
        RenderedImageFormat::Jpeg | RenderedImageFormat::Png => decode_with_image(path, format),
        RenderedImageFormat::Heif => decode_heif(path),
    }
    .with_context(|| format!("decode {} {}", format.label(), path.display()))
}

fn decode_with_image(path: &Path, format: RenderedImageFormat) -> Result<DecodedImage> {
    let mut decoder = open_decoder(path, format)?;
    let (width, height) = decoder.dimensions();
    validate_raw_dimensions(width, height)?;
    let icc = decoder.icc_profile().ok().flatten();
    let color = if format == RenderedImageFormat::Png {
        png_color(path, icc)?
    } else {
        SourceColor {
            icc,
            ..SourceColor::SRGB
        }
    };
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut pixels = DynamicImage::from_decoder(decoder)?;
    pixels.apply_orientation(orientation);
    Ok(DecodedImage { pixels, color })
}

/// The image decoder exposes the ICC profile and orientation but not all
/// PNG colour chunks. Read just the header again without inflating the
/// profile or text. PNG 3 precedence is cICP, iCCP, sRGB, then gAMA/cHRM.
fn png_color(path: &Path, icc: Option<Vec<u8>>) -> Result<SourceColor> {
    let mut decoder = png::Decoder::new(BufReader::new(File::open(path)?));
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_ignore_text_chunk(true);
    let reader = decoder.read_info()?;
    let info = reader.info();
    if let Some(codes) = info.coding_independent_code_points {
        if let (0, true, Some(primaries), Some(transfer)) = (
            codes.matrix_coefficients,
            codes.is_video_full_range_image,
            Primaries::from_h273(codes.color_primaries.into()),
            Transfer::from_h273(codes.transfer_function.into()),
        ) {
            return Ok(SourceColor {
                icc: None,
                primaries,
                transfer,
            });
        }
    }
    let mut color = SourceColor {
        icc,
        ..SourceColor::SRGB
    };
    if info.srgb.is_none() {
        if let Some(gamma) = info.gama_chunk.map(|g| g.into_scaled()).filter(|g| *g > 0) {
            // gAMA is the encoding exponent, the inverse of our decoding curve.
            color.transfer = if gamma == 100_000 {
                Transfer::Linear
            } else {
                Transfer::Gamma(100_000.0 / gamma as f32)
            };
        }
        if let Some(c) = info.chrm_chunk {
            let xy = [c.white, c.red, c.green, c.blue]
                .map(|(x, y)| [x, y].map(|value| f64::from(value.into_scaled()) / 100_000.0));
            if let Some(matrix) = super::output_color::rgb_to_rec2020(xy) {
                color.primaries = Primaries::ToRec2020(matrix);
            }
        }
    }
    Ok(color)
}

fn open_decoder(path: &Path, format: RenderedImageFormat) -> Result<impl ImageDecoder> {
    let image_format = match format {
        RenderedImageFormat::Jpeg => ImageFormat::Jpeg,
        RenderedImageFormat::Png => ImageFormat::Png,
        RenderedImageFormat::Heif => return Err(anyhow!("HEIF is not decoded by the image crate")),
    };
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut reader = image::ImageReader::with_format(BufReader::new(file), image_format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_RAW_EDGE);
    limits.max_image_height = Some(MAX_RAW_EDGE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    Ok(reader.into_decoder()?)
}

#[cfg(feature = "heic")]
fn decode_heif(path: &Path) -> Result<DecodedImage> {
    let bytes = read_heif(path, None)?;
    heif_guarded(|| {
        let info = heic_rs::probe(&bytes)?;
        validate_raw_dimensions(info.width, info.height)?;
        let color = heif_color(&bytes)?;
        let options = heic_rs::DecodeOptions::default()
            .with_layout(heic_rs::PixelLayout::Rgb16)
            .with_max_pixels(Some(MAX_RAW_PIXELS))
            .with_alpha(false);
        let image = heic_rs::decode(&bytes, &options)?;
        let samples = image
            .data
            .chunks_exact(2)
            .map(|sample| u16::from_ne_bytes([sample[0], sample[1]]))
            .collect();
        let pixels = image::ImageBuffer::from_raw(image.width, image.height, samples)
            .context("HEIF decoder returned a buffer that does not match its dimensions")?;
        Ok(DecodedImage {
            pixels: DynamicImage::ImageRgb16(pixels),
            color,
        })
    })
}

/// heic-rs is young; a panic on a malformed or unusual file must surface as
/// an ordinary decode error instead of taking down the worker thread.
#[cfg(feature = "heic")]
fn heif_guarded<T>(operation: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation))
        .map_err(|_| anyhow!("the HEIF decoder rejected malformed or unsupported data"))?
}

/// Colour comes from the primary item, or from its first tile when a grid
/// image only describes colour on the coded tiles.
#[cfg(feature = "heic")]
fn heif_color(bytes: &[u8]) -> Result<SourceColor> {
    let context = heic_rs::context::Context::open(bytes)?;
    let primary = context.meta.primary;
    let mut items = vec![primary];
    if let Some((_, tiles)) = context.grid(primary)? {
        items.extend(tiles.first());
    }
    for item in items {
        let props = context.props(item)?;
        if let Some(profile) = context.icc(&props) {
            return Ok(SourceColor {
                icc: Some(profile.to_vec()),
                ..SourceColor::SRGB
            });
        }
        if let Some(nclx) = props.nclx {
            return Ok(SourceColor {
                icc: None,
                primaries: Primaries::from_h273(nclx.primaries).unwrap_or(Primaries::Srgb),
                transfer: Transfer::from_h273(nclx.transfer).unwrap_or(Transfer::Srgb),
            });
        }
    }
    Ok(SourceColor::SRGB)
}

#[cfg(feature = "heic")]
fn heif_dimensions(path: &Path) -> Result<[u32; 2]> {
    let prefix = read_heif(path, Some(HEIF_PROBE_PREFIX_BYTES))?;
    let info = match heif_guarded(|| Ok(heic_rs::probe(&prefix)?)) {
        Ok(info) => info,
        Err(_) => {
            let bytes = read_heif(path, None)?;
            heif_guarded(|| Ok(heic_rs::probe(&bytes)?))?
        }
    };
    Ok([info.width, info.height])
}

#[cfg(feature = "heic")]
fn read_heif(path: &Path, limit: Option<u64>) -> Result<Vec<u8>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let length = file
        .metadata()
        .with_context(|| format!("inspect {}", path.display()))?
        .len();
    anyhow::ensure!(
        length <= MAX_HEIF_FILE_BYTES,
        "HEIF file is {length} bytes; the limit is {MAX_HEIF_FILE_BYTES}"
    );
    let take = limit.map_or(length, |limit| limit.min(length));
    let mut bytes = Vec::with_capacity(usize::try_from(take).unwrap_or(0));
    file.take(take)
        .read_to_end(&mut bytes)
        .with_context(|| format!("read {}", path.display()))?;
    Ok(bytes)
}

#[cfg(not(feature = "heic"))]
fn decode_heif(_path: &Path) -> Result<DecodedImage> {
    Err(heic_left_out())
}

#[cfg(not(feature = "heic"))]
fn heif_dimensions(_path: &Path) -> Result<[u32; 2]> {
    Err(heic_left_out())
}

#[cfg(not(feature = "heic"))]
fn heic_left_out() -> anyhow::Error {
    super::raw_loader::excluded_format_error(
        super::raw_loader::ExcludedFormat::Heic,
        "this build of CalibRaw leaves out the HEIC/HEIF (HEVC) decoder".to_owned(),
    )
}
