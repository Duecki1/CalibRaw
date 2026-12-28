use super::adjustments::{
    apply_local_adjustment_response, LocalAdjustmentTabs, LocalAdjustmentTarget, PhotoColors,
};
use super::quick_controls::QuickControl;
use super::*;
use crate::app::{
    apply_mask_property_actions, MaskPropertiesControls, MaskPropertyAction, MaskPropertyChanges,
};
use crate::i18n::tr;

impl Sidebar {
    pub(super) fn drop_placeholder(ui: &mut Ui, size: egui::Vec2) -> egui::Response {
        use eframe::egui::{Align2, FontId, Stroke, StrokeKind};

        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        let red = crate::ui::theme::DROP_TARGET;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 5.0, red.gamma_multiply(0.18));
        painter.rect_stroke(rect, 5.0, Stroke::new(2.0, red), StrokeKind::Inside);
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            tr("Drop"),
            FontId::proportional(9.0),
            red,
        );
        response
    }

    pub(super) fn paint_floating_card(ui: &Ui, drag: &StripDragState, pointer: egui::Pos2) {
        use eframe::egui::{Align2, Color32, FontId, LayerId, Order, Stroke, StrokeKind};

        let card_size = drag.card_size();
        let rect =
            egui::Rect::from_center_size(pointer + egui::vec2(12.0, 12.0), card_size.card_size());
        let painter = ui.ctx().layer_painter(LayerId::new(
            Order::Tooltip,
            egui::Id::new("floating-mask-drag-card"),
        ));
        let visuals = ui.visuals();
        painter.rect_filled(rect, 5.0, visuals.widgets.active.bg_fill);
        painter.rect_stroke(
            rect,
            5.0,
            Stroke::new(2.0, visuals.selection.bg_fill),
            StrokeKind::Inside,
        );

        let image_edge = card_size.image_edge();
        let image_rect = egui::Rect::from_min_size(
            egui::pos2(rect.center().x - image_edge * 0.5, rect.min.y + 5.0),
            egui::vec2(image_edge, image_edge),
        );
        painter.rect_filled(image_rect, 3.0, Color32::BLACK);
        if let Some(texture) = drag.source_texture.as_ref() {
            painter.image(
                texture.id(),
                image_rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                if drag.source_enabled {
                    Color32::WHITE
                } else {
                    Color32::from_white_alpha(80)
                },
            );
        }

        paint_card_badge(&painter, visuals, image_rect, drag.source_badge, card_size);

        let display_label: String = drag
            .source_name
            .chars()
            .take(card_size.max_label_chars())
            .collect();
        painter.text(
            egui::pos2(rect.center().x, rect.bottom() - 9.0),
            Align2::CENTER_CENTER,
            display_label,
            FontId::proportional(card_size.label_font_size()),
            if drag.source_enabled {
                visuals.text_color()
            } else {
                visuals.weak_text_color()
            },
        );
    }

    pub(super) fn show_masks_horizontal_details(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
    ) {
        Self::show_mask_details(ui, app, frame, MaskStripOrientation::Horizontal);
    }

    pub(super) fn show_masks_vertical_details(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
    ) {
        Self::show_mask_details(ui, app, frame, MaskStripOrientation::Vertical);
    }

    /// The panel's two flat sections at its head: the selected component,
    /// then the mask that holds it. Each has a heading with its name, its
    /// eye and its menu, so what the controls below act on is named. A
    /// component or mask that is off greys out its controls; its eye
    /// switches it on. The headings' requests go to `requests`.
    #[allow(clippy::too_many_arguments)]
    fn show_mask_property_cards(
        ui: &mut Ui,
        mask: &mut LocalMask,
        selection: (usize, usize),
        controls: &mut MaskPropertiesControls,
        people: &crate::app::PeopleChoices,
        refine_rows: &[crate::app::RefineRow],
        on_photo: &[QuickControl],
        can_add_group: bool,
        can_export: bool,
        requests: &mut MaskStripRequests,
    ) -> MaskPropertyChanges {
        let (mask_index, component_index) = selection;
        let component_count = mask.components.len();
        let component_on = mask
            .components
            .get(component_index)
            .is_some_and(|component| component.enabled);
        let mut actions = Vec::new();
        moduwu_design::flat_section(ui, |ui| {
            if let Some(component) = mask.components.get(component_index) {
                let menu = SubmaskMenu {
                    mask_index,
                    component_index,
                    can_delete: component_count > 1,
                    can_add_component: component_count < MAX_MASK_COMPONENTS,
                };
                let hint = matches!(&component.geometry, MaskGeometry::Fullscreen)
                    .then(|| tr("Covers the complete image with uniform mask strength."));
                let clicks = Self::mask_section_heading(
                    ui,
                    "component-heading",
                    &component.name,
                    hint,
                    component.enabled,
                    component.invert,
                    |ui| Self::submask_context_menu(ui, component, menu, requests),
                );
                if clicks.invert {
                    actions.push(MaskPropertyAction::ToggleComponentInvert);
                }
                if clicks.eye {
                    requests.edits.push(MaskStripEdit::SetComponentEnabled {
                        mask_index,
                        component_index,
                        enabled: !component.enabled,
                    });
                }
            }
            let submask_actions = ui
                .push_id(selection, |ui| {
                    ui.add_enabled_ui(component_on, |ui| {
                        Self::show_submask_properties(
                            ui,
                            mask,
                            component_index,
                            controls,
                            people,
                            refine_rows,
                            on_photo,
                        )
                    })
                    .inner
                })
                .inner;
            // The component's section ends; the mask's begins.
            ui.add_space(crate::ui::layout::panel_padding(ui.ctx()) * 0.5);
            moduwu_design::section_divider(ui);
            let clicks = Self::mask_section_heading(
                ui,
                "mask-heading",
                &mask.name,
                None,
                mask.enabled,
                mask.invert,
                |ui| {
                    Self::mask_group_context_menu(
                        ui,
                        mask,
                        can_add_group,
                        can_export,
                        mask_index,
                        requests,
                    );
                },
            );
            if clicks.invert {
                actions.push(MaskPropertyAction::ToggleMaskInvert);
            }
            if clicks.eye {
                requests.edits.push(MaskStripEdit::SetGroupEnabled {
                    mask_index,
                    enabled: !mask.enabled,
                });
            }
            let group_actions = ui
                .push_id(mask_index, |ui| {
                    ui.add_enabled_ui(mask.enabled, |ui| {
                        Self::show_mask_group_properties(ui, mask)
                    })
                    .inner
                })
                .inner;
            actions.extend(group_actions);
            actions.extend(submask_actions);
            ui.add_space(crate::ui::layout::panel_padding(ui.ctx()) * 0.5);
        });
        apply_mask_property_actions(mask, component_index, controls, actions)
    }

    fn show_mask_details(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        orientation: MaskStripOrientation,
    ) {
        let Some((mask_index, component_index)) = app.masks.stack.ensure_selection() else {
            return;
        };
        if app.develop_ui.mask_point_color_mask != Some(mask_index) {
            let was_visualizing = app.develop_ui.mask_point_color.visualize_range;
            app.develop_ui.mask_point_color = Default::default();
            app.develop_ui.mask_point_color_mask = Some(mask_index);
            if was_visualizing {
                app.refresh_mask_overlay_preview();
            }
        }

        // A sensor without colour filters has no colours to mix: its masks
        // leave out the Color Mixer and Color noise reduction and keep Hue,
        // Vibrance and Saturation disabled.
        let monochrome_sensor = app
            .develop
            .loaded_raw
            .as_deref()
            .is_some_and(crate::pipeline::LoadedRaw::is_monochrome_sensor);
        if monochrome_sensor && app.develop_ui.mask_section == MaskSection::ColorMixer {
            app.develop_ui.mask_section = MaskSection::Color;
            app.cancel_mask_point_color_preview();
        }
        let vertical_section =
            (orientation == MaskStripOrientation::Vertical).then_some(app.develop_ui.mask_section);

        let mut geometry_changed = false;
        let mut adjustments_changed = false;
        let mut outline_changed = false;
        let mut graphic = None;
        let full_image_mask_changed;
        let selected_is_subject = app.masks.stack.masks[mask_index]
            .components
            .get(component_index)
            .is_some_and(|component| {
                matches!(component.kind, MaskKind::Subject | MaskKind::Background)
            });
        let refinement = &app.masks.stack.subject_refinement;
        let mut controls = MaskPropertiesControls {
            brush_mode: app.masks.brush_mode,
            generation_idle: app.ai_mask_generation_idle(),
            sky_model: app.ai.sky_mask_quality.model().name,
            refinement_active: app.masks.subject_refinement_active && selected_is_subject,
            refine_tool: app.masks.refine_tool,
            selected_refine_area: app.area_handle_part(crate::app::AreaOwner::Refine),
            delete_refine_item: None,
            refinement_size: refinement.size,
            refinement_feather: refinement.feather,
            refinement_flow: refinement.flow,
            refinement_enabled: refinement.enabled,
            clear_refinement: false,
            request_generation: false,
            request_object: false,
            request_people: false,
            people_edit: None,
            separate_person_parts: false,
            hovered_person: None,
        };
        let people = app.people_choices(mask_index, component_index, frame);
        let refinement = &app.masks.stack.subject_refinement;
        let refine_rows = refinement
            .items()
            .into_iter()
            .filter_map(|item| match item {
                crate::pipeline::RefineItem::Brush { subtracts, .. } => {
                    Some(crate::app::RefineRow {
                        tool: crate::app::AreaTool::Brush,
                        subtracts,
                        area: None,
                    })
                }
                crate::pipeline::RefineItem::Area(index) => {
                    let part = &refinement.areas.get(index)?.part;
                    Some(crate::app::RefineRow {
                        tool: crate::app::AreaOwner::Refine.tool_of(part.kind)?,
                        subtracts: part.combine != crate::pipeline::MaskCombineMode::Add,
                        area: Some(index),
                    })
                }
            })
            .collect::<Vec<_>>();
        let can_add_group = app.masks.stack.masks.len() < MAX_LOCAL_MASKS;
        let can_export = app.can_export();
        let mut requests = MaskStripRequests::default();
        let point_color_preview = |develop_ui: &crate::app::DevelopUiState| {
            (
                develop_ui.mask_point_color.visualize_range,
                develop_ui.mask_point_color.selected,
                develop_ui.mask_point_color.picker_active,
                develop_ui.mask_point_color_tab,
            )
        };
        let previous_point_color_preview = point_color_preview(&app.develop_ui);

        {
            let colors = PhotoColors {
                renders_monochrome: app.develop.exposure.renders_monochrome() || monochrome_sensor,
                monochrome_sensor,
            };
            let mask = &mut app.masks.stack.masks[mask_index];
            let full_image_mask_before = mask.reads_full_image_mask();
            if mask.effect != MaskEffect::Adjustment {
                mask.migrate_legacy_effect();
                adjustments_changed |= mask.effect == MaskEffect::Adjustment;
            }
            // The portrait layout keeps the drawing tool's settings on the
            // photo, unless the tone curve takes it; the sheet then leaves
            // them out.
            let curve_on_photo = vertical_section == Some(MaskSection::ToneCurve)
                && app.develop_ui.tone_curve_overlay.vertical;
            let on_photo = match (orientation, mask.components.get(component_index)) {
                (MaskStripOrientation::Vertical, Some(component)) if !curve_on_photo => {
                    let on_photo = Self::quick_controls_on_photo(ui.ctx(), component, &controls);
                    let actions = Self::show_quick_controls(
                        ui.ctx(),
                        on_photo,
                        (mask_index, component_index),
                        component,
                        &controls,
                    );
                    let changes =
                        apply_mask_property_actions(mask, component_index, &mut controls, actions);
                    geometry_changed |= changes.geometry;
                    outline_changed |= changes.outline;
                    adjustments_changed |= changes.adjustments;
                    on_photo
                }
                _ => &[],
            };
            match orientation {
                MaskStripOrientation::Horizontal => {
                    let changes = Self::show_mask_property_cards(
                        ui,
                        mask,
                        (mask_index, component_index),
                        &mut controls,
                        &people,
                        &refine_rows,
                        &[],
                        can_add_group,
                        can_export,
                        &mut requests,
                    );
                    geometry_changed |= changes.geometry;
                    outline_changed |= changes.outline;
                    adjustments_changed |= changes.adjustments;

                    for (section, label, default_open) in [
                        (MaskSection::Light, "Light", true),
                        (MaskSection::ToneCurve, "Tone Curve", false),
                        (MaskSection::Color, "Color", false),
                        (MaskSection::ColorGrading, "Color Grading", false),
                        (MaskSection::Detail, "Detail", false),
                        (MaskSection::Effects, "Effects", false),
                        (MaskSection::ColorMixer, "Color Mixer", false),
                    ] {
                        if section == MaskSection::ColorMixer && monochrome_sensor {
                            continue;
                        }
                        let response = Self::show_local_adjustment_card(
                            ui,
                            LocalAdjustmentTarget::of(mask_index, mask, colors),
                            section,
                            label,
                            default_open,
                            true,
                            LocalAdjustmentTabs::for_masks(&mut app.develop_ui, false),
                        );
                        adjustments_changed |=
                            apply_local_adjustment_response(ui.ctx(), mask, response);
                    }
                    adjustments_changed |= Self::show_effect_components(
                        ui,
                        &mut mask.effect_components,
                        crate::app::EffectList::Mask(mask_index),
                        &mut app.develop_ui.effect_instances,
                        &mut graphic,
                    );
                }
                MaskStripOrientation::Vertical => {
                    let mask_section = vertical_section.expect("vertical details have a section");
                    let section_title = match mask_section {
                        MaskSection::Properties => "Mask Properties",
                        MaskSection::Light => "Light",
                        MaskSection::ToneCurve => "Tone Curve",
                        MaskSection::Color => "Color",
                        MaskSection::ColorGrading => "Color Grading",
                        MaskSection::Detail => "Detail",
                        MaskSection::Effects => "Effects",
                        MaskSection::ColorMixer => "Color Mixer",
                    };
                    match mask_section {
                        MaskSection::Properties => {
                            // No reveal marks: every kind of mask keeps the
                            // sheet's default height, so the photo above it
                            // stays put while masks are switched.
                            let changes = Self::show_mask_property_cards(
                                ui,
                                mask,
                                (mask_index, component_index),
                                &mut controls,
                                &people,
                                &refine_rows,
                                on_photo,
                                can_add_group,
                                can_export,
                                &mut requests,
                            );
                            geometry_changed |= changes.geometry;
                            outline_changed |= changes.outline;
                            adjustments_changed |= changes.adjustments;
                        }
                        MaskSection::Effects if app.develop_ui.mask_effect_component.is_some() => {
                            adjustments_changed |= Self::show_selected_effect_component(
                                ui,
                                &mut mask.effect_components,
                                crate::app::EffectList::Mask(mask_index),
                                &mut app.develop_ui.effect_instances,
                                &mut app.develop_ui.mask_effect_component,
                                &mut graphic,
                            );
                        }
                        section => {
                            let response = Self::show_local_adjustment_card(
                                ui,
                                LocalAdjustmentTarget::of(mask_index, mask, colors),
                                section,
                                section_title,
                                true,
                                false,
                                LocalAdjustmentTabs::for_masks(&mut app.develop_ui, true),
                            );
                            adjustments_changed |=
                                apply_local_adjustment_response(ui.ctx(), mask, response);
                            if let Some(effect) = response.added_effect {
                                // Open the new effect's tab, as adding it from the tab strip does.
                                app.develop_ui.mask_effect_component = Some(effect);
                            }
                        }
                    }
                }
            }
            full_image_mask_changed = full_image_mask_before != mask.reads_full_image_mask();
        }

        if previous_point_color_preview != point_color_preview(&app.develop_ui) {
            app.refresh_mask_overlay_preview();
        }
        app.masks.brush_mode = controls.brush_mode;
        app.masks.subject_refinement_active = controls.refinement_active;
        app.masks.selected_refine_area = controls.selected_refine_area;
        app.select_area_tool(crate::app::AreaOwner::Refine, controls.refine_tool);
        if let Some(row) = controls.delete_refine_item {
            app.delete_refine_item(row);
        }
        let refinement = &mut app.masks.stack.subject_refinement;
        let refinement_settings_changed = refinement.size != controls.refinement_size
            || refinement.feather != controls.refinement_feather
            || refinement.flow != controls.refinement_flow;
        refinement.size = controls.refinement_size;
        refinement.feather = controls.refinement_feather;
        refinement.flow = controls.refinement_flow;
        let refinement_switched = refinement.enabled != controls.refinement_enabled;
        refinement.enabled = controls.refinement_enabled;
        if controls.clear_refinement && !refinement.is_empty() {
            refinement.clear();
            app.mark_all_mask_layers_dirty();
        } else if refinement_switched {
            app.mark_all_mask_layers_dirty();
        } else if refinement_settings_changed {
            app.note_mask_edit_changed();
        }
        if controls.request_generation {
            match app.masks.stack.masks[mask_index].components[component_index].kind {
                MaskKind::Sky => app.request_sky_mask(frame),
                MaskKind::DepthRange => {
                    // The properties button explicitly regenerates an existing map.
                    if app.masks.stack.masks[mask_index].components[component_index]
                        .geometry
                        .is_initialized()
                    {
                        app.masks.depth_cache = None;
                    }
                    app.request_depth_mask(frame);
                }
                _ => app.request_subject_mask(frame),
            }
        }
        if controls.request_object {
            app.request_object_mask(crate::app::ObjectTarget::Edit(
                crate::pipeline::ObjectSource::Mask {
                    mask_index,
                    component_index,
                },
            ));
        }
        app.ai.people.hovered = controls.hovered_person;
        if controls.separate_person_parts {
            app.separate_person_parts(mask_index, component_index, frame);
        } else if let Some(edit) = controls.people_edit {
            app.edit_people_mask(mask_index, component_index, edit, frame);
        } else if controls.request_people {
            app.request_people_masks(vec![(mask_index, component_index)], frame);
        }
        // A dragged adjustment shows its effect without the shape guides over
        // it; Feather and Grow keep them.
        if (geometry_changed || adjustments_changed) && !outline_changed {
            crate::app::canvas_gesture::claim_hide_guides(ui.ctx());
        }
        Self::apply_mask_geometry_change(ui, app, mask_index, geometry_changed);
        if full_image_mask_changed {
            app.mark_mask_geometry_dirty(mask_index);
        } else if adjustments_changed {
            app.mark_mask_adjustments_dirty();
        }
        if let Some(request) = graphic {
            app.request_effect_graphic(request);
        }
        // The section headings' eyes and menus act through the mask list's
        // commands, after the controls' edits.
        let actions = crate::app::MaskStripActions {
            command: requests.command(ui.ctx(), None),
            edits: requests.edits,
            open_group: None,
        };
        Self::apply_mask_list_actions(ui, app, frame, actions);
    }
}
