//! Painting mask overlays, coverage textures and tool hints over the preview.

use super::*;
use crate::app::CoverageKey;
use crate::i18n::tr;

/// The longest edge, in pixels, of the whole photo's coarse coverage. It
/// shows only until the sharp coverage of a newly uncovered part lands.
const WHOLE_COVERAGE_EDGE: u32 = 1024;

impl Preview {
    pub(in crate::ui::preview) fn paint_mask_overlay(
        ui: &Ui,
        app: &mut CalibRawApp,
        layout: PreviewLayout,
    ) {
        let PreviewLayout {
            visible_rect,
            viewport_rect,
            ..
        } = layout;
        let lens_geometry = loaded_lens_geometry(app).cloned();
        let projection = layout.projection(app.develop.geometry, lens_geometry.as_deref());
        // Radial and linear shapes are stored in lens-corrected coordinates.
        let corrected_projection = projection.without_lens();
        let Some(mask_index) = app.masks.stack.selected_mask else {
            return;
        };
        let Some(mask) = app.masks.stack.masks.get(mask_index) else {
            return;
        };
        let selected_component = app.masks.stack.selected_component;
        let neutral = !mask.has_active_edit();
        let accent = selected_component
            .map(mask_component_color)
            .unwrap_or(crate::ui::theme::MASK_ADD);
        let subtract = crate::ui::theme::MASK_SUBTRACT;
        let painter = ui.painter_at(viewport_rect);

        let force_overlay =
            crate::app::preview_visibility::PreviewVisibility::mask_overlay_forced(ui.ctx());
        let steady_target: Option<Option<usize>> = (neutral || force_overlay).then_some(None);
        let hidden_target = if force_overlay { steady_target } else { None };
        let mut coverage_target = steady_target;
        if let Some((started, blink)) = app.masks.overlay_blink {
            let elapsed = started.elapsed().as_secs_f32();
            coverage_target = match blink {
                MaskOverlayBlink::GroupTwice if elapsed < 0.18 => Some(None),
                MaskOverlayBlink::GroupTwice if elapsed < 0.32 => hidden_target,
                MaskOverlayBlink::GroupTwice if elapsed < 0.50 => Some(None),
                MaskOverlayBlink::GroupTwice if elapsed < 0.64 => hidden_target,
                MaskOverlayBlink::ComponentThenGroup if elapsed < 0.22 => {
                    selected_component.map(Some)
                }
                MaskOverlayBlink::ComponentThenGroup if elapsed < 0.35 => hidden_target,
                MaskOverlayBlink::ComponentThenGroup if elapsed < 0.57 => Some(None),
                MaskOverlayBlink::ComponentThenGroup if elapsed < 0.70 => hidden_target,
                _ => {
                    app.masks.overlay_blink = None;
                    steady_target
                }
            };
            if app.masks.overlay_blink.is_some() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(25));
            }
        }
        // A dragged shape follows the pointer off the photo, and its overlay
        // stays with it.
        let cleared = crate::app::canvas_gesture::clears_surfaces(ui.ctx());
        let pointer_editing = ui.input(|input| input.pointer.primary_down())
            && (app.masks.drag.is_some()
                || ui.ctx().pointer_interact_pos().is_some_and(|position| {
                    visible_rect.contains(position)
                        && (cleared || !photo_control_contains(ui.ctx(), position))
                }));
        if pointer_editing {
            let editing_live_mask = selected_component.is_some_and(|index| {
                app.masks.stack.masks[mask_index]
                    .components
                    .get(index)
                    .is_some_and(|component| {
                        component.kind == MaskKind::Object
                            || (app.masks.subject_refinement_active
                                && matches!(
                                    component.kind,
                                    MaskKind::Subject | MaskKind::Background
                                ))
                            || (neutral
                                && !matches!(
                                    component.kind,
                                    MaskKind::Subject | MaskKind::Background
                                ))
                    })
            });
            coverage_target = if editing_live_mask {
                selected_component.map(Some)
            } else {
                hidden_target
            };
        }
        if app.develop_ui.mask_point_color_tab
            && (app.develop_ui.mask_point_color.visualize_range
                || app.develop_ui.mask_point_color.picker_active)
        {
            coverage_target = None;
        }
        if mask.enabled || force_overlay {
            if let Some(component) = coverage_target {
                Self::paint_coverage_texture(ui, app, layout, mask_index, component);
            }
        }

        // A dragged adjustment puts the shape's outline and handles away.
        let guides =
            selected_component.filter(|_| !crate::app::canvas_gesture::hides_guides(ui.ctx()));
        if let Some(component) = guides.and_then(|index| {
            app.masks
                .stack
                .masks
                .get(mask_index)
                .and_then(|mask| mask.components.get(index))
        }) {
            if !component.enabled {
                return;
            }
            // Radial and linear shapes are placed in the corrected image.
            let shape_projection = match component.geometry {
                MaskGeometry::Radial { .. } | MaskGeometry::Linear { .. } => corrected_projection,
                _ => projection,
            };
            paint_shape_guides(&painter, shape_projection, &component.geometry, accent);
        }
        if let Some(component_index) = selected_component.filter(|&index| {
            app.masks
                .stack
                .masks
                .get(mask_index)
                .and_then(|mask| mask.components.get(index))
                .is_some_and(|component| component.kind == MaskKind::Person && component.enabled)
        }) {
            Self::paint_person_highlight(ui, app, layout, projection, mask_index, component_index);
        }

        let refining_subject = app.masks.subject_refinement_active
            && app
                .masks
                .stack
                .selected_component()
                .is_some_and(|component| {
                    matches!(component.kind, MaskKind::Subject | MaskKind::Background)
                        && component.enabled
                });
        if refining_subject {
            // Refine's area tool draws its own prompts, ring and guides.
            Self::paint_area_prompts(ui, app, crate::app::AreaOwner::Refine, layout);
            Self::paint_area_tool(ui, app, crate::app::AreaOwner::Refine, layout);
        } else if let Some(component) = app
            .masks
            .stack
            .selected_component()
            .filter(|component| component.enabled)
        {
            let color = match app.masks.brush_mode {
                BrushMode::Paint => Color32::WHITE,
                BrushMode::Erase => subtract,
            };
            // The feather ring shows only while a setting changes.
            let look = match component.geometry {
                MaskGeometry::Brush {
                    size,
                    feather,
                    opacity_enabled,
                    opacity,
                    ..
                } => Some(BrushLook {
                    size,
                    feather,
                    strength: if opacity_enabled { opacity } else { 1.0 },
                    color,
                    core_color: color.gamma_multiply(0.65),
                    core_at_rest: false,
                }),
                MaskGeometry::Object { brush_size, .. } => Some(BrushLook {
                    size: brush_size,
                    feather: 0.0,
                    strength: 1.0,
                    color,
                    core_color: color,
                    core_at_rest: false,
                }),
                _ => None,
            };
            if let Some(look) = look {
                let pointer = ui
                    .ctx()
                    .pointer_hover_pos()
                    .or_else(|| ui.ctx().pointer_interact_pos());
                paint_brush_ring(ui, &painter, app, layout, projection, pointer, look);
            }
        }
    }

    /// Highlights the person whose chip the mask panel has the pointer over,
    /// else the one under the pointer, whom a click adds or removes: green
    /// when it adds them and red when it removes them. The only person
    /// selected stays on a click, so they show nothing.
    fn paint_person_highlight(
        ui: &Ui,
        app: &mut CalibRawApp,
        layout: PreviewLayout,
        projection: SourceProjection<'_>,
        mask_index: usize,
        component_index: usize,
    ) {
        let from_chip = app.ai.people.hovered.take();
        let Some(analysis) = app.ai.people.analysis.as_ref() else {
            return;
        };
        let selected = app
            .shown_person_choice(mask_index, component_index)
            .map(|choice| analysis.resolve(&choice.anchors))
            .unwrap_or_default();
        let click_color = |person: usize| match (selected.contains(&person), selected.len()) {
            (false, _) => Some(crate::ui::theme::PERSON_ADD),
            (true, 1) => None,
            (true, _) => Some(crate::ui::theme::PERSON_REMOVE),
        };
        let under_pointer = ui
            .ctx()
            .pointer_hover_pos()
            .filter(|position| layout.visible_rect.contains(*position))
            .and_then(|position| editable_source_uv(projection.to_source(position)))
            .and_then(|point| analysis.person_under(point));
        if under_pointer.and_then(click_color).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let Some((person, color)) = from_chip
            .or(under_pointer)
            .and_then(|person| Some((person, click_color(person)?)))
        else {
            return;
        };
        let Some(highlight) = app.person_highlight(ui.ctx(), person, color) else {
            return;
        };
        paint_final_geometry_overlay_texture(
            ui,
            highlight.texture.id(),
            projection,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            highlight.region,
        );
    }

    pub(in crate::ui::preview) fn paint_coverage_texture(
        ui: &Ui,
        app: &mut CalibRawApp,
        layout: PreviewLayout,
        mask_index: usize,
        component_index: Option<usize>,
    ) {
        let PreviewLayout {
            visible_rect,
            source_width,
            source_height,
            ..
        } = layout;
        // Draw parametric-only overlays directly in corrected image space. This
        // preserves exact straight guides and avoids lens inversion on every drag.
        let corrected_space = app.masks.stack.masks.get(mask_index).is_some_and(|mask| {
            let is_parametric = |component: &crate::pipeline::MaskComponent| {
                matches!(
                    component.geometry,
                    MaskGeometry::Radial { .. }
                        | MaskGeometry::Linear { .. }
                        | MaskGeometry::Fullscreen
                )
            };
            component_index.map_or_else(
                || {
                    mask.components
                        .iter()
                        .filter(|component| component.enabled)
                        .all(is_parametric)
                },
                |index| mask.components.get(index).is_some_and(is_parametric),
            )
        });
        let lens_geometry = loaded_lens_geometry(app)
            .cloned()
            .filter(|_| !corrected_space);
        let visible_uv = if corrected_space {
            layout
                .projection(app.develop.geometry, None)
                .visible_source_uv(visible_rect)
        } else if crate::app::canvas_gesture::uncovers_canvas(ui.ctx()) {
            // The stroke may be on parts of the photo the tool surfaces
            // covered, beyond the region the preview renders.
            layout
                .projection(app.develop.geometry, lens_geometry.as_deref())
                .visible_source_uv(visible_rect)
        } else {
            app.preview.visible_uv
        };
        let primary_down = ui.input(|input| input.pointer.primary_down());
        let margin = app.masks.stack.raster_margin_pixels_for_layer(
            mask_index,
            component_index,
            source_width,
            source_height,
        );
        let raster_region = |margin| {
            overlay_raster_region(
                visible_uv,
                source_width,
                source_height,
                visible_rect,
                physical_pixels_per_point(ui.ctx()),
                margin,
            )
        };
        let in_view = raster_region(0);
        let region = mask_overlay_raster_region(
            raster_region(margin),
            app.masks.interaction_dirty_layer,
            primary_down,
        );
        let key = CoverageKey {
            mask_index,
            component_index,
            revision: app.masks.overlay_revision,
            region,
            full_size: [source_width, source_height],
            corrected_space,
        };

        let ctx = ui.ctx();
        app.masks.coverage.poll(ctx, key);
        // A shape being dragged or painted follows the pointer every frame;
        // its region is small while the pointer is down
        // (`mask_overlay_raster_region`). Any other draw covers the canvas at
        // its physical resolution, which takes a phone tens to hundreds of
        // milliseconds even for closed-form radial and linear coverage, and
        // the region changes every frame while the photo moves (the tool
        // sheet opening or closing), so it is drawn on a worker and the frame
        // does not wait for it.
        let live = app.masks.interaction_dirty_layer.is_some() && primary_down;
        if live {
            if !app.masks.coverage.has(key) {
                let image = draw_coverage(&app.masks.stack, key, lens_geometry.as_deref());
                app.masks.coverage.set(ctx, key, image);
            }
        } else {
            // A zoom or pan has uncovered parts of the photo the texture does
            // not reach: the coarse coverage fills them, so it goes first.
            // Otherwise it is drawn once the view's is there, ready for that,
            // but not between the blinks of a selection, which it would delay.
            let uncovered = app
                .masks
                .coverage
                .shown_region(key)
                .is_some_and(|shown| !shown.covers(in_view));
            let has_view = app.masks.coverage.has(key);
            let idle = has_view && !primary_down && app.masks.overlay_blink.is_none();
            let whole = !app.masks.coverage.has_whole(key) && (uncovered || idle);
            if whole || !has_view {
                // The stack's mask images are shared (`MaskImage::pixels`), so
                // the worker's copy is cheap.
                let masks = app.masks.stack.clone();
                if whole {
                    let key = key.whole_photo(WHOLE_COVERAGE_EDGE);
                    app.masks.coverage.request_whole(ctx, key, move || {
                        draw_coverage(&masks, key, lens_geometry.as_deref())
                    });
                } else {
                    app.masks.coverage.request(ctx, key, move || {
                        draw_coverage(&masks, key, lens_geometry.as_deref())
                    });
                }
            }
        }

        // The texture on screen until the draw lands: the same coverage, of
        // an older revision or region, painted over the region it covers.
        let tint = app.preferences.mask_overlay_tint.color();
        let shown = app.masks.coverage.texture(key, tint);
        let whole = shown
            .is_none_or(|(_, shown)| !shown.region.covers(in_view))
            .then(|| app.masks.coverage.whole(key, tint))
            .flatten();
        let paint = |texture, corrected_space: bool, texture_uv, source_uv| {
            let lens = if corrected_space {
                None
            } else {
                loaded_lens_geometry(app).map(Arc::as_ref)
            };
            paint_final_geometry_overlay_texture(
                ui,
                texture,
                layout.projection(app.develop.geometry, lens),
                texture_uv,
                source_uv,
            );
        };
        // Two translucent overlays must not overlap: the coarse one goes
        // around the view's, or replaces it where that is of an older
        // revision.
        let shown = shown.filter(|(_, shown)| whole.is_none() || shown.same_coverage(key));
        let shown_uv = shown.map(|(_, shown)| {
            overlay_source_uv(shown.region, shown.full_size[0], shown.full_size[1])
        });
        if let Some(whole) = whole {
            for part in uv_around(shown_uv) {
                // The coarse texture spans the photo, so its UV is the source's.
                let texture_uv =
                    Rect::from_min_max(Pos2::new(part[0], part[1]), Pos2::new(part[2], part[3]));
                paint(whole, key.corrected_space, texture_uv, part);
            }
        }
        if let Some(((texture, shown), source_uv)) = shown.zip(shown_uv) {
            paint(
                texture,
                shown.corrected_space,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                source_uv,
            );
        }
    }

    pub(in crate::ui::preview) fn paint_tool_hint(
        ui: &Ui,
        app: &CalibRawApp,
        layout: PreviewLayout,
    ) {
        let Some(kind) = app.masks.active_tool else {
            return;
        };
        let text = match kind {
            MaskKind::Subject | MaskKind::Background if app.masks.subject_refinement_active => {
                match (app.masks.refine_tool, app.masks.brush_mode) {
                    (crate::app::AreaTool::Brush, BrushMode::Paint) => tr("Refine: paint subject"),
                    (crate::app::AreaTool::Brush, BrushMode::Erase) => {
                        tr("Refine: subtract subject / paint background")
                    }
                    (tool, _) => match Self::area_tool_hint(tool) {
                        Some(hint) => hint,
                        None => return,
                    },
                }
            }
            MaskKind::Brush => return,
            MaskKind::Object
                if app
                    .masks
                    .stack
                    .selected_component()
                    .is_some_and(|component| {
                        matches!(&component.geometry, MaskGeometry::Object { mask: None, .. })
                    }) =>
            {
                tr("Paint through the middle of the object part")
            }
            MaskKind::Radial
                if !app
                    .masks
                    .stack
                    .selected_component()
                    .is_some_and(|component| component.geometry.is_initialized()) =>
            {
                tr("Drag from the center to create a radial gradient")
            }
            MaskKind::Linear
                if !app
                    .masks
                    .stack
                    .selected_component()
                    .is_some_and(|component| component.geometry.is_initialized()) =>
            {
                tr("Drag across the image to create a linear gradient")
            }
            MaskKind::Path => {
                tr("Click to add points · drag to curve · Alt/Option-drag a point for handles")
            }
            MaskKind::ColorRange
                if !app
                    .masks
                    .stack
                    .selected_component()
                    .is_some_and(|component| {
                        matches!(
                            &component.geometry,
                            MaskGeometry::ColorRange { sampled: true, .. }
                        )
                    }) =>
            {
                tr("Drag on the image to sample a color")
            }
            _ => return,
        };
        layout.paint_status_chip(ui, text);
    }
}

/// The photo's source UV outside `hole`, as rectangles that do not overlap;
/// all of it without a hole.
fn uv_around(hole: Option<[f32; 4]>) -> impl Iterator<Item = [f32; 4]> {
    let [left, top, right, bottom] = hole.unwrap_or([1.0; 4]);
    [
        [0.0, 0.0, 1.0, top],
        [0.0, bottom, 1.0, 1.0],
        [0.0, top, left, bottom],
        [right, top, 1.0, bottom],
    ]
    .into_iter()
    .filter(|[left, top, right, bottom]| right > left && bottom > top)
}

/// The coverage `key` asks for, drawn from `masks`.
fn draw_coverage(
    masks: &crate::pipeline::MaskStack,
    key: CoverageKey,
    lens: Option<&LensGeometryMap>,
) -> egui::ColorImage {
    let CoverageKey {
        mask_index,
        component_index,
        region,
        full_size,
        ..
    } = key;
    let extent = [region.texture_width, region.texture_height];
    let source_region = [
        region.source_x,
        region.source_y,
        region.source_width,
        region.source_height,
    ];
    let rgba = if let Some(component_index) = component_index {
        let coverage = masks.rasterize_component_region(
            mask_index,
            component_index,
            extent,
            source_region,
            full_size,
            lens,
        );
        coverage_rgba(coverage, mask_component_color(component_index))
    } else {
        group_coverage_rgba(masks, mask_index, extent, source_region, full_size, lens)
    };
    egui::ColorImage::from_rgba_unmultiplied(
        [
            region.texture_width as usize,
            region.texture_height as usize,
        ],
        &rgba,
    )
}
