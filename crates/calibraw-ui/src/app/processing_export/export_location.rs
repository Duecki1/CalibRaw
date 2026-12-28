//! Where published exports go (Android): the Export folder setting, the
//! folder picker of its Ask choice, and the folder each file is copied to.
//!
//! Every published export task, whether a single export, Share, carousel,
//! library batch or edit replay, takes its [`TaskLocation`] when it starts.
//! With Ask it waits in [`ExportState::folder_request`] for the picker and
//! starts once a folder is picked.

use super::*;

use crate::export_folders::PublishedExportLocation;
use crate::i18n::{tr, tr_fmt};
use crate::platform::{FolderPick, PhotoFolderAccess, PublishFolder};
use crate::sidecar::{LibraryPhoto, PhotoFile, SidecarTarget, VirtualCopy};

impl CalibRawApp {
    /// The Export folder setting where exports are published; always the
    /// CalibRaw folder where the platform has no linked folders (iOS), whose
    /// row is hidden.
    pub(crate) fn published_export_location(&self) -> PublishedExportLocation {
        if self.caps().linked_folders {
            self.preferences.export_location
        } else {
            PublishedExportLocation::CalibRawFolder
        }
    }

    /// Where the next published export task goes; `None` when a folder is
    /// asked for each time.
    pub(super) fn task_location(&self) -> Option<TaskLocation> {
        match self.published_export_location() {
            PublishedExportLocation::CalibRawFolder => Some(TaskLocation::CalibRawFolder),
            PublishedExportLocation::PhotoFolder => Some(TaskLocation::PhotoFolder),
            PublishedExportLocation::Ask => None,
        }
    }

    /// Opens the export folder picker; `request` starts once a folder is
    /// picked ([`Self::poll_export_folder_pick`]).
    pub(super) fn ask_export_folder(&mut self, request: ExportFolderRequest) {
        match self.platform.open_export_folder_picker() {
            Ok(()) => self.export.folder_request = Some(request),
            Err(error) => self.report_error(
                ErrorKind::Export,
                tr_fmt(
                    "Could not open the folder picker: {error}",
                    &[("error", &error)],
                ),
            ),
        }
    }

    /// Starts the export that waits for the folder picker once it answers.
    pub(in crate::app) fn poll_export_folder_pick(&mut self, frame: &eframe::Frame) {
        while let Some(pick) = self.platform.take_export_folder_pick() {
            // Taken first: the export it starts is refused while one waits.
            let Some(request) = self.export.folder_request.take() else {
                // The system ended CalibRaw while the picker was open, and
                // the export that asked is gone with it.
                log::info!("an export folder was picked, but no export waits for one");
                continue;
            };
            match pick {
                FolderPick::Picked(folder) => {
                    self.resume_export(request, TaskLocation::Picked(folder), frame);
                }
                FolderPick::Cancelled => {}
                FolderPick::Failed(error) => self.report_error(
                    ErrorKind::Export,
                    tr_fmt("Could not use the folder: {error}", &[("error", &error)]),
                ),
            }
        }
    }

    fn resume_export(
        &mut self,
        request: ExportFolderRequest,
        location: TaskLocation,
        frame: &eframe::Frame,
    ) {
        let open_document = self.persistence.document_generation;
        match request {
            ExportFolderRequest::Single {
                format,
                share,
                document_generation,
            } if document_generation == open_document => {
                self.start_android_export_to(frame, format, share, location);
            }
            ExportFolderRequest::Carousel {
                carousel,
                format,
                share,
                document_generation,
            } if document_generation == open_document => {
                self.export_carousel_to(frame, carousel, format, share, location);
            }
            ExportFolderRequest::Replay {
                document_generation,
            } if document_generation == open_document => {
                self.start_edit_replay(frame, Some(location));
            }
            ExportFolderRequest::Masks {
                only,
                document_generation,
            } if document_generation == open_document => {
                self.start_mask_export(only, Some(location));
            }
            ExportFolderRequest::Batch {
                targets,
                settings,
                format,
                export_override,
            } => {
                self.start_android_library_exports_to(
                    targets,
                    settings,
                    format,
                    *export_override,
                    location,
                );
            }
            ExportFolderRequest::Single { .. }
            | ExportFolderRequest::Carousel { .. }
            | ExportFolderRequest::Replay { .. }
            | ExportFolderRequest::Masks { .. } => {
                self.announce(
                    tr("The photo changed while the folder was being picked, so nothing was exported.")
                        .to_owned(),
                );
            }
        }
    }

    /// The open photo, when it is in a folder.
    pub(crate) fn open_folder_photo(&self) -> Option<&PhotoFile> {
        match self.persistence.sidecar_target.as_ref()? {
            SidecarTarget::Desktop(photo) => Some(photo),
            SidecarTarget::Android(_) => None,
        }
    }

    /// The virtual copy that is open; `None` for a photo's own edits.
    pub(crate) fn open_virtual_copy(&self) -> Option<VirtualCopy> {
        self.persistence.sidecar_target.as_ref()?.copy()
    }

    /// The open photo, when it is in the media library.
    pub(super) fn open_library_photo(&self) -> Option<&LibraryPhoto> {
        match self.persistence.sidecar_target.as_ref()? {
            SidecarTarget::Android(photo) => Some(photo),
            SidecarTarget::Desktop(_) => None,
        }
    }

    /// The folder an export of `photo` goes to for `location`, and why it is not the one `location` asks for
    /// when it cannot be. A photo in CalibRaw's own library goes to the
    /// CalibRaw folder by design: the library is hidden from galleries, and
    /// the folder it was copied from is unknown.
    pub(super) fn resolve_publish_folder(
        &self,
        location: &TaskLocation,
        photo: Option<&LibraryPhoto>,
    ) -> (PublishFolder, Option<String>) {
        match location {
            TaskLocation::CalibRawFolder => (PublishFolder::MediaStore, None),
            TaskLocation::Picked(folder) => (PublishFolder::Picked(folder.clone()), None),
            TaskLocation::PhotoFolder => {
                let Some(photo) = photo else {
                    return (PublishFolder::MediaStore, None);
                };
                match self
                    .platform
                    .photo_folder_access(&photo.raw_uri, &photo.display_name)
                {
                    PhotoFolderAccess::Writable => (
                        PublishFolder::BesidePhoto {
                            photo_uri: photo.raw_uri.clone(),
                            photo_name: photo.display_name.clone(),
                        },
                        None,
                    ),
                    PhotoFolderAccess::InAppLibrary => (PublishFolder::MediaStore, None),
                    PhotoFolderAccess::NotLinked => (
                        PublishFolder::MediaStore,
                        Some(tr("This photo's folder is no longer linked.").to_owned()),
                    ),
                }
            }
        }
    }

    /// Says that an export is copied to `folder`: `to_location`, a key with
    /// a `{location}` placeholder, or the whole sentence `beside_photo`.
    pub(super) fn publish_folder_text(
        &self,
        folder: &PublishFolder,
        to_location: &'static str,
        beside_photo: &'static str,
    ) -> String {
        let location = match folder {
            PublishFolder::MediaStore => self.platform.export_location_label(),
            PublishFolder::BesidePhoto { .. } => return tr(beside_photo).to_owned(),
            PublishFolder::Picked(folder) => folder.label.as_str(),
        };
        tr_fmt(to_location, &[("location", &location)])
    }

    /// Tells, when [`ExportState::saved_elsewhere`] says why, that the
    /// finished single export, carousel or replay at `location` is not where
    /// it was meant to go.
    pub(super) fn report_saved_elsewhere(&mut self, location: &str) {
        if let Some(reason) = self.export.saved_elsewhere.take() {
            self.withdraw_announcement();
            self.report_error(
                ErrorKind::ExportElsewhere,
                tr_fmt(
                    "Saved to {location} because the chosen folder could not be written: {reason}",
                    &[("location", &location), ("reason", &reason)],
                ),
            );
        }
    }

    /// Shows an export just copied into a folder of the person's in the
    /// library, when it shows a linked folder: the library's own change check
    /// does not see CalibRaw's writes, and runs before such a copy.
    pub(super) fn show_folder_export_in_library(&mut self) {
        if !self.library.android_root().is_empty() {
            self.library.refresh(&self.egui_ctx);
        }
    }
}
