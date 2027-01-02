//! Standalone Settings navigation and search. Each page and search result
//! draws the same controls with the same application handlers.

use super::entries::Group;
use super::Settings;
use crate::app::{CalibRawApp, SettingsPage};
use crate::i18n::tr;
use crate::ui::layout::DockedSurfaces;
use eframe::egui::{self, Ui};
use egui_phosphor::bold;
use moduwu_design::ScrollFade;

impl SettingsPage {
    /// The page's name in English.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Library => "Library",
            Self::Develop => "Develop",
            Self::Profiles => "Profiles & LUTs",
            Self::Export => "Export",
            Self::Performance => "Performance",
            Self::Ai => "AI",
            Self::Keyboard => "Keyboard shortcuts",
            Self::About => "About",
        }
    }

    fn label(self) -> &'static str {
        tr(self.name())
    }

    fn icon(self) -> &'static str {
        match self {
            Self::General => bold::GEAR_SIX,
            Self::Library => bold::FOLDERS,
            Self::Develop => bold::SLIDERS_HORIZONTAL,
            Self::Profiles => bold::SWATCHES,
            Self::Export => bold::EXPORT,
            Self::Performance => bold::GAUGE,
            Self::Ai => bold::SPARKLE,
            Self::Keyboard => bold::KEYBOARD,
            Self::About => bold::INFO,
        }
    }

    fn visible(self, app: &CalibRawApp) -> bool {
        self != Self::Keyboard || app.has_keyboard()
    }
}

impl Settings {
    pub(crate) fn show(ui: &mut Ui, app: &mut CalibRawApp) {
        let rect = ui.available_rect_before_wrap();
        let visible = crate::ui::soft_keyboard::above_keyboard(ui.ctx(), rect);
        // Drawn in a child with or without the keyboard: the ids egui numbers
        // differ between the two, and a field whose id changes as the keyboard
        // opens loses the focus.
        let mut settings = ui.new_child(egui::UiBuilder::new().id(ui.id()).max_rect(visible));
        if visible != rect {
            settings.shrink_clip_rect(visible);
        }
        Self::show_settings(&mut settings, app);
    }

    fn show_settings(ui: &mut Ui, app: &mut CalibRawApp) {
        let side_by_side =
            app.shell() == crate::ui::layout::Shell::Desktop && ui.available_width() >= 650.0;
        if side_by_side && app.ui.settings_page.is_none() {
            app.ui.settings_page = Some(SettingsPage::General);
        }

        // Side by side, the app's top bar leads back, and search heads the
        // categories.
        if !side_by_side {
            Self::show_settings_header(ui, app);
            if app.ui.active_tab != crate::app::AppTab::Settings {
                return;
            }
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
            Group::for_page(SettingsPage::Keyboard)
                .iter()
                .any(|group| !group.shown(app, SettingsPage::Keyboard, &terms).is_empty())
        };
        Self::take_recorded_key(ui, app, keyboard_visible);

        let surfaces = DockedSurfaces::of(ui.ctx());
        let gap = surfaces.gap();
        let mut body = ui.available_rect_before_wrap();
        if surfaces.inset() {
            body.min.x += gap;
            body.max.x -= gap;
            body.max.y -= gap;
        }
        if side_by_side {
            let divider = body.left() + 224.0;
            let categories = egui::Rect::from_min_max(body.min, egui::pos2(divider, body.bottom()));
            let content = egui::Rect::from_min_max(egui::pos2(divider + gap, body.top()), body.max);
            Self::show_surface(ui, surfaces, categories, "settings-category-column", |ui| {
                Self::show_settings_search(ui, app, ui.available_width());
                ui.add_space(moduwu_design::SPACE_SM);
                Self::show_settings_categories(ui, app, true);
            });
            Self::show_surface(ui, surfaces, content, "settings-page-column", |ui| {
                Self::show_settings_page(ui, app, &terms, true);
            });
        } else {
            Self::show_surface(ui, surfaces, body, "settings-page", |ui| {
                if current.is_none() || !terms.is_empty() {
                    Self::show_settings_search(ui, app, ui.available_width());
                    ui.add_space(moduwu_design::SPACE_SM);
                }
                if current.is_some() || !terms.is_empty() {
                    Self::show_settings_page(ui, app, &terms, false);
                } else {
                    Self::show_settings_categories(ui, app, false);
                }
            });
        }
        Self::show_settings_dialogs(ui.ctx(), app);
    }

    fn show_surface(
        ui: &mut Ui,
        surfaces: DockedSurfaces,
        rect: egui::Rect,
        id: &'static str,
        contents: impl FnOnce(&mut Ui),
    ) {
        let mut surface = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(id));
        surface.shrink_clip_rect(rect);
        surfaces.destination_frame(ui).show(&mut surface, |ui| {
            ui.expand_to_include_rect(ui.max_rect());
            contents(ui);
        });
    }

    /// The header of the one-column Settings: Back and the page's title.
    fn show_settings_header(ui: &mut Ui, app: &mut CalibRawApp) {
        let title = app
            .ui
            .settings_page
            .map_or(tr("Settings"), SettingsPage::label);
        moduwu_design::toolbar_frame(ui)
            .stroke(egui::Stroke::NONE)
            .show(ui, |ui| {
                moduwu_design::toolbar_row(ui, |ui| {
                    let metrics = moduwu_design::Metrics::of(ui.ctx());
                    let edge = if metrics.touch_layout {
                        48.0
                    } else {
                        metrics.control_height
                    };
                    if moduwu_design::ghost_icon_button(
                        ui,
                        moduwu_design::Icon::Back,
                        egui::Vec2::splat(edge),
                        tr("Back"),
                    )
                    .clicked()
                    {
                        app.back_from_settings(true);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !metrics.touch_layout {
                            app.show_background_tasks(ui);
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(title)
                                        .strong()
                                        .size(metrics.panel_title_text_size),
                                )
                                .truncate(),
                            );
                        });
                    });
                });
            });
        if moduwu_design::Metrics::of(ui.ctx()).touch_layout {
            moduwu_design::section_divider(ui);
        }
    }

    fn show_settings_search(ui: &mut Ui, app: &mut CalibRawApp, width: f32) {
        let height = moduwu_design::Metrics::of(ui.ctx()).control_height;
        let clear = !app.ui.settings_search.is_empty();
        let id = egui::Id::new("settings-search");
        let focus = ui.memory(|mem| mem.has_focus(id));
        let escape = focus
            && clear
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let clicked_clear = clear
                    && moduwu_design::ghost_icon_button(
                        ui,
                        moduwu_design::Icon::Close,
                        egui::Vec2::splat(height),
                        tr("Clear search"),
                    )
                    .clicked();
                if escape || clicked_clear {
                    app.ui.settings_search.clear();
                }
                let field = ui.add_sized(
                    [ui.available_width().max(1.0), height],
                    moduwu_design::singleline_text_edit(&mut app.ui.settings_search)
                        .id(id)
                        .hint_text(format!(
                            "{}  {}",
                            bold::MAGNIFYING_GLASS,
                            tr("Search settings…")
                        )),
                );
                if escape || clicked_clear {
                    field.request_focus();
                }
            },
        );
    }

    fn show_settings_categories(ui: &mut Ui, app: &mut CalibRawApp, side_by_side: bool) {
        crate::ui::keyboard_focus::ui_region(
            ui,
            crate::ui::keyboard_focus::FocusRegion::Navigation,
        );
        ui.spacing_mut().scroll = moduwu_design::solid_scroll_style(ui);
        egui::ScrollArea::vertical()
            .id_salt("settings-categories")
            .auto_shrink([false, false])
            .show_faded(ui, |ui| {
                let searching = !app.ui.settings_search.trim().is_empty();
                let visible = SettingsPage::ALL.map(|page| page.visible(app));
                for page in SettingsPage::ALL
                    .into_iter()
                    .zip(visible)
                    .filter_map(|(page, visible)| visible.then_some(page))
                {
                    let selected =
                        side_by_side.then_some(!searching && app.ui.settings_page == Some(page));
                    if ui
                        .push_id(page, |ui| {
                            moduwu_design::navigation_link(ui, page.icon(), page.label(), selected)
                        })
                        .inner
                        .clicked()
                    {
                        app.ui.settings_page = Some(page);
                        app.ui.settings_search.clear();
                    }
                }
            });
    }

    fn show_settings_page(ui: &mut Ui, app: &mut CalibRawApp, terms: &[String], heading: bool) {
        crate::ui::keyboard_focus::ui_region(ui, crate::ui::keyboard_focus::FocusRegion::Panel);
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
                // Centred in the page's width before the scrollbar gutter,
                // which only a page taller than the view has: the column
                // stays put when switching between short and long pages.
                let page_width = ui.available_width();
                egui::ScrollArea::vertical()
                    .scroll_source(scroll_source)
                    .id_salt(page_scroll_id(page, searching))
                    .auto_shrink([false, false])
                    .show_faded(ui, |ui| {
                        let room = ui.available_width();
                        let width = room.clamp(1.0, 640.0);
                        let left = ((page_width - width) * 0.5).min(room - width).max(0.0);
                        ui.horizontal_top(|ui| {
                            ui.add_space(left);
                            ui.allocate_ui_with_layout(
                                egui::vec2(width, 0.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(width);
                                    if searching {
                                        Self::show_settings_results(ui, app, terms);
                                    } else {
                                        if heading {
                                            moduwu_design::toolbar_title(ui, page.label());
                                            ui.add_space(moduwu_design::SPACE_SM);
                                            moduwu_design::section_divider(ui);
                                        }
                                        Self::show_settings_groups(ui, app, page, &[], true);
                                    }
                                },
                            );
                        });
                    });
            });
    }

    fn show_settings_results(ui: &mut Ui, app: &mut CalibRawApp, terms: &[String]) {
        let mut found = false;
        for page in SettingsPage::ALL {
            if page.visible(app) {
                found |= Self::show_settings_groups(ui, app, page, terms, !found);
            }
        }
        if !found {
            ui.label(tr("No matching settings"));
        }
    }

    /// Draws the groups of `page`, or, while searching, what `terms` find in
    /// them under headings that also name the page. `first` leaves out the
    /// divider above the first group. Returns whether anything was drawn.
    fn show_settings_groups(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        page: SettingsPage,
        terms: &[String],
        mut first: bool,
    ) -> bool {
        let mut drawn = false;
        for group in Group::for_page(page) {
            let settings = group.shown(app, page, terms);
            if settings.is_empty() {
                continue;
            }
            let title = match (terms.is_empty(), group.title) {
                (true, title) => tr(title).to_owned(),
                (false, "") => page.label().to_owned(),
                (false, title) => format!("{} › {}", page.label(), tr(title)),
            };
            if title.is_empty() {
                ui.add_space(moduwu_design::SPACE_XS);
            } else {
                let heading = Self::group_heading(ui, &title, first);
                if !group.help.is_empty() {
                    heading.on_hover_text(tr(group.help));
                }
            }
            for setting in settings {
                setting.show(ui, app);
            }
            ui.add_space(moduwu_design::SPACE_XS);
            first = false;
            drawn = true;
        }
        drawn
    }

    /// The heading of a group of settings, shortcuts or controls, so it stands
    /// apart from the rows below it; a divider separates it from the group
    /// above unless it is the `first`.
    pub(super) fn group_heading(ui: &mut Ui, title: &str, first: bool) -> egui::Response {
        if !first {
            ui.add_space(moduwu_design::SPACE_XS);
            moduwu_design::section_divider(ui);
        }
        ui.add_space(moduwu_design::SPACE_XS);
        moduwu_design::section_heading(ui, title)
    }

    fn show_settings_dialogs(ctx: &egui::Context, app: &mut CalibRawApp) {
        Self::show_develop_card_order_dialog(ctx, app);
        Self::show_editors_dialog(ctx, app);
        Self::show_label_names_dialog(ctx, app);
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
