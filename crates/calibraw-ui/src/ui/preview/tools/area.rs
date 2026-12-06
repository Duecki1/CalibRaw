//! The area tools over the photo: reading the pointer into
//! [`AreaToolAction`]s, and painting the area being picked, its shape's or
//! path's handles, the lasso being drawn and the brush ring.
//!
//! Area parts are in native normalized coordinates, so every projection
//! here carries the lens correction, for radial and linear parts too.

use super::super::*;
use super::brush::{
    sample_brush_stroke, OBJECT_BRUSH_MINIMUM_SPACING_FRACTION,
    STANDARD_BRUSH_MINIMUM_SPACING_FRACTION,
};
use super::shape_guides::paint_shape_guides;
use crate::app::{area_combine, AreaOverlay, AreaOwner, AreaPointer, AreaTool, AreaToolAction};
use crate::i18n::tr;
use crate::pipeline::{object_prompt_coverage, MaskCombineMode, MaskComponent};

/// The tint of the Remove draft over the photo.
const REMOVE_DRAFT_TINT: Color32 = Color32::from_rgb(255, 120, 84);

/// What the area tool of one owner reads each frame.
pub(in crate::ui::preview) struct AreaToolInput<'a> {
    tool: AreaTool,
    /// How a new part combines, from the tool's Add/Subtract mode.
    combine: MaskCombineMode,
    pointer: &'a AreaPointer,
    /// The part whose handles a press can take hold of.
    handle: Option<(usize, &'a MaskComponent)>,
    brush_size: f32,
    geometry: GeometryTransform,
    lens_geometry: Option<&'a LensGeometryMap>,
    zoom: f32,
    image_relative_brush_size: bool,
}

impl<'a> AreaToolInput<'a> {
    pub(in crate::ui::preview) fn of(app: &'a CalibRawApp, owner: AreaOwner) -> Self {
        let parts = app.area_parts(owner);
        let handle = app
            .area_handle_part(owner)
            .and_then(|index| Some((index, *parts.get(index)?)));
        let (tool, mode) = app.area_tool_of(owner);
        Self {
            tool,
            combine: area_combine(mode),
            pointer: app.area_pointer(owner),
            handle,
            brush_size: match owner {
                AreaOwner::Remove => app.inpaint.brush_size,
                AreaOwner::Refine => app.masks.stack.subject_refinement.size,
            },
            geometry: app.develop.geometry,
            lens_geometry: loaded_lens_geometry(app).map(Arc::as_ref),
            zoom: app.preview.zoom,
            image_relative_brush_size: app.preferences.image_relative_brush_size,
        }
    }
}

impl Preview {
    /// Reads the pointer over the canvas into the area tool's actions, in
    /// the order they apply.
    pub(in crate::ui::preview) fn area_tool_actions(
        ui: &Ui,
        input: &AreaToolInput<'_>,
        layout: PreviewLayout,
        response: &egui::Response,
    ) -> Vec<AreaToolAction> {
        let mut actions = Vec::new();
        let shape = matches!(
            input.tool,
            AreaTool::Radial | AreaTool::Linear | AreaTool::Path
        );
        let dragging = input.pointer.drag.is_some();
        // A held shape follows the pointer anywhere until release; a stroke
        // or lasso stays over the photo, off the controls on it.
        let bounds = if shape {
            layout.viewport_rect
        } else {
            layout.visible_rect
        };
        let cleared = crate::app::canvas_gesture::clears_surfaces(ui.ctx());
        let pointer = response.interact_pointer_pos().filter(|position| {
            dragging
                || (bounds.contains(*position)
                    && (cleared || !photo_control_contains(ui.ctx(), *position)))
        });
        let (primary_is_down, touches) =
            ui.input(|input| (input.pointer.primary_down(), input.any_touches()));
        let primary_down =
            pointer.is_some() && response.is_pointer_button_down_on() && primary_is_down;
        let Some(pointer) = pointer.filter(|_| primary_down) else {
            if primary_is_down {
                if input.tool.paints() {
                    actions.push(AreaToolAction::RestartStroke);
                }
            } else if input.pointer.active {
                actions.push(AreaToolAction::EndGesture);
            }
            return actions;
        };
        if touches {
            actions.push(AreaToolAction::BeginTouchGesture);
        }
        let projection = layout.projection(input.geometry, input.lens_geometry);
        match input.tool {
            AreaTool::Brush | AreaTool::Object => {
                let mut previous = input.pointer.last_brush_point;
                let spacing = if input.tool == AreaTool::Object {
                    OBJECT_BRUSH_MINIMUM_SPACING_FRACTION
                } else {
                    STANDARD_BRUSH_MINIMUM_SPACING_FRACTION
                };
                actions.push(
                    sample_brush_stroke(
                        projection,
                        pointer,
                        input.brush_size,
                        input.zoom,
                        input.image_relative_brush_size,
                        &mut previous,
                        spacing,
                    )
                    .map_or(AreaToolAction::RestartStroke, AreaToolAction::Stroke),
                );
            }
            AreaTool::Freeform => {
                let uv = projection.to_source(pointer);
                actions.push(AreaToolAction::Lasso([
                    uv[0].clamp(0.0, 1.0),
                    uv[1].clamp(0.0, 1.0),
                ]));
            }
            AreaTool::Radial | AreaTool::Linear | AreaTool::Path => {
                let uv = projection.to_source(pointer);
                if !dragging {
                    let curve = ui.input(|input| input.modifiers.alt);
                    let held = input
                        .handle
                        .filter(|(_, part)| part.kind == input.tool.kind())
                        .and_then(|(index, part)| {
                            begin_mask_drag(&part.geometry, uv, pointer, projection, curve)
                                .filter(|drag| {
                                    // A point of the other mode starts a
                                    // path of its own.
                                    !matches!(drag, MaskDragState::AddPathPoint { .. })
                                        || part.combine == input.combine
                                })
                                .map(|drag| (index, drag))
                        });
                    let begin = match held {
                        Some((index, drag)) => AreaToolAction::BeginDrag {
                            part: Some(index),
                            drag,
                        },
                        // A press away from the shape's handles starts
                        // another shape, from a point on the photo.
                        None => match editable_source_uv(uv) {
                            Some(origin) => AreaToolAction::BeginDrag {
                                part: None,
                                drag: if input.tool == AreaTool::Path {
                                    MaskDragState::AddPathPoint {
                                        index: 0,
                                        anchor: origin,
                                    }
                                } else {
                                    MaskDragState::Create(origin)
                                },
                            },
                            None => return actions,
                        },
                    };
                    actions.push(begin);
                }
                actions.push(AreaToolAction::Drag {
                    uv,
                    source: (layout.source_width, layout.source_height),
                });
            }
        }
        actions
    }

    /// Paints what the area tool of `owner` shows over its area: the held
    /// part's outline and handles, the lasso being drawn, the brush ring,
    /// and how to start while nothing is picked.
    pub(in crate::ui::preview) fn paint_area_tool(
        ui: &Ui,
        app: &CalibRawApp,
        owner: AreaOwner,
        layout: PreviewLayout,
    ) {
        let projection = layout.projection(
            app.develop.geometry,
            loaded_lens_geometry(app).map(Arc::as_ref),
        );
        let painter = ui.painter_at(layout.viewport_rect);
        let (tool, mode) = app.area_tool_of(owner);
        let color = match mode {
            BrushMode::Paint => crate::ui::theme::MASK_ADD,
            BrushMode::Erase => crate::ui::theme::MASK_SUBTRACT,
        };
        let parts = app.area_parts(owner);
        if !crate::app::canvas_gesture::hides_guides(ui.ctx()) {
            if let Some(part) = app
                .area_handle_part(owner)
                .and_then(|index| parts.get(index))
                .filter(|part| part.enabled)
            {
                match &part.geometry {
                    // A lasso has too many points to show each one.
                    MaskGeometry::Path { points, .. }
                        if owner.tool_of(part.kind) == Some(AreaTool::Freeform) =>
                    {
                        if points.len() >= 3 {
                            let outline = crate::pipeline::path_outline_points(points, 1)
                                .into_iter()
                                .map(|uv| projection.to_screen(uv))
                                .collect::<Vec<_>>();
                            painter.add(Shape::closed_line(outline, Stroke::new(2.0, color)));
                        }
                    }
                    geometry => paint_shape_guides(&painter, projection, geometry, color),
                }
            }
        }

        let lasso = &app.area_pointer(owner).lasso;
        if lasso.len() >= 2 {
            let outline = lasso
                .iter()
                .map(|&uv| projection.to_screen(uv))
                .collect::<Vec<_>>();
            painter.add(Shape::line(outline, Stroke::new(2.0, color)));
        }

        if tool.paints() {
            Self::paint_area_brush_ring(ui, app, owner, tool, layout, projection);
        }

        // Refine's hint is the mask tool's (`paint_tool_hint`).
        if owner == AreaOwner::Remove && parts.is_empty() && !app.area_pointer(owner).active {
            if let Some(hint) = Self::area_tool_hint(tool) {
                layout.paint_status_chip(ui, hint);
            }
        }
    }

    /// How to start with `tool`, over the photo; the brush needs no hint.
    pub(in crate::ui::preview) fn area_tool_hint(tool: AreaTool) -> Option<&'static str> {
        match tool {
            AreaTool::Brush => None,
            AreaTool::Object => Some(tr("Paint through the middle of the object part")),
            AreaTool::Freeform => Some(tr("Draw around the area")),
            AreaTool::Path => Some(tr(
                "Click to add points · drag to curve · Alt/Option-drag a point for handles",
            )),
            AreaTool::Radial => Some(tr("Drag from the center to create a radial gradient")),
            AreaTool::Linear => Some(tr("Drag across the image to create a linear gradient")),
        }
    }

    /// The ring of the brush, or of the object prompt, under the pointer;
    /// while Size is dragged, at the photo's centre.
    fn paint_area_brush_ring(
        ui: &Ui,
        app: &CalibRawApp,
        owner: AreaOwner,
        tool: AreaTool,
        layout: PreviewLayout,
        projection: SourceProjection<'_>,
    ) {
        let PreviewLayout {
            image_rect,
            visible_rect,
            ..
        } = layout;
        let centred = crate::app::canvas_gesture::centres_brush_ring(ui.ctx());
        let pointer = if centred {
            Some(visible_rect.intersect(image_rect).center())
        } else {
            ui.ctx()
                .pointer_hover_pos()
                .or_else(|| ui.ctx().pointer_interact_pos())
        };
        let Some(uv) = pointer
            .filter(|position| visible_rect.contains(*position))
            .and_then(|position| editable_source_uv(projection.to_source(position)))
        else {
            return;
        };
        let (size, feather) = match owner {
            AreaOwner::Remove => (app.inpaint.brush_size, 0.0),
            AreaOwner::Refine => {
                let refinement = &app.masks.stack.subject_refinement;
                (refinement.size, refinement.feather)
            }
        };
        let size = zoom_scaled_brush_size(
            size,
            app.preview.zoom,
            app.preferences.image_relative_brush_size,
        );
        let busy = owner == AreaOwner::Remove && app.inpaint_processing();
        let color = match (busy, app.area_tool_of(owner).1) {
            (true, _) => Color32::from_white_alpha(110),
            (false, BrushMode::Paint) => Color32::WHITE,
            (false, BrushMode::Erase) => crate::ui::theme::MASK_SUBTRACT,
        };
        let painter = ui.painter_at(visible_rect.intersect(image_rect));
        painter.add(Shape::line(
            projection.brush_outline(uv, size, 64),
            Stroke::new(1.5, color),
        ));
        // Only Refine's brush is soft; its inner ring shows where it fades.
        let inner_size = size * (1.0 - feather.clamp(0.0, 1.0));
        if tool == AreaTool::Brush && feather > 0.0 && inner_size > size * 0.04 {
            painter.add(Shape::line(
                projection.brush_outline(uv, inner_size, 64),
                Stroke::new(1.0, color.gamma_multiply(0.65)),
            ));
        }
    }

    /// Tints what the Remove draft selects.
    pub(in crate::ui::preview) fn paint_remove_draft(
        ui: &Ui,
        app: &mut CalibRawApp,
        layout: PreviewLayout,
    ) {
        if !app.inpaint.draft.is_initialized() {
            app.inpaint.draft_overlay = None;
            return;
        }
        let lens_geometry = loaded_lens_geometry(app).cloned();
        let projection = layout.projection(app.develop.geometry, lens_geometry.as_deref());
        let inpaint = &mut app.inpaint;
        let draft = &inpaint.draft;
        paint_area_overlay(
            ui,
            layout,
            projection,
            &mut inpaint.draft_overlay,
            OverlayLook {
                key: inpaint.draft_revision,
                gesture: inpaint.area_pointer.active,
                tint: REMOVE_DRAFT_TINT,
                name: "remove-draft-coverage",
            },
            |extent, region, full| draft.coverage(extent, region, full),
        );
    }

    /// Tints the prompts painted for `owner`'s Object parts while their
    /// selections run: the area leaves such parts out until their mask
    /// arrives. The tint is the mode of the latest of them.
    pub(in crate::ui::preview) fn paint_area_prompts(
        ui: &Ui,
        app: &mut CalibRawApp,
        owner: AreaOwner,
        layout: PreviewLayout,
    ) {
        let lens_geometry = loaded_lens_geometry(app).cloned();
        let projection = layout.projection(app.develop.geometry, lens_geometry.as_deref());
        let gesture = app.area_pointer(owner).active;
        let (parts, cache) = match owner {
            AreaOwner::Remove => (
                app.inpaint.draft.parts().iter().collect::<Vec<_>>(),
                &mut app.inpaint.prompt_overlay,
            ),
            AreaOwner::Refine => (
                app.masks
                    .stack
                    .subject_refinement
                    .areas
                    .iter()
                    .map(|area| &area.part)
                    .collect(),
                &mut app.masks.refine_prompt_overlay,
            ),
        };
        let Some(latest) = parts
            .iter()
            .rev()
            .find(|part| part.enabled && part.awaits_object_selection())
        else {
            *cache = None;
            return;
        };
        let tint = match latest.combine {
            MaskCombineMode::Add => crate::ui::theme::MASK_ADD,
            MaskCombineMode::Subtract | MaskCombineMode::Intersect => {
                crate::ui::theme::MASK_SUBTRACT
            }
        };
        paint_area_overlay(
            ui,
            layout,
            projection,
            cache,
            OverlayLook {
                key: prompts_key(&parts, tint),
                gesture,
                tint,
                name: "area-object-prompts",
            },
            |extent, region, full| {
                object_prompt_coverage(parts.iter().copied(), extent, region, full)
                    .unwrap_or_default()
            },
        );
    }
}

/// How [`paint_area_overlay`] draws a coverage.
struct OverlayLook {
    /// Identifies the coverage; a new key rasterizes it again.
    key: u64,
    /// A gesture is changing it: rasterize it smaller.
    gesture: bool,
    tint: Color32,
    /// The texture's debug name.
    name: &'static str,
}

/// Tints the photo with a native coverage that `rasterize` gives for an
/// extent, a native region `[x, y, width, height]` and the full source
/// size. It is drawn again into `cache` when the key or the visible region
/// changes.
fn paint_area_overlay(
    ui: &Ui,
    layout: PreviewLayout,
    projection: SourceProjection<'_>,
    cache: &mut Option<AreaOverlay>,
    look: OverlayLook,
    rasterize: impl FnOnce([u32; 2], [u32; 4], [u32; 2]) -> Vec<f32>,
) {
    let PreviewLayout {
        visible_rect,
        source_width,
        source_height,
        ..
    } = layout;
    let visible_uv = projection.visible_source_uv(visible_rect);
    let region = mask_overlay_raster_region(
        overlay_raster_region(
            visible_uv,
            source_width,
            source_height,
            visible_rect,
            physical_pixels_per_point(ui.ctx()),
            0,
        ),
        look.gesture.then_some(0),
        look.gesture,
    );
    let current = cache
        .as_ref()
        .is_some_and(|overlay| overlay.key == look.key && overlay.region == region);
    if !current {
        let extent = [region.texture_width, region.texture_height];
        let len = extent[0] as usize * extent[1] as usize;
        let coverage = rasterize(
            extent,
            [
                region.source_x,
                region.source_y,
                region.source_width,
                region.source_height,
            ],
            [source_width, source_height],
        );
        // An empty coverage leaves the texture fully clear.
        let alpha = if coverage.len() == len {
            coverage
                .into_iter()
                .map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
                .collect()
        } else {
            vec![0; len]
        };
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [extent[0] as usize, extent[1] as usize],
            &coverage_rgba(alpha, look.tint),
        );
        let texture = match cache.take() {
            Some(AreaOverlay { mut texture, .. }) => {
                texture.set(image, egui::TextureOptions::LINEAR);
                texture
            }
            None => ui
                .ctx()
                .load_texture(look.name, image, egui::TextureOptions::LINEAR),
        };
        *cache = Some(AreaOverlay {
            key: look.key,
            region,
            texture,
        });
    }
    if let Some(overlay) = cache.as_ref() {
        paint_final_geometry_overlay_texture(
            ui,
            overlay.texture.id(),
            projection,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            overlay_source_uv(overlay.region, source_width, source_height),
        );
    }
}

/// Identifies the object prompts among `parts` awaiting selections, and
/// the `tint` they show in, to key their overlay.
fn prompts_key(parts: &[&MaskComponent], tint: Color32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    tint.to_array().hash(&mut hasher);
    for (index, part) in parts.iter().enumerate() {
        let MaskGeometry::Object {
            mask: None,
            strokes,
            brush_size,
            ..
        } = &part.geometry
        else {
            continue;
        };
        if !part.enabled || !part.awaits_object_selection() {
            continue;
        }
        index.hash(&mut hasher);
        brush_size.to_bits().hash(&mut hasher);
        for stroke in strokes {
            stroke.brush_size.to_bits().hash(&mut hasher);
            stroke.positive.hash(&mut hasher);
            for point in &stroke.points {
                point.map(f32::to_bits).hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}
