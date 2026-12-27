//! Touch navigation: Portrait's bottom bars (the tools, and the tabs of Edit
//! and Masks with Add pinned beside them), the sideways phone's tool rail
//! and the section actions below the sheet's controls.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::ui::components::tool_tab::{tool_tab, tool_tab_width};
use crate::ui::swipe::{self, Swipe, SwipeRule};
use eframe::egui::Rect;
use moduwu_design::ScrollFade;

/// Padding above and below the tool bar's items.
const BAR_PADDING: f32 = 2.0;
/// Space between context tabs, and before the first and around Add.
const CONTEXT_TAB_GAP: f32 = 4.0;
/// Where [`Sidebar::note_effect_added`] leaves word for
/// [`Sidebar::take_effect_added`].
const EFFECT_ADDED: &str = "develop-portrait-effect-added";

impl Sidebar {
    /// Height of Portrait's bottom bars for the current tool: the tools,
    /// and below the sheet in Edit and Masks their tabs.
    pub(crate) fn portrait_bars_height(app: &CalibRawApp) -> f32 {
        let tools = Self::portrait_tool_bar_height(app);
        if Self::shows_context_tabs(app) {
            tools + moduwu_design::RAIL_CHIP_ROW_HEIGHT
        } else {
            tools
        }
    }

    /// Height of Portrait's bottom bars in Edit, whichever tool is open.
    pub(crate) fn portrait_edit_bars_height(app: &CalibRawApp) -> f32 {
        Self::portrait_tool_bar_height(app) + moduwu_design::RAIL_CHIP_ROW_HEIGHT
    }

    /// Height of the tool bar: a labelled tool, unless the saved preference
    /// hides labels, and its padding. The context tabs above it are a row of
    /// sideways chips ([`moduwu_design::RAIL_CHIP_ROW_HEIGHT`]).
    pub(crate) fn portrait_tool_bar_height(app: &CalibRawApp) -> f32 {
        moduwu_design::rail_item_height(app.preferences.show_develop_navigation_labels, true)
            + 2.0 * BAR_PADDING
    }

    fn shows_context_tabs(app: &CalibRawApp) -> bool {
        matches!(
            app.ui.sidebar_tab,
            SidebarTab::Adjustments | SidebarTab::Masks
        )
    }

    /// Portrait's bottom bars across `ui`: in Edit and Masks their tabs,
    /// then the tools. Where `ui` is shorter than both, as while the tabs
    /// slide out, the tools cover the tabs' lower end. Returns the swipe
    /// across the tools ([`swipe`]); the tabs scroll sideways instead.
    pub(crate) fn show_portrait_bars(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
    ) -> Option<Swipe> {
        crate::ui::keyboard_focus::ui_region(ui, crate::ui::keyboard_focus::FocusRegion::BottomBar);
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, ui.visuals().panel_fill);
        let bar = Self::portrait_tool_bar_height(app);
        let tools = Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - bar), rect.max);
        if Self::shows_context_tabs(app) {
            let tabs = Rect::from_min_size(
                rect.min,
                egui::vec2(rect.width(), moduwu_design::RAIL_CHIP_ROW_HEIGHT),
            );
            let mut tabs_ui = ui.new_child(egui::UiBuilder::new().max_rect(tabs));
            // Add, at their end, adds effects.
            Self::requesting_new_content(app, frame, |app| {
                Self::show_mobile_context_tabs(&mut tabs_ui, app);
            });
            // After the tabs: their scroll row fills its frame with the bar's
            // colour, which would cover the divider everywhere but above Add.
            Self::paint_bar_divider(ui, tabs);
        }
        ui.painter()
            .rect_filled(tools, 0.0, ui.visuals().panel_fill);
        Self::paint_bar_divider(ui, tools);
        // Under the tools, which take only clicks: egui gives a drag that
        // begins on one to this.
        let swipe_area = ui.interact(tools, ui.id().with("tool-bar-swipe"), egui::Sense::drag());
        let mut tools_ui = ui.new_child(egui::UiBuilder::new().max_rect(tools));
        Self::show_mobile_primary_tabs(&mut tools_ui, app);
        let allowed = ui.input(|input| input.multi_touch().is_none());
        swipe::follow(
            ui,
            &swipe_area,
            allowed,
            SwipeRule::Pager {
                width: tools.width(),
            },
        )
    }

    fn paint_bar_divider(ui: &Ui, bar: Rect) {
        let stroke = egui::Stroke::new(1.0, moduwu_design::divider_color(ui.visuals()));
        ui.painter().hline(bar.x_range(), bar.top(), stroke);
    }

    /// The editing tools ([`SidebarTab::EDITING_TOOLS`]) across the bar.
    fn show_mobile_primary_tabs(ui: &mut Ui, app: &mut CalibRawApp) {
        let show_labels = app.preferences.show_develop_navigation_labels;
        let rect = ui.max_rect().shrink2(egui::vec2(0.0, BAR_PADDING));
        anchors::mark(ui, Anchor::ToolNavigation, rect);
        let widths = Self::tool_tab_widths(ui, rect.width(), show_labels);
        let mut left = rect.left();
        for (index, tab) in SidebarTab::EDITING_TOOLS.into_iter().enumerate() {
            let item = Rect::from_min_size(
                egui::pos2(left, rect.top()),
                egui::vec2(widths[index], rect.height()),
            );
            left = item.right();
            let mut item_ui = ui.new_child(egui::UiBuilder::new().max_rect(item).id_salt(index));
            if tool_tab(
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

    /// How `width` divides among the editing tools: evenly, except that a
    /// tool whose label needs more takes it from the others, as far as they
    /// can spare it.
    fn tool_tab_widths(
        ui: &Ui,
        width: f32,
        show_labels: bool,
    ) -> [f32; SidebarTab::EDITING_TOOLS.len()] {
        let count = SidebarTab::EDITING_TOOLS.len();
        let even = width / count as f32;
        if !show_labels {
            return [even; SidebarTab::EDITING_TOOLS.len()];
        }
        let needed = SidebarTab::EDITING_TOOLS.map(|tab| tool_tab_width(ui, tab.short_label()));
        let wide = |needed: &f32| *needed > even;
        let taken: f32 = needed.iter().copied().filter(wide).sum();
        let others = needed.iter().filter(|needed| !wide(needed)).count();
        let share = (width - taken) / others.max(1) as f32;
        if needed.iter().any(|needed| !wide(needed) && *needed > share) || share <= 0.0 {
            return [even; SidebarTab::EDITING_TOOLS.len()];
        }
        needed.map(|needed| if wide(&needed) { needed } else { share })
    }

    /// The tabs of Edit or Masks: a scrolling row of the tool's sections
    /// and added effects as sideways chips, each as wide as its label, and
    /// Add pinned at its end, which opens the effect picker and reveals the
    /// tab of the effect it adds.
    fn show_mobile_context_tabs(ui: &mut Ui, app: &mut CalibRawApp) {
        if app.develop_ui.mask_effect_mask != app.masks.stack.selected_mask {
            app.develop_ui.mask_effect_mask = app.masks.stack.selected_mask;
            app.develop_ui.mask_effect_component = None;
        }
        let rect = ui.max_rect();
        let mut added = None;
        let mut tabs_right = rect.right();
        if Self::shows_context_add_tab(app) {
            let label = app
                .preferences
                .show_develop_navigation_labels
                .then(|| tr("Add"));
            let width = moduwu_design::rail_chip_width(ui, label) + 2.0 * CONTEXT_TAB_GAP;
            let add = Rect::from_min_max(egui::pos2(rect.right() - width, rect.top()), rect.max);
            let mut add_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(add.shrink2(egui::vec2(CONTEXT_TAB_GAP, 0.0)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            added = Self::show_context_add_tab(&mut add_ui, app);
            if added.is_some() {
                Self::note_effect_added(ui.ctx());
            }
            if app.ui.sidebar_tab == SidebarTab::Adjustments {
                anchors::mark(ui, Anchor::AddEffect, add);
            }
            let stroke = egui::Stroke::new(1.0, moduwu_design::divider_color(ui.visuals()));
            let divider = egui::Rangef::new(add.top(), add.bottom()).shrink(add.height() * 0.25);
            ui.painter().vline(add.left(), divider, stroke);
            tabs_right = add.left() - 1.0;
        }
        let tabs = Rect::from_min_max(rect.min, egui::pos2(tabs_right, rect.bottom()));
        if app.ui.sidebar_tab == SidebarTab::Adjustments {
            anchors::mark(ui, Anchor::Adjustments, tabs);
        }
        let mut tabs_ui = ui.new_child(egui::UiBuilder::new().max_rect(tabs));
        Self::show_context_tab_row(&mut tabs_ui, app, added);
    }

    /// Notes that an effect was added or took another's place: in Portrait
    /// its controls start at the top, not where those of the same effect
    /// were left before, on this or another photo or mask.
    pub(in crate::ui::sidebar) fn note_effect_added(ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new(EFFECT_ADDED), true));
    }

    /// Whether [`Self::note_effect_added`] was called since the last call.
    pub(super) fn take_effect_added(ctx: &egui::Context) -> bool {
        ctx.data_mut(|data| data.remove_temp::<bool>(egui::Id::new(EFFECT_ADDED)))
            .is_some()
    }

    /// The scrolling row of context tabs across `ui`, revealing the tab of
    /// the effect just `added`. It sits in a frame filled with the bar's
    /// colour, which the scroll fade dims into; the fade also shows that
    /// more tabs follow.
    fn show_context_tab_row(ui: &mut Ui, app: &mut CalibRawApp, added: Option<MaskEffect>) {
        let width = ui.available_width().max(1.0);
        egui::Frame::new()
            .fill(ui.visuals().panel_fill)
            .show(ui, |ui| {
                ui.set_width(width);
                egui::ScrollArea::horizontal()
                    .id_salt("develop-portrait-context-tabs")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show_faded(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = CONTEXT_TAB_GAP;
                            ui.add_space(CONTEXT_TAB_GAP);
                            Self::show_mobile_context_tab_items(ui, app, added);
                            ui.add_space(CONTEXT_TAB_GAP);
                        });
                    });
            });
    }

    /// A context tab: `icon` before `label`, which the saved preference may
    /// hide, named `label` for assistive technology.
    fn context_tab<'a>(
        ui: &mut Ui,
        icon: impl Into<moduwu_design::Glyph<'a>>,
        label: &str,
        show_label: bool,
        selected: bool,
    ) -> egui::Response {
        moduwu_design::rail_chip(ui, icon, show_label.then_some(label), label, selected)
    }

    /// Whether the open photo comes from a sensor without colour filters.
    fn monochrome_sensor_open(app: &CalibRawApp) -> bool {
        app.develop
            .loaded_raw
            .as_deref()
            .is_some_and(crate::pipeline::LoadedRaw::is_monochrome_sensor)
    }

    fn show_mobile_context_tab_items(
        ui: &mut Ui,
        app: &mut CalibRawApp,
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
                // A sensor without colour filters has no colours to mix or calibrate.
                let colour_sensor = !Self::monochrome_sensor_open(app);
                let sections: Vec<_> = app
                    .preferences
                    .develop_card_order
                    .cards()
                    .iter()
                    .filter_map(|card| AdjustmentSection::of_card(*card))
                    .filter(|section| *section != AdjustmentSection::Lut || lut_shown)
                    .filter(|section| {
                        colour_sensor
                            || !matches!(
                                section,
                                AdjustmentSection::ColorMixer | AdjustmentSection::Calibration
                            )
                    })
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
                    if Self::context_tab(ui, icon, label, show_labels, selected).clicked() {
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
                let monochrome_sensor = Self::monochrome_sensor_open(app);
                let adjustment_mask = app
                    .masks
                    .stack
                    .selected_mask()
                    .is_none_or(|mask| mask.effect.uses_adjustments());
                let sections: [(MaskSection, moduwu_design::Glyph<'_>, &str); 8] = [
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
                        MaskSection::Detail,
                        moduwu_design::Icon::Aperture.into(),
                        tr("Detail"),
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
                    if section == MaskSection::ColorMixer && monochrome_sensor {
                        continue;
                    }
                    let selected = app.develop_ui.mask_section == section
                        && (section != MaskSection::Effects
                            || app.develop_ui.mask_effect_component.is_none());
                    if Self::context_tab(ui, icon, label, show_labels, selected).clicked() {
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
            | SidebarTab::Info
            | SidebarTab::History => {}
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
            | SidebarTab::Info
            | SidebarTab::History => false,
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
            | SidebarTab::Info
            | SidebarTab::History => None,
        }
    }

    /// A tab per effect in `components`, selecting it into `selection`. The
    /// tab of the effect just `added` scrolls into view.
    fn show_mobile_effect_tabs(
        ui: &mut Ui,
        components: &[crate::pipeline::EffectComponent],
        selection: &mut Option<MaskEffect>,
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
                moduwu_design::rail_chip(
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
        crate::ui::keyboard_focus::ui_region(ui, crate::ui::keyboard_focus::FocusRegion::ToolRail);
        ui.set_width(Self::ANDROID_LANDSCAPE_TOOL_RAIL_WIDTH);
        ui.spacing_mut().item_spacing.y = 0.0;
        let show_labels = app.preferences.show_develop_navigation_labels;
        ui.add_space(BAR_PADDING);
        let top = ui.cursor().top();
        for tab in SidebarTab::EDITING_TOOLS {
            if tool_tab(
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
        anchors::mark_block(ui, Anchor::ToolNavigation, top);
    }
}
