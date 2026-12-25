//! Edit files: a photo's edit saved as one `.calibraw-edit` file, with the
//! LUT and imported fonts it needs, and imported onto a photo again
//! (`calibraw_core::sidecar::package`).
//!
//! One request runs at a time. Export reads the edit (the open photo's on the
//! UI thread, a closed photo's after its pending saves), then a worker builds
//! and writes the file: into a path a save dialog chose, or on Android into
//! the app's cache, from where the platform's save dialog moves it. Import
//! opens a picker, then a worker reads and checks the file and stores its
//! LUT and fonts; on the UI thread the LUT library lists the LUT and the edit is
//! applied (`ui::library::apply_imported_edit`) while the photo is still
//! listed, or still open.

use super::library_adjustments::LibraryEditReader;
use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::sidecar::package::{EditPackage, PackageMissing, PackagePhoto, EDIT_PACKAGE_SUFFIX};
use crate::sidecar::{EditFingerprint, PhotoReview, SidecarStart};
use crate::ui::library::{LibraryAsset, LibraryLocator};

/// [`EDIT_PACKAGE_SUFFIX`] without its dot, for file dialogs.
const EDIT_FILE_EXTENSIONS: &[&str] = &["calibraw-edit"];
/// What import accepts: edit files and bare sidecars.
const IMPORT_EXTENSIONS: &[&str] = &["calibraw-edit", "calibraw"];
/// Edit files have no registered media type; `application/octet-stream` is
/// the type of arbitrary binary data (RFC 2046, 4.5.1).
const EDIT_FILE_MIME_TYPE: &str = "application/octet-stream";

/// Why the open photo is opened again once its saved edit was replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReloadAfter {
    Reset,
    EditImport,
}

/// Where an exported edit file is written.
enum PackageDestination {
    /// A path a save dialog chose.
    File(PathBuf),
    /// A file in the app's cache that the platform's save dialog moves to
    /// where the person chooses, as `display_name`.
    Cached { path: PathBuf, display_name: String },
}

/// An edit as an export packages it.
struct ExportedEdit {
    photo: PackagePhoto,
    edits: SidecarEditState,
    review: PhotoReview,
    editing_time_ms: u64,
    start: EditFingerprint,
}

/// A written edit file.
struct SavedPackage {
    photo: String,
    destination: PackageDestination,
    missing: PackageMissing,
}

/// A read edit file whose resources were stored.
struct LoadedPackage {
    package: EditPackage,
    /// Its LUTs, which the library does not list yet.
    luts: Vec<crate::luts::LutEntry>,
    /// The resources that could not be stored.
    warnings: Vec<String>,
}

/// The edit file being exported or imported; one at a time.
#[derive(Default)]
pub(crate) struct EditPackageState {
    /// The photo whose import picker is open.
    picking: Option<LibraryAsset>,
    /// The photo an edit file is read for, and the read.
    loading: Option<(LibraryAsset, mpsc::Receiver<Result<LoadedPackage, String>>)>,
    /// An export's edit is being read.
    reading: bool,
    saving: Option<mpsc::Receiver<Result<SavedPackage, String>>>,
    /// The photo and missing resources of the edit file the platform's save
    /// dialog is saving.
    saving_document: Option<(String, PackageMissing)>,
}

impl EditPackageState {
    pub(crate) fn busy(&self) -> bool {
        self.picking.is_some()
            || self.loading.is_some()
            || self.reading
            || self.saving.is_some()
            || self.saving_document.is_some()
    }
}

impl CalibRawApp {
    /// Saves the edit of `asset` as an edit file where the person chooses.
    pub(crate) fn export_edit(&mut self, asset: LibraryAsset, frame: &eframe::Frame) {
        if self.develop_ui.edit_packages.busy() || self.adjusting_photos() {
            return;
        }
        let file_name = format!("{}{EDIT_PACKAGE_SUFFIX}", asset.display_name);
        let destination = if self.caps().has_folders() {
            let start = self
                .preferences
                .export_folder
                .start_directory(asset.desktop_path());
            let Some(path) = crate::ui::choose_save_path(
                tr("CalibRaw edit").to_owned(),
                EDIT_FILE_EXTENSIONS,
                &file_name,
                start,
            ) else {
                return;
            };
            PackageDestination::File(path)
        } else {
            let Some(data_dir) = self.platform.internal_data_dir() else {
                self.report_error(
                    ErrorKind::EditExport,
                    tr("Android did not provide an app data directory."),
                );
                return;
            };
            let cached = format!(
                "{}{EDIT_PACKAGE_SUFFIX}",
                crate::export_naming::sanitize_file_stem(&asset.display_name)
            );
            PackageDestination::Cached {
                path: data_dir.join("cache").join("exports").join(cached),
                display_name: file_name,
            }
        };
        // The open photo's edit as it is now, with the start a save records.
        let open = if self.library_asset_is_current(&asset) {
            self.finish_mask_geometry_interaction();
            self.commit_edit_history_now();
            let edits = self.capture_sidecar_edit_state();
            match self.document_sidecar_start(&edits) {
                Ok(start) => Some((
                    edits,
                    start,
                    self.develop.review,
                    self.raw_editing_time_ms(),
                )),
                Err(error) => {
                    self.report_error(
                        ErrorKind::EditExport,
                        tr_fmt("Could not export the edit: {error}", &[("error", &error)]),
                    );
                    return;
                }
            }
        } else {
            None
        };
        let mut reader = self.library_edit_reader(&[]);
        let platform = Arc::clone(&self.platform);
        self.develop_ui.edit_packages.reading = true;
        self.queue_adjustment_job(
            frame,
            move || read_edit_for_export(&asset, open, &mut reader, platform.as_ref()),
            move |app, _, _, read| {
                app.develop_ui.edit_packages.reading = false;
                match read {
                    Ok(edit) => app.start_edit_package_write(edit, destination),
                    Err(error) => app.report_error(
                        ErrorKind::EditExport,
                        tr_fmt("Could not export the edit: {error}", &[("error", &error)]),
                    ),
                }
            },
        );
    }

    /// Builds and writes the edit file on a worker.
    fn start_edit_package_write(&mut self, edit: ExportedEdit, destination: PackageDestination) {
        let luts = self.luts.sources();
        let write = move || -> Result<SavedPackage, String> {
            let photo = edit.photo.name.clone();
            if let (Some(luts), Some(look)) = (&luts, &edit.edits.look_lut) {
                // Copies a LUT only the linked folder has into the store, which
                // the package reads. The package lists one that is missing.
                if let Err(error) = luts.load(look) {
                    log::warn!("could not load the LUT of the exported edit: {error}");
                }
            }
            let package = EditPackage::new(
                edit.photo,
                edit.edits,
                edit.review,
                edit.editing_time_ms,
                edit.start,
                luts.as_ref().map(crate::luts::LutSources::store),
            )
            .map_err(|error| error.to_string())?;
            let path = match &destination {
                PackageDestination::File(path) | PackageDestination::Cached { path, .. } => path,
            };
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
            }
            crate::file_ops::write_atomically(path, |file| package.write(file))
                .map_err(|error| error.to_string())?;
            Ok(SavedPackage {
                photo,
                destination,
                missing: package.missing().clone(),
            })
        };
        self.develop_ui.edit_packages.saving = Some(spawn_ui_worker(&self.egui_ctx, write));
    }

    /// Imports an edit file onto `asset`, after the person picks it.
    pub(crate) fn import_edit(&mut self, asset: LibraryAsset) {
        if self.develop_ui.edit_packages.busy() || self.adjusting_photos() {
            return;
        }
        let opened = if self.caps().has_folders() {
            if self.ui.desktop_picker_receiver.is_some() {
                return;
            }
            let dialog = crate::platform::FileDialog::new()
                .add_filter(tr("CalibRaw edit"), IMPORT_EXTENSIONS);
            self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
                DesktopPickerEvent::EditPackage(dialog.pick_file_on_worker())
            }));
            Ok(())
        } else {
            self.platform.open_edit_package()
        };
        match opened {
            Ok(()) => self.develop_ui.edit_packages.picking = Some(asset),
            Err(error) => self.report_error(ErrorKind::EditImport, error),
        }
    }

    /// Reads the edit file a desktop picker chose; `None` when it was
    /// cancelled.
    pub(in crate::app) fn edit_package_picked(&mut self, path: Option<PathBuf>) {
        match path {
            Some(path) => self.start_edit_package_load(
                move || {
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    Ok((path, name))
                },
                || {},
            ),
            None => self.develop_ui.edit_packages.picking = None,
        }
    }

    /// Handles a platform picker's result, whose file it copied into a
    /// staging folder.
    pub(in crate::app) fn edit_package_staged(
        &mut self,
        result: crate::platform::StagedFilesResult,
    ) {
        match result {
            crate::platform::StagedFilesResult::Staged { folder, .. } => {
                let staged = folder.clone();
                self.start_edit_package_load(
                    move || {
                        let path = super::effect_graphics::staged_file(&staged)?;
                        let name = super::effect_graphics::staged_file_name(&path);
                        Ok((path, name))
                    },
                    move || {
                        if let Err(error) = std::fs::remove_dir_all(&folder) {
                            log::warn!("could not delete the picked edit file's folder: {error}");
                        }
                    },
                );
            }
            crate::platform::StagedFilesResult::Cancelled => {
                self.develop_ui.edit_packages.picking = None;
            }
            crate::platform::StagedFilesResult::Failed(error) => {
                self.develop_ui.edit_packages.picking = None;
                self.report_error(
                    ErrorKind::EditImport,
                    tr_fmt("Could not import the edit: {error}", &[("error", &error)]),
                );
            }
        }
    }

    /// Reads the file `source` names, with the name it was picked as, on a
    /// worker and stores its LUTs and fonts, then runs `cleanup` there.
    fn start_edit_package_load(
        &mut self,
        source: impl FnOnce() -> Result<(PathBuf, String), String> + Send + 'static,
        cleanup: impl FnOnce() + Send + 'static,
    ) {
        let Some(asset) = self.develop_ui.edit_packages.picking.take() else {
            cleanup();
            return;
        };
        let fonts_folder = self.fonts_folder();
        let lut_store = self.luts.store();
        let load = move || {
            let loaded = source().and_then(|(path, name)| {
                let package =
                    EditPackage::read_path_as(&path, &name).map_err(|error| error.to_string())?;
                let mut warnings = match &fonts_folder {
                    Some(folder) => package.install_fonts(folder),
                    None if package.fonts().is_empty() => Vec::new(),
                    None => vec![tr("there is no folder to keep fonts in").to_owned()],
                };
                let mut luts = Vec::new();
                for lut in package.luts() {
                    let stored = match &lut_store {
                        Some(store) => store
                            .import(&lut.bytes, &format!("{}.cube", lut.name))
                            .map_err(|error| error.to_string()),
                        None => Err(tr("the LUT library is not available").to_owned()),
                    };
                    match stored {
                        Ok(entry) => luts.push(entry),
                        Err(error) => warnings.push(format!("{}: {error}", lut.name)),
                    }
                }
                Ok(LoadedPackage {
                    package,
                    luts,
                    warnings,
                })
            });
            cleanup();
            loaded
        };
        self.develop_ui.edit_packages.loading =
            Some((asset, spawn_ui_worker(&self.egui_ctx, load)));
    }

    /// Finishes reads and writes of edit files.
    pub(in crate::app) fn poll_edit_packages(&mut self, frame: &eframe::Frame) {
        self.poll_edit_package_write();
        self.poll_edit_package_load(frame);
    }

    fn poll_edit_package_write(&mut self) {
        let packages = &mut self.develop_ui.edit_packages;
        let Some(receiver) = &packages.saving else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(tr("the edit file writer stopped unexpectedly").to_owned())
            }
        };
        packages.saving = None;
        let saved = match result {
            Ok(saved) => saved,
            Err(error) => {
                self.report_error(
                    ErrorKind::EditExport,
                    tr_fmt("Could not export the edit: {error}", &[("error", &error)]),
                );
                return;
            }
        };
        match saved.destination {
            PackageDestination::File(path) => {
                self.ui.notice = Some(exported_edit_notice(
                    &saved.photo,
                    &path.display().to_string(),
                    &saved.missing,
                ));
            }
            PackageDestination::Cached { path, display_name } => {
                match self
                    .platform
                    .save_document(&path, &display_name, EDIT_FILE_MIME_TYPE)
                {
                    Ok(()) => {
                        self.develop_ui.edit_packages.saving_document =
                            Some((saved.photo, saved.missing));
                    }
                    Err(error) => {
                        let _ = std::fs::remove_file(&path);
                        self.report_error(
                            ErrorKind::EditExport,
                            tr_fmt("Could not export the edit: {error}", &[("error", &error)]),
                        );
                    }
                }
            }
        }
    }

    /// Handles the platform save dialog's answer for an exported edit file.
    pub(in crate::app) fn edit_package_document_saved(
        &mut self,
        result: crate::platform::DocumentSaveResult,
    ) {
        let Some((photo, missing)) = self.develop_ui.edit_packages.saving_document.take() else {
            return;
        };
        match result {
            crate::platform::DocumentSaveResult::Saved(location) => {
                self.ui.notice = Some(exported_edit_notice(&photo, &location, &missing));
            }
            crate::platform::DocumentSaveResult::Cancelled => {}
            crate::platform::DocumentSaveResult::Failed(error) => self.report_error(
                ErrorKind::EditExport,
                tr_fmt("Could not export the edit: {error}", &[("error", &error)]),
            ),
        }
    }

    fn poll_edit_package_load(&mut self, frame: &eframe::Frame) {
        let packages = &mut self.develop_ui.edit_packages;
        let Some((_, receiver)) = &packages.loading else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(tr("the edit file reader stopped unexpectedly").to_owned())
            }
        };
        let Some((asset, _)) = packages.loading.take() else {
            return;
        };
        let LoadedPackage {
            package,
            luts,
            mut warnings,
        } = match result {
            Ok(loaded) => loaded,
            Err(error) => {
                self.report_error(
                    ErrorKind::EditImport,
                    tr_fmt("Could not import the edit: {error}", &[("error", &error)]),
                );
                return;
            }
        };
        if !luts.is_empty() {
            if let Err(error) = self.luts.add_imported(luts) {
                warnings.push(error);
            }
        }
        if crate::ui::library::apply_imported_edit(self, asset, package, frame)
            && !warnings.is_empty()
        {
            self.report_error(
                ErrorKind::EditImport,
                tr_fmt(
                    "Not everything the edit uses could be installed: {details}",
                    &[("details", &warnings.join(" · "))],
                ),
            );
        }
    }
}

/// The notice for an edit file of `photo` saved at `location`, naming the
/// resources it lacks.
fn exported_edit_notice(photo: &str, location: &str, missing: &PackageMissing) -> String {
    if missing.is_empty() {
        return tr_fmt(
            "Exported the edit of {name} to {destination}.",
            &[("name", &photo), ("destination", &location)],
        );
    }
    let resources = missing
        .luts
        .iter()
        .map(|lut| lut.name.clone())
        .chain(missing.fonts.iter().map(ToString::to_string))
        .collect::<Vec<_>>()
        .join(", ");
    tr_fmt(
        "Exported the edit of {name} to {destination} without {resources}, which this device does not have.",
        &[
            ("name", &photo),
            ("destination", &location),
            ("resources", &resources),
        ],
    )
}

/// The edit of `asset` with its review, editing time and start: `open`'s for
/// the open photo (its edit, start, review and editing time), else as saved.
fn read_edit_for_export(
    asset: &LibraryAsset,
    open: Option<(SidecarEditState, SidecarStart, PhotoReview, u64)>,
    reader: &mut LibraryEditReader,
    platform: &dyn crate::platform::Platform,
) -> Result<ExportedEdit, String> {
    let (metadata, bytes) = match &asset.locator {
        LibraryLocator::Desktop(path) => (
            crate::sidecar::load_sidecar_metadata(path).map_err(|error| error.to_string())?,
            std::fs::metadata(path).ok().map(|metadata| metadata.len()),
        ),
        LibraryLocator::Android { uri } => {
            let metadata = platform
                .load_sidecar_metadata(uri, &asset.display_name)
                .map_err(|error| error.to_string())?;
            let review = platform.resolve_photo_review(
                uri,
                &asset.display_name,
                metadata.as_ref().map(|metadata| metadata.review),
                None,
            );
            (
                crate::sidecar::SidecarMetadata {
                    review,
                    ..metadata.unwrap_or_default()
                },
                // A photo outside the library listing has no known size.
                (asset.metadata.bytes != 0).then_some(asset.metadata.bytes),
            )
        }
    };
    let (edits, start, review, editing_time_ms) = match open {
        Some(open) => open,
        None => (
            reader.read(asset)?,
            SidecarStart::Keep,
            metadata.review,
            metadata.editing_time_ms,
        ),
    };
    let start = start
        .fingerprint(metadata.start)
        .map_err(|error| error.to_string())?;
    Ok(ExportedEdit {
        photo: PackagePhoto {
            name: asset.display_name.clone(),
            bytes,
        },
        edits,
        review,
        editing_time_ms,
        start,
    })
}
