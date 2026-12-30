//! The focus crops of library photos, kept beside their thumbnails so that a
//! folder's crops are read from its photos only once.
//!
//! A crop is stored as the thumbnail cache's files are: a JPEG, and beside it
//! a `.fingerprint` file, here JSON with the photo's stamp and its analysis.

use crate::file_ops::write_bytes_atomically;
use crate::pipeline::focus::{FocusAnalysis, FocusPicture};
use crate::pipeline::RawThumbnail;
use crate::thumbnail_cache::{desktop_cache_path_for_raw, desktop_stamp, load_jpeg, save_jpeg};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Edge of a focus crop in pixels of the camera's picture.
pub const FOCUS_CROP_EDGE: u32 = 512;
/// Raise to drop every stored crop, when what they show or how sharpness is
/// measured changes.
pub const FOCUS_CACHE_GENERATION: u32 = 3;
/// Cells along the longer edge of a stored sharpness map: enough to compare
/// the frames of a burst.
const STORED_MAP_EDGE: usize = 48;
const DESKTOP_SUFFIX: &str = ".calibraw-focus.jpg";
/// An analysis takes about 6 KB; a longer file is not one.
const MAX_RECORD_BYTES: u64 = 256 * 1024;

/// The part of a photo that the camera focused on, or its middle where that is
/// not known, at one pixel of the camera's picture per pixel, and what is known
/// of the photo's focus.
pub struct FocusCrop {
    pub pixels: RawThumbnail,
    /// The focus point in `pixels`, or the photo's middle, in fractions of
    /// them: off their middle where the photo ends beside it.
    pub spot: [f32; 2],
    pub analysis: FocusAnalysis,
}

#[derive(Serialize, Deserialize)]
struct StoredAnalysis {
    stamp: String,
    spot: [f32; 2],
    analysis: FocusAnalysis,
}

impl FocusCrop {
    pub fn of(picture: &FocusPicture) -> Self {
        let analysis = picture.analysis();
        let center = analysis.area.map_or([0.5; 2], |area| area.center);
        let origin = picture.crop_origin(center, FOCUS_CROP_EDGE);
        let pixels = picture.region(origin, [FOCUS_CROP_EDGE; 2]);
        let size = [pixels.width, pixels.height];
        let picture_size = picture.dimensions();
        Self {
            spot: std::array::from_fn(|axis| {
                let position = center[axis] * picture_size[axis] as f32 - origin[axis] as f32;
                (position / size[axis].max(1) as f32).clamp(0.0, 1.0)
            }),
            pixels,
            analysis: FocusAnalysis {
                map: analysis.map.reduced(STORED_MAP_EDGE),
                ..*analysis
            },
        }
    }

    /// The crop stored at `path` for the photo with `stamp`; `None` when there
    /// is none, or it belongs to another version of the photo.
    pub fn load(path: &Path, stamp: &str) -> Result<Option<Self>, String> {
        let record_path = record_path(path);
        let failed = |error: std::io::Error| {
            format!("could not read focus cache {}: {error}", path.display())
        };
        let bytes = match fs::metadata(&record_path) {
            Ok(metadata) if metadata.len() <= MAX_RECORD_BYTES => {
                fs::read(&record_path).map_err(failed)?
            }
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed(error)),
        };
        // An unreadable record is replaced like one that is out of date.
        let Ok(stored) = serde_json::from_slice::<StoredAnalysis>(&bytes) else {
            return Ok(None);
        };
        if stored.stamp != stamp || !stored.analysis.map.is_consistent() {
            return Ok(None);
        }
        Ok(load_jpeg(path, FOCUS_CROP_EDGE)?.map(|pixels| Self {
            pixels,
            spot: stored.spot,
            analysis: stored.analysis,
        }))
    }

    pub fn save(&self, path: &Path, stamp: &str) -> Result<(), String> {
        let record_path = record_path(path);
        // Without its record a crop is not used, so an interrupted save does
        // not leave new pixels with an old analysis.
        match fs::remove_file(&record_path) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(format!(
                    "could not replace focus cache {}: {error}",
                    path.display()
                ))
            }
            _ => {}
        }
        save_jpeg(path, &self.pixels)?;
        let stored = StoredAnalysis {
            stamp: stamp.to_owned(),
            spot: self.spot,
            analysis: self.analysis.clone(),
        };
        let bytes = serde_json::to_vec(&stored)
            .map_err(|error| format!("could not encode focus analysis: {error}"))?;
        write_bytes_atomically(&record_path, &bytes).map_err(|error| {
            format!(
                "could not write focus cache {}: {error}",
                record_path.display()
            )
        })
    }

    /// Reads the crop of the desktop photo at `photo` from the cache, or from
    /// the photo, storing it.
    pub fn of_desktop_photo(photo: &Path) -> Result<Self, String> {
        let path = desktop_cache_path_for_raw(photo, DESKTOP_SUFFIX);
        let stamp = desktop_stamp(photo, FOCUS_CACHE_GENERATION)?;
        match Self::load(&path, &stamp) {
            Ok(Some(crop)) => return Ok(crop),
            Ok(None) => {}
            Err(error) => log::warn!("{error}"),
        }
        let picture = FocusPicture::load(photo).map_err(|error| format!("{error:#}"))?;
        let crop = Self::of(&picture);
        if let Err(error) = crop.save(&path, &stamp) {
            log::warn!("{error}");
        }
        Ok(crop)
    }
}

fn record_path(path: &Path) -> PathBuf {
    let mut record = path.as_os_str().to_owned();
    record.push(".fingerprint");
    PathBuf::from(record)
}
