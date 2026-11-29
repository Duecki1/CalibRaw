//! Touch navigation: the portrait shell, primary/context/effect tabs and footer actions.

use super::*;
use crate::i18n::{tr, tr_fmt};

/// Gap between two context tabs.
const CONTEXT_TAB_SPACING: f32 = 1.0;
/// Share of the last tab in view that an overflowing context-tab row shows.
/// The scroll fade dims it, which shows the row scrolls; a row cut between
/// two tabs would leave the fade nothing to dim.
const CONTEXT_TAB_PEEK: f32 = 0.7;

impl Sidebar {
    pub(super) fn show_vertical_mobile_shell(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
    ) {
        let compact = moduwu_design::is_compact_portrait(ui);
        egui::Panel::bottom("develop_portrait_primary_tabs")
            .resizable(false)
            .show_separator_line(false)
            .exact_size(if compact {
                COMPACT_PRIMARY_PANEL_HEIGHT
            } else {
                62.0
            })
            .frame(Self::mobile_navigation_frame(ui))
            .show(ui, |ui| {
                crate::ui::layout::docked_panel_contents(ui, |ui| {
                    Self::show_mobile_primary_tabs(ui, app)
                })
            });

        if matches!(
            app.ui.sidebar_tab,
            SidebarTab::Adjustments | SidebarTab::Masks
        ) {
            egui::Panel::bottom("develop_portrait_context_tabs")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(if compact {
                    COMPACT_CONTEXT_PANEL_HEIGHT
                } else {
                    58.0
                })
                .frame(Self::mobile_navigation_frame(ui))
                .show(ui, |ui| {
                    crate::ui::layout::docked_panel_contents(ui, |ui| {
                        Self::show_mobile_context_tabs(ui, app)
                    })
                });
        }

        let histogram_open =
            app.develop_ui.histogram_open && Self::tab_shows_histogram(app.ui.sidebar_tab);
        let histogram_overlay = app.develop_ui.histogram_overlay;
        // Keep the overlay's controls above the navigation rows.
        if histogram_open && histogram_overlay {
            egui::Panel::bottom("develop_portrait_histogram_mode")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(44.0)
                .frame(Self::mobile_navigation_frame(ui))
                .show(ui, |ui| {
                    ui.add_space(5.0);
                    Self::show_histogram_controls(ui, app)
                });
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(egui::Margin::same(0)))
            .show(ui, |ui| {
                Self::show_sidebar_content(
                    ui,
                    app,
                    ScreenLayout::Vertical,
                    frame,
                    histogram_open && !histogram_overlay,
                )
            });
    }

    fn mobile_navigation_frame(ui: &Ui) -> egui::Frame {
        egui::Frame::new()
            .fill(ui.visuals().panel_fill)
            .inner_margin(egui::Margin::symmetric(0, 2))
            .stroke(egui::Stroke::NONE)
    }

    fn paint_mobile_navigation_separator(ui: &Ui) {
        let rect = ui.max_rect();
        let stroke = egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
        ui.painter().hline(rect.x_range(), rect.top(), stroke);
    }

    fn show_mobile_primary_tabs(ui: &mut Ui, app: &mut CalibRawApp) {
        // Treat the two portrait navigation rows as one surface. The context
        // row paints the outer divider when it is present; otherwise the
        // primary row still needs to separate itself from the content.
        if !matches!(
            app.ui.sidebar_tab,
            SidebarTab::Adjustments | SidebarTab::Masks
        ) {
            Self::paint_mobile_navigation_separator(ui);
        }
        ui.spacing_mut().item_spacing.x = 0.0;
        let show_labels = app.preferences.show_develop_navigation_labels;
        let tab_height = if moduwu_design::is_compact_portrait(ui) {
            COMPACT_PRIMARY_TAB_HEIGHT
        } else {
            56.0
        };
        let item_width = (ui.available_width() / SidebarTab::ALL.len() as f32).max(1.0);
        ui.horizontal(|ui| {
            for tab in SidebarTab::ALL {
                if Self::mobile_icon_tab(
                    ui,
                    tab.glyph(),
                    tab.short_label(),
                    show_labels,
                    app.ui.sidebar_tab == tab,
                    egui::vec2(item_width, tab_height),
                    tab.tooltip(),
                )
                .clicked()
                {
                    app.dispatch_action(AppAction::SelectSidebarTab(tab));
                }
            }
        });
    }

    fn show_mobile_context_tabs(ui: &mut Ui, app: &mut CalibRawApp) {
        Self::paint_mobile_navigation_separator(ui);
        let compact = moduwu_design::is_compact_portrait(ui);
        let tab_height = if compact {
            COMPACT_CONTEXT_TAB_HEIGHT
        } else {
            52.0
        };
        let tabs_width = ui.available_width().max(1.0);
        // Whether the tabs overflowed last frame; their width depends on it.
        let overflow_id = ui.id().with("develop-portrait-context-tabs-overflow");
        let overflowing = ui
            .ctx()
            .data(|data| data.get_temp::<bool>(overflow_id))
            .unwrap_or(false);
        let tab_size = egui::vec2(context_tab_width(tabs_width, overflowing), tab_height);

        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(
            egui::vec2(tabs_width, tab_height),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(tabs_width);
                let output = egui::ScrollArea::horizontal()
                    .id_salt("develop-portrait-context-tabs")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        Self::show_mobile_context_tab_items(ui, app, tab_size)
                    });
                let overflows = output.content_size.x > output.inner_rect.width() + 0.5;
                if overflows != overflowing {
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(overflow_id, overflows));
                    ui.ctx().request_repaint();
                }
            },
        );
    }

    fn show_mobile_context_tab_items(ui: &mut Ui, app: &mut CalibRawApp, tab_size: egui::Vec2) {
        use egui_phosphor::regular;

        let show_labels = app.preferences.show_develop_navigation_labels;
        ui.spacing_mut().item_spacing.x = CONTEXT_TAB_SPACING;
        ui.horizontal(|ui| match app.ui.sidebar_tab {
            SidebarTab::Adjustments => {
                let lut_shown = Self::look_lut_card_shown(app);
                if !lut_shown && app.develop_ui.adjustment_section == AdjustmentSection::Lut {
                    app.develop_ui.adjustment_section = AdjustmentSection::Light;
                }
                let sections: Vec<_> = app
                    .preferences
                    .develop_card_order
                    .cards()
                    .iter()
                    .filter_map(|card| AdjustmentSection::of_card(*card))
                    .filter(|section| *section != AdjustmentSection::Lut || lut_shown)
                    .collect();
                for section in sections {
                    let (icon, label) = match section {
                        AdjustmentSection::Light => (regular::SUN, tr("Light")),
                        AdjustmentSection::ToneCurve => (regular::WAVE_SINE, tr("Curve")),
                        AdjustmentSection::Lut => (regular::CUBE, tr("LUT")),
                        AdjustmentSection::Color => (regular::DROP, tr("Color")),
                        AdjustmentSection::ColorGrading => (regular::CIRCLES_THREE, tr("Grading")),
                        AdjustmentSection::Detail => (regular::APERTURE, tr("Detail")),
                        AdjustmentSection::Effects => (regular::SPARKLE, tr("Effects")),
                        AdjustmentSection::ColorMixer => (
                            regular::SWATCHES,
                            Self::color_mixer_name(app.develop.exposure.renders_monochrome(), true),
                        ),
                        AdjustmentSection::Optics => (regular::EYE, tr("Optics")),
                        AdjustmentSection::Calibration => (regular::FADERS, tr("Calibration")),
                    };
                    if Self::mobile_icon_tab(
                        ui,
                        icon,
                        label,
                        show_labels,
                        app.develop_ui.adjustment_section == section
                            && (section != AdjustmentSection::Effects
                                || app.develop_ui.effect_component.is_none()),
                        tab_size,
                        label,
                    )
                    .clicked()
                    {
                        app.develop_ui.adjustment_section = section;
                        app.develop_ui.effect_component = None;
                        if section != AdjustmentSection::ColorMixer {
                            app.develop_ui.cancel_point_color_preview();
                        }
                        if app.develop_ui.area_picker.map(AreaPicker::section) != Some(section) {
                            app.develop_ui.cancel_area_picker();
                        }
                    }
                }
                let selected_before = app.develop_ui.effect_component;
                let photo_tiles = mask_effects::PhotoTiles::for_photo(app);
                let picked = Self::show_mobile_effect_tabs(
                    ui,
                    &mut app.masks.stack.global_effects,
                    &mut app.develop_ui.effect_component,
                    photo_tiles,
                    tab_size,
                    show_labels,
                );
                let added =
                    Self::take_photo_pick(ui, app, ScreenLayout::Vertical, picked).is_some();
                if added || selected_before != app.develop_ui.effect_component {
                    app.develop_ui.cancel_point_color_preview();
                    app.develop_ui.cancel_area_picker();
                }
                if added {
                    app.develop_ui.adjustment_section = AdjustmentSection::Effects;
                    app.mark_mask_adjustments_dirty();
                } else if app.develop_ui.effect_component.is_some() {
                    // The selected component tab shares the Effects content section.
                    app.develop_ui.adjustment_section = AdjustmentSection::Effects;
                }
            }
            SidebarTab::Masks => {
                if app.develop_ui.mask_effect_mask != app.masks.stack.selected_mask {
                    app.develop_ui.mask_effect_mask = app.masks.stack.selected_mask;
                    app.develop_ui.mask_effect_component = None;
                }
                let monochrome = app.develop.exposure.renders_monochrome();
                let adjustment_mask = app
                    .masks
                    .stack
                    .selected_mask()
                    .is_none_or(|mask| mask.effect.uses_adjustments());
                for (section, icon, label) in [
                    (MaskSection::Properties, regular::SELECTION, tr("Mask")),
                    (MaskSection::Light, regular::SUN, tr("Light")),
                    (MaskSection::ToneCurve, regular::WAVE_SINE, tr("Curve")),
                    (MaskSection::Color, regular::DROP, tr("Color")),
                    (
                        MaskSection::ColorGrading,
                        regular::CIRCLES_THREE,
                        tr("Grading"),
                    ),
                    (MaskSection::Effects, regular::SPARKLE, tr("Effects")),
                    (
                        MaskSection::ColorMixer,
                        regular::SWATCHES,
                        Self::color_mixer_name(monochrome, true),
                    ),
                ] {
                    if section != MaskSection::Properties && !adjustment_mask {
                        continue;
                    }
                    if Self::mobile_icon_tab(
                        ui,
                        icon,
                        label,
                        show_labels,
                        app.develop_ui.mask_section == section
                            && (section != MaskSection::Effects
                                || app.develop_ui.mask_effect_component.is_none()),
                        tab_size,
                        label,
                    )
                    .clicked()
                    {
                        app.develop_ui.mask_section = section;
                        app.develop_ui.mask_effect_component = None;
                        if section != MaskSection::ColorMixer {
                            app.cancel_mask_point_color_preview();
                        }
                    }
                }
                if let Some(mask_index) = app.masks.stack.selected_mask {
                    let mask = &mut app.masks.stack.masks[mask_index];
                    let full_image_mask_before = mask.reads_full_image_mask();
                    let selected_before = app.develop_ui.mask_effect_component;
                    let added = Self::show_mobile_effect_tabs(
                        ui,
                        &mut mask.effect_components,
                        &mut app.develop_ui.mask_effect_component,
                        mask_effects::PhotoTiles::HIDDEN,
                        tab_size,
                        show_labels,
                    )
                    .is_some();
                    if added || selected_before != app.develop_ui.mask_effect_component {
                        app.cancel_mask_point_color_preview();
                    }
                    if added {
                        app.develop_ui.mask_section = MaskSection::Effects;
                        let mask = &app.masks.stack.masks[mask_index];
                        if full_image_mask_before != mask.reads_full_image_mask() {
                            app.mark_mask_geometry_dirty(mask_index);
                        } else {
                            app.mark_mask_adjustments_dirty();
                        }
                    } else if app.develop_ui.mask_effect_component.is_some() {
                        app.develop_ui.mask_section = MaskSection::Effects;
                    }
                }
            }
            SidebarTab::Presets
            | SidebarTab::Crop
            | SidebarTab::Inpainting
            | SidebarTab::Export
            | SidebarTab::Info => {}
        });
    }

    /// A tab per effect in `components` and an Add tab. Returns what the Add
    /// tab's picker picked; a picked effect is already in `components`.
    pub(in crate::ui::sidebar) fn show_mobile_effect_tabs(
        ui: &mut Ui,
        components: &mut Vec<crate::pipeline::EffectComponent>,
        selection: &mut Option<MaskEffect>,
        photo_tiles: mask_effects::PhotoTiles,
        tab_size: egui::Vec2,
        show_labels: bool,
    ) -> Option<mask_effects::EffectPick> {
        use egui_phosphor::regular;

        let mut selected_tab = None;
        for component in components.iter() {
            let effect = component.effect;
            let clicked = ui
                .push_id(("effect-component-tab", effect.label()), |ui| {
                    Self::mobile_icon_tab(
                        ui,
                        regular::SPARKLE,
                        tr(effect.label()),
                        show_labels,
                        *selection == Some(effect),
                        tab_size,
                        tr(effect.label()),
                    )
                    .clicked()
                })
                .inner;
            if clicked {
                selected_tab = Some(effect);
            }
        }
        if let Some(effect) = selected_tab {
            *selection = Some(effect);
        }

        if crate::pipeline::effect_places(components) >= crate::pipeline::MAX_EFFECT_COMPONENTS {
            return None;
        }
        let response = ui
            .push_id("add-effect-tab", |ui| {
                Self::mobile_icon_tab(
                    ui,
                    regular::PLUS,
                    tr("Add"),
                    show_labels,
                    false,
                    tab_size,
                    tr("Add effect"),
                )
            })
            .inner;
        let picked = mask_effects::effect_picker_popup(&response, components, photo_tiles);
        if let Some(effect) = picked.and_then(mask_effects::EffectPick::effect) {
            components.push(crate::pipeline::EffectComponent::new(effect));
            *selection = Some(effect);
        }
        picked
    }

    fn mobile_icon_tab(
        ui: &mut Ui,
        icon: &str,
        label: &str,
        show_label: bool,
        selected: bool,
        size: egui::Vec2,
        tooltip: &str,
    ) -> egui::Response {
        use egui::{Align2, FontId, Sense};

        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let painter = ui.painter_at(rect);
        let interaction = moduwu_design::interaction_visuals(ui, &response, selected);
        let tile_width = if size.y > 54.0 { 56.0 } else { 50.0 };
        let tile = egui::Rect::from_center_size(
            rect.center(),
            egui::vec2(size.x.min(tile_width), size.y - 4.0),
        );
        if interaction.state != moduwu_design::InteractionVisualState::Inactive {
            painter.rect_filled(tile, 6.0, interaction.weak_fill);
        }

        let color = if interaction.state == moduwu_design::InteractionVisualState::Inactive {
            ui.visuals().weak_text_color()
        } else {
            interaction.foreground
        };
        let (icon_size, icon_center) = mobile_tab_icon_geometry(size.y, show_label);
        painter.text(
            egui::pos2(rect.center().x, rect.top() + icon_center),
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(icon_size),
            color,
        );
        if show_label {
            let (_, label_size, _, label_center) = mobile_tab_text_geometry(size.y);
            painter.text(
                egui::pos2(rect.center().x, rect.top() + label_center),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(label_size),
                color,
            );
        }
        response.on_hover_text(tooltip)
    }

    pub(super) fn show_mobile_footer_actions(ui: &mut Ui, app: &mut CalibRawApp) {
        ui.add_space(moduwu_design::SPACE_XS);
        let width = ui.available_width().max(1.0);
        ui.allocate_ui_with_layout(
            egui::vec2(width, moduwu_design::Metrics::of(ui.ctx()).toolbar_height),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                match app.ui.sidebar_tab {
                    // Intentionally no global reset in Edit on mobile.
                    SidebarTab::Adjustments => {}
                    SidebarTab::Crop => {
                        if moduwu_design::ghost_icon_button(
                            ui,
                            egui_phosphor::regular::ARROW_COUNTER_CLOCKWISE,
                            moduwu_design::toolbar_icon_size(),
                            tr("Reset crop and geometry"),
                        )
                        .clicked()
                        {
                            Self::reset_crop(app);
                        }
                    }
                    SidebarTab::Masks => {
                        if moduwu_design::ghost_icon_button(
                            ui,
                            egui_phosphor::regular::ARROW_COUNTER_CLOCKWISE,
                            moduwu_design::toolbar_icon_size(),
                            tr("Reset all masks and clear the subject mask cache"),
                        )
                        .clicked()
                        {
                            app.reset_masks();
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
                                active_tool
                                    .matches_stroke_tool(stroke.retouch.map(|retouch| retouch.tool))
                            })
                            .count();
                        if ui
                            .add_enabled_ui(
                                active_stroke_count != 0 && !app.inpaint_processing(),
                                |ui| {
                                    moduwu_design::ghost_icon_button(
                                        ui,
                                        egui_phosphor::regular::TRASH,
                                        moduwu_design::toolbar_icon_size(),
                                        &tr_fmt(
                                            "Clear all {tool} strokes",
                                            &[("tool", &active_tool.label())],
                                        ),
                                    )
                                },
                            )
                            .inner
                            .clicked()
                        {
                            app.clear_inpainting_tool();
                        }
                    }
                    SidebarTab::Presets => {
                        if app.caps().has_folders() {
                            crate::ui::presets::show_header_actions(ui, app);
                        }
                    }
                    SidebarTab::Export | SidebarTab::Info => {}
                }
                Self::show_vertical_card_footer_actions(ui);
                Self::show_histogram_toggle(ui, app);
                Self::show_clipping_toggles(ui, app);
            },
        );
    }

    pub(crate) fn show_android_landscape_primary_tabs(ui: &mut Ui, app: &mut CalibRawApp) {
        ui.set_width(Self::ANDROID_LANDSCAPE_TOOL_RAIL_WIDTH);
        ui.spacing_mut().item_spacing.y = 0.0;
        let show_labels = app.preferences.show_develop_navigation_labels;
        ui.vertical_centered(|ui| {
            for tab in SidebarTab::ALL {
                if Self::mobile_icon_tab(
                    ui,
                    tab.glyph(),
                    tab.short_label(),
                    show_labels,
                    app.ui.sidebar_tab == tab,
                    egui::vec2(56.0, 56.0),
                    tab.tooltip(),
                )
                .clicked()
                {
                    app.dispatch_action(AppAction::SelectSidebarTab(tab));
                }
            }
        });
    }
}

/// Width of each context tab in a row `row_width` wide. An overflowing row
/// widens its tabs, from [`Sidebar::CONTEXT_TAB_WIDTH`], until the last tab in
/// view is cut at [`CONTEXT_TAB_PEEK`] of its width. Widening never makes an
/// overflowing row fit, so the width does not flip between frames.
fn context_tab_width(row_width: f32, overflowing: bool) -> f32 {
    let width = Sidebar::CONTEXT_TAB_WIDTH;
    if !overflowing {
        return width;
    }
    let pitch = width + CONTEXT_TAB_SPACING;
    let whole_tabs = ((row_width - CONTEXT_TAB_PEEK * width) / pitch)
        .floor()
        .max(0.0);
    // `whole_tabs` tabs and their gaps, then the peeking tab's share.
    (row_width - whole_tabs * CONTEXT_TAB_SPACING) / (whole_tabs + CONTEXT_TAB_PEEK)
}
