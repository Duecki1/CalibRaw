//! Preset storage, editing and application for the open photo.
use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::presets::{Preset, PresetError, StoredPreset};

mod amount;
mod preview;
mod thumbnails;
use amount::AppliedPreset;
pub(crate) use amount::PresetAmount;
pub(super) use amount::{fade_preset_edits, PresetEndpoints};
use preview::PresetHoverPreview;
use thumbnails::PresetThumbnails;

/// The folder that stores presets, next to the app settings file.
pub(crate) fn preset_folder_for_settings(settings_path: &Path) -> Option<PathBuf> {
    settings_path.parent().map(|folder| folder.join("presets"))
}

#[derive(Default)]
pub(crate) struct PresetState {
    /// `None` when there is no writable app data folder.
    folder: Option<PathBuf>,
    presets: Vec<StoredPreset>,
    /// Every group, including empty ones, sorted by name.
    groups: Vec<String>,
    /// Files in the preset folder that could not be read.
    pub(crate) load_failures: Vec<String>,
    pub(crate) editor: Option<PresetEditor>,
    pub(crate) pending_delete: Option<PathBuf>,
    pub(crate) group_dialog: Option<GroupDialog>,
    pub(crate) pending_group_delete: Option<String>,
    pub(crate) hover: PresetHoverPreview,
    /// The group's name and its position, for selection after a removal.
    pub(crate) panel_group: Option<(String, usize)>,
    /// The last preset successfully applied to this open document.
    panel_preset: Option<(PathBuf, u64)>,
    /// The preset applied last, whose amount may still change.
    applied: Option<AppliedPreset>,
    /// Thumbnails of the open photo in each preset's look.
    thumbnails: PresetThumbnails,
}

impl PresetState {
    pub(crate) fn load(folder: Option<PathBuf>) -> Self {
        let mut state = Self {
            folder,
            ..Self::default()
        };
        if let Err(error) = state.reload() {
            log::warn!("could not read presets: {error}");
        }
        state
    }

    pub(crate) fn reload(&mut self) -> Result<(), String> {
        let Some(folder) = self.folder.as_deref() else {
            return Ok(());
        };
        let contents = crate::presets::load_preset_folder(folder).map_err(|error| {
            tr_fmt(
                "Could not read presets in {folder}: {error}",
                &[("folder", &folder.display()), ("error", &error)],
            )
        })?;
        self.presets = contents.presets;
        self.groups = contents.groups;
        self.load_failures = contents.failures;
        Ok(())
    }

    pub(crate) fn is_available(&self) -> bool {
        self.folder.is_some()
    }

    /// Every preset, sorted by group and then name.
    pub(crate) fn all(&self) -> &[StoredPreset] {
        &self.presets
    }

    pub(crate) fn get(&self, path: &Path) -> Option<&Preset> {
        self.presets
            .iter()
            .find(|stored| stored.path == path)
            .map(|stored| &stored.preset)
    }

    /// Every group, including empty ones, in display order.
    pub(crate) fn groups(&self) -> &[String] {
        &self.groups
    }

    /// The preset listed as `name` in `group`, other than the one at `except`.
    pub(crate) fn find_named(
        &self,
        name: &str,
        group: &str,
        except: Option<&Path>,
    ) -> Option<&StoredPreset> {
        self.presets.iter().find(|stored| {
            Some(stored.path.as_path()) != except && stored.preset.is_named(name, group)
        })
    }

    /// The native preset listed as `name` in `group`, other than the one at
    /// `except`. An XMP preset with the same name is not replaceable.
    pub(crate) fn find_named_native(
        &self,
        name: &str,
        group: &str,
        except: Option<&Path>,
    ) -> Option<&StoredPreset> {
        self.presets.iter().find(|stored| {
            crate::presets::is_native_preset_file(&stored.path)
                && Some(stored.path.as_path()) != except
                && stored.preset.is_named(name, group)
        })
    }

    /// The thumbnail of the preset at `path` and its size in pixels, once
    /// it has rendered.
    pub(crate) fn thumbnail(&self, path: &Path) -> Option<(egui::TextureId, egui::Vec2)> {
        self.thumbnails
            .texture(path)
            .map(|texture| (texture.id(), texture.size_vec2()))
    }

    /// Whether preset thumbnails are rendering.
    pub(crate) fn thumbnails_rendering(&self) -> bool {
        self.thumbnails.rendering()
    }

    /// Asks for the thumbnails of the presets the panel shows.
    pub(crate) fn request_thumbnails(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.thumbnails.request(paths);
    }

    pub(crate) fn dialog_open(&self) -> bool {
        self.editor.is_some()
            || self.pending_delete.is_some()
            || self.group_dialog.is_some()
            || self.pending_group_delete.is_some()
    }

    fn folder(&self) -> Result<&Path, String> {
        self.folder.as_deref().ok_or_else(|| {
            tr("Presets are unavailable because CalibRaw has no settings folder.").to_owned()
        })
    }

    /// A name for `preset` that does not collide with an existing preset in
    /// its group: "Name", then "Name 2", "Name 3", …
    fn unique_name(&self, preset: &Preset) -> String {
        let base = preset.name();
        std::iter::once(base.to_owned())
            .chain((2..).map(|index| format!("{base} {index}")))
            .find(|name| self.find_named(name, preset.group(), None).is_none())
            .unwrap_or_else(|| base.to_owned())
    }
}

pub(crate) enum PresetEditorMode {
    /// Save settings of the open photo as a new preset.
    Create { edits: Box<SidecarEditState> },
    /// Change the name and group of a saved preset.
    Rename { path: PathBuf },
}

pub(crate) struct PresetEditor {
    pub(crate) mode: PresetEditorMode,
    pub(crate) name: String,
    pub(crate) group: String,
    /// Only used when creating; a rename keeps the preset's settings.
    pub(crate) selection: EditSelection,
    pub(crate) error: Option<String>,
    pub(crate) focus_requested: bool,
}

pub(crate) enum GroupDialogMode {
    Create,
    Rename { group: String },
}

/// Names a new group or renames one. Shared by the Presets panel and the
/// preset editor, where it opens on top.
pub(crate) struct GroupDialog {
    pub(crate) mode: GroupDialogMode,
    pub(crate) name: String,
    pub(crate) error: Option<String>,
    pub(crate) focus_requested: bool,
}

impl CalibRawApp {
    pub(crate) fn preset_at(&self, path: &Path) -> Option<&Preset> {
        self.presets.get(path)
    }

    pub(crate) fn can_create_preset(&self) -> bool {
        self.presets.is_available() && self.develop.loaded_raw.is_some()
    }

    /// Opens the preset editor for the open photo with `group` chosen.
    pub(crate) fn open_new_preset_editor(&mut self, group: String) {
        if !self.can_create_preset() {
            return;
        }
        self.finish_mask_geometry_interaction();
        self.commit_edit_history_now();
        let edits = self.capture_sidecar_edit_state();
        self.presets.editor = Some(PresetEditor {
            selection: crate::presets::suggested_selection(&edits),
            mode: PresetEditorMode::Create {
                edits: Box::new(edits),
            },
            name: String::new(),
            group,
            error: None,
            focus_requested: false,
        });
    }

    pub(crate) fn open_rename_preset_editor(&mut self, path: &Path) {
        let Some(preset) = self.presets.get(path) else {
            return;
        };
        self.presets.editor = Some(PresetEditor {
            name: preset.name().to_owned(),
            group: preset.group().to_owned(),
            selection: preset.selection(),
            mode: PresetEditorMode::Rename {
                path: path.to_owned(),
            },
            error: None,
            focus_requested: false,
        });
    }

    /// Saves the open preset editor. On failure the editor stays open and
    /// shows the error.
    pub(crate) fn confirm_preset_editor(&mut self) {
        let Some(editor) = self.presets.editor.take() else {
            return;
        };
        match self.save_preset_editor(&editor) {
            Ok(message) => {
                self.ui.notice = Some(message);
                if let Err(error) = self.presets.reload() {
                    self.report_error(ErrorKind::Presets, error);
                }
            }
            Err(error) => {
                self.presets.editor = Some(PresetEditor {
                    error: Some(error),
                    ..editor
                });
            }
        }
    }

    fn save_preset_editor(&self, editor: &PresetEditor) -> Result<String, String> {
        let folder = self.presets.folder()?;
        match &editor.mode {
            PresetEditorMode::Create { edits } => {
                let preset = Preset::new(&editor.name, &editor.group, editor.selection, edits)
                    .map_err(|error| sentence_case(&error.to_string()))?;
                // Saving under an existing native name replaces that preset;
                // the dialog labels its button "Replace" in that case. An XMP
                // preset is never replaced by a native one, so a shared name
                // gets a numbered native preset instead.
                let existing = self
                    .presets
                    .find_named_native(preset.name(), preset.group(), None)
                    .map(|stored| stored.path.clone());
                match existing {
                    Some(path) => {
                        crate::presets::write_preset_file(&path, &preset).map_err(|error| {
                            tr_fmt("Could not save the preset: {error}", &[("error", &error)])
                        })?;
                        Ok(tr_fmt(
                            "Replaced preset “{name}”.",
                            &[("name", &preset.name())],
                        ))
                    }
                    None => {
                        let name = self.presets.unique_name(&preset);
                        let preset = preset
                            .renamed(&name, preset.group())
                            .map_err(|error| sentence_case(&error.to_string()))?;
                        crate::presets::save_new_preset(folder, &preset).map_err(|error| {
                            tr_fmt("Could not save the preset: {error}", &[("error", &error)])
                        })?;
                        Ok(tr_fmt(
                            "Saved preset “{name}”.",
                            &[("name", &preset.name())],
                        ))
                    }
                }
            }
            PresetEditorMode::Rename { path } => {
                let preset = self
                    .presets
                    .get(path)
                    .ok_or_else(|| tr("That preset no longer exists.").to_owned())?
                    .renamed(&editor.name, &editor.group)
                    .map_err(|error| sentence_case(&error.to_string()))?;
                if self
                    .presets
                    .find_named(preset.name(), preset.group(), Some(path))
                    .is_some()
                {
                    return Err(tr_fmt(
                        "A preset named “{name}” already exists in {group}.",
                        &[("name", &preset.name()), ("group", &preset.group())],
                    ));
                }
                crate::presets::write_preset_file(path, &preset).map_err(|error| {
                    tr_fmt("Could not rename the preset: {error}", &[("error", &error)])
                })?;
                Ok(tr_fmt(
                    "Renamed preset to “{name}”.",
                    &[("name", &preset.name())],
                ))
            }
        }
    }

    pub(crate) fn open_group_dialog(&mut self, mode: GroupDialogMode) {
        let name = match &mode {
            GroupDialogMode::Create => String::new(),
            GroupDialogMode::Rename { group } => group.clone(),
        };
        self.presets.group_dialog = Some(GroupDialog {
            mode,
            name,
            error: None,
            focus_requested: false,
        });
    }

    /// Creates or renames the group in the open group dialog. A preset editor
    /// underneath follows the change. On failure the dialog shows the error.
    pub(crate) fn confirm_group_dialog(&mut self) {
        let Some(dialog) = self.presets.group_dialog.as_ref() else {
            return;
        };
        let result = self.presets.folder().and_then(|folder| {
            match &dialog.mode {
                GroupDialogMode::Create => crate::presets::create_group(folder, &dialog.name),
                GroupDialogMode::Rename { group } => {
                    crate::presets::rename_group(folder, group, &dialog.name)
                }
            }
            .map_err(|error| sentence_case(&error.to_string()))
        });
        let Some(dialog) = self.presets.group_dialog.take() else {
            return;
        };
        let name = match result {
            Ok(name) => name,
            Err(error) => {
                self.presets.group_dialog = Some(GroupDialog {
                    error: Some(error),
                    ..dialog
                });
                return;
            }
        };
        match &dialog.mode {
            GroupDialogMode::Create => self.presets.panel_group = Some((name.clone(), 0)),
            GroupDialogMode::Rename { group } => {
                if let Some((selected, _)) = &mut self.presets.panel_group {
                    if group.to_lowercase() == selected.to_lowercase() {
                        selected.clone_from(&name);
                    }
                }
            }
        }
        if let Some(editor) = self.presets.editor.as_mut() {
            let follows = match &dialog.mode {
                GroupDialogMode::Create => true,
                GroupDialogMode::Rename { group } => {
                    editor.group.to_lowercase() == group.to_lowercase()
                }
            };
            if follows {
                editor.group.clone_from(&name);
            }
        }
        if let Err(error) = self.presets.reload() {
            self.report_error(ErrorKind::Presets, error);
        }
    }

    pub(crate) fn delete_preset_group(
        &mut self,
        group: &str,
        presets: crate::presets::DeletedGroupPresets,
    ) {
        let result = self.presets.folder().and_then(|folder| {
            crate::presets::delete_group(folder, group, presets)
                .map_err(|error| sentence_case(&error.to_string()))
        });
        match result {
            Ok(()) => {
                self.ui.notice = Some(tr_fmt("Deleted group “{group}”.", &[("group", &group)]))
            }
            Err(error) => self.report_error(
                ErrorKind::Presets,
                tr_fmt(
                    "Could not delete group “{group}”: {error}",
                    &[("group", &group), ("error", &error)],
                ),
            ),
        }
        if let Err(error) = self.presets.reload() {
            self.report_error(ErrorKind::Presets, error);
        }
        self.forget_deleted_new_photo_preset();
    }

    pub(crate) fn delete_preset(&mut self, path: &Path) {
        let name = self
            .presets
            .get(path)
            .map(|preset| preset.name().to_owned())
            .unwrap_or_default();
        match std::fs::remove_file(path) {
            Ok(()) => self.ui.notice = Some(tr_fmt("Deleted preset “{name}”.", &[("name", &name)])),
            Err(error) => self.report_error(
                ErrorKind::Presets,
                tr_fmt(
                    "Could not delete preset “{name}”: {error}",
                    &[("name", &name), ("error", &error)],
                ),
            ),
        }
        if let Err(error) = self.presets.reload() {
            self.report_error(ErrorKind::Presets, error);
        }
        self.forget_deleted_new_photo_preset();
    }

    pub(crate) fn new_photo_preset_path(&self) -> Option<PathBuf> {
        let file = self.preferences.new_photo_preset.as_ref()?;
        Some(self.presets.folder().ok()?.join(file))
    }

    pub(crate) fn apply_new_photo_preset(&mut self, frame: &eframe::Frame) {
        let Some(path) = self.new_photo_preset_path() else {
            return;
        };
        let Some(preset) = self.presets.get(&path).cloned() else {
            log::warn!("the preset for new photos is missing: {}", path.display());
            return;
        };
        let result = self.apply_edit_transfer_to_current(
            EditTransfer::Preset {
                preset: &preset,
                amount: self.preset_amount(),
            },
            EditTransferOrigin::Develop,
            frame,
        );
        if let Err(error) = result {
            self.report_error(
                ErrorKind::Presets,
                tr_fmt(
                    "Could not apply preset “{name}”: {error}",
                    &[("name", &preset.name()), ("error", &error)],
                ),
            );
        }
    }

    fn forget_deleted_new_photo_preset(&mut self) {
        if self
            .new_photo_preset_path()
            .is_some_and(|path| !path.exists())
        {
            self.set_new_photo_preset(None);
        }
    }

    pub(super) fn clear_preset_row_selection(&mut self) {
        self.presets.panel_preset = None;
    }

    pub(crate) fn selected_preset_path(&self) -> Option<&Path> {
        self.presets
            .panel_preset
            .as_ref()
            .filter(|(_, generation)| *generation == self.persistence.document_generation)
            .map(|(path, _)| path.as_path())
    }

    /// Applies a preset to the open photo as one undoable edit.
    pub(crate) fn apply_preset_to_current(&mut self, path: &Path, frame: &eframe::Frame) {
        let Some(preset) = self.presets.get(path).cloned() else {
            self.ui.notice = Some(tr("That preset no longer exists.").to_owned());
            return;
        };
        if self.develop.running_load.is_some() {
            self.ui.notice = Some(tr("Wait for the current photo to finish opening.").to_owned());
            return;
        }
        self.end_preset_hover_preview_for(path);
        let result = self.apply_edit_transfer_to_current(
            EditTransfer::Preset {
                preset: &preset,
                amount: self.preset_amount(),
            },
            EditTransferOrigin::Develop,
            frame,
        );
        if result.is_ok() {
            self.presets.panel_preset =
                Some((path.to_owned(), self.persistence.document_generation));
        }
        self.ui.notice = Some(match result {
            Ok(_) => tr_fmt("Applied preset “{name}”.", &[("name", &preset.name())]),
            Err(error) => error,
        });
    }

    /// Copies preset files into the preset folder. Imported presets whose
    /// name is taken in their group get a numbered name. An XMP preset is
    /// copied as an XMP, keeping settings CalibRaw cannot translate yet.
    /// Settings without an equivalent are reported as warnings in the notice.
    pub(crate) fn import_preset_files(&mut self, paths: &[PathBuf]) {
        let folder = match self.presets.folder() {
            Ok(folder) => folder.to_owned(),
            Err(error) => {
                self.report_error(ErrorKind::Presets, error);
                return;
            }
        };
        let mut imported = 0usize;
        let mut failures = Vec::new();
        let mut warnings = Vec::new();
        for path in paths {
            let label = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let result = read_preset_for_import(path).and_then(|imported| {
                let name = self.presets.unique_name(&imported.preset);
                let preset = imported.preset.renamed(&name, imported.preset.group())?;
                match imported.source {
                    Some(source) => {
                        crate::presets::save_new_xmp_preset(&folder, &preset, &source)?;
                    }
                    None => {
                        crate::presets::save_new_preset(&folder, &preset)?;
                    }
                }
                Ok(imported.warnings)
            });
            match result {
                Ok(file_warnings) => {
                    imported += 1;
                    for warning in file_warnings {
                        log::warn!("{label}: {warning}");
                        warnings.push(format!("{label}: {warning}"));
                    }
                    // Later files in this import must see the new names.
                    if let Err(error) = self.presets.reload() {
                        failures.push(error);
                    }
                }
                Err(error) => failures.push(format!("{label}: {error}")),
            }
        }
        let summary = if imported == 1 {
            tr_fmt("Imported {count} preset.", &[("count", &imported)])
        } else {
            tr_fmt("Imported {count} presets.", &[("count", &imported)])
        };
        let warning_text = warnings.join(" ");
        if failures.is_empty() {
            self.ui.notice = Some(if warning_text.is_empty() {
                summary
            } else {
                format!("{summary} {warning_text}")
            });
        } else {
            let mut message = format!("{summary} {}", failures.join(" · "));
            if !warning_text.is_empty() {
                message.push(' ');
                message.push_str(&warning_text);
            }
            self.report_error(ErrorKind::Presets, message);
        }
    }

    pub(crate) fn choose_preset_files_to_import(&mut self) {
        if self.ui.desktop_picker_receiver.is_some() || !self.presets.is_available() {
            return;
        }
        let dialog =
            crate::platform::FileDialog::new().add_filter(tr("Presets"), PRESET_IMPORT_EXTENSIONS);
        self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
            DesktopPickerEvent::PresetFiles(dialog.pick_files_on_worker())
        }));
    }

    pub(crate) fn export_preset(&mut self, path: &Path) {
        let Some(preset) = self.presets.get(path).cloned() else {
            return;
        };
        let file_name: String = preset
            .name()
            .chars()
            .map(|character| match character {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
                character => character,
            })
            .collect();
        let (filter, extensions, suffix) = if crate::presets::xmp::is_xmp_preset_file(path) {
            (
                tr("XMP preset"),
                XMP_FILE_EXTENSIONS,
                crate::presets::xmp::XMP_PRESET_SUFFIX,
            )
        } else {
            (
                tr("CalibRaw preset"),
                PRESET_FILE_EXTENSIONS,
                crate::presets::PRESET_SUFFIX,
            )
        };
        let Some(destination) = crate::ui::choose_save_path(
            filter.to_owned(),
            extensions,
            &format!("{file_name}{suffix}"),
            None,
        ) else {
            return;
        };
        match crate::presets::export_preset_file(path, &destination, &preset) {
            Ok(()) => {
                self.ui.notice = Some(tr_fmt(
                    "Exported preset “{name}” to {destination}.",
                    &[
                        ("name", &preset.name()),
                        ("destination", &destination.display()),
                    ],
                ));
            }
            Err(error) => self.report_error(
                ErrorKind::Presets,
                tr_fmt("Could not export the preset: {error}", &[("error", &error)]),
            ),
        }
    }
}

/// [`crate::presets::PRESET_SUFFIX`] without its leading dot, for file pickers.
const PRESET_FILE_EXTENSIONS: &[&str] = &["calibraw-preset"];
/// [`crate::presets::xmp::XMP_PRESET_SUFFIX`] without its dot.
const XMP_FILE_EXTENSIONS: &[&str] = &["xmp"];
/// Both preset formats in one import filter, so users see every preset file
/// at once. Some tools export `.XMP`; Linux pickers match case-sensitively.
const PRESET_IMPORT_EXTENSIONS: &[&str] = &["calibraw-preset", "xmp", "XMP"];

struct ImportedPreset {
    preset: Preset,
    warnings: Vec<String>,
    /// The bytes of an XMP preset, kept as the copied source.
    source: Option<Vec<u8>>,
}

/// Reads a native or XMP preset file, with the warnings of an XMP
/// translation and the XMP source when there is one.
fn read_preset_for_import(path: &Path) -> Result<ImportedPreset, PresetError> {
    if crate::presets::xmp::is_xmp_preset_file(path) {
        let (import, source) = crate::presets::xmp::read_xmp_preset_file(path)?;
        Ok(ImportedPreset {
            preset: import.preset,
            warnings: import.warnings,
            source: Some(source),
        })
    } else {
        Ok(ImportedPreset {
            preset: crate::presets::read_preset_file(path)?,
            warnings: Vec::new(),
            source: None,
        })
    }
}

pub(crate) fn sentence_case(message: &str) -> String {
    let mut characters = message.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}
