//! The docked Develop layout's left panel: the edit history, with the
//! snapshots, and the open photo's Info, one tab at a time under a
//! History | Info switch.
use crate::app::{
    AppAction, CalibRawApp, EditStep, EditStepId, EditStepPosition, ShortcutAction, SidePanelTab,
};
use crate::i18n::tr;
use crate::ui::components::preview_list::pointer_previews;
use crate::ui::layout::{panel_header_height, panel_padding};
use crate::ui::photo_contents;
use crate::ui::sidebar::Sidebar;
use eframe::egui::{self, Ui};
use moduwu_design::ScrollFade;

/// The most a step's values ("+0.00 → +0.50") take of its row; a longer one
/// (a LUT's name) is cut short, after the step's name.
const VALUES_MAX_SHARE: f32 = 0.6;

pub(crate) fn show(ui: &mut Ui, app: &mut CalibRawApp) {
    crate::ui::keyboard_focus::ui_region(ui, crate::ui::keyboard_focus::FocusRegion::SidePanel);
    ui.take_available_width();
    show_header(ui, app);
    let tab = app.develop_ui.side_panel_tab;
    ui.scope(|ui| {
        ui.spacing_mut().scroll = moduwu_design::solid_scroll_style(ui);
        let padding = panel_padding(ui.ctx()).round() as i8;
        egui::ScrollArea::vertical()
            .id_salt(("develop-side-panel", tab))
            .auto_shrink([false, false])
            .show_faded(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(padding, 2))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width().max(1.0));
                        // Empty while a photo opens: the hints below are for
                        // when none does.
                        if !photo_contents::loading(app) {
                            photo_contents::fade_in(ui);
                            match tab {
                                SidePanelTab::History => show_history(ui, app),
                                SidePanelTab::Info => Sidebar::show_info(ui, app),
                            }
                        }
                        ui.add_space(moduwu_design::SPACE_SM);
                    });
            });
    });
}

/// The header, where the other panels have their title: History | Info
/// across the panel, and a button that hides it.
fn show_header(ui: &mut Ui, app: &mut CalibRawApp) {
    let padding = panel_padding(ui.ctx());
    let height = panel_header_height(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(1.0), height),
        egui::Sense::hover(),
    );
    let rect = rect.shrink2(egui::vec2(padding, 0.0));
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let control = row.spacing().interact_size.y;
    let shown = app.develop_ui.side_panel_tab;
    let shortcut = match shown {
        SidePanelTab::History => ShortcutAction::ShowHistory,
        SidePanelTab::Info => ShortcutAction::ShowInfo,
    };
    let hide = match app.preferences.shortcuts.label(shortcut) {
        Some(keys) => format!("{} ({keys})", tr("Hide panel")),
        None => tr("Hide panel").to_owned(),
    };
    if moduwu_design::ghost_icon_button(
        &mut row,
        moduwu_design::Icon::Close,
        egui::Vec2::splat(control),
        &hide,
    )
    .clicked()
    {
        app.set_develop_side_panel_open(false);
    }
    let width = row.available_width().max(1.0);
    let mut tab = shown;
    let tabs = [SidePanelTab::History, SidePanelTab::Info].map(|tab| (tab, tab.label()));
    let changed = row
        .with_layout(egui::Layout::left_to_right(egui::Align::Center), |row| {
            moduwu_design::segmented_control(row, &mut tab, &tabs, width).changed()
        })
        .inner;
    if changed {
        app.select_develop_side_panel_tab(tab);
    }
}

/// The open photo's snapshots, then its edit history, newest first: undone
/// states dimmed above the current one, which is selected, and "Opened" last.
/// Each names what it changed, with what the value was and became when it
/// changed one. Resting the pointer on a state shows it on the preview; a
/// click returns the edit to it.
pub(crate) fn show_history(ui: &mut Ui, app: &mut CalibRawApp) {
    if app.develop.loaded_raw.is_none() {
        ui.weak(tr("Open a photo to see its edit history."));
        return;
    }
    crate::ui::snapshots::show_section(ui, app);
    moduwu_design::section_divider(ui);
    ui.add_space(moduwu_design::SECTION_BOTTOM_SPACE);
    // The current state, as the last frame showed it, and whether a snapshot
    // was being restored: a new one scrolls into view, after an undo as after
    // an edit, but restoring one snapshot after another keeps them in place.
    let shown_current = ui.id().with("history-current");
    let previous = ui.data(|data| data.get_temp::<(EditStepId, bool)>(shown_current));
    let restoring = app.snapshot_being_restored().is_some();
    let can_save = app.can_save_edits();
    let mut jump = None;
    let mut hovered = None;
    let mut snapshot_of = None;
    let mut clear = false;
    let can_clear = !restoring && (app.can_undo_edit() || app.can_redo_edit());
    moduwu_design::tree(ui, |ui| {
        for entry in app.edit_history_entries().rev() {
            let current = entry.position == EditStepPosition::Current;
            let row = step_row(ui, entry.id, entry.step, entry.position);
            if can_save {
                moduwu_design::context_menu(&row, |ui| {
                    let item = moduwu_design::MenuItem::new(tr("Save as snapshot…"))
                        .icon(egui_phosphor::bold::BOOKMARK_SIMPLE);
                    if ui.add(item).clicked() {
                        snapshot_of = Some(entry.id);
                        ui.close();
                    }
                    if can_clear {
                        let item = moduwu_design::MenuItem::new(tr("Clear history…"))
                            .icon(egui_phosphor::bold::TRASH);
                        if ui.add(item).clicked() {
                            clear = true;
                            ui.close();
                        }
                    }
                });
            }
            if current {
                let in_view = previous.is_some_and(|(id, restored)| id == entry.id || restored);
                if !in_view {
                    row.scroll_to_me(None);
                }
                ui.data_mut(|data| data.insert_temp(shown_current, (entry.id, restoring)));
            } else if row.clicked() {
                jump = Some(entry.id);
            } else if (row.hovered() || row.has_focus()) && pointer_previews(ui) {
                // A touch has no hover; a tap returns to the state directly.
                // The keyboard previews the row it rests on.
                hovered = Some(entry.id);
            }
        }
    });
    if clear {
        app.ask_to_clear_history();
    } else if let Some(step) = snapshot_of {
        app.name_snapshot_of_step(step);
    } else if let Some(step) = jump {
        app.dispatch_action(AppAction::JumpToEditStep(step));
    } else if let Some(step) = hovered {
        app.request_edit_step_preview(step);
    }
}

/// One state of the history: the icon of the tool it was made with, its name
/// and its values. The tooltip lists every change of the step.
fn step_row(
    ui: &mut Ui,
    id: EditStepId,
    step: &EditStep,
    position: EditStepPosition,
) -> egui::Response {
    HistoryRow {
        id: ui.make_persistent_id(("edit-step", id)),
        icon: RowIcon::Glyph(step.glyph()),
        title: &step.title(),
        values: step.values(),
        selected: Some(position == EditStepPosition::Current),
        // Undone states read as the future, in weak text throughout.
        dimmed: position == EditStepPosition::Undone,
    }
    .show(ui)
    .on_hover_text(step.details())
}

pub(super) enum RowIcon {
    Glyph(&'static str),
    /// What the row stands for is on its way.
    Spinner,
}

/// One row of the History panel, drawn like a [`moduwu_design::TreeRow`] with
/// values at its right end: an icon, the title, shortened to make room, then
/// the values in weak text. Clicking the row, or Space and Enter while it has
/// focus, clicks it; assistive technology reads its title and values.
pub(super) struct HistoryRow<'a> {
    pub(super) id: egui::Id,
    pub(super) icon: RowIcon,
    pub(super) title: &'a str,
    pub(super) values: Option<String>,
    /// Whether it is the chosen one of a list that has one.
    pub(super) selected: Option<bool>,
    pub(super) dimmed: bool,
}

impl HistoryRow<'_> {
    pub(super) fn show(self, ui: &mut Ui) -> egui::Response {
        let Self {
            id,
            icon,
            title,
            values,
            selected,
            dimmed,
        } = self;
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let height = metrics.control_height;
        let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width().max(1.0), height));
        let row = ui.interact(rect, id, egui::Sense::click());
        let enabled = ui.is_enabled();
        row.widget_info(|| {
            let text = match &values {
                Some(values) => format!("{title}, {values}"),
                None => title.to_owned(),
            };
            match selected {
                Some(selected) => egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    enabled,
                    selected,
                    text,
                ),
                None => egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, text),
            }
        });
        if !ui.is_rect_visible(rect) {
            return row;
        }

        let selected = selected == Some(true);
        let visuals = ui.visuals();
        let highlighted = row.hovered() || row.is_pointer_button_down_on() || row.has_focus();
        let (fill, text_color) = if selected {
            (
                Some(visuals.selection.bg_fill.gamma_multiply(0.28)),
                visuals.strong_text_color(),
            )
        } else if enabled && highlighted {
            (
                Some(visuals.widgets.hovered.weak_bg_fill),
                visuals.widgets.hovered.text_color(),
            )
        } else {
            (None, visuals.widgets.inactive.text_color())
        };
        let weak = visuals.weak_text_color();
        let text_color = if dimmed { weak } else { text_color };
        let glyph_color = if selected { text_color } else { weak };
        let painter = ui.painter();
        if let Some(fill) = fill {
            painter.rect_filled(rect, metrics.control_radius(), fill);
        }

        // The columns of a tree row without a disclosure arrow: the arrow's
        // space, then the icon's, then the name.
        let gap = moduwu_design::SPACE_XS;
        let column = (height * 0.625).round();
        let icon_center = egui::pos2(rect.left() + 2.0 * gap + column * 1.5, rect.center().y);
        match icon {
            RowIcon::Glyph(glyph) => {
                let icon = egui::WidgetText::from(glyph).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    f32::INFINITY,
                    egui::TextStyle::Button,
                );
                painter.galley(icon_center - icon.size() * 0.5, icon, glyph_color);
            }
            RowIcon::Spinner => {
                let size = egui::Vec2::splat(ui.text_style_height(&egui::TextStyle::Button));
                egui::Spinner::new()
                    .color(glyph_color)
                    .paint_at(ui, egui::Rect::from_center_size(icon_center, size));
            }
        }
        let text_left = rect.left() + 3.0 * gap + 2.0 * column;
        let text_right = rect.right() - ui.spacing().button_padding.x;
        let room = (text_right - text_left).max(1.0);

        let mut title_right = text_right;
        if let Some(values) = values {
            let galley = egui::WidgetText::from(values).into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                (room * VALUES_MAX_SHARE).max(1.0),
                egui::TextStyle::Button,
            );
            let left = text_right - galley.size().x;
            title_right = left - gap;
            painter.galley(
                egui::pos2(left, rect.center().y - galley.size().y * 0.5),
                galley,
                weak,
            );
        }
        let galley = egui::WidgetText::from(title).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (title_right - text_left).max(1.0),
            egui::TextStyle::Button,
        );
        painter.galley(
            egui::pos2(text_left, rect.center().y - galley.size().y * 0.5),
            galley,
            text_color,
        );
        if row.has_focus() {
            painter.rect_stroke(
                rect,
                metrics.control_radius(),
                egui::Stroke::new(1.5, visuals.widgets.active.bg_stroke.color),
                egui::StrokeKind::Inside,
            );
        }
        row
    }
}
