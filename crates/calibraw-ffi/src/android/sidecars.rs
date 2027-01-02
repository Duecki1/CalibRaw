//! Sidecars and AI results for content-URI documents.

use super::*;
use calibraw_core::sidecar::{PhotoCompanion, SIDECAR_SUFFIX};

/// The sidecar writes this process made: how many, and for each photo the
/// count its latest write made. A library listing taken before a write does
/// not show it.
#[derive(Default)]
struct SidecarWrites {
    count: u64,
    latest: HashMap<LibraryPhoto, u64>,
}

static SIDECAR_WRITES: OnceLock<Mutex<SidecarWrites>> = OnceLock::new();

fn sidecar_writes() -> std::sync::MutexGuard<'static, SidecarWrites> {
    // Every update leaves the record consistent, so a poisoned lock is usable.
    SIDECAR_WRITES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Every change this process makes to a sidecar or an XMP sidecar passes
/// through here.
pub(super) fn note_sidecar_written(photo: &LibraryPhoto) {
    let mut writes = sidecar_writes();
    writes.count += 1;
    let count = writes.count;
    writes.latest.insert(photo.clone(), count);
}

/// How many sidecar writes this process has made; taken before listing a
/// folder, for [`sidecar_written_since`].
pub fn sidecar_write_count() -> u64 {
    sidecar_writes().count
}

/// Whether this process wrote the photo's sidecar after `count` was taken.
pub fn sidecar_written_since(photo: &LibraryPhoto, count: u64) -> bool {
    sidecar_writes()
        .latest
        .get(photo)
        .is_some_and(|&written| written > count)
}

/// What the name of the file `suffix` stands for adds to the photo's name, for
/// the edits of `photo`.
fn versioned_suffix(photo: &LibraryPhoto, suffix: &str) -> String {
    calibraw_core::sidecar::version_suffix(photo.copy, suffix)
}

/// Where the RAW's AI-denoise result lives, next to its sidecar.
pub fn ai_denoise_result_path(app: &AndroidApp, photo: &LibraryPhoto) -> Result<PathBuf, String> {
    photo_companion_path(app, photo, PhotoCompanion::AiDenoise)
}

/// Where the RAW's people analysis lives, next to its sidecar.
pub fn people_analysis_path(app: &AndroidApp, photo: &LibraryPhoto) -> Result<PathBuf, String> {
    photo_companion_path(app, photo, PhotoCompanion::PeopleAnalysis)
}

/// The local file native code reads and writes for `companion`.
fn photo_companion_path(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    companion: PhotoCompanion,
) -> Result<PathBuf, String> {
    with_storage_manager(app, |env, storage_manager| {
        let raw_uri = env.new_string(&photo.raw_uri)?;
        let display_name = env.new_string(&photo.display_name)?;
        let suffix = env.new_string(versioned_suffix(photo, companion.suffix()))?;
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("photoCompanionPath"),
            jni::jni_sig!((JString, JString, JString) -> JString),
            &[
                JValue::Object(&raw_uri),
                JValue::Object(&display_name),
                JValue::Object(&suffix),
            ],
        )?;
        java_string(env, value)
    })
    .map(PathBuf::from)
    .map_err(|error| {
        format!(
            "could not locate the Android {} file: {error:#}",
            companion.suffix()
        )
    })
}

fn call_companion_method(
    app: &AndroidApp,
    method: impl AsRef<jni::strings::JNIStr>,
    photo: &LibraryPhoto,
    companion: PhotoCompanion,
) -> jni::errors::Result<()> {
    with_storage_manager(app, |env, storage_manager| {
        let raw_uri = env.new_string(&photo.raw_uri)?;
        let display_name = env.new_string(&photo.display_name)?;
        let suffix = env.new_string(versioned_suffix(photo, companion.suffix()))?;
        env.call_method(
            storage_manager,
            method,
            jni::jni_sig!((JString, JString, JString) -> void),
            &[
                JValue::Object(&raw_uri),
                JValue::Object(&display_name),
                JValue::Object(&suffix),
            ],
        )?;
        Ok(())
    })
}

/// Makes the companion's local path hold what the photo's folder has. May
/// copy a large file, so it is called off the UI thread.
pub fn fetch_photo_companion(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    companion: PhotoCompanion,
) -> Result<(), String> {
    call_companion_method(app, jni::jni_str!("fetchPhotoCompanion"), photo, companion)
        .map_err(|error| format!("{error:#}"))
}

/// Stores what was written at the companion's local path in the photo's
/// folder. May copy a large file, so it is called off the UI thread.
pub fn publish_photo_companion(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    companion: PhotoCompanion,
) -> Result<(), String> {
    call_companion_method(
        app,
        jni::jni_str!("publishPhotoCompanion"),
        photo,
        companion,
    )
    .map_err(|error| format!("{error:#}"))
}

pub fn photo_companion_exists(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    companion: PhotoCompanion,
) -> Result<bool, String> {
    with_storage_manager(app, |env, storage_manager| {
        let raw_uri = env.new_string(&photo.raw_uri)?;
        let display_name = env.new_string(&photo.display_name)?;
        let suffix = env.new_string(versioned_suffix(photo, companion.suffix()))?;
        env.call_method(
            storage_manager,
            jni::jni_str!("hasPhotoCompanion"),
            jni::jni_sig!((JString, JString, JString) -> bool),
            &[
                JValue::Object(&raw_uri),
                JValue::Object(&display_name),
                JValue::Object(&suffix),
            ],
        )?
        .z()
    })
    .map_err(|error| format!("{error:#}"))
}

/// Deletes a file kept next to the RAW once the saved edit no longer uses it.
/// A failure only leaves a stale file behind, so it is logged.
fn remove_unused_companion(app: &AndroidApp, photo: &LibraryPhoto, companion: PhotoCompanion) {
    if let Err(error) =
        call_companion_method(app, jni::jni_str!("removePhotoCompanion"), photo, companion)
    {
        log::warn!("could not remove {}: {error:#}", companion.suffix());
    }
}

/// Resets the edits of a media-library RAW to those a first open gives it
/// (`reset_edit_state`; `camera_match`: whether Camera match is on), keeping
/// its snapshots. The editing time is `editing_time_override_ms` when given,
/// else the sidecar's.
pub fn reset_android_adjustments(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    editing_time_override_ms: Option<u64>,
    camera_match: bool,
) -> Result<(), String> {
    let replaced = load_android_replaced_sidecar(app, photo).map_err(|error| error.to_string())?;
    let has_snapshots = replaced
        .as_ref()
        .and_then(|replaced| replaced.snapshots.as_ref())
        .is_some_and(|snapshots| !snapshots.is_empty());
    let metadata = replaced.map(|replaced| replaced.metadata);
    let review = resolve_android_review(
        app,
        photo,
        metadata.as_ref().map(|metadata| metadata.review),
        None,
    );
    let editing_time_ms = editing_time_override_ms
        .unwrap_or_else(|| metadata.map_or(0, |metadata| metadata.editing_time_ms));
    // An unreadable edit state has no camera look to keep.
    let previous = load_android(app, photo).ok().flatten();
    let edits = calibraw_core::sidecar::reset_edit_state(
        previous.as_ref().map(|loaded| &loaded.edits),
        camera_match,
    );
    // A virtual copy exists as long as its sidecar does.
    if photo.copy.is_none()
        && review == calibraw_core::sidecar::PhotoReview::default()
        && editing_time_ms == 0
        && edits.camera_match.is_off()
        && previous
            .as_ref()
            .is_none_or(|loaded| !loaded.edited && loaded.history.is_empty())
        && !has_snapshots
    {
        return remove_raw_sidecar(app, photo);
    }
    // Reset, the photo is back at a start: the defaults with its camera look.
    let start =
        calibraw_core::sidecar::EditFingerprint::of(&edits).map_err(|error| error.to_string())?;
    save_android_with_review_and_editing_time(
        app,
        photo,
        edits,
        review,
        editing_time_ms,
        calibraw_core::sidecar::SidecarStart::Set(start),
        None,
    )
    .map_err(|error| error.to_string())?;
    clear_developed_thumbnail_cache(app, photo);
    Ok(())
}

/// Replaces a library photo's saved edit with `edits`, such as an imported
/// edit file's, keeping its review. The editing time is
/// `editing_time_override_ms` when given, else the sidecar's.
pub fn restore_android_edits(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    edits: calibraw_core::sidecar::EditState,
    start: calibraw_core::sidecar::SidecarStart,
    editing_time_override_ms: Option<u64>,
) -> Result<(), String> {
    let metadata = load_android_sidecar_metadata(app, photo).map_err(|error| error.to_string())?;
    let review = resolve_android_review(
        app,
        photo,
        metadata.as_ref().map(|metadata| metadata.review),
        None,
    );
    let editing_time_ms = editing_time_override_ms
        .unwrap_or_else(|| metadata.map_or(0, |metadata| metadata.editing_time_ms));
    save_android_with_review_and_editing_time(
        app,
        photo,
        edits,
        review,
        editing_time_ms,
        start,
        None,
    )
    .map_err(|error| error.to_string())?;
    clear_developed_thumbnail_cache(app, photo);
    Ok(())
}

pub(super) fn clear_developed_thumbnail_cache(app: &AndroidApp, photo: &LibraryPhoto) {
    if let Ok(cache_path) = developed_thumbnail_cache_path(app, photo) {
        let fingerprint_path = fingerprint_path(&cache_path);
        let _ = fs::remove_file(cache_path);
        let _ = fs::remove_file(fingerprint_path);
    }
}

pub fn materialize_raw_sidecar(
    app: &AndroidApp,
    photo: &LibraryPhoto,
) -> Result<Option<PathBuf>, String> {
    let path = with_storage_manager(app, |env, storage_manager| {
        let raw_uri = env.new_string(&photo.raw_uri)?;
        let display_name = env.new_string(&photo.display_name)?;
        let suffix = env.new_string(versioned_suffix(photo, SIDECAR_SUFFIX))?;
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("materializeRawSidecar"),
            jni::jni_sig!((JString, JString, JString) -> JString),
            &[
                JValue::Object(&raw_uri),
                JValue::Object(&display_name),
                JValue::Object(&suffix),
            ],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not read Android RAW sidecar: {error:#}"))?;
    Ok((!path.is_empty()).then(|| PathBuf::from(path)))
}

pub fn create_raw_sidecar_cache(app: &AndroidApp) -> Result<PathBuf, String> {
    let path = with_storage_manager(app, |env, storage_manager| {
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("createRawSidecarCache"),
            jni::jni_sig!(() -> JString),
            &[],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("could not create Android sidecar cache: {error:#}"))?;
    non_empty_path(path, "Android returned no sidecar cache path")
}

/// Replaces the sidecar of `photo` with the file at `cached_path` and returns
/// where it was saved.
pub fn publish_raw_sidecar(
    app: &AndroidApp,
    cached_path: &std::path::Path,
    photo: &LibraryPhoto,
) -> Result<String, String> {
    let published = publish_sidecar_as(app, cached_path, photo, SIDECAR_SUFFIX)
        .map_err(|error| format!("could not publish Android RAW sidecar: {error}"));
    // Even a failed publish may have replaced the sidecar.
    note_sidecar_written(photo);
    published
}

/// Saves the file at `cached_path` beside the photo, as the `suffix` file of
/// the edits of `photo`, and returns where.
fn publish_sidecar_as(
    app: &AndroidApp,
    cached_path: &std::path::Path,
    photo: &LibraryPhoto,
    suffix: &str,
) -> Result<String, String> {
    let cached_path = cached_path
        .to_str()
        .ok_or_else(|| "Android sidecar cache path is not valid UTF-8".to_owned())?;
    with_storage_manager(app, |env, storage_manager| {
        let cached_path = env.new_string(cached_path)?;
        let raw_uri = env.new_string(&photo.raw_uri)?;
        let display_name = env.new_string(&photo.display_name)?;
        let suffix = env.new_string(versioned_suffix(photo, suffix))?;
        let value = env.call_method(
            storage_manager,
            jni::jni_str!("publishRawSidecar"),
            jni::jni_sig!((JString, JString, JString, JString) -> JString),
            &[
                JValue::Object(&cached_path),
                JValue::Object(&raw_uri),
                JValue::Object(&display_name),
                JValue::Object(&suffix),
            ],
        )?;
        java_string(env, value)
    })
    .map_err(|error| format!("{error:#}"))
}

/// A private copy of a sidecar in the app's cache, deleted when dropped.
struct CachedSidecar(PathBuf);

impl CachedSidecar {
    /// A copy of the photo's sidecar; `None` when it has none.
    fn of_photo(
        app: &AndroidApp,
        photo: &LibraryPhoto,
    ) -> Result<Option<Self>, calibraw_core::sidecar::SidecarError> {
        materialize_raw_sidecar(app, photo)
            .map(|path| path.map(Self))
            .map_err(calibraw_core::sidecar::SidecarError::Platform)
    }

    /// An empty file to write a sidecar to before it is published.
    fn empty(app: &AndroidApp) -> Result<Self, calibraw_core::sidecar::SidecarError> {
        create_raw_sidecar_cache(app)
            .map(Self)
            .map_err(calibraw_core::sidecar::SidecarError::Platform)
    }

    fn read<T>(
        &self,
        decode: impl FnOnce(&[u8]) -> Result<T, calibraw_core::sidecar::SidecarError>,
    ) -> Result<T, calibraw_core::sidecar::SidecarError> {
        calibraw_core::sidecar::read_bounded(&self.0).and_then(|bytes| decode(&bytes))
    }
}

impl Drop for CachedSidecar {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.0) {
            log::warn!(
                "could not remove Android sidecar cache {}: {error}",
                self.0.display()
            );
        }
    }
}

/// Decodes the photo's sidecar from a private copy, which is removed after;
/// `None` when the photo has no sidecar.
fn read_android_sidecar<T>(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    decode: impl FnOnce(&[u8]) -> Result<T, calibraw_core::sidecar::SidecarError>,
) -> Result<Option<T>, calibraw_core::sidecar::SidecarError> {
    CachedSidecar::of_photo(app, photo)?
        .map(|sidecar| sidecar.read(decode))
        .transpose()
}

pub fn load_android(
    app: &AndroidApp,
    photo: &LibraryPhoto,
) -> Result<Option<calibraw_core::sidecar::LoadedSidecar>, calibraw_core::sidecar::SidecarError> {
    read_android_sidecar(app, photo, calibraw_core::sidecar::decode)
}

/// The photo's sidecar with its [`calibraw_core::sidecar::render_fingerprint`],
/// both from one read, for rendering its edits; `None` when it has none.
pub fn load_android_sidecar_for_render(
    app: &AndroidApp,
    photo: &LibraryPhoto,
) -> Result<
    Option<(calibraw_core::sidecar::LoadedSidecar, u64)>,
    calibraw_core::sidecar::SidecarError,
> {
    read_android_sidecar(app, photo, calibraw_core::sidecar::decode_for_render)
}

/// The photo's review, editing time and start; `None` when it has no
/// sidecar.
pub fn load_android_sidecar_metadata(
    app: &AndroidApp,
    photo: &LibraryPhoto,
) -> Result<Option<calibraw_core::sidecar::SidecarMetadata>, calibraw_core::sidecar::SidecarError> {
    read_android_sidecar(app, photo, calibraw_core::sidecar::decode_sidecar_metadata)
}

/// What a save keeps of the photo's sidecar; `None` when it has none.
pub fn load_android_replaced_sidecar(
    app: &AndroidApp,
    photo: &LibraryPhoto,
) -> Result<Option<calibraw_core::sidecar::ReplacedSidecar>, calibraw_core::sidecar::SidecarError> {
    read_android_sidecar(app, photo, calibraw_core::sidecar::decode_replaced_sidecar)
}

/// What the library grid needs from the photo's sidecar; `None` when it has
/// none.
pub fn load_android_sidecar_summary(
    app: &AndroidApp,
    photo: &LibraryPhoto,
) -> Result<Option<calibraw_core::sidecar::SidecarSummary>, calibraw_core::sidecar::SidecarError> {
    read_android_sidecar(
        app,
        photo,
        calibraw_core::sidecar::SidecarSummary::from_bytes,
    )
}

/// Saves `edits`, keeping the photo's review (the sidecar's, combined with
/// its XMP as the settings say), and the rest of the sidecar.
pub fn save_android(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    edits: calibraw_core::sidecar::EditState,
) -> Result<calibraw_core::sidecar::SavedSidecar, calibraw_core::sidecar::SidecarError> {
    let replaced = load_android_replaced_sidecar(app, photo)?;
    let review = resolve_android_review(
        app,
        photo,
        replaced.as_ref().map(|replaced| replaced.metadata.review),
        None,
    );
    let replaced = replaced.unwrap_or_default();
    let save = calibraw_core::sidecar::encode_save(
        &edits,
        review,
        replaced.metadata.editing_time_ms,
        calibraw_core::sidecar::SidecarStart::Keep,
        Some(&replaced),
        None,
        load_android(app, photo)?.as_ref(),
    )?;
    publish_save(app, photo, &edits, save)
}

/// Saves `edits` with `review`, `editing_time_ms` and `start`, keeping the
/// snapshots. `open` is given for the open photo: its snapshot changes are
/// saved too, and as its edits grew from those the sidecar held when it was
/// opened, edits saved over them since are kept in a copy first
/// ([`calibraw_core::sidecar::SavedSidecar::kept`]); when that fails nothing
/// is saved.
// Each value is a separate part of the sidecar; a struct would only name them again.
#[allow(clippy::too_many_arguments)]
pub fn save_android_with_review_and_editing_time(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    edits: calibraw_core::sidecar::EditState,
    review: calibraw_core::sidecar::PhotoReview,
    editing_time_ms: u64,
    start: calibraw_core::sidecar::SidecarStart,
    open: Option<&calibraw_core::sidecar::OpenPhoto>,
) -> Result<calibraw_core::sidecar::SavedSidecar, calibraw_core::sidecar::SidecarError> {
    let keeps_start = matches!(start, calibraw_core::sidecar::SidecarStart::Keep);
    let stored = CachedSidecar::of_photo(app, photo)?;
    let replaced = stored
        .as_ref()
        .map(|sidecar| sidecar.read(calibraw_core::sidecar::decode_replaced_sidecar))
        .transpose();
    let replaced = match replaced {
        Ok(replaced) => Some(replaced.unwrap_or_default()),
        Err(error) if keeps_start || open.is_none() => return Err(error),
        // Kept in a copy below.
        Err(error) => {
            log::warn!("keeping a copy of an unreadable sidecar: {error}");
            None
        }
    };
    let save = calibraw_core::sidecar::encode_save(
        &edits,
        review,
        editing_time_ms,
        start,
        replaced.as_ref(),
        open,
        if open.is_none() {
            load_android(app, photo)?
        } else {
            None
        }
        .as_ref(),
    )?;
    let kept = match (open, &stored) {
        (Some(open), Some(stored)) => replaced
            .as_ref()
            // Not readable by this version, so it may hold any edits.
            .is_none_or(|replaced| {
                open.known
                    .would_lose(&replaced.metadata, save.sidecar.stored)
            })
            .then(|| keep_sidecar_copy(app, stored, photo))
            .transpose()?,
        _ => None,
    };
    drop(stored);
    let written = save.sidecar.stored;
    let saved = publish_save(app, photo, &edits, save)?;
    if let Some(open) = open {
        open.known.wrote(written);
    }
    Ok(calibraw_core::sidecar::SavedSidecar { kept, ..saved })
}

/// Publishes `sidecar` beside its photo under
/// [`calibraw_core::sidecar::conflict_copy_suffix`]'s name and returns where.
fn keep_sidecar_copy(
    app: &AndroidApp,
    sidecar: &CachedSidecar,
    photo: &LibraryPhoto,
) -> Result<String, calibraw_core::sidecar::SidecarError> {
    let suffix = sidecar.read(|bytes| Ok(calibraw_core::sidecar::conflict_copy_suffix(bytes)))?;
    publish_sidecar_as(app, &sidecar.0, photo, &suffix).map_err(|error| {
        calibraw_core::sidecar::SidecarError::Platform(format!(
            "could not keep a copy of the Android RAW sidecar: {error}"
        ))
    })
}

/// Replaces the photo's sidecar with `save`, which holds `edits`, and removes
/// the companions they do not use.
fn publish_save(
    app: &AndroidApp,
    photo: &LibraryPhoto,
    edits: &calibraw_core::sidecar::EditState,
    save: calibraw_core::sidecar::EncodedSave,
) -> Result<calibraw_core::sidecar::SavedSidecar, calibraw_core::sidecar::SidecarError> {
    let staged = CachedSidecar::empty(app)?;
    calibraw_core::sidecar::write_synced(&staged.0, &save.sidecar.bytes)?;
    let location = publish_raw_sidecar(app, &staged.0, photo)
        .map_err(calibraw_core::sidecar::SidecarError::Platform)?;
    drop(staged);
    if !edits.exposure.ai_denoise_enabled {
        remove_unused_companion(app, photo, PhotoCompanion::AiDenoise);
    }
    if !calibraw_core::sidecar::uses_people_analysis(edits) {
        remove_unused_companion(app, photo, PhotoCompanion::PeopleAnalysis);
    }
    Ok(calibraw_core::sidecar::SavedSidecar {
        location,
        edited: save.sidecar.edited,
        kept: None,
        snapshots: save.snapshots,
        refused: save.refused,
        history_trimmed: save.sidecar.history_trimmed,
    })
}

/// Gives `destination` the edits, the snapshots, the review and the AI results
/// of `source`.
/// The review is the one the photo shows, so XMP is read for it as the
/// settings say. The sidecar is saved last: a virtual copy exists once it does.
pub(super) fn copy_edits(
    app: &AndroidApp,
    source: &LibraryPhoto,
    destination: &LibraryPhoto,
) -> Result<(), String> {
    let sidecar = CachedSidecar::of_photo(app, source).map_err(|error| error.to_string())?;
    let stored = sidecar
        .map(|sidecar| {
            sidecar.read(|bytes| {
                let metadata = calibraw_core::sidecar::decode_sidecar_metadata(bytes)?;
                Ok((bytes.to_vec(), metadata.review))
            })
        })
        .transpose()
        .map_err(|error| error.to_string())?;
    let (stored, review) = stored.unzip();
    let review = resolve_android_review(app, source, review, None);
    let bytes = calibraw_core::sidecar::copy_with_review(stored, review)
        .map_err(|error| error.to_string())?;
    for companion in [PhotoCompanion::AiDenoise, PhotoCompanion::PeopleAnalysis] {
        if photo_companion_exists(app, source, companion)? {
            fetch_photo_companion(app, source, companion)?;
            let copied = fs::copy(
                photo_companion_path(app, source, companion)?,
                photo_companion_path(app, destination, companion)?,
            );
            copied.map_err(|error| format!("could not copy {}: {error}", companion.suffix()))?;
            publish_photo_companion(app, destination, companion)?;
        }
    }
    let staged = CachedSidecar::empty(app).map_err(|error| error.to_string())?;
    calibraw_core::sidecar::write_synced(&staged.0, &bytes).map_err(|error| error.to_string())?;
    publish_raw_sidecar(app, &staged.0, destination).map(|_| ())
}
