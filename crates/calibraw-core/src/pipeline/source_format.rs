//! Identifies display-referred photos (JPEG, PNG) so they can be
//! routed to the raster pipeline instead of the sensor decoders.

use anyhow::{Context, Result};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// A rendered, display-referred image format that CalibRaw can edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenderedImageFormat {
    Jpeg,
    Png,
}

/// Rendered-image extensions accepted next to [`super::SUPPORTED_RAW_EXTENSIONS`].
pub const SUPPORTED_RENDERED_EXTENSIONS: &[&str] = &["jpg", "jpeg", "jpe", "png"];

const SNIFF_BYTES: usize = 64;

impl RenderedImageFormat {
    /// Short format name for badges and metadata panels.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
        }
    }

    pub fn from_extension(extension: &str) -> Option<Self> {
        let extension = extension.to_ascii_lowercase();
        match extension.as_str() {
            "jpg" | "jpeg" | "jpe" => Some(Self::Jpeg),
            "png" => Some(Self::Png),
            _ => None,
        }
    }

    /// Classifies a file by its name only. Use [`Self::detect`] for decoding.
    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|extension| extension.to_str())
            .and_then(Self::from_extension)
    }

    /// Identifies a format from the first bytes of a file.
    pub fn sniff(header: &[u8]) -> Option<Self> {
        if header.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Some(Self::Jpeg);
        }
        header
            .starts_with(b"\x89PNG\r\n\x1a\n")
            .then_some(Self::Png)
    }

    /// Decides whether `path` should be decoded as a rendered image.
    ///
    /// RAW extensions always keep their sensor decoders. Rendered extensions
    /// trust the file content over a mislabelled extension, and paths without
    /// a known extension (Android opens documents as `/proc/self/fd/<n>`) are
    /// identified from their content alone.
    pub fn detect(path: &Path) -> Result<Option<Self>> {
        if super::is_supported_raw_path(path) {
            return Ok(None);
        }
        let header = read_header(path)?;
        Ok(Self::sniff(&header).or_else(|| Self::from_path(path)))
    }
}

/// Whether CalibRaw can open `path`, judged by its extension.
pub fn is_supported_image_path(path: &Path) -> bool {
    super::is_supported_raw_path(path) || RenderedImageFormat::from_path(path).is_some()
}

/// Whether `path` names a camera RAW, judged by its extension. TIFFs are
/// excluded because they are usually rendered images, not sensor captures.
pub fn is_camera_raw_path(path: &Path) -> bool {
    super::is_supported_raw_path(path) && !super::tiff_loader::is_tiff_path(path)
}

/// Every extension CalibRaw opens: RAW and TIFF first, then rendered images.
pub fn supported_image_extensions() -> impl Iterator<Item = &'static str> {
    super::SUPPORTED_RAW_EXTENSIONS
        .iter()
        .chain(SUPPORTED_RENDERED_EXTENSIONS)
        .copied()
}

fn read_header(path: &Path) -> Result<Vec<u8>> {
    let mut header = Vec::with_capacity(SNIFF_BYTES);
    File::open(path)
        .with_context(|| format!("open {}", path.display()))?
        .take(SNIFF_BYTES as u64)
        .read_to_end(&mut header)
        .with_context(|| format!("read the header of {}", path.display()))?;
    Ok(header)
}
