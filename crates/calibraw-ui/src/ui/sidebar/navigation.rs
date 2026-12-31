use super::camera_match::CameraMatchAction;
use super::film_negative::FilmNegativeAction;
use super::tab_scroll::{self, TabScroll};
use super::*;
use crate::app::{AreaPicker, CAMERA_MATCH_CARD_TITLE, FILM_NEGATIVE_CARD_TITLE};
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{CameraProfileChoice, CardSwitch, ProfileToneCurve};
use crate::ui::components::lut_browser::{CurrentLut, LutSelection};
use crate::ui::components::preview_list::{preview_combo, PreviewListItem};
use crate::ui::photo_contents;
use moduwu_design::ScrollFade;

mod mobile;

impl Sidebar {
    pub(crate) fn show(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        layout: ScreenLayout,
        frame: &eframe::Frame,
    ) {
        crate::ui::keyboard_focus::ui_region(ui, crate::ui::keyboard_focus::FocusRegion::Panel);
        let curve_overlay = app.develop_ui.tone_curve_overlay;
        Self::requesting_new_content(app, frame, |app| {
            Self::show_contents(ui, app, layout, frame);
        });
        if app.develop_ui.tone_curve_overlay != curve_overlay {
            app.persist_performance_settings();
        }
    }

    fn show_contents(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        layout: ScreenLayout,
        frame: &eframe::Frame,
    ) {
        ui.take_available_width();
        single_open_cards::set_enabled(ui.ctx(), app.preferences.close_other_cards);
        let vertical_spacing = if moduwu_design::Metrics::of(ui.ctx()).density.is_compact() {
            moduwu_design::SPACE_XS
        } else {
            moduwu_design::SPACE_SM
        };
        ui.spacing_mut().item_spacing = egui::vec2(moduwu_design::SPACE_SM, vertical_spacing);

        if layout == ScreenLayout::Vertical {
            // Portrait's bars are drawn below the sheet
            // ([`Self::show_portrait_bars`]), the histogram over the photo or
            // atop the sheet's controls.
            let histogram_in_scroll =
                app.develop_ui.histogram_open && !app.develop_ui.histogram_overlay;
            Self::show_sidebar_content(ui, app, layout, frame, histogram_in_scroll);
            return;
        }

        Self::show_sidebar_header(ui, app, frame);
        Self::show_sidebar_content(ui, app, layout, frame, true);
    }

    /// The panel's header: its title and, where the panel has actions, a ⋯
    /// menu holding them.
    fn show_sidebar_header(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        let padding = crate::ui::layout::panel_padding(ui.ctx());
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let height = crate::ui::layout::panel_header_height(ui.ctx());
        let width = ui.available_width().max(1.0);
        let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(width, height))
            .shrink2(egui::vec2(padding, 0.0));
        ui.allocate_space(egui::vec2(width, height - ui.spacing().item_spacing.y));
        let mut ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut ui;
        let more_edge = egui::Vec2::splat(28.0);
        let title_size = if metrics.density.is_compact() && !metrics.phone_layout {
            15.0
        } else {
            moduwu_design::PANEL_TITLE_TEXT_SIZE
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if Self::panel_has_actions(app) {
                let menu = moduwu_design::ghost_icon_button(
                    ui,
                    moduwu_design::Icon::More,
                    more_edge,
                    tr("More actions"),
                );
                moduwu_design::dropdown_menu(&menu, |ui| Self::show_panel_actions(ui, app, frame));
            }
            // The tool's name, as in the rail; in Masks the selected mask's
            // name heads its own section in the panel.
            let title = app.ui.sidebar_tab.title();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(title).strong().size(title_size))
                        .truncate(),
                )
                .on_hover_text(title);
            });
        });
    }

    /// Whether the panel's ⋯ menu has anything to hold.
    pub(crate) fn panel_has_actions(app: &CalibRawApp) -> bool {
        !matches!(app.ui.sidebar_tab, SidebarTab::Info | SidebarTab::History)
    }

    /// Whether the current tool has non-reset actions (Presets, Masks, Export).
    pub(crate) fn has_tool_extra_actions(app: &CalibRawApp) -> bool {
        matches!(
            app.ui.sidebar_tab,
            SidebarTab::Masks | SidebarTab::Presets | SidebarTab::Export
        )
    }

    /// Tool-specific actions other than resets: Presets group/import, and mask
    /// export in Masks and Export. Returns whether any row was added.
    pub(crate) fn show_tool_extra_actions(ui: &mut Ui, app: &mut CalibRawApp) -> bool {
        use egui_phosphor::bold as icons;
        let item =
            |ui: &mut Ui, enabled: bool, icon: moduwu_design::Glyph<'static>, label: &str| {
                let clicked = ui
                    .add_enabled(enabled, moduwu_design::MenuItem::new(label).icon(icon))
                    .clicked();
                if clicked {
                    ui.close();
                }
                clicked
            };
        match app.ui.sidebar_tab {
            SidebarTab::Masks => {
                if item(
                    ui,
                    !app.masks.stack.masks.is_empty() && app.can_export(),
                    moduwu_design::Icon::Export.into(),
                    tr("Export masks…"),
                ) {
                    app.export_masks(None);
                }
                true
            }
            SidebarTab::Presets => {
                if item(
                    ui,
                    app.presets.is_available(),
                    icons::FOLDER_PLUS.into(),
                    tr("New group"),
                ) {
                    app.open_group_dialog(crate::app::GroupDialogMode::Create);
                }
                if app.caps().preset_import
                    && item(
                        ui,
                        app.presets.can_import(),
                        icons::DOWNLOAD_SIMPLE.into(),
                        tr("Import presets"),
                    )
                {
                    app.choose_preset_files_to_import();
                }
                true
            }
            SidebarTab::Export => {
                if item(
                    ui,
                    !app.masks.stack.masks.is_empty() && app.can_export(),
                    moduwu_design::Icon::Export.into(),
                    tr("Export masks…"),
                ) {
                    app.export_masks(None);
                }
                true
            }
            SidebarTab::Adjustments
            | SidebarTab::Crop
            | SidebarTab::Inpainting
            | SidebarTab::Info
            | SidebarTab::History => false,
        }
    }

    /// Whether the current tool offers reset or clear actions.
    fn has_tool_reset_actions(app: &CalibRawApp) -> bool {
        matches!(
            app.ui.sidebar_tab,
            SidebarTab::Adjustments | SidebarTab::Crop | SidebarTab::Inpainting | SidebarTab::Masks
        )
    }

    /// The current tool's reset or clear actions. In Masks, groups the
    /// component, mask, local adjustment and full resets into one Reset
    /// submenu so the parent menu stays concise.
    fn show_tool_reset_actions(ui: &mut Ui, app: &mut CalibRawApp) {
        let item =
            |ui: &mut Ui, enabled: bool, icon: moduwu_design::Glyph<'static>, label: &str| {
                let clicked = ui
                    .add_enabled(enabled, moduwu_design::MenuItem::new(label).icon(icon))
                    .clicked();
                if clicked {
                    ui.close();
                }
                clicked
            };
        match app.ui.sidebar_tab {
            SidebarTab::Adjustments => {
                if item(ui, true, moduwu_design::Icon::Reset.into(), tr("Reset all")) {
                    app.reset_develop_adjustments();
                }
            }
            SidebarTab::Crop => {
                if item(
                    ui,
                    true,
                    moduwu_design::Icon::Reset.into(),
                    tr("Reset crop and geometry"),
                ) {
                    Self::reset_crop(app);
                }
            }
            SidebarTab::Inpainting => {
                let active_tool = app.inpaint.tool;
                let active_stroke_count = app
                    .inpaint
                    .edits
                    .strokes
                    .iter()
                    .filter(|stroke| {
                        active_tool.matches_stroke_tool(stroke.retouch.map(|retouch| retouch.tool))
                    })
                    .count();
                let label = tr_fmt(
                    "Clear all {tool} strokes",
                    &[("tool", &active_tool.label())],
                );
                if item(
                    ui,
                    active_stroke_count != 0 && !app.inpaint_processing(),
                    moduwu_design::Icon::Trash.into(),
                    &label,
                ) {
                    app.clear_inpainting_tool();
                }
            }
            SidebarTab::Masks => {
                moduwu_design::submenu(
                    ui,
                    moduwu_design::MenuItem::new(tr("Reset")).icon(moduwu_design::Icon::Reset),
                    |ui| {
                        if let Some((mask_index, component_index)) =
                            app.masks.stack.ensure_selection()
                        {
                            use super::adjustment_cards::CardAction;
                            let component = tr_fmt("Reset {title}", &[("title", &tr("Component"))]);
                            if item(ui, true, moduwu_design::Icon::Reset.into(), &component) {
                                let mask = &mut app.masks.stack.masks[mask_index];
                                let changed =
                                    Self::reset_submask(mask, component_index, CardAction::Reset);
                                Self::apply_mask_geometry_change(ui, app, mask_index, changed);
                            }
                            let mask_label = tr_fmt("Reset {title}", &[("title", &tr("Mask"))]);
                            if item(ui, true, moduwu_design::Icon::Reset.into(), &mask_label) {
                                let mask = &mut app.masks.stack.masks[mask_index];
                                let changed = Self::reset_mask_group(mask, CardAction::Reset);
                                Self::apply_mask_geometry_change(ui, app, mask_index, changed);
                            }
                            if item(
                                ui,
                                true,
                                moduwu_design::Icon::Reset.into(),
                                tr("Reset local adjustments"),
                            ) {
                                app.masks.stack.masks[mask_index].adjustments.reset();
                                app.mark_mask_adjustments_dirty();
                            }
                            ui.separator();
                        }
                        if ui
                            .add(
                                moduwu_design::MenuItem::new(tr("Reset all masks"))
                                    .icon(moduwu_design::Icon::Reset)
                                    .destructive(),
                            )
                            .on_hover_text(tr("Reset all masks and clear the subject mask cache"))
                            .clicked()
                        {
                            app.reset_masks();
                            ui.close();
                        }
                    },
                );
            }
            SidebarTab::Presets | SidebarTab::Export | SidebarTab::Info | SidebarTab::History => {}
        }
    }

    /// Edit transfer actions (Copy, Copy some, Paste, Export/Import edit),
    /// followed by the current tool's resets when `include_tool_resets` is
    /// set (Portrait's Edits submenu).
    pub(crate) fn show_edits_menu_items(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        include_tool_resets: bool,
    ) {
        crate::ui::library::show_current_photo_adjustment_actions(ui, app, frame);
        if include_tool_resets && Self::has_tool_reset_actions(app) {
            ui.separator();
            Self::show_tool_reset_actions(ui, app);
        }
    }

    /// The docked panel's ⋯ menu: the current tool's actions and resets, an
    /// Edits submenu for copying/pasting/importing/exporting edits, and its
    /// tutorial. An action closes the menu.
    pub(crate) fn show_panel_actions(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        use egui_phosphor::bold as icons;
        let mut had_section = Self::show_tool_extra_actions(ui, app);
        if Self::has_tool_reset_actions(app) {
            if had_section {
                ui.separator();
            }
            Self::show_tool_reset_actions(ui, app);
            had_section = true;
        }
        if had_section {
            ui.separator();
        }
        moduwu_design::submenu(
            ui,
            moduwu_design::MenuItem::new(tr("Edits")).icon(icons::COPY),
            |ui| Self::show_edits_menu_items(ui, app, frame, false),
        );
        if app.tutorial_available() {
            ui.separator();
            if ui
                .add(moduwu_design::MenuItem::new(tr("Show tutorial")).icon(icons::QUESTION))
                .clicked()
            {
                app.show_tutorial();
                ui.close();
            }
        }
    }

    /// The added effect whose tab the vertical layout shows.
    fn shown_effect(app: &CalibRawApp) -> Option<MaskEffect> {
        let shown = &app.develop_ui;
        match app.ui.sidebar_tab {
            SidebarTab::Adjustments if shown.adjustment_section == AdjustmentSection::Effects => {
                shown.effect_component
            }
            SidebarTab::Masks if shown.mask_section == MaskSection::Effects => {
                shown.mask_effect_component
            }
            _ => None,
        }
    }

    /// What the panel keeps a scroll position for: each tool, the mask kinds
    /// a photo without masks offers, and in the vertical layout, which shows
    /// one section or added effect of Edit and Masks at a time, each of those.
    /// The masks share theirs, so a control stays put while masks are switched.
    fn content_scroll_id(app: &CalibRawApp, layout: ScreenLayout) -> egui::Id {
        let tab = app.ui.sidebar_tab;
        let tool = egui::Id::new(("develop-sidebar-content", tab));
        if tab == SidebarTab::Masks && app.masks.stack.masks.is_empty() {
            return tool.with("mask-kinds");
        }
        if layout == ScreenLayout::Horizontal {
            return tool;
        }
        let effect = Self::shown_effect(app);
        match tab {
            SidebarTab::Adjustments => tool.with((app.develop_ui.adjustment_section, effect)),
            SidebarTab::Masks => tool.with((app.develop_ui.mask_section, effect)),
            SidebarTab::Presets
            | SidebarTab::Crop
            | SidebarTab::Inpainting
            | SidebarTab::Export
            | SidebarTab::Info
            | SidebarTab::History => tool,
        }
    }

    fn show_sidebar_content(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        layout: ScreenLayout,
        frame: &eframe::Frame,
        histogram_in_scroll: bool,
    ) {
        let sidebar_scroll_source = if moduwu_design::slider_scroll_locked(ui.ctx()) {
            egui::scroll_area::ScrollSource::NONE
        } else {
            egui::scroll_area::ScrollSource::default()
        };
        ui.scope(|ui| {
            ui.spacing_mut().scroll = moduwu_design::solid_scroll_style(ui);

            if app.ui.sidebar_tab == SidebarTab::Export {
                let height = Self::export_action_height(ui, app);
                crate::ui::layout::pinned_panel_row(ui, "develop-export-action", height, |ui| {
                    Self::show_export_action(ui, app, frame)
                });
            }
            if layout == ScreenLayout::Horizontal {
                Self::show_pinned_add_effect(ui, app, layout);
            }

            // What the pinned row keeps below the scrolling controls.
            let below = ui.max_rect().bottom() - ui.available_rect_before_wrap().bottom();
            // Over the Portrait sheet's see-through top, controls are cut off
            // at the top rather than faded into a colour that would cover it.
            let see_through =
                layout == ScreenLayout::Vertical && crate::ui::develop_viewport::transparency(app);
            let scroll_id = Self::content_scroll_id(app, layout);
            let effect = Self::shown_effect(app);
            let tab_scroll = TabScroll::begin(ui.ctx(), "develop-sidebar-scroll", scroll_id);
            let mut area = egui::ScrollArea::vertical()
                .id_salt(scroll_id)
                .animated(!single_open_cards::settling(ui.ctx()))
                .scroll_source(sidebar_scroll_source)
                .auto_shrink([false, false]);
            if let Some(offset) = tab_scroll::take_open_at(ui.ctx()) {
                area = area.vertical_scroll_offset(offset);
            }
            // Returns the space it leaves at its end.
            let contents = |ui: &mut Ui| {
                if layout == ScreenLayout::Vertical {
                    crate::ui::sheet_reveal::begin(ui, below);
                }
                // Panels lay out like the design mock: no vertical item
                // spacing, each control leaving its own space.
                ui.spacing_mut().item_spacing.y = 0.0;
                // The portrait sheet spans the screen, so it pads its flat
                // sections itself; the docked panel's frame pads them there.
                let padding = if layout == ScreenLayout::Vertical {
                    moduwu_design::content_margin(ui)
                } else {
                    crate::ui::layout::panel_padding(ui.ctx()).round() as i8
                };
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(padding, 2))
                    .show(ui, |ui| {
                        let content_width = ui.available_width().max(1.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(content_width, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(content_width);
                                ui.set_max_width(content_width);
                                if histogram_in_scroll {
                                    Self::show_histogram(ui, app);
                                }
                                if matches!(
                                    app.ui.sidebar_tab,
                                    SidebarTab::Adjustments
                                        | SidebarTab::Crop
                                        | SidebarTab::Masks
                                        | SidebarTab::Inpainting
                                ) {
                                    photo_contents::dim_controls(ui);
                                }
                                match app.ui.sidebar_tab {
                                    SidebarTab::Adjustments => {
                                        Self::show_adjustments(ui, app, layout, frame)
                                    }
                                    SidebarTab::Presets => {
                                        crate::ui::presets::show_panel(ui, app, frame)
                                    }
                                    SidebarTab::Crop => Self::show_crop(ui, app, layout),
                                    SidebarTab::Masks => Self::show_masks(ui, app, layout, frame),
                                    SidebarTab::Inpainting => {
                                        Self::show_inpainting(ui, app, layout, frame)
                                    }
                                    SidebarTab::Export => Self::show_export(ui, app, frame),
                                    SidebarTab::Info => Self::show_info(ui, app),
                                    SidebarTab::History => {
                                        crate::ui::side_panel::show_history(ui, app)
                                    }
                                }
                                ui.add_space(moduwu_design::SPACE_SM);
                            },
                        );
                    });
                let room = if layout == ScreenLayout::Vertical {
                    tab_scroll.room_in_sheet(ui)
                } else {
                    0.0
                };
                ui.add_space(room);
                room
            };
            let scroll_output = if see_through {
                crate::ui::develop_viewport::show_without_top_fade(area, ui, contents)
            } else {
                area.show_faded(ui, contents)
            };
            let room = scroll_output.inner;
            tab_scroll.end(ui.ctx(), scroll_output.id);
            // The tab's controls opened an effect's tab: the effect is a new
            // style of the one shown, or was just added.
            if layout == ScreenLayout::Vertical {
                let opened = Self::shown_effect(app);
                if opened.is_some() && opened != effect {
                    let offset = effect.map_or(0.0, |_| scroll_output.state.offset.y);
                    tab_scroll::open_next_at(ui.ctx(), offset);
                }
            }
            Self::settle_portrait_fill(
                ui.ctx(),
                scroll_output.content_size.y - room - scroll_output.inner_rect.height(),
            );
        });
    }

    /// The tool rail of the docked Develop layout, on desktop and tablets:
    /// the editing tools ([`SidebarTab::EDITING_TOOLS`]). Comfortable density
    /// labels them unless the navigation labels are switched off; the compact
    /// rail shows icons, named by their tooltips.
    pub(crate) fn show_docked_tool_rail(ui: &mut Ui, app: &mut CalibRawApp) {
        crate::ui::keyboard_focus::ui_region(ui, crate::ui::keyboard_focus::FocusRegion::ToolRail);
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.0;
        let compact = moduwu_design::Metrics::of(ui.ctx()).density.is_compact();
        let show_labels = !compact && app.preferences.show_develop_navigation_labels;
        ui.add_space(4.0);
        let top = ui.cursor().top();
        for tab in SidebarTab::EDITING_TOOLS {
            let label = show_labels.then(|| tab.short_label());
            let response = crate::ui::components::tool_tab::tool_tab(
                ui,
                tab.glyph(),
                label,
                tab.short_label(),
                app.ui.sidebar_tab == tab,
            );
            // An item without a label already shows its name as the tooltip.
            let keys = tab
                .shortcut()
                .and_then(|action| app.preferences.shortcuts.label(action));
            let response = match (label.is_some(), keys) {
                (true, Some(keys)) => response.on_hover_text(format!("{} ({keys})", tab.tooltip())),
                (true, None) => response.on_hover_text(tab.tooltip()),
                (false, Some(keys)) => response.on_hover_text(keys),
                (false, None) => response,
            };
            if response.clicked() {
                app.dispatch_action(AppAction::SelectSidebarTab(tab));
            }
        }
        anchors::mark_block(ui, Anchor::ToolNavigation, top);
    }

    fn show_adjustments(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        layout: ScreenLayout,
        frame: &eframe::Frame,
    ) {
        let mut changed = false;
        let mut lens_changed = false;
        let mut ai_denoise_request = None;
        let white_balance_raw = app.develop.loaded_raw.clone();
        let area_picker_before = app.develop_ui.area_picker;
        let hot_pixels = app.hot_pixel_removal_available();
        let ai_denoise = develop::AiDenoiseOffer::for_photo(app.develop.loaded_raw.as_deref());
        // A sensor without colour filters has no colours to mix or calibrate.
        let monochrome_sensor = app
            .develop
            .loaded_raw
            .as_deref()
            .is_some_and(crate::pipeline::LoadedRaw::is_monochrome_sensor);
        // Matches the GPU pipeline: only a Bayer-mosaic AI result is blended.
        // X-Trans and raster results are demosaiced RGB and always apply fully.
        let ai_strength_available = app.develop.loaded_raw.as_deref().is_some_and(|raw| {
            raw.cfa_kind == crate::pipeline::CfaKind::Bayer
                && !raw.is_pre_demosaiced_raster()
                && raw
                    .ai_denoised_image()
                    .is_some_and(|image| image.bayer_cfa().is_some())
        });
        let detail_photo = develop::DetailPhoto {
            hot_pixels,
            ai_denoise,
            ai_strength_available,
            // The radius of the source the previews render.
            capture_radius: app
                .develop
                .loaded_raw
                .as_deref()
                .map_or(crate::pipeline::FALLBACK_CAPTURE_RADIUS, |raw| {
                    raw.capture_radius
                }),
            monochrome_sensor,
        };
        // Detail resets restore this photo's first-open noise reduction, as
        // resetting all adjustments does, rather than switching it off.
        let mut detail_defaults = ExposureParams::default();
        if let Some(raw) = app.develop.original_raw.as_deref() {
            raw.apply_adaptive_detail_defaults(&mut detail_defaults);
        }
        if layout == ScreenLayout::Vertical {
            // The sections a monochrome sensor leaves out (`mobile.rs`) give
            // way to Color.
            if monochrome_sensor
                && matches!(
                    app.develop_ui.adjustment_section,
                    AdjustmentSection::ColorMixer | AdjustmentSection::Calibration
                )
            {
                app.develop_ui.adjustment_section = AdjustmentSection::Color;
                app.develop_ui.cancel_point_color_preview();
            }
            match app.develop_ui.adjustment_section {
                AdjustmentSection::Light => {
                    Self::show_camera_profile_selector(ui, app, frame);
                    Self::show_film_negative_card(ui, app, layout);
                    changed |= Self::show_basic(ui, &mut app.develop.exposure, false);
                    Self::show_camera_match_card(ui, app, layout);
                }
                AdjustmentSection::ToneCurve => {
                    changed |= Self::show_tone_curve(
                        ui,
                        &mut app.develop.exposure,
                        &mut app.develop_ui.tone_curve_tab,
                        &mut app.develop_ui.tone_curve_overlay.vertical,
                        &mut app.develop_ui.copied_tone_curve,
                        false,
                    );
                }
                AdjustmentSection::Lut => Self::show_look_lut_card(ui, app, layout),
                AdjustmentSection::Color => {
                    changed |= Self::show_color_card(ui, app, white_balance_raw.as_deref(), false);
                }
                AdjustmentSection::ColorGrading => {
                    changed |= Self::show_color_grading(
                        ui,
                        &mut app.develop.exposure,
                        &mut app.develop_ui.color_grade_tab,
                        false,
                    );
                }
                AdjustmentSection::Detail => {
                    let (detail_changed, request) = Self::show_detail(
                        ui,
                        &mut app.develop.exposure,
                        &detail_defaults,
                        detail_photo,
                        false,
                    );
                    changed |= detail_changed;
                    ai_denoise_request = request;
                }
                AdjustmentSection::Effects => {
                    let mut added = None;
                    if app.develop_ui.effect_component.is_none() {
                        let photo_tiles = mask_effects::PhotoTiles::for_photo(app);
                        let (presence_changed, presence_added) = Self::show_presence(
                            ui,
                            &mut app.develop.exposure,
                            &app.masks.stack.global_effects,
                            photo_tiles,
                            false,
                        );
                        changed |= presence_changed;
                        added = presence_added;
                    }
                    let added = Self::take_photo_pick(ui, app, layout, added);
                    Self::show_global_effects(ui, app, layout, added);
                }
                AdjustmentSection::ColorMixer => {
                    changed |= Self::show_color_mixer_card(ui, app, false);
                }
                AdjustmentSection::Optics => {
                    let optics = Self::show_optics(ui, app, false);
                    lens_changed |= optics.lens;
                    changed |= optics.exposure;
                }
                AdjustmentSection::Calibration => {
                    changed |= Self::show_calibration(ui, &mut app.develop.exposure, false);
                }
            }
        } else {
            let top = ui.cursor().top();
            let mut added = None;
            let order = app.preferences.develop_card_order.clone();
            // The profile row heads the panel while it leads the order.
            let profile_first = order.cards().first() == Some(&DevelopCard::CameraProfile);
            if profile_first {
                Self::show_camera_profile_selector(ui, app, frame);
            }
            // Ahead of the cards the user orders: they change what those edit.
            // Only some photos have them.
            let loading = photo_contents::loading(app);
            super::photo_rows::photo_rows(ui, "leading-cards", loading, |ui| {
                Self::show_camera_match_card(ui, app, layout);
                Self::show_film_negative_card(ui, app, layout);
            });
            for card in order.cards() {
                match card {
                    DevelopCard::CameraProfile => {
                        if !profile_first {
                            Self::show_camera_profile_selector(ui, app, frame);
                        }
                    }
                    DevelopCard::Light => {
                        changed |= Self::show_basic(ui, &mut app.develop.exposure, true);
                    }
                    DevelopCard::ToneCurve => {
                        changed |= Self::show_tone_curve(
                            ui,
                            &mut app.develop.exposure,
                            &mut app.develop_ui.tone_curve_tab,
                            &mut app.develop_ui.tone_curve_overlay.sidebar,
                            &mut app.develop_ui.copied_tone_curve,
                            true,
                        );
                    }
                    DevelopCard::Lut => Self::show_look_lut_card(ui, app, layout),
                    DevelopCard::Color => {
                        changed |=
                            Self::show_color_card(ui, app, white_balance_raw.as_deref(), true);
                    }
                    DevelopCard::ColorGrading => {
                        changed |= Self::show_color_grading(
                            ui,
                            &mut app.develop.exposure,
                            &mut app.develop_ui.color_grade_tab,
                            true,
                        );
                    }
                    DevelopCard::Detail => {
                        let (detail_changed, request) = Self::show_detail(
                            ui,
                            &mut app.develop.exposure,
                            &detail_defaults,
                            detail_photo,
                            true,
                        );
                        changed |= detail_changed;
                        ai_denoise_request = request;
                    }
                    DevelopCard::Effects => {
                        let photo_tiles = mask_effects::PhotoTiles::for_photo(app);
                        let (presence_changed, presence_added) = Self::show_presence(
                            ui,
                            &mut app.develop.exposure,
                            &app.masks.stack.global_effects,
                            photo_tiles,
                            true,
                        );
                        changed |= presence_changed;
                        added = presence_added;
                    }
                    DevelopCard::ColorMixer if !monochrome_sensor => {
                        changed |= Self::show_color_mixer_card(ui, app, true);
                    }
                    DevelopCard::LensCorrections => {
                        let optics = Self::show_optics(ui, app, true);
                        lens_changed |= optics.lens;
                        changed |= optics.exposure;
                    }
                    DevelopCard::Calibration if !monochrome_sensor => {
                        changed |= Self::show_calibration(ui, &mut app.develop.exposure, true);
                    }
                    DevelopCard::ColorMixer | DevelopCard::Calibration => {}
                }
            }
            anchors::mark_block(ui, Anchor::Adjustments, top);
            // The effect cards follow every adjustment card, whatever their order.
            let added = Self::take_photo_pick(ui, app, layout, added);
            Self::show_global_effects(ui, app, layout, added);
        }

        // One picker at a time: one started this pass ends the other.
        if app.develop_ui.area_picker.is_some() && app.develop_ui.area_picker != area_picker_before
        {
            app.develop_ui.point_color.picker_active = false;
        }
        if app.develop_ui.point_color.picker_active {
            app.develop_ui.cancel_area_picker();
        }
        if changed {
            app.develop.exposure.sanitize_tone_curves();
            app.mark_pipeline_dirty();
        }
        if lens_changed {
            app.lens_correction_edited();
        }
        if let Some(enabled) = ai_denoise_request {
            app.set_ai_denoise_enabled(enabled);
        }
    }

    /// The global effects: adds `added`, then shows the effect cards. A
    /// vertical layout shows only the selected effect's card, in the Effects
    /// section; a wide one draws them all below every other card
    /// ([`Self::show_effect_components`]), with Add effect pinned below the
    /// panel's scrolling sections ([`Self::show_pinned_add_effect`]).
    fn show_global_effects(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        layout: ScreenLayout,
        added: Option<MaskEffect>,
    ) {
        if let Some(effect) = added {
            if app.add_global_effect(effect, layout) {
                mask_effects::reveal_effect_card(ui.ctx(), effect);
            }
        }
        let mut graphic = None;
        let changed = if layout == ScreenLayout::Vertical {
            Self::show_selected_effect_component(
                ui,
                &mut app.masks.stack.global_effects,
                crate::app::EffectList::Global,
                &mut app.develop_ui.effect_instances,
                &mut app.develop_ui.effect_component,
                &mut graphic,
            )
        } else {
            Self::show_effect_components(
                ui,
                &mut app.masks.stack.global_effects,
                crate::app::EffectList::Global,
                &mut app.develop_ui.effect_instances,
                &mut graphic,
            )
        };
        if changed {
            app.mark_mask_adjustments_dirty();
        }
        if let Some(request) = graphic {
            app.request_effect_graphic(request);
        }
    }

    /// The wide layout's Add effect button, pinned to the bottom of the panel
    /// so it stays in reach however far the cards scroll: in Edit it adds to
    /// the photo's effects, in Masks to the selected mask's. Draw it before
    /// the panel's scroll area.
    fn show_pinned_add_effect(ui: &mut Ui, app: &mut CalibRawApp, layout: ScreenLayout) {
        let mask_index = match app.ui.sidebar_tab {
            SidebarTab::Adjustments => None,
            SidebarTab::Masks => match app.masks.stack.ensure_selection() {
                Some((mask_index, _)) => Some(mask_index),
                None => return,
            },
            _ => return,
        };
        let photo_tiles = match mask_index {
            None => mask_effects::PhotoTiles::for_photo(app),
            Some(_) => mask_effects::PhotoTiles::HIDDEN,
        };
        let height = crate::ui::layout::add_row_height(ui.ctx());
        let Some(row) =
            crate::ui::layout::pinned_panel_row(ui, "develop-add-effect", height, |ui| {
                let components = match mask_index {
                    None => &app.masks.stack.global_effects,
                    Some(index) => &app.masks.stack.masks[index].effect_components,
                };
                mask_effects::add_effect_button(ui, components, photo_tiles)
            })
        else {
            return;
        };
        if mask_index.is_none() {
            anchors::mark(ui, Anchor::AddEffect, row.response.rect);
        }
        let picked = row.inner;
        let effect = picked.and_then(mask_effects::EffectPick::effect);
        match (mask_index, effect) {
            (None, Some(effect)) => {
                app.masks
                    .stack
                    .global_effects
                    .push(crate::pipeline::EffectComponent::new(effect));
                mask_effects::reveal_effect_card(ui.ctx(), effect);
                app.mark_mask_adjustments_dirty();
            }
            (None, None) => {
                Self::take_photo_pick(ui, app, layout, picked);
            }
            (Some(index), Some(effect)) => {
                let mask = &mut app.masks.stack.masks[index];
                let full_image_mask_before = mask.reads_full_image_mask();
                mask.effect_components
                    .push(crate::pipeline::EffectComponent::new(effect));
                let full_image_mask_changed =
                    full_image_mask_before != mask.reads_full_image_mask();
                mask_effects::reveal_effect_card(ui.ctx(), effect);
                if full_image_mask_changed {
                    app.mark_mask_geometry_dirty(index);
                } else {
                    app.mark_mask_adjustments_dirty();
                }
            }
            (Some(_), None) => {}
        }
    }

    /// The Film negative card, while the photo is developed as a negative.
    fn show_film_negative_card(ui: &mut Ui, app: &mut CalibRawApp, layout: ScreenLayout) {
        let Some(negative) = app.develop.exposure.film.negative().copied() else {
            return;
        };
        let picking_base = app.develop_ui.area_picker == Some(AreaPicker::FilmBase);
        let foldable = layout == ScreenLayout::Horizontal;
        let on = app.develop.exposure.card_on(CardSwitch::FilmNegative);
        match Self::show_film_negative(ui, &negative, on, picking_base, foldable) {
            Some(FilmNegativeAction::Stock(stock)) => app.set_film_stock(stock),
            Some(FilmNegativeAction::PickBase(active)) => {
                app.develop_ui.set_area_picker(AreaPicker::FilmBase, active);
            }
            Some(FilmNegativeAction::Auto) => app.auto_film_negative(),
            Some(FilmNegativeAction::Remove) => {
                app.set_card_on(CardSwitch::FilmNegative, true);
                app.remove_film_negative();
            }
            Some(FilmNegativeAction::Toggle) => {
                app.develop_ui.cancel_area_picker();
                app.set_card_on(CardSwitch::FilmNegative, !on);
            }
            None => {}
        }
    }

    /// The effect of an Add effect `pick` of the global effects. The film
    /// negative tile instead develops the photo as a negative, and the Camera
    /// match tile fits the camera's look.
    fn take_photo_pick(
        ui: &Ui,
        app: &mut CalibRawApp,
        layout: ScreenLayout,
        pick: Option<mask_effects::EffectPick>,
    ) -> Option<MaskEffect> {
        match pick {
            Some(mask_effects::EffectPick::FilmNegative) => {
                Self::start_film_negative(ui.ctx(), app, layout);
            }
            Some(mask_effects::EffectPick::CameraMatch) => {
                app.request_camera_match();
                // One the fit adds is revealed once it is there.
                if app.camera_match_card().is_some() {
                    app.develop_ui.reveal_camera_match_card = true;
                }
                // Its card follows the Light controls in the vertical layout.
                if layout == ScreenLayout::Vertical {
                    app.develop_ui.adjustment_section = AdjustmentSection::Light;
                    app.develop_ui.effect_component = None;
                }
            }
            Some(mask_effects::EffectPick::Effect(_)) | None => {}
        }
        pick.and_then(mask_effects::EffectPick::effect)
    }

    /// The Camera match card, while Camera match is on (fitted, or waiting
    /// for its fit) or its Custom image tab is open.
    fn show_camera_match_card(ui: &mut Ui, app: &mut CalibRawApp, layout: ScreenLayout) {
        let Some(card) = app.camera_match_card() else {
            return;
        };
        if std::mem::take(&mut app.develop_ui.reveal_camera_match_card) {
            adjustment_cards::reveal_adjustment_card(ui.ctx(), CAMERA_MATCH_CARD_TITLE);
        }
        let foldable = layout == ScreenLayout::Horizontal;
        let on = app.develop.exposure.card_on(CardSwitch::CameraMatch);
        match Self::show_camera_match(ui, &card, on, foldable) {
            Some(CameraMatchAction::Source(source)) => app.select_match_source(source),
            Some(CameraMatchAction::ChooseImage) => app.choose_reference_image(),
            Some(CameraMatchAction::Amount(amount)) => app.set_camera_match_amount(amount),
            // A look fitted later starts on.
            Some(CameraMatchAction::Remove) => {
                app.set_card_on(CardSwitch::CameraMatch, true);
                app.remove_camera_match();
            }
            Some(CameraMatchAction::Toggle) => app.set_card_on(CardSwitch::CameraMatch, !on),
            Some(CameraMatchAction::Reset) => {
                app.set_card_on(CardSwitch::CameraMatch, true);
                app.set_camera_match_amount(
                    crate::pipeline::camera_look::CameraLook::DEFAULT_AMOUNT,
                );
            }
            None => {}
        }
    }

    /// Develops the photo as a film negative and shows its card, which leads
    /// the Light section of the vertical layout.
    fn start_film_negative(ctx: &egui::Context, app: &mut CalibRawApp, layout: ScreenLayout) {
        if !app.enable_film_negative() {
            return;
        }
        if layout == ScreenLayout::Vertical {
            app.develop_ui.adjustment_section = AdjustmentSection::Light;
            app.develop_ui.effect_component = None;
        }
        adjustment_cards::reveal_adjustment_card(ctx, FILM_NEGATIVE_CARD_TITLE);
    }

    /// The Color card, whose eyedropper is the white balance [`AreaPicker`].
    /// Its B&W Mix button shows the Color Mixer card: the vertical layout's
    /// Mixer section, or the card unfolded and scrolled to.
    fn show_color_card(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        raw: Option<&LoadedRaw>,
        foldable: bool,
    ) -> bool {
        let mut picking = app.develop_ui.area_picker == Some(AreaPicker::WhiteBalance);
        let loading = photo_contents::loading(app);
        let auto_wb_available = !loading && app.auto_wb_available();
        let local_white_balance_active = app.develop.local_white_balance.is_some();
        let changes = Self::show_color(
            ui,
            &mut app.develop.exposure,
            raw,
            loading,
            &mut picking,
            auto_wb_available,
            local_white_balance_active,
            foldable,
        );
        if changes.clear_local_white_balance && app.develop.local_white_balance.is_some() {
            app.install_local_white_balance(None);
        }
        if changes.auto_wb {
            picking = false;
            app.request_auto_wb();
        }
        if changes.show_mix {
            // The white balance is picked on the card this leaves.
            picking = false;
            app.develop_ui.adjustment_section = AdjustmentSection::ColorMixer;
            app.develop_ui.effect_component = None;
            app.develop_ui.reveal_color_mixer_card = true;
        }
        app.develop_ui
            .set_area_picker(AreaPicker::WhiteBalance, picking);
        changes.exposure || (changes.clear_local_white_balance && local_white_balance_active)
    }

    /// Whether a photo is open or opening and there is a LUT to show or a
    /// library to choose one from. A photo opening keeps the card, and
    /// Portrait's LUT section, in place.
    fn look_lut_card_shown(app: &CalibRawApp) -> bool {
        (app.develop.loaded_raw.is_some() || app.photo_is_opening())
            && (app.luts.is_available() || app.develop.look_lut.is_some())
    }

    fn show_look_lut_card(ui: &mut Ui, app: &mut CalibRawApp, layout: ScreenLayout) {
        if !Self::look_lut_card_shown(app) {
            return;
        }
        // Disabled until the opening photo can render a choice.
        let loading = photo_contents::loading(app);
        let opacity = ui.opacity();
        let missing = !loading && app.look_lut_not_found();
        let running = app.luts.shows_import_progress(ui.ctx());
        // Taken out while the card borrows the LUTs it shows.
        let mut browser = std::mem::take(&mut app.luts.browser);
        let look = app.develop.look_lut.as_ref();
        // Named by the folder's own name, or by the linked folder's label.
        let destination = app.luts.import_folder(&browser).map(|path| {
            match (path.rsplit('/').next(), &app.preferences.lut_folder) {
                (Some("") | None, Some(linked)) => linked.label.clone(),
                (name, _) => name.unwrap_or_default().to_owned(),
            }
        });
        let view = look_lut::LookLutView {
            look,
            on: app.develop.exposure.card_on(CardSwitch::Lut),
            catalog: app.luts.catalog(),
            selection: LutSelection {
                current: look.map(|look| CurrentLut {
                    id: look.id,
                    name: &look.name,
                    missing,
                }),
                picking: app.luts.picking_for_photo(),
            },
            search: match app.luts.search_progress() {
                Some(fraction) => look_lut::MissingLutSearch::Running(fraction),
                None if missing && app.luts.linked_folder().is_some() => {
                    look_lut::MissingLutSearch::Offered
                }
                None => look_lut::MissingLutSearch::Unavailable,
            },
            import: app
                .luts
                .is_available()
                .then_some(look_lut::LutImportButton {
                    enabled: app.luts.can_import(),
                    running,
                    folder: destination.as_deref(),
                }),
            layout,
        };
        let response = ui
            .add_enabled_ui(!loading, |ui| {
                photo_contents::keep_opacity(ui, opacity);
                Self::show_look_lut(ui, &mut browser, &view)
            })
            .inner;
        app.luts.browser = browser;
        if loading {
            return;
        }
        if let Some(choice) = response.hovered {
            app.luts.hover.request(choice);
        }
        match response.action {
            Some(look_lut::LookLutAction::Select(choice)) => app.select_look_lut(choice),
            Some(look_lut::LookLutAction::Amount(amount)) => app.set_look_lut_amount(amount),
            Some(look_lut::LookLutAction::Import) => app.import_luts_for_photo(),
            Some(look_lut::LookLutAction::Search) => app.search_lut_folder(),
            Some(look_lut::LookLutAction::CancelSearch) => app.luts.cancel_search(),
            Some(look_lut::LookLutAction::Toggle) => {
                let on = app.develop.exposure.card_on(CardSwitch::Lut);
                app.set_card_on(CardSwitch::Lut, !on);
            }
            Some(look_lut::LookLutAction::Reset) => {
                app.set_card_on(CardSwitch::Lut, true);
                app.select_look_lut(None);
            }
            None => {}
        }
    }

    /// The Camera profile card: a dropdown of automatic selection, the RAW's
    /// embedded matrix, a DNG's embedded profile and the matching DCPs. Resting the pointer on one in
    /// the open menu previews it. A profile with a tone curve adds a switch
    /// that renders with it or with the sigmoid.
    fn show_camera_profile_selector(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        let loading = photo_contents::loading(app);
        super::photo_rows::photo_rows(ui, "camera-profile", loading, |ui| {
            Self::show_camera_profile_rows(ui, app, frame);
        });
    }

    fn show_camera_profile_rows(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        if app.preferences.camera_profile_mode == crate::pipeline::CameraProfileMode::MatrixOnly {
            return;
        }
        let Some(raw) = app.develop.loaded_raw.as_ref() else {
            return;
        };
        if raw.available_camera_profiles.is_empty() {
            return;
        }
        let selected = app.develop.selected_camera_profile.clone();
        let items = camera_profile_items(raw, &selected);
        // Shown for the profile the photo renders with, not one previewed.
        let profile_tone_curve = raw
            .profile_color
            .camera_profile
            .tone_curve
            .is_some()
            .then_some(app.develop.exposure.profile_tone_curve);
        let mut combo = None;
        let mut chosen_tone_curve = None;
        // A compact row at the head of the panel: the label, then the
        // dropdown at the right edge.
        moduwu_design::flat_section(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Profile")).on_hover_text(tr("Camera profile"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let width = (ui.available_width() * 0.62).clamp(1.0, PROFILE_COMBO_WIDTH);
                    ui.allocate_ui(
                        egui::vec2(width, moduwu_design::Metrics::of(ui.ctx()).control_height),
                        |ui| {
                            combo = Some(preview_combo(ui, "current-image-camera-profile", items));
                        },
                    );
                });
            });
            if let Some(current) = profile_tone_curve {
                let mut applied = current == ProfileToneCurve::Applied;
                let toggled = moduwu_design::toggle_with_help(
                    ui,
                    &mut applied,
                    tr("Profile tone curve"),
                    tr("Renders with the camera profile's own tone curve instead of the default tone mapping."),
                )
                .changed();
                if toggled {
                    chosen_tone_curve = Some(if applied {
                        ProfileToneCurve::Applied
                    } else {
                        ProfileToneCurve::Ignored
                    });
                }
            }
            // Three quarters of the panel padding above the divider.
            let below = crate::ui::layout::panel_padding(ui.ctx()) * 0.75;
            ui.add_space((below - ui.spacing().item_spacing.y).max(0.0));
        });

        if let Some(choice) = chosen_tone_curve {
            app.set_profile_tone_curve(choice);
        }
        let Some(combo) = combo else {
            return;
        };
        if let Some(choice) = combo.hovered {
            app.develop.profile_preview.hover.request(choice);
        }
        if let Some(choice) = combo.clicked.filter(|choice| *choice != selected) {
            app.select_camera_profile_for_current(choice, frame);
        }
    }
}

/// Widest the camera profile dropdown gets, in points.
const PROFILE_COMBO_WIDTH: f32 = 160.0;

/// The rows of the Camera profile card for `raw` with `selected` chosen:
/// automatic selection, which names the profile it applies, the embedded
/// matrix, the DNG's own profile and each matching DCP.
fn camera_profile_items(
    raw: &LoadedRaw,
    selected: &CameraProfileChoice,
) -> Vec<PreviewListItem<CameraProfileChoice>> {
    let candidates = &raw.available_camera_profiles;
    let automatic = if *selected == CameraProfileChoice::Automatic {
        let active_name = candidates
            .iter()
            .find(|candidate| candidate.choice == raw.profile_color.profile_choice)
            .map_or(tr("Embedded Matrix"), |candidate| &candidate.name);
        tr_fmt("Automatic — {profile}", &[("profile", &active_name)])
    } else {
        tr("Automatic").to_owned()
    };
    let item = |choice: CameraProfileChoice, name: &str| {
        let chosen = choice == *selected;
        PreviewListItem::choice(choice, name, chosen)
    };
    let mut items = vec![
        item(CameraProfileChoice::Automatic, &automatic),
        item(CameraProfileChoice::EmbeddedMatrix, tr("Embedded Matrix")),
    ];
    items.extend(candidates.iter().map(|candidate| {
        let name = match &candidate.choice {
            CameraProfileChoice::EmbeddedProfile => tr("Embedded Profile"),
            _ => &candidate.name,
        };
        item(candidate.choice.clone(), name)
    }));
    items
}
