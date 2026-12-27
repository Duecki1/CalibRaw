//! Importing preset files. A worker reads the picked files, saves them in the
//! preset folder and reads that folder again, so a large selection on a slow
//! device does not hold the UI.

use super::*;
use crate::app::effect_graphics::{left_out_message, staged_file_name, staged_files};
use crate::presets::PresetError;

/// Both preset formats in one import filter, so users see every preset file
/// at once. Some tools export `.XMP`; Linux pickers match case-sensitively.
const PRESET_IMPORT_EXTENSIONS: &[&str] = &["calibraw-preset", "xmp", "XMP"];

/// How long an import runs before the panel says so. Most take a few frames,
/// where a line that comes and goes would only make the list jump.
const PROGRESS_DELAY: Duration = Duration::from_millis(300);

/// A running import.
pub(super) struct PresetImport {
    receiver: mpsc::Receiver<Result<ImportOutcome, String>>,
    started: Instant,
    /// [`PresetState::revision`] when the import started.
    revision: u64,
}

/// A picked preset file.
struct PickedPreset {
    path: PathBuf,
    /// The name it was picked as, which the file at `path` may not have.
    name: PathBuf,
}

/// What an import did.
struct ImportOutcome {
    /// The preset folder afterwards.
    contents: PresetFolderContents,
    /// The groups of the imported presets, the first one's first.
    groups: Vec<String>,
    imported: usize,
    failures: Vec<String>,
    warnings: Vec<String>,
}

impl PresetState {
    /// Whether preset files can be picked for an import now.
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
}

impl CalibRawApp {
    pub(crate) fn choose_preset_files_to_import(&mut self) {
        if !self.presets.can_import() {
            return;
        }
        if self.caps().has_folders() {
            if self.ui.desktop_picker_receiver.is_some() {
                return;
            }
            let dialog = crate::platform::FileDialog::new()
                .add_filter(tr("Presets"), PRESET_IMPORT_EXTENSIONS);
            self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
                DesktopPickerEvent::PresetFiles(dialog.pick_files_on_worker())
            }));
        } else if let Err(error) = self.platform.open_preset_files() {
            self.report_error(ErrorKind::Presets, error);
        }
    }

    /// Imports the preset files at `paths`, which a desktop picker chose.
    pub(in crate::app) fn import_preset_files(&mut self, paths: Vec<PathBuf>) {
        self.start_preset_import(
            move || {
                Ok(paths
                    .into_iter()
                    .map(|path| PickedPreset {
                        name: path.clone(),
                        path,
                    })
                    .collect())
            },
            0,
            || {},
        );
    }

    /// Takes the preset files a platform picker staged, once no import runs.
    /// A later pick stays queued with the platform until then.
    pub(in crate::app) fn poll_staged_presets(&mut self) {
        while self.presets.import.is_none() {
            let Some(result) = self.platform.take_preset_files_result() else {
                return;
            };
            match result {
                crate::platform::StagedFilesResult::Staged { folder, left_out } => {
                    self.import_staged_presets(folder, left_out);
                }
                crate::platform::StagedFilesResult::Cancelled => {}
                crate::platform::StagedFilesResult::Failed(error) => {
                    self.report_preset_import_error(&error);
                }
            }
        }
    }

    /// Imports the files a platform picker copied into `folder`, then
    /// deletes the folder.
    fn import_staged_presets(&mut self, folder: PathBuf, left_out: usize) {
        let staged = folder.clone();
        self.start_preset_import(
            move || {
                Ok(staged_files(&staged)?
                    .into_iter()
                    .map(|path| PickedPreset {
                        name: staged_file_name(&path).into(),
                        path,
                    })
                    .collect())
            },
            left_out,
            move || {
                if let Err(error) = std::fs::remove_dir_all(&folder) {
                    log::warn!("could not delete the preset import folder: {error}");
                }
            },
        );
    }

    /// Imports the presets `source` names on a worker, then runs `cleanup`
    /// there. `left_out` counts the picked files it does not name.
    fn start_preset_import(
        &mut self,
        source: impl FnOnce() -> Result<Vec<PickedPreset>, String> + Send + 'static,
        left_out: usize,
        cleanup: impl FnOnce() + Send + 'static,
    ) {
        let folder = match self.presets.folder() {
            Ok(folder) => folder.to_owned(),
            Err(error) => {
                self.report_error(ErrorKind::Presets, error);
                return;
            }
        };
        let import = move || {
            let outcome = source()
                .and_then(|files| import_presets(&folder, &files))
                .map(|mut outcome| {
                    outcome.failures.extend(left_out_message(left_out));
                    outcome
                });
            cleanup();
            outcome
        };
        self.presets.import = Some(PresetImport {
            receiver: spawn_ui_worker(&self.egui_ctx, import),
            started: Instant::now(),
            revision: self.presets.revision,
        });
    }

    /// Lists the presets of a finished import.
    pub(in crate::app) fn poll_preset_import(&mut self) {
        let Some(import) = &self.presets.import else {
            return;
        };
        let result = match import.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(tr("its worker stopped unexpectedly").to_owned())
            }
        };
        let changed_meanwhile = import.revision != self.presets.revision;
        self.presets.import = None;
        let mut outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => {
                self.report_preset_import_error(&error);
                return;
            }
        };
        if changed_meanwhile {
            // The worker may have read the folder before that change.
            if let Err(error) = self.presets.reload() {
                outcome.failures.push(error);
            }
        } else {
            self.presets.install(std::mem::take(&mut outcome.contents));
        }
        // A phone's panel shows one group: the one that holds the import.
        if let Some(group) = outcome
            .groups
            .first()
            .and_then(|group| crate::presets::find_group(self.presets.groups(), group))
        {
            self.presets.panel_group = Some((group.to_owned(), 0));
        }
        self.presets.reveal_groups.append(&mut outcome.groups);
        self.report_preset_import(&outcome);
    }

    fn report_preset_import_error(&mut self, error: &str) {
        self.report_error(
            ErrorKind::Presets,
            tr_fmt("Could not import presets: {error}", &[("error", &error)]),
        );
    }

    fn report_preset_import(&mut self, outcome: &ImportOutcome) {
        let summary = if outcome.imported == 1 {
            tr_fmt("Imported {count} preset.", &[("count", &outcome.imported)])
        } else {
            tr_fmt("Imported {count} presets.", &[("count", &outcome.imported)])
        };
        let warning_text = outcome.warnings.join(" ");
        if outcome.failures.is_empty() {
            self.announce(if warning_text.is_empty() {
                summary
            } else {
                format!("{summary} {warning_text}")
            });
        } else {
            let mut message = format!("{summary} {}", outcome.failures.join(" · "));
            if !warning_text.is_empty() {
                message.push(' ');
                message.push_str(&warning_text);
            }
            self.report_error(ErrorKind::Presets, message);
        }
    }
}

/// Copies `files` into the preset folder `folder`. Imported presets whose
/// name is taken in their group get a numbered name. An XMP preset is
/// copied as an XMP, keeping settings CalibRaw cannot translate yet.
/// Settings without an equivalent are reported as warnings.
fn import_presets(folder: &Path, files: &[PickedPreset]) -> Result<ImportOutcome, String> {
    // Every file is compared with the presets saved before it, so the list
    // grows with the import instead of being read again for each file.
    let mut presets = read_preset_folder(folder)?.presets;
    let mut groups = Vec::new();
    let mut imported = 0;
    let mut failures = Vec::new();
    let mut warnings = Vec::new();
    for file in files {
        let label = file
            .name
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        match import_preset(folder, &presets, file) {
            Ok((stored, file_warnings)) => {
                imported += 1;
                let group = stored.preset.group();
                if crate::presets::find_group(&groups, group).is_none() {
                    groups.push(group.to_owned());
                }
                presets.push(stored);
                for warning in file_warnings {
                    log::warn!("{label}: {warning}");
                    warnings.push(format!("{label}: {warning}"));
                }
            }
            Err(error) => failures.push(format!("{label}: {error}")),
        }
    }
    Ok(ImportOutcome {
        contents: read_preset_folder(folder)?,
        groups,
        imported,
        failures,
        warnings,
    })
}

/// Saves the preset in `file` under a name that `presets` does not have.
/// Returns it with the warnings of an XMP translation.
fn import_preset(
    folder: &Path,
    presets: &[StoredPreset],
    file: &PickedPreset,
) -> Result<(StoredPreset, Vec<String>), PresetError> {
    let renamed = |preset: &Preset| preset.renamed(&unique_name(presets, preset), preset.group());
    if crate::presets::xmp::is_xmp_preset_file(&file.path) {
        let (import, source) =
            crate::presets::xmp::read_xmp_preset_file_as(&file.path, &file.name)?;
        let preset = renamed(&import.preset)?;
        let path = crate::presets::save_new_xmp_preset(folder, &preset, &source)?;
        Ok((StoredPreset { path, preset }, import.warnings))
    } else {
        let preset = renamed(&crate::presets::read_preset_file(&file.path)?)?;
        let path = crate::presets::save_new_preset(folder, &preset)?;
        Ok((StoredPreset { path, preset }, Vec::new()))
    }
}
