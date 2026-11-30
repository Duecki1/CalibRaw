//! Touch navigation: Portrait's bottom bars (the tools, and the tabs of Edit
//! and Masks with Add pinned beside them), the sideways phone's tool rail
//! and the section actions below the sheet's controls.

use super::*;
use crate::i18n::{tr, tr_fmt};
use eframe::egui::Rect;

/// Width of a context tab.
const CONTEXT_TAB_WIDTH: f32 = 64.0;
/// Width of the Add tab pinned at the end of the context bar.
const ADD_TAB_WIDTH: f32 = 66.0;
/// Padding above and below a bar's items.
const BAR_PADDING: f32 = 4.0;
/// Share of the last tab in view that an overflowing context-tab row shows.
/// The scroll fade dims it, which shows the row scrolls; a row cut between
/// two tabs would leave the fade nothing to dim.
const CONTEXT_TAB_PEEK: f32 = 0.7;

impl Sidebar {
    /// Height of Portrait's bottom bars for the current tool: the tools,
    /// and below the sheet in Edit and Masks their tabs.
    pub(crate) fn portrait_bars_height(app: &CalibRawApp) -> f32 {
        let bar = Self::portrait_bar_height(app);
        if Self::shows_context_tabs(app) {
            2.0 * bar
        } else {
            bar
        }
    }

    /// Height of one bottom bar: a labelled tool, unless the saved
    /// preference hides labels, and its padding.
    fn portrait_bar_height(app: &CalibRawApp) -> f32 {
        moduwu_design::rail_item_height(app.preferences.show_develop_navigation_labels)
            + 2.0 * BAR_PADDING
    }

    fn shows_context_tabs(app: &CalibRawApp) -> bool {
        matches!(
            app.ui.sidebar_tab,
            SidebarTab::Adjustments | SidebarTab::Masks
        )
    }

    /// Portrait's bottom bars across `ui`: in Edit and Masks their tabs,
    /// then the tools.
    pub(crate) fn show_portrait_bars(ui: &mut Ui, app: &mut CalibRawApp) {
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, ui.visuals().panel_fill);
        let bar = Self::portrait_bar_height(app);
        let tools = Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - bar), rect.max);
        if Self::shows_context_tabs(app) {
            let tabs = Rect::from_min_max(rect.min, tools.right_top());
            Self::paint_bar_divider(ui, tabs);
            let mut tabs_ui = ui.new_child(egui::UiBuilder::new().max_rect(tabs));
            Self::show_mobile_context_tabs(&mut tabs_ui, app);
        }
        Self::paint_bar_divider(ui, tools);
        let mut tools_ui = ui.new_child(egui::UiBuilder::new().max_rect(tools));
        Self::show_mobile_primary_tabs(&mut tools_ui, app);
    }

    fn paint_bar_divider(ui: &Ui, bar: Rect) {
        let stroke = egui::Stroke::new(1.0, moduwu_design::divider_color(ui.visuals()));
        ui.painter().hline(bar.x_range(), bar.top(), stroke);
    }

    /// The editing tools ([`SidebarTab::EDITING_TOOLS`]) across the bar.
    fn show_mobile_primary_tabs(ui: &mut Ui, app: &mut CalibRawApp) {
        let show_labels = app.preferences.show_develop_navigation_labels;
        let rect = ui.max_rect().shrink2(egui::vec2(0.0, BAR_PADDING));
        let width = rect.width() / SidebarTab::EDITING_TOOLS.len() as f32;
        for (index, tab) in SidebarTab::EDITING_TOOLS.into_iter().enumerate() {
            let item = Rect::from_min_size(
                egui::pos2(rect.left() + width * index as f32, rect.top()),
                egui::vec2(width, rect.height()),
            );
            let mut item_ui = ui.new_child(egui::UiBuilder::new().max_rect(item).id_salt(index));
            if moduwu_design::rail_item(
                &mut item_ui,
                tab.glyph(),
                show_labels.then(|| tab.short_label()),
                tab.short_label(),
                app.ui.sidebar_tab == tab,
            )
            .clicked()
            {
                app.dispatch_action(AppAction::SelectSidebarTab(tab));
            }
        }
    }

    /// The tabs of Edit or Masks: a scrolling row of the tool's sections
    /// and added effects, and Add pinned at its end, which opens the effect
    /// picker and reveals the tab of the effect it adds.
    fn show_mobile_context_tabs(ui: &mut Ui, app: &mut CalibRawApp) {
        if app.develop_ui.mask_effect_mask != app.masks.stack.selected_mask {
            app.develop_ui.mask_effect_mask = app.masks.stack.selected_mask;
            app.develop_ui.mask_effect_component = None;
        }
        let rect = ui.max_rect().shrink2(egui::vec2(0.0, BAR_PADDING));
        let mut added = None;
        let mut tabs_right = rect.right();
        if Self::shows_context_add_tab(app) {
            let add = Rect::from_min_max(
                egui::pos2(rect.right() - ADD_TAB_WIDTH, rect.top()),
                rect.max,
            );
            let mut add_ui = ui.new_child(egui::UiBuilder::new().max_rect(add));
            added = Self::show_context_add_tab(&mut add_ui, app);
            let stroke = egui::Stroke::new(1.0, moduwu_design::divider_color(ui.visuals()));
            let divider = egui::Rangef::new(add.top(), add.bottom()).shrink(add.height() * 0.2);
            ui.painter().vline(add.left(), divider, stroke);
            tabs_right = add.left() - 1.0;
        }
        let tabs = Rect::from_min_max(rect.min, egui::pos2(tabs_right, rect.bottom()));
        let mut tabs_ui = ui.new_child(egui::UiBuilder::new().max_rect(tabs));
        Self::show_context_tab_row(&mut tabs_ui, app, added);
    }

    /// The scrolling row of context tabs across `ui`, revealing the tab of
    /// the effect just `added`. It sits in a frame filled with the bar's
    /// colour, which the scroll fade dims into.
    fn show_context_tab_row(ui: &mut Ui, app: &mut CalibRawApp, added: Option<MaskEffect>) {
        let width = ui.available_width().max(1.0);
        let height = ui.available_height().max(1.0);
        // Whether the tabs overflowed last frame; their width depends on it.
        let overflow_id = ui.id().with("develop-portrait-context-tabs-overflow");
        let overflowing = ui
            .ctx()
            .data(|data| data.get_temp::<bool>(overflow_id))
            .unwrap_or(false);
        let tab_size = egui::vec2(context_tab_width(width, overflowing), height);
        egui::Frame::new()
            .fill(ui.visuals().panel_fill)
            .show(ui, |ui| {
                ui.set_width(width);
                let output = egui::ScrollArea::horizontal()
                    .id_salt("develop-portrait-context-tabs")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            Self::show_mobile_context_tab_items(ui, app, tab_size, added);
                        });
                    });
                let overflows = output.content_size.x > output.inner_rect.width() + 0.5;
                if overflows != overflowing {
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(overflow_id, overflows));
                    ui.ctx().request_repaint();
                }
            });
    }

    /// A context tab of `size`: `icon` over `label`, which the saved
    /// preference may hide, named `label` for assistive technology.
    fn context_tab<'a>(
        ui: &mut Ui,
        icon: impl Into<moduwu_design::Glyph<'a>>,
        label: &str,
        show_label: bool,
        selected: bool,
        size: egui::Vec2,
    ) -> egui::Response {
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Center), |ui| {
            ui.set_width(size.x);
            moduwu_design::rail_item(ui, icon, show_label.then_some(label), label, selected)
        })
        .inner
    }

    fn show_mobile_context_tab_items(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        tab_size: egui::Vec2,
        added: Option<MaskEffect>,
    ) {
        use egui_phosphor::bold;

        let show_labels = app.preferences.show_develop_navigation_labels;
        match app.ui.sidebar_tab {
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
                    let (icon, label): (moduwu_design::Glyph<'_>, _) = match section {
                        AdjustmentSection::Light => (moduwu_design::Icon::Sun.into(), tr("Light")),
                        AdjustmentSection::ToneCurve => {
                            (moduwu_design::Icon::Curve.into(), tr("Curve"))
                        }
                        AdjustmentSection::Lut => (moduwu_design::Icon::Cube.into(), tr("LUT")),
                        AdjustmentSection::Color => {
                            (moduwu_design::Icon::Droplet.into(), tr("Color"))
                        }
                        AdjustmentSection::ColorGrading => {
                            (bold::CIRCLES_THREE.into(), tr("Grading"))
                        }
                        AdjustmentSection::Detail => {
                            (moduwu_design::Icon::Aperture.into(), tr("Detail"))
                        }
                        AdjustmentSection::Effects => {
                            (moduwu_design::Icon::Sparkle.into(), tr("Effects"))
                        }
                        AdjustmentSection::ColorMixer => (
                            bold::SWATCHES.into(),
                            Self::color_mixer_name(app.develop.exposure.renders_monochrome(), true),
                        ),
                        AdjustmentSection::Optics => (moduwu_design::Icon::Lens.into(), tr("Lens")),
                        AdjustmentSection::Calibration => (bold::FADERS.into(), tr("Calibration")),
                    };
                    let selected = app.develop_ui.adjustment_section == section
                        && (section != AdjustmentSection::Effects
                            || app.develop_ui.effect_component.is_none());
                    if Self::context_tab(ui, icon, label, show_labels, selected, tab_size).clicked()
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
                Self::show_mobile_effect_tabs(
                    ui,
                    &app.masks.stack.global_effects,
                    &mut app.develop_ui.effect_component,
                    tab_size,
                    show_labels,
                    added,
                );
                if selected_before != app.develop_ui.effect_component {
                    app.develop_ui.cancel_point_color_preview();
                    app.develop_ui.cancel_area_picker();
                }
                if app.develop_ui.effect_component.is_some() {
                    // The selected component tab shares the Effects content section.
                    app.develop_ui.adjustment_section = AdjustmentSection::Effects;
                }
            }
            SidebarTab::Masks => {
                let monochrome = app.develop.exposure.renders_monochrome();
                let adjustment_mask = app
                    .masks
                    .stack
                    .selected_mask()
                    .is_none_or(|mask| mask.effect.uses_adjustments());
                let sections: [(MaskSection, moduwu_design::Glyph<'_>, &str); 7] = [
                    (
                        MaskSection::Properties,
                        moduwu_design::Icon::Mask.into(),
                        tr("Mask"),
                    ),
                    (
                        MaskSection::Light,
                        moduwu_design::Icon::Sun.into(),
                        tr("Light"),
                    ),
                    (
                        MaskSection::ToneCurve,
                        moduwu_design::Icon::Curve.into(),
                        tr("Curve"),
                    ),
                    (
                        MaskSection::Color,
                        moduwu_design::Icon::Droplet.into(),
                        tr("Color"),
                    ),
                    (
                        MaskSection::ColorGrading,
                        bold::CIRCLES_THREE.into(),
                        tr("Grading"),
                    ),
                    (
                        MaskSection::Effects,
                        moduwu_design::Icon::Sparkle.into(),
                        tr("Effects"),
                    ),
                    (
                        MaskSection::ColorMixer,
                        bold::SWATCHES.into(),
                        Self::color_mixer_name(monochrome, true),
                    ),
                ];
                for (section, icon, label) in sections {
                    if section != MaskSection::Properties && !adjustment_mask {
                        continue;
                    }
                    let selected = app.develop_ui.mask_section == section
                        && (section != MaskSection::Effects
                            || app.develop_ui.mask_effect_component.is_none());
                    if Self::context_tab(ui, icon, label, show_labels, selected, tab_size).clicked()
                    {
                        app.develop_ui.mask_section = section;
                        app.develop_ui.mask_effect_component = None;
                        if section != MaskSection::ColorMixer {
                            app.cancel_mask_point_color_preview();
                        }
                    }
                }
                if let Some(mask_index) = app.masks.stack.selected_mask {
                    let selected_before = app.develop_ui.mask_effect_component;
                    Self::show_mobile_effect_tabs(
                        ui,
                        &app.masks.stack.masks[mask_index].effect_components,
                        &mut app.develop_ui.mask_effect_component,
                        tab_size,
                        show_labels,
                        added,
                    );
                    if selected_before != app.develop_ui.mask_effect_component {
                        app.cancel_mask_point_color_preview();
                    }
                    if app.develop_ui.mask_effect_component.is_some() {
                        app.develop_ui.mask_section = MaskSection::Effects;
                    }
                }
            }
            SidebarTab::Presets
            | SidebarTab::Crop
            | SidebarTab::Inpainting
            | SidebarTab::Export
            | SidebarTab::Info => {}
        }
    }

    /// Whether the context bar pins Add: in Edit, and in Masks while a mask
    /// is selected.
    fn shows_context_add_tab(app: &CalibRawApp) -> bool {
        match app.ui.sidebar_tab {
            SidebarTab::Adjustments => true,
            SidebarTab::Masks => app.masks.stack.selected_mask.is_some(),
            SidebarTab::Presets
            | SidebarTab::Crop
            | SidebarTab::Inpainting
            | SidebarTab::Export
            | SidebarTab::Info => false,
        }
    }

    /// The Add tab of the current tool's context bar
    /// ([`Self::shows_context_add_tab`]): it adds an effect to the photo in
    /// Edit, or to the selected mask in Masks. Returns the effect added.
    fn show_context_add_tab(ui: &mut Ui, app: &mut CalibRawApp) -> Option<MaskEffect> {
        let show_labels = app.preferences.show_develop_navigation_labels;
        match app.ui.sidebar_tab {
            SidebarTab::Adjustments => {
                let photo_tiles = mask_effects::PhotoTiles::for_photo(app);
                let picked = Self::show_mobile_add_effect(
                    ui,
                    &mut app.masks.stack.global_effects,
                    &mut app.develop_ui.effect_component,
                    photo_tiles,
                    show_labels,
                    tr("Add photo effect"),
                );
                let added = Self::take_photo_pick(ui, app, ScreenLayout::Vertical, picked);
                if added.is_some() {
                    app.develop_ui.cancel_point_color_preview();
                    app.develop_ui.cancel_area_picker();
                    app.develop_ui.adjustment_section = AdjustmentSection::Effects;
                    app.mark_mask_adjustments_dirty();
                }
                added
            }
            SidebarTab::Masks => {
                let mask_index = app.masks.stack.selected_mask?;
                let mask = &mut app.masks.stack.masks[mask_index];
                let full_image_mask_before = mask.reads_full_image_mask();
                let added = Self::show_mobile_add_effect(
                    ui,
                    &mut mask.effect_components,
                    &mut app.develop_ui.mask_effect_component,
                    mask_effects::PhotoTiles::HIDDEN,
                    show_labels,
                    tr("Add mask effect"),
                )
                .and_then(mask_effects::EffectPick::effect)?;
                app.cancel_mask_point_color_preview();
                app.develop_ui.mask_section = MaskSection::Effects;
                let mask = &app.masks.stack.masks[mask_index];
                if full_image_mask_before != mask.reads_full_image_mask() {
                    app.mark_mask_geometry_dirty(mask_index);
                } else {
                    app.mark_mask_adjustments_dirty();
                }
                Some(added)
            }
            SidebarTab::Presets
            | SidebarTab::Crop
            | SidebarTab::Inpainting
            | SidebarTab::Export
            | SidebarTab::Info => None,
        }
    }

    /// A tab per effect in `components`, selecting it into `selection`. The
    /// tab of the effect just `added` scrolls into view.
    fn show_mobile_effect_tabs(
        ui: &mut Ui,
        components: &[crate::pipeline::EffectComponent],
        selection: &mut Option<MaskEffect>,
        tab_size: egui::Vec2,
        show_labels: bool,
        added: Option<MaskEffect>,
    ) {
        for component in components {
            let effect = component.effect;
            let response = ui
                .push_id(("effect-component-tab", effect.label()), |ui| {
                    Self::context_tab(
                        ui,
                        crate::ui::sidebar::mask_effects::picker::effect_icon(effect),
                        tr(effect.label()),
                        show_labels,
                        *selection == Some(effect),
                        tab_size,
                    )
                })
                .inner;
            if added == Some(effect) {
                response.scroll_to_me(Some(egui::Align::Center));
            }
            if response.clicked() {
                *selection = Some(effect);
            }
        }
    }

    /// The Add tab filling `ui`, named `name`, which opens the effect picker
    /// for `components`; disabled once they are full. Returns what was
    /// picked; a picked effect is already in `components` and selected.
    fn show_mobile_add_effect(
        ui: &mut Ui,
        components: &mut Vec<crate::pipeline::EffectComponent>,
        selection: &mut Option<MaskEffect>,
        photo_tiles: mask_effects::PhotoTiles,
        show_labels: bool,
        name: &str,
    ) -> Option<mask_effects::EffectPick> {
        let full =
            crate::pipeline::effect_places(components) >= crate::pipeline::MAX_EFFECT_COMPONENTS;
        let response = ui
            .add_enabled_ui(!full, |ui| {
                moduwu_design::rail_item(
                    ui,
                    moduwu_design::Icon::Plus,
                    show_labels.then(|| tr("Add")),
                    name,
                    false,
                )
            })
            .inner
            .on_disabled_hover_text(tr_fmt(
                "At most {max} effects can be added",
                &[("max", &crate::pipeline::MAX_EFFECT_COMPONENTS)],
            ));
        let picked = mask_effects::effect_picker_menu(&response, components, photo_tiles, name);
        if let Some(effect) = picked.and_then(mask_effects::EffectPick::effect) {
            components.push(crate::pipeline::EffectComponent::new(effect));
            *selection = Some(effect);
        }
        picked
    }

    /// The sideways phone's tool rail along the right edge: the editing
    /// tools ([`SidebarTab::EDITING_TOOLS`]).
    pub(crate) fn show_android_landscape_primary_tabs(ui: &mut Ui, app: &mut CalibRawApp) {
        ui.set_width(Self::ANDROID_LANDSCAPE_TOOL_RAIL_WIDTH);
        ui.spacing_mut().item_spacing.y = 0.0;
        let show_labels = app.preferences.show_develop_navigation_labels;
        ui.add_space(BAR_PADDING);
        for tab in SidebarTab::EDITING_TOOLS {
            if moduwu_design::rail_item(
                ui,
                tab.glyph(),
                show_labels.then(|| tab.short_label()),
                tab.short_label(),
                app.ui.sidebar_tab == tab,
            )
            .clicked()
            {
                app.dispatch_action(AppAction::SelectSidebarTab(tab));
            }
        }
    }
}

/// Width of each context tab in a row `row_width` wide. An overflowing row
/// widens its tabs, from [`CONTEXT_TAB_WIDTH`], until the last tab in view
/// is cut at [`CONTEXT_TAB_PEEK`] of its width. Widening never makes an
/// overflowing row fit, so the width does not flip between frames.
fn context_tab_width(row_width: f32, overflowing: bool) -> f32 {
    let width = CONTEXT_TAB_WIDTH;
    if !overflowing {
        return width;
    }
    let whole_tabs = ((row_width - CONTEXT_TAB_PEEK * width) / width)
        .floor()
        .max(0.0);
    // `whole_tabs` tabs, then the peeking tab's share.
    row_width / (whole_tabs + CONTEXT_TAB_PEEK)
}
