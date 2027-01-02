use crate::color_math::{srgb_decode, srgb_encode};
use crate::file_ops::write_bytes_atomically;
use crate::pipeline::processing::AreaFilter;
use crate::pipeline::RawThumbnail;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageBuffer, ImageFormat, RgbImage};
use rayon::iter::{IndexedParallelIterator, ParallelIterator};
use rayon::slice::ParallelSliceMut;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

/// Generation of the desktop thumbnail stamp for camera RAWs; bump it to drop every cached
/// RAW thumbnail. Generation 2 drops thumbnails left unrotated because their embedded preview
/// stated no orientation of its own; generation 3 those a DNG's first, often 160-pixel,
/// thumbnail or preview made in place of a preview covering the thumbnail edge.
/// Generation 4 refreshes rendered colour and lossy DNG samples.
/// Generation 5 averages encoded previews in linear light.
/// Generation 6 drops thumbnails LibRaw brightened automatically, which hid the exposure of
/// RAWs without an embedded preview.
const RAW_STAMP_GENERATION: u32 = 6;
/// Generation for rendered images: TIFF, JPEG and PNG. Generation 3 drops TIFF
/// thumbnails whose float downscale lifted black.
/// Generation 4 preserves saturated colours in developed TIFFs.
/// Generation 5 applies TIFF orientation before resizing.
const RENDERED_STAMP_GENERATION: u32 = 5;
/// The generation 1.6 stamped thumbnails with. A rendered image's is kept, and
/// stamped again, while [`rendered_as_in_1_6`] holds; a camera RAW's may have
/// been brightened automatically and is dropped.
///
/// migration: remove in v1.9.0, with `rendered_as_in_1_6`.
const STAMP_GENERATION_1_6: u32 = 3;
const RAW_THUMBNAIL_SUFFIX: &str = ".calibraw-raw-thumb.jpg";
const RAW_THUMBNAIL_FINGERPRINT_SUFFIX: &str = ".calibraw-raw-thumb.fingerprint";
pub const DESKTOP_THUMBNAIL_CACHE_DIR: &str = "library-thumbnails";
pub const THUMBNAIL_JPEG_QUALITY: u8 = 88;
const MAX_CACHED_THUMBNAIL_EDGE: u32 = 8192;
const MAX_CACHED_THUMBNAIL_BYTES: u64 = 128 * 1024 * 1024;
const MAX_CACHED_THUMBNAIL_DECODE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_CACHED_THUMBNAIL_PIXELS: u64 = MAX_CACHED_THUMBNAIL_DECODE_BYTES / 4;

struct RenderedThumbnailLimiter {
    state: Mutex<RenderedThumbnailLimiterState>,
    available: Condvar,
}

struct RenderedThumbnailLimiterState {
    limit: usize,
    active: usize,
}

pub struct RenderedThumbnailPermit {
    limiter: &'static RenderedThumbnailLimiter,
}

static RENDERED_THUMBNAIL_LIMITER: OnceLock<RenderedThumbnailLimiter> = OnceLock::new();

fn rendered_thumbnail_limiter() -> &'static RenderedThumbnailLimiter {
    RENDERED_THUMBNAIL_LIMITER.get_or_init(|| RenderedThumbnailLimiter {
        state: Mutex::new(RenderedThumbnailLimiterState {
            limit: 1,
            active: 0,
        }),
        available: Condvar::new(),
    })
}

pub fn set_rendered_thumbnail_worker_limit(limit: usize) {
    let limiter = rendered_thumbnail_limiter();
    let mut state = limiter
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state.limit = limit.max(1);
    limiter.available.notify_all();
}

pub fn acquire_rendered_thumbnail_worker() -> RenderedThumbnailPermit {
    let limiter = rendered_thumbnail_limiter();
    let mut state = limiter
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    while state.active >= state.limit {
        state = limiter
            .available
            .wait(state)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }
    state.active += 1;
    RenderedThumbnailPermit { limiter }
}

impl Drop for RenderedThumbnailPermit {
    fn drop(&mut self) {
        let mut state = self
            .limiter
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.active = state.active.saturating_sub(1);
        self.limiter.available.notify_one();
    }
}

/// Reduce an sRGB preview or a linear float raster, preserving its sample
/// type. Tagged rendered images decode their own transfer in rendered_loader.
pub fn downscale_to_fit(image: DynamicImage, maximum_edge: u32) -> DynamicImage {
    let size = thumbnail_dimensions(image.width(), image.height(), maximum_edge);
    if size == [image.width(), image.height()] {
        return image;
    }
    use image::DynamicImage::{
        ImageLuma16, ImageLuma8, ImageLumaA16, ImageLumaA8, ImageRgb16, ImageRgb32F, ImageRgb8,
        ImageRgba16, ImageRgba32F, ImageRgba8,
    };
    match image {
        ImageLuma8(src) => ImageLuma8(average_srgb::<_, 1>(&src, size)),
        ImageLumaA8(src) => ImageLumaA8(average_srgb::<_, 2>(&src, size)),
        ImageRgb8(src) => ImageRgb8(average_srgb::<_, 3>(&src, size)),
        ImageRgba8(src) => ImageRgba8(average_srgb::<_, 4>(&src, size)),
        ImageLuma16(src) => ImageLuma16(average_srgb::<_, 1>(&src, size)),
        ImageLumaA16(src) => ImageLumaA16(average_srgb::<_, 2>(&src, size)),
        ImageRgb16(src) => ImageRgb16(average_srgb::<_, 3>(&src, size)),
        ImageRgba16(src) => ImageRgba16(average_srgb::<_, 4>(&src, size)),
        ImageRgb32F(src) => ImageRgb32F(average_channels::<_, 3>(&src, size, |_, v| v, |_, v| v)),
        ImageRgba32F(src) => ImageRgba32F(average_channels::<_, 4>(&src, size, |_, v| v, |_, v| v)),
        other => ImageRgba8(average_srgb::<_, 4>(&other.into_rgba8(), size)),
    }
}

/// [`downscale_to_fit`] for a picture that stays in use.
pub(crate) fn downscale_rgb_to_fit(image: &RgbImage, maximum_edge: u32) -> RgbImage {
    let size = thumbnail_dimensions(image.width(), image.height(), maximum_edge);
    if size == [image.width(), image.height()] {
        return image.clone();
    }
    average_srgb::<_, 3>(image, size)
}

pub(crate) fn thumbnail_dimensions(width: u32, height: u32, maximum_edge: u32) -> [u32; 2] {
    if width.max(height) <= maximum_edge || width.min(height) == 0 {
        return [width, height];
    }
    let ratio = f64::from(maximum_edge) / f64::from(width.max(height));
    [width, height].map(|n| ((f64::from(n) * ratio).round() as u32).clamp(1, n))
}

/// Decode once per possible code, never once per tap. Alpha is coverage,
/// already linear. Keep it independent of the stored straight RGB.
fn average_srgb<P, const N: usize>(
    source: &ImageBuffer<P, Vec<P::Subpixel>>,
    size: [u32; 2],
) -> ImageBuffer<P, Vec<P::Subpixel>>
where
    P: image::Pixel,
    P::Subpixel: Into<usize> + TryFrom<usize> + Send + Sync,
{
    let max: usize = <P::Subpixel as image::Primitive>::DEFAULT_MAX_VALUE.into();
    let decode: Vec<_> = (0..=max)
        .map(|i| srgb_decode(i as f32 / max as f32))
        .collect();
    let alpha = |i| N.is_multiple_of(2) && i == N - 1;
    average_channels::<_, N>(
        source,
        size,
        |i, v| {
            if alpha(i) {
                v.into() as f32 / max as f32
            } else {
                decode[v.into()]
            }
        },
        |i, v| {
            let code = if alpha(i) { v } else { srgb_encode(v) };
            P::Subpixel::try_from((code * max as f32).round() as usize)
                .unwrap_or(<P::Subpixel as image::Primitive>::DEFAULT_MAX_VALUE)
        },
    )
}

fn average_channels<P, const N: usize>(
    source: &ImageBuffer<P, Vec<P::Subpixel>>,
    [output_width, output_height]: [u32; 2],
    decode: impl Fn(usize, P::Subpixel) -> f32 + Sync,
    encode: impl Fn(usize, f32) -> P::Subpixel + Sync,
) -> ImageBuffer<P, Vec<P::Subpixel>>
where
    P: image::Pixel,
    P::Subpixel: Send + Sync,
{
    let (width, height) = source.dimensions();
    debug_assert_eq!(N, usize::from(P::CHANNEL_COUNT));
    let filter = AreaFilter::new([width, height], [output_width, output_height]);
    let samples = source.as_raw();
    let mut output = ImageBuffer::<P, _>::new(output_width, output_height);
    output
        .as_mut()
        .par_chunks_exact_mut(output_width as usize * N)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, pixel) in row.chunks_exact_mut(N).enumerate() {
                let mean: [f32; N] = filter.average(x, y, |sx, sy| {
                    let start = (sy * width as usize + sx) * N;
                    std::array::from_fn(|i| decode(i, samples[start + i]))
                });
                for (i, v) in mean.into_iter().enumerate() {
                    pixel[i] = encode(i, v);
                }
            }
        });
    output
}

fn discard_invalid_cache_file(path: &Path) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log::warn!(
            "could not remove invalid thumbnail cache {}: {error}",
            path.display()
        ),
    }
}

fn accepted_thumbnail_layout(width: u32, height: u32) -> Result<(u64, u64, u64), String> {
    if width == 0 || height == 0 {
        return Err("thumbnail dimensions must be non-zero".to_owned());
    }
    if width > MAX_CACHED_THUMBNAIL_EDGE || height > MAX_CACHED_THUMBNAIL_EDGE {
        return Err(format!(
            "thumbnail dimensions {width}x{height} are outside the cache safety limit"
        ));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| "thumbnail pixel count overflow".to_owned())?;
    if pixels > MAX_CACHED_THUMBNAIL_PIXELS {
        return Err(format!(
            "thumbnail {width}x{height} contains {pixels} pixels, above the {MAX_CACHED_THUMBNAIL_PIXELS} pixel cache limit"
        ));
    }
    let row_bytes = u64::from(width)
        .checked_mul(4)
        .ok_or_else(|| "thumbnail RGBA row byte count overflow".to_owned())?;
    let decoded_bytes = row_bytes
        .checked_mul(u64::from(height))
        .ok_or_else(|| "thumbnail decoded byte count overflow".to_owned())?;
    if decoded_bytes > MAX_CACHED_THUMBNAIL_DECODE_BYTES {
        return Err(format!(
            "thumbnail {width}x{height} requires {decoded_bytes} decoded bytes, above the {} byte cache limit",
            MAX_CACHED_THUMBNAIL_DECODE_BYTES
        ));
    }
    Ok((pixels, row_bytes, decoded_bytes))
}

pub fn load_jpeg(path: &Path, maximum_edge: u32) -> Result<Option<RawThumbnail>, String> {
    if maximum_edge == 0 {
        return Err("thumbnail edge must be non-zero".to_owned());
    }
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "could not inspect thumbnail cache {}: {error}",
                path.display()
            ))
        }
    };
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_CACHED_THUMBNAIL_BYTES {
        discard_invalid_cache_file(path);
        return Ok(None);
    }

    let dimensions = image::ImageReader::with_format(
        match fs::File::open(path) {
            Ok(file) => std::io::BufReader::new(file),
            Err(error) => {
                return Err(format!(
                    "could not open thumbnail cache {}: {error}",
                    path.display()
                ))
            }
        },
        ImageFormat::Jpeg,
    )
    .into_dimensions();
    let (source_width, source_height) = match dimensions {
        Ok(dimensions) => dimensions,
        Err(_) => {
            discard_invalid_cache_file(path);
            return Ok(None);
        }
    };
    if accepted_thumbnail_layout(source_width, source_height).is_err() {
        discard_invalid_cache_file(path);
        return Ok(None);
    }

    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) => {
            return Err(format!(
                "could not reopen thumbnail cache {}: {error}",
                path.display()
            ))
        }
    };
    let mut reader =
        image::ImageReader::with_format(std::io::BufReader::new(file), ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_CACHED_THUMBNAIL_EDGE);
    limits.max_image_height = Some(MAX_CACHED_THUMBNAIL_EDGE);
    limits.max_alloc = Some(MAX_CACHED_THUMBNAIL_DECODE_BYTES);
    reader.limits(limits);
    let image = match reader.decode() {
        Ok(image) => image,
        Err(_) => {
            discard_invalid_cache_file(path);
            return Ok(None);
        }
    };
    let image = downscale_to_fit(image, maximum_edge).to_rgba8();
    let (width, height) = image.dimensions();
    let (_, _, decoded_bytes) = match accepted_thumbnail_layout(width, height) {
        Ok(layout) => layout,
        Err(_) => {
            discard_invalid_cache_file(path);
            return Ok(None);
        }
    };
    let expected = match usize::try_from(decoded_bytes) {
        Ok(expected) => expected,
        Err(_) => {
            discard_invalid_cache_file(path);
            return Ok(None);
        }
    };
    let rgba = image.into_raw();
    if rgba.len() != expected {
        discard_invalid_cache_file(path);
        return Ok(None);
    }
    Ok(Some(RawThumbnail {
        width,
        height,
        rgba,
    }))
}

pub fn save_jpeg(path: &Path, thumbnail: &RawThumbnail) -> Result<(), String> {
    let (_, _, decoded_bytes) = accepted_thumbnail_layout(thumbnail.width, thumbnail.height)?;
    let expected =
        usize::try_from(decoded_bytes).map_err(|_| "thumbnail byte count overflow".to_owned())?;
    if thumbnail.rgba.len() != expected {
        return Err("thumbnail has an invalid RGBA byte count".to_owned());
    }

    let image =
        image::RgbaImage::from_raw(thumbnail.width, thumbnail.height, thumbnail.rgba.clone())
            .ok_or_else(|| "thumbnail has an invalid RGBA layout".to_owned())?;
    let image = image::DynamicImage::ImageRgba8(image).to_rgb8();
    let image = image::DynamicImage::ImageRgb8(image);
    let mut encoded = Vec::new();
    JpegEncoder::new_with_quality(&mut encoded, THUMBNAIL_JPEG_QUALITY)
        .encode_image(&image)
        .map_err(|error| format!("could not encode thumbnail cache: {error}"))?;
    if u64::try_from(encoded.len()).unwrap_or(u64::MAX) > MAX_CACHED_THUMBNAIL_BYTES {
        return Err("encoded thumbnail exceeds the cache size limit".to_owned());
    }
    write_bytes_atomically(path, &encoded).map_err(|error| {
        format!(
            "could not write thumbnail cache {}: {error}",
            path.display()
        )
    })
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    fnv1a64_bytes(bytes.iter().copied())
}

fn fnv1a64_bytes(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes
        .into_iter()
        .fold(crate::fnv::OFFSET_BASIS, crate::fnv::step)
}

pub fn load_desktop_raw_thumbnail(
    raw_path: &Path,
    maximum_edge: u32,
) -> Result<Option<RawThumbnail>, String> {
    let cache_path = desktop_raw_thumbnail_path(raw_path);
    let fingerprint_path = desktop_raw_thumbnail_fingerprint_path(raw_path);
    if !cache_path.is_file() || !fingerprint_path.is_file() {
        return Ok(None);
    }
    let expected = desktop_raw_stamp(raw_path)?;
    let cached = fs::read_to_string(&fingerprint_path).map_err(|error| {
        format!(
            "could not read RAW thumbnail fingerprint {}: {error}",
            fingerprint_path.display()
        )
    })?;
    if cached.trim() != expected {
        // migration: remove in v1.9.0, with STAMP_GENERATION_1_6.
        let from_1_6 = !crate::pipeline::is_camera_raw_path(raw_path)
            && cached.trim() == desktop_stamp(raw_path, STAMP_GENERATION_1_6)?
            && rendered_as_in_1_6(raw_path, raw_path).unwrap_or(false);
        if !from_1_6 {
            let _ = fs::remove_file(&cache_path);
            let _ = fs::remove_file(&fingerprint_path);
            return Ok(None);
        }
        // Failing only repeats this check on the next read.
        let _ = write_bytes_atomically(&fingerprint_path, format!("{expected}\n").as_bytes());
    }
    load_jpeg(&cache_path, maximum_edge)
}

/// Whether a thumbnail 1.6 saved for the photo named `name`, unedited or
/// with the same saved edits, still shows it as this version renders it, so
/// an update keeps the thumbnail instead of rendering it again.
///
/// Differences that are slight at thumbnail size do not count: averaging in
/// linear light, saturated colours that developed JPEG and TIFF photos
/// now keep, and the gamut map's shared factor for very saturated colours.
/// Edits saved before a response changed keep their old response anyway.
/// What 1.6 decoded differently does count: a DNG's exposure, lens shading,
/// sensor patterns or lossy highlights (`dng_decodes_as_in_1_6`), a TIFF's
/// orientation and a PNG's colour chunks. `file` is read only for a DNG or a
/// TIFF ([`comparing_with_1_6_reads_file`]); it is the photo itself, or on
/// Android its descriptor. A name of unknown kind counts as changed.
///
/// migration: remove in v1.9.0, with the 1.6 salt and stamps that call it.
pub fn rendered_as_in_1_6(name: &Path, file: &Path) -> Result<bool, String> {
    use crate::pipeline::RenderedImageFormat;
    if is_dng_name(name) {
        return crate::pipeline::dng_decodes_as_in_1_6(file)
            .map_err(|error| format!("could not inspect DNG {}: {error:#}", file.display()));
    }
    if crate::pipeline::is_tiff_path(name) {
        return crate::pipeline::tiff_stored_upright(file)
            .map_err(|error| format!("could not inspect TIFF {}: {error:#}", file.display()));
    }
    Ok(match RenderedImageFormat::from_path(name) {
        Some(RenderedImageFormat::Jpeg) => true,
        Some(RenderedImageFormat::Png) => false,
        None => crate::pipeline::is_supported_raw_path(name),
    })
}

/// Whether [`rendered_as_in_1_6`] reads the photo named `name`.
///
/// migration: remove in v1.9.0, with `rendered_as_in_1_6`.
pub fn comparing_with_1_6_reads_file(name: &Path) -> bool {
    is_dng_name(name) || crate::pipeline::is_tiff_path(name)
}

fn is_dng_name(name: &Path) -> bool {
    name.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dng"))
}

pub fn save_desktop_raw_thumbnail(raw_path: &Path, thumbnail: &RawThumbnail) -> Result<(), String> {
    let expected = desktop_raw_stamp(raw_path)?;
    let cache_path = desktop_raw_thumbnail_path(raw_path);
    let fingerprint_path = desktop_raw_thumbnail_fingerprint_path(raw_path);
    save_jpeg(&cache_path, thumbnail)?;
    write_bytes_atomically(&fingerprint_path, format!("{expected}\n").as_bytes()).map_err(
        |error| {
            format!(
                "could not write RAW thumbnail fingerprint {}: {error}",
                fingerprint_path.display()
            )
        },
    )?;
    if desktop_raw_stamp(raw_path)? != expected {
        let _ = fs::remove_file(&cache_path);
        let _ = fs::remove_file(&fingerprint_path);
        return Err("RAW changed while its thumbnail was being cached".to_owned());
    }
    Ok(())
}

fn desktop_raw_thumbnail_path(raw_path: &Path) -> PathBuf {
    desktop_cache_path_for_raw(raw_path, RAW_THUMBNAIL_SUFFIX)
}

fn desktop_raw_thumbnail_fingerprint_path(raw_path: &Path) -> PathBuf {
    desktop_cache_path_for_raw(raw_path, RAW_THUMBNAIL_FINGERPRINT_SUFFIX)
}

pub fn desktop_app_cache_root() -> PathBuf {
    desktop_platform_cache_root().join("calibraw")
}

pub fn desktop_thumbnail_cache_root() -> PathBuf {
    desktop_app_cache_root().join(DESKTOP_THUMBNAIL_CACHE_DIR)
}

pub fn clear_desktop_thumbnail_cache() -> Result<(), String> {
    let root = desktop_thumbnail_cache_root();
    match fs::remove_dir_all(&root) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "could not clear thumbnail cache {}: {error}",
            root.display()
        )),
    }
}

pub fn desktop_thumbnail_cache_size_bytes() -> Result<u64, String> {
    directory_size_bytes(&desktop_thumbnail_cache_root())
}

fn directory_size_bytes(root: &Path) -> Result<u64, String> {
    let mut directories = vec![root.to_path_buf()];
    let mut total = 0_u64;
    while let Some(directory) = directories.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(format!(
                    "could not inspect thumbnail cache {}: {error}",
                    directory.display()
                ))
            }
        };
        for entry in entries {
            let entry = entry.map_err(|error| {
                format!(
                    "could not read thumbnail cache entry in {}: {error}",
                    directory.display()
                )
            })?;
            let file_type = entry.file_type().map_err(|error| {
                format!(
                    "could not inspect thumbnail cache entry {}: {error}",
                    entry.path().display()
                )
            })?;
            if file_type.is_dir() {
                directories.push(entry.path());
            } else if file_type.is_file() {
                let bytes = entry
                    .metadata()
                    .map_err(|error| {
                        format!(
                            "could not inspect thumbnail cache entry {}: {error}",
                            entry.path().display()
                        )
                    })?
                    .len();
                total = total.saturating_add(bytes);
            }
        }
    }
    Ok(total)
}

#[cfg(windows)]
fn desktop_platform_cache_root() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|home| home.join("AppData").join("Local"))
        })
        .unwrap_or_else(std::env::temp_dir)
}

#[cfg(target_os = "macos")]
fn desktop_platform_cache_root() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join("Library").join("Caches"))
        .unwrap_or_else(std::env::temp_dir)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn desktop_platform_cache_root() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
}

#[cfg(not(any(unix, windows)))]
fn desktop_platform_cache_root() -> PathBuf {
    std::env::temp_dir()
}

pub fn desktop_cache_path_for_raw(raw_path: &Path, suffix: &str) -> PathBuf {
    let identity = fs::canonicalize(raw_path).unwrap_or_else(|_| {
        if raw_path.is_absolute() {
            raw_path.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(raw_path)
        }
    });
    let key = desktop_path_fingerprint(&identity);
    desktop_thumbnail_cache_root()
        .join(format!("{:02x}", key >> 56))
        .join(format!("{key:016x}{suffix}"))
}

#[cfg(unix)]
fn desktop_path_fingerprint(path: &Path) -> u64 {
    use std::os::unix::ffi::OsStrExt;
    fnv1a64(path.as_os_str().as_bytes())
}

#[cfg(windows)]
fn desktop_path_fingerprint(path: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;

    fnv1a64_bytes(
        path.as_os_str()
            .encode_wide()
            .flat_map(|word| word.to_le_bytes()),
    )
}

#[cfg(not(any(unix, windows)))]
fn desktop_path_fingerprint(path: &Path) -> u64 {
    fnv1a64(path.to_string_lossy().as_bytes())
}

fn desktop_raw_stamp(raw_path: &Path) -> Result<String, String> {
    let generation = if crate::pipeline::is_camera_raw_path(raw_path) {
        RAW_STAMP_GENERATION
    } else {
        RENDERED_STAMP_GENERATION
    };
    desktop_stamp(raw_path, generation)
}

pub(crate) fn desktop_stamp(raw_path: &Path, generation: u32) -> Result<String, String> {
    let metadata = fs::metadata(raw_path)
        .map_err(|error| format!("could not inspect RAW {}: {error}", raw_path.display()))?;
    if !metadata.is_file() {
        return Err(format!("RAW {} is not a regular file", raw_path.display()));
    }
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    Ok(format!("v{generation}:{}:{modified}", metadata.len()))
}
