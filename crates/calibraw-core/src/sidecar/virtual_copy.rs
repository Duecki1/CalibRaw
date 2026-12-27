//! Virtual copies: further edits of one photo file.
//!
//! A photo's own edits are in `<photo>.calibraw`. Those of a virtual copy are
//! an ordinary sidecar beside it, `<photo>.vc<number>.calibraw`, and the
//! copy's derived files are named the same way. The copy exists as long as
//! that sidecar does; it has its own review, while XMP describes the photo
//! file and so belongs to the photo's own edits only.
//!
//! [`PhotoFile`] and [`LibraryPhoto`] say whose edits a function reads or
//! writes. Functions about the photo file itself take its path or URI.

use super::*;
use std::ffi::OsStr;
use std::num::NonZeroU16;

/// Between a photo's name and the number of a virtual copy, in the names of
/// the copy's files.
const COPY_MARKER: &str = ".vc";

/// A virtual copy, by its number among those of its photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VirtualCopy(NonZeroU16);

impl VirtualCopy {
    /// `None` for 0, which stands for the photo's own edits where a plain
    /// number is passed on, as to Android's Java code.
    pub const fn numbered(number: u16) -> Option<Self> {
        match NonZeroU16::new(number) {
            Some(number) => Some(Self(number)),
            None => None,
        }
    }

    pub const fn number(self) -> u16 {
        self.0.get()
    }

    /// The copy to add to a photo that has the copies `existing`: the one
    /// after the last, so a photo's copies stay in the order they were made.
    /// `None` when the numbers are used up.
    pub fn after(existing: impl IntoIterator<Item = Self>) -> Option<Self> {
        let last = existing.into_iter().map(Self::number).max().unwrap_or(0);
        last.checked_add(1).and_then(Self::numbered)
    }

    /// Splits the name of a virtual copy's sidecar into its photo's name, as
    /// encoded bytes, and the copy. `None` for every other file.
    pub fn split_sidecar_name(name: &OsStr) -> Option<(&[u8], Self)> {
        let name = name.as_encoded_bytes();
        Self::split_marker(name.strip_suffix(SIDECAR_SUFFIX.as_bytes())?)
    }

    /// Splits `<photo>.vc<number>` into its two parts.
    fn split_marker(name: &[u8]) -> Option<(&[u8], Self)> {
        let digits = name
            .iter()
            .rev()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        let (photo, number) = name.split_at(name.len() - digits);
        let photo = photo.strip_suffix(COPY_MARKER.as_bytes())?;
        // One number has one name, so no two files are the same copy.
        if photo.is_empty() || number.first() == Some(&b'0') {
            return None;
        }
        let number = std::str::from_utf8(number).ok()?.parse().ok()?;
        Some((photo, Self::numbered(number)?))
    }
}

/// `name`, a sidecar's without its suffix, without the marker of a virtual
/// copy.
pub(super) fn without_copy_marker(name: &str) -> &str {
    // The marker is ASCII, so the photo's name ends where a character does.
    VirtualCopy::split_marker(name.as_bytes()).map_or(name, |(photo, _)| &name[..photo.len()])
}

/// What `suffix`, a file's of a photo's own edits such as `.calibraw`, is for
/// `copy`: `.vc2.calibraw`, or `suffix` itself for the photo's own edits.
pub fn version_suffix(copy: Option<VirtualCopy>, suffix: &str) -> String {
    match copy {
        Some(copy) => format!("{COPY_MARKER}{}{suffix}", copy.number()),
        None => suffix.to_owned(),
    }
}

/// One set of edits of a photo in a folder: its own, or a virtual copy's.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PhotoFile {
    path: PathBuf,
    copy: Option<VirtualCopy>,
}

impl PhotoFile {
    pub fn new(path: impl Into<PathBuf>, copy: Option<VirtualCopy>) -> Self {
        Self {
            path: path.into(),
            copy,
        }
    }

    /// The photo at `path` with its own edits.
    pub fn original(path: impl Into<PathBuf>) -> Self {
        Self::new(path, None)
    }

    /// The photo file, which all its virtual copies share.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The virtual copy, or `None` for the photo's own edits.
    pub const fn copy(&self) -> Option<VirtualCopy> {
        self.copy
    }

    /// The files beside the photo that belong to these edits, whether they
    /// exist or not: the sidecar first, then what was made for the edits.
    pub fn edit_files(&self) -> [PathBuf; 3] {
        VERSION_SUFFIXES.map(|suffix| self.path_beside(suffix))
    }

    /// The file beside the photo that these edits keep under `suffix`.
    pub(super) fn path_beside(&self, suffix: &str) -> PathBuf {
        path_beside_raw(&self.path, &version_suffix(self.copy, suffix))
    }
}

/// One set of edits of a photo in Android's media library: its own, or a
/// virtual copy's.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LibraryPhoto {
    pub raw_uri: String,
    /// The photo's file name, which all its virtual copies share.
    pub display_name: String,
    pub copy: Option<VirtualCopy>,
}

/// The virtual copies of the photo at `raw_path`, in order, read from its
/// folder's listing.
pub fn virtual_copies(raw_path: &Path) -> std::io::Result<Vec<VirtualCopy>> {
    let (Some(folder), Some(photo_name)) = (raw_path.parent(), raw_path.file_name()) else {
        return Ok(Vec::new());
    };
    // A bare file name has an empty parent, the current folder.
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    let mut copies = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let name = entry?.file_name();
        if let Some((photo, copy)) = VirtualCopy::split_sidecar_name(&name) {
            if photo == photo_name.as_encoded_bytes() {
                copies.push(copy);
            }
        }
    }
    copies.sort_unstable();
    Ok(copies)
}

/// Every version of the photo at `raw_path`: its own edits, then its virtual
/// copies in order.
pub fn photo_versions(raw_path: &Path) -> std::io::Result<Vec<PhotoFile>> {
    let copies = virtual_copies(raw_path)?.into_iter().map(Some);
    Ok(std::iter::once(None)
        .chain(copies)
        .map(|copy| PhotoFile::new(raw_path, copy))
        .collect())
}

/// Every file that belongs to the photo at `raw_path` and goes where it goes,
/// whether it exists or not: those of all its versions and its XMP.
pub fn raw_companion_paths(raw_path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut paths = photo_versions(raw_path)?
        .iter()
        .flat_map(PhotoFile::edit_files)
        .collect::<Vec<_>>();
    paths.push(xmp_sidecar_path_for_raw(raw_path));
    Ok(paths)
}

/// Gives the photo of `source` another virtual copy, which starts with the
/// edits, review and derived files of `source`.
pub fn create_virtual_copy(source: &PhotoFile) -> Result<PhotoFile, SidecarError> {
    let _guard = lock_sidecar_saves();
    let copy = VirtualCopy::after(virtual_copies(source.path())?)
        .ok_or_else(|| SidecarError::Invalid("the photo has too many virtual copies".to_owned()))?;
    let destination = PhotoFile::new(source.path(), Some(copy));
    let sidecar = sidecar_with_review(source, load_photo_review(source)?, None)?;
    let result = copy_derived_files(source, &destination)
        // Last: the copy exists once its sidecar does.
        .and_then(|()| atomic_write(&sidecar_path_for_raw(&destination), &sidecar));
    if let Err(error) = result {
        if let Err(cleanup) = remove_desktop_edits(&destination) {
            log::warn!("could not remove an unfinished virtual copy: {cleanup}");
        }
        return Err(error);
    }
    if let Err(error) = copy_developed_thumbnail_cache(source, &destination) {
        log::warn!(
            "could not copy the developed thumbnail of {}: {error}",
            source.path().display()
        );
    }
    Ok(destination)
}

/// Copies the derived files `source` has to those of `destination`.
fn copy_derived_files(source: &PhotoFile, destination: &PhotoFile) -> Result<(), SidecarError> {
    for suffix in [AI_DENOISE_SUFFIX, PEOPLE_ANALYSIS_SUFFIX] {
        match std::fs::copy(source.path_beside(suffix), destination.path_beside(suffix)) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
