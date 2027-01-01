use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::photo_label::photo_name;

fn show_dialog_error(ui: &mut Ui, error: Option<&str>) {
    if let Some(error) = error {
        ui.label(
            egui::RichText::new(error)
                .small()
                .color(ui.visuals().error_fg_color),
        );
    }
}

pub(super) fn show_delete_confirmation(
    ui: &mut Ui,
    confirmation: &LibraryDeleteConfirmation,
    caps: PlatformCaps,
    // The linked folder the photos are in, whose deletions reach other devices.
    linked_folder: Option<&str>,
) -> Option<bool> {
    let assets = confirmation.assets.as_slice();
    if assets.is_empty() {
        return Some(false);
    }
    let count = assets.len();
    let copies = assets
        .iter()
        .filter(|asset| asset.virtual_copy().is_some())
        .count();
    let only_copies = copies == count;
    let title = match (only_copies, count) {
        (true, 1) => tr("Delete virtual copy?").to_owned(),
        (true, _) => tr_fmt("Delete {count} virtual copies?", &[("count", &count)]),
        (false, 1) => tr("Delete original?").to_owned(),
        (false, _) => tr_fmt("Delete {count} originals?", &[("count", &count)]),
    };
    // Folder photos go to the desktop trash; the media library deletes them.
    let recycles = caps.has_folders();
    let confirm_label = if recycles {
        tr_fmt(
            "Move to {trash_name}",
            &[("trash_name", &crate::platform::trash_name())],
        )
    } else {
        tr("Delete permanently").to_owned()
    };
    let mut action = moduwu_design::DialogAction::None;
    moduwu_design::Dialog::new("library-delete-originals-confirmation", title).show_with_footer(
        ui.ctx(),
        |ui| {
            if only_copies {
                ui.label(match assets {
                    [copy] => tr_fmt(
                        "Delete {name}? The photo and its other edits stay.",
                        &[("name", &photo_name(&copy.locator))],
                    ),
                    _ => tr("Their photos and other edits stay.").to_owned(),
                });
                return;
            }
            if confirmation.lost_copies > 0 {
                ui.label(tr_fmt(
                    "Virtual copies deleted with their photos: {count}",
                    &[("count", &confirmation.lost_copies)],
                ));
            }
            if copies > 0 {
                ui.label(tr_fmt(
                    "Selected virtual copies whose photos stay: {count}",
                    &[("count", &copies)],
                ));
            }
            if let Some(folder) = linked_folder {
                if count == 1 {
                    ui.label(tr_fmt("Delete {display_name} from {folder}?", &[("display_name", &assets[0].display_name), ("folder", &folder)]));
                } else {
                    ui.label(tr_fmt("Delete the {count} selected originals from {folder}?", &[("count", &count), ("folder", &folder)]));
                }
                ui.label(
                    egui::RichText::new(tr("The originals and their edits are deleted from this folder, and from other devices when it syncs. This cannot be undone."))
                        .strong()
                        .color(ui.visuals().warn_fg_color),
                );
                return;
            }
            if count == 1 {
                ui.label(tr_fmt("Remove {display_name} from the Library?", &[("display_name", &assets[0].display_name)]));
            } else {
                ui.label(tr_fmt("Remove the {count} selected originals from the Library?", &[("count", &count)]));
            }
            if recycles {
            ui.label(if count == 1 {
                tr_fmt("The original photo and its saved adjustments will be moved to the system {trash_name}.", &[("trash_name", &crate::platform::trash_name())])
            } else {
                tr_fmt("The selected originals and their saved adjustments will be moved to the system {trash_name}.", &[("trash_name", &crate::platform::trash_name())])
            });
            } else {
            ui.label(
                egui::RichText::new(
                    tr("CalibRaw's Android library does not support recycling. This cannot be undone."),
                )
                .strong()
                .color(ui.visuals().warn_fg_color),
            );
            }
        },
        |ui| {
            action = moduwu_design::dialog_confirmation_actions(
                ui,
                tr("Cancel"),
                confirm_label,
                true,
                true,
                moduwu_design::DialogKeyboard::CLOSE_ONLY,
            );
        },
    );
    match action {
        moduwu_design::DialogAction::Cancel => Some(false),
        moduwu_design::DialogAction::Confirm => Some(true),
        moduwu_design::DialogAction::None => None,
    }
}

/// Offers to delete folder photos permanently after the system trash refused
/// them; `refused` pairs each photo with the trash error. Returns whether the
/// person confirmed, once they chose.
pub(super) fn show_permanent_delete_confirmation(
    ui: &mut Ui,
    refused: &[(LibraryAsset, String)],
) -> Option<bool> {
    let count = refused.len();
    let trash_name = crate::platform::trash_name();
    let title = if count == 1 {
        tr("Delete permanently?").to_owned()
    } else {
        tr_fmt(
            "Delete {count} originals permanently?",
            &[("count", &count)],
        )
    };
    let mut action = moduwu_design::DialogAction::None;
    moduwu_design::Dialog::new("library-permanent-delete-confirmation", title).show_with_footer(
        ui.ctx(),
        |ui| {
            if let [(asset, error)] = refused {
                ui.label(tr_fmt(
                    "{display_name} could not be moved to the {trash_name}.",
                    &[("display_name", &photo_name(&asset.locator)), ("trash_name", &trash_name)],
                ));
                ui.label(egui::RichText::new(error).small().weak());
            } else {
                ui.label(tr_fmt(
                    "{count} originals could not be moved to the {trash_name}.",
                    &[("count", &count), ("trash_name", &trash_name)],
                ));
                for (asset, error) in refused {
                    ui.label(
                        egui::RichText::new(format!("{}: {error}", photo_name(&asset.locator)))
                            .small()
                            .weak(),
                    );
                }
            }
            let warning = if count == 1 {
                tr("The original and its saved adjustments will be deleted permanently. This cannot be undone.")
            } else {
                tr("The originals and their saved adjustments will be deleted permanently. This cannot be undone.")
            };
            ui.label(
                egui::RichText::new(warning)
                    .strong()
                    .color(ui.visuals().warn_fg_color),
            );
        },
        |ui| {
            action = moduwu_design::dialog_confirmation_actions(
                ui,
                tr("Cancel"),
                tr("Delete permanently"),
                true,
                true,
                moduwu_design::DialogKeyboard::CLOSE_ONLY,
            );
        },
    );
    match action {
        moduwu_design::DialogAction::Cancel => Some(false),
        moduwu_design::DialogAction::Confirm => Some(true),
        moduwu_design::DialogAction::None => None,
    }
}

/// Chooses which settings of the photo in `dialog` Copy adjustments takes.
pub(super) fn show_adjustment_copy_dialog(
    ui: &mut Ui,
    dialog: &mut LibraryAdjustmentCopyDialog,
) -> moduwu_design::DialogAction {
    // The body updates eligibility before the fixed footer is drawn.
    let can_copy = std::cell::Cell::new(false);
    let mut action = moduwu_design::DialogAction::None;
    moduwu_design::Dialog::new("library-adjustment-copy-dialog", tr("Copy edits"))
        .size(moduwu_design::DialogSize::Wide)
        .show_with_footer(
            ui.ctx(),
            |ui| {
                crate::ui::edit_selection::show_selection_controls(
                    ui,
                    &mut dialog.selection,
                    &dialog.edits,
                    crate::ui::edit_selection::SelectionPurpose::Copy,
                );
                can_copy.set(!dialog.selection.is_empty());
            },
            |ui| {
                action = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    tr("Copy"),
                    can_copy.get(),
                    false,
                    moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
                );
            },
        );
    action
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AdjustmentPasteChoice {
    Cancel,
    Merge,
    Replace,
}

pub(super) fn show_adjustment_paste_choice(
    ui: &mut Ui,
    id: &'static str,
    edited_count: usize,
    target_count: usize,
) -> Option<AdjustmentPasteChoice> {
    let mut choice = None;
    moduwu_design::Dialog::new(id, tr("Paste edits")).show_with_footer(
        ui.ctx(),
        |ui| {
            ui.label(if target_count == 1 {
                tr_fmt(
                    "{edited_count} of the {target_count} selected image already contain edits.",
                    &[
                        ("edited_count", &edited_count),
                        ("target_count", &target_count),
                    ],
                )
            } else {
                tr_fmt(
                    "{edited_count} of the {target_count} selected images already contain edits.",
                    &[
                        ("edited_count", &edited_count),
                        ("target_count", &target_count),
                    ],
                )
            });
        },
        |ui| {
            if moduwu_design::primary_action_button(ui, tr("Replace"))
                .on_hover_text(tr(
                    "Clear the destination edits, then apply the copied settings.",
                ))
                .clicked()
            {
                choice = Some(AdjustmentPasteChoice::Replace);
            }
            if moduwu_design::secondary_button(ui, tr("Merge"))
                .on_hover_text(tr(
                    "Overwrite only the copied settings and keep everything else.",
                ))
                .clicked()
            {
                choice = Some(AdjustmentPasteChoice::Merge);
            }
            if moduwu_design::secondary_button(ui, tr("Cancel")).clicked() {
                choice = Some(AdjustmentPasteChoice::Cancel);
            }
            if choice.is_none()
                && moduwu_design::dialog_keyboard_action(
                    ui,
                    moduwu_design::DialogKeyboard::CLOSE_ONLY,
                    false,
                ) == moduwu_design::DialogAction::Cancel
            {
                choice = Some(AdjustmentPasteChoice::Cancel);
            }
        },
    );
    choice
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AiMaskRefreshChoice {
    Dismiss,
    Regenerate,
}

pub(super) fn show_ai_mask_refresh_choice(
    ui: &mut Ui,
    id: &'static str,
    target_count: usize,
    can_regenerate: bool,
) -> Option<AiMaskRefreshChoice> {
    let mut action = moduwu_design::DialogAction::None;
    moduwu_design::Dialog::new(id, tr("Regenerate AI results?"))
        .size(moduwu_design::DialogSize::Wide)
        .show_with_footer(
            ui.ctx(),
            |ui| {
                ui.label(if target_count == 1 {
                    tr_fmt(
                        "{target_count} pasted image has AI masks or AI denoise that must be generated for it.",
                        &[("target_count", &target_count)],
                    )
                } else {
                    tr_fmt(
                        "{target_count} pasted images have AI masks or AI denoise that must be generated for them.",
                        &[("target_count", &target_count)],
                    )
                });
                ui.label(
                    tr("Regenerate them now for each destination image? Mask groups, settings, object strokes, and local adjustments are preserved."),
                );
                if !can_regenerate {
                    ui.label(
                        egui::RichText::new(
                            tr("Waiting for the current photo load or edit save to finish…"),
                        )
                        .small()
                        .color(ui.visuals().weak_text_color()),
                    );
                }
            },
            |ui| {
                action = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Not now"),
                    tr("Regenerate"),
                    can_regenerate,
                    false,
                    moduwu_design::DialogKeyboard::CLOSE_ONLY,
                );
            },
        );
    match action {
        moduwu_design::DialogAction::Cancel => Some(AiMaskRefreshChoice::Dismiss),
        moduwu_design::DialogAction::Confirm => Some(AiMaskRefreshChoice::Regenerate),
        moduwu_design::DialogAction::None => None,
    }
}

/// The blocking progress of regenerating AI masks: the refresh opens each
/// photo in the editor in turn. Returns whether Cancel was chosen.
pub(super) fn show_ai_mask_refresh_progress(
    ui: &mut Ui,
    completed: usize,
    total: usize,
    failed: usize,
    current_name: Option<&str>,
    tip: crate::ui::progress_tips::ProgressTipView,
) -> bool {
    let count = tr_fmt(
        "{completed} / {total} AI results updated",
        &[("completed", &completed), ("total", &total)],
    );
    // The photo being refreshed leads, with the count below; between
    // photos the count leads alone.
    let progress = match current_name {
        Some(name) => crate::app::ForegroundProgress::units(
            completed as u64,
            total as u64,
            None,
            tr_fmt("Refreshing {name}…", &[("name", &name)]),
        )
        .with_detail(count),
        None => crate::app::ForegroundProgress::units(completed as u64, total as u64, None, count),
    };
    let warning = (failed > 0).then(|| {
        if failed == 1 {
            tr_fmt("{failed} image failed", &[("failed", &failed)])
        } else {
            tr_fmt("{failed} images failed", &[("failed", &failed)])
        }
    });
    crate::ui::progress_dialog::ProgressDialog {
        id: "library-ai-mask-refresh-progress",
        title: tr("Regenerating AI results"),
        tiles: None,
        progress: &progress,
        cancel: crate::ui::progress_dialog::ProgressCancel::Offered,
        warning: warning.as_deref(),
        tip,
        done: crate::ui::progress_dialog::TaskDone::Notice(tr("AI results updated")),
    }
    .show(ui.ctx())
}

/// Says what linking does before the system picker, which greys out the
/// folders Android refuses without saying why.
pub(super) fn show_link_folder_dialog(ui: &mut Ui, app: &mut CalibRawApp) {
    if !app.library.media.link_dialog {
        return;
    }
    let mut action = moduwu_design::DialogAction::None;
    moduwu_design::Dialog::new("library-link-folder-dialog", tr("Link a folder")).show_with_footer(
        ui.ctx(),
        |ui| {
            ui.label(tr("CalibRaw opens the photos in this folder where they are. Edits and ratings are saved next to them, so devices that sync the folder stay the same."));
            ui.add_space(moduwu_design::SPACE_SM);
            ui.label(tr("Android doesn't allow the top level of storage, Download or Android. Choose another folder or a subfolder."));
        },
        |ui| {
            action = moduwu_design::dialog_confirmation_actions(
                ui,
                tr("Cancel"),
                tr("Choose folder"),
                true,
                false,
                moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
            );
        },
    );
    match action {
        moduwu_design::DialogAction::Cancel => app.library.media.link_dialog = false,
        moduwu_design::DialogAction::Confirm => {
            app.library.media.link_dialog = false;
            app.open_link_folder_picker();
        }
        moduwu_design::DialogAction::None => {}
    }
}

pub(super) fn show_unlink_folder_dialog(ui: &mut Ui, app: &mut CalibRawApp) {
    let Some(folder) = app.library.media.unlink_dialog.clone() else {
        return;
    };
    let mut action = moduwu_design::DialogAction::None;
    moduwu_design::Dialog::new(
        "library-unlink-folder-dialog",
        tr_fmt("Unlink {folder}?", &[("folder", &folder.label)]),
    )
    .show_with_footer(
        ui.ctx(),
        |ui| {
            ui.label(tr(
                "Photos and edits stay in the folder. CalibRaw stops showing them.",
            ));
        },
        |ui| {
            action = moduwu_design::dialog_confirmation_actions(
                ui,
                tr("Cancel"),
                tr("Unlink"),
                true,
                false,
                moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
            );
        },
    );
    match action {
        moduwu_design::DialogAction::Cancel => app.library.media.unlink_dialog = None,
        moduwu_design::DialogAction::Confirm => {
            app.library.media.unlink_dialog = None;
            app.unlink_android_library_folder(folder.key);
        }
        moduwu_design::DialogAction::None => {}
    }
}

pub(super) fn show_android_library_folder_dialog(ui: &mut Ui, app: &mut CalibRawApp) {
    let mut close = false;
    let mut create = None;
    if let Some(dialog) = app.library.media.folder_name_dialog.as_mut() {
        let mut action = moduwu_design::DialogAction::None;
        moduwu_design::Dialog::new("android-library-folder-name-dialog", tr("New folder"))
            .show_with_footer(
                ui.ctx(),
                |ui| {
                    ui.label(tr("Folder name"));
                    let response = moduwu_design::dialog_text_field(
                        ui,
                        &mut dialog.name,
                        "android-library-folder-name-input",
                        "",
                    );
                    moduwu_design::request_initial_focus(&response, &mut dialog.focus_requested);
                    show_dialog_error(ui, dialog.error.as_deref());
                },
                |ui| {
                    action = moduwu_design::dialog_confirmation_actions(
                        ui,
                        tr("Cancel"),
                        tr("Create"),
                        true,
                        false,
                        moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
                    );
                },
            );
        match action {
            moduwu_design::DialogAction::Cancel => close = true,
            moduwu_design::DialogAction::Confirm => {
                create = Some((dialog.parent.clone(), dialog.name.clone()));
            }
            moduwu_design::DialogAction::None => {}
        }
    }
    if close {
        app.library.media.folder_name_dialog = None;
    }
    if let Some((parent, name)) = create {
        let platform = Arc::clone(&app.library.platform);
        app.start_library_job(
            LibraryJob::CreateFolder,
            move || {
                let created = platform.create_library_folder(&parent, &name);
                (parent, created)
            },
            |app, _, ctx, (parent, created)| match created {
                Ok(folder) => {
                    app.library.media.folder_name_dialog = None;
                    app.library.media.shown_tree_mut().expanded.insert(parent);
                    app.library.refresh(ctx);
                    app.library.status = tr_fmt("Created folder {folder}", &[("folder", &folder)]);
                }
                Err(error) => {
                    app.library.status.clone_from(&error);
                    if let Some(dialog) = app.library.media.folder_name_dialog.as_mut() {
                        dialog.error = Some(error);
                    }
                }
            },
        );
    }
}

/// Asks before a folder dropped onto another one moves: a drag is easily made
/// by accident, and its drop is easily missed.
fn show_library_folder_move_dialog(ui: &mut Ui, app: &mut CalibRawApp) {
    let Some(LibraryFolderMove {
        source,
        destination_parent,
    }) = &app.library.folder_move_confirmation
    else {
        return;
    };
    let mut action = moduwu_design::DialogAction::None;
    moduwu_design::Dialog::new("library-folder-move-confirmation", tr("Move folder?"))
        .show_with_footer(
            ui.ctx(),
            |ui| {
                ui.label(tr_fmt(
                    "Move {source} into {destination}?",
                    &[
                        ("source", &source.display()),
                        ("destination", &destination_parent.display()),
                    ],
                ));
            },
            |ui| {
                action = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    tr("Move folder"),
                    true,
                    false,
                    moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
                );
            },
        );
    if action == moduwu_design::DialogAction::None {
        return;
    }
    let confirmed = app.library.folder_move_confirmation.take();
    if action == moduwu_design::DialogAction::Confirm {
        if let (Some(root), Some(folder_move)) = (app.library.root_folder.clone(), confirmed) {
            app.library.start_folder_operation(
                LibraryFolderOperation::Move {
                    root,
                    source: folder_move.source,
                    destination_parent: folder_move.destination_parent,
                    new_name: None,
                },
                ui.ctx(),
            );
        }
    }
}

pub(super) fn show_library_folder_dialogs(ui: &mut Ui, app: &mut CalibRawApp) {
    let mut close_name_dialog = false;
    let mut name_operation = None;
    if let Some(dialog) = app.library.folder_name_dialog.as_mut() {
        let title = match dialog.kind {
            LibraryFolderNameDialogKind::Create { .. } => tr("New folder"),
            LibraryFolderNameDialogKind::Rename { .. } => tr("Rename folder"),
        };
        let confirm_label = match dialog.kind {
            LibraryFolderNameDialogKind::Create { .. } => tr("Create"),
            LibraryFolderNameDialogKind::Rename { .. } => tr("Rename"),
        };
        let mut action = moduwu_design::DialogAction::None;
        moduwu_design::Dialog::new("library-folder-name-dialog", title).show_with_footer(
            ui.ctx(),
            |ui| {
                ui.label(tr("Folder name"));
                let response = moduwu_design::dialog_text_field(
                    ui,
                    &mut dialog.name,
                    "library-folder-name-input",
                    "",
                );
                moduwu_design::request_initial_focus(&response, &mut dialog.focus_requested);
                show_dialog_error(ui, dialog.error.as_deref());
            },
            |ui| {
                action = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    confirm_label,
                    true,
                    false,
                    moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
                );
            },
        );
        match action {
            moduwu_design::DialogAction::Cancel => close_name_dialog = true,
            moduwu_design::DialogAction::Confirm => match validate_folder_name(&dialog.name) {
                Ok(_) => match app.library.root_folder.clone() {
                    None => close_name_dialog = true,
                    Some(root) => match &dialog.kind {
                        LibraryFolderNameDialogKind::Create { parent } => {
                            name_operation = Some(LibraryFolderOperation::Create {
                                root,
                                parent: parent.clone(),
                                name: dialog.name.clone(),
                            });
                            close_name_dialog = true;
                        }
                        LibraryFolderNameDialogKind::Rename { source } => {
                            if let Some(parent) = source.parent() {
                                name_operation = Some(LibraryFolderOperation::Move {
                                    root,
                                    source: source.clone(),
                                    destination_parent: parent.to_path_buf(),
                                    new_name: Some(dialog.name.clone()),
                                });
                                close_name_dialog = true;
                            } else {
                                dialog.error =
                                    Some(tr("This folder has no parent folder.").to_owned());
                            }
                        }
                    },
                },
                Err(error) => dialog.error = Some(error),
            },
            moduwu_design::DialogAction::None => {}
        }
    }
    if close_name_dialog {
        app.library.folder_name_dialog = None;
    }
    if let Some(operation) = name_operation {
        app.library.start_folder_operation(operation, ui.ctx());
    }

    show_library_folder_move_dialog(ui, app);

    let delete_target = app.library.folder_delete_confirmation.clone();
    let mut close_delete = false;
    let mut confirm_delete = false;
    if let Some(target) = delete_target.as_ref() {
        let mut action = moduwu_design::DialogAction::None;
        moduwu_design::Dialog::new("library-folder-delete-confirmation", tr("Delete folder?"))
            .show_with_footer(
                ui.ctx(),
                |ui| {
                    ui.label(tr_fmt(
                        "Delete {target} and everything inside it?",
                        &[("target", &target.display())],
                    ));
                    ui.label(
                        egui::RichText::new(tr("This cannot be undone."))
                            .strong()
                            .color(ui.visuals().warn_fg_color),
                    );
                },
                |ui| {
                    action = moduwu_design::dialog_confirmation_actions(
                        ui,
                        tr("Cancel"),
                        tr("Delete Folder"),
                        true,
                        true,
                        moduwu_design::DialogKeyboard::CLOSE_ONLY,
                    );
                },
            );
        match action {
            moduwu_design::DialogAction::Cancel => close_delete = true,
            moduwu_design::DialogAction::Confirm => {
                confirm_delete = true;
                close_delete = true;
            }
            moduwu_design::DialogAction::None => {}
        }
    }
    if close_delete {
        app.library.folder_delete_confirmation = None;
    }
    if confirm_delete {
        if let (Some(root), Some(target)) = (app.library.root_folder.clone(), delete_target) {
            if app
                .open_folder_photo()
                .is_some_and(|photo| photo.path().starts_with(&target))
            {
                app.detach_open_photo();
                app.develop.current_path = None;
            }
            app.library
                .start_folder_operation(LibraryFolderOperation::Delete { root, target }, ui.ctx());
        }
    }
}

pub(super) fn validate_library_item_name(name: &str, raw: bool) -> Result<(), String> {
    if name.is_empty()
        || name.trim() != name
        || name.contains(['/', '\\'])
        || name.contains('"')
        || name.chars().any(char::is_control)
    {
        return Err(tr("Enter a single safe name without leading or trailing spaces.").to_owned());
    }
    if raw && !crate::pipeline::is_supported_image_path(Path::new(name)) {
        return Err(tr("Keep a supported photo filename extension.").to_owned());
    }
    Ok(())
}

pub(super) fn show_library_raw_name_dialog(
    ui: &mut Ui,
    app: &mut CalibRawApp,
    frame: &eframe::Frame,
) {
    let mut close = false;
    let mut rename = None;
    if let Some(dialog) = app.library.raw_name_dialog.as_mut() {
        let mut action = moduwu_design::DialogAction::None;
        moduwu_design::Dialog::new("library-raw-name-dialog", tr("Rename Photo")).show_with_footer(
            ui.ctx(),
            |ui| {
                ui.label(tr("Filename"));
                let response = moduwu_design::dialog_text_field(
                    ui,
                    &mut dialog.name,
                    "library-raw-name-input",
                    "",
                );
                moduwu_design::request_initial_focus(&response, &mut dialog.focus_requested);
                show_dialog_error(ui, dialog.error.as_deref());
            },
            |ui| {
                action = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    tr("Rename"),
                    true,
                    false,
                    moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
                );
            },
        );
        match action {
            moduwu_design::DialogAction::Cancel => close = true,
            moduwu_design::DialogAction::Confirm => {
                match validate_library_item_name(&dialog.name, true) {
                    Ok(()) => rename = Some((dialog.asset.clone(), dialog.name.clone())),
                    Err(error) => dialog.error = Some(error),
                }
            }
            moduwu_design::DialogAction::None => {}
        }
    }
    if close {
        app.library.raw_name_dialog = None;
    }

    let Some((asset, name)) = rename else {
        return;
    };

    let path = match &asset.locator {
        SidecarTarget::Desktop(photo) => photo.path().to_owned(),
        SidecarTarget::Android(photo) => {
            let photo = photo.clone();
            rename_media_library_photo(app, asset, photo, name);
            return;
        }
    };
    let open = app.close_open_version_of(&asset.locator);
    if open.is_some() {
        app.develop.current_path = None;
    }

    match rename_raw_bundle(&path, &name) {
        Ok(destination) => {
            let renamed = SidecarTarget::Desktop(PhotoFile::original(&destination));
            photo_renamed(app, ui.ctx(), &asset, &renamed, &name);
            if let Some(open) = open {
                let photo = PhotoFile::new(destination, open.copy());
                app.open_document(crate::app::DocumentSource::desktop(photo, name), frame);
            }
        }
        Err(error) => {
            photo_not_renamed(app, error);
            if let Some(open) = open.filter(|_| path.is_file()) {
                let label = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(tr("local RAW"))
                    .to_owned();
                let photo = PhotoFile::new(path, open.copy());
                app.open_document(crate::app::DocumentSource::desktop(photo, label), frame);
            }
        }
    }
}

/// Shows every version of the photo of `asset` as one of `renamed`, its file
/// under the new `name`, and closes the dialog.
fn photo_renamed(
    app: &mut CalibRawApp,
    ctx: &egui::Context,
    asset: &LibraryAsset,
    renamed: &SidecarTarget,
    name: &str,
) {
    if let Some(clipboard) = app.library.image_clipboard.as_mut() {
        for copied in &mut clipboard.assets {
            if copied.locator.same_file(&asset.locator) {
                *copied = renamed_library_asset(copied, renamed);
            }
        }
    }
    app.library.raw_name_dialog = None;
    app.library.clear_selection();
    app.library.refresh(ctx);
    app.library.status = tr_fmt("Renamed photo to {name}.", &[("name", &name)]);
}

fn photo_not_renamed(app: &mut CalibRawApp, error: String) {
    app.library.status.clone_from(&error);
    if let Some(dialog) = app.library.raw_name_dialog.as_mut() {
        dialog.error = Some(error);
    }
}

/// Renames a media-library photo on a worker, where its provider can take as
/// long as it needs. The open photo is closed for it and opened again.
fn rename_media_library_photo(
    app: &mut CalibRawApp,
    asset: LibraryAsset,
    photo: LibraryPhoto,
    name: String,
) {
    let open = app.close_open_version_of(&asset.locator);
    let platform = Arc::clone(&app.library.platform);
    app.start_library_job(
        LibraryJob::Rename,
        move || {
            let renamed =
                platform.rename_library_document(&photo.raw_uri, &photo.display_name, &name);
            (asset, name, renamed)
        },
        move |app, frame, ctx, (asset, name, renamed)| match renamed {
            Ok(renamed_uri) => {
                let renamed = SidecarTarget::Android(LibraryPhoto {
                    raw_uri: renamed_uri,
                    display_name: name.clone(),
                    copy: None,
                });
                if let Some(open) = open {
                    app.open_photo(renamed.with_copy(open.copy()), frame);
                }
                photo_renamed(app, ctx, &asset, &renamed, &name);
            }
            Err(error) => {
                if let Some(open) = open {
                    app.open_photo(open, frame);
                }
                photo_not_renamed(app, error);
            }
        },
    );
}
