//! The open photo's snapshots: the section at the top of the History panel,
//! and its dialogs.
use crate::app::{AppAction, CalibRawApp, ShortcutAction, SnapshotDialog};
use crate::i18n::{tr, tr_fmt};
use crate::sidecar::{SnapshotId, SnapshotInfo};
use crate::ui::components::preview_list::pointer_previews;
use crate::ui::side_panel::{HistoryRow, RowIcon};
use eframe::egui::{self, Ui};
use egui_phosphor::bold;
use moduwu_design::{DialogAction, DialogKeyboard, MenuItem};

#[derive(Clone, Copy)]
enum RowAction {
    Restore,
    Rename,
    Update,
    Delete,
}

/// The snapshots, newest first, under a heading with a button that makes one.
/// Resting the pointer on a snapshot shows it on the preview; a click returns
/// the edit to it.
pub(super) fn show_section(ui: &mut Ui, app: &mut CalibRawApp) {
    show_heading(ui, app);
    let mut action = None;
    let mut hovered = None;
    let restoring = app.snapshot_being_restored();
    let can_save = app.can_save_edits();
    if !app.snapshots().is_empty() {
        moduwu_design::tree(ui, |ui| {
            for info in app.snapshots().iter().rev() {
                let row = snapshot_row(ui, info, restoring == Some(info.id));
                moduwu_design::context_menu(&row, |ui| {
                    moduwu_design::menu_title(ui, &info.name);
                    if let Some(chosen) = row_menu(ui, can_save) {
                        action = Some((chosen, info.id));
                    }
                });
                if row.clicked() {
                    action = Some((RowAction::Restore, info.id));
                } else if (row.hovered() || row.has_focus()) && pointer_previews(ui) {
                    hovered = Some(info.id);
                }
            }
        });
        ui.add_space(moduwu_design::SECTION_BOTTOM_SPACE);
    }
    match action {
        Some((action, id)) => run(app, action, id),
        None => {
            if let Some(id) = hovered {
                app.request_snapshot_preview(id);
            }
        }
    }
}

fn show_heading(ui: &mut Ui, app: &mut CalibRawApp) {
    let metrics = moduwu_design::Metrics::of(ui.ctx());
    let height = moduwu_design::section_header_height(metrics);
    let tip = match app.preferences.shortcuts.label(ShortcutAction::NewSnapshot) {
        Some(keys) => format!("{} ({keys})", tr("New snapshot")),
        None => tr("New snapshot").to_owned(),
    };
    let enabled = app.action_enabled(AppAction::NewSnapshot);
    let mut create = false;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            moduwu_design::section_header_row(ui, tr("Snapshots"), false, |ui| {
                let edge = egui::Vec2::splat(metrics.control_height);
                let button = ui
                    .add_enabled_ui(enabled, |ui| {
                        moduwu_design::ghost_icon_button(ui, moduwu_design::Icon::Plus, edge, &tip)
                    })
                    .inner;
                create = button.clicked();
                vec![button.rect]
            });
        },
    );
    if create {
        app.dispatch_action(AppAction::NewSnapshot);
    }
}

fn snapshot_row(ui: &mut Ui, info: &SnapshotInfo, restoring: bool) -> egui::Response {
    let row = HistoryRow {
        id: ui.make_persistent_id(("snapshot", info.id)),
        icon: if restoring {
            RowIcon::Spinner
        } else {
            RowIcon::Glyph(bold::BOOKMARK_SIMPLE)
        },
        title: &info.name,
        values: None,
        selected: None,
        dimmed: false,
    }
    .show(ui);
    match saved_date(info.saved_ms) {
        Some(date) => row.on_hover_text(format!(
            "{}\n{}",
            info.name,
            tr_fmt("Saved {date}", &[("date", &date)])
        )),
        None => row.on_hover_text(&info.name),
    }
}

fn saved_date(saved_ms: u64) -> Option<String> {
    let saved = jiff::Timestamp::from_millisecond(i64::try_from(saved_ms).ok()?).ok()?;
    let saved = saved.to_zoned(jiff::tz::TimeZone::system());
    Some(saved.strftime("%Y-%m-%d %H:%M").to_string())
}

fn row_menu(ui: &mut Ui, can_save: bool) -> Option<RowAction> {
    let mut chosen = None;
    let mut item = |ui: &mut Ui, enabled: bool, item: MenuItem<'_>, action: RowAction| {
        if ui.add_enabled(enabled, item).clicked() {
            chosen = Some(action);
            ui.close();
        }
    };
    let restore = MenuItem::new(tr("Restore")).icon(bold::ARROW_COUNTER_CLOCKWISE);
    item(ui, true, restore, RowAction::Restore);
    let rename = MenuItem::new(tr("Rename…")).icon(bold::PENCIL_SIMPLE);
    item(ui, can_save, rename, RowAction::Rename);
    let update = MenuItem::new(tr("Update with current edit")).icon(bold::ARROWS_CLOCKWISE);
    item(ui, can_save, update, RowAction::Update);
    ui.separator();
    let delete = MenuItem::new(tr("Delete…"))
        .icon(moduwu_design::Icon::Trash)
        .destructive();
    item(ui, can_save, delete, RowAction::Delete);
    chosen
}

fn run(app: &mut CalibRawApp, action: RowAction, id: SnapshotId) {
    match action {
        RowAction::Restore => {
            app.dispatch_action(AppAction::RestoreSnapshot(id));
        }
        RowAction::Rename => app.rename_snapshot(id),
        RowAction::Update => app.update_snapshot(id),
        RowAction::Delete => app.ask_to_delete_snapshot(id),
    }
}

/// The open snapshot dialog. Shown on top of every tab.
pub(crate) fn show_dialog(ctx: &egui::Context, app: &mut CalibRawApp) {
    let choice = match app.persistence.snapshots.dialog.as_mut() {
        None => return,
        Some(SnapshotDialog::Name(editor)) => {
            let creates = editor.creates();
            show_name_dialog(ctx, creates, &mut editor.name, &mut editor.focus_requested)
        }
        Some(SnapshotDialog::Delete(info)) => show_confirmation(
            ctx,
            "snapshot-delete-confirmation",
            tr("Delete snapshot?"),
            &tr_fmt("“{name}” will be deleted.", &[("name", &info.name)]),
            tr("Delete"),
        ),
        Some(SnapshotDialog::ClearHistory) => show_confirmation(
            ctx,
            "history-clear-confirmation",
            tr("Clear history?"),
            tr("This removes all undo and redo steps for this photo. Current edits and snapshots are kept."),
            tr("Delete"),
        ),
        Some(SnapshotDialog::OtherProfile(info)) => show_confirmation(
            ctx,
            "snapshot-profile-confirmation",
            tr("Restore snapshot?"),
            &tr_fmt(
                "“{name}” uses another camera profile. Restoring it clears the edit history, so you cannot undo it.",
                &[("name", &info.name)],
            ),
            tr("Restore"),
        ),
    };
    match choice {
        DialogAction::Confirm => app.confirm_snapshot_dialog(),
        DialogAction::Cancel => app.persistence.snapshots.dialog = None,
        DialogAction::None => {}
    }
}

fn show_name_dialog(
    ctx: &egui::Context,
    creates: bool,
    name: &mut String,
    focus_requested: &mut bool,
) -> DialogAction {
    let (title, confirm) = if creates {
        (tr("New snapshot"), tr("Save snapshot"))
    } else {
        (tr("Rename snapshot"), tr("Rename"))
    };
    let named = std::cell::Cell::new(false);
    let mut choice = DialogAction::None;
    moduwu_design::Dialog::new("snapshot-name-dialog", title)
        .size(moduwu_design::DialogSize::Compact)
        .show_with_footer(
            ctx,
            |ui| {
                ui.label(tr("Name"));
                let field = moduwu_design::dialog_text_field(ui, name, "snapshot-name", "");
                moduwu_design::request_initial_focus(&field, focus_requested);
                named.set(!name.trim().is_empty());
            },
            |ui| {
                choice = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    confirm,
                    named.get(),
                    false,
                    DialogKeyboard::CONFIRM_ON_ENTER,
                );
            },
        );
    choice
}

/// Asks before an action that cannot be undone.
fn show_confirmation(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    message: &str,
    confirm: &str,
) -> DialogAction {
    let mut choice = DialogAction::None;
    moduwu_design::Dialog::new(id, title).show_with_footer(
        ctx,
        |ui| {
            ui.add(egui::Label::new(message).wrap());
        },
        |ui| {
            choice = moduwu_design::dialog_confirmation_actions(
                ui,
                tr("Cancel"),
                confirm,
                true,
                true,
                DialogKeyboard::CLOSE_ONLY,
            );
        },
    );
    choice
}
