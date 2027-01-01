//! Folders pinned to the top of the library's folder list, of either kind of
//! storage. They are app settings: nothing is written into the folders.

use super::*;
use crate::i18n::tr;
use crate::performance_settings::PinnedFolder;
use egui_phosphor::bold;
use moduwu_design::MenuItem;

const MAX_PINNED_FOLDERS: usize = 50;
/// The bytes of all pinned paths together. The settings file holds them, which
/// is not read beyond 64 KiB.
const MAX_PINNED_BYTES: usize = 16 * 1024;

/// The pinned folders, in the order they were pinned.
#[derive(Debug, Default)]
pub(super) struct PinnedFolders {
    folders: Vec<PinnedFolder>,
    /// Changed since [`Self::take_changed`].
    changed: bool,
}

impl PinnedFolders {
    pub(super) fn new(saved: Vec<PinnedFolder>) -> Self {
        let mut pinned = Self::default();
        for folder in saved {
            if !pinned.contains(&folder) && pinned.has_room_for(&folder) {
                pinned.folders.push(folder);
            }
        }
        pinned
    }

    pub(super) fn contains(&self, folder: &PinnedFolder) -> bool {
        self.folders.iter().any(|pinned| pinned.is_same(folder))
    }

    /// Whether the settings can hold `folder` as well. They are text, so a
    /// path that is not cannot be pinned.
    fn has_room_for(&self, folder: &PinnedFolder) -> bool {
        let used: usize = self.folders.iter().filter_map(PinnedFolder::bytes).sum();
        self.folders.len() < MAX_PINNED_FOLDERS
            && folder
                .bytes()
                .is_some_and(|bytes| used + bytes <= MAX_PINNED_BYTES)
    }

    fn toggle(&mut self, folder: PinnedFolder) {
        if self.contains(&folder) {
            self.folders.retain(|pinned| !pinned.is_same(&folder));
        } else if self.has_room_for(&folder) {
            self.folders.push(folder);
        } else {
            return;
        }
        self.changed = true;
    }

    /// Follows a folder that was moved or renamed below the top-level folder
    /// `root`, and lets go of a deleted one.
    pub(super) fn follow(&mut self, root: &Path, result: &LibraryFolderOperationResult) {
        let before = self.folders.clone();
        match result {
            LibraryFolderOperationResult::Moved {
                source,
                destination,
            } => {
                let moved = |path: &mut PathBuf| {
                    if let Ok(below) = path.strip_prefix(source) {
                        // Joining an empty path would leave a trailing separator.
                        *path = if below.as_os_str().is_empty() {
                            destination.clone()
                        } else {
                            destination.join(below)
                        };
                    }
                };
                for folder in &mut self.folders {
                    if let PinnedFolder::Local { root: top, path } = folder {
                        moved(top);
                        moved(path);
                        // Moved out of the tree it was pinned in.
                        if !path.starts_with(&*top) {
                            *top = root.to_path_buf();
                        }
                    }
                }
                // Another pin may have pointed there, at a folder that was gone.
                let mut seen: Vec<PinnedFolder> = Vec::new();
                self.folders.retain(|folder| {
                    let keep = folder.bytes().is_some()
                        && !seen.iter().any(|earlier| earlier.is_same(folder));
                    if keep {
                        seen.push(folder.clone());
                    }
                    keep
                });
            }
            LibraryFolderOperationResult::Deleted(deleted) => self.folders.retain(
                |folder| !matches!(folder, PinnedFolder::Local { path, .. } if path.starts_with(deleted)),
            ),
            LibraryFolderOperationResult::Created(_)
            | LibraryFolderOperationResult::Copied { .. } => {}
        }
        self.changed |= self.folders != before;
    }

    /// Lets go of the folders of a linked folder that was unlinked.
    fn forget_linked_folder(&mut self, key: &str) {
        let before = self.folders.len();
        self.folders
            .retain(|folder| !matches!(folder, PinnedFolder::Media { root, .. } if root == key));
        self.changed |= self.folders.len() != before;
    }
}

impl LibraryState {
    pub(crate) fn pinned_folders(&self) -> &[PinnedFolder] {
        &self.pinned.folders
    }

    /// Whether the pinned folders changed since the last call, for the app to
    /// save them.
    pub(crate) fn take_pinned_folders_changed(&mut self) -> bool {
        std::mem::take(&mut self.pinned.changed)
    }

    pub(crate) fn forget_pinned_linked_folder(&mut self, key: &str) {
        self.pinned.forget_linked_folder(key);
    }

    pub(super) fn toggle_pinned_folder(&mut self, folder: PinnedFolder) {
        self.pinned.toggle(folder);
    }

    /// The folder shown, where it can be pinned.
    pub(super) fn shown_folder(&self) -> Option<PinnedFolder> {
        if self.platform.caps().has_folders() {
            PinnedFolder::local(self.root_folder.as_deref()?, self.folder.as_deref()?)
        } else {
            PinnedFolder::media(&self.media.root, &self.media.folder)
        }
    }
}

/// The menu item that pins `folder`, or unpins a pinned one. Returns whether
/// it was chosen.
pub(super) fn pin_menu_item(ui: &mut Ui, pinned: &PinnedFolders, folder: &PinnedFolder) -> bool {
    let (enabled, item) = if pinned.contains(folder) {
        let item = MenuItem::new(tr("Unpin folder")).icon(bold::PUSH_PIN_SLASH);
        (true, item)
    } else {
        let item = MenuItem::new(tr("Pin folder")).icon(bold::PUSH_PIN);
        (pinned.has_room_for(folder), item)
    };
    let chosen = ui.add_enabled(enabled, item).clicked();
    if chosen {
        ui.close();
    }
    chosen
}

/// A pinned folder as the folder list shows it.
pub(super) struct PinnedRow<'a> {
    pub(super) folder: &'a PinnedFolder,
    pub(super) name: String,
    /// Told apart by it from another pinned folder of the same name.
    pub(super) parent: Option<String>,
    /// Where it is, shown on hover.
    pub(super) location: String,
    pub(super) selected: bool,
    pub(super) enabled: bool,
    /// Whether its linked folder could be reached when last scanned.
    pub(super) available: bool,
}

pub(super) enum PinnedRowAction {
    Open(PinnedFolder),
    Unpin(PinnedFolder),
}

/// The pinned folders above the folder list; nothing without any.
pub(super) fn show_pinned_folders(ui: &mut Ui, rows: &[PinnedRow<'_>]) -> Option<PinnedRowAction> {
    if rows.is_empty() {
        return None;
    }
    let mut requested = None;
    ui.weak(tr("Pinned"));
    moduwu_design::tree(ui, |ui| {
        for row in rows {
            let ambiguous = rows.iter().filter(|other| other.name == row.name).count() > 1;
            let name = match &row.parent {
                Some(parent) if ambiguous => format!("{} · {parent}", row.name),
                _ => row.name.clone(),
            };
            let response = ui
                .add_enabled_ui(row.enabled, |ui| {
                    crate::ui::icons::folder_tree_row_with_icon(
                        ui,
                        ("library-pinned-folder", row.folder),
                        &name,
                        0,
                        None,
                        row.selected,
                        Sense::click(),
                        if row.available {
                            bold::PUSH_PIN
                        } else {
                            bold::WARNING
                        },
                    )
                })
                .inner
                .row
                .on_hover_text(&row.location);
            if response.clicked() {
                requested = Some(PinnedRowAction::Open(row.folder.clone()));
            }
            moduwu_design::context_menu(&response, |ui| {
                let item = MenuItem::new(tr("Unpin folder")).icon(bold::PUSH_PIN_SLASH);
                if ui.add(item).clicked() {
                    requested = Some(PinnedRowAction::Unpin(row.folder.clone()));
                    ui.close();
                }
            });
        }
    });
    ui.add_space(moduwu_design::SPACE_SM);
    requested
}
