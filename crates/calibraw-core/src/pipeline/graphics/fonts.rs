//! The fonts text is set in: the faces bundled with the app and the ones the
//! user imported.
//!
//! Bundled faces are compiled in (`crates/calibraw-core/fonts/`, SIL Open Font
//! License 1.1, `OFL.txt`). Imported fonts are copied into a folder the app
//! names ([`load_imported_fonts`], [`import_font`]), one file per font named
//! by its content, so an edit refers to a font by an id that does not depend
//! on where the file came from. An edit whose font this device lacks renders
//! in [`DEFAULT_FONT`] ([`resolve_font`]).
//!
//! The imported fonts are process-wide: every renderer (preview, export,
//! thumbnails, Edit Replay) resolves an edit's fonts at render time, on its own
//! thread, without the app passing them along. The list is behind a lock that
//! is held only to read or replace it, never while a file is read or parsed.

use skrifa::{FontRef, MetadataProvider as _};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

/// Largest font file imported. Fonts with large CJK coverage reach 20–40 MB.
pub const MAX_FONT_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Longest font id an edit may store.
pub const MAX_FONT_ID_BYTES: usize = 64;
/// The id of the font text starts in and falls back to.
pub const DEFAULT_FONT: &str = "noto-sans";
const IMPORTED_PREFIX: &str = "imported-";

/// Which font text is set in, as edits store it: a bundled face's name or
/// `imported-<hash>` for an imported font.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct FontId(String);

impl FontId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for FontId {
    fn default() -> Self {
        Self(DEFAULT_FONT.to_owned())
    }
}

impl fmt::Display for FontId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

struct BundledFont {
    id: &'static str,
    name: &'static str,
    bytes: &'static [u8],
}

const BUNDLED: [BundledFont; 5] = [
    BundledFont {
        id: DEFAULT_FONT,
        name: "Noto Sans",
        bytes: include_bytes!("../../../fonts/NotoSans-Regular.ttf"),
    },
    BundledFont {
        id: "noto-sans-bold",
        name: "Noto Sans Bold",
        bytes: include_bytes!("../../../fonts/NotoSans-Bold.ttf"),
    },
    BundledFont {
        id: "noto-serif",
        name: "Noto Serif",
        bytes: include_bytes!("../../../fonts/NotoSerif-Regular.ttf"),
    },
    BundledFont {
        id: "noto-serif-bold",
        name: "Noto Serif Bold",
        bytes: include_bytes!("../../../fonts/NotoSerif-Bold.ttf"),
    },
    BundledFont {
        id: "noto-sans-mono",
        name: "Noto Sans Mono",
        bytes: include_bytes!("../../../fonts/NotoSansMono-Regular.ttf"),
    },
];

/// A font offered for text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontInfo {
    pub id: FontId,
    /// The family and style, as the font names itself for imported fonts.
    pub name: String,
}

/// The bytes of one font face.
#[derive(Clone)]
pub(super) struct FontData {
    bytes: FontBytes,
}

#[derive(Clone)]
enum FontBytes {
    Bundled(&'static [u8]),
    Imported(Arc<[u8]>),
}

impl FontData {
    fn bytes(&self) -> &[u8] {
        match &self.bytes {
            FontBytes::Bundled(bytes) => bytes,
            FontBytes::Imported(bytes) => bytes,
        }
    }

    /// The first face of the file. Every font was parsed when it was
    /// registered, so this fails only for a file changed since.
    pub(super) fn font_ref(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(self.bytes(), 0).ok()
    }
}

impl fmt::Debug for FontData {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FontData")
            .field("bytes", &self.bytes().len())
            .finish()
    }
}

struct ImportedFont {
    info: FontInfo,
    bytes: Arc<[u8]>,
}

static IMPORTED: RwLock<Vec<ImportedFont>> = RwLock::new(Vec::new());

fn read_imported<T>(read: impl FnOnce(&[ImportedFont]) -> T) -> T {
    // The list is replaced whole and never left half written.
    read(&IMPORTED.read().unwrap_or_else(PoisonError::into_inner))
}

/// Why a font could not be imported.
#[derive(Debug)]
pub enum FontError {
    TooLarge(u64),
    /// Not a TrueType or OpenType font this app can draw.
    Unreadable,
    Io(std::io::Error),
}

impl fmt::Display for FontError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(bytes) => write!(
                formatter,
                "the font file is {} MB; fonts up to {} MB can be imported",
                bytes.div_ceil(1024 * 1024),
                MAX_FONT_FILE_BYTES / (1024 * 1024)
            ),
            Self::Unreadable => formatter.write_str("not a TrueType or OpenType font"),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for FontError {}

/// Every font text can be set in: the bundled faces, then the imported fonts
/// by name.
pub fn font_choices() -> Vec<FontInfo> {
    let bundled = BUNDLED.iter().map(|font| FontInfo {
        id: FontId::new(font.id),
        name: font.name.to_owned(),
    });
    let imported = read_imported(|fonts| {
        let mut infos: Vec<FontInfo> = fonts.iter().map(|font| font.info.clone()).collect();
        infos.sort_by_key(|info| info.name.to_lowercase());
        infos
    });
    bundled.chain(imported).collect()
}

/// The font `id` names, if this device has it.
fn font_data(id: &FontId) -> Option<FontData> {
    if let Some(font) = BUNDLED.iter().find(|font| font.id == id.as_str()) {
        return Some(FontData {
            bytes: FontBytes::Bundled(font.bytes),
        });
    }
    read_imported(|fonts| {
        fonts
            .iter()
            .find(|font| font.info.id == *id)
            .map(|font| FontData {
                bytes: FontBytes::Imported(Arc::clone(&font.bytes)),
            })
    })
}

/// The file of the imported font `id`, if this device has it; `None` for a
/// bundled face, which every device has.
pub fn imported_font_bytes(id: &FontId) -> Option<Arc<[u8]>> {
    read_imported(|fonts| {
        fonts
            .iter()
            .find(|font| font.info.id == *id)
            .map(|font| Arc::clone(&font.bytes))
    })
}

/// Whether `id` names an imported font rather than a bundled face.
pub fn is_imported_font(id: &FontId) -> bool {
    id.as_str().starts_with(IMPORTED_PREFIX)
}

/// The font `id` names, or [`DEFAULT_FONT`] where this device lacks it.
pub(super) fn resolve_font(id: &FontId) -> FontData {
    font_data(id).unwrap_or(FontData {
        bytes: FontBytes::Bundled(BUNDLED[0].bytes),
    })
}

/// Whether this device has the font `id` names.
pub(super) fn has_font(id: &FontId) -> bool {
    BUNDLED.iter().any(|font| font.id == id.as_str())
        || read_imported(|fonts| fonts.iter().any(|font| font.info.id == *id))
}

/// Replaces the imported fonts with those in `folder`. Files that cannot be
/// read as fonts are skipped and reported; a missing folder holds none.
pub fn load_imported_fonts(folder: &Path) -> Vec<(PathBuf, FontError)> {
    let mut fonts = Vec::new();
    let mut failures = Vec::new();
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            replace_imported(fonts);
            return failures;
        }
        Err(error) => {
            failures.push((folder.to_path_buf(), FontError::Io(error)));
            return failures;
        }
    };
    for path in entries.filter_map(|entry| entry.ok().map(|entry| entry.path())) {
        if !path.is_file() {
            continue;
        }
        match read_font_file(&path).and_then(parsed_font) {
            Ok(font) => fonts.push(font),
            Err(error) => failures.push((path, error)),
        }
    }
    replace_imported(fonts);
    failures
}

/// Copies the font `bytes` into `folder` and offers it, unless an identical
/// font is already imported. Returns the imported font.
pub fn import_font(folder: &Path, bytes: impl Into<Arc<[u8]>>) -> Result<FontInfo, FontError> {
    let bytes = bytes.into();
    let size = bytes.len() as u64;
    if size > MAX_FONT_FILE_BYTES {
        return Err(FontError::TooLarge(size));
    }
    let font = parsed_font(bytes)?;
    if let Some(existing) = read_imported(|fonts| {
        fonts
            .iter()
            .find(|imported| imported.info.id == font.info.id)
            .map(|imported| imported.info.clone())
    }) {
        return Ok(existing);
    }
    std::fs::create_dir_all(folder).map_err(FontError::Io)?;
    let name = font.info.id.as_str().trim_start_matches(IMPORTED_PREFIX);
    let extension = if font.bytes.starts_with(b"OTTO") {
        "otf"
    } else {
        "ttf"
    };
    crate::file_ops::write_bytes_atomically(
        &folder.join(format!("{name}.{extension}")),
        &font.bytes,
    )
    .map_err(FontError::Io)?;
    let info = font.info.clone();
    let mut imported = IMPORTED.write().unwrap_or_else(PoisonError::into_inner);
    if !imported.iter().any(|existing| existing.info.id == info.id) {
        imported.push(font);
    }
    Ok(info)
}

fn replace_imported(fonts: Vec<ImportedFont>) {
    *IMPORTED.write().unwrap_or_else(PoisonError::into_inner) = fonts;
}

fn read_font_file(path: &Path) -> Result<Arc<[u8]>, FontError> {
    let size = std::fs::metadata(path).map_err(FontError::Io)?.len();
    if size > MAX_FONT_FILE_BYTES {
        return Err(FontError::TooLarge(size));
    }
    std::fs::read(path).map(Arc::from).map_err(FontError::Io)
}

/// `bytes` as an imported font, named by its content: the first face of a
/// collection, which must map characters to glyphs with outlines.
fn parsed_font(bytes: Arc<[u8]>) -> Result<ImportedFont, FontError> {
    let font = FontRef::from_index(&bytes, 0).map_err(|_| FontError::Unreadable)?;
    if font.charmap().mappings().next().is_none() || font.outline_glyphs().format().is_none() {
        return Err(FontError::Unreadable);
    }
    let name = font_name(&font).ok_or(FontError::Unreadable)?;
    let info = FontInfo {
        id: imported_font_id(&bytes),
        name,
    };
    Ok(ImportedFont { info, bytes })
}

/// The id a font file gets when it is imported: named by its content, so
/// the same file has the same id on every device.
pub fn imported_font_id(bytes: &[u8]) -> FontId {
    let hash = bytes.iter().fold(crate::fnv::OFFSET_BASIS, |hash, byte| {
        crate::fnv::step(hash, *byte)
    });
    FontId::new(format!("{IMPORTED_PREFIX}{hash:016x}"))
}

/// The font's family and style, as it names them.
fn font_name(font: &FontRef<'_>) -> Option<String> {
    let name = |id| {
        font.localized_strings(id)
            .english_or_first()
            .map(|name| name.chars().collect::<String>())
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
    };
    if let Some(full) = name(skrifa::string::StringId::FULL_NAME) {
        return Some(full);
    }
    let family = name(skrifa::string::StringId::TYPOGRAPHIC_FAMILY_NAME)
        .or_else(|| name(skrifa::string::StringId::FAMILY_NAME))?;
    Some(
        match name(skrifa::string::StringId::TYPOGRAPHIC_SUBFAMILY_NAME)
            .or_else(|| name(skrifa::string::StringId::SUBFAMILY_NAME))
        {
            Some(style) if !style.eq_ignore_ascii_case("regular") => format!("{family} {style}"),
            _ => family,
        },
    )
}
