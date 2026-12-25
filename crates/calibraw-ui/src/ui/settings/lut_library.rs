//! The LUTs card with the dialog that imports, renames and removes the
//! library's LUTs, and the linked LUT folder.

use super::Settings;
use crate::app::{CalibRawApp, LutFolderStatus, SettingsDialog};
use crate::i18n::{tr, tr_fmt};
use eframe::egui::{self, Ui};

impl Settings {
    pub(super) fn show_luts(ui: &mut Ui, app: &mut CalibRawApp) {
        moduwu_design::strong_with_help(
            ui,
            tr("LUTs"),
            tr("3D LUTs in the .cube format, for the LUT card in Develop and for batch exports. Imported files are copied into CalibRaw, so the originals can be moved or deleted."),
        );
        if let Some(failure) = app.luts.failure() {
            ui.colored_label(ui.visuals().error_fg_color, failure);
        }
        let summary = lut_count(app.luts.entries().len())
            .unwrap_or_else(|| tr("No LUTs imported").to_owned());
        moduwu_design::property_row(ui, summary, |ui| {
            if moduwu_design::secondary_button_enabled(ui, app.luts.is_available(), tr("Manage…"))
                .clicked()
            {
                app.ui.settings_dialog = Some(SettingsDialog::Luts);
            }
        });
    }

    /// The folder whose LUTs are used where they are.
    pub(super) fn show_lut_folder(ui: &mut Ui, app: &mut CalibRawApp) {
        moduwu_design::strong_with_help(
            ui,
            tr("LUT folder"),
            tr("The .cube files in this folder and its subfolders can be chosen in Develop and for batch exports. CalibRaw reads them where they are and never renames or deletes them. It keeps a copy of each LUT you use, so your photos look the same when the folder is not available."),
        );
        if let Some(folder) = &app.preferences.lut_folder {
            // A picked tree's URI says nothing to a person.
            let place = if app.caps().has_folders() {
                egui::RichText::new(&folder.location).monospace()
            } else {
                egui::RichText::new(&folder.label).strong()
            };
            ui.add(egui::Label::new(place).wrap());
            if let Some(status) = app.luts.folder_status() {
                show_lut_folder_status(ui, &folder.label, &status);
            }
        } else {
            ui.small(tr("No LUT folder selected."));
        }
        moduwu_design::action_row(ui, |ui| {
            if moduwu_design::secondary_button(ui, tr("Choose folder…")).clicked() {
                app.choose_lut_folder();
            }
            let status = app.luts.folder_status();
            let can_refresh = status.is_some_and(|status| !status.scanning);
            if moduwu_design::secondary_button_enabled(ui, can_refresh, tr("Refresh")).clicked() {
                app.refresh_lut_folder();
            }
            let linked = app.preferences.lut_folder.is_some();
            if moduwu_design::secondary_button_enabled(ui, linked, tr("Clear"))
                .on_hover_text(tr(
                    "Stop using this folder. Its files and your photos stay as they are.",
                ))
                .clicked()
            {
                app.unlink_lut_folder();
            }
        });
    }

    /// The dialog listing the library's LUTs, each with rename and remove
    /// buttons, and Import… in its footer. Renames and removals open their
    /// own dialogs above it.
    pub(super) fn show_lut_library_dialog(ctx: &egui::Context, app: &mut CalibRawApp) {
        if app.ui.settings_dialog != Some(SettingsDialog::Luts) {
            return;
        }
        let mut rename = None;
        let mut remove = None;
        let mut import = false;
        let mut close = false;
        moduwu_design::Dialog::new("lut-library", tr("LUTs"))
            .size(moduwu_design::DialogSize::Wide)
            .show_with_footer(
                ctx,
                |ui| {
                    if app.luts.entries().is_empty() {
                        ui.small(tr("No LUTs imported."));
                    }
                    for entry in app.luts.entries() {
                        // Right to left: remove sits at the row's end.
                        moduwu_design::property_row(ui, &entry.name, |ui| {
                            let size = moduwu_design::toolbar_icon_size();
                            if moduwu_design::ghost_icon_button(
                                ui,
                                egui_phosphor::bold::TRASH,
                                size,
                                &tr_fmt("Remove {name}", &[("name", &entry.name)]),
                            )
                            .clicked()
                            {
                                remove = Some(entry.id);
                            }
                            if moduwu_design::ghost_icon_button(
                                ui,
                                egui_phosphor::bold::PENCIL_SIMPLE,
                                size,
                                &tr_fmt("Rename {name}", &[("name", &entry.name)]),
                            )
                            .clicked()
                            {
                                rename = Some(entry.id);
                            }
                            ui.small(format!("{0}×{0}×{0}", entry.size));
                        });
                    }
                },
                |ui| {
                    close = moduwu_design::primary_action_button(ui, tr("Done")).clicked()
                        || moduwu_design::dialog_keyboard_action(
                            ui,
                            moduwu_design::DialogKeyboard::CLOSE_ONLY,
                            false,
                        ) == moduwu_design::DialogAction::Cancel;
                    import = ui
                        .add_enabled_ui(app.luts.can_import(), |ui| {
                            moduwu_design::labelled_icon_button(
                                ui,
                                moduwu_design::ButtonKind::Secondary,
                                Some(moduwu_design::Icon::Import),
                                tr("Import…"),
                                None,
                            )
                        })
                        .inner
                        .clicked();
                },
            );
        if let Some(id) = rename {
            app.start_lut_rename(id);
        }
        if remove.is_some() {
            app.luts.pending_remove = remove;
        }
        if import {
            app.import_luts_to_library();
        }
        if close {
            app.ui.settings_dialog = None;
        }
    }
}

/// How many LUTs there are; `None` for none.
fn lut_count(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some(tr("1 LUT").to_owned()),
        count => Some(tr_fmt("{count} LUTs", &[("count", &count)])),
    }
}

/// How many LUTs the linked folder has, and what the last scan of it left out.
fn show_lut_folder_status(ui: &mut Ui, label: &str, status: &LutFolderStatus<'_>) {
    if status.scanning {
        ui.small(tr_fmt("Scanning {folder}…", &[("folder", &label)]));
        return;
    }
    let count = lut_count(status.luts);
    ui.small(count.unwrap_or_else(|| tr("No LUTs found").to_owned()));
    let warning = match status.scanned {
        Err(error) => tr_fmt(
            "The folder could not be read, so the LUTs found last are listed: {error}",
            &[("error", error)],
        ),
        Ok(scan) if scan.limited => {
            tr("The folder is too large to list completely. Choose a smaller one.").to_owned()
        }
        Ok(scan) if scan.unread_folders == 1 => tr("1 subfolder could not be read.").to_owned(),
        Ok(scan) if scan.unread_folders > 1 => tr_fmt(
            "{count} subfolders could not be read.",
            &[("count", &scan.unread_folders)],
        ),
        Ok(_) => return,
    };
    ui.colored_label(ui.visuals().warn_fg_color, warning);
}
