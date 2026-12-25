//! Importing `.cube` files. A worker reads and checks the picked files and
//! copies them into the library or the linked folder, so a large selection on
//! a slow drive does not hold the UI; the UI thread then lists them.
use super::*;
use crate::app::effect_graphics::{left_out_message, staged_file_name, staged_files};

/// How long an import runs before the card says so. Most take a few frames,
/// where a line that comes and goes would only make the list jump.
const PROGRESS_DELAY: Duration = Duration::from_millis(300);

/// What the files an open picker returns are for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ImportRequest {
    /// Apply the first imported LUT to the open photo.
    apply: bool,
    /// The folder of the linked LUT folder to copy them into; `None` for the
    /// library.
    folder: Option<String>,
}

/// A running import.
pub(super) struct LutImport {
    receiver: mpsc::Receiver<Result<ImportOutcome, String>>,
    started: Instant,
    apply: bool,
}

/// A picked `.cube` file.
struct PickedLut {
    path: PathBuf,
    /// The file name it was picked as, which the file at `path` may not have.
    name: String,
}

struct ImportOutcome {
    imported: ImportedLuts,
    failures: Vec<String>,
}

enum ImportedLuts {
    /// Stored, but not listed yet.
    Library(Vec<LutEntry>),
    /// Paths in the linked folder.
    Folder(Vec<String>),
}

/// Where an import copies the files.
enum ImportDestination {
    Library(LutStore),
    Folder(LutFolder, String),
}

impl LutState {
    /// Whether `.cube` files can be picked for an import now.
    pub(crate) fn can_import(&self) -> bool {
        self.is_available() && self.import.is_none()
    }

    /// Whether an import has run long enough to show it. Asks for the frame
    /// that shows it.
    pub(crate) fn shows_import_progress(&self, ctx: &egui::Context) -> bool {
        let Some(import) = &self.import else {
            return false;
        };
        let remaining = PROGRESS_DELAY.saturating_sub(import.started.elapsed());
        if !remaining.is_zero() {
            ctx.request_repaint_after(remaining);
        }
        remaining.is_zero()
    }

    fn import_destination(&self, request: &ImportRequest) -> Option<ImportDestination> {
        match (&request.folder, self.linked_folder()) {
            (Some(path), Some(folder)) => {
                Some(ImportDestination::Folder(folder.clone(), path.clone()))
            }
            _ => self.store().map(ImportDestination::Library),
        }
    }
}

impl CalibRawApp {
    /// Asks for `.cube` files to add where the LUT card's browser is: the
    /// folder it shows, if files can be added there, or else the library. The
    /// first one becomes the open photo's LUT.
    pub(crate) fn import_luts_for_photo(&mut self) {
        let folder = self
            .luts
            .import_folder(&self.luts.browser)
            .map(str::to_owned);
        self.choose_lut_files_to_import(ImportRequest {
            apply: true,
            folder,
        });
    }

    /// Asks for `.cube` files to add to the library.
    pub(crate) fn import_luts_to_library(&mut self) {
        self.choose_lut_files_to_import(ImportRequest::default());
    }

    fn choose_lut_files_to_import(&mut self, request: ImportRequest) {
        if !self.luts.can_import() {
            return;
        }
        if self.caps().has_folders() {
            if self.ui.desktop_picker_receiver.is_some() {
                return;
            }
            let dialog = crate::platform::FileDialog::new().add_filter(tr("3D LUTs"), &["cube"]);
            self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
                DesktopPickerEvent::LutFiles(dialog.pick_files_on_worker())
            }));
        } else if let Err(error) = self.platform.open_lut_files() {
            self.report_error(ErrorKind::Luts, error);
            return;
        }
        self.luts.import_request = request;
    }

    /// Imports the `.cube` files at `paths`, which a desktop picker chose;
    /// `None` when it was cancelled.
    pub(in crate::app) fn lut_files_picked(&mut self, paths: Option<Vec<PathBuf>>) {
        let Some(paths) = paths else {
            self.luts.import_request = ImportRequest::default();
            return;
        };
        self.start_lut_import(
            move || {
                Ok(paths
                    .into_iter()
                    .map(|path| PickedLut {
                        name: path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        path,
                    })
                    .collect())
            },
            0,
            || {},
        );
    }

    /// Takes the `.cube` files a platform picker staged, once no import runs.
    /// A later pick stays queued with the platform until then.
    pub(in crate::app) fn poll_staged_luts(&mut self) {
        while self.luts.import.is_none() {
            let Some(result) = self.platform.take_lut_files_result() else {
                return;
            };
            match result {
                crate::platform::StagedFilesResult::Staged { folder, left_out } => {
                    self.import_staged_luts(folder, left_out);
                }
                crate::platform::StagedFilesResult::Cancelled => {
                    self.luts.import_request = ImportRequest::default();
                }
                crate::platform::StagedFilesResult::Failed(error) => {
                    self.luts.import_request = ImportRequest::default();
                    self.report_lut_import_error(&error);
                }
            }
        }
    }

    /// Imports the files a platform picker copied into `folder`, then deletes
    /// the folder.
    fn import_staged_luts(&mut self, folder: PathBuf, left_out: usize) {
        let staged = folder.clone();
        self.start_lut_import(
            move || {
                Ok(staged_files(&staged)?
                    .into_iter()
                    .map(|path| PickedLut {
                        name: staged_file_name(&path),
                        path,
                    })
                    .collect())
            },
            left_out,
            move || {
                if let Err(error) = std::fs::remove_dir_all(&folder) {
                    log::warn!("could not delete the LUT import folder: {error}");
                }
            },
        );
    }

    /// Imports the LUTs `source` names on a worker, then runs `cleanup` there.
    /// `left_out` counts the picked files it does not name.
    fn start_lut_import(
        &mut self,
        source: impl FnOnce() -> Result<Vec<PickedLut>, String> + Send + 'static,
        left_out: usize,
        cleanup: impl FnOnce() + Send + 'static,
    ) {
        let request = std::mem::take(&mut self.luts.import_request);
        let destination = self.luts.import_destination(&request);
        let import = move || {
            let outcome = destination
                .ok_or_else(|| tr("the LUT library is not available").to_owned())
                .and_then(|destination| Ok(import_luts(&destination, &source()?)))
                .map(|mut outcome| {
                    outcome.failures.extend(left_out_message(left_out));
                    outcome
                });
            cleanup();
            outcome
        };
        self.luts.import = Some(LutImport {
            receiver: spawn_ui_worker(&self.egui_ctx, import),
            started: Instant::now(),
            apply: request.apply,
        });
    }

    /// Lists the LUTs of a finished import.
    pub(super) fn poll_lut_import(&mut self) {
        let Some(import) = &self.luts.import else {
            return;
        };
        let result = match import.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(tr("its worker stopped unexpectedly").to_owned())
            }
        };
        let apply = import.apply && self.develop.loaded_raw.is_some();
        self.luts.import = None;
        let ImportOutcome { imported, failures } = match result {
            Ok(outcome) => outcome,
            Err(error) => {
                self.report_lut_import_error(&error);
                return;
            }
        };
        let (count, first) = match imported {
            ImportedLuts::Library(stored) => match self.luts.add_imported(stored) {
                Ok(entries) => (
                    entries.len(),
                    entries.first().map(|entry| LutRef::Imported(entry.id)),
                ),
                Err(error) => {
                    self.report_lut_import_error(&error);
                    return;
                }
            },
            ImportedLuts::Folder(paths) => {
                // Also lists files added to the folder by other programs, and
                // the imported ones again if a scan passed them already.
                self.refresh_lut_folder();
                (paths.len(), paths.into_iter().next().map(LutRef::File))
            }
        };
        if apply && first.is_some() {
            self.select_look_lut(first);
        }
        let summary = if count == 1 {
            tr_fmt("Imported {count} LUT.", &[("count", &count)])
        } else {
            tr_fmt("Imported {count} LUTs.", &[("count", &count)])
        };
        if failures.is_empty() {
            self.ui.notice = Some(summary);
        } else {
            self.report_error(
                ErrorKind::Luts,
                format!("{summary} {}", failures.join(" · ")),
            );
        }
    }

    fn report_lut_import_error(&mut self, error: &str) {
        self.report_error(
            ErrorKind::Luts,
            tr_fmt("Could not import LUTs: {error}", &[("error", &error)]),
        );
    }
}

fn import_luts(destination: &ImportDestination, files: &[PickedLut]) -> ImportOutcome {
    let mut failures = Vec::new();
    let mut note_failure = |file: &PickedLut, error: LutLibraryError| {
        failures.push(format!("{}: {error}", file.name));
    };
    let imported = match destination {
        ImportDestination::Library(store) => {
            let mut stored = Vec::new();
            for file in files {
                match store.import_file(&file.path, &file.name) {
                    Ok(entry) => stored.push(entry),
                    Err(error) => note_failure(file, error),
                }
            }
            ImportedLuts::Library(stored)
        }
        ImportDestination::Folder(folder, path) => {
            let mut added = Vec::new();
            for file in files {
                match folder.add_file(path, &file.path, &file.name) {
                    Ok(path) => added.push(path),
                    Err(error) => note_failure(file, error),
                }
            }
            ImportedLuts::Folder(added)
        }
    };
    ImportOutcome { imported, failures }
}
