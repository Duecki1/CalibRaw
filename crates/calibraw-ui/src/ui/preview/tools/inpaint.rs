use super::super::*;
use super::area::AreaToolInput;
use super::brush::{
    paint_brush_ring, sample_brush_stroke, BrushLook, PaintedRing,
    STANDARD_BRUSH_MINIMUM_SPACING_FRACTION,
};
use crate::app::AreaOwner;
use crate::app::{RetouchSourceMode, SelectGesture};
use crate::i18n::tr;
use calibraw_ai::models::remove::RetouchSource;

impl Preview {
    pub(in crate::ui::preview) fn handle_inpaint_interaction(
        ui: &Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        layout: PreviewLayout,
        response: &egui::Response,
    ) {
        let PreviewLayout {
            visible_rect,
            source_width,
            source_height,
            ..
        } = layout;
        if app.inpaint_processing() {
            return;
        }
        if app.inpaint.picking_strokes {
            Self::handle_stroke_picking(ui, app, layout, response);
            return;
        }
        // Remove picks an area first and fills it once committed.
        if app.inpaint.tool.retouch().is_none() {
            let input = AreaToolInput::of(app, AreaOwner::Remove);
            let actions = Self::area_tool_actions(ui, &input, layout, response);
            app.apply_area_tool_actions(ui.ctx(), frame, AreaOwner::Remove, actions);
            return;
        }
        let lens_geometry = loaded_lens_geometry(app).cloned();
        let projection = layout.projection(app.develop.geometry, lens_geometry.as_deref());
        let pointer = response
            .interact_pointer_pos()
            .filter(|position| visible_rect.contains(*position));
        let (primary_is_down, primary_released, set_source_modifier) = ui.input(|input| {
            (
                input.pointer.primary_down(),
                input.pointer.primary_released(),
                input.modifiers.command || input.modifiers.ctrl,
            )
        });
        let primary_down =
            pointer.is_some() && response.is_pointer_button_down_on() && primary_is_down;
        if !primary_is_down {
            app.inpaint.source_placement_press = false;
        }

        // The source follows a press with Ctrl (Cmd) or in pick mode while it
        // is held; the right button sets it with a click, since holding it
        // sizes the brush (`Preview::brush_drag`).
        if app.inpaint.tool.retouch().is_some()
            && ((primary_down && (set_source_modifier || app.inpaint.source_pick_active))
                || response.secondary_clicked())
        {
            let Some(pointer) = pointer else {
                return;
            };
            let source_uv = projection.to_source(pointer);
            if let Some(uv) = editable_source_uv(source_uv) {
                app.inpaint.source_point = Some([
                    (uv[0] * source_width as f32)
                        .floor()
                        .clamp(0.0, source_width.saturating_sub(1) as f32),
                    (uv[1] * source_height as f32)
                        .floor()
                        .clamp(0.0, source_height.saturating_sub(1) as f32),
                ]);
                app.inpaint.source_pick_active = false;
                // Placing a source chooses it over a found one.
                app.inpaint.source_mode = RetouchSourceMode::Manual;
                app.inpaint.source_placement_press |= primary_down;
                app.inpaint.aligned_offset = None;
                app.inpaint.active_points.clear();
                app.inpaint.last_brush_uv = None;
                app.ui.notice = None;
                ui.ctx().request_repaint();
            }
            return;
        }

        // The press that placed the source, or lacked one, ends before a stroke
        // can begin, even once pick mode or the modifier no longer routes it to
        // placement.
        if app.inpaint.source_placement_press {
            return;
        }

        if primary_down {
            if app.inpaint.tool.retouch().is_some()
                && app.inpaint.source_mode == RetouchSourceMode::Manual
                && app.inpaint.source_point.is_none()
            {
                app.announce(
                    tr("Set a clone/heal source first with Ctrl-click (Command-click on macOS) or right-click.")
                        .to_owned(),
                );
                app.inpaint.source_placement_press = true;
                app.inpaint.last_brush_uv = None;
                return;
            }
            let Some(pointer) = pointer else {
                return;
            };
            let Some(stroke) = sample_brush_stroke(
                projection,
                pointer,
                app.inpaint.brush_size,
                app.preview.zoom,
                app.preferences.image_relative_brush_size,
                &mut app.inpaint.last_brush_uv,
                STANDARD_BRUSH_MINIMUM_SPACING_FRACTION,
            ) else {
                return;
            };
            let radius_native = stroke.dab_size * source_width.min(source_height).max(1) as f32;
            let mut changed = false;
            for &sample_uv in &stroke.samples {
                if app.inpaint.active_points.len() >= crate::pipeline::REMOVE_MAX_POINTS_PER_STROKE
                {
                    break;
                }
                app.inpaint
                    .active_points
                    .push(crate::pipeline::RemoveBrushPoint {
                        x: sample_uv[0] * source_width as f32,
                        y: sample_uv[1] * source_height as f32,
                        radius: radius_native,
                    });
                changed = true;
            }
            if changed {
                app.inpaint.last_brush_uv = Some(stroke.uv);
                ui.ctx().request_repaint();
            }
            if !app.inpaint.active_points.is_empty() {
                crate::app::canvas_gesture::claim_photo(ui.ctx());
            }
            return;
        }

        if primary_is_down {
            app.inpaint.last_brush_uv = None;
            return;
        }

        if primary_released && !app.inpaint.active_points.is_empty() {
            let points = std::mem::take(&mut app.inpaint.active_points);
            app.inpaint.last_brush_uv = None;
            let brush = crate::pipeline::RemoveBrushStroke {
                points,
                dilation_radius: 0,
            };
            if let Some(tool) = app.inpaint.tool.retouch() {
                let destination = brush
                    .points
                    .first()
                    .map_or([0.0; 2], |point| [point.x.floor(), point.y.floor()]);
                let mut retouch = RetouchStroke {
                    tool,
                    alignment: app.inpaint.alignment,
                    // A job that finds the source replaces it and the alignment.
                    source: destination,
                    destination,
                    hardness: app.inpaint.brush_hardness,
                    opacity: app.inpaint.brush_opacity,
                };
                let source = match app.inpaint.source_mode {
                    RetouchSourceMode::Auto => RetouchSource::Find,
                    RetouchSourceMode::Manual => {
                        let selected_source = app.inpaint.source_point.unwrap_or(destination);
                        retouch.source = match app.inpaint.alignment {
                            crate::pipeline::RetouchAlignment::Aligned => {
                                let offset = app.inpaint.aligned_offset.unwrap_or([
                                    selected_source[0] - destination[0],
                                    selected_source[1] - destination[1],
                                ]);
                                app.inpaint.aligned_offset = Some(offset);
                                [destination[0] + offset[0], destination[1] + offset[1]]
                            }
                            crate::pipeline::RetouchAlignment::Registered => destination,
                            crate::pipeline::RetouchAlignment::None
                            | crate::pipeline::RetouchAlignment::Fixed => selected_source,
                        };
                        RetouchSource::Placed
                    }
                };
                app.start_retouch_worker(frame, brush, retouch, source);
            }
            ui.ctx().request_repaint();
        }
    }

    /// While Select is on, a click on the photo selects the stroke of the
    /// current tool on top there; a plain click beside every stroke clears
    /// the selection.
    fn handle_stroke_picking(
        ui: &Ui,
        app: &mut CalibRawApp,
        layout: PreviewLayout,
        response: &egui::Response,
    ) {
        if !response.clicked() {
            return;
        }
        let Some(pointer) = response.interact_pointer_pos().filter(|position| {
            layout.visible_rect.contains(*position) && !photo_control_contains(ui.ctx(), *position)
        }) else {
            return;
        };
        let stroke = Self::inpaint_stroke_under(app, layout, pointer);
        let touch = moduwu_design::Metrics::of(ui.ctx()).touch_layout;
        let modifiers = ui.input(|input| input.modifiers);
        app.click_inpaint_stroke(stroke, SelectGesture::of_canvas_click(modifiers, touch));
    }

    /// The stroke of the current tool on top under the screen point
    /// `pointer`.
    fn inpaint_stroke_under(
        app: &CalibRawApp,
        layout: PreviewLayout,
        pointer: egui::Pos2,
    ) -> Option<usize> {
        let projection = layout.projection(
            app.develop.geometry,
            loaded_lens_geometry(app).map(AsRef::as_ref),
        );
        let uv = editable_source_uv(projection.to_source(pointer))?;
        app.inpaint_stroke_at(
            uv[0] * layout.source_width as f32,
            uv[1] * layout.source_height as f32,
        )
    }

    pub(in crate::ui::preview) fn paint_inpaint_overlay(
        ui: &Ui,
        app: &mut CalibRawApp,
        layout: PreviewLayout,
    ) {
        let PreviewLayout {
            visible_rect,
            source_width,
            source_height,
            ..
        } = layout;
        if app.ui.sidebar_tab != SidebarTab::Inpainting {
            return;
        }
        let picking = app.inpaint.picking_strokes;
        let manual_source = app.inpaint.tool.retouch().is_some()
            && app.inpaint.source_mode == RetouchSourceMode::Manual;
        if picking {
            layout.paint_status_chip(
                ui,
                if app.caps().is_desktop() {
                    tr("Click a stroke to select it")
                } else {
                    tr("Tap a stroke to select it")
                },
            );
        } else if manual_source {
            let status = if app.inpaint.source_pick_active {
                Some(tr("Click or tap the image to place the source"))
            } else if app.inpaint.source_point.is_none() {
                // With a pointer, the gesture that sets a source; on touch,
                // where a hold shows the original, the button that does.
                Some(if !app.caps().is_desktop() {
                    tr("Choose a source with Set source on canvas")
                } else if ui.ctx().os() == egui::os::OperatingSystem::Mac {
                    tr("Command-click the photo to set a source")
                } else {
                    tr("Ctrl-click the photo to set a source")
                })
            } else {
                None
            };
            if let Some(label) = status {
                layout.paint_status_chip(ui, label);
            }
        }
        let projection = layout.projection(
            app.develop.geometry,
            loaded_lens_geometry(app).map(AsRef::as_ref),
        );
        let painter = ui.painter_at(visible_rect);

        // While Select is on, the stroke under the pointer.
        let under_pointer = ui
            .ctx()
            .pointer_hover_pos()
            .filter(|pointer| picking && visible_rect.contains(*pointer))
            .filter(|pointer| !photo_control_contains(ui.ctx(), *pointer))
            .and_then(|pointer| Self::inpaint_stroke_under(app, layout, pointer));
        if under_pointer.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // The selection, then a stroke the pointer is over; none while an
        // opacity change shows its result.
        let mut highlighted = Vec::new();
        if !app.inpaint.stroke_opacity_edit_pending {
            highlighted.extend(app.inpaint.selected_strokes.items());
            for index in [app.inpaint.hovered_stroke, under_pointer]
                .into_iter()
                .flatten()
            {
                if !highlighted.contains(&index) {
                    highlighted.push(index);
                }
            }
        }
        for stroke in highlighted
            .into_iter()
            .filter_map(|index| app.inpaint.edits.strokes.get(index))
        {
            paint_remove_stroke_area(
                &painter,
                projection,
                stroke,
                crate::ui::theme::inpaint_stroke_highlight(),
            );
            let highlighted_source = app.inpaint.tool.retouch().and(stroke.retouch);
            if let Some(retouch) = highlighted_source {
                paint_retouch_source_marker(
                    &painter,
                    projection,
                    retouch.source,
                    stroke
                        .area
                        .brush()
                        .and_then(|brush| brush.points.first())
                        .map(|point| point.radius)
                        .unwrap_or(1.0),
                    crate::ui::theme::inpaint_stroke_highlight(),
                );
            }
        }
        // Select shows no brush, shape handles or how to paint.
        if picking {
            if app.inpaint.tool.retouch().is_none() {
                Self::paint_remove_draft(ui, app, layout);
                Self::paint_area_prompts(ui, app, AreaOwner::Remove, layout);
            }
            return;
        }
        if app.inpaint.tool.retouch().is_none() {
            Self::paint_remove_draft(ui, app, layout);
            Self::paint_area_prompts(ui, app, AreaOwner::Remove, layout);
            Self::paint_area_tool(ui, app, AreaOwner::Remove, layout);
            return;
        }
        if let Some(stroke) = app.inpaint.pending_brush.as_ref() {
            paint_remove_brush_geometry(
                &painter,
                projection,
                &stroke.points,
                crate::ui::theme::inpaint_stroke_active(),
            );
        }
        if !app.inpaint.active_points.is_empty() {
            paint_remove_brush_geometry(
                &painter,
                projection,
                &app.inpaint.active_points,
                crate::ui::theme::inpaint_stroke_active(),
            );
        }

        let look = BrushLook {
            size: app.inpaint.brush_size,
            feather: 1.0 - app.inpaint.brush_hardness,
            strength: app.inpaint.brush_opacity,
            color: if app.inpaint_processing() {
                Color32::from_white_alpha(110)
            } else {
                Color32::WHITE
            },
            core_color: Color32::from_white_alpha(145),
            core_at_rest: true,
        };
        let pointer = ui.ctx().pointer_hover_pos();
        let Some(PaintedRing {
            uv,
            dab_size,
            under_pointer,
        }) = paint_brush_ring(ui, &painter, app, layout, projection, pointer, look)
        else {
            return;
        };

        // The source follows the pointer, not a ring shown while a setting
        // changes.
        let selected_source = app
            .inpaint
            .source_point
            .filter(|_| manual_source && under_pointer);
        if let Some(selected_source) = selected_source {
            let hover_native = [uv[0] * source_width as f32, uv[1] * source_height as f32];
            let stroke_origin = app
                .inpaint
                .active_points
                .first()
                .map(|point| [point.x.floor(), point.y.floor()]);
            let marker = retouch_source_marker_position(
                app.inpaint.alignment,
                selected_source,
                app.inpaint.aligned_offset,
                stroke_origin,
                hover_native,
            );
            paint_retouch_source_marker(
                &painter,
                projection,
                marker,
                dab_size * source_width.min(source_height).max(1) as f32,
                Color32::from_rgb(255, 190, 55),
            );
        }
    }
}

fn retouch_source_marker_position(
    alignment: crate::pipeline::RetouchAlignment,
    selected_source: [f32; 2],
    aligned_offset: Option<[f32; 2]>,
    stroke_origin: Option<[f32; 2]>,
    destination: [f32; 2],
) -> [f32; 2] {
    let follows_current_stroke = || {
        stroke_origin.map_or(selected_source, |origin| {
            [
                selected_source[0] + destination[0] - origin[0],
                selected_source[1] + destination[1] - origin[1],
            ]
        })
    };
    match alignment {
        crate::pipeline::RetouchAlignment::None => follows_current_stroke(),
        crate::pipeline::RetouchAlignment::Aligned => aligned_offset
            .map(|offset| [destination[0] + offset[0], destination[1] + offset[1]])
            .unwrap_or_else(follows_current_stroke),
        crate::pipeline::RetouchAlignment::Registered => destination,
        crate::pipeline::RetouchAlignment::Fixed => selected_source,
    }
}

fn paint_retouch_source_marker(
    painter: &egui::Painter,
    projection: SourceProjection<'_>,
    source: [f32; 2],
    radius_native: f32,
    color: Color32,
) {
    let (source_width, source_height) = (projection.source_width, projection.source_height);
    if source[0] < 0.0
        || source[1] < 0.0
        || source[0] >= source_width as f32
        || source[1] >= source_height as f32
    {
        return;
    }
    let uv = [
        source[0] / source_width.max(1) as f32,
        source[1] / source_height.max(1) as f32,
    ];
    let size = radius_native / source_width.min(source_height).max(1) as f32;
    let outline = projection.brush_outline(uv, size, 64);
    painter.add(Shape::line(outline, Stroke::new(1.5, color)));
    let center = projection.to_screen(uv);
    painter.line_segment(
        [center - egui::vec2(5.0, 0.0), center + egui::vec2(5.0, 0.0)],
        Stroke::new(1.5, color),
    );
    painter.line_segment(
        [center - egui::vec2(0.0, 5.0), center + egui::vec2(0.0, 5.0)],
        Stroke::new(1.5, color),
    );
}

/// Fills what `stroke` covered: its brush dabs, or the bounds of the
/// patches of a selection.
fn paint_remove_stroke_area(
    painter: &egui::Painter,
    projection: SourceProjection<'_>,
    stroke: &crate::pipeline::RemoveStroke,
    fill: Color32,
) {
    if let Some(brush) = stroke.area.brush() {
        paint_remove_brush_geometry(painter, projection, &brush.points, fill);
        return;
    }
    let width = projection.source_width.max(1) as f32;
    let height = projection.source_height.max(1) as f32;
    for patch in &stroke.patches {
        let bounds = patch.bounds;
        let (x0, y0) = (bounds.x as f32 / width, bounds.y as f32 / height);
        let (x1, y1) = (
            bounds.right() as f32 / width,
            bounds.bottom() as f32 / height,
        );
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
            .map(|uv| projection.to_screen(uv))
            .to_vec();
        painter.add(Shape::convex_polygon(corners, fill, Stroke::NONE));
    }
}

fn paint_remove_brush_geometry(
    painter: &egui::Painter,
    projection: SourceProjection<'_>,
    points: &[crate::pipeline::RemoveBrushPoint],
    fill: Color32,
) {
    let (source_width, source_height) = (projection.source_width, projection.source_height);
    let shortest = source_width.min(source_height).max(1) as f32;
    let width = source_width.max(1) as f32;
    let height = source_height.max(1) as f32;
    for point in points {
        let uv = [point.x / width, point.y / height];
        let size = point.radius.max(0.0) / shortest;
        let outline = projection.brush_outline(uv, size, 24);
        if outline.len() >= 3 {
            painter.add(Shape::convex_polygon(outline, fill, Stroke::NONE));
        }
    }
}
