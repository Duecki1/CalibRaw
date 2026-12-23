use super::AI_DENOISE_SUFFIX;
use super::PEOPLE_ANALYSIS_SUFFIX;
use super::SIDECAR_SUFFIX;
use super::XMP_SIDECAR_SUFFIX;
use super::{
    atomic_write, developed_thumbnail_fingerprint_line, developed_thumbnail_stamp, read_bounded,
    DevelopedThumbnailStamp, SidecarError, DEVELOPED_THUMBNAIL_FINGERPRINT_SUFFIX,
    DEVELOPED_THUMBNAIL_SUFFIX,
};
use crate::pipeline::RawThumbnail;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

pub fn sidecar_path_for_raw(raw_path: &Path) -> PathBuf {
    path_beside_raw(raw_path, SIDECAR_SUFFIX)
}

pub fn ai_denoise_path_for_raw(raw_path: &Path) -> PathBuf {
    path_beside_raw(raw_path, AI_DENOISE_SUFFIX)
}

pub fn people_analysis_path_for_raw(raw_path: &Path) -> PathBuf {
    path_beside_raw(raw_path, PEOPLE_ANALYSIS_SUFFIX)
}

/// The XMP sidecar named after the RAW's full name. One named after its stem
/// alone may belong to several photos, so only this one is a companion.
pub fn xmp_sidecar_path_for_raw(raw_path: &Path) -> PathBuf {
    path_beside_raw(raw_path, XMP_SIDECAR_SUFFIX)
}

/// What the names of the files stored next to a RAW add to its name. Android's
/// copy is `AndroidStorageContract.COMPANION_SUFFIXES`; change both together.
pub const RAW_COMPANION_SUFFIXES: [&str; 4] = [
    SIDECAR_SUFFIX,
    AI_DENOISE_SUFFIX,
    PEOPLE_ANALYSIS_SUFFIX,
    XMP_SIDECAR_SUFFIX,
];

/// Files stored next to a RAW that belong to it, so they are copied, renamed
/// and deleted together with it.
pub fn raw_companion_paths(raw_path: &Path) -> [PathBuf; 4] {
    RAW_COMPANION_SUFFIXES.map(|suffix| path_beside_raw(raw_path, suffix))
}

/// Whether `path` is named like a file stored next to a RAW, whichever RAW
/// that is.
pub fn is_raw_companion_name(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        let name = name.to_string_lossy().to_ascii_lowercase();
        RAW_COMPANION_SUFFIXES
            .iter()
            .any(|suffix| name.ends_with(suffix))
    })
}

pub(super) fn path_beside_raw(raw_path: &Path, suffix: &str) -> PathBuf {
    let mut path: OsString = raw_path.as_os_str().to_owned();
    path.push(suffix);
    PathBuf::from(path)
}

pub fn developed_thumbnail_path_for_raw(raw_path: &Path) -> PathBuf {
    crate::thumbnail_cache::desktop_cache_path_for_raw(raw_path, DEVELOPED_THUMBNAIL_SUFFIX)
}

pub(super) fn developed_thumbnail_fingerprint_path_for_raw(raw_path: &Path) -> PathBuf {
    crate::thumbnail_cache::desktop_cache_path_for_raw(
        raw_path,
        DEVELOPED_THUMBNAIL_FINGERPRINT_SUFFIX,
    )
}

pub fn desktop_sidecar_fingerprint(raw_path: &Path) -> Result<Option<u64>, String> {
    let path = sidecar_path_for_raw(raw_path);
    let bytes = match read_bounded(&path) {
        Ok(bytes) => bytes,
        Err(SidecarError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None)
        }
        Err(error) => {
            return Err(format!(
                "could not fingerprint edit sidecar {}: {error}",
                path.display()
            ))
        }
    };

    super::render_fingerprint(&bytes).map(Some)
}

pub fn load_developed_thumbnail_cache(
    raw_path: &Path,
    maximum_edge: u32,
) -> Result<Option<RawThumbnail>, String> {
    if maximum_edge == 0 {
        return Err("thumbnail edge must be non-zero".to_owned());
    }
    if !developed_thumbnail_cache_is_fresh(raw_path)? {
        return Ok(None);
    }
    let cache_path = developed_thumbnail_path_for_raw(raw_path);
    match crate::thumbnail_cache::load_jpeg(&cache_path, maximum_edge) {
        Ok(Some(thumbnail)) => Ok(Some(thumbnail)),
        Ok(None) => {
            let _ = fs::remove_file(developed_thumbnail_fingerprint_path_for_raw(raw_path));
            Ok(None)
        }
        Err(error) => {
            let _ = fs::remove_file(&cache_path);
            let _ = fs::remove_file(developed_thumbnail_fingerprint_path_for_raw(raw_path));
            Err(format!(
                "could not decode developed thumbnail {}: {error}",
                cache_path.display()
            ))
        }
    }
}

pub fn developed_thumbnail_cache_is_fresh(raw_path: &Path) -> Result<bool, String> {
    let sidecar_path = sidecar_path_for_raw(raw_path);
    let cache_path = developed_thumbnail_path_for_raw(raw_path);
    let fingerprint_path = developed_thumbnail_fingerprint_path_for_raw(raw_path);
    let cache_metadata = match fs::metadata(&cache_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "could not inspect developed thumbnail {}: {error}",
                cache_path.display()
            ))
        }
    };
    let _sidecar_metadata = match fs::metadata(&sidecar_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "could not inspect edit sidecar {}: {error}",
                sidecar_path.display()
            ))
        }
    };
    let raw_metadata = fs::metadata(raw_path).map_err(|error| {
        format!(
            "could not inspect RAW while validating its thumbnail {}: {error}",
            raw_path.display()
        )
    })?;

    let Ok(cache_modified) = cache_metadata.modified() else {
        return Ok(false);
    };
    let Ok(raw_modified) = raw_metadata.modified() else {
        return Ok(false);
    };
    if cache_modified < raw_modified {
        return Ok(false);
    }

    let saved = match fs::read_to_string(&fingerprint_path) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "could not read developed thumbnail fingerprint {}: {error}",
                fingerprint_path.display()
            ))
        }
    };
    let Some(fingerprint) = desktop_sidecar_fingerprint(raw_path)? else {
        return Ok(false);
    };
    Ok(match developed_thumbnail_stamp(&saved, fingerprint) {
        DevelopedThumbnailStamp::Current => true,
        DevelopedThumbnailStamp::Stale => false,
        // migration: remove in v1.9.0, with DevelopedThumbnailStamp::From1_6.
        DevelopedThumbnailStamp::From1_6 => {
            let kept =
                crate::thumbnail_cache::rendered_as_in_1_6(raw_path, raw_path).unwrap_or(false);
            if kept {
                // Failing only repeats this check on the next read.
                let _ = atomic_write(
                    &fingerprint_path,
                    developed_thumbnail_fingerprint_line(fingerprint).as_bytes(),
                );
            }
            kept
        }
    })
}

pub fn save_developed_thumbnail_cache(
    raw_path: &Path,
    thumbnail: &RawThumbnail,
    expected_sidecar_fingerprint: u64,
) -> Result<PathBuf, String> {
    if desktop_sidecar_fingerprint(raw_path)? != Some(expected_sidecar_fingerprint) {
        return Err("edit sidecar changed while its thumbnail was rendering".to_owned());
    }
    let cache_path = developed_thumbnail_path_for_raw(raw_path);
    let fingerprint_path = developed_thumbnail_fingerprint_path_for_raw(raw_path);
    crate::thumbnail_cache::save_jpeg(&cache_path, thumbnail).map_err(|error| {
        format!(
            "could not cache developed thumbnail {}: {error}",
            cache_path.display()
        )
    })?;
    atomic_write(
        &fingerprint_path,
        developed_thumbnail_fingerprint_line(expected_sidecar_fingerprint).as_bytes(),
    )
    .map_err(|error| {
        format!(
            "could not cache developed thumbnail fingerprint {}: {error}",
            fingerprint_path.display()
        )
    })?;

    if desktop_sidecar_fingerprint(raw_path)? != Some(expected_sidecar_fingerprint) {
        let _ = fs::remove_file(&cache_path);
        let _ = fs::remove_file(&fingerprint_path);
        return Err("edit sidecar changed while its thumbnail was being cached".to_owned());
    }
    Ok(cache_path)
}

pub fn copy_developed_thumbnail_cache(
    source_raw: &Path,
    destination_raw: &Path,
) -> Result<bool, String> {
    let Some(thumbnail) = load_developed_thumbnail_cache(source_raw, 8192)? else {
        return Ok(false);
    };
    let Some(fingerprint) = desktop_sidecar_fingerprint(destination_raw)? else {
        return Ok(false);
    };
    save_developed_thumbnail_cache(destination_raw, &thumbnail, fingerprint)?;
    Ok(true)
}

pub fn invalidate_developed_thumbnail_cache(raw_path: &Path) -> Result<(), String> {
    for path in [
        developed_thumbnail_path_for_raw(raw_path),
        developed_thumbnail_fingerprint_path_for_raw(raw_path),
    ] {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("could not remove {}: {error}", path.display())),
        }
    }
    Ok(())
}

pub fn remove_desktop_edits(raw_path: &Path) -> Result<bool, String> {
    let paths = [
        sidecar_path_for_raw(raw_path),
        ai_denoise_path_for_raw(raw_path),
        people_analysis_path_for_raw(raw_path),
        developed_thumbnail_path_for_raw(raw_path),
        developed_thumbnail_fingerprint_path_for_raw(raw_path),
    ];
    let mut removed_any = false;
    for path in paths {
        match fs::remove_file(&path) {
            Ok(()) => removed_any = true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("could not remove {}: {error}", path.display()));
            }
        }
    }
    Ok(removed_any)
}
