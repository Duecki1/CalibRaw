use super::masks::{PhotoSurface, LIST_INSET};
use super::*;
use crate::app::{
    AreaOwner, RetouchSourceMode, SelectGesture, ShortcutAction, FEATHER_PERCENT, OPACITY_PERCENT,
    SIZE_PERCENT,
};
use crate::i18n::{tr, tr_fmt};
use crate::ui::components::area_tool_picker::area_tool_picker;
use eframe::egui::Rect;
use moduwu_design::{ButtonKind, Icon};

/// Space between the Remove draft's actions and a control below them, in
/// points.
const PILL_GAP: f32 = 8.0;
/// Space between the edge of the Remove draft's actions and the buttons.
const PILL_MARGIN: i8 = 6;

/// What the Remove draft's actions over the photo ask for.
enum DraftCommand {
    Undo,
    Cancel,
    Commit,
}

fn inpaint_tool_help(tool: InpaintTool) -> &'static str {
    match tool {
        InpaintTool::Remove => tr("Select unwanted content, then fill it using its surroundings."),
        InpaintTool::Clone => {
            tr("Choose a source point, then paint to copy that area.")
        }
        InpaintTool::Heal => {
            tr("Choose a source point, then paint to blend its texture with the surrounding color and light.")
        }
    }
}

/// The feature popup of `tool`; Remove's says when its AI fills mark an
/// export.
fn inpaint_tool_explainer(tool: InpaintTool) -> Explainer {
    let glyph = match tool {
        InpaintTool::Remove => egui_phosphor::bold::ERASER,
        InpaintTool::Clone => egui_phosphor::bold::STAMP,
        InpaintTool::Heal => egui_phosphor::bold::BANDAIDS,
    };
    let explainer = Explainer::new(tool.label(), glyph).body(Some(inpaint_tool_help(tool)));
    match tool {
        InpaintTool::Remove => explainer
            .clip(include_bytes!("../../../assets/guide/remove.webp"))
            .detail(tr("Once its fills cover 2% of the exported photo in one area, or 3% together, exports are tagged as AI-edited in their metadata, as the EU AI Act requires, so Instagram and other platforms may show an AI label; dust spots and other small fixes stay untagged.")),
        InpaintTool::Clone | InpaintTool::Heal => explainer,
    }
}

fn retouch_source_mode_help(mode: RetouchSourceMode) -> &'static str {
    match mode {
        RetouchSourceMode::Auto => tr("Each stroke copies from the best matching area nearby."),
        RetouchSourceMode::Manual => tr("Strokes copy from the source you place."),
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
        let selected = app.inpaint.tool;
        let mut tool = selected;
        let options = InpaintTool::ALL.map(|tool| (tool, tool.label()));
        let width = ui.available_width().max(1.0);
        let row = moduwu_design::segmented_control(ui, &mut tool, &options, width);
        anchors::mark(ui, Anchor::RetouchTools, row.rect);
        // One response for the row: it explains the selected tool.
        if explain(ui, row, || inpaint_tool_explainer(selected)).changed() {
            app.dispatch_action(AppAction::SelectInpaintTool(tool));
        }
    }

    /// The tools that pick what Remove fills, and whether the next part adds
    /// to the selection or takes from it.
    fn show_remove_area_tools(ui: &mut Ui, app: &mut CalibRawApp) {
        ui.add_enabled_ui(!app.inpaint_processing(), |ui| {
            if let Some(tool) =
                area_tool_picker(ui, AreaOwner::Remove.tools(), app.inpaint.area_tool)
            {
                app.select_area_tool(AreaOwner::Remove, tool);
            }
            ui.add_space(moduwu_design::SPACE_SM);
            let mut mode = app.inpaint.area_mode;
            if moduwu_design::segmented_control(
                ui,
                &mut mode,
                &[
                    (BrushMode::Paint, tr("Add")),
                    (BrushMode::Erase, tr("Subtract")),
                ],
                ui.available_width().max(1.0),
            )
            .changed()
            {
                app.inpaint.area_mode = mode;
            }
        });
    }

    /// Offers Undo, Cancel and Remove for the Remove draft at the bottom
    /// centre of `canvas`, above a control placed there. Enter fills the
    /// draft and Escape drops it. Call it after the preview's controls are
    /// remembered and before the preview, which keeps pointer input over the
    /// actions off the photo.
    pub(crate) fn show_remove_draft_on_photo(
        ctx: &egui::Context,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        canvas: Rect,
    ) {
        let id = egui::Id::new("remove-draft-on-photo");
        let shown = app.ui.sidebar_tab == SidebarTab::Inpainting
            && app.inpaint.tool.retouch().is_none()
            && !app.inpaint.draft.is_empty()
            && !app.inpaint_processing()
            && !app.preview.original_visible();
        if !shown {
            crate::ui::preview::remember_tool_pill(ctx, None);
            return;
        }
        // Before the actions were first drawn they take no room; they are
        // placed again with their own size the next frame.
        let size = ctx
            .memory(|memory| memory.area_rect(id))
            .map_or(egui::Vec2::ZERO, |rect| rect.size());
        let mut rect = Rect::from_min_size(
            egui::pos2(
                canvas.center().x - size.x * 0.5,
                canvas.bottom() - LIST_INSET - size.y,
            ),
            size,
        );
        if let Some(control) =
            crate::ui::preview::photo_control(ctx).filter(|control| control.intersects(rect))
        {
            rect = rect.translate(egui::vec2(0.0, control.top() - PILL_GAP - rect.bottom()));
        }
        let mut command = None;
        let committable = app.inpaint.draft.is_initialized();
        let placed = egui::Area::new(id)
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .movable(false)
            .constrain(false)
            .show(ctx, |ui| {
                crate::app::canvas_gesture::fade_surface(ui);
                let surface = PhotoSurface::of(ui, true);
                egui::Frame::new()
                    .fill(surface.fill)
                    .stroke(surface.edge)
                    .corner_radius(moduwu_design::Metrics::of(ui.ctx()).card_radius)
                    .shadow(PhotoSurface::SHADOW)
                    .inner_margin(egui::Margin::same(PILL_MARGIN))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if moduwu_design::ghost_icon_button(
                                ui,
                                Icon::Undo,
                                moduwu_design::toolbar_icon_size(),
                                tr("Undo"),
                            )
                            .clicked()
                            {
                                command = Some(DraftCommand::Undo);
                            }
                            if moduwu_design::secondary_button(ui, tr("Cancel")).clicked() {
                                command = Some(DraftCommand::Cancel);
                            }
                            if ui
                                .add_enabled_ui(committable, |ui| {
                                    moduwu_design::primary_action_button(ui, tr("Remove"))
                                })
                                .inner
                                .clicked()
                            {
                                command = Some(DraftCommand::Commit);
                            }
                        });
                    });
            })
            .response
            .rect;
        crate::ui::preview::remember_tool_pill(ctx, Some(placed));
        if command.is_none() && app.app_shortcuts_allowed(ctx) {
            command = ctx.input_mut(|input| {
                if input.consume_key(egui::Modifiers::NONE, egui::Key::Enter) && committable {
                    Some(DraftCommand::Commit)
                } else if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                    Some(DraftCommand::Cancel)
                } else {
                    None
                }
            });
        }
        match command {
            Some(DraftCommand::Undo) => app.undo_remove_draft_part(),
            Some(DraftCommand::Cancel) => app.cancel_remove_draft(),
            Some(DraftCommand::Commit) => app.commit_remove_draft(frame),
            None => {}
        }
    }

    /// A Clone or Heal source's group: Auto, with a switch to the next
    /// source found for the latest stroke, or Manual, with the source's
    /// alignment and placement.
    fn show_inpaint_source_card(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        let padding = crate::ui::layout::panel_padding(ui.ctx());
        moduwu_design::titled_section(ui, tr("Source"), |ui| {
            let width = ui.available_width().max(1.0);
            let mut mode = app.inpaint.source_mode;
            let options = RetouchSourceMode::ALL.map(|mode| (mode, mode.label()));
            if moduwu_design::segmented_control(ui, &mut mode, &options, width)
                .on_hover_text(retouch_source_mode_help(app.inpaint.source_mode))
                .changed()
            {
                app.inpaint.source_mode = mode;
                app.inpaint.source_pick_active = false;
                app.inpaint.aligned_offset = None;
            }
            ui.add_space(6.0);
            match app.inpaint.source_mode {
                RetouchSourceMode::Auto => Self::show_next_retouch_source(ui, app, frame),
                RetouchSourceMode::Manual => Self::show_manual_retouch_source(ui, app, width),
            }
            ui.add_space(padding * 0.5);
        });
    }

    fn show_next_retouch_source(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        let help = match app
            .preferences
            .shortcuts
            .label(ShortcutAction::NextRetouchSource)
        {
            Some(shortcut) => tr_fmt(
                "Try the next source for the latest Clone or Heal stroke ({shortcut})",
                &[("shortcut", &shortcut)],
            ),
            None => tr("Try the next source for the latest Clone or Heal stroke").to_owned(),
        };
        if ui
            .add_enabled_ui(app.next_retouch_source_available(), |ui| {
                moduwu_design::labelled_icon_button(
                    ui,
                    ButtonKind::Secondary,
                    Some(Icon::Shuffle),
                    tr("Next source"),
                    None,
                )
            })
            .inner
            .on_hover_text(help)
            .clicked()
        {
            app.switch_to_next_retouch_source(frame);
        }
    }

    fn show_manual_retouch_source(ui: &mut Ui, app: &mut CalibRawApp, width: f32) {
        let previous_alignment = app.inpaint.alignment;
        let alignment_help = retouch_alignment_help(app.inpaint.alignment);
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
            if app.inpaint.source_pick_active {
                app.set_picking_inpaint_strokes(false);
            }
        }
    }

    /// The retouch panel. The portrait layout picks the tool in the context
    /// bar, so its Tool card only appears for a tool with a source to set.
    pub(crate) fn show_inpainting(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        layout: ScreenLayout,
        frame: &eframe::Frame,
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
        let removing = app.inpaint.tool.retouch().is_none();
        if removing {
            Self::show_remove_area_tools(ui, app);
            ui.add_space(padding * 0.5);
        }
        // Remove's section is named after its area tool; only a brush or an
        // object prompt has a size.
        let (title, sized) = if removing {
            (
                app.inpaint.area_tool.label(),
                app.inpaint.area_tool.paints(),
            )
        } else {
            (tr("Brush"), true)
        };
        let brush_top = ui.cursor().top();
        moduwu_design::titled_section(ui, title, |ui| {
            ui.add_enabled_ui(!app.inpaint_processing(), |ui| {
                let mut size_percent = app.inpaint.brush_size * 100.0;
                if sized
                    && AdjustmentSlider::new(tr("Size"), &mut size_percent, SIZE_PERCENT)
                        .id_salt("Size")
                        .decimals(1)
                        .step(0.25)
                        .reset_to(5.5)
                        .suffix(" %")
                        .show(ui)
                {
                    app.inpaint.brush_size = size_percent / 100.0;
                    crate::app::canvas_gesture::claim_brush_ring(ui.ctx());
                }
                if app.inpaint.tool.retouch().is_some() {
                    let mut feather_percent = (1.0 - app.inpaint.brush_hardness) * 100.0;
                    if AdjustmentSlider::new(tr("Feather"), &mut feather_percent, FEATHER_PERCENT)
                        .id_salt("Feather (%)")
                        .decimals(0)
                        .step(1.0)
                        .reset_to(50.0)
                        .suffix(" %")
                        .show(ui)
                    {
                        app.inpaint.brush_hardness = 1.0 - feather_percent / 100.0;
                        crate::app::canvas_gesture::claim_brush_ring(ui.ctx());
                    }
                }
                let mut opacity_percent = app.inpaint.brush_opacity * 100.0;
                if AdjustmentSlider::new(tr("Opacity"), &mut opacity_percent, OPACITY_PERCENT)
                    .id_salt("Opacity (%)")
                    .decimals(0)
                    .step(1.0)
                    .reset_to(100.0)
                    .suffix(" %")
                    .show(ui)
                {
                    app.inpaint.brush_opacity = opacity_percent / 100.0;
                    crate::app::canvas_gesture::claim_brush_ring(ui.ctx());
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
                    crate::ui::components::spinner::spinner(ui);
                    ui.label(egui::RichText::new(&status.phase).small());
                });
            }
            ui.add_space(padding * 0.5);
        });
        anchors::mark_block(ui, Anchor::RetouchBrush, brush_top);
        // The brush shows whole at the Portrait sheet's automatic height.
        crate::ui::sheet_reveal::reveal_to(ui, ui.min_rect().bottom());

        if app.inpaint.tool.retouch().is_some() {
            Self::show_inpaint_source_card(ui, app, frame);
        }

        if app.preview.gpu_pipeline.is_none() {
            ui.add_space(moduwu_design::SPACE_SM);
            ui.weak(tr("Open a photo to use Remove, Clone or Heal."));
        }
        Self::show_stroke_history(ui, app);
    }

    /// The current tool's strokes, latest first. A click selects a stroke,
    /// Ctrl (Command) adds or removes one and Shift selects a run; Select on
    /// photo picks them on the photo instead. The selection's opacity and
    /// deletion follow the list.
    fn show_stroke_history(ui: &mut Ui, app: &mut CalibRawApp) {
        let padding = crate::ui::layout::panel_padding(ui.ctx());
        app.inpaint.hovered_stroke = None;
        let strokes = app.inpaint_tool_strokes();
        // The history shows once the tool has strokes; an empty one would
        // only explain itself.
        if strokes.is_empty() {
            return;
        }
        let history_title = tr_fmt(
            "{tool} stroke history",
            &[("tool", &app.inpaint.tool.label())],
        );
        let processing = app.inpaint_processing();
        let touch = moduwu_design::Metrics::of(ui.ctx()).touch_layout;
        moduwu_design::titled_section(ui, &history_title, |ui| {
            let picking = app.inpaint.picking_strokes;
            if ui
                .add_enabled_ui(!processing, |ui| {
                    moduwu_design::toggle_button(ui, tr("Select on photo"), picking)
                })
                .inner
                .on_hover_text(tr(
                    "Click strokes on the photo to select them. Shift- or Ctrl-click (Command-click on macOS) adds or removes a stroke.",
                ))
                .clicked()
            {
                app.set_picking_inpaint_strokes(!picking);
            }
            ui.add_space(moduwu_design::SPACE_SM);
            let mut delete_stroke = None;
            let mut clicked = None;
            for (history_index, index) in strokes.iter().copied().enumerate().rev() {
                moduwu_design::toolbar_row(ui, |ui| {
                    let selected = app.inpaint.selected_strokes.contains(index);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled_ui(!processing, |ui| {
                                moduwu_design::ghost_icon_button(
                                    ui,
                                    Icon::Trash,
                                    moduwu_design::toolbar_icon_size(),
                                    tr("Delete this stroke"),
                                )
                            })
                            .inner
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
                        .on_hover_text(tr(
                            "Hover to see the painted area. Shift-click selects a run of strokes, Ctrl-click (Command-click on macOS) adds or removes one.",
                        ));
                        if stroke_response.hovered() {
                            app.inpaint.hovered_stroke = Some(index);
                            ui.ctx().request_repaint();
                        }
                        if stroke_response.clicked() {
                            let modifiers = ui.input(|input| input.modifiers);
                            clicked = Some((index, SelectGesture::of_list_click(modifiers, touch)));
                        }
                    });
                });
            }
            if let Some((index, gesture)) = clicked {
                app.click_inpaint_stroke(Some(index), gesture);
            }
            Self::show_selected_strokes(ui, app, &strokes);
            if let Some(index) = delete_stroke {
                app.delete_inpaint_stroke(index);
            }
            if !ui.input(|input| input.pointer.any_down()) {
                app.finish_inpaint_stroke_opacity_edit();
            }
            ui.add_space(padding * 0.5);
        });
    }

    /// The selected strokes' opacity, and for several a button that deletes
    /// them. `strokes` are the history's, in the order they were made.
    fn show_selected_strokes(ui: &mut Ui, app: &mut CalibRawApp, strokes: &[usize]) {
        // Numbered as the history numbers them.
        let selected = strokes
            .iter()
            .enumerate()
            .filter(|(_, index)| app.inpaint.selected_strokes.contains(**index))
            .map(|(history_index, index)| (history_index, *index))
            .collect::<Vec<_>>();
        let Some(&(history_index, first)) = selected.first() else {
            return;
        };
        let Some(stroke) = app.inpaint.edits.strokes.get(first) else {
            return;
        };
        let opacity = stroke.opacity;
        let feather = stroke
            .retouch
            .map(|retouch| 1.0 - retouch.hardness.clamp(0.0, 1.0))
            .filter(|_| selected.len() == 1);
        let processing = app.inpaint_processing();
        moduwu_design::section_separator(ui);
        if selected.len() == 1 {
            ui.strong(tr_fmt(
                "Selected stroke {number}",
                &[("number", &(history_index + 1))],
            ));
        } else {
            moduwu_design::toolbar_row(ui, |ui| {
                ui.strong(tr_fmt(
                    "{count} strokes selected",
                    &[("count", &selected.len())],
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let delete = ui
                        .add_enabled_ui(!processing, |ui| {
                            moduwu_design::ghost_icon_button(
                                ui,
                                Icon::Trash,
                                moduwu_design::toolbar_icon_size(),
                                tr("Delete the selected strokes"),
                            )
                        })
                        .inner;
                    if delete.clicked() {
                        app.delete_selected_inpaint_strokes();
                    }
                });
            });
        }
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
            .add_enabled_ui(!processing, |ui| {
                AdjustmentSlider::new(tr("Opacity"), &mut opacity_percent, 0.0..=100.0)
                    .id_salt("Selected strokes opacity")
                    .suffix(" %")
                    .decimals(0)
                    .step(1.0)
                    .reset_to(100.0)
                    .show(ui)
            })
            .inner;
        if changed {
            app.set_selected_inpaint_strokes_opacity(opacity_percent / 100.0);
        }
    }
}
