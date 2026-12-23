//! The camera profile a photo is asked to take, and the form an edit saves it in.

use std::path::{Path, PathBuf};

/// The saved form of [`CameraProfileChoice::EmbeddedMatrix`]: the profile folder itself.
const SAVED_EMBEDDED_MATRIX: &str = ".";
/// The saved form of [`CameraProfileChoice::EmbeddedProfile`]. No DCP file has this name.
const SAVED_EMBEDDED_PROFILE: &str = "<embedded>";

/// Where a photo's colour comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CameraProfileChoice {
    /// What the profile mode picks.
    #[default]
    Automatic,
    /// The photo's own camera matrices, in any profile mode.
    EmbeddedMatrix,
    /// The camera profile a DNG holds, with its tables and tone curve.
    EmbeddedProfile,
    /// A DCP file of the profile folder.
    Dcp(PathBuf),
}

impl CameraProfileChoice {
    /// The choice an edit saved as `saved`, a path relative to the profile `folder`.
    /// A DCP without a folder to find it in gives [`Self::Automatic`].
    pub fn from_saved(saved: Option<&Path>, folder: Option<&Path>) -> Self {
        let Some(saved) = saved else {
            return Self::Automatic;
        };
        if saved == Path::new(SAVED_EMBEDDED_MATRIX) {
            return Self::EmbeddedMatrix;
        }
        if saved == Path::new(SAVED_EMBEDDED_PROFILE) {
            return Self::EmbeddedProfile;
        }
        folder.map_or(Self::Automatic, |folder| Self::Dcp(folder.join(saved)))
    }

    /// The form [`Self::from_saved`] reads back; `None` for [`Self::Automatic`] and a DCP
    /// outside the profile `folder`.
    pub fn to_saved(&self, folder: Option<&Path>) -> Option<PathBuf> {
        match self {
            Self::Automatic => None,
            Self::EmbeddedMatrix => Some(PathBuf::from(SAVED_EMBEDDED_MATRIX)),
            Self::EmbeddedProfile => Some(PathBuf::from(SAVED_EMBEDDED_PROFILE)),
            Self::Dcp(path) => path
                .strip_prefix(folder?)
                .ok()
                .filter(|relative| !relative.as_os_str().is_empty())
                .map(Path::to_path_buf),
        }
    }
}
