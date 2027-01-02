//! Reading and writing sidecars beside RAW files: locking, backups, atomic replacement.

use super::*;

pub fn load_desktop(photo: &PhotoFile) -> Result<Option<LoadedSidecar>, SidecarError> {
    let path = sidecar_path_for_raw(photo);
    match read_bounded(&path) {
        Ok(bytes) => decode(&bytes).map(Some),
        Err(SidecarError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// [`load_desktop`] with the sidecar's [`render_fingerprint`], for rendering
/// its edits.
pub fn load_desktop_for_render(
    photo: &PhotoFile,
) -> Result<Option<(LoadedSidecar, u64)>, SidecarError> {
    let path = sidecar_path_for_raw(photo);
    match read_bounded(&path) {
        Ok(bytes) => decode_for_render(&bytes).map(Some),
        Err(SidecarError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// A sidecar and its [`render_fingerprint`] from the same bytes, so a
/// thumbnail rendered from the edits is kept only while the sidecar still has
/// that fingerprint.
pub fn decode_for_render(bytes: &[u8]) -> Result<(LoadedSidecar, u64), SidecarError> {
    let sidecar = decode(bytes)?;
    let fingerprint = render_fingerprint(bytes).map_err(SidecarError::Invalid)?;
    Ok((sidecar, fingerprint))
}

// Serialize read/modify/write operations so background development saves cannot lose
// a review update made from the gallery on another thread.
static SIDECAR_SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn lock_sidecar_saves() -> std::sync::MutexGuard<'static, ()> {
    // The lock guards no data, so a poisoned one is usable.
    SIDECAR_SAVE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

/// A written sidecar.
#[derive(Clone, Debug)]
pub struct SavedSidecar {
    /// Where it was written, for messages.
    pub location: String,
    /// Whether its edits differ from the photo's start.
    pub edited: bool,
    /// Where the edits it replaced were kept, when they were not the ones the
    /// open photo's edits grew from ([`KnownEdits`]).
    pub kept: Option<String>,
    /// The snapshots it holds.
    pub snapshots: Snapshots,
    /// The open photo's snapshots that could not be saved.
    pub refused: Vec<RefusedSnapshot>,
    pub history_trimmed: bool,
}

/// Saves `edits`, keeping the rest of the sidecar.
pub fn save_desktop(photo: &PhotoFile, edits: EditState) -> Result<SavedSidecar, SidecarError> {
    save_desktop_impl(photo, edits, None, SidecarStart::Keep, None)
}

/// Saves `edits` with `editing_time_ms` and `start`, keeping the review and
/// the snapshots. `open` is given for the open photo: its snapshot changes are
/// saved too, and as its edits grew from those the sidecar held when it was
/// opened, edits saved over them since are kept in a copy first
/// ([`SavedSidecar::kept`]); when that fails nothing is saved.
pub fn save_desktop_with_editing_time(
    photo: &PhotoFile,
    edits: EditState,
    editing_time_ms: u64,
    start: SidecarStart,
    open: Option<&OpenPhoto>,
) -> Result<SavedSidecar, SidecarError> {
    save_desktop_impl(photo, edits, Some(editing_time_ms), start, open)
}

fn save_desktop_impl(
    photo: &PhotoFile,
    edits: EditState,
    editing_time_override_ms: Option<u64>,
    start: SidecarStart,
    open: Option<&OpenPhoto>,
) -> Result<SavedSidecar, SidecarError> {
    let guard = lock_sidecar_saves();
    save_desktop_locked(&guard, photo, edits, editing_time_override_ms, start, open)
}

/// `guard` is [`lock_sidecar_saves`]'s.
fn save_desktop_locked(
    _guard: &std::sync::MutexGuard<'_, ()>,
    photo: &PhotoFile,
    edits: EditState,
    editing_time_override_ms: Option<u64>,
    start: SidecarStart,
    open: Option<&OpenPhoto>,
) -> Result<SavedSidecar, SidecarError> {
    let path = sidecar_path_for_raw(photo);
    let replaced = load_replaced_sidecar(photo)?;
    let metadata = &replaced.metadata;
    let previous = if open.is_none() {
        load_desktop(photo)?
    } else {
        None
    };
    let save = encode_save(
        &edits,
        metadata.review,
        editing_time_override_ms.unwrap_or(metadata.editing_time_ms),
        start,
        Some(&replaced),
        open,
        previous.as_ref(),
    )?;
    let kept = match open {
        Some(open) if open.known.would_lose(metadata, save.sidecar.stored) => {
            keep_sidecar_copy(photo)?
        }
        _ => None,
    };
    atomic_write(&path, &save.sidecar.bytes)?;
    if let Some(open) = open {
        open.known.wrote(save.sidecar.stored);
    }
    remove_unused_companions(photo, CompanionUse::of(&edits));
    Ok(SavedSidecar {
        location: path.display().to_string(),
        edited: save.sidecar.edited,
        kept: kept.map(|copy| copy.display().to_string()),
        snapshots: save.snapshots,
        refused: save.refused,
        history_trimmed: save.sidecar.history_trimmed,
    })
}

/// Copies the sidecar of `photo` beside it under
/// [`conflict_copy_suffix`]'s name, before a save replaces it
/// ([`KnownEdits::would_lose`]). `None` when the sidecar is gone.
pub fn keep_sidecar_copy(photo: &PhotoFile) -> Result<Option<PathBuf>, SidecarError> {
    let bytes = match read_bounded(&sidecar_path_for_raw(photo)) {
        Ok(bytes) => bytes,
        Err(SidecarError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None)
        }
        Err(error) => return Err(error),
    };
    let copy = photo.path_beside(&conflict_copy_suffix(&bytes));
    atomic_write(&copy, &bytes)?;
    Ok(Some(copy))
}

/// Preserve an unreadable or newer desktop sidecar before replacing it with a
/// current-schema document. The caller must explicitly request this recovery.
/// The new sidecar holds the snapshots `open` knows of, with its changes.
/// [`SavedSidecar::kept`] is the backup.
pub fn backup_and_replace_desktop_sidecar(
    photo: &PhotoFile,
    edits: EditState,
    editing_time_ms: u64,
    start: SidecarStart,
    open: &OpenPhoto,
) -> Result<SavedSidecar, SidecarError> {
    let _guard = lock_sidecar_saves();
    let path = sidecar_path_for_raw(photo);
    let save = encode_save(
        &edits,
        PhotoReview::default(),
        editing_time_ms,
        start,
        None,
        Some(open),
        None,
    )?;
    let backup = create_backup_copy(&path)?;
    atomic_write(&path, &save.sidecar.bytes)?;
    open.known.wrote(save.sidecar.stored);
    remove_unused_companions(photo, CompanionUse::of(&edits));
    Ok(SavedSidecar {
        location: path.display().to_string(),
        edited: save.sidecar.edited,
        kept: Some(backup.display().to_string()),
        snapshots: save.snapshots,
        refused: save.refused,
        history_trimmed: save.sidecar.history_trimmed,
    })
}

/// Which derived files beside a RAW its saved edit uses: the AI-denoise
/// result while it uses AI denoise, the people analysis while it has a
/// people mask.
#[derive(Clone, Copy)]
struct CompanionUse {
    ai_denoise: bool,
    people: bool,
}

impl CompanionUse {
    fn of(edits: &EditState) -> Self {
        Self {
            ai_denoise: edits.exposure.ai_denoise_enabled,
            people: uses_people_analysis(edits),
        }
    }
}

/// Whether `edits` has a people mask, whose people analysis beside the RAW
/// is kept while it does.
pub fn uses_people_analysis(edits: &EditState) -> bool {
    edits.masks.has_people_masks()
}

/// Deletes the derived files next to a RAW that its saved edit no longer
/// uses. A failure only leaves a stale file behind, so it is logged instead
/// of failing the save. Android saves its library's sidecars through
/// `calibraw-ffi`, which removes their companions, so it removes none here.
fn remove_unused_companions(photo: &PhotoFile, uses: CompanionUse) {
    if cfg!(target_os = "android") {
        return;
    }
    let unused = [
        (!uses.ai_denoise).then(|| ai_denoise_path_for_raw(photo)),
        (!uses.people).then(|| people_analysis_path_for_raw(photo)),
    ];
    for path in unused.into_iter().flatten() {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => log::warn!("could not remove {}: {error}", path.display()),
        }
    }
}

/// Copies `path` to a new, uniquely named `<path>.backup-<pid>-<n>` file.
fn create_backup_copy(path: &Path) -> Result<PathBuf, SidecarError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_BACKUP_ID: AtomicU64 = AtomicU64::new(0);

    let mut source = File::open(path)?;
    loop {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(
            ".backup-{}-{}",
            std::process::id(),
            NEXT_BACKUP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let backup = PathBuf::from(name);
        let mut destination = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)
        {
            Ok(destination) => destination,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(SidecarError::Io(error)),
        };
        let copied = std::io::copy(&mut source, &mut destination)
            .and_then(|_| crate::file_ops::sync_file(&destination));
        drop(destination);
        if let Err(error) = copied {
            let _ = std::fs::remove_file(&backup);
            return Err(SidecarError::Io(error));
        }
        if let Some(parent) = backup.parent() {
            crate::file_ops::sync_parent_directory(parent)?;
        }
        return Ok(backup);
    }
}

/// Resets the edits of `photo` to those a first open gives it
/// ([`reset_edit_state`]; `camera_match`: whether Camera match is on),
/// keeping its snapshots. The editing time is `editing_time_override_ms` when
/// given, else the sidecar's. Returns whether a sidecar remains: a virtual
/// copy keeps its own, without which it would be gone.
pub fn reset_desktop_adjustments(
    photo: &PhotoFile,
    editing_time_override_ms: Option<u64>,
    camera_match: bool,
) -> Result<bool, String> {
    // Held throughout: a save in between may bring something to keep.
    let guard = lock_sidecar_saves();
    let ReplacedSidecar {
        metadata,
        snapshots,
        ..
    } = load_replaced_sidecar(photo).map_err(|error| error.to_string())?;
    let review = metadata.review;
    let editing_time_ms = editing_time_override_ms.unwrap_or(metadata.editing_time_ms);
    // An unreadable edit state has no camera look to keep.
    let previous = load_desktop(photo).ok().flatten();
    let edits = reset_edit_state(previous.as_ref().map(|loaded| &loaded.edits), camera_match);
    let nothing_to_keep = review == PhotoReview::default()
        && editing_time_ms == 0
        && edits.camera_match.is_off()
        && previous
            .as_ref()
            .is_none_or(|loaded| !loaded.edited && loaded.history.is_empty())
        && snapshots.is_none_or(|snapshots| snapshots.is_empty());
    if nothing_to_keep && photo.copy().is_none() {
        return remove_desktop_edits(photo);
    }
    // Reset, the photo is back at a start: the defaults with its camera look.
    let start = EditFingerprint::of(&edits).map_err(|error| error.to_string())?;
    save_desktop_locked(
        &guard,
        photo,
        edits,
        Some(editing_time_ms),
        SidecarStart::Set(start),
        None,
    )
    .map_err(|error| error.to_string())?;
    invalidate_developed_thumbnail_cache(photo)?;
    Ok(true)
}

/// Replaces the saved edit of `photo` with `edits`, such as an
/// imported edit package's, keeping the photo's review. The editing time is
/// `editing_time_override_ms` when given, else the sidecar's; `start` as
/// [`SidecarStart`] says. The developed thumbnail is made again.
pub fn restore_desktop_edits(
    photo: &PhotoFile,
    edits: EditState,
    start: SidecarStart,
    editing_time_override_ms: Option<u64>,
) -> Result<SavedSidecar, SidecarError> {
    let saved = save_desktop_impl(photo, edits, editing_time_override_ms, start, None)?;
    invalidate_developed_thumbnail_cache(photo)
        .map_err(|error| SidecarError::Io(std::io::Error::other(error)))?;
    Ok(saved)
}

/// Read review, timer and start metadata without decoding embedded masks or
/// development state.
pub fn decode_sidecar_metadata(bytes: &[u8]) -> Result<SidecarMetadata, SidecarError> {
    if bytes.len() as u64 > MAX_SIDECAR_BYTES {
        return Err(SidecarError::TooLarge(bytes.len() as u64));
    }
    #[derive(Deserialize)]
    struct MetadataHeader {
        format: String,
        schema_version: u32,
        #[serde(default)]
        review: PhotoReview,
        #[serde(default)]
        editing_time_ms: u64,
        #[serde(default)]
        edit_fingerprint: Option<EditFingerprint>,
        #[serde(default)]
        start_fingerprint: Option<EditFingerprint>,
        #[serde(default)]
        history_revision: Option<u64>,
    }
    let header: MetadataHeader =
        serde_json::from_slice(bytes).map_err(|error| SidecarError::Invalid(error.to_string()))?;
    let readable = (crate::migrations::older_readers::V1_SCHEMA_VERSION..=SIDECAR_SCHEMA_VERSION)
        .contains(&header.schema_version);
    if header.format != SIDECAR_FORMAT || !readable {
        return Err(SidecarError::Unsupported(
            "unsupported review sidecar".to_owned(),
        ));
    }
    let (start, edited) = match (header.edit_fingerprint, header.start_fingerprint) {
        (Some(edits), Some(start)) => (Some(start), edits != start),
        _ => (
            None,
            crate::migrations::edit_fingerprints::edited_without_fingerprints_in(bytes)?,
        ),
    };
    Ok(SidecarMetadata {
        review: PhotoReview {
            rating: header.review.rating.min(5),
            ..header.review
        },
        editing_time_ms: header.editing_time_ms,
        start,
        edited,
        stored: StoredEdits::in_sidecar(header.edit_fingerprint, header.history_revision),
    })
}

/// Read review/timer metadata from a desktop sidecar, returning defaults when
/// absent. The review is the photo's, from the sidecar and its XMP as
/// [`xmp_review::resolve_photo_review`] combines them, so a sidecar saved with
/// it keeps a review read from XMP.
pub fn load_sidecar_metadata(photo: &PhotoFile) -> Result<SidecarMetadata, SidecarError> {
    let sidecar = read_sidecar(photo)?
        .map(|bytes| decode_sidecar_metadata(&bytes))
        .transpose()?;
    let review = xmp_review::resolve_photo_review(photo, sidecar.map(|sidecar| sidecar.review));
    Ok(SidecarMetadata {
        review,
        ..sidecar.unwrap_or_default()
    })
}

/// What a save keeps of the sidecar of `photo`: its metadata, as
/// [`load_sidecar_metadata`] reads it, and its snapshots.
pub fn load_replaced_sidecar(photo: &PhotoFile) -> Result<ReplacedSidecar, SidecarError> {
    let sidecar = read_sidecar(photo)?
        .map(|bytes| decode_replaced_sidecar(&bytes))
        .transpose()?;
    let stored_review = sidecar.as_ref().map(|sidecar| sidecar.metadata.review);
    let mut sidecar = sidecar.unwrap_or_default();
    sidecar.metadata.review = xmp_review::resolve_photo_review(photo, stored_review);
    Ok(sidecar)
}

/// Read review metadata without decoding embedded masks or development state.
pub fn load_photo_review(photo: &PhotoFile) -> Result<PhotoReview, SidecarError> {
    load_sidecar_metadata(photo).map(|metadata| metadata.review)
}

/// Inspect preview geometry and edit presence without decoding embedded image assets.
pub fn load_photo_preview_info(
    photo: &PhotoFile,
) -> Result<(GeometryTransform, bool), SidecarError> {
    #[derive(Deserialize)]
    struct PreviewDocument {
        edits: serde_json::Value,
    }
    let bytes = match read_bounded(&sidecar_path_for_raw(photo)) {
        Ok(bytes) => bytes,
        Err(SidecarError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((GeometryTransform::default(), false))
        }
        Err(error) => return Err(error),
    };
    let mut document: PreviewDocument =
        serde_json::from_slice(&bytes).map_err(|error| SidecarError::Invalid(error.to_string()))?;
    let geometry: GeometryTransform = document
        .edits
        .get("geometry")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .map_err(|error| SidecarError::Invalid(error.to_string()))?
        .unwrap_or_default();
    // A sidecar saved before sharpening methods compares with those
    // versions' defaults.
    let mut default =
        crate::migrations::capture_sharpening::defaults_written_beside(&document.edits)?;
    // This bookkeeping flag alone is not a development adjustment.
    for value in [&mut document.edits, &mut default] {
        if let Some(object) = value.as_object_mut() {
            object.remove("ai_masks_need_update");
        }
    }
    Ok((geometry.sanitized(), document.edits != default))
}

pub fn save_photo_review(photo: &PhotoFile, review: PhotoReview) -> Result<(), SidecarError> {
    save_photo_review_impl(photo, review, None)
}

/// What the open photo adds to its review as it is saved.
#[derive(Clone, Debug, Default)]
pub struct OpenPhotoReview {
    pub editing_time_ms: u64,
    /// The snapshots its sidecar held when it was last read or written. Where
    /// the sidecar is gone, the one the review makes holds them again.
    pub snapshots: Snapshots,
}

/// [`save_photo_review`] for the open photo.
pub fn save_open_photo_review(
    photo: &PhotoFile,
    review: PhotoReview,
    open: &OpenPhotoReview,
) -> Result<(), SidecarError> {
    save_photo_review_impl(photo, review, Some(open))
}

fn save_photo_review_impl(
    photo: &PhotoFile,
    review: PhotoReview,
    open: Option<&OpenPhotoReview>,
) -> Result<(), SidecarError> {
    let _guard = lock_sidecar_saves();
    if review.rating > 5 {
        return Err(SidecarError::Invalid(
            "rating must be between 0 and 5".to_owned(),
        ));
    }
    // Validate the existing document before modifying it, preserving all adjustment assets.
    load_sidecar_metadata(photo)?;
    // XMP first: CalibRaw's sidecar keeps the old review if it fails, which
    // XMP would win over anyway.
    xmp_review::save_photo_xmp_review(photo, review)?;
    let stored = match (read_sidecar(photo)?, open) {
        (None, Some(open)) => {
            let edits = default_edit_state();
            Some(encode_with_snapshots(edits, open.snapshots.clone())?)
        }
        (stored, _) => stored,
    };
    let bytes = replace_review(stored, review, open.map(|open| open.editing_time_ms))?;
    atomic_write(&sidecar_path_for_raw(photo), &bytes)
}

/// The sidecar of `photo`, or one at the defaults when it has none, with
/// `review` in place of its own.
pub(super) fn sidecar_with_review(
    photo: &PhotoFile,
    review: PhotoReview,
) -> Result<Vec<u8>, SidecarError> {
    copy_with_review(read_sidecar(photo)?, review)
}

/// A virtual copy takes the source's appearance and named snapshots. Its
/// history begins here, independently of the source's pending redo steps.
pub fn copy_with_review(
    stored: Option<Vec<u8>>,
    review: PhotoReview,
) -> Result<Vec<u8>, SidecarError> {
    if let Some(bytes) = &stored {
        let loaded = decode(bytes)?;
        if !loaded.history.is_empty() {
            let start = SidecarStart::Keep.fingerprint(loaded.start)?;
            return encode_with_review_and_editing_time(
                loaded.edits,
                review,
                loaded.editing_time_ms,
                start,
                loaded.snapshots,
            )
            .map(|sidecar| sidecar.bytes);
        }
    }
    replace_review(stored, review, None)
}

/// `stored`, the bytes of a sidecar, or one at the defaults for `None`, with
/// `review` and, when given, the editing time in place of its own. The edits
/// are not decoded, so they stay as they were written.
pub fn replace_review(
    stored: Option<Vec<u8>>,
    review: PhotoReview,
    editing_time_override_ms: Option<u64>,
) -> Result<Vec<u8>, SidecarError> {
    let bytes = match stored {
        Some(bytes) => bytes,
        None => encode(default_edit_state())?,
    };
    let mut document: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|error| SidecarError::Invalid(error.to_string()))?;
    document["review"] =
        serde_json::to_value(review).map_err(|error| SidecarError::Invalid(error.to_string()))?;
    if let Some(editing_time_ms) = editing_time_override_ms {
        if editing_time_ms == 0 {
            if let Some(object) = document.as_object_mut() {
                object.remove("editing_time_ms");
            }
        } else {
            document["editing_time_ms"] = editing_time_ms.into();
        }
    }
    let bytes =
        serde_json::to_vec(&document).map_err(|error| SidecarError::Invalid(error.to_string()))?;
    if bytes.len() as u64 > MAX_SIDECAR_BYTES {
        return Err(SidecarError::TooLarge(bytes.len() as u64));
    }
    Ok(bytes)
}

/// The bytes of the photo's sidecar; `None` when it has none.
fn read_sidecar(photo: &PhotoFile) -> Result<Option<Vec<u8>>, SidecarError> {
    match read_bounded(&sidecar_path_for_raw(photo)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(SidecarError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn read_bounded(path: &Path) -> Result<Vec<u8>, SidecarError> {
    let file = File::open(path)?;
    let declared = file.metadata()?.len();
    if declared > MAX_SIDECAR_BYTES {
        return Err(SidecarError::TooLarge(declared));
    }
    let mut bytes = Vec::with_capacity(declared as usize);
    file.take(MAX_SIDECAR_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SIDECAR_BYTES {
        return Err(SidecarError::TooLarge(bytes.len() as u64));
    }
    Ok(bytes)
}

/// Fingerprint only sidecar content that can affect rendered pixels.
/// Review metadata, accumulated editing time, the edit fingerprints and the
/// snapshots intentionally do not invalidate thumbnails.
pub fn render_fingerprint(bytes: &[u8]) -> Result<u64, String> {
    let canonical = if let Ok(mut document) = serde_json::from_slice::<serde_json::Value>(bytes) {
        if let Some(object) = document.as_object_mut() {
            for field in [
                "review",
                "editing_time_ms",
                "edit_fingerprint",
                "start_fingerprint",
                "snapshots",
                "history",
                "history_revision",
            ] {
                object.remove(field);
            }
        }
        serde_json::to_vec(&document)
            .map_err(|error| format!("could not fingerprint edit sidecar: {error}"))?
    } else {
        bytes.to_vec()
    };
    let mut hasher = Fnv1a::new();
    hasher
        .write_all(&canonical)
        .map_err(|error| format!("could not fingerprint edit sidecar: {error}"))?;
    Ok(hasher.finish())
}

/// What the library grid needs from a sidecar. A library whose sidecars are
/// slow to reach remembers it per sidecar version instead of reading it again.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct SidecarSummary {
    pub review: PhotoReview,
    /// Whether the edits change the rendered photo.
    pub has_edits: bool,
    /// Whether the edits differ from the photo's start. Defaulted so folder
    /// caches from before it parse, and are then dropped for their version.
    #[serde(default)]
    pub edited: bool,
    /// Crop and rotation, applied to the camera's embedded preview.
    pub geometry: GeometryTransform,
    /// The sidecar's [`render_fingerprint`]; a developed thumbnail is current
    /// while the fingerprint it was saved with matches.
    pub render_fingerprint: u64,
}

impl SidecarSummary {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SidecarError> {
        let sidecar = decode(bytes)?;
        Ok(Self {
            review: sidecar.review,
            has_edits: edit_state_has_adjustments(&sidecar.edits),
            edited: sidecar.edited,
            geometry: sidecar.edits.geometry,
            render_fingerprint: render_fingerprint(bytes).map_err(SidecarError::Invalid)?,
        })
    }
}

#[cfg(target_os = "android")]
pub fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), SidecarError> {
    if bytes.len() as u64 > MAX_SIDECAR_BYTES {
        return Err(SidecarError::TooLarge(bytes.len() as u64));
    }
    let mut file = OpenOptions::new().write(true).truncate(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), SidecarError> {
    write_atomically(path, |file| file.write_all(bytes)).map_err(SidecarError::Io)
}
