//! Where exports go. With folder storage: where export dialogs open and where
//! Edit In saves the copy it hands to another editor. With a media library
//! (Android): where exports are published, as no dialog asks.
//!
//! The serialized names (`photo-folder`, `last-export`, `app-cache`,
//! `{"folder": path}`, `calibraw-folder`, `ask`) are stored in the settings
//! file and must not change. The folder `last-export` opens is the settings
//! file's `last_export_folder`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The folder export save dialogs open in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ExportFolder {
    /// The folder of the photo being exported.
    #[default]
    PhotoFolder,
    /// The folder the last image export was saved in; the photo's folder
    /// until there is one, or when it is gone.
    LastExport,
    /// A folder the person chose.
    Folder(PathBuf),
}

/// The Export folder setting with the folder the last image export was saved
/// in, which its `LastExport` choice opens; folder storage only.
#[derive(Clone, Debug)]
pub(crate) struct ExportFolderSetting {
    pub(crate) choice: ExportFolder,
    /// Kept whatever `choice` is, so choosing `LastExport` applies at once.
    last_export: Option<PathBuf>,
}

impl ExportFolderSetting {
    pub(crate) fn new(choice: ExportFolder, last_export: Option<PathBuf>) -> Self {
        Self {
            choice,
            last_export,
        }
    }

    pub(crate) fn last_export(&self) -> Option<&Path> {
        self.last_export.as_deref()
    }

    /// The folder a save dialog for the photo at `photo` opens in. A chosen or
    /// remembered folder that is no longer there (an unplugged drive, a
    /// renamed folder) falls back to the photo's folder, so the dialog never
    /// opens somewhere the platform picks instead.
    pub(crate) fn start_directory<'a>(&'a self, photo: Option<&'a Path>) -> Option<&'a Path> {
        let preferred = match &self.choice {
            ExportFolder::PhotoFolder => None,
            ExportFolder::LastExport => self.last_export.as_deref(),
            ExportFolder::Folder(folder) => Some(folder.as_path()),
        };
        preferred.filter(|folder| folder.is_dir()).or_else(|| {
            photo
                .and_then(Path::parent)
                .filter(|parent| !parent.as_os_str().is_empty())
        })
    }

    /// Notes that an image export was saved in `folder`; returns whether the
    /// remembered folder changed (and so needs saving).
    pub(crate) fn remember(&mut self, folder: &Path) -> bool {
        if self.last_export.as_deref() == Some(folder) {
            return false;
        }
        self.last_export = Some(folder.to_path_buf());
        true
    }
}

/// Where Edit In saves the image it opens in another editor.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum EditInFolder {
    /// A folder in the app's cache, so copies do not collect beside the photos.
    #[default]
    AppCache,
    /// The folder of the photo being edited.
    PhotoFolder,
    /// A folder the person chose.
    Folder(PathBuf),
}

/// Where exports go where the platform publishes them (Android). It is kept
/// apart from [`ExportFolder`]: a dialog always asks, but a published export
/// asks only for `Ask`, and a fixed folder would need a saved folder grant,
/// which would list it among the linked folders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum PublishedExportLocation {
    /// Pictures/CalibRaw, and Movies/CalibRaw for edit replays.
    #[default]
    CalibRawFolder,
    /// The folder of the photo. Only photos in linked folders have one
    /// CalibRaw can write to; photos in CalibRaw's own library go to
    /// `CalibRawFolder`.
    PhotoFolder,
    /// A folder picked for every export, batch, carousel or replay.
    Ask,
}
