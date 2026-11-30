//! The Presets sidebar panel, its dialogs and the "Apply preset" menus.
use crate::app::{CalibRawApp, GroupDialogMode, PresetEditor, PresetEditorMode};
use crate::i18n::{tr, tr_fmt};
use crate::platform::PlatformCaps;
use crate::presets::DeletedGroupPresets;
use crate::sidecar::EditSelection;
use crate::ui::components::adjustment_slider::AdjustmentSlider;
use crate::ui::components::preview_list::pointer_previews;
use eframe::egui::{self, Ui};
use egui_phosphor::regular;
use moduwu_design::MenuItem;
use std::path::PathBuf;

#[derive(Clone, Debug)]
enum PresetAction {
    Apply(PathBuf),
    Rename(PathBuf),
    Export(PathBuf),
    Delete(PathBuf),
    NewPreset(String),
    NewGroup,
    Import,
    RenameGroup(String),
    DeleteGroup(String),
}

/// Presets grouped for display. Collected up front so drawing does not hold
/// a borrow of the app.
#[derive(Clone, Debug, Default)]
pub(crate) struct PresetList {
    groups: Vec<PresetListGroup>,
}

#[derive(Clone, Debug)]
struct PresetListGroup {
    name: String,
    presets: Vec<PresetListEntry>,
}

#[derive(Clone, Debug)]
struct PresetListEntry {
    path: PathBuf,
    name: String,
    summary: String,
}

impl PresetList {
    /// Every group with its presets, including empty groups.
    pub(crate) fn from_app(app: &CalibRawApp) -> Self {
        let groups = app
            .presets
            .groups()
            .iter()
            .map(|group| PresetListGroup {
                name: group.clone(),
                presets: app
                    .presets
                    .all()
                    .iter()
                    .filter(|stored| {
                        crate::presets::find_group(
                            std::slice::from_ref(group),
                            stored.preset.group(),
                        )
                        .is_some()
                    })
                    .map(|stored| PresetListEntry {
                        path: stored.path.clone(),
                        name: stored.preset.name().to_owned(),
                        summary: selection_summary(stored.preset.selection()),
                    })
                    .collect(),
            })
            .collect();
        Self { groups }
    }

    /// Whether there is no preset to apply. Empty groups do not count.
    pub(crate) fn is_empty(&self) -> bool {
        self.groups.iter().all(|group| group.presets.is_empty())
    }

    /// Menu items for every preset, one submenu per group when there are
    /// several. Returns the preset that was chosen.
    pub(crate) fn show_menu(&self, ui: &mut Ui) -> Option<PathBuf> {
        let mut chosen = None;
        let mut show_entries = |ui: &mut Ui, group: &PresetListGroup| {
            for entry in &group.presets {
                if ui
                    .add(MenuItem::new(&entry.name))
                    .on_hover_text(&entry.summary)
                    .clicked()
                {
                    chosen = Some(entry.path.clone());
                    ui.close();
                }
            }
        };
        let groups: Vec<_> = self
            .groups
            .iter()
            .filter(|group| !group.presets.is_empty())
            .collect();
        match groups.as_slice() {
            [group] => show_entries(ui, group),
            groups => {
                for group in groups {
                    moduwu_design::submenu(ui, MenuItem::new(&group.name), |ui| {
                        show_entries(ui, group)
                    });
                }
            }
        }
        chosen
    }
}

/// A one-line description of what a preset changes, such as
/// "Light, Color, Effects · Masks".
fn selection_summary(selection: EditSelection) -> String {
    if selection.is_empty() {
        return tr("No supported settings yet").to_owned();
    }
    let mut parts: Vec<&str> = selection
        .adjustment_groups
        .iter()
        .map(|group| tr(group.label()))
        .collect();
    let mut extras = Vec::new();
    for (included, label) in [
        (selection.raw_processing, tr("RAW processing")),
        (selection.camera_profile, tr("Camera profile")),
        (selection.lut, tr("LUT")),
        (selection.masks, tr("Masks")),
        (selection.ai_masks, tr("AI masks")),
        (selection.geometry, tr("Crop & geometry")),
        (selection.lens_correction, tr("Lens correction")),
    ] {
        if included {
            extras.push(label);
        }
    }
    let adjustments = parts.join(", ");
    parts.clear();
    if !adjustments.is_empty() {
        parts.push(&adjustments);
    }
    let extras = extras.join(", ");
    if !extras.is_empty() {
        parts.push(&extras);
    }
    parts.join(" · ")
}

/// The active preset group, its rows and creation actions.
pub(crate) fn show_panel(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
    let list = PresetList::from_app(app);
    let mut action = None;

    if let Some((name, amount)) = app.applied_preset_amount() {
        let name = name.to_owned();
        let mut percent = amount * 100.0;
        let changed = moduwu_design::flat_section(ui, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(&name).strong()).truncate());
            AdjustmentSlider::new(tr("Amount"), &mut percent, 0.0..=100.0)
                .decimals(0)
                .step(1.0)
                .reset_to(100.0)
                .show(ui)
        })
        .inner;
        if changed {
            app.set_applied_preset_amount(percent / 100.0);
        }
    }

    let mut notes = Vec::new();
    if !app.presets.is_available() {
        notes.push((
            tr("Presets are unavailable because CalibRaw has no settings folder.").to_owned(),
            ui.visuals().warn_fg_color,
            None,
        ));
    }
    if !app.presets.load_failures.is_empty() {
        let count = app.presets.load_failures.len();
        notes.push((
            if count == 1 {
                tr_fmt(
                    "{count} preset file could not be read.",
                    &[("count", &count)],
                )
            } else {
                tr_fmt(
                    "{count} preset files could not be read.",
                    &[("count", &count)],
                )
            },
            ui.visuals().warn_fg_color,
            Some(app.presets.load_failures.join("\n")),
        ));
    }
    if !notes.is_empty() {
        moduwu_design::flat_section(ui, |ui| {
            for (text, color, details) in &notes {
                let response = show_note(ui, text, *color);
                if let Some(details) = details {
                    response.on_hover_text(details);
                }
            }
        });
    }

    let caps = app.caps();
    let can_create_preset = app.can_create_preset();
    let mut hovered = None;
    if !list.groups.is_empty() {
        let mut index = app
            .presets
            .panel_group
            .as_ref()
            .map_or(0, |(previous, index)| {
                list.groups
                    .iter()
                    .position(|group| group.name == *previous)
                    .unwrap_or((*index).min(list.groups.len() - 1))
            });
        show_preset_group_selector(ui, &list.groups, &mut index, can_create_preset, &mut action);
        let group = &list.groups[index];
        if app
            .presets
            .panel_group
            .as_ref()
            .is_none_or(|(name, old)| *old != index || *name != group.name)
        {
            app.presets.panel_group = Some((group.name.clone(), index));
        }
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let compact = metrics.density.is_compact() && !metrics.touch_layout;
        let active = app.selected_preset_path();
        let mut rows = |ui: &mut Ui| {
            for (row, entry) in group.presets.iter().enumerate() {
                if compact && row > 0 {
                    moduwu_design::section_divider(ui);
                }
                if show_preset_row(
                    ui,
                    caps,
                    entry,
                    active == Some(entry.path.as_path()),
                    compact,
                    &mut action,
                ) {
                    hovered = Some(entry.path.clone());
                }
            }
        };
        if compact && !group.presets.is_empty() {
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .stroke(egui::Stroke::new(
                    1.0,
                    moduwu_design::divider_color(ui.visuals()),
                ))
                .corner_radius(8.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    rows(ui);
                });
        } else {
            rows(ui);
        }
        if show_new_preset(ui, can_create_preset).clicked() {
            action = Some(PresetAction::NewPreset(group.name.clone()));
        }
    }
    if ui
        .add_enabled_ui(app.presets.is_available(), |ui| {
            moduwu_design::full_width_button(
                ui,
                format!("{}  {}", egui_phosphor::regular::PLUS, tr("New group")),
            )
        })
        .inner
        .clicked()
    {
        action = Some(PresetAction::NewGroup);
    }
    moduwu_design::card_gap(ui);
    if ui
        .add_enabled_ui(app.presets.is_available(), |ui| {
            moduwu_design::full_width_button(
                ui,
                format!(
                    "{}  {}",
                    egui_phosphor::regular::DOWNLOAD_SIMPLE,
                    tr("Import presets")
                ),
            )
        })
        .inner
        .clicked()
    {
        action = Some(PresetAction::Import);
    }
    // A touch has no hover; a tap applies the preset directly.
    if let Some(path) = hovered.filter(|_| pointer_previews(ui)) {
        app.presets.hover.request(path);
    }

    match action {
        Some(PresetAction::Apply(path)) => app.apply_preset_to_current(&path, frame),
        Some(PresetAction::Rename(path)) => app.open_rename_preset_editor(&path),
        Some(PresetAction::Export(path)) => app.export_preset(&path),
        Some(PresetAction::Delete(path)) => app.presets.pending_delete = Some(path),
        Some(PresetAction::NewPreset(group)) => app.open_new_preset_editor(group),
        Some(PresetAction::NewGroup) => app.open_group_dialog(GroupDialogMode::Create),
        Some(PresetAction::Import) => app.choose_preset_files_to_import(),
        Some(PresetAction::RenameGroup(group)) => {
            app.open_group_dialog(GroupDialogMode::Rename { group });
        }
        Some(PresetAction::DeleteGroup(group)) => app.presets.pending_group_delete = Some(group),
        None => {}
    }
}

fn show_note(ui: &mut Ui, text: &str, color: egui::Color32) -> egui::Response {
    ui.add(egui::Label::new(egui::RichText::new(text).small().color(color)).wrap())
}

/// Select a group or open the selected group's management actions.
fn show_preset_group_selector(
    ui: &mut Ui,
    groups: &[PresetListGroup],
    selected: &mut usize,
    can_create_preset: bool,
    action: &mut Option<PresetAction>,
) {
    let height = moduwu_design::Metrics::of(ui.ctx()).control_height;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let group = &groups[*selected].name;
            let more = moduwu_design::ghost_icon_button(
                ui,
                regular::DOTS_THREE,
                moduwu_design::toolbar_icon_size(),
                tr("More actions"),
            );
            moduwu_design::dropdown_menu(&more, |ui| {
                moduwu_design::menu_title(ui, group);
                if ui
                    .add_enabled(
                        can_create_preset,
                        MenuItem::new(tr("New preset in this group")).icon(regular::PLUS),
                    )
                    .clicked()
                {
                    *action = Some(PresetAction::NewPreset(group.clone()));
                    ui.close();
                }
                if ui
                    .add(MenuItem::new(tr("Rename group…")).icon(regular::PENCIL_SIMPLE))
                    .clicked()
                {
                    *action = Some(PresetAction::RenameGroup(group.clone()));
                    ui.close();
                }
                ui.separator();
                let delete = MenuItem::new(tr("Delete group…"))
                    .icon(regular::TRASH)
                    .destructive();
                if ui.add(delete).clicked() {
                    *action = Some(PresetAction::DeleteGroup(group.clone()));
                    ui.close();
                }
            });
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let width = ui.available_width();
                let limit = width / groups.len() as f32 - 16.0;
                let font = egui::TextStyle::Button.resolve(ui.style());
                let fits = groups.len() <= 4
                    && ui.fonts_mut(|fonts| {
                        groups.iter().all(|group| {
                            fonts
                                .layout_no_wrap(
                                    group.name.clone(),
                                    font.clone(),
                                    egui::Color32::WHITE,
                                )
                                .size()
                                .x
                                <= limit
                        })
                    });
                if fits && groups.len() > 1 {
                    let labels: Vec<_> = groups
                        .iter()
                        .enumerate()
                        .map(|(index, group)| (index, group.name.as_str()))
                        .collect();
                    moduwu_design::segmented_control(ui, selected, &labels, width);
                } else if groups.len() == 1 {
                    ui.add(egui::Label::new(egui::RichText::new(group).strong()).truncate());
                } else {
                    moduwu_design::combo_box("preset-panel-group", group, width)
                        .title(tr("Preset group"))
                        .show_ui(ui, |ui| {
                            for (index, group) in groups.iter().enumerate() {
                                ui.selectable_value(selected, index, &group.name);
                            }
                        });
                }
            });
        },
    );
}

fn show_new_preset(ui: &mut Ui, enabled: bool) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        moduwu_design::dashed_button(ui, regular::PLUS, tr("New preset"))
    })
    .inner
    .on_disabled_hover_text(tr("Open a photo to create a preset from its settings"))
}

/// Presets use individual outlined rows, or one grouped list at compact density.
fn show_preset_row(
    ui: &mut Ui,
    caps: PlatformCaps,
    entry: &PresetListEntry,
    selected: bool,
    compact: bool,
    action: &mut Option<PresetAction>,
) -> bool {
    let height = if compact {
        28.0
    } else {
        moduwu_design::Metrics::of(ui.ctx())
            .control_height
            .max(36.0)
    };
    ui.push_id(&entry.path, |ui| {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::hover(),
        );
        let (fill, outline) = if selected {
            let color = moduwu_design::selection_outline(ui.visuals());
            (
                ui.visuals()
                    .panel_fill
                    .lerp_to_gamma(ui.visuals().selection.bg_fill, 0.22),
                if compact {
                    egui::Stroke::NONE
                } else {
                    egui::Stroke::new(2.0, color)
                },
            )
        } else {
            (
                ui.visuals().panel_fill,
                if compact {
                    egui::Stroke::NONE
                } else {
                    egui::Stroke::new(1.0, moduwu_design::divider_color(ui.visuals()))
                },
            )
        };
        ui.painter().rect(
            rect,
            if compact { 0.0 } else { 8.0 },
            fill,
            outline,
            egui::StrokeKind::Inside,
        );

        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        row.shrink_clip_rect(rect);
        if caps.is_mobile() {
            let more = moduwu_design::ghost_icon_button(
                &mut row,
                regular::DOTS_THREE,
                egui::Vec2::splat(height),
                tr("More actions"),
            );
            moduwu_design::dropdown_menu(&more, |ui| {
                moduwu_design::menu_title(ui, &entry.name);
                preset_actions_menu(ui, caps, entry, action);
            });
        }
        row.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let button = egui::Button::selectable(selected, ())
                .left_text(entry.name.as_str())
                .right_text(if selected { regular::CHECK } else { "" })
                .frame(false)
                .truncate();
            let response = ui.add_sized(egui::vec2(ui.available_width(), height), button);
            if caps.is_desktop() {
                moduwu_design::context_menu(&response, |ui| {
                    preset_actions_menu(ui, caps, entry, action)
                });
            }
            if response.clicked() {
                *action = Some(PresetAction::Apply(entry.path.clone()));
            }
            response.hovered() && !egui::Popup::is_any_open(ui.ctx())
        })
        .inner
    })
    .inner
}

fn preset_actions_menu(
    ui: &mut Ui,
    caps: PlatformCaps,
    entry: &PresetListEntry,
    action: &mut Option<PresetAction>,
) {
    if ui
        .add(MenuItem::new(tr("Apply to this photo")).icon(regular::PALETTE))
        .clicked()
    {
        *action = Some(PresetAction::Apply(entry.path.clone()));
        ui.close();
    }
    if ui
        .add(MenuItem::new(tr("Rename…")).icon(regular::PENCIL_SIMPLE))
        .clicked()
    {
        *action = Some(PresetAction::Rename(entry.path.clone()));
        ui.close();
    }
    if caps.has_folders()
        && ui
            .add(MenuItem::new(tr("Export…")).icon(regular::EXPORT))
            .clicked()
    {
        *action = Some(PresetAction::Export(entry.path.clone()));
        ui.close();
    }
    ui.separator();
    let delete_item = MenuItem::new(tr("Delete…"))
        .icon(regular::TRASH)
        .destructive();
    if ui.add(delete_item).clicked() {
        *action = Some(PresetAction::Delete(entry.path.clone()));
        ui.close();
    }
}

/// The preset editor and delete confirmation. Shown on top of every tab.
pub(crate) fn show_dialogs(ctx: &egui::Context, app: &mut CalibRawApp) {
    show_editor(ctx, app);
    // Drawn after the editor so it opens on top of it.
    show_group_dialog(ctx, app);
    show_group_delete_confirmation(ctx, app);
    show_delete_confirmation(ctx, app);
}

fn show_editor(ctx: &egui::Context, app: &mut CalibRawApp) {
    let groups = app.presets.groups().to_vec();
    // The group dialog on top owns the keyboard and pointer.
    let group_dialog_open = app.presets.group_dialog.is_some();
    let replaces_existing = app.presets.editor.as_ref().is_some_and(|editor| {
        matches!(editor.mode, PresetEditorMode::Create { .. })
            && app
                .presets
                .find_named_native(&editor.name, &editor.group, None)
                .is_some()
    });
    let Some(editor) = app.presets.editor.as_mut() else {
        return;
    };

    let creating = matches!(editor.mode, PresetEditorMode::Create { .. });
    let mut open_group_dialog = false;
    // The body updates eligibility before the fixed footer is drawn, without
    // making either closure hold a second borrow of the editor.
    let confirm_enabled = std::cell::Cell::new(false);
    let mut choice = moduwu_design::DialogAction::None;
    moduwu_design::Dialog::new(
        "preset-editor-dialog",
        if creating {
            tr("New preset")
        } else {
            tr("Rename preset")
        },
    )
    .size(if creating {
        moduwu_design::DialogSize::Wide
    } else {
        moduwu_design::DialogSize::Compact
    })
    .show_with_footer(
        ctx,
        |ui| {
            if group_dialog_open {
                ui.disable();
            }
            ui.label(tr("Name"));
            let response = moduwu_design::dialog_text_field(
                ui,
                &mut editor.name,
                "preset-editor-name",
                tr("e.g. Warm matte"),
            );
            moduwu_design::request_initial_focus(&response, &mut editor.focus_requested);

            ui.label(tr("Group"));
            open_group_dialog |= show_group_dropdown(ui, editor, &groups);

            if let PresetEditorMode::Create { edits } = &editor.mode {
                moduwu_design::card_gap(ui);
                crate::ui::edit_selection::show_selection_controls(
                    ui,
                    &mut editor.selection,
                    edits,
                    crate::ui::edit_selection::SelectionPurpose::Preset,
                );
            }

            if replaces_existing {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(tr(
                            "A preset with this name exists in this group and will be replaced.",
                        ))
                        .small()
                        .color(ui.visuals().warn_fg_color),
                    )
                    .wrap(),
                );
            }
            if let Some(error) = &editor.error {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(error)
                            .small()
                            .color(ui.visuals().error_fg_color),
                    )
                    .wrap(),
                );
            }

            confirm_enabled
                .set(!editor.name.trim().is_empty() && (!creating || !editor.selection.is_empty()));
        },
        |ui| {
            if group_dialog_open {
                ui.disable();
            }
            let confirm_label = match (creating, replaces_existing) {
                (true, true) => tr("Replace"),
                (true, false) => tr("Save preset"),
                (false, _) => tr("Rename"),
            };
            choice = moduwu_design::dialog_confirmation_actions(
                ui,
                tr("Cancel"),
                confirm_label,
                confirm_enabled.get(),
                false,
                moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
            );
        },
    );

    if open_group_dialog {
        app.open_group_dialog(GroupDialogMode::Create);
    }
    match choice {
        moduwu_design::DialogAction::Cancel => app.presets.editor = None,
        moduwu_design::DialogAction::Confirm => app.confirm_preset_editor(),
        moduwu_design::DialogAction::None => {}
    }
}

/// The group dropdown: existing groups, the editor's group when it is new,
/// and "New group…". Returns whether "New group…" was chosen.
fn show_group_dropdown(ui: &mut Ui, editor: &mut PresetEditor, groups: &[String]) -> bool {
    let mut choices = groups.to_vec();
    let current = editor.group.to_lowercase();
    if !choices.iter().any(|group| group.to_lowercase() == current) {
        choices.insert(0, editor.group.clone());
    }
    let mut open_new_group = false;
    moduwu_design::combo_box(
        "preset-editor-group",
        editor.group.clone(),
        ui.available_width(),
    )
    .show_ui(ui, |ui| {
        for group in &choices {
            ui.selectable_value(&mut editor.group, group.clone(), group);
        }
        ui.separator();
        if ui
            .selectable_label(
                false,
                format!("{}  {}", egui_phosphor::regular::PLUS, tr("New group…")),
            )
            .clicked()
        {
            open_new_group = true;
        }
    });
    open_new_group
}

fn show_group_dialog(ctx: &egui::Context, app: &mut CalibRawApp) {
    let Some(dialog) = app.presets.group_dialog.as_mut() else {
        return;
    };
    let (title, confirm_label) = match dialog.mode {
        GroupDialogMode::Create => (tr("New group"), tr("Add group")),
        GroupDialogMode::Rename { .. } => (tr("Rename group"), tr("Rename")),
    };
    let mut choice = moduwu_design::DialogAction::None;
    let confirm_enabled = std::cell::Cell::new(false);
    moduwu_design::Dialog::new("preset-group-dialog", title).show_with_footer(
        ctx,
        |ui| {
            ui.label(tr("Group name"));
            let response = moduwu_design::dialog_text_field(
                ui,
                &mut dialog.name,
                "preset-group-name",
                tr("e.g. Film"),
            );
            moduwu_design::request_initial_focus(&response, &mut dialog.focus_requested);
            if let Some(error) = &dialog.error {
                show_note(ui, error, ui.visuals().error_fg_color);
            }
            confirm_enabled.set(!dialog.name.trim().is_empty());
        },
        |ui| {
            choice = moduwu_design::dialog_confirmation_actions(
                ui,
                tr("Cancel"),
                confirm_label,
                confirm_enabled.get(),
                false,
                moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
            );
        },
    );
    match choice {
        moduwu_design::DialogAction::Cancel => app.presets.group_dialog = None,
        moduwu_design::DialogAction::Confirm => app.confirm_group_dialog(),
        moduwu_design::DialogAction::None => {}
    }
}

fn show_group_delete_confirmation(ctx: &egui::Context, app: &mut CalibRawApp) {
    let Some(group) = app.presets.pending_group_delete.clone() else {
        return;
    };
    let count = PresetList::from_app(app)
        .groups
        .iter()
        .find(|listed| listed.name == group)
        .map_or(0, |listed| listed.presets.len());
    let can_move = crate::presets::find_group(
        std::slice::from_ref(&group),
        crate::presets::DEFAULT_PRESET_GROUP,
    )
    .is_none();

    let mut choice = None;
    let mut cancel = false;
    moduwu_design::Dialog::new("preset-group-delete-confirmation", tr("Delete group?"))
        .show_with_footer(
            ctx,
            |ui| {
                ui.add(
                    egui::Label::new(match count {
                        0 => tr_fmt("“{group}” will be deleted.", &[("group", &group)]),
                        1 => tr_fmt("“{group}” contains 1 preset.", &[("group", &group)]),
                        count => tr_fmt(
                            "“{group}” contains {count} presets.",
                            &[("group", &group), ("count", &count)],
                        ),
                    })
                    .wrap(),
                );
            },
            |ui| {
                let delete_label = if count == 0 {
                    tr("Delete")
                } else {
                    tr("Delete with presets")
                };
                if moduwu_design::destructive_button(ui, delete_label).clicked() {
                    choice = Some(DeletedGroupPresets::Delete);
                }
                if count > 0
                    && can_move
                    && moduwu_design::primary_action_button(
                        ui,
                        tr_fmt(
                            "Move presets to {group}",
                            &[("group", &crate::presets::DEFAULT_PRESET_GROUP)],
                        ),
                    )
                    .clicked()
                {
                    choice = Some(DeletedGroupPresets::MoveToDefaultGroup);
                }
                cancel |= moduwu_design::secondary_button(ui, tr("Cancel")).clicked();
                cancel |= choice.is_none()
                    && moduwu_design::dialog_keyboard_action(
                        ui,
                        moduwu_design::DialogKeyboard::CLOSE_ONLY,
                        false,
                    ) == moduwu_design::DialogAction::Cancel;
            },
        );
    if let Some(presets) = choice {
        app.presets.pending_group_delete = None;
        app.delete_preset_group(&group, presets);
    } else if cancel {
        app.presets.pending_group_delete = None;
    }
}

fn show_delete_confirmation(ctx: &egui::Context, app: &mut CalibRawApp) {
    let Some(path) = app.presets.pending_delete.clone() else {
        return;
    };
    let Some(name) = app.preset_at(&path).map(|preset| preset.name().to_owned()) else {
        app.presets.pending_delete = None;
        return;
    };
    let mut choice = moduwu_design::DialogAction::None;
    moduwu_design::Dialog::new("preset-delete-confirmation", tr("Delete preset?"))
        .show_with_footer(
            ctx,
            |ui| {
                ui.label(tr_fmt(
                    "“{name}” will be deleted. Photos it was applied to keep their adjustments.",
                    &[("name", &name)],
                ));
            },
            |ui| {
                choice = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    tr("Delete"),
                    true,
                    true,
                    moduwu_design::DialogKeyboard::CLOSE_ONLY,
                );
            },
        );
    match choice {
        moduwu_design::DialogAction::Cancel => app.presets.pending_delete = None,
        moduwu_design::DialogAction::Confirm => {
            app.presets.pending_delete = None;
            app.delete_preset(&path);
        }
        moduwu_design::DialogAction::None => {}
    }
}
