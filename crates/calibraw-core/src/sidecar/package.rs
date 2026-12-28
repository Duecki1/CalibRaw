//! Edit packages: one photo's edit as a single `.calibraw-edit` file that can
//! be saved anywhere and applied on another device, or after the photo moved.
//!
//! A package is a ZIP archive (PKWARE APPNOTE.TXT, read and written by the
//! `zip` crate) holding:
//!
//! - `manifest.json`: the format, its version, the photo the edit was made
//!   for (name, and size in bytes when known), the member names of the
//!   sidecar and the resources, and the resources the exporting device
//!   lacked;
//! - `edit.calibraw`: the sidecar exactly as a save writes it, which can be
//!   renamed `<photo name>.calibraw` and dropped beside the photo. The name
//!   is fixed because a photo name may be longer, or hold characters, that
//!   member names may not; readers take it from the manifest;
//! - `luts/<id>.cube`: the edit's LUT as the library holds it;
//! - `fonts/<hash>.ttf` or `.otf`: every imported font a Text block names.
//!
//! Every member is deflated. Readers ignore manifest keys and members they do
//! not know, so a later version can add optional parts (such as companions)
//! without changing `version`; a `version` above [`PACKAGE_VERSION`] is
//! refused. A package is untrusted input: member names come from the manifest
//! and must be relative without `..`, each member is read up to its kind's
//! size limit and all of them together up to [`MAX_PACKAGE_READ_BYTES`], and
//! a LUT or font must have the id it is listed under, which is the hash of
//! its bytes.
//!
//! The camera profile is named in the sidecar only, and the companions
//! beside a photo (AI denoise, people analysis) are not carried: they can be
//! made again. Neither are the photo's snapshots: a package is one edit, and
//! importing it keeps the snapshots of the photo it is applied to, also when
//! it is a bare sidecar that has some.

use super::conflict::photo_name_of_sidecar;
use super::{
    decode, encode_with_review_and_editing_time, EditFingerprint, EditState, LoadedSidecar,
    PhotoReview, SidecarError, Snapshots, MAX_SIDECAR_BYTES,
};
use crate::luts::{LutId, LutLibraryError, LutStore, MAX_CUBE_FILE_BYTES};
use crate::pipeline::graphics::fonts::{
    import_font, imported_font_bytes, imported_font_id, is_imported_font, MAX_FONT_ID_BYTES,
};
use crate::pipeline::graphics::{FontId, MAX_FONT_FILE_BYTES};
use crate::pipeline::MaskStack;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;
use zip::read::ZipArchive;
use zip::write::{SimpleFileOptions, ZipWriter};
use zip::CompressionMethod;

/// The file name suffix of an edit package.
pub const EDIT_PACKAGE_SUFFIX: &str = ".calibraw-edit";
const PACKAGE_FORMAT: &str = "CalibRaw edit package";
/// Bump for every change a reader of an older version would misread.
const PACKAGE_VERSION: u32 = 1;
const MANIFEST_NAME: &str = "manifest.json";
const SIDECAR_MEMBER: &str = "edit.calibraw";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
/// The most imported fonts a package carries or lists as missing.
pub const MAX_PACKAGE_FONTS: usize = 8;
/// The largest package read: every member at its limit. Android's copy is
/// `StagedFileImporter.EDIT` (673 MiB there); change both together.
pub const MAX_EDIT_PACKAGE_BYTES: u64 = MAX_SIDECAR_BYTES
    + MAX_CUBE_FILE_BYTES
    + MAX_PACKAGE_FONTS as u64 * MAX_FONT_FILE_BYTES
    + MAX_MANIFEST_BYTES;
/// The most bytes a package's members hold together, uncompressed, which a
/// read keeps in memory at once. Deflate expands up to about 1032:1 (zlib
/// technical details, <https://zlib.net/zlib_tech.html>), so a small file
/// could otherwise fill every member's limit at once. It is the largest
/// sidecar this device reads (128 MiB on Android), so an import never holds
/// more than loading a sidecar already may.
const MAX_PACKAGE_READ_BYTES: u64 = MAX_SIDECAR_BYTES;
/// The longest photo name, member name or LUT name a manifest may hold;
/// 255 bytes is the longest file name of common file systems.
const MAX_NAME_BYTES: usize = 255;
/// The first bytes of a ZIP archive's local file header (APPNOTE.TXT 4.3.7).
const ZIP_MAGIC: &[u8; 4] = b"PK\x03\x04";

/// The photo an edit was made for.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PackagePhoto {
    /// Its file name, without folders.
    pub name: String,
    /// Its size in bytes; `None` where the exporting device did not know it.
    pub bytes: Option<u64>,
}

impl PackagePhoto {
    /// Whether this is the photo named `name` of `bytes` bytes: the names
    /// are equal and, where both sizes are known and not zero, the sizes too.
    pub fn matches(&self, name: &str, bytes: Option<u64>) -> bool {
        let known = |bytes: Option<u64>| bytes.filter(|bytes| *bytes != 0);
        self.name == name
            && match (known(self.bytes), known(bytes)) {
                (Some(left), Some(right)) => left == right,
                _ => true,
            }
    }
}

/// A LUT a package names.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PackageLutRef {
    pub id: LutId,
    pub name: String,
}

/// The resources the edit uses that the exporting device lacked, so the
/// package does not carry them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct PackageMissing {
    #[serde(default)]
    pub luts: Vec<PackageLutRef>,
    #[serde(default)]
    pub fonts: Vec<FontId>,
}

impl PackageMissing {
    pub fn is_empty(&self) -> bool {
        self.luts.is_empty() && self.fonts.is_empty()
    }
}

/// A LUT carried in a package.
#[derive(Clone, Debug)]
pub struct PackageLutFile {
    pub id: LutId,
    /// Its library name where the edit was made.
    pub name: String,
    /// The `.cube` file.
    pub bytes: Vec<u8>,
}

/// An imported font carried in a package.
#[derive(Clone, Debug)]
pub struct PackageFontFile {
    pub id: FontId,
    /// The TrueType or OpenType file, shared with the font library once it
    /// is imported or when it came from there.
    pub bytes: Arc<[u8]>,
}

#[derive(Deserialize)]
struct ManifestHeader {
    format: String,
    version: u32,
}

#[derive(Deserialize, Serialize)]
struct Manifest {
    format: String,
    version: u32,
    photo: PackagePhoto,
    sidecar: String,
    #[serde(default)]
    luts: Vec<ManifestLut>,
    #[serde(default)]
    fonts: Vec<ManifestFont>,
    #[serde(default)]
    missing: PackageMissing,
}

#[derive(Deserialize, Serialize)]
struct ManifestLut {
    id: LutId,
    name: String,
    file: String,
}

#[derive(Deserialize, Serialize)]
struct ManifestFont {
    id: FontId,
    file: String,
}

/// One photo's edit with the resources it needs from outside its sidecar.
#[derive(Clone, Debug)]
pub struct EditPackage {
    photo: PackagePhoto,
    /// The sidecar as saved, which a receiver of the photo can write beside
    /// it unchanged.
    sidecar_bytes: Vec<u8>,
    /// `sidecar_bytes` decoded, migrated to the current layout.
    sidecar: LoadedSidecar,
    luts: Vec<PackageLutFile>,
    fonts: Vec<PackageFontFile>,
    missing: PackageMissing,
}

#[derive(Debug)]
pub enum PackageError {
    Io(std::io::Error),
    Zip(String),
    Invalid(String),
    /// Made by a newer CalibRaw.
    Unsupported(String),
    Sidecar(SidecarError),
    /// The package, one of its members or all of them together exceed
    /// their size limit; the bytes they need.
    TooLarge(u64),
}

impl fmt::Display for PackageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Zip(message) | Self::Invalid(message) | Self::Unsupported(message) => {
                formatter.write_str(message)
            }
            Self::Sidecar(error) => write!(formatter, "{error}"),
            Self::TooLarge(bytes) => write!(
                formatter,
                "the edit file needs {bytes} bytes, more than its safety limit"
            ),
        }
    }
}

impl std::error::Error for PackageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Sidecar(error) => Some(error),
            Self::Zip(_) | Self::Invalid(_) | Self::Unsupported(_) | Self::TooLarge(_) => None,
        }
    }
}

impl From<std::io::Error> for PackageError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<SidecarError> for PackageError {
    fn from(error: SidecarError) -> Self {
        Self::Sidecar(error)
    }
}

impl From<zip::result::ZipError> for PackageError {
    fn from(error: zip::result::ZipError) -> Self {
        Self::Zip(format!("not a readable edit file: {error}"))
    }
}

fn invalid<T>(message: impl Into<String>) -> Result<T, PackageError> {
    Err(PackageError::Invalid(message.into()))
}

impl EditPackage {
    /// The package of `edits` for `photo`, with the photo's review, editing
    /// time and start as a save records them. The LUT comes from `luts`, the
    /// imported fonts from those this device loaded; one it lacks is listed
    /// as missing instead.
    pub fn new(
        photo: PackagePhoto,
        edits: EditState,
        review: PhotoReview,
        editing_time_ms: u64,
        start: EditFingerprint,
        luts: Option<&LutStore>,
    ) -> Result<Self, PackageError> {
        check_file_name(&photo.name, "photo name")?;
        let mut missing = PackageMissing::default();
        let mut lut_files = Vec::new();
        if let Some(look) = &edits.look_lut {
            match luts.map(|store| store.cube_bytes(look.id)) {
                Some(Ok(bytes)) => lut_files.push(PackageLutFile {
                    id: look.id,
                    name: look.name.clone(),
                    bytes,
                }),
                Some(Err(LutLibraryError::NotFound(_))) | None => {
                    missing.luts.push(PackageLutRef {
                        id: look.id,
                        name: look.name.clone(),
                    })
                }
                Some(Err(error)) => {
                    return Err(PackageError::Io(std::io::Error::other(format!(
                        "could not read the LUT “{}”: {error}",
                        look.name
                    ))))
                }
            }
        }
        let font_ids = imported_fonts(&edits.masks);
        if font_ids.len() > MAX_PACKAGE_FONTS {
            return invalid(format!(
                "the edit sets text in {} imported fonts; an edit file holds up to {MAX_PACKAGE_FONTS}",
                font_ids.len()
            ));
        }
        let mut font_files = Vec::new();
        for id in font_ids {
            match imported_font_bytes(&id) {
                Some(bytes) => font_files.push(PackageFontFile { id, bytes }),
                None => missing.fonts.push(id),
            }
        }
        // Encoding moves the edits; the sidecar is read back once, as an
        // import reads it.
        let sidecar_bytes = encode_with_review_and_editing_time(
            edits,
            review,
            editing_time_ms,
            start,
            Snapshots::default(),
        )?
        .bytes;
        // A package this device could not read again is refused here.
        let total = sidecar_bytes.len() as u64
            + lut_files
                .iter()
                .map(|lut| lut.bytes.len() as u64)
                .sum::<u64>()
            + font_files
                .iter()
                .map(|font| font.bytes.len() as u64)
                .sum::<u64>();
        if total > MAX_PACKAGE_READ_BYTES {
            return Err(PackageError::TooLarge(total));
        }
        let sidecar = decode(&sidecar_bytes)?;
        Ok(Self {
            photo,
            sidecar_bytes,
            sidecar,
            luts: lut_files,
            fonts: font_files,
            missing,
        })
    }

    pub fn photo(&self) -> &PackagePhoto {
        &self.photo
    }

    /// The sidecar bytes as saved.
    pub fn sidecar_bytes(&self) -> &[u8] {
        &self.sidecar_bytes
    }

    pub fn sidecar(&self) -> &LoadedSidecar {
        &self.sidecar
    }

    /// The decoded sidecar, for applying the edit.
    pub fn into_sidecar(self) -> LoadedSidecar {
        self.sidecar
    }

    pub fn luts(&self) -> &[PackageLutFile] {
        &self.luts
    }

    pub fn fonts(&self) -> &[PackageFontFile] {
        &self.fonts
    }

    pub fn missing(&self) -> &PackageMissing {
        &self.missing
    }

    /// Writes the package as a ZIP archive.
    pub fn write(&self, writer: impl Write + Seek) -> Result<(), PackageError> {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let manifest = Manifest {
            format: PACKAGE_FORMAT.to_owned(),
            version: PACKAGE_VERSION,
            photo: self.photo.clone(),
            sidecar: SIDECAR_MEMBER.to_owned(),
            luts: self
                .luts
                .iter()
                .map(|lut| ManifestLut {
                    id: lut.id,
                    name: lut.name.clone(),
                    file: lut_member(lut.id),
                })
                .collect(),
            fonts: self
                .fonts
                .iter()
                .map(|font| ManifestFont {
                    id: font.id.clone(),
                    file: font_member(font),
                })
                .collect(),
            missing: self.missing.clone(),
        };
        let manifest = serde_json::to_vec_pretty(&manifest)
            .map_err(|error| PackageError::Invalid(format!("could not write manifest: {error}")))?;
        let mut zip = ZipWriter::new(writer);
        let member = |zip: &mut ZipWriter<_>, name: String, bytes: &[u8]| {
            zip.start_file(name, options)?;
            zip.write_all(bytes).map_err(PackageError::Io)
        };
        member(&mut zip, MANIFEST_NAME.to_owned(), &manifest)?;
        member(&mut zip, SIDECAR_MEMBER.to_owned(), &self.sidecar_bytes)?;
        for lut in &self.luts {
            member(&mut zip, lut_member(lut.id), &lut.bytes)?;
        }
        for font in &self.fonts {
            member(&mut zip, font_member(font), &font.bytes)?;
        }
        zip.finish()?;
        Ok(())
    }

    /// Reads a package, checking it as untrusted input.
    pub fn read(reader: impl Read + Seek) -> Result<Self, PackageError> {
        let mut archive = ZipArchive::new(reader)?;
        let mut budget = ReadBudget::default();
        let manifest = read_member(&mut archive, MANIFEST_NAME, MAX_MANIFEST_BYTES, &mut budget)
            .map_err(|error| match error {
                PackageError::Zip(_) => {
                    PackageError::Invalid("not a CalibRaw edit file: it has no manifest".to_owned())
                }
                error => error,
            })?;
        let header: ManifestHeader = serde_json::from_slice(&manifest)
            .map_err(|error| PackageError::Invalid(format!("invalid manifest: {error}")))?;
        if header.format != PACKAGE_FORMAT {
            return invalid("not a CalibRaw edit file");
        }
        if header.version > PACKAGE_VERSION {
            return Err(PackageError::Unsupported(format!(
                "the edit file was made by a newer CalibRaw (version {}; this one reads up to {PACKAGE_VERSION})",
                header.version
            )));
        }
        if header.version == 0 {
            return invalid("the edit file has no valid version");
        }
        let manifest: Manifest = serde_json::from_slice(&manifest)
            .map_err(|error| PackageError::Invalid(format!("invalid manifest: {error}")))?;
        check_file_name(&manifest.photo.name, "photo name")?;
        if manifest.luts.len() + manifest.missing.luts.len() > 1 {
            return invalid("the edit file names more than one LUT");
        }
        if manifest.fonts.len() + manifest.missing.fonts.len() > MAX_PACKAGE_FONTS {
            return invalid(format!(
                "the edit file names more than {MAX_PACKAGE_FONTS} fonts"
            ));
        }
        for lut in manifest
            .luts
            .iter()
            .map(|lut| &lut.name)
            .chain(manifest.missing.luts.iter().map(|lut| &lut.name))
        {
            if lut.len() > MAX_NAME_BYTES {
                return invalid("the edit file names a LUT with too long a name");
            }
        }
        for font in manifest
            .fonts
            .iter()
            .map(|font| &font.id)
            .chain(&manifest.missing.fonts)
        {
            check_font_id(font)?;
        }
        let sidecar_bytes = read_member(
            &mut archive,
            &manifest.sidecar,
            MAX_SIDECAR_BYTES,
            &mut budget,
        )?;
        let sidecar = decode(&sidecar_bytes)?;
        let mut luts = Vec::with_capacity(manifest.luts.len());
        for lut in manifest.luts {
            let bytes = read_member(&mut archive, &lut.file, MAX_CUBE_FILE_BYTES, &mut budget)?;
            if LutId::of_bytes(&bytes) != lut.id {
                return invalid(format!(
                    "the LUT “{}” in the edit file is not the LUT {} it is listed as",
                    lut.name, lut.id
                ));
            }
            luts.push(PackageLutFile {
                id: lut.id,
                name: lut.name,
                bytes,
            });
        }
        let mut fonts = Vec::with_capacity(manifest.fonts.len());
        for font in manifest.fonts {
            let bytes = read_member(&mut archive, &font.file, MAX_FONT_FILE_BYTES, &mut budget)?;
            // Checked before `install_fonts` writes anything into the font
            // library.
            if imported_font_id(&bytes) != font.id {
                return invalid(format!(
                    "a font in the edit file is not the font {} it is listed as",
                    font.id
                ));
            }
            fonts.push(PackageFontFile {
                id: font.id,
                bytes: Arc::from(bytes),
            });
        }
        Ok(Self {
            photo: manifest.photo,
            sidecar_bytes,
            sidecar,
            luts,
            fonts,
            missing: manifest.missing,
        })
    }

    /// Reads the package at `path`. A bare sidecar (a file that is not a ZIP
    /// archive) is read as a package of the sidecar alone, made for the
    /// photo its name names ([`photo_name_of_sidecar`]).
    pub fn read_path(path: &Path) -> Result<Self, PackageError> {
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self::read_path_as(path, &file_name)
    }

    /// [`Self::read_path`] for a file whose original name is `file_name`,
    /// such as a copy a platform picker staged under another name.
    pub fn read_path_as(path: &Path, file_name: &str) -> Result<Self, PackageError> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        if length > MAX_EDIT_PACKAGE_BYTES {
            return Err(PackageError::TooLarge(length));
        }
        let mut magic = [0u8; 4];
        let is_zip = match file.read_exact(&mut magic) {
            Ok(()) => &magic == ZIP_MAGIC,
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => false,
            Err(error) => return Err(error.into()),
        };
        if is_zip {
            file.rewind()?;
            return Self::read(std::io::BufReader::new(file));
        }
        drop(file);
        let sidecar_bytes = super::read_bounded(path)?;
        let sidecar = decode(&sidecar_bytes)?;
        let name = photo_name_of_sidecar(file_name).to_owned();
        Ok(Self {
            photo: PackagePhoto { name, bytes: None },
            sidecar_bytes,
            sidecar,
            luts: Vec::new(),
            fonts: Vec::new(),
            missing: PackageMissing::default(),
        })
    }

    /// Imports the package's fonts into `folder` and offers them; returns a
    /// warning for each that could not be. Each font's id was checked when
    /// the package was read or made.
    pub fn install_fonts(&self, folder: &Path) -> Vec<String> {
        self.fonts
            .iter()
            // The library shares the package's bytes rather than copying them.
            .filter_map(|font| {
                import_font(folder, Arc::clone(&font.bytes))
                    .err()
                    .map(|error| format!("{}: {error}", font.id))
            })
            .collect()
    }
}

/// The imported fonts the Text blocks of `masks` name, each once, in the
/// order they appear: global effects, then each mask's.
fn imported_fonts(masks: &MaskStack) -> Vec<FontId> {
    let settings = masks
        .global_effects
        .iter()
        .map(|component| &component.settings)
        .chain(masks.masks.iter().flat_map(|mask| {
            std::iter::once(&mask.effect_settings).chain(
                mask.effect_components
                    .iter()
                    .map(|component| &component.settings),
            )
        }));
    let mut ids: Vec<FontId> = Vec::new();
    for settings in settings {
        for block in settings.text.blocks.as_slice() {
            if is_imported_font(&block.font) && !ids.contains(&block.font) {
                ids.push(block.font.clone());
            }
        }
    }
    ids
}

fn lut_member(id: LutId) -> String {
    format!("luts/{id}.cube")
}

/// `fonts/<hash>.otf` for a CFF-flavoured OpenType font (its sfnt version is
/// `OTTO`, OpenType 1.9 "Organization of an OpenType Font"), else `.ttf`, as
/// `fonts::import_font` names its files.
fn font_member(font: &PackageFontFile) -> String {
    let extension = if font.bytes.starts_with(b"OTTO") {
        "otf"
    } else {
        "ttf"
    };
    let hash = font.id.as_str().trim_start_matches("imported-");
    format!("fonts/{hash}.{extension}")
}

/// Checks that `name` is a plain file name: no folders, not `.` or `..`.
fn check_file_name(name: &str, what: &str) -> Result<(), PackageError> {
    let plain = !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0']);
    if plain {
        Ok(())
    } else {
        invalid(format!("the edit file has an invalid {what}"))
    }
}

/// Checks a member name a manifest gives: relative, `/`-separated, without
/// empty, `.` or `..` parts.
fn check_member_name(name: &str) -> Result<(), PackageError> {
    let valid = !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.contains(['\\', '\0', ':'])
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    if valid {
        Ok(())
    } else {
        invalid(format!("the edit file names an invalid part {name:?}"))
    }
}

/// Checks that `id` names an imported font as edits store it.
fn check_font_id(id: &FontId) -> Result<(), PackageError> {
    let text = id.as_str();
    let valid = is_imported_font(id)
        && text.len() <= MAX_FONT_ID_BYTES
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if valid {
        Ok(())
    } else {
        invalid("the edit file names an invalid font")
    }
}

/// The uncompressed bytes one read has taken from its archive so far,
/// against [`MAX_PACKAGE_READ_BYTES`].
#[derive(Default)]
struct ReadBudget {
    used: u64,
}

/// The member `name` of `archive`, up to `limit` bytes uncompressed and up to
/// what is left of `budget`, which it uses.
fn read_member<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
    budget: &mut ReadBudget,
) -> Result<Vec<u8>, PackageError> {
    check_member_name(name)?;
    let file = archive.by_name(name)?;
    if file.is_dir() || file.enclosed_name().is_none() {
        return invalid(format!("the edit file names an invalid part {name:?}"));
    }
    let too_large = |bytes: u64| {
        if bytes > limit {
            PackageError::TooLarge(bytes)
        } else {
            PackageError::TooLarge(budget.used.saturating_add(bytes))
        }
    };
    let limit_here = limit.min(MAX_PACKAGE_READ_BYTES.saturating_sub(budget.used));
    // The declared size is untrusted: it only sizes the first allocation,
    // and the read stops one byte past the limit whatever it says.
    let declared = file.size();
    if declared > limit_here {
        return Err(too_large(declared));
    }
    let mut bytes = Vec::with_capacity(declared.min(16 * 1024 * 1024) as usize);
    file.take(limit_here + 1).read_to_end(&mut bytes)?;
    let read = bytes.len() as u64;
    if read > limit_here {
        return Err(too_large(read));
    }
    budget.used += read;
    Ok(bytes)
}
