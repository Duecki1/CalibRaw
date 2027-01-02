use super::super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::is_supported_image_path;
use crate::sidecar::xmp_review::XmpSidecarName;
use std::io::{BufRead, Read};

/// How much of two files [`same_contents`] reads at once.
const COMPARED_BLOCK_BYTES: usize = 256 * 1024;

/// How much of a file [`copy_file_create_new`] copies before it asks again
/// whether to stop. A whole number of file system blocks, so that a file
/// system which shares copied blocks still does (`copy_file_range(2)`, which
/// [`io::copy`] uses between files on Linux).
const COPIED_BLOCK_BYTES: u64 = 16 * 1024 * 1024;

/// A file that could not be read or copied, and why.
type FailedFile = (PathBuf, io::Error);

fn numbered_file_name(
    original: &std::ffi::OsStr,
    stem: &std::ffi::OsStr,
    extension: Option<&std::ffi::OsStr>,
    number: usize,
) -> OsString {
    if number == 0 {
        return original.to_os_string();
    }

    let mut file_name = stem.to_os_string();
    file_name.push(format!(" ({number})"));
    if let Some(extension) = extension {
        file_name.push(".");
        file_name.push(extension);
    }
    file_name
}

/// Copies `source` to the new file `destination`. Fails once `steps` are
/// cancelled; a failed copy leaves no file behind.
fn copy_file_create_new(source: &Path, destination: &Path, steps: &JobSteps) -> io::Result<()> {
    let mut input = OpenOptions::new().read(true).open(source)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let copied = loop {
        if steps.cancelled() {
            break Err(io::Error::other(tr("Cancelled")));
        }
        match io::copy(&mut (&mut input).take(COPIED_BLOCK_BYTES), &mut output) {
            Ok(COPIED_BLOCK_BYTES) => {}
            Ok(_) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    let result = copied.and_then(|()| calibraw_core::file_ops::sync_file(&output));
    if result.is_err() {
        drop(output);
        let _ = fs::remove_file(destination);
    } else if let Ok(metadata) = fs::metadata(source) {
        let _ = fs::set_permissions(destination, metadata.permissions());
    }
    result
}

/// The versions of a photo that go along when its file is copied, each with
/// the version it is in the new place.
pub(in crate::ui::library) struct BundledVersions(Vec<(PhotoFile, Option<VirtualCopy>)>);

impl BundledVersions {
    /// `photo` alone: its edits are the copied file's own.
    pub(in crate::ui::library) fn only(photo: &PhotoFile) -> Self {
        Self(vec![(photo.clone(), None)])
    }

    /// Every version of the photo at `raw_path`, as it is there.
    pub(in crate::ui::library) fn all(raw_path: &Path) -> Result<Self, String> {
        let versions = crate::sidecar::photo_versions(raw_path).map_err(|error| {
            tr_fmt(
                "Could not read {source}: {error}",
                &[("source", &raw_path.display()), ("error", &error)],
            )
        })?;
        Ok(Self(
            versions
                .into_iter()
                .map(|photo| {
                    let copy = photo.copy();
                    (photo, copy)
                })
                .collect(),
        ))
    }

    /// Each version, and what it is once the file is `destination_raw`.
    fn moved_to(&self, destination_raw: &Path) -> Vec<(PhotoFile, PhotoFile)> {
        self.0
            .iter()
            .map(|(photo, copy)| (photo.clone(), PhotoFile::new(destination_raw, *copy)))
            .collect()
    }
}

/// The files beside a photo that go with the versions `versions` pairs with
/// their new places, those that exist. The XMP describes the photo and goes
/// with its own edits.
fn companions_of(versions: &[(PhotoFile, PhotoFile)]) -> Vec<(PathBuf, PathBuf)> {
    versions
        .iter()
        .flat_map(|(source, destination)| {
            let xmp = source.copy().is_none().then(|| {
                let xmp = crate::sidecar::xmp_sidecar_path_for_raw;
                (xmp(source.path()), xmp(destination.path()))
            });
            source
                .edit_files()
                .into_iter()
                .zip(destination.edit_files())
                .chain(xmp)
        })
        .filter(|(source, _)| source.is_file())
        .collect()
}

/// Whether a photo at `raw_path` would find files there that belong to
/// another one, or be that photo.
fn name_is_taken(raw_path: &Path) -> Result<bool, String> {
    if raw_path.exists() {
        return Ok(true);
    }
    let companions = crate::sidecar::raw_companion_paths(raw_path).map_err(|error| {
        tr_fmt(
            "Could not read {source}: {error}",
            &[("source", &raw_path.display()), ("error", &error)],
        )
    })?;
    Ok(companions.iter().any(|path| path.exists()))
}

/// Copies the photo `source_raw` to the new file `destination_raw`, then each
/// source of `companions` to its new destination, and the developed thumbnail
/// of each of `versions` whose sidecar is one of them. Returns `false`, having
/// copied nothing, when `destination_raw` exists. An error names the file that
/// could not be copied and leaves none of the copies behind, as it does once
/// `steps` are cancelled.
fn copy_raw_with_companions(
    source_raw: &Path,
    destination_raw: &Path,
    companions: &[(PathBuf, PathBuf)],
    versions: &[(PhotoFile, PhotoFile)],
    steps: &JobSteps,
) -> Result<bool, FailedFile> {
    match copy_file_create_new(source_raw, destination_raw, steps) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err((source_raw.to_owned(), error)),
    }
    for (index, (source, destination)) in companions.iter().enumerate() {
        if let Err(error) = copy_file_create_new(source, destination, steps) {
            let _ = fs::remove_file(destination_raw);
            for (_, created) in &companions[..index] {
                let _ = fs::remove_file(created);
            }
            return Err((source.clone(), error));
        }
    }
    for (source, destination) in versions {
        // The cached thumbnail shows the edits of the sidecar beside the source.
        let sidecar = crate::sidecar::sidecar_path_for_raw(source);
        if !companions.iter().any(|(copied, _)| *copied == sidecar) {
            continue;
        }
        if let Err(error) = crate::sidecar::copy_developed_thumbnail_cache(source, destination) {
            log::warn!(
                "could not copy developed thumbnail cache for {}: {error}",
                source_raw.display()
            );
            let _ = crate::sidecar::invalidate_developed_thumbnail_cache(destination);
        }
    }
    if let Some(folder) = destination_raw.parent() {
        if let Err(error) = calibraw_core::file_ops::sync_parent_directory(folder) {
            log::warn!(
                "could not sync image folder {} after copying {}: {error}",
                folder.display(),
                destination_raw.display()
            );
        }
    }
    Ok(true)
}

/// Copies the photo `source_raw` into `destination_folder` with `versions` of
/// its edits, under `requested_name` or the first number of it that is free.
pub(in crate::ui::library) fn copy_raw_bundle_to_folder(
    source_raw: &Path,
    requested_name: &std::ffi::OsStr,
    destination_folder: &Path,
    versions: &BundledVersions,
    steps: &JobSteps,
) -> Result<PathBuf, String> {
    let requested_path = Path::new(requested_name);
    if requested_path.file_name() != Some(requested_name)
        || !crate::pipeline::is_supported_image_path(requested_path)
    {
        return Err(tr("The photo has an unsafe or unsupported filename.").to_owned());
    }
    if !source_raw.is_file() {
        return Err(tr_fmt(
            "{source_raw} is no longer a file.",
            &[("source_raw", &source_raw.display())],
        ));
    }
    if !destination_folder.is_dir() {
        return Err(tr_fmt(
            "The destination folder {destination_folder} no longer exists.",
            &[("destination_folder", &destination_folder.display())],
        ));
    }

    let stem = requested_path
        .file_stem()
        .map(OsString::from)
        .unwrap_or_else(|| requested_name.to_os_string());
    let extension = requested_path.extension().map(OsString::from);
    for number in 0..=10_000usize {
        let file_name = numbered_file_name(requested_name, &stem, extension.as_deref(), number);
        let destination_raw = destination_folder.join(file_name);
        if name_is_taken(&destination_raw)? {
            continue;
        }
        let versions = versions.moved_to(&destination_raw);
        let copied = copy_raw_with_companions(
            source_raw,
            &destination_raw,
            &companions_of(&versions),
            &versions,
            steps,
        )
        .map_err(|(source, error)| {
            tr_fmt(
                "Could not copy {source}: {error}",
                &[("source", &source.display()), ("error", &error)],
            )
        })?;
        if copied {
            return Ok(destination_raw);
        }
    }
    Err(tr_fmt(
        "Could not find an unused name for {requested_name} in {destination_folder}.",
        &[
            ("requested_name", &format!("{:?}", requested_name)),
            ("destination_folder", &destination_folder.display()),
        ],
    ))
}

/// What deleting a library photo takes away: the photo file with everything
/// that belongs to it, or the files of a virtual copy alone.
pub(in crate::ui::library) struct DeletedFiles {
    /// The file whose removal decides whether the photo is deleted.
    main: PathBuf,
    others: Vec<PathBuf>,
    /// The versions that are gone then, for their developed thumbnails.
    versions: Vec<PhotoFile>,
}

impl DeletedFiles {
    pub(in crate::ui::library) fn of(photo: &PhotoFile) -> Result<Self, String> {
        if photo.copy().is_some() {
            let [sidecar, others @ ..] = photo.edit_files();
            return Ok(Self {
                main: sidecar,
                others: others.into(),
                versions: vec![photo.clone()],
            });
        }
        let raw_path = photo.path();
        let read = |error| {
            tr_fmt(
                "Could not read {source}: {error}",
                &[("source", &raw_path.display()), ("error", &error)],
            )
        };
        Ok(Self {
            main: raw_path.to_owned(),
            others: crate::sidecar::raw_companion_paths(raw_path).map_err(read)?,
            versions: crate::sidecar::photo_versions(raw_path).map_err(read)?,
        })
    }

    /// Moves the files to the system trash. The photo is untouched when it
    /// refuses the first.
    pub(in crate::ui::library) fn recycle(self) -> Result<(), String> {
        let trash_name = crate::platform::trash_name();
        crate::platform::trash(&self.main).map_err(|error| {
            log::warn!(
                "could not move {} to the system {trash_name}: {error}",
                self.main.display()
            );
            tr_fmt(
                "Could not move {raw_path} to the system {trash_name}: {error}",
                &[
                    ("raw_path", &self.main.display()),
                    ("trash_name", &trash_name),
                    ("error", &error),
                ],
            )
        })?;
        for file in self.others.iter().filter(|file| file.is_file()) {
            if let Err(error) = crate::platform::trash(file) {
                log::warn!(
                    "moved {} to the system {trash_name} but could not move {}: {error}",
                    self.main.display(),
                    file.display()
                );
            }
        }
        self.forget_thumbnails();
        Ok(())
    }

    /// Removes the files for good.
    pub(in crate::ui::library) fn remove(self) -> Result<(), String> {
        fs::remove_file(&self.main).map_err(|error| {
            tr_fmt(
                "Could not remove {raw_path}: {error}",
                &[("raw_path", &self.main.display()), ("error", &error)],
            )
        })?;
        for file in &self.others {
            if let Err(error) = fs::remove_file(file) {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!(
                        "could not remove {} with {}: {error}",
                        file.display(),
                        self.main.display()
                    );
                }
            }
        }
        self.forget_thumbnails();
        Ok(())
    }

    fn forget_thumbnails(&self) {
        for version in &self.versions {
            if let Err(error) = crate::sidecar::invalidate_developed_thumbnail_cache(version) {
                log::warn!("could not remove the developed thumbnail of a deleted photo: {error}");
            }
        }
    }
}

/// Renames the photo at `source_raw` with everything that belongs to it.
pub(in crate::ui::library) fn rename_raw_bundle(
    source_raw: &Path,
    requested_name: &str,
) -> Result<PathBuf, String> {
    validate_library_item_name(requested_name, true)?;
    let parent = source_raw
        .parent()
        .ok_or_else(|| tr("The RAW has no parent folder.").to_owned())?;
    let destination_raw = parent.join(requested_name);
    if destination_raw == source_raw {
        return Ok(destination_raw);
    }
    let taken = |path: &Path| {
        tr_fmt(
            "{destination_raw} already exists.",
            &[("destination_raw", &path.display())],
        )
    };
    let versions = BundledVersions::all(source_raw)?.moved_to(&destination_raw);
    let mut companions = companions_of(&versions);
    if name_is_taken(&destination_raw)? {
        return Err(taken(&destination_raw));
    }
    let xmp = XmpSidecarName::Basename.path(source_raw);
    let renamed_xmp = XmpSidecarName::Basename.path(&destination_raw);
    if xmp != renamed_xmp && xmp.is_file() {
        let own = !shares_basename(source_raw)?;
        // Without its XMP the photo would take the one that is there for its
        // own, unless that is another photo's, which it joins.
        if renamed_xmp.exists() && (own || !shares_basename(&destination_raw)?) {
            return Err(taken(&renamed_xmp));
        }
        if own {
            companions.push((xmp, renamed_xmp));
        }
    }
    // Read before the rename: the cache finds them by the photo's path.
    let developed_thumbnails = versions
        .iter()
        .map(|(source, _)| {
            crate::sidecar::load_developed_thumbnail_cache(source, 8192).unwrap_or_else(|error| {
                log::warn!(
                    "could not read developed thumbnail cache before renaming {}: {error}",
                    source_raw.display()
                );
                None
            })
        })
        .collect::<Vec<_>>();
    fs::rename(source_raw, &destination_raw).map_err(|error| {
        tr_fmt(
            "Could not rename {source_raw} to {destination_raw}: {error}",
            &[
                ("source_raw", &source_raw.display()),
                ("destination_raw", &destination_raw.display()),
                ("error", &error),
            ],
        )
    })?;
    let mut renamed = Vec::new();
    for (source, destination) in &companions {
        if let Err(error) = fs::rename(source, destination) {
            let rollback = renamed
                .iter()
                .try_for_each(|&(source, destination)| fs::rename(destination, source))
                .and_then(|()| fs::rename(&destination_raw, source_raw));
            return Err(if rollback.is_ok() {
                tr_fmt(
                    "Could not rename {source}: {error}",
                    &[("source", &source.display()), ("error", &error)],
                )
            } else {
                tr_fmt("The RAW was renamed to {destination_raw}, but {source} could not be renamed: {error}", &[("destination_raw", &destination_raw.display()), ("source", &source.display()), ("error", &error)])
            });
        }
        renamed.push((source, destination));
    }
    for ((source, destination), thumbnail) in versions.iter().zip(developed_thumbnails) {
        if let Some(thumbnail) = thumbnail {
            keep_developed_thumbnail(source, destination, &thumbnail);
        }
        if let Err(error) = crate::sidecar::invalidate_developed_thumbnail_cache(source) {
            log::warn!("could not clear the old thumbnail after renaming a RAW: {error}");
        }
    }
    if let Err(error) = calibraw_core::file_ops::sync_parent_directory(parent) {
        log::warn!(
            "could not sync RAW folder {} after renaming {}: {error}",
            parent.display(),
            destination_raw.display()
        );
    }
    Ok(destination_raw)
}

/// Whether another photo in the folder of `raw_path` has its name but for the
/// extension, and so shares the XMP of that name
/// ([`XmpSidecarName::Basename`]).
fn shares_basename(raw_path: &Path) -> Result<bool, String> {
    let (Some(folder), Some(name)) = (raw_path.parent(), raw_path.file_stem()) else {
        return Ok(false);
    };
    let unreadable = |error: io::Error| {
        tr_fmt(
            "Could not read {source}: {error}",
            &[("source", &folder.display()), ("error", &error)],
        )
    };
    for entry in fs::read_dir(folder).map_err(unreadable)? {
        let photo = entry.map_err(unreadable)?.path();
        let same_name = photo
            .file_stem()
            .is_some_and(|other| other.eq_ignore_ascii_case(name));
        if same_name && photo != raw_path && is_supported_image_path(&photo) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Saves the developed thumbnail of `source`, renamed to `destination`.
fn keep_developed_thumbnail(source: &PhotoFile, destination: &PhotoFile, thumbnail: &RawThumbnail) {
    let saved = crate::sidecar::desktop_sidecar_fingerprint(destination)
        .and_then(|fingerprint| {
            fingerprint.ok_or_else(|| tr("The renamed RAW's edit sidecar disappeared.").to_owned())
        })
        .and_then(|fingerprint| {
            crate::sidecar::save_developed_thumbnail_cache(destination, thumbnail, fingerprint)
        });
    if let Err(error) = saved {
        log::warn!(
            "could not preserve developed thumbnail cache while renaming {}: {error}",
            source.path().display()
        );
        let _ = crate::sidecar::invalidate_developed_thumbnail_cache(destination);
    }
}

/// The files an import takes along with the photo at `raw_path` and its
/// virtual copies `copies`: those of each version, its XMP and the XMP sidecar
/// named after its stem, which a RAW and a JPEG of the same name share.
fn imported_companion_paths(raw_path: &Path, copies: &[VirtualCopy]) -> Vec<PathBuf> {
    std::iter::once(None)
        .chain(copies.iter().copied().map(Some))
        .flat_map(|copy| PhotoFile::new(raw_path, copy).edit_files())
        .chain([
            crate::sidecar::xmp_sidecar_path_for_raw(raw_path),
            crate::sidecar::xmp_review::XmpSidecarName::Basename.path(raw_path),
        ])
        .collect()
}

/// What an import takes along with a photo ([`PickedCompanions::take_for`]).
struct ImportedCompanions {
    copies: Vec<VirtualCopy>,
    /// In the order of [`imported_companion_paths`]; `None` where there is
    /// no such file.
    files: Vec<Option<PathBuf>>,
}

/// The sidecars chosen or dropped together with the photos of an import.
///
/// A photo's sidecar is usually beside it and need not be chosen. It has to be
/// where the app may read only the chosen files, as the Flatpak file chooser
/// grants them, or where it is kept in another folder than the photo.
pub(in crate::ui::library) struct PickedCompanions(Vec<PickedCompanion>);

struct PickedCompanion {
    path: PathBuf,
    /// A photo of the import took it along.
    used: bool,
}

impl PickedCompanions {
    pub(in crate::ui::library) fn new(paths: Vec<PathBuf>) -> Self {
        Self(
            paths
                .into_iter()
                .map(|path| PickedCompanion { path, used: false })
                .collect(),
        )
    }

    /// How many were chosen without the photo they are named after.
    pub(in crate::ui::library) fn without_photo(&self) -> usize {
        self.0.iter().filter(|picked| !picked.used).count()
    }

    /// The virtual copies to import with `photo`: those beside it and those
    /// whose sidecars were chosen.
    fn copies_of(&self, photo: &Path) -> Vec<VirtualCopy> {
        let mut copies = crate::sidecar::virtual_copies(photo).unwrap_or_else(|error| {
            // The Flatpak file chooser grants the photo and not its folder.
            log::debug!(
                "could not look for virtual copies of {}: {error}",
                photo.display()
            );
            Vec::new()
        });
        let photo_name = photo.file_name().map(std::ffi::OsStr::as_encoded_bytes);
        copies.extend(self.0.iter().filter_map(|picked| {
            let (name, copy) = VirtualCopy::split_sidecar_name(picked.path.file_name()?)?;
            name.eq_ignore_ascii_case(photo_name?).then_some(copy)
        }));
        copies.sort_unstable();
        copies.dedup();
        copies
    }

    /// The files to import with `photo`: of those that can belong to it, the
    /// chosen one named after it, which is not beside another photo of that
    /// name, else the one beside it.
    fn take_for(&mut self, photo: &Path) -> ImportedCompanions {
        let copies = self.copies_of(photo);
        let files = imported_companion_paths(photo, &copies)
            .into_iter()
            .map(|beside| self.take(photo, beside))
            .collect();
        ImportedCompanions { copies, files }
    }

    /// The file to import with `photo` for `beside`, a place beside it.
    fn take(&mut self, photo: &Path, beside: PathBuf) -> Option<PathBuf> {
        let (name, photo_name) = (beside.file_name()?, photo.file_name()?);
        let photo_beside = |picked: &PickedCompanion| picked.path.with_file_name(photo_name);
        let chosen = self
            .0
            .iter_mut()
            .filter(|picked| {
                let own_photo = photo_beside(picked);
                picked
                    .path
                    .file_name()
                    .is_some_and(|picked| picked.eq_ignore_ascii_case(name))
                    && (own_photo == photo || !own_photo.is_file())
            })
            .min_by_key(|picked| photo_beside(picked) != photo);
        match chosen {
            Some(picked) => {
                picked.used = true;
                Some(picked.path.clone())
            }
            None => beside.is_file().then_some(beside),
        }
    }
}

/// Copies the photo `source` into `folder` with its edits and the other files
/// that belong to it ([`PickedCompanions::take_for`]), all under one new name
/// where the photo's is taken. A name is also taken when `folder` holds a
/// different file where one of them goes, so edits there are never replaced.
pub(in crate::ui::library) fn import_raw_into_folder(
    source: &Path,
    folder: &Path,
    picked: &mut PickedCompanions,
    steps: &JobSteps,
) -> Result<RawImportOutcome, String> {
    let original_name = source.file_name().map(OsString::from).ok_or_else(|| {
        tr_fmt(
            "{source} has no file name",
            &[("source", &source.display())],
        )
    })?;
    let stem = source
        .file_stem()
        .map(OsString::from)
        .unwrap_or_else(|| original_name.clone());
    let extension = source.extension().map(OsString::from);
    let failed = |(source, error): FailedFile| {
        tr_fmt(
            "Could not import {source} into {folder}: {error}",
            &[
                ("source", &source.display()),
                ("folder", &folder.display()),
                ("error", &error),
            ],
        )
    };
    let companions = picked.take_for(source);

    for number in 0..=10_000usize {
        let file_name = numbered_file_name(&original_name, &stem, extension.as_deref(), number);
        let destination = folder.join(file_name);

        if destination.exists() {
            if same_existing_file(source, &destination) {
                return Ok(RawImportOutcome::AlreadyPresent);
            }
            continue;
        }

        let places = imported_companion_paths(&destination, &companions.copies);
        let Some(new_companions) = companions_to_copy(&companions.files, places).map_err(failed)?
        else {
            continue;
        };
        let versions = std::iter::once(None)
            .chain(companions.copies.iter().copied().map(Some))
            .map(|copy| {
                (
                    PhotoFile::new(source, copy),
                    PhotoFile::new(&destination, copy),
                )
            })
            .collect::<Vec<_>>();
        if copy_raw_with_companions(source, &destination, &new_companions, &versions, steps)
            .map_err(failed)?
        {
            return Ok(RawImportOutcome::Imported(destination));
        }
    }

    Err(tr_fmt(
        "Could not find an unused name for {source} in {folder}",
        &[("source", &source.display()), ("folder", &folder.display())],
    ))
}

/// The `sources` still to be copied, each with its place in `destinations`.
/// One that is there already with the same contents is left out: a photo's
/// edits copied earlier, or an XMP sidecar shared with a photo imported
/// before. `None` when a place holds a different file.
fn companions_to_copy(
    sources: &[Option<PathBuf>],
    destinations: Vec<PathBuf>,
) -> Result<Option<Vec<(PathBuf, PathBuf)>>, FailedFile> {
    let mut new = Vec::new();
    for (source, destination) in sources.iter().zip(destinations) {
        let Some(source) = source else {
            continue;
        };
        if !destination.exists() {
            new.push((source.clone(), destination));
        } else if !same_contents(source, &destination).map_err(|error| (source.clone(), error))? {
            return Ok(None);
        }
    }
    Ok(Some(new))
}

/// Whether two files hold the same bytes, read a block at a time: an AI
/// denoise result can be larger than memory should hold.
fn same_contents(left: &Path, right: &Path) -> io::Result<bool> {
    let (left, right) = (fs::File::open(left)?, fs::File::open(right)?);
    if left.metadata()?.len() != right.metadata()?.len() {
        return Ok(false);
    }
    let mut left = io::BufReader::with_capacity(COMPARED_BLOCK_BYTES, left);
    let mut right = io::BufReader::with_capacity(COMPARED_BLOCK_BYTES, right);
    loop {
        let (left_block, right_block) = (left.fill_buf()?, right.fill_buf()?);
        let length = left_block.len().min(right_block.len());
        if length == 0 {
            return Ok(left_block.len() == right_block.len());
        }
        if left_block[..length] != right_block[..length] {
            return Ok(false);
        }
        left.consume(length);
        right.consume(length);
    }
}

pub(in crate::ui::library) fn same_existing_file(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

pub(in crate::ui::library) fn validate_folder_name(name: &str) -> Result<OsString, String> {
    if name.is_empty() || name.trim() != name {
        return Err(tr("Folder names cannot be empty or start/end with whitespace.").to_owned());
    }
    let path = Path::new(name);
    let mut components = path.components();
    let Some(std::path::Component::Normal(component)) = components.next() else {
        return Err(tr("Enter a single folder name, without a path.").to_owned());
    };
    if components.next().is_some() {
        return Err(tr("Enter a single folder name, without a path.").to_owned());
    }
    Ok(component.to_os_string())
}

pub(in crate::ui::library) fn canonical_library_directory(
    root: &Path,
    path: &Path,
    allow_root: bool,
) -> Result<PathBuf, String> {
    let root = fs::canonicalize(root).map_err(|error| {
        tr_fmt(
            "Could not resolve library root {root}: {error}",
            &[("root", &root.display()), ("error", &error)],
        )
    })?;
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        tr_fmt(
            "Could not inspect folder {path}: {error}",
            &[("path", &path.display()), ("error", &error)],
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(tr_fmt(
            "{path} is not a real folder",
            &[("path", &path.display())],
        ));
    }
    let resolved = fs::canonicalize(path).map_err(|error| {
        tr_fmt(
            "Could not resolve folder {path}: {error}",
            &[("path", &path.display()), ("error", &error)],
        )
    })?;
    if !resolved.starts_with(&root) {
        return Err(tr_fmt(
            "Refusing to operate outside the library root: {path}",
            &[("path", &path.display())],
        ));
    }
    if !allow_root && resolved == root {
        return Err(
            tr("The top-level library folder cannot be moved, renamed, or deleted.").to_owned(),
        );
    }
    Ok(resolved)
}

pub(in crate::ui::library) fn path_entry_exists(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    }
}

pub(in crate::ui::library) fn unique_folder_destination(
    parent: &Path,
    name: &std::ffi::OsStr,
) -> Result<PathBuf, String> {
    for number in 0..=10_000usize {
        let file_name = if number == 0 {
            OsString::from(name)
        } else {
            let mut copy_name = OsString::from(name);
            if number == 1 {
                copy_name.push(" copy");
            } else {
                copy_name.push(format!(" copy {number}"));
            }
            copy_name
        };
        let destination = parent.join(file_name);
        if !path_entry_exists(&destination) {
            return Ok(destination);
        }
    }
    Err(tr_fmt(
        "Could not find an unused folder name in {parent}",
        &[("parent", &parent.display())],
    ))
}

/// Copies the folder `source` to the new folder `destination`. Fails once
/// `steps` are cancelled; a failed copy is removed again.
fn copy_directory_create_new(
    source: &Path,
    destination: &Path,
    steps: &JobSteps,
) -> Result<(), String> {
    let source_metadata = fs::symlink_metadata(source).map_err(|error| {
        tr_fmt(
            "Could not inspect {source}: {error}",
            &[("source", &source.display()), ("error", &error)],
        )
    })?;
    if source_metadata.file_type().is_symlink() || !source_metadata.is_dir() {
        return Err(tr_fmt(
            "{source} is not a real folder",
            &[("source", &source.display())],
        ));
    }
    let source_resolved = fs::canonicalize(source).map_err(|error| {
        tr_fmt(
            "Could not resolve {source}: {error}",
            &[("source", &source.display()), ("error", &error)],
        )
    })?;
    let destination_parent = destination.parent().ok_or_else(|| {
        tr_fmt(
            "{destination} has no parent folder",
            &[("destination", &destination.display())],
        )
    })?;
    let destination_parent_resolved = fs::canonicalize(destination_parent).map_err(|error| {
        tr_fmt(
            "Could not resolve destination {destination_parent}: {error}",
            &[
                ("destination_parent", &destination_parent.display()),
                ("error", &error),
            ],
        )
    })?;
    if destination_parent_resolved.starts_with(&source_resolved) {
        return Err(
            tr("A folder cannot be copied into itself or one of its subfolders.").to_owned(),
        );
    }

    fn copy_contents(source: &Path, destination: &Path, steps: &JobSteps) -> Result<(), String> {
        for entry in fs::read_dir(source).map_err(|error| {
            tr_fmt(
                "Could not read {source}: {error}",
                &[("source", &source.display()), ("error", &error)],
            )
        })? {
            let entry = entry.map_err(|error| {
                tr_fmt(
                    "Could not read an entry in {source}: {error}",
                    &[("source", &source.display()), ("error", &error)],
                )
            })?;
            let source_path = entry.path();
            let destination_path = destination.join(entry.file_name());
            let file_type = entry.file_type().map_err(|error| {
                tr_fmt(
                    "Could not inspect {source_path}: {error}",
                    &[("source_path", &source_path.display()), ("error", &error)],
                )
            })?;
            if file_type.is_symlink() {
                return Err(tr_fmt(
                    "Refusing to follow symbolic link {source_path} while copying a folder",
                    &[("source_path", &source_path.display())],
                ));
            }
            if file_type.is_dir() {
                fs::create_dir(&destination_path).map_err(|error| {
                    tr_fmt(
                        "Could not create {destination_path}: {error}",
                        &[
                            ("destination_path", &destination_path.display()),
                            ("error", &error),
                        ],
                    )
                })?;
                copy_contents(&source_path, &destination_path, steps)?;
                if let Err(error) =
                    calibraw_core::file_ops::sync_parent_directory(&destination_path)
                {
                    log::warn!(
                        "could not sync copied folder {}: {error}",
                        destination_path.display()
                    );
                }
            } else if file_type.is_file() {
                copy_file_create_new(&source_path, &destination_path, steps).map_err(|error| {
                    tr_fmt(
                        "Could not copy {source_path}: {error}",
                        &[("source_path", &source_path.display()), ("error", &error)],
                    )
                })?;
            } else {
                return Err(tr_fmt(
                    "Refusing to copy special filesystem entry {source_path}",
                    &[("source_path", &source_path.display())],
                ));
            }
        }
        Ok(())
    }

    fs::create_dir(destination).map_err(|error| {
        tr_fmt(
            "Could not create {destination}: {error}",
            &[("destination", &destination.display()), ("error", &error)],
        )
    })?;
    if let Err(error) = copy_contents(source, destination, steps) {
        if let Err(cleanup_error) = fs::remove_dir_all(destination) {
            return Err(tr_fmt(
                "{error} Cleanup of incomplete folder {destination} also failed: {cleanup_error}",
                &[
                    ("error", &error),
                    ("destination", &destination.display()),
                    ("cleanup_error", &cleanup_error),
                ],
            ));
        }
        return Err(error);
    }
    if let Err(error) = calibraw_core::file_ops::sync_parent_directory(destination_parent) {
        log::warn!(
            "could not sync folder {} after copying {}: {error}",
            destination_parent.display(),
            destination.display()
        );
    }
    Ok(())
}

pub(in crate::ui::library) fn import_folder_into_library(
    source: &Path,
    folder: &Path,
    steps: &JobSteps,
) -> Result<PathBuf, String> {
    let source_name = source.file_name().ok_or_else(|| {
        tr_fmt(
            "{source} has no folder name",
            &[("source", &source.display())],
        )
    })?;
    let destination = unique_folder_destination(folder, source_name)?;
    copy_directory_create_new(source, &destination, steps).map_err(|error| {
        tr_fmt(
            "Could not import folder {source} into {folder}: {error}",
            &[
                ("source", &source.display()),
                ("folder", &folder.display()),
                ("error", &error),
            ],
        )
    })?;
    Ok(destination)
}

pub(in crate::ui::library) fn folder_operation_progress_status(
    operation: &LibraryFolderOperation,
) -> String {
    match operation {
        LibraryFolderOperation::Create { parent, .. } => tr_fmt(
            "Creating a folder in {parent}…",
            &[("parent", &parent.display())],
        ),
        LibraryFolderOperation::Copy { source, .. } => {
            tr_fmt("Copying folder {source}…", &[("source", &source.display())])
        }
        LibraryFolderOperation::Move { source, .. } => {
            tr_fmt("Moving folder {source}…", &[("source", &source.display())])
        }
        LibraryFolderOperation::Delete { target, .. } => tr_fmt(
            "Deleting folder {target}…",
            &[("target", &target.display())],
        ),
    }
}

/// The name of `operation` in the toolbar.
pub(in crate::ui::library) fn folder_operation_title(
    operation: &LibraryFolderOperation,
) -> &'static str {
    match operation {
        LibraryFolderOperation::Create { .. } => tr("New folder"),
        LibraryFolderOperation::Copy { .. } => tr("Copy Folder"),
        LibraryFolderOperation::Move { .. } => tr("Move folder"),
        LibraryFolderOperation::Delete { .. } => tr("Delete Folder"),
    }
}

/// Does `operation`. Once `steps` are cancelled, a copy is undone and a
/// delete keeps the files it has not reached; creating and moving a folder is
/// one step.
pub(in crate::ui::library) fn run_folder_operation(
    operation: LibraryFolderOperation,
    steps: &JobSteps,
) -> Result<LibraryFolderOperationResult, String> {
    match operation {
        LibraryFolderOperation::Create { root, parent, name } => {
            canonical_library_directory(&root, &parent, true)?;
            let name = validate_folder_name(&name)?;
            let destination = parent.join(name);
            fs::create_dir(&destination).map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    tr_fmt(
                        "A folder named {destination} already exists.",
                        &[("destination", &destination.display())],
                    )
                } else {
                    tr_fmt(
                        "Could not create folder {destination}: {error}",
                        &[("destination", &destination.display()), ("error", &error)],
                    )
                }
            })?;
            if let Err(error) = calibraw_core::file_ops::sync_parent_directory(&parent) {
                log::warn!("could not sync folder {}: {error}", parent.display());
            }
            Ok(LibraryFolderOperationResult::Created(destination))
        }
        LibraryFolderOperation::Copy {
            root,
            source,
            destination_parent,
        } => {
            canonical_library_directory(&root, &source, false)?;
            canonical_library_directory(&root, &destination_parent, true)?;
            let name = source.file_name().ok_or_else(|| {
                tr_fmt(
                    "{source} has no folder name",
                    &[("source", &source.display())],
                )
            })?;
            let destination = unique_folder_destination(&destination_parent, name)?;
            copy_directory_create_new(&source, &destination, steps)?;
            Ok(LibraryFolderOperationResult::Copied {
                source,
                destination,
            })
        }
        LibraryFolderOperation::Move {
            root,
            source,
            destination_parent,
            new_name,
        } => {
            let source_resolved = canonical_library_directory(&root, &source, false)?;
            let destination_parent_resolved =
                canonical_library_directory(&root, &destination_parent, true)?;
            if destination_parent_resolved.starts_with(&source_resolved) {
                return Err(
                    tr("A folder cannot be moved into itself or one of its subfolders.").to_owned(),
                );
            }
            let name = match new_name {
                Some(name) => validate_folder_name(&name)?,
                None => source.file_name().map(OsString::from).ok_or_else(|| {
                    tr_fmt(
                        "{source} has no folder name",
                        &[("source", &source.display())],
                    )
                })?,
            };
            let destination = destination_parent.join(name);
            if destination == source {
                return Err(tr("The folder is already in that location.").to_owned());
            }
            if path_entry_exists(&destination) {
                return Err(tr_fmt(
                    "A folder named {destination} already exists; nothing was overwritten.",
                    &[("destination", &destination.display())],
                ));
            }
            fs::rename(&source, &destination).map_err(|error| {
                tr_fmt(
                    "Could not move {source} to {destination}: {error}",
                    &[
                        ("source", &source.display()),
                        ("destination", &destination.display()),
                        ("error", &error),
                    ],
                )
            })?;
            if let Some(parent) = source.parent() {
                if let Err(error) = calibraw_core::file_ops::sync_parent_directory(parent) {
                    log::warn!("could not sync source folder {}: {error}", parent.display());
                }
            }
            if let Err(error) = calibraw_core::file_ops::sync_parent_directory(&destination_parent)
            {
                log::warn!(
                    "could not sync destination folder {}: {error}",
                    destination_parent.display()
                );
            }
            Ok(LibraryFolderOperationResult::Moved {
                source,
                destination,
            })
        }
        LibraryFolderOperation::Delete { root, target } => {
            canonical_library_directory(&root, &target, false)?;
            let deleted = remove_directory(&target, steps).map_err(|error| {
                tr_fmt(
                    "Could not delete folder {target}: {error}",
                    &[("target", &target.display()), ("error", &error)],
                )
            })?;
            if !deleted {
                return Err(tr_fmt(
                    "Stopped deleting folder {target}. What is left of it stays.",
                    &[("target", &target.display())],
                ));
            }
            if let Some(parent) = target.parent() {
                if let Err(error) = calibraw_core::file_ops::sync_parent_directory(parent) {
                    log::warn!(
                        "could not sync folder {} after deletion: {error}",
                        parent.display()
                    );
                }
            }
            Ok(LibraryFolderOperationResult::Deleted(target))
        }
    }
}

/// Deletes `folder` and everything inside it, without following symbolic
/// links. Returns `false` once `steps` are cancelled, keeping what it has not
/// reached.
fn remove_directory(folder: &Path, steps: &JobSteps) -> io::Result<bool> {
    for entry in fs::read_dir(folder)? {
        if steps.cancelled() {
            return Ok(false);
        }
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if !remove_directory(&path, steps)? {
                return Ok(false);
            }
        } else if let Err(error) = fs::remove_file(&path) {
            // Windows removes a link to a folder as a folder.
            if !file_type.is_symlink() || fs::remove_dir(&path).is_err() {
                return Err(error);
            }
        }
    }
    fs::remove_dir(folder)?;
    Ok(true)
}

pub(in crate::ui::library) fn raw_import_status(result: &RawImportResult) -> String {
    let mut parts = Vec::new();
    if !result.imported.is_empty() {
        let count = result.imported.len();
        parts.push(if count == 1 {
            tr_fmt("Imported {count} photo", &[("count", &count)])
        } else {
            tr_fmt("Imported {count} photos", &[("count", &count)])
        });
    }
    if !result.imported_folders.is_empty() {
        let count = result.imported_folders.len();
        parts.push(if count == 1 {
            tr_fmt("Imported {count} folder", &[("count", &count)])
        } else {
            tr_fmt("Imported {count} folders", &[("count", &count)])
        });
    }
    if result.already_present > 0 {
        parts.push(tr_fmt(
            "{already_present} already in this folder",
            &[("already_present", &result.already_present)],
        ));
    }
    if result.ignored > 0 {
        let count = result.ignored;
        parts.push(if count == 1 {
            tr_fmt(
                "ignored {count} unsupported or inaccessible item",
                &[("count", &count)],
            )
        } else {
            tr_fmt(
                "ignored {count} unsupported or inaccessible items",
                &[("count", &count)],
            )
        });
    }
    if result.without_photo > 0 {
        let count = result.without_photo;
        parts.push(if count == 1 {
            tr_fmt(
                "skipped {count} sidecar whose photo was not selected",
                &[("count", &count)],
            )
        } else {
            tr_fmt(
                "skipped {count} sidecars whose photos were not selected",
                &[("count", &count)],
            )
        });
    }
    if !result.failures.is_empty() {
        parts.push(tr_fmt(
            "{count} failed",
            &[("count", &result.failures.len())],
        ));
        parts.push(result.failures.join(" · "));
    }
    if result.cancelled {
        parts.push(tr("Cancelled").to_owned());
    }
    if parts.is_empty() {
        tr("No RAW files or folders were imported.").to_owned()
    } else {
        format!("{}.", parts.join("; "))
    }
}
