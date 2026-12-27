//! Notices photos that other programs added, changed or removed in the shown
//! folder, such as the file an external editor saves beside the original.
//! Coming back to the window lists the folder once on a thread; only a listing
//! that differs from the one the last scan saw scans the folder again. A file
//! still being written then is noticed at the next return.

use super::*;

/// The listing check of the shown folder.
#[derive(Default)]
pub(in crate::ui::library) struct FolderCheck {
    /// The window has lost the focus.
    away: bool,
    due: bool,
    /// A library job runs, such as one that creates virtual copies.
    library_job: bool,
    /// What the last scan listed; `None` once a scan failed, so that the
    /// folder is scanned as soon as it can be listed again.
    scanned: Option<FolderListing>,
    /// The generation a running check lists for, and its result.
    running: Option<(u64, mpsc::Receiver<FolderListing>)>,
    /// The scan a check started, which keeps the photos on screen in place.
    rescan: Option<u64>,
    /// Photos moved in the filmstrip by such a scan.
    filmstrip_moved: bool,
}

impl FolderCheck {
    /// Records what the current scan listed, or that it failed.
    pub(super) fn set_scanned(&mut self, listing: Option<FolderListing>) {
        self.scanned = listing;
    }

    /// A scan that starts now lists the folder itself.
    pub(super) fn clear_due(&mut self) {
        self.due = false;
    }
}

impl LibraryState {
    /// Asks for a check when the window gets the focus back. Called in every
    /// frame, whichever tab is open. The events are read, not the focus of the
    /// frame: eframe draws no frame while the window is minimised, but keeps
    /// the events of that time for the next one (`update_logic_only`).
    /// `library_job`: whether a library job runs, which a check waits for.
    pub(crate) fn note_window_focus(&mut self, context: &egui::Context, library_job: bool) {
        let check = &mut self.folder_check;
        check.library_job = library_job;
        context.input(|input| {
            for event in &input.events {
                if let egui::Event::WindowFocused(focused) = event {
                    check.due |= *focused && check.away;
                    check.away = !focused;
                }
            }
        });
    }

    /// Scans the folder again when a finished check found it changed, and
    /// starts the check that is due once no scan or file operation runs.
    pub(super) fn poll_folder_check(&mut self, context: &egui::Context) {
        if let Some((generation, listing)) = self.folder_check.running.as_ref() {
            let current = *generation == self.generation.load(Ordering::Acquire);
            match listing.try_recv() {
                Err(mpsc::TryRecvError::Empty) if current => return,
                Ok(listing) if current && self.folder_check.scanned != Some(listing) => {
                    self.folder_check.running = None;
                    if self.photo_files_in_use() {
                        self.folder_check.due = true;
                    } else {
                        self.refresh(context);
                        self.folder_check.rescan = Some(self.generation.load(Ordering::Acquire));
                    }
                }
                // Unchanged, for another scan, or a folder that could not be
                // listed, which keeps its photos on screen.
                _ => self.folder_check.running = None,
            }
        }
        self.start_folder_check(context);
    }

    /// Whether the app itself may be adding, moving or removing photos.
    fn photo_files_in_use(&self) -> bool {
        self.folder_check.library_job || self.local_mutation_in_progress()
    }

    fn start_folder_check(&mut self, context: &egui::Context) {
        if !self.folder_check.due || self.scanning || self.photo_files_in_use() {
            return;
        }
        let Some(folder) = self.folder.clone() else {
            return;
        };
        self.folder_check.due = false;
        let include_subfolders = self.view.include_subfolders;
        let generation = self.generation.load(Ordering::Acquire);
        let cancellation = Arc::clone(&self.generation);
        let repaint = context.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        match std::thread::Builder::new()
            .name("calibraw-library-check".to_owned())
            .spawn(move || {
                match list_folder(&folder, include_subfolders, || {
                    cancellation.load(Ordering::Acquire) != generation
                }) {
                    Ok(Some(listing)) => {
                        let _ = sender.send(listing);
                    }
                    Ok(None) => {}
                    Err(error) => log::warn!("could not check the library folder: {error}"),
                }
                drop(sender);
                repaint.request_repaint();
            }) {
            Ok(_) => self.folder_check.running = Some((generation, receiver)),
            Err(error) => log::warn!("could not start the library folder check: {error}"),
        }
    }

    /// Keeps the grid and the filmstrip where they are when the photos moved
    /// by the scan of `generation`, if a check started it.
    pub(super) fn keep_place_after_check(&mut self, generation: u64, first: bool) {
        if self.folder_check.rescan != Some(generation) {
            return;
        }
        self.folder_check.filmstrip_moved = true;
        if first {
            self.grid_anchor.hold();
        } else {
            self.grid_anchor.hold_again();
        }
    }

    /// Whether the filmstrip has to centre on the open photo again.
    pub(crate) fn take_filmstrip_moved(&mut self) -> bool {
        std::mem::take(&mut self.folder_check.filmstrip_moved)
    }
}
