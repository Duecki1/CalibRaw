use super::super::*;
use crate::i18n::{tr, tr_fmt};

/// Copies `source_paths` into `folder` until `steps` are cancelled, as
/// [`LibraryState::start_raw_import`] says.
fn run_raw_import(
    source_paths: Vec<PathBuf>,
    root_folder: &Path,
    folder: &Path,
    steps: &JobSteps,
) -> RawImportResult {
    let mut result = RawImportResult::default();
    if let Err(error) = canonical_library_directory(root_folder, folder, true) {
        result.failures.push(error);
        return result;
    }

    let (companions, source_paths): (Vec<_>, Vec<_>) = source_paths
        .into_iter()
        .partition(|path| crate::sidecar::is_raw_companion_name(path) && path.is_file());
    let mut companions = PickedCompanions::new(companions);
    let mut seen_sources = HashSet::new();
    let mut undone = source_paths.len();

    for source in steps.each(source_paths) {
        let source_key = fs::canonicalize(&source).unwrap_or_else(|_| source.clone());
        if !seen_sources.insert(source_key) {
            result.ignored += 1;
        } else if source.is_dir() {
            match import_folder_into_library(&source, folder, steps) {
                Ok(destination) => result.imported_folders.push(destination),
                Err(_) if steps.cancelled() => continue,
                Err(error) => result.failures.push(error),
            }
        } else if !source.is_file() || !is_supported_image_path(&source) {
            result.ignored += 1;
        } else {
            match import_raw_into_folder(&source, folder, &mut companions, steps) {
                Ok(RawImportOutcome::Imported(destination)) => result.imported.push(destination),
                Ok(RawImportOutcome::AlreadyPresent) => result.already_present += 1,
                Err(_) if steps.cancelled() => continue,
                Err(error) => result.failures.push(error),
            }
        }
        undone -= 1;
    }
    result.cancelled = undone > 0;
    if !result.cancelled {
        result.without_photo = companions.without_photo();
    }
    result
}

impl LibraryState {
    pub(crate) fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub(crate) fn root_folder(&self) -> Option<&Path> {
        self.root_folder.as_deref()
    }

    /// The size of the photo file, where the library shows it.
    pub(crate) fn photo_file_bytes(&self, photo: &PhotoFile) -> Option<u64> {
        let index = self.filmstrip_index(&LibraryAssetId::Desktop(photo.clone()))?;
        Some(self.entries.get(index)?.asset.metadata.bytes)
    }

    pub(in crate::ui::library) fn file_action_in_progress(&self) -> bool {
        self.local_mutation_in_progress()
    }

    pub(in crate::ui::library) fn start_folder_operation(
        &mut self,
        operation: LibraryFolderOperation,
        context: &egui::Context,
    ) {
        if self.file_action_in_progress() {
            self.report(tr("Another library file action is still running."));
            return;
        }

        let status = folder_operation_progress_status(&operation);
        let operation_root = match &operation {
            LibraryFolderOperation::Create { root, .. }
            | LibraryFolderOperation::Copy { root, .. }
            | LibraryFolderOperation::Move { root, .. }
            | LibraryFolderOperation::Delete { root, .. } => root.clone(),
        };
        let action = FileAction::start(
            context,
            "calibraw-library-folder-operation",
            folder_operation_title(&operation),
            status.clone(),
            1,
            move |steps| LibraryFolderOperationCompletion {
                root: operation_root,
                result: run_folder_operation(operation, steps),
            },
        );
        match action {
            Ok(action) => {
                self.folder_operation = Some(action);
                self.status = status;
            }
            Err(error) => self.report(tr_fmt(
                "Could not start folder operation: {error}",
                &[("error", &error)],
            )),
        }
    }

    pub(in crate::ui::library) fn apply_folder_operation_result(
        &mut self,
        result: LibraryFolderOperationResult,
        context: &egui::Context,
    ) {
        match result {
            LibraryFolderOperationResult::Created(path) => {
                if let Some(parent) = path.parent() {
                    self.expanded_folders.insert(parent.to_path_buf());
                }
                self.status = tr_fmt("Created folder {path}", &[("path", &path.display())]);
            }
            LibraryFolderOperationResult::Copied {
                source,
                destination,
            } => {
                if let Some(parent) = destination.parent() {
                    self.expanded_folders.insert(parent.to_path_buf());
                }
                self.report(tr_fmt(
                    "Copied {source} to {destination}",
                    &[
                        ("source", &source.display()),
                        ("destination", &destination.display()),
                    ],
                ));
            }
            LibraryFolderOperationResult::Moved {
                source,
                destination,
            } => {
                if let Some(folder) = self.folder.as_mut() {
                    if let Ok(suffix) = folder.strip_prefix(&source) {
                        *folder = destination.join(suffix);
                        self.location = Some(folder.display().to_string());
                    }
                }
                let remapped_expanded = self
                    .expanded_folders
                    .drain()
                    .map(|folder| {
                        folder
                            .strip_prefix(&source)
                            .map(|suffix| destination.join(suffix))
                            .unwrap_or(folder)
                    })
                    .collect();
                self.expanded_folders = remapped_expanded;
                if let Some(parent) = destination.parent() {
                    self.expanded_folders.insert(parent.to_path_buf());
                }
                if self.folder_clipboard.as_ref().is_some_and(|clipboard| {
                    clipboard.mode == LibraryFolderClipboardMode::Cut && clipboard.path == source
                }) {
                    self.folder_clipboard = None;
                } else if let Some(clipboard) = self.folder_clipboard.as_mut() {
                    if let Ok(suffix) = clipboard.path.strip_prefix(&source) {
                        clipboard.path = destination.join(suffix);
                    }
                }
                let status = tr_fmt(
                    "Moved {source} to {destination}",
                    &[
                        ("source", &source.display()),
                        ("destination", &destination.display()),
                    ],
                );
                // The folder list shows a rename.
                if source.parent() == destination.parent() {
                    self.set_status(status);
                } else {
                    self.report(status);
                }
            }
            LibraryFolderOperationResult::Deleted(path) => {
                if let Some(folder) = self.folder.as_ref() {
                    if folder.starts_with(&path) {
                        let root = self.root_folder.as_deref();
                        let fallback = path
                            .parent()
                            .filter(|parent| root.is_some_and(|root| parent.starts_with(root)))
                            .map(Path::to_path_buf)
                            .or_else(|| self.root_folder.clone());
                        self.folder = fallback;
                        self.location = self
                            .folder
                            .as_ref()
                            .map(|folder| folder.display().to_string());
                        self.reset_folder_contents();
                    }
                }
                self.expanded_folders
                    .retain(|folder| !folder.starts_with(&path));
                if self
                    .folder_clipboard
                    .as_ref()
                    .is_some_and(|clipboard| clipboard.path.starts_with(&path))
                {
                    self.folder_clipboard = None;
                }
                self.report(tr_fmt(
                    "Deleted folder {path}",
                    &[("path", &path.display())],
                ));
            }
        }
        self.refresh(context);
    }

    /// Copies files and folders dropped onto the window into the shown folder.
    pub(crate) fn import_dropped_raws(
        &mut self,
        source_paths: Vec<PathBuf>,
        context: &egui::Context,
    ) {
        if self.file_action_in_progress() {
            self.report(tr("Another library file action is still running."));
            return;
        }
        let Some(folder) = self.folder.clone() else {
            self.report(tr("Open a library folder before dropping RAW files."));
            return;
        };
        let Some(root_folder) = self.root_folder.clone() else {
            self.report(tr("Open a top-level library folder before dropping items."));
            return;
        };
        if source_paths.is_empty() {
            return;
        }
        let item_count = source_paths.len();
        let status = if item_count == 1 {
            tr_fmt(
                "Importing {item_count} dropped item into {folder}…",
                &[("item_count", &item_count), ("folder", &folder.display())],
            )
        } else {
            tr_fmt(
                "Importing {item_count} dropped items into {folder}…",
                &[("item_count", &item_count), ("folder", &folder.display())],
            )
        };
        self.start_raw_import(source_paths, root_folder, folder, status, context);
    }

    /// Copies photos chosen in Import Photos, with any sidecars chosen beside
    /// them, into `folder`, a folder of the open library.
    pub(crate) fn import_picked_photos(
        &mut self,
        source_paths: Vec<PathBuf>,
        folder: PathBuf,
        context: &egui::Context,
    ) {
        if self.file_action_in_progress() {
            self.report(tr("Another library file action is still running."));
            return;
        }
        let Some(root_folder) = self.root_folder.clone() else {
            return;
        };
        if source_paths.is_empty() {
            return;
        }
        let count = source_paths
            .iter()
            .filter(|path| !crate::sidecar::is_raw_companion_name(path))
            .count();
        let status = if count == 1 {
            tr_fmt(
                "Importing {count} photo into {folder}…",
                &[("count", &count), ("folder", &folder.display())],
            )
        } else {
            tr_fmt(
                "Importing {count} photos into {folder}…",
                &[("count", &count), ("folder", &folder.display())],
            )
        };
        self.start_raw_import(source_paths, root_folder, folder, status, context);
    }

    /// Copies `source_paths`, photos and folders, into `folder` of the library
    /// at `root_folder` on a worker that [`Self::poll_dropped_raw_import`]
    /// collects; `status` shows meanwhile. Photos bring their edits and XMP
    /// ([`import_raw_into_folder`]); sidecars among `source_paths` go with the
    /// photo they are named after.
    fn start_raw_import(
        &mut self,
        source_paths: Vec<PathBuf>,
        root_folder: PathBuf,
        folder: PathBuf,
        status: String,
        context: &egui::Context,
    ) {
        let items = source_paths
            .iter()
            .filter(|path| !crate::sidecar::is_raw_companion_name(path))
            .count();
        let action = FileAction::start(
            context,
            "calibraw-library-drop-import",
            tr("Importing photos"),
            status.clone(),
            items,
            move |steps| run_raw_import(source_paths, &root_folder, &folder, steps),
        );
        match action {
            Ok(action) => {
                self.raw_import = Some(action);
                self.status = status;
            }
            Err(error) => self.report(tr_fmt(
                "Could not start RAW import: {error}",
                &[("error", &error)],
            )),
        }
    }

    pub(crate) fn open_folder(&mut self, folder: PathBuf, context: &egui::Context) {
        self.folder_sidebar_open = true;
        self.open_folder_at(folder.clone(), folder, context);
    }

    pub(crate) fn restore_folder(
        &mut self,
        root: PathBuf,
        selected: Option<PathBuf>,
        context: &egui::Context,
    ) {
        let selected = selected
            .filter(|folder| folder.is_dir() && folder.starts_with(&root))
            .unwrap_or_else(|| root.clone());
        self.open_folder_at(root, selected, context);
    }

    pub(in crate::ui::library) fn open_folder_at(
        &mut self,
        root: PathBuf,
        folder: PathBuf,
        context: &egui::Context,
    ) {
        let folder_changed = self.folder.as_ref() != Some(&folder);
        let root_changed = self.root_folder.as_ref() != Some(&root);
        if root_changed {
            self.folder_clipboard = None;
            self.folder_name_dialog = None;
            self.folder_delete_confirmation = None;
            self.folder_move_confirmation = None;
        }
        self.root_folder = Some(root.clone());
        self.location = Some(folder.display().to_string());
        self.folder = Some(folder.clone());
        self.folder_tree = Some(LibraryFolderNode::empty(root.clone()));
        self.expanded_folders.clear();
        self.expand_to(&root, &folder);
        if folder_changed {
            self.reset_folder_contents();
        }
        self.refresh(context);
    }

    /// Expands `folder` and the folders of the tree of `root` it is in.
    fn expand_to(&mut self, root: &Path, folder: &Path) {
        let mut ancestor = Some(folder);
        while let Some(path) = ancestor.filter(|path| path.starts_with(root)) {
            self.expanded_folders.insert(path.to_path_buf());
            if path == root {
                break;
            }
            ancestor = path.parent();
        }
    }

    /// Shows `folder` in the tree open now where it has it, and opens the tree
    /// of `root` otherwise. Returns whether another folder is now shown.
    pub(crate) fn show_folder_below(
        &mut self,
        root: PathBuf,
        folder: PathBuf,
        context: &egui::Context,
    ) -> bool {
        match self.root_folder.clone() {
            Some(open) if folder.starts_with(&open) => {
                self.expand_to(&open, &folder);
                self.select_folder(folder, context)
            }
            _ => {
                self.open_folder_at(root, folder, context);
                true
            }
        }
    }

    pub(crate) fn select_folder(&mut self, folder: PathBuf, context: &egui::Context) -> bool {
        let Some(root) = self.root_folder.as_ref() else {
            return false;
        };
        if !folder.starts_with(root) || self.folder.as_ref() == Some(&folder) {
            return false;
        }

        self.location = Some(folder.display().to_string());
        self.folder = Some(folder);
        self.reset_folder_contents();
        self.refresh(context);
        true
    }
}
