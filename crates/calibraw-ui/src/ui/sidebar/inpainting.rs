use super::*;
use crate::i18n::{tr, tr_fmt};

fn inpaint_tool_help(tool: InpaintTool) -> &'static str {
    match tool {
        InpaintTool::Remove => {
            tr("Paint over unwanted content, then release to fill the area using its surroundings.")
        }
        InpaintTool::Clone => {
            tr("Choose a source point, then paint to copy that area.")
        }
        InpaintTool::Heal => {
            tr("Choose a source point, then paint to blend its texture with the surrounding color and light.")
        }
    }
}

fn retouch_alignment_help(alignment: RetouchAlignment) -> &'static str {
    match alignment {
        RetouchAlignment::None => {
            tr("Source follows this stroke, then returns to the selected point.")
        }
        RetouchAlignment::Aligned => tr("Source keeps the same offset between separate strokes."),
        RetouchAlignment::Registered => {
            tr("Source and destination use the same image coordinates.")
        }
        RetouchAlignment::Fixed => tr("Every brush dab starts from the selected source point."),
    }
}

impl Sidebar {
    /// Remove, Clone and Heal as one segmented control across the row.
    pub(super) fn show_inpaint_tool_row(ui: &mut Ui, app: &mut CalibRawApp) {
        let mut tool = app.inpaint.tool;
        let options = InpaintTool::ALL.map(|tool| (tool, tool.label()));
        let width = ui.available_width().max(1.0);
        if moduwu_design::segmented_control(ui, &mut tool, &options, width)
            .on_hover_text(inpaint_tool_help(app.inpaint.tool))
            .changed()
        {
            app.dispatch_action(AppAction::SelectInpaintTool(tool));
        }
    }

    /// A Clone or Heal source's group: its alignment and placement.
    fn show_inpaint_source_card(ui: &mut Ui, app: &mut CalibRawApp) {
        let padding = crate::ui::layout::panel_padding(ui.ctx());
        moduwu_design::section_card(ui, tr("Source"), |ui| {
            let previous_alignment = app.inpaint.alignment;
            let alignment_help = retouch_alignment_help(app.inpaint.alignment);
            let width = ui.available_width().max(1.0);
            moduwu_design::combo_box(
                "retouch-source-alignment",
                tr(app.inpaint.alignment.label()),
                width,
            )
            .show_ui(ui, |ui| {
                for alignment in RetouchAlignment::ALL {
                    moduwu_design::combo_value(
                        ui,
                        &mut app.inpaint.alignment,
                        alignment,
                        tr(alignment.label()),
                    )
                    .on_hover_text(retouch_alignment_help(alignment));
                }
            })
            .response
            .on_hover_text(alignment_help);
            if previous_alignment != app.inpaint.alignment {
                app.inpaint.aligned_offset = None;
            }
            ui.add_space(6.0);
            if ui
                    .add_enabled_ui(!app.inpaint_processing(), |ui| {
                        moduwu_design::toggle_button(
                            ui,
                            if app.inpaint.source_pick_active {
                                tr("Cancel source placement")
                            } else {
                                tr("Set source on canvas")
                            },
                            app.inpaint.source_pick_active,
                        )
                    })
                    .inner
                    .on_hover_text(tr("Choose where to copy from. You can also Ctrl-click (Command-click on macOS) or right-click the image."))
                    .clicked()
                {
                    app.inpaint.source_pick_active = !app.inpaint.source_pick_active;
                }
            ui.add_space(padding * 0.5);
        });
    }

    /// The retouch panel. The portrait layout picks the tool in the context
    /// bar, so its Tool card only appears for a tool with a source to set.
    pub(crate) fn show_inpainting(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        layout: ScreenLayout,
        _frame: &eframe::Frame,
    ) {
        let padding = crate::ui::layout::panel_padding(ui.ctx());
        if app.exports_marked_ai_edited() {
            crate::ui::components::ai_edit_notice::ai_edit_notice(ui);
            moduwu_design::card_gap(ui);
        }
        // The portrait layout picks the tool in the context bar.
        if layout == ScreenLayout::Horizontal {
            ui.add_space(4.0);
            Self::show_inpaint_tool_row(ui, app);
            ui.add_space(padding * 0.5);
        }
        moduwu_design::section_card(ui, tr("Brush"), |ui| {
            ui.add_enabled_ui(!app.inpaint_processing(), |ui| {
                let mut size_percent = app.inpaint.brush_size * 100.0;
                if AdjustmentSlider::new(tr("Size"), &mut size_percent, 0.25..=25.0)
                    .id_salt("Size")
                    .decimals(1)
                    .step(0.25)
                    .reset_to(5.5)
                    .suffix(" %")
                    .show(ui)
                {
                    app.inpaint.brush_size = size_percent / 100.0;
                }
                if app.inpaint.tool.retouch().is_some() {
                    let mut feather_percent = (1.0 - app.inpaint.brush_hardness) * 100.0;
                    if AdjustmentSlider::new(tr("Feather"), &mut feather_percent, 0.0..=100.0)
                        .id_salt("Feather (%)")
                        .decimals(0)
                        .step(1.0)
                        .reset_to(50.0)
                        .suffix(" %")
                        .show(ui)
                    {
                        app.inpaint.brush_hardness = 1.0 - feather_percent / 100.0;
                    }
                }
                let mut opacity_percent = app.inpaint.brush_opacity * 100.0;
                if AdjustmentSlider::new(tr("Opacity"), &mut opacity_percent, 1.0..=100.0)
                    .id_salt("Opacity (%)")
                    .decimals(0)
                    .step(1.0)
                    .reset_to(100.0)
                    .suffix(" %")
                    .show(ui)
                {
                    app.inpaint.brush_opacity = opacity_percent / 100.0;
                }
            });
            if let Some(status) = app
                .inpaint
                .processing_progress
                .as_ref()
                .filter(|_| app.inpaint.pending_retouch.is_some())
            {
                ui.add_space(moduwu_design::SPACE_SM);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(egui::RichText::new(&status.phase).small());
                });
            }
            ui.add_space(padding * 0.5);
        });

        if app.inpaint.tool.retouch().is_some() {
            Self::show_inpaint_source_card(ui, app);
        }

        let history_title = tr_fmt(
            "{tool} stroke history",
            &[("tool", &app.inpaint.tool.label())],
        );
        moduwu_design::section_card(ui, &history_title, |ui| {
            app.inpaint.hovered_stroke = None;
            let mut delete_stroke = None;
            let visible_strokes = app
                .inpaint
                .edits
                .strokes
                .iter()
                .enumerate()
                .filter_map(|(index, stroke)| {
                    app.inpaint
                        .tool
                        .matches_stroke_tool(stroke.retouch.map(|retouch| retouch.tool))
                        .then_some(index)
                })
                .collect::<Vec<_>>();
            if visible_strokes.is_empty() {
                ui.label(
                    egui::RichText::new(tr_fmt(
                        "No {tool} strokes yet.",
                        &[("tool", &app.inpaint.tool.label())],
                    ))
                    .small()
                    .color(ui.visuals().weak_text_color()),
                );
            } else {
                for (history_index, index) in visible_strokes.iter().copied().enumerate().rev() {
                    moduwu_design::toolbar_row(ui, |ui| {
                        let selected = app.inpaint.selected_stroke == Some(index);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_enabled_ui(!app.inpaint_processing(), |ui| moduwu_design::ghost_icon_button(ui, moduwu_design::Icon::Trash, moduwu_design::toolbar_icon_size(), tr("Delete this stroke"))).inner
                            .clicked()
                            {
                                delete_stroke = Some(index);
                            }
                            let stroke_response = moduwu_design::navigation_row(
                                ui,
                                tr_fmt("◎  Stroke {number}", &[("number", &(history_index + 1))]),
                                selected,
                                egui::Sense::click(),
                            )
                            .on_hover_text(
                                tr("Hover to see the painted area. Select a stroke to highlight it and adjust its opacity."),
                            );
                            if stroke_response.hovered() {
                                app.inpaint.hovered_stroke = Some(index);
                                ui.ctx().request_repaint();
                            }
                            if stroke_response.clicked() {
                                app.inpaint.selected_stroke =
                                    if selected { None } else { Some(index) };
                                ui.ctx().request_repaint();
                            }
                        });
                    });
                }
            }
            let selected_settings = app
                .inpaint
                .selected_stroke
                .and_then(|index| {
                    visible_strokes
                        .iter()
                        .position(|visible| *visible == index)
                        .and_then(|history_index| {
                            app.inpaint
                                .edits
                                .strokes
                                .get(index)
                                .map(|stroke| (index, history_index, stroke))
                        })
                })
                .map(|(index, history_index, stroke)| {
                    (
                        index,
                        history_index,
                        stroke.opacity,
                        stroke
                            .retouch
                            .map(|retouch| 1.0 - retouch.hardness.clamp(0.0, 1.0)),
                    )
                });
            if let Some((index, history_index, opacity, feather)) = selected_settings {
                moduwu_design::section_separator(ui);
                ui.strong(tr_fmt(
                    "Selected stroke {number}",
                    &[("number", &(history_index + 1))],
                ));
                if let Some(feather) = feather {
                    ui.label(
                        egui::RichText::new(tr_fmt(
                            "Recorded feather: {percent}%",
                            &[("percent", &format!("{:.0}", feather * 100.0))],
                        ))
                        .small()
                        .color(ui.visuals().weak_text_color()),
                    );
                }
                let mut opacity_percent = opacity * 100.0;
                let changed = ui
                    .add_enabled_ui(!app.inpaint_processing(), |ui| {
                        AdjustmentSlider::new(tr("Opacity"), &mut opacity_percent, 0.0..=100.0)
                            .id_salt("Opacity (%)")
                            .suffix(" %")
                            .decimals(0)
                            .step(1.0)
                            .reset_to(100.0)
                            .show(ui)
                    })
                    .inner;
                if changed {
                    app.set_inpaint_stroke_opacity(index, opacity_percent / 100.0);
                }
            }
            if let Some(index) = delete_stroke {
                app.delete_inpaint_stroke(index);
            }
            if !ui.input(|input| input.pointer.any_down()) {
                app.finish_inpaint_stroke_opacity_edit();
            }

            if app.preview.gpu_pipeline.is_none() {
                ui.add_space(moduwu_design::SPACE_SM);
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    tr("Open a photo to use Remove, Clone or Heal."),
                );
            }
            ui.add_space(padding * 0.5);
        });
    }
}
