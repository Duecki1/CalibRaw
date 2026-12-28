//! The Presets sidebar panel, its dialogs and the "Apply preset" menus.
use crate::app::{CalibRawApp, GroupDialogMode, PresetAmount, PresetEditor, PresetEditorMode};
use crate::i18n::{tr, tr_fmt};
use crate::platform::PlatformCaps;
use crate::presets::DeletedGroupPresets;
use crate::sidecar::EditSelection;
use crate::ui::components::adjustment_slider::AdjustmentSlider;
use crate::ui::components::preview_list::pointer_previews;
use crate::ui::sidebar::adjustment_cards::foldable_section;
use crate::ui::sidebar::single_open_cards;
use eframe::egui::{self, Ui};
use egui_phosphor::bold;
use moduwu_design::MenuItem;
use std::path::PathBuf;

#[derive(Clone, Debug)]
enum PresetAction {
    Apply(PathBuf),
    Rename(PathBuf),
    Export(PathBuf),
    Delete(PathBuf),
    NewPreset(String),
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
    let top = ui.cursor().top();

    // The amount for hovering and applying presets, available before a
    // preset is chosen. Its rows below show which preset is active.
    let padding = crate::ui::layout::panel_padding(ui.ctx());
    let mut percent = app.preset_amount().get() * 100.0;
    let changed = AdjustmentSlider::new(tr("Amount"), &mut percent, 0.0..=100.0)
        .decimals(0)
        .step(1.0)
        .reset_to(100.0)
        .show(ui);
    ui.add_space(padding * 0.5);
    moduwu_design::section_divider(ui);
    ui.add_space(padding * 0.5);
    if changed {
        app.set_preset_amount(PresetAmount::new(percent / 100.0));
    }

    let mut notes = Vec::new();
    if app.presets.shows_import_progress(ui.ctx()) {
        notes.push((tr("Importing…").to_owned(), ui.visuals().text_color(), None));
    }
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
    let metrics = moduwu_design::Metrics::of(ui.ctx());
    // Compact lists each group's presets in one outlined list of short
    // rows, too short for a finger; the other layouts give each preset a row
    // with its thumbnail.
    let compact = metrics.density.is_compact() && !metrics.touch_layout;
    // A phone shows one group at a time, chosen above its presets; the
    // desktop shell's panel lists every group under its name, which folds it.
    let one_group = app.shell() == crate::ui::layout::Shell::Phone;
    let active = app.selected_preset_path().map(std::path::Path::to_path_buf);
    let active = active.as_deref();
    let mut hovered = None;
    let mut new_preset_group = None;
    if !list.groups.is_empty() {
        let shown: Vec<usize> = if one_group {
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
            show_preset_group_selector(
                ui,
                &list.groups,
                &mut index,
                can_create_preset,
                &mut action,
            );
            let group = &list.groups[index];
            if app
                .presets
                .panel_group
                .as_ref()
                .is_none_or(|(name, old)| *old != index || *name != group.name)
            {
                app.presets.panel_group = Some((group.name.clone(), index));
            }
            vec![index]
        } else {
            (0..list.groups.len()).collect()
        };
        let reveal = if one_group {
            // Kept for the panel that folds groups, which a window that grows
            // changes to.
            Vec::new()
        } else {
            single_open_cards::set_enabled(ui.ctx(), app.preferences.close_other_preset_groups);
            std::mem::take(&mut app.presets.reveal_groups)
        };
        let mut thumbnails = Vec::new();
        for &index in &shown {
            let group = &list.groups[index];
            let mut show_presets = |ui: &mut Ui| {
                if compact {
                    if let Some(path) = show_preset_list(ui, caps, group, active, &mut action) {
                        hovered = Some(path);
                    }
                } else {
                    for entry in &group.presets {
                        let selected = active == Some(entry.path.as_path());
                        let thumbnail = app
                            .presets
                            .thumbnail(&entry.path)
                            .map(PresetThumbnail::Ready)
                            .unwrap_or(if app.presets.thumbnails_rendering() {
                                PresetThumbnail::Rendering
                            } else {
                                PresetThumbnail::None
                            });
                        if show_preset_row(ui, caps, entry, selected, thumbnail, &mut action) {
                            hovered = Some(entry.path.clone());
                        }
                        ui.add_space(PRESET_ROW_GAP - ui.spacing().item_spacing.y);
                    }
                    thumbnails.extend(group.presets.iter().map(|entry| entry.path.clone()));
                }
                ui.add_space(crate::ui::layout::panel_padding(ui.ctx()) * 0.5);
            };
            if one_group {
                ui.push_id(("preset-group", index), show_presets);
                continue;
            }
            let mut heading_action = None;
            let card = egui::Id::new("calibraw-preset-group").with(&group.name);
            let section = ui.push_id(("preset-group", &group.name), |ui| {
                let reveal = reveal.iter().any(|name| {
                    crate::presets::find_group(std::slice::from_ref(&group.name), name).is_some()
                });
                // The heading's height, which centers the chevron on the name.
                let control_height = ui.spacing().interact_size.y;
                ui.spacing_mut().interact_size.y = control_height.max(
                    moduwu_design::section_heading_height(moduwu_design::Metrics::of(ui.ctx())),
                );
                foldable_section(
                    ui,
                    false,
                    reveal,
                    Some(card),
                    |ui, _| show_group_heading(ui, group, can_create_preset, &mut heading_action),
                    |ui| {
                        ui.spacing_mut().interact_size.y = control_height;
                        show_presets(ui);
                    },
                );
            });
            single_open_cards::keep_in_view(ui, card, section.response.rect);
            if heading_action.is_some() {
                action = heading_action;
            }
        }
        new_preset_group = Some(
            shown
                .first()
                .map_or_else(String::new, |&index| list.groups[index].name.clone()),
        );
        app.presets.request_thumbnails(thumbnails);
    }
    if show_new_preset(ui, can_create_preset).clicked() {
        action = Some(PresetAction::NewPreset(
            new_preset_group.unwrap_or_default(),
        ));
    }
    crate::ui::guide::anchors::mark_block(ui, crate::ui::guide::Anchor::Presets, top);
    app.sync_preset_thumbnails();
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
    let padding = crate::ui::layout::panel_padding(ui.ctx());
    ui.add_space(4.0);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let group = &groups[*selected].name;
            group_menu_button(ui, group, can_create_preset, action);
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
                                moduwu_design::combo_value(ui, selected, index, &group.name);
                            }
                        });
                }
            });
        },
    );
    ui.add_space(padding * 0.75);
}

/// A group's ⋯ button and its menu: a new preset in it, rename and delete.
/// Returns where the button is.
fn group_menu_button(
    ui: &mut Ui,
    group: &str,
    can_create_preset: bool,
    action: &mut Option<PresetAction>,
) -> egui::Rect {
    let more = moduwu_design::ghost_icon_button(
        ui,
        moduwu_design::Icon::More,
        egui::Vec2::splat(28.0),
        tr("More actions"),
    );
    moduwu_design::dropdown_menu(&more, |ui| {
        moduwu_design::menu_title(ui, group);
        if ui
            .add_enabled(
                can_create_preset,
                MenuItem::new(tr("New preset in this group")).icon(moduwu_design::Icon::Plus),
            )
            .clicked()
        {
            *action = Some(PresetAction::NewPreset(group.to_owned()));
            ui.close();
        }
        if ui
            .add(MenuItem::new(tr("Rename group…")).icon(bold::PENCIL_SIMPLE))
            .clicked()
        {
            *action = Some(PresetAction::RenameGroup(group.to_owned()));
            ui.close();
        }
        ui.separator();
        let delete = MenuItem::new(tr("Delete group…"))
            .icon(moduwu_design::Icon::Trash)
            .destructive();
        if ui.add(delete).clicked() {
            *action = Some(PresetAction::DeleteGroup(group.to_owned()));
            ui.close();
        }
    });
    more.rect
}

/// A group's name over its presets in the desktop panel, with its menu.
/// Returns whether the row was clicked beside the menu, which folds the group.
fn show_group_heading(
    ui: &mut Ui,
    group: &PresetListGroup,
    can_create_preset: bool,
    action: &mut Option<PresetAction>,
) -> bool {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let left = ui.max_rect().left();
        // The menu goes first, so that a long name ends before it.
        let menu = group_menu_button(ui, &group.name, can_create_preset, action);
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            moduwu_design::section_title(ui, group.name.as_str());
        });
        // A pointer shortcut for the chevron, as in the Edit cards' headers.
        ui.interact(
            egui::Rect::from_x_y_ranges(left..=menu.left(), menu.y_range()),
            ui.id().with("fold"),
            egui::Sense::CLICK,
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    })
    .inner
}

fn show_new_preset(ui: &mut Ui, enabled: bool) -> egui::Response {
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            moduwu_design::dashed_button_with_height(
                ui,
                moduwu_design::Icon::Plus,
                tr("New preset"),
                crate::ui::layout::add_row_height(ui.ctx()),
            )
        })
        .inner
        .on_disabled_hover_text(tr("Open a photo to create a preset from its settings"));
    ui.add_space(crate::ui::layout::panel_padding(ui.ctx()));
    response
}

/// A preset row's thumbnail: rendered (its texture and size), on its way,
/// or not coming, as without a GPU.
#[derive(Clone, Copy)]
enum PresetThumbnail {
    Ready((egui::TextureId, egui::Vec2)),
    Rendering,
    None,
}

/// Space between preset rows, in points.
const PRESET_ROW_GAP: f32 = 6.0;
/// Height of a compact preset list's rows, in points.
const PRESET_LIST_ROW_HEIGHT: f32 = 28.0;

/// A preset as a rounded, outlined row: a thumbnail of the open photo in
/// its look (empty until it renders), its name and, while selected, the
/// selection outline and a check. Its menu opens on a right-click or a long
/// press. Returns whether the pointer rests on it, to preview it.
fn show_preset_row(
    ui: &mut Ui,
    caps: PlatformCaps,
    entry: &PresetListEntry,
    selected: bool,
    thumbnail: PresetThumbnail,
    action: &mut Option<PresetAction>,
) -> bool {
    let metrics = moduwu_design::Metrics::of(ui.ctx());
    let height = if metrics.phone_layout { 58.0 } else { 50.0 };
    ui.push_id(&entry.path, |ui| {
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                &entry.name,
            )
        });
        let visuals = ui.visuals().clone();
        let fill = if selected {
            visuals
                .panel_fill
                .lerp_to_gamma(visuals.selection.bg_fill, 0.28)
        } else if response.hovered() {
            visuals.widgets.hovered.weak_bg_fill
        } else {
            visuals.widgets.inactive.weak_bg_fill
        };
        let stroke = if selected {
            moduwu_design::selected_card_stroke(&visuals)
        } else if response.hovered() {
            visuals.widgets.hovered.bg_stroke
        } else {
            visuals.widgets.inactive.bg_stroke
        };
        let corner = metrics.card_radius * 0.75;
        let painter = ui.painter_at(rect);
        painter.rect(rect, corner, fill, stroke, egui::StrokeKind::Inside);
        if response.has_focus() {
            painter.rect_stroke(
                rect.expand(1.0),
                corner + 1.0,
                visuals.selection.stroke,
                egui::StrokeKind::Outside,
            );
        }
        let thumb_height = height - 14.0;
        let thumb = egui::Rect::from_min_size(
            rect.min + egui::vec2(7.0, 7.0),
            egui::vec2(thumb_height * 1.5, thumb_height),
        );
        let thumb_corner = (corner - 7.0).max(3.0);
        match thumbnail {
            PresetThumbnail::Ready((texture, size)) => {
                painter.add(
                    egui::epaint::RectShape::filled(thumb, thumb_corner, egui::Color32::WHITE)
                        .with_texture(texture, cover_uv(size, thumb.size())),
                );
            }
            PresetThumbnail::Rendering => {
                painter.rect_filled(thumb, thumb_corner, visuals.extreme_bg_color);
                crate::ui::components::loading_wave::paint_loading_wave(ui, thumb, thumb_corner);
            }
            PresetThumbnail::None => {
                painter.rect_filled(thumb, thumb_corner, visuals.extreme_bg_color);
            }
        }
        let color = if selected {
            visuals.strong_text_color()
        } else {
            visuals.text_color()
        };
        let check_room = if selected { 36.0 } else { 8.0 };
        let text = egui::WidgetText::from(egui::RichText::new(&entry.name).color(color))
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                (rect.right() - thumb.right() - 12.0 - check_room).max(1.0),
                // Body text on every layout, which the type scale sets to
                // 15 points on touch.
                egui::TextStyle::Body,
            );
        painter.galley(
            egui::pos2(thumb.right() + 12.0, rect.center().y - text.size().y * 0.5),
            text,
            color,
        );
        if selected {
            moduwu_design::paint_icon(
                &painter,
                egui::Rect::from_center_size(
                    egui::pos2(rect.right() - 20.0, rect.center().y),
                    egui::Vec2::splat(16.0),
                ),
                moduwu_design::Icon::Check,
                color,
            );
        }
        let response = response.on_hover_text(&entry.summary);
        moduwu_design::context_menu(&response, |ui| {
            moduwu_design::menu_title(ui, &entry.name);
            preset_actions_menu(ui, caps, entry, action);
        });
        if response.clicked() {
            *action = Some(PresetAction::Apply(entry.path.clone()));
        }
        // The keyboard previews the row it rests on, as the pointer does.
        (response.hovered() || response.has_focus()) && !egui::Popup::is_any_open(ui.ctx())
    })
    .inner
}

/// The part of an image of `image` size that fills `target` without
/// distortion, centred, in texture coordinates.
fn cover_uv(image: egui::Vec2, target: egui::Vec2) -> egui::Rect {
    let image_aspect = image.x / image.y.max(1.0);
    let target_aspect = target.x / target.y.max(1.0);
    if image_aspect > target_aspect {
        let fraction = target_aspect / image_aspect;
        egui::Rect::from_min_max(
            egui::pos2((1.0 - fraction) * 0.5, 0.0),
            egui::pos2((1.0 + fraction) * 0.5, 1.0),
        )
    } else {
        let fraction = image_aspect / target_aspect.max(f32::EPSILON);
        egui::Rect::from_min_max(
            egui::pos2(0.0, (1.0 - fraction) * 0.5),
            egui::pos2(1.0, (1.0 + fraction) * 0.5),
        )
    }
}

/// Compact's presets of `group`: one outlined list of short rows separated
/// by dividers, without thumbnails; the selected row is tinted and checked.
/// Returns the preset the pointer rests on.
fn show_preset_list(
    ui: &mut Ui,
    caps: PlatformCaps,
    group: &PresetListGroup,
    active: Option<&std::path::Path>,
    action: &mut Option<PresetAction>,
) -> Option<PathBuf> {
    if group.presets.is_empty() {
        return None;
    }
    let row = PRESET_LIST_ROW_HEIGHT;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), row * group.presets.len() as f32),
        egui::Sense::hover(),
    );
    let visuals = ui.visuals().clone();
    let corner = moduwu_design::Metrics::of(ui.ctx()).control_radius();
    let painter = ui.painter_at(rect.expand(1.0));
    painter.rect(
        rect,
        corner,
        visuals.widgets.inactive.weak_bg_fill,
        visuals.widgets.inactive.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let mut hovered = None;
    let selected_at = |position: usize| {
        group
            .presets
            .get(position)
            .is_some_and(|entry| active == Some(entry.path.as_path()))
    };
    for (position, entry) in group.presets.iter().enumerate() {
        let item = egui::Rect::from_min_size(
            rect.min + egui::vec2(0.0, row * position as f32),
            egui::vec2(rect.width(), row),
        );
        let response = ui.interact(
            item,
            ui.id().with(("preset", &entry.path)),
            egui::Sense::click(),
        );
        let selected = selected_at(position);
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                &entry.name,
            )
        });
        if selected {
            painter.rect_filled(
                item.shrink(2.0),
                corner - 2.0,
                visuals.selection.bg_fill.gamma_multiply(0.32),
            );
        } else if response.hovered() {
            painter.rect_filled(
                item.shrink(2.0),
                corner - 2.0,
                visuals.widgets.hovered.weak_bg_fill,
            );
        }
        if response.has_focus() {
            painter.rect_stroke(
                item.shrink(2.0),
                corner - 2.0,
                visuals.selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        if position > 0 && !selected && !selected_at(position - 1) {
            painter.hline(
                (item.left() + 10.0)..=(item.right() - 10.0),
                item.top(),
                egui::Stroke::new(1.0, moduwu_design::divider_color(&visuals)),
            );
        }
        let color = if selected {
            visuals.strong_text_color()
        } else {
            visuals.text_color()
        };
        let text = egui::WidgetText::from(egui::RichText::new(&entry.name).color(color))
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                (item.width() - 44.0).max(1.0),
                egui::TextStyle::Body,
            );
        painter.galley(
            egui::pos2(item.left() + 10.0, item.center().y - text.size().y * 0.5),
            text,
            color,
        );
        if selected {
            moduwu_design::paint_icon(
                &painter,
                egui::Rect::from_center_size(
                    egui::pos2(item.right() - 16.0, item.center().y),
                    egui::Vec2::splat(13.0),
                ),
                moduwu_design::Icon::Check,
                color,
            );
        }
        let response = response.on_hover_text(&entry.summary);
        moduwu_design::context_menu(&response, |ui| {
            moduwu_design::menu_title(ui, &entry.name);
            preset_actions_menu(ui, caps, entry, action);
        });
        if response.clicked() {
            *action = Some(PresetAction::Apply(entry.path.clone()));
        }
        if (response.hovered() || response.has_focus()) && !egui::Popup::is_any_open(ui.ctx()) {
            hovered = Some(entry.path.clone());
        }
    }
    hovered
}

fn preset_actions_menu(
    ui: &mut Ui,
    caps: PlatformCaps,
    entry: &PresetListEntry,
    action: &mut Option<PresetAction>,
) {
    if ui
        .add(MenuItem::new(tr("Apply to this photo")).icon(moduwu_design::Icon::Palette))
        .clicked()
    {
        *action = Some(PresetAction::Apply(entry.path.clone()));
        ui.close();
    }
    if ui
        .add(MenuItem::new(tr("Rename…")).icon(bold::PENCIL_SIMPLE))
        .clicked()
    {
        *action = Some(PresetAction::Rename(entry.path.clone()));
        ui.close();
    }
    if caps.has_folders()
        && ui
            .add(MenuItem::new(tr("Export…")).icon(moduwu_design::Icon::Export))
            .clicked()
    {
        *action = Some(PresetAction::Export(entry.path.clone()));
        ui.close();
    }
    ui.separator();
    let delete_item = MenuItem::new(tr("Delete…"))
        .icon(moduwu_design::Icon::Trash)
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
    .title(tr("Group"))
    .show_ui(ui, |ui| {
        for group in &choices {
            moduwu_design::combo_value(ui, &mut editor.group, group.clone(), group);
        }
        ui.separator();
        if ui
            .add(moduwu_design::MenuItem::new(tr("New group…")).icon(moduwu_design::Icon::Plus))
            .clicked()
        {
            open_new_group = true;
            ui.close();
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
