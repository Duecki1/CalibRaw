//! Library previews and the developed-thumbnail cache in app storage.
//!
//! Java owns the cache directory: it creates it, trims it to its size limit
//! and measures and clears it (`ThumbnailCache.java`). Rust names, reads and
//! writes the files in it, so a cached preview costs no call into Java. Files
//! are named by a SHA-256 of an identity string, which keeps the names
//! earlier versions stored. Trimming removes a `.jpg` with its `.fingerprint`
//! and takes a file's modification time as its last use, so reads mark files
//! used.

use super::*;
use calibraw_core::focus_cache::{FocusCrop, FOCUS_CACHE_GENERATION};
use calibraw_core::pipeline::{is_camera_raw_path, RawDisplayMetadata, RawThumbnail};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::OnceLock;
use std::time::SystemTime;

static CACHE_DIRECTORY: OnceLock<PathBuf> = OnceLock::new();

/// The persistent thumbnail cache directory, asked of Java once.
fn cache_directory(app: &AndroidApp) -> Result<&'static Path, String> {
    if let Some(directory) = CACHE_DIRECTORY.get() {
        return Ok(directory);
    }
    let path = with_storage_manager(app, |env, storage_manager| {
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("thumbnailCacheDirectory"),
            jni::jni_sig!(() -> JString),
            &[],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not locate Android thumbnail cache: {error:#}"))?;
    let directory = non_empty_path(path, "Android returned no thumbnail cache directory")?;
    Ok(CACHE_DIRECTORY.get_or_init(|| directory))
}

/// The cache file named by the SHA-256 of `identity`, in lowercase hex, and
/// `suffix`.
fn cache_file(app: &AndroidApp, identity: &str, suffix: &str) -> Result<PathBuf, String> {
    let digest = ring::digest::digest(&ring::digest::SHA256, identity.as_bytes());
    let mut name = String::with_capacity(digest.as_ref().len() * 2 + suffix.len());
    for byte in digest.as_ref() {
        // Writing to a String cannot fail.
        let _ = write!(name, "{byte:02x}");
    }
    name.push_str(suffix);
    Ok(cache_directory(app)?.join(name))
}

/// The preview extracted from one version of a photo. "raw-v2" dropped the
/// previews made before TIFF colour and tone handling settled; "raw-v3" those
/// left unrotated because the embedded preview stated no orientation; "raw-v4"
/// those a DNG's first, often 160-pixel, thumbnail or preview made in place of
/// a preview covering the thumbnail edge. "raw-v5" refreshes rendered colour
/// and lossy DNG samples. "raw-v6" applies TIFF orientation.
/// "raw-v7" averages previews in linear light. "raw-v8", of camera RAWs only,
/// drops those LibRaw brightened automatically, which hid the exposure of RAWs
/// without an embedded preview.
fn raw_preview_path(
    app: &AndroidApp,
    uri: &str,
    display_name: &str,
    bytes: u64,
    modified_seconds: u64,
    maximum_edge: u32,
) -> Result<PathBuf, String> {
    let version = if is_camera_raw_path(Path::new(display_name)) {
        "raw-v8"
    } else {
        "raw-v7"
    };
    raw_preview_path_of(app, version, uri, bytes, modified_seconds, maximum_edge)
}

fn raw_preview_path_of(
    app: &AndroidApp,
    version: &str,
    uri: &str,
    bytes: u64,
    modified_seconds: u64,
    maximum_edge: u32,
) -> Result<PathBuf, String> {
    cache_file(
        app,
        &format!("{version}\n{uri}\n{bytes}\n{modified_seconds}\n{maximum_edge}"),
        ".raw.jpg",
    )
}

/// The developed thumbnail of `photo`. A virtual copy adds its marker, on a
/// line of its own as no URI holds a line break.
pub(super) fn developed_thumbnail_cache_path(
    app: &AndroidApp,
    photo: &LibraryPhoto,
) -> Result<PathBuf, String> {
    let uri = &photo.raw_uri;
    let identity = match photo.copy {
        Some(copy) => format!("developed\n{uri}\n{}", copy.number()),
        None => format!("developed\n{uri}"),
    };
    cache_file(app, &identity, ".developed.jpg")
}

pub(super) fn fingerprint_path(cache_path: &Path) -> PathBuf {
    let mut path = cache_path.as_os_str().to_owned();
    path.push(".fingerprint");
    PathBuf::from(path)
}

/// Where the folder cache of `folder` within the linked folder `linked_folder`
/// (the library for an empty key) is kept.
pub fn library_folder_cache_path(
    app: &AndroidApp,
    linked_folder: &str,
    folder: &str,
) -> Result<PathBuf, String> {
    cache_file(
        app,
        &format!("folder-metadata\n{linked_folder}\n{folder}"),
        calibraw_core::display_metadata_cache::CACHE_SUFFIX,
    )
}

/// Marks a cached file and its fingerprint used now. Failing only makes the
/// file an earlier candidate for trimming.
fn mark_used(path: &Path) {
    let now = SystemTime::now();
    for path in [path.to_owned(), fingerprint_path(path)] {
        if let Ok(file) = fs::File::open(&path) {
            let _ = file.set_modified(now);
        }
    }
}

fn load_cached_jpeg(path: &Path, maximum_edge: u32) -> Result<Option<RawThumbnail>, String> {
    let thumbnail = calibraw_core::thumbnail_cache::load_jpeg(path, maximum_edge)?;
    if thumbnail.is_some() {
        mark_used(path);
    }
    Ok(thumbnail)
}

/// The stored preview of a library photo, or `None` when it has to be
/// extracted.
pub fn load_cached_library_preview(
    app: &AndroidApp,
    uri: &str,
    display_name: &str,
    bytes: u64,
    modified_seconds: u64,
    maximum_edge: u32,
) -> Result<Option<RawThumbnail>, String> {
    let path = raw_preview_path(
        app,
        uri,
        display_name,
        bytes,
        modified_seconds,
        maximum_edge,
    )?;
    // migration: remove in v1.9.0, with rendered_as_in_1_6. Previews 1.6
    // stored as "raw-v4" are kept for rendered images whose kind alone says
    // they are unchanged. A TIFF is extracted again rather than read here, and
    // a camera RAW because its preview may have been brightened automatically.
    if !path.is_file() {
        use calibraw_core::thumbnail_cache::{comparing_with_1_6_reads_file, rendered_as_in_1_6};
        let name = Path::new(display_name);
        if !is_camera_raw_path(name)
            && !comparing_with_1_6_reads_file(name)
            && rendered_as_in_1_6(name, name).unwrap_or(false)
        {
            let old =
                raw_preview_path_of(app, "raw-v4", uri, bytes, modified_seconds, maximum_edge)?;
            if old.is_file() {
                // A failed rename leaves the photo to be extracted again.
                let _ = fs::rename(&old, &path);
            }
        }
    }
    load_cached_jpeg(&path, maximum_edge)
}

/// Where the focus crop of one version of a photo is kept, and the stamp it
/// is stored under, which names that version too.
fn focus_crop_file(
    app: &AndroidApp,
    uri: &str,
    bytes: u64,
    modified_seconds: u64,
) -> Result<(PathBuf, String), String> {
    let stamp = format!("focus-v{FOCUS_CACHE_GENERATION}\n{uri}\n{bytes}\n{modified_seconds}");
    Ok((cache_file(app, &stamp, ".focus.jpg")?, stamp))
}

/// The stored focus crop of a library photo, or `None` when it has to be read
/// from the photo.
pub fn load_library_focus_crop(
    app: &AndroidApp,
    uri: &str,
    bytes: u64,
    modified_seconds: u64,
) -> Result<Option<FocusCrop>, String> {
    let (path, stamp) = focus_crop_file(app, uri, bytes, modified_seconds)?;
    let crop = FocusCrop::load(&path, &stamp)?;
    if crop.is_some() {
        mark_used(&path);
    }
    Ok(crop)
}

pub fn save_library_focus_crop(
    app: &AndroidApp,
    uri: &str,
    bytes: u64,
    modified_seconds: u64,
    crop: &FocusCrop,
) -> Result<(), String> {
    let (path, stamp) = focus_crop_file(app, uri, bytes, modified_seconds)?;
    crop.save(&path, &stamp)?;
    maintain_thumbnail_cache(app);
    Ok(())
}

/// Reads a library photo's preview, and with `read_display_metadata` its
/// display metadata from the same read, and stores the preview.
pub fn extract_library_preview(
    app: &AndroidApp,
    uri: &str,
    display_name: &str,
    bytes: u64,
    modified_seconds: u64,
    maximum_edge: u32,
    read_display_metadata: bool,
) -> Result<(RawThumbnail, Option<RawDisplayMetadata>), String> {
    let extracted = read_library_photo(app, uri, display_name, "preview", |path| {
        if read_display_metadata {
            calibraw_core::pipeline::load_raw_thumbnail_with_display_metadata(path, maximum_edge)
        } else {
            calibraw_core::pipeline::load_raw_thumbnail(path, maximum_edge)
                .map(|thumbnail| (thumbnail, None))
        }
        .map_err(|error| format!("{error:#}"))
    })?;
    let cache_path = raw_preview_path(
        app,
        uri,
        display_name,
        bytes,
        modified_seconds,
        maximum_edge,
    )?;
    match calibraw_core::thumbnail_cache::save_jpeg(&cache_path, &extracted.0) {
        Ok(()) => maintain_thumbnail_cache(app),
        Err(error) => log::warn!("could not persist Android RAW thumbnail: {error}"),
    }
    Ok(extracted)
}

/// A library photo's display metadata, read on its own.
pub fn load_library_display_metadata(
    app: &AndroidApp,
    uri: &str,
    display_name: &str,
) -> Result<RawDisplayMetadata, String> {
    read_library_photo(app, uri, display_name, "display metadata", |path| {
        calibraw_core::serialized_reads::run(|| {
            calibraw_core::pipeline::load_raw_display_metadata(path)
        })
        .map_err(|error| format!("{error:#}"))
    })
}

/// Runs `read` on the photo through its descriptor. The decoders reopen it by
/// path, which a document provider may refuse or answer with an unseekable
/// pipe; then `read` runs again on a private copy. `what` names the read in
/// the log line that reports the copy.
pub fn read_library_photo<T>(
    app: &AndroidApp,
    uri: &str,
    display_name: &str,
    what: &str,
    mut read: impl FnMut(&Path) -> Result<T, String>,
) -> Result<T, String> {
    let direct =
        open_library_descriptor(app, uri).and_then(|descriptor| read(&descriptor.proc_path()));
    let direct_error = match direct {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    log::warn!(
        "reading the {what} of {display_name} directly failed; reading a copy: {direct_error}"
    );
    let temporary = materialize_library_thumbnail(app, uri, display_name)?;
    let result = read(&temporary);
    if let Err(error) = fs::remove_file(&temporary) {
        log::warn!(
            "could not remove Android thumbnail staging file {}: {error}",
            temporary.display()
        );
    }
    result
}

fn open_library_descriptor(
    app: &AndroidApp,
    uri: &str,
) -> Result<TransferredFileDescriptor, String> {
    let raw_fd = with_storage_manager(app, |env, storage_manager| {
        let uri = env.new_string(uri)?;
        env.call_method(
            storage_manager,
            jni::jni_str!("openRawLibraryFd"),
            jni::jni_sig!((JString) -> i32),
            &[JValue::Object(&uri)],
        )?
        .i()
    })
    .map_err(|error| format!("could not open Android RAW library item: {error:#}"))?;
    TransferredFileDescriptor::from_java(raw_fd, "Android returned an invalid RAW file descriptor")
}

/// Whether the developed thumbnail at `cache_path` of `photo` was
/// saved while the sidecar had `render_fingerprint`. False when it has no
/// fingerprint.
fn developed_fingerprint_matches(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    cache_path: &Path,
    render_fingerprint: u64,
) -> Result<bool, String> {
    use calibraw_core::sidecar::{
        developed_thumbnail_fingerprint_line, developed_thumbnail_stamp, DevelopedThumbnailStamp,
    };
    let fingerprint_path = fingerprint_path(cache_path);
    let saved = match fs::read_to_string(&fingerprint_path) {
        Ok(saved) => saved,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "could not read Android developed-thumbnail fingerprint {}: {error}",
                fingerprint_path.display()
            ))
        }
    };
    Ok(
        match developed_thumbnail_stamp(&saved, render_fingerprint) {
            DevelopedThumbnailStamp::Current => true,
            DevelopedThumbnailStamp::Stale => false,
            // migration: remove in v1.9.0, with DevelopedThumbnailStamp::From1_6.
            DevelopedThumbnailStamp::From1_6 => {
                use calibraw_core::thumbnail_cache::{
                    comparing_with_1_6_reads_file, rendered_as_in_1_6,
                };
                let name = Path::new(&photo.display_name);
                let kept = if comparing_with_1_6_reads_file(name) {
                    read_library_photo(app, &photo.raw_uri, &photo.display_name, "format", |path| {
                        rendered_as_in_1_6(name, path)
                    })
                } else {
                    rendered_as_in_1_6(name, name)
                }
                .unwrap_or(false);
                if kept {
                    // Failing only repeats this check on the next read.
                    let _ = calibraw_core::file_ops::write_bytes_atomically(
                        &fingerprint_path,
                        developed_thumbnail_fingerprint_line(render_fingerprint).as_bytes(),
                    );
                }
                kept
            }
        },
    )
}

fn remove_developed_thumbnail(cache_path: &Path) {
    let _ = fs::remove_file(cache_path);
    let _ = fs::remove_file(fingerprint_path(cache_path));
}

/// The [`calibraw_core::sidecar::render_fingerprint`] of the photo's sidecar,
/// or `None` when it has none.
fn sidecar_render_fingerprint(
    app: &AndroidApp,
    photo: &LibraryPhoto,
) -> Result<Option<u64>, String> {
    let Some(sidecar_path) = materialize_raw_sidecar(app, photo)? else {
        return Ok(None);
    };
    let fingerprint = calibraw_core::sidecar::read_bounded(&sidecar_path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| calibraw_core::sidecar::render_fingerprint(&bytes));
    let _ = fs::remove_file(&sidecar_path);
    fingerprint.map(Some)
}

/// The developed thumbnail saved while the photo's sidecar had
/// `render_fingerprint`; `None` when there is none or it is out of date.
pub fn load_current_developed_thumbnail(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    render_fingerprint: u64,
    maximum_edge: u32,
) -> Result<Option<RawThumbnail>, String> {
    let cache_path = developed_thumbnail_cache_path(app, photo)?;
    if !developed_fingerprint_matches(app, photo, &cache_path, render_fingerprint)? {
        return Ok(None);
    }
    load_cached_jpeg(&cache_path, maximum_edge)
}

/// The developed thumbnail, checked against the photo's sidecar as it is now.
/// A thumbnail that no longer matches is removed.
pub fn load_developed_thumbnail_cache(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    maximum_edge: u32,
) -> Result<Option<RawThumbnail>, String> {
    let cache_path = developed_thumbnail_cache_path(app, photo)?;
    if !cache_path.is_file() || !fingerprint_path(&cache_path).is_file() {
        return Ok(None);
    }
    let current = match sidecar_render_fingerprint(app, photo)? {
        Some(fingerprint) => developed_fingerprint_matches(app, photo, &cache_path, fingerprint)?,
        None => false,
    };
    if !current {
        remove_developed_thumbnail(&cache_path);
        return Ok(None);
    }
    load_cached_jpeg(&cache_path, maximum_edge)
}

pub fn save_developed_thumbnail_cache(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    thumbnail: &RawThumbnail,
) -> Result<(), String> {
    let Some(fingerprint) = sidecar_render_fingerprint(app, photo)? else {
        return Err("edit sidecar disappeared before thumbnail capture".to_owned());
    };
    if store_developed_thumbnail(app, photo, thumbnail, fingerprint)? {
        Ok(())
    } else {
        Err("edit sidecar changed while its thumbnail was being cached".to_owned())
    }
}

/// Saves a thumbnail rendered from the photo's sidecar while it had
/// `render_fingerprint`. False, and nothing kept, when the sidecar no longer
/// has that fingerprint.
pub fn save_rendered_developed_thumbnail(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    thumbnail: &RawThumbnail,
    render_fingerprint: u64,
) -> Result<bool, String> {
    if sidecar_render_fingerprint(app, photo)? != Some(render_fingerprint) {
        return Ok(false);
    }
    store_developed_thumbnail(app, photo, thumbnail, render_fingerprint)
}

/// Writes the developed thumbnail with `render_fingerprint`. The sidecar is
/// read again afterwards: an edit saved meanwhile makes the thumbnail out of
/// date the moment it is written, so it is removed and false returned.
fn store_developed_thumbnail(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    thumbnail: &RawThumbnail,
    render_fingerprint: u64,
) -> Result<bool, String> {
    let cache_path = developed_thumbnail_cache_path(app, photo)?;
    let fingerprint_path = fingerprint_path(&cache_path);
    calibraw_core::thumbnail_cache::save_jpeg(&cache_path, thumbnail)?;
    calibraw_core::file_ops::write_bytes_atomically(
        &fingerprint_path,
        calibraw_core::sidecar::developed_thumbnail_fingerprint_line(render_fingerprint).as_bytes(),
    )
    .map_err(|error| {
        format!(
            "could not write Android developed-thumbnail fingerprint {}: {error}",
            fingerprint_path.display()
        )
    })?;
    if sidecar_render_fingerprint(app, photo)? != Some(render_fingerprint) {
        remove_developed_thumbnail(&cache_path);
        return Ok(false);
    }
    maintain_thumbnail_cache(app);
    Ok(true)
}

/// Gives the photo at `destination_uri`, with its own edits, the developed
/// thumbnail of `source`, when that has one.
pub fn copy_library_developed_thumbnail_cache(
    app: &AndroidApp,
    source: &LibraryPhoto,
    destination_uri: &str,
) -> Result<(), String> {
    let destination = LibraryPhoto {
        raw_uri: destination_uri.to_owned(),
        display_name: source.display_name.clone(),
        copy: None,
    };
    copy_developed_thumbnail(app, source, &destination)
}

pub(super) fn copy_developed_thumbnail(
    app: &AndroidApp,
    source: &LibraryPhoto,
    destination: &LibraryPhoto,
) -> Result<(), String> {
    let source = developed_thumbnail_cache_path(app, source)?;
    let source_fingerprint = fingerprint_path(&source);
    if !source.is_file() || !source_fingerprint.is_file() {
        return Ok(());
    }
    let destination = developed_thumbnail_cache_path(app, destination)?;
    let copied = fs::copy(&source, &destination)
        .and_then(|_| fs::copy(&source_fingerprint, fingerprint_path(&destination)));
    if let Err(error) = copied {
        remove_developed_thumbnail(&destination);
        return Err(format!(
            "could not preserve Android developed thumbnail: {error}"
        ));
    }
    maintain_thumbnail_cache(app);
    Ok(())
}

pub fn clear_thumbnail_cache(app: &AndroidApp) -> Result<(), String> {
    with_storage_manager(app, |env, storage_manager| {
        env.call_method(
            storage_manager,
            jni::jni_str!("clearThumbnailCache"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    })
    .map_err(|error| format!("could not clear Android thumbnail cache: {error:#}"))
}

pub fn thumbnail_cache_size_bytes(app: &AndroidApp) -> Result<u64, String> {
    let bytes = with_storage_manager(app, |env, storage_manager| {
        env.call_method(
            storage_manager,
            jni::jni_str!("thumbnailCacheSizeBytes"),
            jni::jni_sig!(() -> i64),
            &[],
        )?
        .j()
    })
    .map_err(|error| format!("could not measure Android thumbnail cache: {error:#}"))?;
    u64::try_from(bytes).map_err(|_| "Android returned a negative thumbnail cache size".to_owned())
}

fn maintain_thumbnail_cache(app: &AndroidApp) {
    if let Err(error) = with_storage_manager(app, |env, storage_manager| {
        env.call_method(
            storage_manager,
            jni::jni_str!("maintainThumbnailCache"),
            jni::jni_sig!(() -> void),
            &[],
        )?;
        Ok(())
    }) {
        log::warn!("could not maintain Android thumbnail cache: {error:#}");
    }
}
