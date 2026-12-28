//! How messages and lists name a photo, or a virtual copy of one.

use crate::i18n::tr_fmt;
use crate::sidecar::{SidecarTarget, VirtualCopy};

/// `name`, a photo's, with the number of its virtual copy `copy`.
pub(crate) fn version_name(name: &str, copy: Option<VirtualCopy>) -> String {
    match copy {
        Some(copy) => tr_fmt(
            "{name} (copy {number})",
            &[("name", &name), ("number", &copy.number())],
        ),
        None => name.to_owned(),
    }
}

/// The photo's file name, and which copy.
pub(crate) fn photo_name(photo: &SidecarTarget) -> String {
    version_name(&photo.file_name(), photo.copy())
}

/// Where the photo is, and which copy: its path, or its name in the media
/// library.
pub(crate) fn photo_label(photo: &SidecarTarget) -> String {
    match photo {
        SidecarTarget::Desktop(file) => {
            version_name(&file.path().display().to_string(), file.copy())
        }
        SidecarTarget::Android(_) => photo_name(photo),
    }
}
