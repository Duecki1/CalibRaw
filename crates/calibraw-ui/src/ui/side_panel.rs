//! The docked Develop layout's left panel: the edit history and the open
//! photo's Info, one tab at a time under a History | Info switch.
use crate::app::{AppAction, CalibRawApp, EditStepId, EditStepPosition, SidePanelTab};
use crate::i18n::tr;
use crate::ui::layout::{panel_header_height, panel_padding};
use crate::ui::sidebar::Sidebar;
use eframe::egui::{self, Ui};
use moduwu_design::ScrollFade;

pub(crate) fn show(ui: &mut Ui, app: &mut CalibRawApp) {
    ui.take_available_width();
    show_tabs(ui, app);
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
                        match tab {
                            SidePanelTab::History => show_history(ui, app),
                            SidePanelTab::Info => Sidebar::show_info(ui, app),
                        }
                        ui.add_space(moduwu_design::SPACE_SM);
                    });
            });
    });
}

/// The header: History | Info across the panel, where the other panels
/// have their title.
fn show_tabs(ui: &mut Ui, app: &mut CalibRawApp) {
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
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let mut tab = app.develop_ui.side_panel_tab;
    let tabs = [SidePanelTab::History, SidePanelTab::Info].map(|tab| (tab, tab.label()));
    if moduwu_design::segmented_control(&mut row, &mut tab, &tabs, rect.width().max(1.0)).changed()
    {
        app.select_develop_side_panel_tab(tab);
    }
}

/// The open photo's edit history, newest first: undone states dimmed above
/// the current one, which is selected, and "Opened" last. A click returns
/// the edit to that state.
fn show_history(ui: &mut Ui, app: &mut CalibRawApp) {
    if app.develop.loaded_raw.is_none() {
        ui.weak(tr("Open a photo to see its edit history."));
        return;
    }
    // The current state, as the last frame showed it: a new one scrolls
    // into view, after an undo as after an edit.
    let shown_current = ui.id().with("history-current");
    let previous_current = ui.data(|data| data.get_temp::<EditStepId>(shown_current));
    let weak = ui.visuals().weak_text_color();
    let mut jump = None;
    moduwu_design::tree(ui, |ui| {
        for entry in app.edit_history_entries().rev() {
            let label = egui::RichText::new(entry.step.label());
            let label = if entry.position == EditStepPosition::Undone {
                label.color(weak)
            } else {
                label
            };
            let current = entry.position == EditStepPosition::Current;
            let row = moduwu_design::TreeRow::new(("edit-step", entry.id), label)
                .icon(entry.step.glyph())
                .selected(current)
                .show(ui)
                .row;
            if current {
                if previous_current != Some(entry.id) {
                    row.scroll_to_me(None);
                }
                ui.data_mut(|data| data.insert_temp(shown_current, entry.id));
            } else if row.clicked() {
                jump = Some(entry.id);
            }
        }
    });
    if let Some(step) = jump {
        app.dispatch_action(AppAction::JumpToEditStep(step));
    }
}
