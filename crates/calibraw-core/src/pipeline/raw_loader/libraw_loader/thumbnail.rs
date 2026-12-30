//! Embedded and processed RAW thumbnails, validated before decoding.

use super::*;
use crate::pipeline::display_raster::{dng_preview_color_space, preview_to_srgb};
use crate::pipeline::raw_loader::{FullPreview, PreviewLimits};
use crate::pipeline::{OutputColorSpace, RawDisplayMetadata};

#[cfg(target_os = "android")]
pub(super) const MAX_EMBEDDED_THUMBNAIL_BYTES: usize = 64 * 1024 * 1024;
#[cfg(not(target_os = "android"))]
pub(super) const MAX_EMBEDDED_THUMBNAIL_BYTES: usize = 128 * 1024 * 1024;
#[cfg(target_os = "android")]
const MAX_THUMBNAIL_SOURCE_EDGE: u32 = 8_192;
#[cfg(not(target_os = "android"))]
const MAX_THUMBNAIL_SOURCE_EDGE: u32 = 65_535;
#[cfg(target_os = "android")]
const MAX_THUMBNAIL_DECODE_BYTES: u64 = 64 * 1024 * 1024;
#[cfg(not(target_os = "android"))]
const MAX_THUMBNAIL_DECODE_BYTES: u64 = 256 * 1024 * 1024;
pub(in crate::pipeline::raw_loader) const THUMBNAIL_LIMITS: PreviewLimits = PreviewLimits {
    edge: MAX_THUMBNAIL_SOURCE_EDGE,
    decoded_bytes: MAX_THUMBNAIL_DECODE_BYTES,
};
#[cfg(target_os = "android")]
const MAX_ANDROID_THUMBNAIL_FALLBACK_SENSOR_PIXELS: u64 = MAX_SENSOR_PIXELS;

pub(in crate::pipeline::raw_loader) fn load_raw_embedded_thumbnail(
    path: &Path,
    maximum_edge: u32,
) -> Result<RawThumbnail> {
    validate_input_file(path, MAX_RAW_FILE_BYTES, "embedded RAW thumbnail input")?;
    anyhow::ensure!(maximum_edge > 0, "thumbnail edge must be non-zero");
    load_embedded_thumbnail(path, maximum_edge).map(|(thumbnail, _)| thumbnail)
}

pub(in crate::pipeline::raw_loader) fn load_raw_thumbnail(
    path: &Path,
    maximum_edge: u32,
) -> Result<RawThumbnail> {
    load_raw_thumbnail_with_display_metadata(path, maximum_edge).map(|(thumbnail, _)| thumbnail)
}

/// Loads a thumbnail like [`load_raw_thumbnail`] and returns the display
/// metadata LibRaw parsed while opening the file, so callers needing both open
/// it once. The metadata is `None` when the header yields no valid dimensions.
pub(in crate::pipeline::raw_loader) fn load_raw_thumbnail_with_display_metadata(
    path: &Path,
    maximum_edge: u32,
) -> Result<(RawThumbnail, Option<RawDisplayMetadata>)> {
    validate_input_file(path, MAX_RAW_FILE_BYTES, "RAW thumbnail input")?;
    anyhow::ensure!(maximum_edge > 0, "thumbnail edge must be non-zero");

    match load_embedded_thumbnail(path, maximum_edge) {
        Ok(loaded) => Ok(loaded),
        Err(embedded_error) => load_processed_thumbnail(path, maximum_edge, THUMBNAIL_LIMITS)
            .with_context(|| format!("embedded RAW preview was unavailable ({embedded_error:#})")),
    }
}

fn load_embedded_thumbnail(
    path: &Path,
    maximum_edge: u32,
) -> Result<(RawThumbnail, Option<RawDisplayMetadata>)> {
    // File reads end with the in-memory copy; decoding runs outside the read gate.
    let preview = crate::serialized_reads::run(|| {
        unpack_embedded_preview(path, maximum_edge, THUMBNAIL_LIMITS)
    })?;
    let decoded = decode_processed(&preview.image, THUMBNAIL_LIMITS)?;
    let thumbnail = upright_thumbnail(decoded, maximum_edge, preview.orientation);
    Ok((
        preview_to_srgb(thumbnail, preview.color_space)?,
        preview.display_metadata,
    ))
}

/// Decodes the photo's largest embedded preview at its full size.
pub(in crate::pipeline::raw_loader) fn load_full_preview(
    path: &Path,
    limits: PreviewLimits,
) -> Result<FullPreview> {
    validate_input_file(path, MAX_RAW_FILE_BYTES, "embedded RAW preview input")?;
    let preview = crate::serialized_reads::run(|| unpack_embedded_preview(path, u32::MAX, limits))?;
    Ok(FullPreview {
        image: decode_processed(&preview.image, limits)?,
        orientation: orientation_of_flip(preview.orientation),
        color_space: preview.color_space,
        photo_dimensions: preview.display_metadata.map(|metadata| metadata.dimensions),
    })
}

/// Decodes the smallest embedded preview that covers `maximum_edge`, reduced to
/// fit it; `None` when that one is twice as long or longer, which takes as much
/// time as the photo's full-size picture.
pub(in crate::pipeline::raw_loader) fn load_small_preview(
    path: &Path,
    maximum_edge: u32,
) -> Result<Option<RawThumbnail>> {
    validate_input_file(path, MAX_RAW_FILE_BYTES, "embedded RAW preview input")?;
    let unpacked = crate::serialized_reads::run(|| {
        let ctx = open_libraw(path)?;
        let index = smaller_covering_preview(&ctx, maximum_edge);
        let long_edge = {
            let raw = ctx.data();
            let [width, height] = match index {
                Some(index) => {
                    let item = &raw.thumbs_list.thumblist[index];
                    [item.twidth, item.theight]
                }
                None => [raw.thumbnail.twidth, raw.thumbnail.theight],
            };
            u32::from(width.max(height))
        };
        if !(maximum_edge..maximum_edge.saturating_mul(2)).contains(&long_edge) {
            return Ok(None);
        }
        let color_space = preview_color_space(&ctx);
        let unpacked = unpack_preview(&ctx, index, THUMBNAIL_LIMITS)?;
        anyhow::Ok(Some((unpacked, color_space)))
    })?;
    let Some(((image, orientation), color_space)) = unpacked else {
        return Ok(None);
    };
    let decoded = decode_processed(&image, THUMBNAIL_LIMITS)?;
    let preview = upright_thumbnail(decoded, maximum_edge, orientation);
    preview_to_srgb(preview, color_space).map(Some)
}

/// An embedded preview copied out of a file, and what the file says about it.
struct EmbeddedPreview {
    image: ProcessedImage,
    /// LibRaw's flip code.
    orientation: i32,
    color_space: OutputColorSpace,
    display_metadata: Option<RawDisplayMetadata>,
}

/// The colour space of the file's previews: the one the camera was set to, which the
/// preview's own JPEG often does not name. The maker notes come first, since Canon
/// states sRGB in the interoperability tag of its Adobe RGB files (LibRaw's
/// `parse_exif_interop`).
fn preview_color_space(ctx: &LibRawContext) -> OutputColorSpace {
    let data = ctx.data();
    if data.idata.dng_version != 0 {
        let stated = dng_preview_color_space(data.color.dng_levels.preview_colorspace);
        if let Some(space) = stated {
            return space;
        }
    }
    let maker_notes = ffi::LibRaw_colorspace::from(data.makernotes.common.ColorSpace);
    let exif = data.color.ExifColorSpace as ffi::LibRaw_colorspace;
    let stated = [maker_notes, exif].into_iter().find(|space| {
        !matches!(
            *space,
            ffi::LibRaw_colorspace_LIBRAW_COLORSPACE_NotFound
                | ffi::LibRaw_colorspace_LIBRAW_COLORSPACE_Unknown
        )
    });
    match stated {
        Some(ffi::LibRaw_colorspace_LIBRAW_COLORSPACE_AdobeRGB) => OutputColorSpace::AdobeRgb,
        Some(ffi::LibRaw_colorspace_LIBRAW_COLORSPACE_ProPhotoRGB) => OutputColorSpace::ProPhotoRgb,
        _ => OutputColorSpace::Srgb,
    }
}

/// Unpacks the smallest embedded preview that still covers `maximum_edge`, or
/// LibRaw's default (usually the largest) when no smaller one qualifies.
fn unpack_embedded_preview(
    path: &Path,
    maximum_edge: u32,
    limits: PreviewLimits,
) -> Result<EmbeddedPreview> {
    let ctx = open_libraw(path)?;
    let color_space = preview_color_space(&ctx);
    let display_metadata = display_metadata_from_context(&ctx).ok();
    let (image, orientation) = match smaller_covering_preview(&ctx, maximum_edge) {
        None => unpack_preview(&ctx, None, limits)?,
        Some(index) => match unpack_preview(&ctx, Some(index), limits) {
            Ok(unpacked) => unpacked,
            Err(error) => {
                log::debug!(
                    "smaller embedded preview {index} of {} failed, using the default: {error:#}",
                    path.display()
                );
                // A failed unpack leaves the context describing that preview.
                unpack_preview(&open_libraw(path)?, None, limits)?
            }
        },
    };
    Ok(EmbeddedPreview {
        image,
        orientation,
        color_space,
        display_metadata,
    })
}

/// Unpacks `thumbs_list[index]`, or LibRaw's default preview for `None`, and
/// copies it out of the context.
fn unpack_preview(
    ctx: &LibRawContext,
    index: Option<usize>,
    limits: PreviewLimits,
) -> Result<(ProcessedImage, i32)> {
    // LibRaw 0.22 reports the preview's format and channel count only once it
    // is unpacked; its declared length is known after open and bounds the
    // allocation that unpacking makes.
    let declared_length = match index {
        Some(index) => ctx.data().thumbs_list.thumblist[index].tlength,
        None => ctx.data().thumbnail.tlength,
    };
    validate_embedded_thumbnail_length(declared_length)?;
    // SAFETY: `ctx` is a live context with a file opened (type invariant);
    // `index` is below `thumbcount` (`smaller_covering_preview`).
    let status = match index {
        Some(index) => {
            let index = i32::try_from(index).context("embedded preview index overflow")?;
            unsafe { ffi::libraw_unpack_thumb_ex(ctx.raw, index) }
        }
        None => unsafe { ffi::libraw_unpack_thumb(ctx.raw) },
    };
    check_libraw(status, "unpack RAW thumbnail")?;
    validate_embedded_thumbnail_header(ctx, limits)?;
    let orientation = embedded_thumbnail_orientation(ctx);

    let mut error = 0;
    // SAFETY: `ctx` is a live context whose preview was just unpacked.
    let image = unsafe { ffi::libraw_dcraw_make_mem_thumb(ctx.raw, &mut error) };
    // The copy is malloc'd independently of the context and freed by the
    // context-free `libraw_dcraw_clear_mem`, so it outlives `ctx`.
    let image = ProcessedImage::new(image, error, "make in-memory RAW thumbnail")?;
    Ok((image, orientation))
}

fn smaller_covering_preview(ctx: &LibRawContext, maximum_edge: u32) -> Option<usize> {
    let raw = ctx.data();
    let list = &raw.thumbs_list;
    let count = usize::try_from(list.thumbcount)
        .unwrap_or(0)
        .min(list.thumblist.len());
    smaller_covering_preview_index(
        [raw.thumbnail.twidth, raw.thumbnail.theight].map(u32::from),
        list.thumblist[..count].iter().map(|item| {
            (item.tformat == ffi::LibRaw_internal_thumbnail_formats_LIBRAW_INTERNAL_THUMBNAIL_JPEG
                && item.tlength > 0)
                .then(|| [item.twidth, item.theight].map(u32::from))
        }),
        maximum_edge,
    )
}

/// Previews whose long/short edge ratio differs from the default preview's by
/// more than this are treated as letterboxed or cropped and never chosen.
const PREVIEW_ASPECT_TOLERANCE: f64 = 0.02;

/// The index of the smallest of `previews` (`[width, height]`, `None` for one
/// the caller cannot decode) whose long edge covers `maximum_edge`, has the
/// default preview's aspect ratio and is smaller than the default: LibRaw's
/// default preview, or a DNG's largest. `None` keeps the default, including
/// when its dimensions are unknown.
pub(in crate::pipeline::raw_loader) fn smaller_covering_preview_index(
    default_dimensions: [u32; 2],
    previews: impl IntoIterator<Item = Option<[u32; 2]>>,
    maximum_edge: u32,
) -> Option<usize> {
    let default_pixels = pixel_count(default_dimensions)?;
    let default_aspect = aspect_ratio(default_dimensions)?;
    previews
        .into_iter()
        .enumerate()
        .filter_map(|(index, dimensions)| Some((index, dimensions?)))
        .filter(|(_, dimensions)| {
            let [width, height] = *dimensions;
            width.max(height) >= maximum_edge
                && pixel_count(*dimensions).is_some_and(|pixels| pixels < default_pixels)
                && aspect_ratio(*dimensions).is_some_and(|aspect| {
                    (aspect - default_aspect).abs() <= default_aspect * PREVIEW_ASPECT_TOLERANCE
                })
        })
        .min_by_key(|(_, dimensions)| pixel_count(*dimensions))
        .map(|(index, _)| index)
}

fn pixel_count([width, height]: [u32; 2]) -> Option<u64> {
    (width > 0 && height > 0).then(|| u64::from(width) * u64::from(height))
}

/// Long edge over short edge, so rotated previews compare equal.
fn aspect_ratio([width, height]: [u32; 2]) -> Option<f64> {
    (width > 0 && height > 0).then(|| f64::from(width.max(height)) / f64::from(width.min(height)))
}

fn validate_embedded_thumbnail_length(length: u32) -> Result<usize> {
    let length = usize::try_from(length).context("embedded RAW preview length overflow")?;
    anyhow::ensure!(
        length > 0 && length <= MAX_EMBEDDED_THUMBNAIL_BYTES,
        "embedded RAW preview payload size {length} is outside the safe range"
    );
    Ok(length)
}

fn validate_embedded_thumbnail_header(ctx: &LibRawContext, limits: PreviewLimits) -> Result<()> {
    let thumbnail = &ctx.data().thumbnail;
    validate_embedded_thumbnail_metadata(
        thumbnail.tformat,
        thumbnail.twidth,
        thumbnail.theight,
        thumbnail.tlength,
        thumbnail.tcolors,
        limits,
    )
}

pub(super) fn validate_embedded_thumbnail_metadata(
    format: ffi::LibRaw_thumbnail_formats,
    width: u16,
    height: u16,
    length: u32,
    colors: i32,
    limits: PreviewLimits,
) -> Result<()> {
    let length = validate_embedded_thumbnail_length(length)?;

    match format {
        ffi::LibRaw_thumbnail_formats_LIBRAW_THUMBNAIL_JPEG => {
            if width != 0 || height != 0 {
                anyhow::ensure!(
                    width > 0
                        && height > 0
                        && u32::from(width) <= limits.edge
                        && u32::from(height) <= limits.edge,
                    "embedded JPEG preview {width}x{height} is outside the safe dimension range"
                );
            }
        }
        ffi::LibRaw_thumbnail_formats_LIBRAW_THUMBNAIL_BITMAP => {
            anyhow::ensure!(
                width > 0
                    && height > 0
                    && u32::from(width) <= limits.edge
                    && u32::from(height) <= limits.edge,
                "embedded bitmap preview {width}x{height} is outside the safe dimension range"
            );
            anyhow::ensure!(
                matches!(colors, 1 | 3),
                "unsupported {colors}-channel embedded bitmap preview"
            );
            let expected = usize::from(width)
                .checked_mul(usize::from(height))
                .and_then(|pixels| pixels.checked_mul(colors as usize))
                .context("embedded bitmap preview byte count overflow")?;
            anyhow::ensure!(
                expected <= length
                    && u64::try_from(expected).unwrap_or(u64::MAX) <= limits.decoded_bytes,
                "embedded bitmap preview metadata requires {expected} bytes but declares {length}"
            );
        }
        _ => {
            return Err(anyhow!("unsupported embedded RAW preview format {format}"));
        }
    }
    Ok(())
}

/// Develops a thumbnail from the sensor data, for a RAW without a usable
/// embedded preview, at the exposure the editor opens the photo with. LibRaw's
/// automatic brightening stays off: it scales every photo until 1% of its
/// pixels clip, which makes the shots of an exposure bracket look alike. No
/// camera profile is applied, so a profile's own exposure offset is not either.
/// Refuses one that exceeds `limits` before it is reduced to `maximum_edge`.
pub(in crate::pipeline::raw_loader) fn load_processed_thumbnail(
    path: &Path,
    maximum_edge: u32,
    limits: PreviewLimits,
) -> Result<(RawThumbnail, Option<RawDisplayMetadata>)> {
    let _render_permit = crate::thumbnail_cache::acquire_rendered_thumbnail_worker();
    // Unpacking reads the sensor payload; processing runs outside the read gate.
    let (ctx, display_metadata) = crate::serialized_reads::run(|| -> Result<_> {
        let mut ctx = open_libraw(path)?;
        // Read before processing parameters and unpacking touch the context.
        let display_metadata = display_metadata_from_context(&ctx).ok();
        #[cfg(target_os = "android")]
        {
            let sizes = &ctx.data().rawdata.sizes;
            let sensor_pixels = u64::from(sizes.raw_width)
                .checked_mul(u64::from(sizes.raw_height))
                .context("RAW thumbnail fallback sensor dimensions overflow")?;
            anyhow::ensure!(
                sensor_pixels <= MAX_ANDROID_THUMBNAIL_FALLBACK_SENSOR_PIXELS,
                "embedded preview is unavailable and the {sensor_pixels}-pixel sensor exceeds the Android sensor safety limit"
            );
        }
        let raw = ctx.data();
        let default_exposure_ev =
            resolve_default_exposure_ev(declared_baseline_exposure(&raw.color, &raw.idata), 0.0)
                + withheld_exposure_ev(raw);
        let params = &mut ctx.data_mut().params;
        params.half_size = 1;
        params.use_camera_wb = 1;
        params.output_color = 1;
        params.output_bps = 8;
        params.user_flip = -1;
        params.no_auto_bright = 1;
        // A linear gain: LibRaw divides the white point of its output curve by it.
        params.bright = default_exposure_ev.exp2();
        unpack(&ctx, "unpack RAW thumbnail fallback")?;
        Ok((ctx, display_metadata))
    })?;
    // SAFETY: `ctx` is a live context whose sensor data was just unpacked.
    check_libraw(
        unsafe { ffi::libraw_dcraw_process(ctx.raw) },
        "process RAW thumbnail fallback",
    )?;

    let mut error = 0;
    // SAFETY: `ctx` is a live context that was just processed.
    let image = unsafe { ffi::libraw_dcraw_make_mem_image(ctx.raw, &mut error) };
    let image = ProcessedImage::new(image, error, "make fallback RAW thumbnail")?;
    let thumbnail = upright_thumbnail(decode_processed(&image, limits)?, maximum_edge, 0);
    Ok((thumbnail, display_metadata))
}

fn embedded_thumbnail_orientation(ctx: &LibRawContext) -> i32 {
    let raw = ctx.data();
    let selected = &raw.thumbnail;
    let thumbnail_list = &raw.thumbs_list;
    let count = usize::try_from(thumbnail_list.thumbcount)
        .unwrap_or(0)
        .min(thumbnail_list.thumblist.len());
    matching_thumbnail_orientation(
        (selected.twidth, selected.theight, selected.tlength),
        thumbnail_list.thumblist[..count].iter().map(|thumbnail| {
            (
                thumbnail.twidth,
                thumbnail.theight,
                thumbnail.tlength,
                thumbnail.tflip,
            )
        }),
    )
    .unwrap_or(raw.rawdata.sizes.flip)
}

/// The LibRaw flip code of the listed preview matching `selected`, when that
/// preview carries its own orientation.
///
/// LibRaw marks previews found outside TIFF IFDs (CR3, ORF, RW2, RAF) with
/// `0xFFFF`, but TIFF IFD previews start zeroed and only get a flip from an
/// Orientation tag, so 0 also means "not stated": NEF SubIFD previews and many
/// DNG previews have none while the photo is rotated. LibRaw reads 0 the same
/// way when choosing the image flip, so both fall back to the photo's flip.
pub(super) fn matching_thumbnail_orientation(
    selected: (u16, u16, u32),
    candidates: impl IntoIterator<Item = (u16, u16, u32, u16)>,
) -> Option<i32> {
    candidates.into_iter().find_map(|candidate| {
        let (width, height, length, flip) = candidate;
        (flip != 0 && flip != u16::MAX && (width, height, length) == selected)
            .then_some(i32::from(flip))
    })
}

/// An image LibRaw copied out of a context. The pointer is non-null, came from
/// `libraw_dcraw_make_mem_*` and is freed when this drops; it does not depend
/// on the context, which may be closed first.
struct ProcessedImage(pub(super) *mut ffi::libraw_processed_image_t);

impl ProcessedImage {
    pub(super) fn new(
        image: *mut ffi::libraw_processed_image_t,
        error: i32,
        action: &str,
    ) -> Result<Self> {
        if image.is_null() {
            check_libraw(error, action)?;
            return Err(anyhow!("LibRaw failed to {action}: no image was returned"));
        }
        Ok(Self(image))
    }
}

impl Drop for ProcessedImage {
    fn drop(&mut self) {
        // SAFETY: the pointer came from `libraw_dcraw_make_mem_*` and is freed
        // exactly once (type invariant).
        unsafe { ffi::libraw_dcraw_clear_mem(self.0) };
    }
}

/// The pixels of `image` as LibRaw stores them, not yet upright.
fn decode_processed(image: &ProcessedImage, limits: PreviewLimits) -> Result<image::DynamicImage> {
    // SAFETY: `image` owns a valid processed image (type invariant).
    let processed = unsafe { &*image.0 };
    let data_size = processed.data_size as usize;
    anyhow::ensure!(data_size > 0, "LibRaw returned an empty thumbnail");
    // SAFETY: `data` is a trailing array of `data_size` bytes allocated with
    // the image, which `image` keeps alive for this borrow.
    let data = unsafe { std::slice::from_raw_parts(processed.data.as_ptr(), data_size) };

    let decoded = match processed.type_ {
        ffi::LibRaw_image_formats_LIBRAW_IMAGE_JPEG => decode_embedded_jpeg(data, limits)?,
        ffi::LibRaw_image_formats_LIBRAW_IMAGE_BITMAP => {
            anyhow::ensure!(
                processed.bits == 8,
                "unsupported {}-bit RAW thumbnail",
                processed.bits
            );
            let width = u32::from(processed.width);
            let height = u32::from(processed.height);
            let colors = usize::from(processed.colors);
            anyhow::ensure!(
                width > 0 && height > 0,
                "LibRaw returned an empty bitmap thumbnail"
            );
            anyhow::ensure!(
                width <= limits.edge && height <= limits.edge,
                "LibRaw bitmap thumbnail {width}x{height} exceeds the safe edge limit"
            );
            anyhow::ensure!(
                matches!(colors, 1 | 3),
                "unsupported {colors}-channel RAW thumbnail"
            );
            let pixels = usize::try_from(width)
                .ok()
                .and_then(|width| {
                    usize::try_from(height)
                        .ok()
                        .and_then(|height| width.checked_mul(height))
                })
                .context("RAW thumbnail dimensions overflow")?;
            let expected = pixels
                .checked_mul(colors)
                .context("RAW thumbnail byte count overflow")?;
            anyhow::ensure!(
                u64::try_from(expected).unwrap_or(u64::MAX) <= limits.decoded_bytes,
                "LibRaw bitmap thumbnail requires {expected} decoded bytes, exceeding the safe allocation limit"
            );
            anyhow::ensure!(data.len() >= expected, "truncated bitmap RAW thumbnail");
            if colors == 3 {
                let buffer = image::RgbImage::from_raw(width, height, data[..expected].to_vec())
                    .context("invalid RGB RAW thumbnail buffer")?;
                image::DynamicImage::ImageRgb8(buffer)
            } else {
                let buffer = image::GrayImage::from_raw(width, height, data[..expected].to_vec())
                    .context("invalid grayscale RAW thumbnail buffer")?;
                image::DynamicImage::ImageLuma8(buffer)
            }
        }
        format => return Err(anyhow!("unsupported LibRaw thumbnail format {format}")),
    };
    Ok(decoded)
}

/// The orientation a LibRaw flip code stands for.
fn orientation_of_flip(flip: i32) -> image::metadata::Orientation {
    match flip {
        1 => image::metadata::Orientation::FlipHorizontal,
        2 => image::metadata::Orientation::FlipVertical,
        3 => image::metadata::Orientation::Rotate180,
        4 => image::metadata::Orientation::Rotate90FlipH,
        5 => image::metadata::Orientation::Rotate270,
        6 => image::metadata::Orientation::Rotate90,
        7 => image::metadata::Orientation::Rotate270FlipH,
        _ => image::metadata::Orientation::NoTransforms,
    }
}

fn upright_thumbnail(
    decoded: image::DynamicImage,
    maximum_edge: u32,
    orientation: i32,
) -> RawThumbnail {
    let mut oriented = crate::thumbnail_cache::downscale_to_fit(decoded, maximum_edge);
    oriented.apply_orientation(orientation_of_flip(orientation));
    let thumbnail = oriented.to_rgba8();
    let (width, height) = thumbnail.dimensions();
    RawThumbnail {
        width,
        height,
        rgba: thumbnail.into_raw(),
    }
}

/// Decodes an embedded JPEG preview, refusing one whose payload, edges or
/// decoded size exceed `limits` before allocating its pixels.
pub(in crate::pipeline::raw_loader) fn decode_embedded_jpeg(
    data: &[u8],
    limits: PreviewLimits,
) -> Result<image::DynamicImage> {
    anyhow::ensure!(
        !data.is_empty() && data.len() <= MAX_EMBEDDED_THUMBNAIL_BYTES,
        "embedded JPEG preview payload size {} is outside the safe range",
        data.len()
    );
    let dimensions_reader =
        image::ImageReader::with_format(Cursor::new(data), image::ImageFormat::Jpeg);
    let (width, height) = dimensions_reader
        .into_dimensions()
        .context("inspect embedded JPEG thumbnail")?;
    anyhow::ensure!(
        width > 0 && height > 0 && width <= limits.edge && height <= limits.edge,
        "embedded JPEG thumbnail {width}x{height} is outside the safe dimension range"
    );
    let decoded_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(3))
        .context("embedded JPEG thumbnail byte count overflow")?;
    anyhow::ensure!(
        decoded_bytes <= limits.decoded_bytes,
        "embedded JPEG thumbnail requires at least {decoded_bytes} decoded bytes, exceeding the safe allocation limit"
    );
    let mut reader = image::ImageReader::with_format(Cursor::new(data), image::ImageFormat::Jpeg);
    let mut decoder_limits = image::Limits::default();
    decoder_limits.max_image_width = Some(limits.edge);
    decoder_limits.max_image_height = Some(limits.edge);
    decoder_limits.max_alloc = Some(limits.decoded_bytes);
    reader.limits(decoder_limits);
    reader.decode().context("decode embedded JPEG thumbnail")
}

pub(super) fn validate_opened_thumbnail_geometry(ctx: &LibRawContext) -> Result<()> {
    let sizes = &ctx.data().rawdata.sizes;
    let active_width = u32::from(sizes.width);
    let active_height = u32::from(sizes.height);
    if active_width != 0 || active_height != 0 {
        anyhow::ensure!(
            active_width > 0
                && active_height > 0
                && active_width <= MAX_SENSOR_EDGE
                && active_height <= MAX_SENSOR_EDGE,
            "LibRaw header reports active dimensions {active_width}x{active_height} outside the thumbnail safety limit"
        );
        active_width
            .checked_mul(active_height)
            .context("RAW thumbnail active pixel count overflow")?;
    }

    let sensor_width = u32::from(sizes.raw_width);
    let sensor_height = u32::from(sizes.raw_height);
    if sensor_width != 0 || sensor_height != 0 {
        anyhow::ensure!(
            sensor_width > 0
                && sensor_height > 0
                && sensor_width <= MAX_SENSOR_EDGE
                && sensor_height <= MAX_SENSOR_EDGE,
            "LibRaw header reports sensor dimensions {sensor_width}x{sensor_height} outside the thumbnail safety limit"
        );
        sensor_width
            .checked_mul(sensor_height)
            .context("RAW thumbnail header pixel count overflow")?;
    }
    Ok(())
}
