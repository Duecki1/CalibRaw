use super::quick_controls::{QuickControl, QuickValue};
use super::*;
use crate::app::{
    AreaTool, MaskPropertiesControls, MaskPropertyAction, PeopleChoices, PersonThumbnail, RefineRow,
};
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::PersonPart;
use crate::ui::components::adjustment_slider::fraction_percent_slider;
use crate::ui::components::area_tool_picker::area_tool_picker;
use crate::ui::components::luminance_range_slider::{luminance_range_slider, LuminanceRange};
use std::collections::BTreeSet;

/// Edge of a person's chip in the properties panel, in points.
const PERSON_CHIP_SIZE: f32 = 44.0;

/// What was clicked in a section heading ([`Sidebar::mask_section_heading`]).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct HeadingClicks {
    pub(super) eye: bool,
    pub(super) invert: bool,
}

impl Sidebar {
    /// Reset the group's switches and opacity; its card's switch is a
    /// property action (`SetGroupEnabled`). Returns whether anything reset.
    pub(in crate::ui::sidebar) fn reset_mask_group(
        mask: &mut LocalMask,
        action: super::super::adjustment_cards::CardAction,
    ) -> bool {
        use super::super::adjustment_cards::CardAction;
        match action {
            CardAction::None | CardAction::Toggle => false,
            CardAction::Reset => {
                mask.enabled = true;
                mask.invert = false;
                mask.opacity = 1.0;
                true
            }
        }
    }

    /// Reset a sub-mask's switches, opacity and property controls, keeping
    /// its selection itself. Returns whether anything reset.
    pub(in crate::ui::sidebar) fn reset_submask(
        mask: &mut LocalMask,
        component_index: usize,
        action: super::super::adjustment_cards::CardAction,
    ) -> bool {
        use super::super::adjustment_cards::CardAction;
        match action {
            // The switch is a property action (`SetComponentEnabled`).
            CardAction::None | CardAction::Toggle => return false,
            CardAction::Reset => {
                if let Some(component) = mask.components.get_mut(component_index) {
                    component.enabled = true;
                    component.invert = false;
                    component.opacity = 1.0;
                    // Reset the property controls while retaining the selection itself.
                    let defaults = MaskGeometry::for_kind(component.kind);
                    let previous = std::mem::replace(&mut component.geometry, defaults);
                    match (&mut component.geometry, previous) {
                        (
                            MaskGeometry::Brush {
                                dabs,
                                stroke_starts,
                                ..
                            },
                            MaskGeometry::Brush {
                                dabs: saved,
                                stroke_starts: starts,
                                ..
                            },
                        ) => {
                            *dabs = saved;
                            *stroke_starts = starts;
                        }
                        (
                            MaskGeometry::Radial {
                                center,
                                radius,
                                rotation,
                                initialized,
                                ..
                            },
                            MaskGeometry::Radial {
                                center: c,
                                radius: r,
                                rotation: angle,
                                initialized: ready,
                                ..
                            },
                        ) => {
                            *center = c;
                            *radius = r;
                            *rotation = angle;
                            *initialized = ready;
                        }
                        (
                            MaskGeometry::Linear {
                                start,
                                end,
                                initialized,
                                ..
                            },
                            MaskGeometry::Linear {
                                start: a,
                                end: b,
                                initialized: ready,
                                ..
                            },
                        ) => {
                            *start = a;
                            *end = b;
                            *initialized = ready;
                        }
                        (
                            MaskGeometry::Path { points, .. },
                            MaskGeometry::Path { points: saved, .. },
                        ) => {
                            *points = saved;
                        }
                        (MaskGeometry::Ai { mask, .. }, MaskGeometry::Ai { mask: saved, .. }) => {
                            *mask = saved
                        }
                        (
                            MaskGeometry::DepthRange { depth, source, .. },
                            MaskGeometry::DepthRange {
                                depth: saved,
                                source: saved_source,
                                ..
                            },
                        ) => {
                            *depth = saved;
                            *source = saved_source;
                        }
                        (
                            MaskGeometry::Object { mask, strokes, .. },
                            MaskGeometry::Object {
                                mask: saved,
                                strokes: saved_strokes,
                                ..
                            },
                        ) => {
                            *mask = saved;
                            *strokes = saved_strokes;
                        }
                        (
                            MaskGeometry::Person {
                                anchors,
                                parts,
                                mask,
                                ..
                            },
                            MaskGeometry::Person {
                                anchors: people,
                                parts: saved_parts,
                                mask: saved,
                                ..
                            },
                        ) => {
                            *anchors = people;
                            *parts = saved_parts;
                            *mask = saved;
                        }
                        (
                            MaskGeometry::LuminanceRange { source, .. },
                            MaskGeometry::LuminanceRange { source: saved, .. },
                        ) => *source = saved,
                        (
                            MaskGeometry::ColorRange {
                                source,
                                sample,
                                sampled,
                                ..
                            },
                            MaskGeometry::ColorRange {
                                source: saved,
                                sample: color,
                                sampled: ready,
                                ..
                            },
                        ) => {
                            *source = saved;
                            *sample = color;
                            *sampled = ready;
                        }
                        _ => {}
                    }
                }
            }
        }
        true
    }

    /// The cards of `components`. Draw them below every other card, so effects
    /// added from the Effects card ([`mask_effects::add_effect_controls`]) or
    /// the pinned Add effect button join them there. Returns whether a
    /// setting changed; a Text or Image card's request goes to `graphics`.
    pub(in crate::ui::sidebar) fn show_effect_components(
        ui: &mut Ui,
        components: &mut Vec<crate::pipeline::EffectComponent>,
        list: crate::app::EffectList,
        instances: &mut crate::app::SelectedInstances,
        graphics: &mut Option<crate::app::EffectGraphicRequest>,
    ) -> bool {
        let mut changed = false;
        let mut remove = None;
        let room = Self::effect_list_has_room(components);
        let mut styles: Vec<_> = components
            .iter()
            .map(|component| mask_effects::StyleChoice::of(component, components))
            .collect();
        for ((index, component), style) in components.iter_mut().enumerate().zip(&mut styles) {
            ui.push_id((list, component.effect), |ui| {
                let mut remove_component = false;
                let mut request = None;
                changed |= Self::show_effect_component_settings(
                    ui,
                    component,
                    &mut remove_component,
                    mask_effects::InstanceSelection {
                        selected: instances.entry(list, component.effect),
                        room,
                    },
                    style.as_mut(),
                    &mut request,
                );
                if let Some((instance, request)) = request {
                    *graphics = Some(crate::app::EffectGraphicRequest {
                        list,
                        instance,
                        request,
                    });
                }
                if remove_component {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            components.remove(index);
            changed = true;
        }
        changed
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn show_selected_effect_component(
        ui: &mut Ui,
        components: &mut Vec<crate::pipeline::EffectComponent>,
        list: crate::app::EffectList,
        instances: &mut crate::app::SelectedInstances,
        selection: &mut Option<MaskEffect>,
        graphics: &mut Option<crate::app::EffectGraphicRequest>,
    ) -> bool {
        let Some(effect) = *selection else {
            return false;
        };
        let Some(index) = components
            .iter()
            .position(|component| component.effect == effect)
        else {
            *selection = None;
            return false;
        };
        let mut remove = false;
        let room = Self::effect_list_has_room(components);
        let mut style = mask_effects::StyleChoice::of(&components[index], components);
        crate::ui::sheet_reveal::count_sliders(ui);
        let mut request = None;
        let changed = ui
            .push_id((list, effect), |ui| {
                Self::show_effect_component_settings(
                    ui,
                    &mut components[index],
                    &mut remove,
                    mask_effects::InstanceSelection {
                        selected: instances.entry(list, effect),
                        room,
                    },
                    style.as_mut(),
                    &mut request,
                )
            })
            .inner;
        if let Some((instance, request)) = request {
            *graphics = Some(crate::app::EffectGraphicRequest {
                list,
                instance,
                request,
            });
        }
        crate::ui::sheet_reveal::end_count(ui, ui.min_rect().bottom());
        if remove {
            components.remove(index);
            *selection = None;
        } else {
            // A new style is another effect, whose tab shows it.
            *selection = Some(components[index].effect);
        }
        changed || remove
    }

    /// Whether an effect list has a place for one more effect or instance
    /// ([`crate::pipeline::effect_places`]).
    fn effect_list_has_room(components: &[crate::pipeline::EffectComponent]) -> bool {
        crate::pipeline::effect_places(components) < crate::pipeline::MAX_EFFECT_COMPONENTS
    }

    /// `instances` is the light or source the card shows, for effects with
    /// several, and `style` its Style control, for effects with kin. A
    /// picked style replaces the effect, keeping the values it shares. A
    /// Text or Image card's request for an instance goes to `request`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn show_effect_component_settings(
        ui: &mut Ui,
        component: &mut crate::pipeline::EffectComponent,
        remove: &mut bool,
        instances: mask_effects::InstanceSelection<'_>,
        mut style: Option<&mut mask_effects::StyleChoice>,
        request: &mut Option<(usize, crate::app::GraphicRequest)>,
    ) -> bool {
        // Effects with instances, a range track or a conditional control
        // draw their own card; every other effect's card is drawn from its
        // controls.
        let changed = match component.effect {
            MaskEffect::RadialBlur => mask_effects::radial_blur::show(
                ui,
                &mut component.settings.radial_blur,
                &mut component.enabled,
                remove,
                style.as_deref_mut(),
            ),
            MaskEffect::Defocus => mask_effects::lens_blur::show(
                ui,
                &mut component.settings.defocus,
                &mut component.enabled,
                remove,
                style.as_deref_mut(),
            ),
            MaskEffect::TiltShift => mask_effects::tilt_shift::show(
                ui,
                &mut component.settings.tilt_shift,
                &mut component.enabled,
                remove,
                style.as_deref_mut(),
            ),
            MaskEffect::LightShafts => mask_effects::light_shafts::show(
                ui,
                &mut component.settings.light_shafts,
                &mut component.enabled,
                remove,
                instances,
                style.as_deref_mut(),
            ),
            MaskEffect::Relight => mask_effects::relight::show(
                ui,
                &mut component.settings.relight,
                &mut component.enabled,
                remove,
                instances,
            ),
            MaskEffect::Fog => mask_effects::fog::show(
                ui,
                &mut component.settings.fog,
                &mut component.enabled,
                remove,
                style.as_deref_mut(),
            ),
            MaskEffect::StyledGlow => mask_effects::glow::show(
                ui,
                &mut component.settings.styled_glow,
                &mut component.enabled,
                remove,
                style.as_deref_mut(),
            ),
            effect if effect.is_legacy() => mask_effects::legacy::show(
                ui,
                effect,
                &mut component.enabled,
                remove,
                style.as_deref_mut(),
            ),
            MaskEffect::Vignette => mask_effects::vignette::show(
                ui,
                &mut component.settings.vignette,
                &mut component.enabled,
                remove,
            ),
            MaskEffect::Text => mask_effects::text::show(
                ui,
                &mut component.settings.text,
                &mut component.enabled,
                remove,
                instances,
                request,
            ),
            MaskEffect::Image => mask_effects::image::show(
                ui,
                &mut component.settings.image,
                &mut component.enabled,
                remove,
                instances,
                request,
            ),
            effect => mask_effects::generated_card(
                ui,
                effect,
                &mut component.settings,
                &mut component.enabled,
                remove,
                style.as_deref_mut(),
            ),
        };
        match style.and_then(|style| style.picked) {
            Some(picked) => {
                component.set_style(picked);
                mask_effects::reveal_effect_card(ui.ctx(), component.effect);
                true
            }
            None => changed,
        }
    }

    pub(in crate::ui::sidebar) fn apply_mask_geometry_change(
        ui: &Ui,
        app: &mut CalibRawApp,
        mask_index: usize,
        changed: bool,
    ) {
        if changed && ui.input(|input| input.pointer.primary_down()) {
            app.note_mask_geometry_interaction(mask_index);
        } else if changed {
            app.finish_mask_geometry_interaction();
            app.mark_mask_geometry_dirty(mask_index);
        } else if !ui.input(|input| input.pointer.primary_down()) {
            app.finish_mask_geometry_interaction();
        }
    }

    fn mask_grow_slider(ui: &mut Ui, grow: &mut f32) -> bool {
        fraction_percent_slider(ui, tr("Grow"), "Grow", grow, -1.0..=1.0, 0.0)
    }

    fn mask_feather_slider(
        ui: &mut Ui,
        label: &str,
        feather: &mut f32,
        range: std::ops::RangeInclusive<f32>,
        reset: f32,
    ) -> bool {
        fraction_percent_slider(ui, label, label, feather, range, reset)
    }

    /// The heading of the panel's component or mask section, scoped by
    /// `id_salt`: its `name`, truncated before the controls, with `hint` as
    /// its tooltip, then its Invert toggle, on while `inverted`, its ⋯
    /// `menu` and enable eye at the row's end. Invert is out of use while
    /// the component or mask is not `enabled`.
    pub(super) fn mask_section_heading(
        ui: &mut Ui,
        id_salt: &str,
        name: &str,
        hint: Option<&str>,
        enabled: bool,
        inverted: bool,
        menu: impl FnOnce(&mut Ui),
    ) -> HeadingClicks {
        ui.push_id(id_salt, |ui| {
            ui.horizontal(|ui| {
                let metrics = moduwu_design::Metrics::of(ui.ctx());
                let height = moduwu_design::section_header_height(metrics);
                let row = egui::vec2(ui.available_width().max(1.0), height);
                let mut clicks = HeadingClicks::default();
                ui.allocate_ui_with_layout(
                    row,
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        let edge = metrics.toolbar_icon_edge;
                        let eye = super::list::eye_button(
                            ui,
                            name,
                            enabled,
                            egui::Vec2::splat(edge),
                            edge,
                        );
                        clicks.eye = eye.clicked();
                        moduwu_design::section_menu_button(
                            ui,
                            moduwu_design::Icon::More,
                            tr("More actions"),
                            menu,
                        );
                        clicks.invert = ui
                            .add_enabled_ui(enabled, |ui| {
                                moduwu_design::ghost_icon_toggle_button(
                                    ui,
                                    egui_phosphor::bold::CIRCLE_HALF,
                                    inverted,
                                    egui::Vec2::splat(edge),
                                    tr("Invert"),
                                )
                            })
                            .inner
                            .clicked();
                        // The name goes after the controls, so it truncates
                        // in the room they leave.
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let title = moduwu_design::section_title(ui, name);
                            if let Some(hint) = hint {
                                title.on_hover_text(hint);
                            }
                        });
                    },
                );
                clicks
            })
            .inner
        })
        .inner
    }

    /// The mask's own control under its heading: its opacity. Returns the
    /// edits in the order they apply.
    pub(super) fn show_mask_group_properties(
        ui: &mut Ui,
        mask: &LocalMask,
    ) -> Vec<MaskPropertyAction> {
        let mut actions = Vec::new();
        let mut opacity = mask.opacity;
        if fraction_percent_slider(
            ui,
            tr("Opacity"),
            "Mask opacity",
            &mut opacity,
            0.0..=1.0,
            1.0,
        ) {
            actions.push(MaskPropertyAction::SetOpacity(opacity));
        }
        actions
    }

    /// The selected component's controls under its heading: how it
    /// combines and opacity, then its kind's properties except
    /// those `on_photo` shows. Returns the edits, in the order they apply;
    /// `controls` is the tool state at the start of the frame.
    pub(super) fn show_submask_properties(
        ui: &mut Ui,
        mask: &LocalMask,
        component_index: usize,
        controls: &MaskPropertiesControls,
        people: &PeopleChoices,
        refine_rows: &[RefineRow],
        on_photo: &[QuickControl],
    ) -> Vec<MaskPropertyAction> {
        let mut edits = PropertyEdits {
            actions: Vec::new(),
            controls: *controls,
            on_photo,
        };
        let Some(component) = mask.components.get(component_index) else {
            return edits.actions;
        };

        ui.scope(|ui| {
            Self::component_controls(ui, component, component_index, &mut edits);
            let is_sky = component.kind == MaskKind::Sky;
            match &component.geometry {
                MaskGeometry::Fullscreen => {}
                MaskGeometry::Brush { .. } => {
                    Self::brush_properties(ui, &component.geometry, &mut edits);
                }
                MaskGeometry::Radial { feather, .. } => {
                    edits.feather(Self::mask_feather_edit(
                        ui,
                        tr("Feather"),
                        *feather,
                        0.0..=1.0,
                        0.55,
                    ));
                }
                MaskGeometry::Linear { feather, .. } => {
                    edits.feather(Self::mask_feather_edit(
                        ui,
                        tr("Feather"),
                        *feather,
                        0.02..=1.0,
                        1.0,
                    ));
                }
                MaskGeometry::Path {
                    points,
                    grow,
                    feather,
                } => Self::path_properties(ui, points.len(), *grow, *feather, &mut edits),
                MaskGeometry::Ai {
                    mask: generated_mask,
                    grow,
                    feather,
                } => {
                    if !is_sky {
                        Self::subject_refinement_controls(ui, &mut edits, refine_rows);
                    }
                    if generated_mask.is_none() && edits.controls.generation_idle {
                        Self::generate_mask_row(ui, is_sky, &mut edits);
                    }
                    edits.grow(Self::mask_grow_edit(ui, *grow));
                    edits.feather(Self::mask_feather_edit(
                        ui,
                        tr("Feather"),
                        *feather,
                        0.0..=1.0,
                        0.0,
                    ));
                }
                MaskGeometry::Object { .. } => {
                    Self::object_properties(ui, &component.geometry, &mut edits);
                }
                MaskGeometry::LuminanceRange {
                    low,
                    high,
                    grow,
                    feather,
                    high_feather,
                    ..
                } => Self::luminance_range_properties(
                    ui,
                    LuminanceRange {
                        low: *low,
                        high: *high,
                        low_feather: *feather,
                        high_feather: high_feather.unwrap_or(*feather),
                    },
                    *grow,
                    &mut edits,
                ),
                MaskGeometry::ColorRange {
                    tolerance,
                    grow,
                    sampled,
                    ..
                } => Self::color_range_properties(ui, *sampled, *tolerance, *grow, &mut edits),
                MaskGeometry::DepthRange { depth, range, .. } => {
                    Self::depth_range_properties(ui, depth.is_some(), *range, &mut edits);
                }
                MaskGeometry::Person { grow, feather, .. } => {
                    Self::person_properties(ui, people, *grow, *feather, &mut edits);
                }
                MaskGeometry::Placeholder => {
                    ui.label(tr("This mask has no shape data."));
                }
            }
        });

        edits.actions
    }

    /// The component's own controls: how it combines with the components
    /// above it (all but the first, which they combine with), Invert, then
    /// its opacity.
    fn component_controls(
        ui: &mut Ui,
        component: &MaskComponent,
        component_index: usize,
        edits: &mut PropertyEdits,
    ) {
        if component_index > 0 {
            let mut combine = component.combine;
            let options = [
                MaskCombineMode::Add,
                MaskCombineMode::Subtract,
                MaskCombineMode::Intersect,
            ]
            .map(|mode| (mode, tr(mode.label())));
            let width = ui.available_width();
            if moduwu_design::segmented_control(ui, &mut combine, &options, width).changed() {
                edits.push(MaskPropertyAction::SetCombine(combine));
            }
        }
        let mut opacity = component.opacity;
        if fraction_percent_slider(
            ui,
            tr("Opacity"),
            "Sub-mask opacity",
            &mut opacity,
            0.0..=1.0,
            1.0,
        ) {
            edits.push(MaskPropertyAction::SetComponentOpacity(opacity));
        }
    }

    fn brush_properties(ui: &mut Ui, geometry: &MaskGeometry, edits: &mut PropertyEdits) {
        let MaskGeometry::Brush {
            size,
            feather,
            opacity_enabled,
            opacity,
            overlap_enabled,
            ..
        } = geometry
        else {
            return;
        };
        if edits.in_panel(QuickControl::BrushMode) {
            Self::brush_mode_selector(ui, edits, tr("Brush"), tr("Eraser"));
        }
        edits.value_slider(ui, QuickValue::BrushSize, *size);
        edits.value_slider(ui, QuickValue::BrushFeather, *feather);
        // Switching stroke opacity on shows its slider in the same frame.
        let mut opacity_enabled = *opacity_enabled;
        if moduwu_design::toggle_with_help(
            ui,
            &mut opacity_enabled,
            tr("Stroke opacity"),
            tr("Use the opacity setting for newly drawn brush and eraser strokes. Disabled strokes always use 100% opacity."),
        )
        .changed()
        {
            edits.push(MaskPropertyAction::ToggleBrushOpacity);
        }
        if opacity_enabled {
            let mut opacity = *opacity;
            if fraction_percent_slider(
                ui,
                tr("Stroke opacity"),
                "Stroke opacity",
                &mut opacity,
                0.0..=1.0,
                1.0,
            ) {
                edits.push(MaskPropertyAction::SetBrushStrokeOpacity(opacity));
                crate::app::canvas_gesture::claim_brush_ring(ui.ctx());
            }
        }
        let mut overlap = *overlap_enabled;
        if moduwu_design::toggle_with_help(
            ui,
            &mut overlap,
            tr("Overlapping"),
            tr("Allow separate brush strokes to build opacity where they overlap. For example, 10% over 10% produces about 19% coverage."),
        )
        .changed()
        {
            edits.push(MaskPropertyAction::ToggleBrushOverlap);
        }
        if moduwu_design::ghost_icon_button(
            ui,
            egui_phosphor::bold::ERASER,
            moduwu_design::toolbar_icon_size(),
            tr("Clear brush strokes"),
        )
        .clicked()
        {
            edits.push(MaskPropertyAction::ClearBrushStrokes);
        }
    }

    fn path_properties(
        ui: &mut Ui,
        point_count: usize,
        grow: f32,
        feather: f32,
        edits: &mut PropertyEdits,
    ) {
        // How to draw the path is the photo's status chip.
        edits.grow(Self::mask_grow_edit(ui, grow));
        edits.feather(Self::mask_feather_edit(
            ui,
            tr("Feather"),
            feather,
            0.0..=1.0,
            0.0,
        ));
        // The count below reflects this frame's edits.
        let mut point_count = point_count;
        // Icon buttons named by their tooltips, as the object component's.
        ui.horizontal_wrapped(|ui| {
            let size = moduwu_design::toolbar_icon_size();
            if moduwu_design::ghost_icon_button(
                ui,
                egui_phosphor::bold::LINE_SEGMENTS,
                size,
                tr("Convert all path points to straight corners"),
            )
            .clicked()
            {
                edits.push(MaskPropertyAction::StraightenPath);
            }
            if moduwu_design::ghost_icon_button(
                ui,
                moduwu_design::Icon::Undo,
                size,
                tr("Remove the last path point"),
            )
            .clicked()
            {
                edits.push(MaskPropertyAction::RemoveLastPathPoint);
                point_count = point_count.saturating_sub(1);
            }
            if moduwu_design::ghost_icon_button(
                ui,
                moduwu_design::Icon::Close,
                size,
                tr("Clear path"),
            )
            .clicked()
                && point_count > 0
            {
                edits.push(MaskPropertyAction::ClearPath);
                point_count = 0;
            }
        });
        ui.small(tr_fmt("{count} point(s)", &[("count", &point_count)]));
    }

    fn object_properties(ui: &mut Ui, geometry: &MaskGeometry, edits: &mut PropertyEdits) {
        let MaskGeometry::Object {
            mask: generated_mask,
            grow,
            feather,
            brush_size,
            edge_refine,
            strokes,
        } = geometry
        else {
            return;
        };
        edits.set_brush_mode(BrushMode::Paint);
        ui.label(if generated_mask.is_some() {
            tr("Draw again on the image to replace this object selection from scratch.")
        } else {
            tr("Paint through the middle of the object part you want to select.")
        });
        if edits.in_panel(QuickControl::Value(QuickValue::ObjectBrushSize)) {
            ui.strong(tr("Selection brush"));
            edits.value_slider(ui, QuickValue::ObjectBrushSize, *brush_size);
            ui.add_space(moduwu_design::SPACE_XS);
        }
        edits.grow(Self::mask_grow_edit(ui, *grow));
        edits.feather(Self::mask_feather_edit(
            ui,
            tr("Mask feather"),
            *feather,
            0.0..=1.0,
            0.0,
        ));
        let mut edge_refine = *edge_refine;
        if fraction_percent_slider(
            ui,
            tr("Edge refine"),
            "Edge refine",
            &mut edge_refine,
            0.0..=1.0,
            0.55,
        ) {
            edits.push(MaskPropertyAction::SetEdgeRefine(edge_refine));
            if !strokes.is_empty() {
                edits.push(MaskPropertyAction::RequestObject);
            }
        }
        // The count below reflects a clear in this frame.
        let mut stroke_count = strokes.len();
        ui.horizontal_wrapped(|ui| {
            if moduwu_design::ghost_icon_button(
                ui,
                egui_phosphor::bold::ARROWS_CLOCKWISE,
                moduwu_design::toolbar_icon_size(),
                tr("Recalculate object selection"),
            )
            .clicked()
            {
                edits.push(MaskPropertyAction::RequestObject);
            }
            if moduwu_design::ghost_icon_button(
                ui,
                moduwu_design::Icon::Close,
                moduwu_design::toolbar_icon_size(),
                tr("Clear object selection"),
            )
            .clicked()
            {
                edits.push(MaskPropertyAction::ClearObjectSelection);
                stroke_count = 0;
            }
        });
        ui.small(tr_fmt(
            "{count} selection stroke(s)",
            &[("count", &stroke_count)],
        ));
    }

    fn luminance_range_properties(
        ui: &mut Ui,
        range: LuminanceRange,
        grow: f32,
        edits: &mut PropertyEdits,
    ) {
        let mut edited = range;
        if luminance_range_slider(ui, &mut edited) {
            if edited.low != range.low {
                edits.push(MaskPropertyAction::SetLuminanceLow(edited.low));
            }
            if edited.high != range.high {
                edits.push(MaskPropertyAction::SetLuminanceHigh(edited.high));
            }
            if edited.low_feather != range.low_feather {
                edits.feather(Some(edited.low_feather));
            }
            if edited.high_feather != range.high_feather {
                edits.push(MaskPropertyAction::SetLuminanceHighFeather(
                    edited.high_feather,
                ));
            }
        }
        edits.grow(Self::mask_grow_edit(ui, grow));
    }

    fn color_range_properties(
        ui: &mut Ui,
        sampled: bool,
        tolerance: f32,
        grow: f32,
        edits: &mut PropertyEdits,
    ) {
        ui.label(if sampled {
            tr("Drag on the image to choose another color.")
        } else {
            tr("Drag on the image to sample a color.")
        });
        edits.value_slider(ui, QuickValue::ColorTolerance, tolerance);
        edits.grow(Self::mask_grow_edit(ui, grow));
    }

    fn depth_range_properties(
        ui: &mut Ui,
        has_depth: bool,
        range: crate::pipeline::DepthRangeSettings,
        edits: &mut PropertyEdits,
    ) {
        ui.weak(tr("Experimental"));
        ui.label(if has_depth {
            tr("Select a range of relative depth, from near (0) to far (1).")
        } else {
            tr("Generate a depth map to select by distance.")
        });
        let label = if has_depth {
            tr("Regenerate depth map")
        } else {
            tr("Generate depth map")
        };
        if moduwu_design::secondary_button(ui, label).clicked() {
            edits.push(MaskPropertyAction::RequestGeneration);
        }
        let mut range = range;
        if crate::ui::components::depth_range_slider::depth_range_slider(ui, &mut range) {
            edits.push(MaskPropertyAction::SetDepthRange(range));
        }
    }

    /// A chip per person found when there is a choice, which adds them or
    /// removes them, a switch per part to select and the shape sliders.
    /// Until the people are known, a button finds them.
    fn person_properties(
        ui: &mut Ui,
        people: &PeopleChoices,
        grow: f32,
        feather: f32,
        edits: &mut PropertyEdits,
    ) {
        if !people.analysed {
            let clicked = ui
                .with_layout(
                    egui::Layout::top_down_justified(egui::Align::Center),
                    |ui| moduwu_design::secondary_button(ui, tr("Find people")).clicked(),
                )
                .inner;
            if clicked {
                edits.push(MaskPropertyAction::RequestPeople);
            }
            ui.add_space(moduwu_design::SPACE_XS);
        } else if people.people.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                for (index, person) in people.people.iter().enumerate() {
                    let selected = people.selected.contains(&index);
                    let response = person_chip(ui, person, selected, index);
                    if response.hovered() {
                        edits.push(MaskPropertyAction::HoverPerson(index));
                    }
                    if response.clicked() {
                        edits.push(MaskPropertyAction::TogglePerson(index));
                    }
                }
            });
            ui.add_space(moduwu_design::SPACE_XS);
        }
        // Where the entire person is all a device can select, there is
        // nothing to choose.
        let entire_only = |parts: &BTreeSet<PersonPart>| {
            parts.iter().all(|&part| part == PersonPart::EntirePerson)
        };
        let choosable = !entire_only(&people.parts)
            || people
                .shown
                .as_ref()
                .is_none_or(|shown| !entire_only(shown));
        for part in PersonPart::ALL.into_iter().filter(|_| choosable) {
            let mut selected = people.parts.contains(&part);
            // A selected part stays enabled so it can be removed.
            let shown = selected
                || people
                    .shown
                    .as_ref()
                    .is_none_or(|shown| shown.contains(&part));
            let changed = ui
                .add_enabled(shown, |ui: &mut Ui| {
                    moduwu_design::toggle_row(ui, &mut selected, tr(part.label()))
                })
                .changed();
            if changed {
                edits.push(MaskPropertyAction::TogglePersonPart(part));
            }
        }
        if people.parts.len() > 1
            && moduwu_design::secondary_button(ui, tr("Separate masks"))
                .on_hover_text(tr("Move each part to a mask group of its own"))
                .clicked()
        {
            edits.push(MaskPropertyAction::SeparatePersonParts);
        }
        ui.add_space(moduwu_design::SPACE_XS);
        edits.grow(Self::mask_grow_edit(ui, grow));
        edits.feather(Self::mask_feather_edit(
            ui,
            tr("Feather"),
            feather,
            0.0..=1.0,
            0.0,
        ));
    }

    fn mask_grow_edit(ui: &mut Ui, grow: f32) -> Option<f32> {
        let mut grow = grow;
        Self::mask_grow_slider(ui, &mut grow).then_some(grow)
    }

    fn mask_feather_edit(
        ui: &mut Ui,
        label: &str,
        feather: f32,
        range: std::ops::RangeInclusive<f32>,
        reset: f32,
    ) -> Option<f32> {
        let mut feather = feather;
        Self::mask_feather_slider(ui, label, &mut feather, range, reset).then_some(feather)
    }

    fn brush_mode_selector(
        ui: &mut Ui,
        edits: &mut PropertyEdits,
        paint_label: &str,
        erase_label: &str,
    ) {
        let mut mode = edits.controls.brush_mode;
        if moduwu_design::segmented_control(
            ui,
            &mut mode,
            &[
                (BrushMode::Paint, paint_label),
                (BrushMode::Erase, erase_label),
            ],
            ui.available_width().max(1.0),
        )
        .changed()
        {
            edits.set_brush_mode(mode);
        }
    }

    /// The Refine toggle and, while active, the tools and settings for
    /// editing the boundary shared by Subject and Background masks, and the
    /// areas picked so far.
    fn subject_refinement_controls(ui: &mut Ui, edits: &mut PropertyEdits, areas: &[RefineRow]) {
        let active = edits.controls.refinement_active;
        let toggle_label = if active { tr("Done") } else { tr("Refine") };
        if moduwu_design::toggle_button(ui, toggle_label, active)
            .on_hover_text(tr(
                "Fine-tune the shared Subject / Background boundary with a brush.",
            ))
            .clicked()
        {
            edits.controls.refinement_active = !active;
            edits.push(MaskPropertyAction::SetRefinementActive(!active));
        }
        if !edits.controls.refinement_active {
            return;
        }
        // Reset also clears the refinement strokes, which are not tracked here.
        let state =
            super::super::adjustment_cards::CardState::untracked(edits.controls.refinement_enabled);
        let action = Self::adjustment_card(ui, "Subject refinement", true, false, state, |ui| {
            let tool = edits.controls.refine_tool;
            if let Some(picked) = area_tool_picker(ui, crate::app::AreaOwner::Refine.tools(), tool)
            {
                edits.controls.refine_tool = picked;
                edits.push(MaskPropertyAction::SetRefineTool(picked));
            }
            ui.add_space(moduwu_design::SPACE_SM);
            if edits.in_panel(QuickControl::RefinementMode) {
                Self::brush_mode_selector(ui, edits, tr("Add subject"), tr("Subtract subject"));
            }
            // Size sets the brush and the object prompt; feather and flow
            // only the brush.
            if tool.paints() {
                let size = edits.controls.refinement_size;
                edits.value_slider(ui, QuickValue::RefinementSize, size);
            }
            if tool == AreaTool::Brush {
                let feather = edits.controls.refinement_feather;
                edits.value_slider(ui, QuickValue::RefinementFeather, feather);
                let mut flow = edits.controls.refinement_flow;
                if fraction_percent_slider(
                    ui,
                    tr("Flow / opacity"),
                    "Flow / opacity",
                    &mut flow,
                    0.01..=1.0,
                    1.0,
                ) {
                    edits.set_refinement_flow(flow);
                    crate::app::canvas_gesture::claim_brush_ring(ui.ctx());
                }
            }
            Self::refine_list(ui, edits, areas);
            if moduwu_design::ghost_icon_button(
                ui,
                egui_phosphor::bold::ERASER,
                moduwu_design::toolbar_icon_size(),
                tr("Clear subject refinement"),
            )
            .clicked()
            {
                edits.push(MaskPropertyAction::ClearRefinement);
            }
        });
        match action {
            super::super::adjustment_cards::CardAction::None => {}
            super::super::adjustment_cards::CardAction::Toggle => {
                edits.push(MaskPropertyAction::SetRefinementEnabled(!state.on));
            }
            super::super::adjustment_cards::CardAction::Reset => {
                let defaults = crate::pipeline::SubjectRefinement::default();
                edits.set_refinement_size(defaults.size);
                edits.set_refinement_feather(defaults.feather);
                edits.set_refinement_flow(defaults.flow);
                edits.push(MaskPropertyAction::SetRefinementEnabled(true));
                edits.push(MaskPropertyAction::ClearRefinement);
            }
        }
    }

    /// The refinement's brush runs and areas, newest first: selecting an
    /// area shows its handles, selecting a brush run picks the brush, and
    /// the bin deletes the row.
    fn refine_list(ui: &mut Ui, edits: &mut PropertyEdits, rows: &[RefineRow]) {
        if rows.is_empty() {
            return;
        }
        moduwu_design::section_separator(ui);
        for (index, row) in rows.iter().enumerate().rev() {
            moduwu_design::toolbar_row(ui, |ui| {
                let selected =
                    row.area.is_some() && edits.controls.selected_refine_area == row.area;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if moduwu_design::ghost_icon_button(
                        ui,
                        moduwu_design::Icon::Trash,
                        moduwu_design::toolbar_icon_size(),
                        tr("Delete"),
                    )
                    .clicked()
                    {
                        edits.push(MaskPropertyAction::DeleteRefineItem(index));
                    }
                    let mode = if row.subtracts {
                        tr("Subtract subject")
                    } else {
                        tr("Add subject")
                    };
                    let label = format!("{}  {} · {mode}", row.tool.icon(), row.tool.label());
                    if moduwu_design::navigation_row(ui, label, selected, egui::Sense::click())
                        .clicked()
                    {
                        let area = if selected { None } else { row.area };
                        edits.controls.selected_refine_area = area;
                        edits.push(MaskPropertyAction::SelectRefineArea(area));
                        // An area's handles take the pointer only with its
                        // tool; a brush run picks the brush.
                        if !selected && edits.controls.refine_tool != row.tool {
                            edits.controls.refine_tool = row.tool;
                            edits.push(MaskPropertyAction::SetRefineTool(row.tool));
                        }
                    }
                });
            });
        }
    }

    fn generate_mask_row(ui: &mut Ui, is_sky: bool, edits: &mut PropertyEdits) {
        let (label, model) = if is_sky {
            (tr("Generate sky mask"), edits.controls.sky_model)
        } else {
            (tr("Generate subject mask"), "BiRefNet General-Lite")
        };
        let clicked = ui
            .with_layout(
                egui::Layout::top_down_justified(egui::Align::Center),
                |ui| {
                    moduwu_design::secondary_button(ui, label)
                        .on_hover_text(tr_fmt("Runs {model} locally.", &[("model", &model)]))
                        .clicked()
                },
            )
            .inner;
        if clicked {
            edits.push(MaskPropertyAction::RequestGeneration);
        }
    }
}

/// The panel's edits, plus a draft of the tool state so controls drawn later
/// in the frame show earlier edits.
struct PropertyEdits<'a> {
    actions: Vec<MaskPropertyAction>,
    controls: MaskPropertiesControls,
    /// The controls the photo's quick controls show, which the panel leaves
    /// out.
    on_photo: &'a [QuickControl],
}

impl PropertyEdits<'_> {
    fn in_panel(&self, control: QuickControl) -> bool {
        !self.on_photo.contains(&control)
    }

    /// The slider of `value`, now `current`, unless the photo shows it.
    fn value_slider(&mut self, ui: &mut Ui, value: QuickValue, current: f32) {
        if !self.in_panel(QuickControl::Value(value)) {
            return;
        }
        if let Some(edited) = value.slider(ui, current) {
            match value {
                QuickValue::RefinementSize => self.set_refinement_size(edited),
                QuickValue::RefinementFeather => self.set_refinement_feather(edited),
                _ => self.push(value.action(edited)),
            }
        }
    }

    fn push(&mut self, action: MaskPropertyAction) {
        self.actions.push(action);
    }

    fn feather(&mut self, feather: Option<f32>) {
        if let Some(feather) = feather {
            self.push(MaskPropertyAction::SetFeather(feather));
        }
    }

    fn grow(&mut self, grow: Option<f32>) {
        if let Some(grow) = grow {
            self.push(MaskPropertyAction::SetGrow(grow));
        }
    }

    fn set_brush_mode(&mut self, mode: BrushMode) {
        if self.controls.brush_mode != mode {
            self.controls.brush_mode = mode;
            self.push(MaskPropertyAction::SetBrushMode(mode));
        }
    }

    fn set_refinement_size(&mut self, size: f32) {
        self.controls.refinement_size = size;
        self.push(MaskPropertyAction::SetRefinementSize(size));
    }

    fn set_refinement_feather(&mut self, feather: f32) {
        self.controls.refinement_feather = feather;
        self.push(MaskPropertyAction::SetRefinementFeather(feather));
    }

    fn set_refinement_flow(&mut self, flow: f32) {
        self.controls.refinement_flow = flow;
        self.push(MaskPropertyAction::SetRefinementFlow(flow));
    }
}

/// A person's head as a chip that adds them to the mask or removes them,
/// announced as a "Person n" checkbox. Someone not segmented yet is dimmed:
/// adding them runs the body-part model.
fn person_chip(
    ui: &mut Ui,
    person: &PersonThumbnail,
    selected: bool,
    index: usize,
) -> egui::Response {
    let tint = if person.segmented {
        egui::Color32::WHITE
    } else {
        egui::Color32::WHITE.gamma_multiply(0.45)
    };
    let response = ui.add(
        egui::Button::image(
            egui::Image::new((person.texture, egui::Vec2::splat(PERSON_CHIP_SIZE)))
                .corner_radius(4.0)
                .tint(tint),
        )
        .selected(selected)
        .corner_radius(6.0),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            selected,
            tr_fmt("Person {number}", &[("number", &(index + 1))]),
        )
    });
    response
}
