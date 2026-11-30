//! Standalone Settings navigation and search. Each page and search result
//! draws the same controls with the same application handlers.

use super::entries::Setting;
use super::Settings;
use crate::app::{CalibRawApp, SettingsPage};
use crate::i18n::tr;
use eframe::egui::{self, Ui};
use egui_phosphor::regular;

impl SettingsPage {
    pub(super) fn label(self) -> &'static str {
        tr(match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Library => "Library",
            Self::Editing => "Editing",
            Self::ColorLens => "Color & lens",
            Self::Export => "Export",
            Self::Performance => "Preview & performance",
            Self::Ai => "AI",
            Self::Keyboard => "Keyboard shortcuts",
            Self::About => "About",
        })
    }

    fn icon(self) -> &'static str {
        match self {
            Self::General => regular::GEAR_SIX,
            Self::Appearance => regular::PALETTE,
            Self::Library => regular::FOLDERS,
            Self::Editing => regular::SLIDERS_HORIZONTAL,
            Self::ColorLens => regular::APERTURE,
            Self::Export => regular::EXPORT,
            Self::Performance => regular::GAUGE,
            Self::Ai => regular::SPARKLE,
            Self::Keyboard => regular::KEYBOARD,
            Self::About => regular::INFO,
        }
    }

    pub(super) fn visible(self, app: &CalibRawApp) -> bool {
        self != Self::Keyboard || app.caps().is_desktop()
    }
}

impl Settings {
    pub(crate) fn show(ui: &mut Ui, app: &mut CalibRawApp) {
        let rect = ui.available_rect_before_wrap();
        let visible = rect.intersect(moduwu_design::unobscured_content_rect(ui.ctx()));
        if visible.bottom() < rect.bottom() {
            let mut settings = ui.new_child(egui::UiBuilder::new().id(ui.id()).max_rect(visible));
            settings.shrink_clip_rect(visible);
            Self::show_settings(&mut settings, app);
        } else {
            Self::show_settings(ui, app);
        }
    }

    fn show_settings(ui: &mut Ui, app: &mut CalibRawApp) {
        let side_by_side = app.caps().is_desktop() && ui.available_width() >= 650.0;
        if side_by_side && app.ui.settings_page.is_none() {
            app.ui.settings_page = Some(SettingsPage::General);
        }

        Self::show_settings_header(ui, app, side_by_side);
        if app.ui.active_tab != crate::app::AppTab::Settings {
            return;
        }

        if side_by_side || app.ui.settings_page.is_none() {
            Self::show_settings_search(ui, app);
        }

        let terms: Vec<String> = app
            .ui
            .settings_search
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let current = app.ui.settings_page;
        let keyboard_visible = if terms.is_empty() {
            current == Some(SettingsPage::Keyboard)
        } else {
            Setting::for_page(SettingsPage::Keyboard)
                .iter()
                .any(|entry| entry.matches(app, &terms))
        };
        Self::take_recorded_key(ui, app, keyboard_visible);

        let body = ui.available_rect_before_wrap();
        if side_by_side {
            let divider = body.left() + 230.0;
            let categories = egui::Rect::from_min_max(body.min, egui::pos2(divider, body.bottom()));
            let content = egui::Rect::from_min_max(
                egui::pos2(divider + moduwu_design::SPACE_MD, body.top()),
                body.max,
            );
            let mut category_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(categories)
                    .id_salt("settings-category-column"),
            );
            category_ui.shrink_clip_rect(categories);
            Self::show_settings_categories(&mut category_ui, app, true);
            ui.painter().vline(
                divider,
                body.y_range(),
                egui::Stroke::new(1.0, moduwu_design::divider_color(ui.visuals())),
            );
            let mut page_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(content)
                    .id_salt("settings-page-column"),
            );
            page_ui.shrink_clip_rect(content);
            Self::show_settings_page(&mut page_ui, app, &terms, true);
        } else if current.is_some() || !terms.is_empty() {
            Self::show_settings_page(ui, app, &terms, false);
        } else {
            Self::show_settings_categories(ui, app, false);
        }
        Self::show_settings_dialogs(ui.ctx(), app);
    }

    fn show_settings_header(ui: &mut Ui, app: &mut CalibRawApp, side_by_side: bool) {
        let title = if side_by_side {
            tr("Settings")
        } else {
            app.ui
                .settings_page
                .map_or(tr("Settings"), SettingsPage::label)
        };
        moduwu_design::toolbar_row(ui, |ui| {
            if crate::ui::top_bar::TopBar::back_icon_button(ui, moduwu_design::toolbar_icon_size())
                .clicked()
            {
                app.back_from_settings(!side_by_side);
            }
            moduwu_design::toolbar_title(ui, title);
        });
        moduwu_design::section_divider(ui);
    }

    fn show_settings_search(ui: &mut Ui, app: &mut CalibRawApp) {
        moduwu_design::toolbar_row(ui, |ui| {
            let height = moduwu_design::Metrics::of(ui.ctx()).control_height;
            let icon = moduwu_design::toolbar_icon_size();
            let clear = !app.ui.settings_search.is_empty();
            let margin = if clear {
                icon.x + ui.spacing().item_spacing.x
            } else {
                0.0
            };
            let width = (ui.available_width() - margin).clamp(1.0, 440.0);
            let id = egui::Id::new("settings-search");
            let focus = ui.memory(|mem| mem.has_focus(id));
            let escape = focus
                && clear
                && ui
                    .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            let field = ui.add_sized(
                [width, height],
                moduwu_design::singleline_text_edit(&mut app.ui.settings_search)
                    .id(id)
                    .hint_text(tr("Search settings…")),
            );
            if escape
                || (clear
                    && moduwu_design::ghost_icon_button(ui, regular::X, icon, tr("Clear search"))
                        .clicked())
            {
                app.ui.settings_search.clear();
                field.request_focus();
            }
        });
    }

    fn show_settings_categories(ui: &mut Ui, app: &mut CalibRawApp, side_by_side: bool) {
        egui::ScrollArea::vertical()
            .id_salt("settings-categories")
            .show(ui, |ui| {
                let searching = !app.ui.settings_search.trim().is_empty();
                for page in SettingsPage::ALL {
                    if !page.visible(app) {
                        continue;
                    }
                    let label = format!("{}   {}", page.icon(), page.label());
                    let response = moduwu_design::navigation_row(
                        ui,
                        label,
                        side_by_side && !searching && app.ui.settings_page == Some(page),
                        egui::Sense::click(),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::SelectableLabel,
                            true,
                            side_by_side && !searching && app.ui.settings_page == Some(page),
                            page.label(),
                        )
                    });
                    if response.clicked() {
                        app.ui.settings_page = Some(page);
                        app.ui.settings_search.clear();
                    }
                }
            });
    }

    fn show_settings_page(ui: &mut Ui, app: &mut CalibRawApp, terms: &[String], heading: bool) {
        let page = app.ui.settings_page.unwrap_or_default();
        let searching = !terms.is_empty();
        let scroll_source = if moduwu_design::slider_scroll_locked(ui.ctx()) {
            egui::scroll_area::ScrollSource::NONE
        } else {
            egui::scroll_area::ScrollSource::default()
        };
        egui::Frame::new()
            .fill(ui.visuals().panel_fill)
            .show(ui, |ui| {
                ui.spacing_mut().scroll = moduwu_design::solid_scroll_style(ui);
                egui::ScrollArea::vertical()
                    .scroll_source(scroll_source)
                    .id_salt(page_scroll_id(page, searching))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let width = ui.available_width().clamp(1.0, 760.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(width);
                                if searching {
                                    Self::show_settings_results(ui, app, terms);
                                } else {
                                    if heading {
                                        moduwu_design::section_title(ui, page.label());
                                    }
                                    for entry in Setting::for_page(page) {
                                        entry.show(ui, app);
                                    }
                                }
                            },
                        );
                    });
            });
    }

    fn show_settings_results(ui: &mut Ui, app: &mut CalibRawApp, terms: &[String]) {
        let mut found = false;
        for page in SettingsPage::ALL {
            if !page.visible(app) {
                continue;
            }
            let page_label = page.label().to_lowercase();
            let page_matches = terms.iter().all(|term| page_label.contains(term));
            let entries: Vec<_> = Setting::for_page(page)
                .iter()
                .filter(|entry| {
                    entry.matches(app, terms) || (page_matches && entry.is_visible(app))
                })
                .collect();
            if entries.is_empty() {
                continue;
            }
            found = true;
            moduwu_design::flat_section(ui, |ui| {
                moduwu_design::section_title(ui, page.label());
                for entry in entries {
                    entry.show(ui, app);
                }
            });
        }
        if !found {
            ui.label(tr("No matching settings"));
        }
    }

    fn show_settings_dialogs(ctx: &egui::Context, app: &mut CalibRawApp) {
        Self::show_develop_card_order_dialog(ctx, app);
        Self::show_editors_dialog(ctx, app);
        if app.luts.is_available() || app.luts.failure().is_some() {
            Self::show_lut_library_dialog(ctx, app);
            Self::show_lut_rename_dialog(ctx, app);
            Self::show_lut_remove_confirmation(ctx, app);
        }
    }
}

fn page_scroll_id(page: SettingsPage, searching: bool) -> egui::Id {
    if searching {
        egui::Id::new("settings-search-results")
    } else {
        egui::Id::new(("settings-page", page))
    }
}
