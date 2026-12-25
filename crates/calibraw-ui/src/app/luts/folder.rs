//! The linked LUT folder: choosing and scanning it, and finding the open
//! photo's LUT in it.
//!
//! Workers do everything that reaches the folder
//! (`calibraw_core::luts::LutFolder`); the UI thread shows the LUTs known so
//! far and polls their results.
use super::*;
use crate::luts::FolderScan;
use std::sync::atomic::{AtomicUsize, Ordering};

/// How often a running search shows its progress.
const SEARCH_REPAINT: Duration = Duration::from_millis(100);

pub(super) struct LinkedLutFolder {
    folder: LutFolder,
    scanning: Option<mpsc::Receiver<Result<FolderScan, LutLibraryError>>>,
    /// The folder may have changed since the running scan passed it: scan it
    /// again afterwards.
    scan_again: bool,
    /// What the last scan left out, or why it failed.
    scanned: Result<FolderScan, String>,
    search: Option<LutSearch>,
}

impl Drop for LinkedLutFolder {
    fn drop(&mut self) {
        self.folder.close();
    }
}

impl LinkedLutFolder {
    pub(super) fn folder(&self) -> &LutFolder {
        &self.folder
    }
}

/// A search of every file of the folder for one LUT.
struct LutSearch {
    id: LutId,
    progress: Arc<SearchProgress>,
    receiver: mpsc::Receiver<Result<Option<Arc<CubeLut>>, LutLibraryError>>,
}

impl Drop for LutSearch {
    fn drop(&mut self) {
        self.progress.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Default)]
struct SearchProgress {
    read: AtomicUsize,
    total: AtomicUsize,
    cancelled: AtomicBool,
}

/// What Settings shows of the linked folder.
pub(crate) struct LutFolderStatus<'a> {
    pub(crate) luts: usize,
    pub(crate) scanning: bool,
    /// What the last scan left out, or why it failed.
    pub(crate) scanned: &'a Result<FolderScan, String>,
}

impl LutState {
    pub(crate) fn linked_folder(&self) -> Option<&LutFolder> {
        self.folder.as_ref().map(LinkedLutFolder::folder)
    }

    /// Whether the folder is being listed, so a LUT not known in it yet may
    /// still be found.
    pub(super) fn is_scanning_folder(&self) -> bool {
        self.folder
            .as_ref()
            .is_some_and(|linked| linked.scanning.is_some())
    }

    pub(crate) fn folder_status(&self) -> Option<LutFolderStatus<'_>> {
        self.folder.as_ref().map(|linked| LutFolderStatus {
            luts: linked.folder.files().len(),
            scanning: linked.scanning.is_some(),
            scanned: &linked.scanned,
        })
    }

    /// The folder of the linked folder that an import from the LUT card adds
    /// files to: the one its `browser` shows. `None` for the library.
    pub(crate) fn import_folder<'a>(&self, browser: &'a LutBrowser) -> Option<&'a str> {
        self.linked_folder().filter(|folder| folder.can_add())?;
        browser.folder()
    }

    /// How far the search for the photo's LUT is, 0–1.
    pub(crate) fn search_progress(&self) -> Option<f32> {
        let progress = &self.folder.as_ref()?.search.as_ref()?.progress;
        let total = progress.total.load(Ordering::Relaxed).max(1);
        Some(progress.read.load(Ordering::Relaxed) as f32 / total as f32)
    }

    pub(crate) fn cancel_search(&mut self) {
        if let Some(linked) = &mut self.folder {
            linked.search = None;
        }
    }

    /// Ends a search for a LUT other than `wanted`, the photo's.
    pub(super) fn end_other_search(&mut self, wanted: Option<LutId>) {
        if let Some(linked) = &mut self.folder {
            linked.search = linked
                .search
                .take()
                .filter(|search| Some(search.id) == wanted);
        }
    }
}

impl CalibRawApp {
    /// Asks for the folder whose LUTs to use where they are: a native folder
    /// dialog, or the platform's picker.
    pub(crate) fn choose_lut_folder(&mut self) {
        if !self.caps().has_folders() {
            if let Err(error) = self.platform.open_lut_folder_picker() {
                self.report_error(ErrorKind::Luts, error);
            }
            return;
        }
        if self.ui.desktop_picker_receiver.is_some() {
            return;
        }
        let mut dialog = crate::platform::FileDialog::new();
        if let Some(folder) = &self.preferences.lut_folder {
            dialog = dialog.set_directory(&folder.location);
        }
        self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
            DesktopPickerEvent::LutFolder(dialog.pick_folder_on_worker())
        }));
    }

    /// Links the folder a desktop dialog chose.
    pub(in crate::app) fn lut_folder_picked(&mut self, folder: &Path) {
        let Some(location) = folder.to_str() else {
            self.report_error(
                ErrorKind::Luts,
                tr("The folder's path contains characters CalibRaw cannot save."),
            );
            return;
        };
        let label = folder
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(location);
        self.replace_lut_folder(Some(LutFolderSetting {
            location: location.to_owned(),
            label: label.to_owned(),
        }));
    }

    /// Links the folder the platform's picker returned.
    pub(in crate::app) fn poll_picked_lut_folder(&mut self) {
        while let Some(pick) = self.platform.take_lut_folder_pick() {
            match pick {
                crate::platform::FolderPick::Picked(folder) => {
                    self.replace_lut_folder(Some(LutFolderSetting {
                        location: folder.tree_uri,
                        label: folder.label,
                    }));
                }
                crate::platform::FolderPick::Cancelled => {}
                crate::platform::FolderPick::Failed(error) => {
                    self.report_error(ErrorKind::Luts, error);
                }
            }
        }
    }

    /// Stops using the linked folder. Its files stay as they are, and photos
    /// keep the LUTs chosen from it.
    pub(crate) fn unlink_lut_folder(&mut self) {
        self.replace_lut_folder(None);
    }

    fn replace_lut_folder(&mut self, folder: Option<LutFolderSetting>) {
        let previous = std::mem::replace(&mut self.preferences.lut_folder, folder);
        if !self.persist_performance_settings() {
            self.preferences.lut_folder = previous;
            return;
        }
        let kept = self.preferences.lut_folder.as_ref();
        if let Some(previous) =
            previous.filter(|previous| kept.is_none_or(|kept| kept.location != previous.location))
        {
            let platform = Arc::clone(&self.platform);
            // Reaches the system's list of grants, so not on this thread.
            std::thread::spawn(move || {
                if let Err(error) = platform.release_lut_folder(&previous.location) {
                    log::warn!("{error}");
                }
            });
        }
        self.open_lut_folder();
    }

    /// Opens the folder the settings name and lists it.
    pub(in crate::app) fn open_lut_folder(&mut self) {
        self.luts.folder = None;
        self.luts.browser = LutBrowser::default();
        let Some(setting) = &self.preferences.lut_folder else {
            return;
        };
        let Some(store) = self.luts.store().filter(|_| self.caps().lut_folder) else {
            return;
        };
        let source = self.platform.lut_folder_source(&setting.location);
        self.luts.folder = Some(LinkedLutFolder {
            folder: LutFolder::new(setting.location.clone(), source, store),
            scanning: None,
            scan_again: false,
            scanned: Ok(FolderScan::default()),
            search: None,
        });
        self.refresh_lut_folder();
    }

    /// Lists the linked folder again on a worker.
    pub(crate) fn refresh_lut_folder(&mut self) {
        let Some(linked) = &mut self.luts.folder else {
            return;
        };
        if linked.scanning.is_some() {
            linked.scan_again = true;
            return;
        }
        let folder = linked.folder.clone();
        let ctx = self.egui_ctx.clone();
        linked.scanning = Some(spawn_ui_worker(&self.egui_ctx, move || {
            // The LUTs of the last scan show while a slow drive is listed.
            folder.restore();
            ctx.request_repaint();
            folder.rescan()
        }));
    }

    /// Takes the results of the folder's workers.
    pub(super) fn poll_lut_folder(&mut self) {
        self.poll_lut_folder_scan();
        self.poll_lut_search();
    }

    fn poll_lut_folder_scan(&mut self) {
        let Some(linked) = &mut self.luts.folder else {
            return;
        };
        let Some(result) = linked.scanning.as_ref().and_then(finished) else {
            return;
        };
        linked.scanning = None;
        linked.scanned = result.map_err(|error| {
            log::warn!("could not list the LUT folder: {error}");
            error.to_string()
        });
        if std::mem::take(&mut linked.scan_again) {
            self.refresh_lut_folder();
            return;
        }
        // The photo's LUT may be known now.
        if self.look_lut_is_missing() {
            self.read_look_lut_table();
        }
    }

    /// Reads every file of the linked folder that was not read yet, looking
    /// for the open photo's LUT.
    pub(crate) fn search_lut_folder(&mut self) {
        let Some(id) = self.develop.look_lut.as_ref().map(|look| look.id) else {
            return;
        };
        let Some(linked) = &mut self.luts.folder else {
            return;
        };
        let folder = linked.folder.clone();
        let progress = Arc::new(SearchProgress::default());
        let shared = Arc::clone(&progress);
        linked.search = Some(LutSearch {
            id,
            progress,
            receiver: spawn_ui_worker(&self.egui_ctx, move || {
                folder.search(id, &shared.cancelled, |read, total| {
                    shared.read.store(read, Ordering::Relaxed);
                    shared.total.store(total, Ordering::Relaxed);
                })
            }),
        });
    }

    fn poll_lut_search(&mut self) {
        let Some(linked) = &mut self.luts.folder else {
            return;
        };
        let Some(search) = &linked.search else {
            return;
        };
        let Some(result) = finished(&search.receiver) else {
            self.egui_ctx.request_repaint_after(SEARCH_REPAINT);
            return;
        };
        linked.search = None;
        // A search whose photo closed or changed its LUT was ended with it.
        let Some(look) = &self.develop.look_lut else {
            return;
        };
        match result {
            Ok(Some(table)) => {
                self.develop.look_lut_table = Some(table);
                self.sync_preview_look();
            }
            Ok(None) => {
                self.ui.notice = Some(tr_fmt(
                    "The LUT “{name}” is not in the LUT folder.",
                    &[("name", &look.name)],
                ));
            }
            Err(error) => self.report_error(
                ErrorKind::Luts,
                tr_fmt(
                    "Could not search the LUT folder: {error}",
                    &[("error", &error)],
                ),
            ),
        }
    }
}
