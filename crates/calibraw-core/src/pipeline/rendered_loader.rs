//! Rendered photos (JPEG, PNG) decoded into the same scene-linear Rec.2020
//! raster path that rendered TIFFs use. The pixels stay display-referred, so
//! an unedited photo renders as it was captured.

use super::display_raster::{
    coding_of, encoded_rgb_to_scene_linear_rec2020, ensure_finite, oriented_dimensions,
    scene_linear_thumbnail, EncodedColorSpace, Primaries, Transfer,
};
use super::exif_metadata::{exif_names_adobe_rgb, ExifSummary};
use super::output_color::OutputColorSpace;
use super::processing::AreaFilter;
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
use std::path::Path;

#[cfg(target_os = "android")]
const MAX_DECODE_BYTES: u64 = 768 * 1024 * 1024;
#[cfg(not(target_os = "android"))]
const MAX_DECODE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub(super) fn load_rendered_image(path: &Path, format: RenderedImageFormat) -> Result<LoadedRaw> {
    let mut decoded = decode(path, format)?;
    decoded.pixels.apply_orientation(decoded.orientation);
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
    let orientation = decoded.orientation;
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
    let stored = scene_linear_thumbnail(width, height, &rgb, true);
    // Turned last: turning the whole photo takes a second buffer of its size and longer than
    // reducing it.
    upright(stored, orientation)
}

fn upright(stored: RawThumbnail, orientation: Orientation) -> Result<RawThumbnail> {
    let pixels = image::RgbaImage::from_raw(stored.width, stored.height, stored.rgba)
        .context("invalid rendered thumbnail buffer")?;
    let mut pixels = DynamicImage::ImageRgba8(pixels);
    pixels.apply_orientation(orientation);
    let pixels = pixels.into_rgba8();
    let (width, height) = pixels.dimensions();
    Ok(RawThumbnail {
        width,
        height,
        rgba: pixels.into_raw(),
    })
}

pub(super) fn load_rendered_display_metadata(
    path: &Path,
    format: RenderedImageFormat,
) -> Result<RawDisplayMetadata> {
    let mut decoder = open_decoder(path, format)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let dimensions = oriented_dimensions(decoder.dimensions(), orientation);
    validate_raw_dimensions(dimensions[0], dimensions[1])?;
    Ok(ExifSummary::read_or_default(path).display_metadata(dimensions))
}

/// Pixels as the file stores them, still in their encoded form, how to turn them upright and
/// how to read their colour.
struct DecodedImage {
    pixels: DynamicImage,
    orientation: Orientation,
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
    decode_with_image(path, format)
        .with_context(|| format!("decode {} {}", format.label(), path.display()))
}

fn decode_with_image(path: &Path, format: RenderedImageFormat) -> Result<DecodedImage> {
    let mut decoder = open_decoder(path, format)?;
    let (width, height) = decoder.dimensions();
    validate_raw_dimensions(width, height)?;
    let icc = decoder.icc_profile().ok().flatten();
    let color = match format {
        RenderedImageFormat::Png => png_color(path, icc)?,
        RenderedImageFormat::Jpeg => jpeg_color(decoder.exif_metadata().ok().flatten(), icc),
    };
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let pixels = DynamicImage::from_decoder(decoder)?;
    Ok(DecodedImage {
        pixels,
        orientation,
        color,
    })
}

/// A JPEG's ICC profile states its colour. Without one it is sRGB, unless its
/// EXIF says that the camera recorded Adobe RGB.
fn jpeg_color(exif: Option<Vec<u8>>, icc: Option<Vec<u8>>) -> SourceColor {
    let adobe_rgb = exif
        .is_some_and(exif_names_adobe_rgb)
        .then(|| coding_of(OutputColorSpace::AdobeRgb))
        .flatten();
    match adobe_rgb {
        Some((primaries, transfer)) => SourceColor {
            icc,
            primaries,
            transfer,
        },
        None => SourceColor {
            icc,
            ..SourceColor::SRGB
        },
    }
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
