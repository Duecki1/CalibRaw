use super::super::viewport::PreviewViewport;
use super::super::*;
use crate::app::{
    BrushDrag, BrushDragAction, BrushHud, BrushSetting, BrushStrokeSamples, FEATHER_DRAG_POINTS,
};

const DAB_SPACING_RADIUS_FRACTION: f32 = 0.22;
const MIN_DAB_SPACING_PX: f32 = 0.85;
const MAX_DAB_SPACING_PX: f32 = 24.0;
pub(super) const STANDARD_BRUSH_MINIMUM_SPACING_FRACTION: f32 = 0.80;
pub(super) const OBJECT_BRUSH_MINIMUM_SPACING_FRACTION: f32 = 0.75;

pub(super) fn sample_brush_stroke(
    projection: SourceProjection<'_>,
    pointer: Pos2,
    tool_size: f32,
    preview_zoom: f32,
    image_relative_size: bool,
    previous: &mut Option<[f32; 2]>,
    minimum_spacing_fraction: f32,
) -> Option<BrushStrokeSamples> {
    let Some(uv) = editable_source_uv(projection.to_source(pointer)) else {
        *previous = None;
        return None;
    };
    let dab_size = zoom_scaled_brush_size(tool_size, preview_zoom, image_relative_size);
    let first = previous.is_none();
    if first {
        return Some(BrushStrokeSamples {
            uv,
            dab_size,
            first: true,
            samples: vec![uv],
        });
    }

    let previous = (*previous).unwrap_or(uv);
    let previous_screen = projection.to_screen(previous);
    let distance_px = pointer.distance(previous_screen);
    let radius_px = projection.brush_radius(uv, dab_size);
    let samples = interpolated_brush_samples(
        previous,
        uv,
        distance_px,
        radius_px,
        minimum_spacing_fraction,
    );
    Some(BrushStrokeSamples {
        uv,
        dab_size,
        first: false,
        samples,
    })
}

fn interpolated_brush_samples(
    previous: [f32; 2],
    current: [f32; 2],
    distance_px: f32,
    radius_px: f32,
    minimum_spacing_fraction: f32,
) -> Vec<[f32; 2]> {
    let spacing_px =
        (radius_px * DAB_SPACING_RADIUS_FRACTION).clamp(MIN_DAB_SPACING_PX, MAX_DAB_SPACING_PX);
    if distance_px < spacing_px * minimum_spacing_fraction {
        return Vec::new();
    }
    let steps = (distance_px / spacing_px).ceil().max(1.0) as usize;
    let dx = current[0] - previous[0];
    let dy = current[1] - previous[1];
    (1..=steps)
        .map(|step| {
            let t = step as f32 / steps as f32;
            [previous[0] + dx * t, previous[1] + dy * t]
        })
        .collect()
}

/// How strongly the brush preview fills its core at full opacity or flow.
const FILL_ALPHA: f32 = 0.35;
/// Points a brush drag moves before it settles on size or feather.
const AXIS_LOCK_POINTS: f32 = 4.0;
/// The smallest ring a brush drag shrinks to, in points.
const MIN_RING_RADIUS: f32 = 1.0;

/// How a tool's brush ring looks.
pub(super) struct BrushLook {
    /// The size setting: a fraction of the shorter source edge, before zoom
    /// compensation.
    pub(super) size: f32,
    /// The share of the radius over which the edge fades, 0–1; 0 for a hard
    /// brush.
    pub(super) feather: f32,
    /// How much one stroke applies, 0–1: its opacity or flow.
    pub(super) strength: f32,
    pub(super) color: Color32,
    /// The colour of the ring around the brush's opaque core.
    pub(super) core_color: Color32,
    /// Whether that ring shows while no setting changes.
    pub(super) core_at_rest: bool,
}

/// Where a brush ring was painted: its centre in normalized source
/// coordinates, the brush size after zoom compensation, and whether it is
/// under the pointer rather than where a setting is being changed.
pub(super) struct PaintedRing {
    pub(super) uv: [f32; 2],
    pub(super) dab_size: f32,
    pub(super) under_pointer: bool,
}

/// Paints the brush ring of a tool with `painter`, under `pointer` if it is
/// over the photo. While a setting changes, the ring shows where it is set:
/// a brush drag holds it where the press began, a dragged Size, Feather or
/// Opacity slider shows it at the photo's centre, and a key shows it under
/// the pointer, or at the centre when the pointer is off the photo. It is
/// then filled with the brush's opaque core and fading edge, as strong as
/// its opacity or flow, and the key or the drag also gets a readout of the
/// value beside it.
pub(super) fn paint_brush_ring(
    ui: &Ui,
    painter: &egui::Painter,
    app: &CalibRawApp,
    layout: PreviewLayout,
    projection: SourceProjection<'_>,
    pointer: Option<Pos2>,
    look: BrushLook,
) -> Option<PaintedRing> {
    let ctx = ui.ctx();
    let visible = layout.visible_rect;
    let hud = app.brush_hud(ctx.input(|input| input.time));
    let slider_dragged = crate::app::canvas_gesture::centres_brush_ring(ctx);
    let (center, under_pointer) = match hud {
        Some(BrushHud {
            anchor: Some(anchor),
            ..
        }) => (anchor, false),
        _ if slider_dragged => (visible.center(), false),
        Some(_) => pointer
            .filter(|position| {
                visible.contains(*position) && !photo_control_contains(ctx, *position)
            })
            .map_or((visible.center(), false), |position| (position, true)),
        None => (pointer?, true),
    };
    if !visible.contains(center) {
        return None;
    }
    let uv = editable_source_uv(projection.to_source(center))?;
    let dab_size = zoom_scaled_brush_size(
        look.size,
        app.preview.zoom,
        app.preferences.image_relative_brush_size,
    );
    let preview = match hud {
        Some(hud) if hud.anchor.is_some() || !slider_dragged => hud.opacity,
        _ if slider_dragged => 1.0,
        _ => 0.0,
    };
    let core_size = dab_size * (1.0 - look.feather.clamp(0.0, 1.0));
    if preview > 0.0 {
        paint_brush_fill(
            painter,
            projection,
            uv,
            [core_size, dab_size],
            look.color
                .gamma_multiply(FILL_ALPHA * look.strength.clamp(0.0, 1.0) * preview),
        );
    }
    painter.add(Shape::line(
        projection.brush_outline(uv, dab_size, 64),
        Stroke::new(1.5, look.color),
    ));
    if look.feather > 0.0 && core_size > dab_size * 0.04 && (look.core_at_rest || preview > 0.0) {
        painter.add(Shape::line(
            projection.brush_outline(uv, core_size, 64),
            Stroke::new(1.0, look.core_color),
        ));
    }
    // A dragged slider shows its own value.
    let readout = hud
        .filter(|hud| hud.anchor.is_some() || !slider_dragged)
        .and_then(|hud| Some((app.brush_readout(hud.setting)?, hud.opacity)));
    if let Some((text, opacity)) = readout {
        let radius = projection.brush_radius(uv, dab_size);
        paint_brush_readout(ui, layout, center, radius, &text, opacity);
    }
    Some(PaintedRing {
        uv,
        dab_size,
        under_pointer,
    })
}

/// Fills the brush, from `sizes[0]` (its opaque core) to `sizes[1]` (its
/// edge), with `core` fading to nothing at the edge.
fn paint_brush_fill(
    painter: &egui::Painter,
    projection: SourceProjection<'_>,
    uv: [f32; 2],
    sizes: [f32; 2],
    core: Color32,
) {
    if core.a() == 0 {
        return;
    }
    // Both outlines have the same points, one per angle, closing on the first.
    let inner = projection.brush_outline(uv, sizes[0], 64);
    let outer = projection.brush_outline(uv, sizes[1], 64);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(projection.to_screen(uv), core);
    for (inner, outer) in inner.iter().zip(&outer) {
        mesh.colored_vertex(*inner, core);
        mesh.colored_vertex(*outer, Color32::TRANSPARENT);
    }
    let rim = |index: usize| 1 + 2 * index as u32;
    for index in 0..inner.len().min(outer.len()).saturating_sub(1) {
        let (inner, outer) = (rim(index), rim(index) + 1);
        let (next_inner, next_outer) = (rim(index + 1), rim(index + 1) + 1);
        mesh.add_triangle(0, inner, next_inner);
        mesh.add_triangle(inner, outer, next_outer);
        mesh.add_triangle(inner, next_outer, next_inner);
    }
    painter.add(Shape::mesh(mesh));
}

/// The value being set, in a pill beside the ring of `radius` points around
/// `center`, inside the visible photo where it fits.
fn paint_brush_readout(
    ui: &Ui,
    layout: PreviewLayout,
    center: Pos2,
    radius: f32,
    text: &str,
    opacity: f32,
) {
    const GAP: f32 = 10.0;
    let padding = egui::vec2(8.0, 4.0);
    let mut painter = ui.painter_at(layout.viewport_rect);
    painter.multiply_opacity(opacity);
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(13.0),
        Color32::WHITE,
    );
    let size = galley.size() + 2.0 * padding;
    let visible = layout.visible_rect;
    let mut left = center.x + radius + GAP;
    if left + size.x > visible.right() {
        left = center.x - radius - GAP - size.x;
    }
    let left = left.clamp(
        visible.left(),
        (visible.right() - size.x).max(visible.left()),
    );
    let top = (center.y - size.y * 0.5).clamp(
        visible.top(),
        (visible.bottom() - size.y).max(visible.top()),
    );
    let rect = Rect::from_min_size(egui::pos2(left, top), size);
    painter.rect_filled(rect, size.y * 0.5, Color32::from_black_alpha(170));
    painter.galley(rect.min + padding, galley, Color32::WHITE);
}

/// What the brush drag reads each frame.
pub(crate) struct BrushDragInput<'a> {
    drag: Option<BrushDrag>,
    /// The size and feather of the brush in use, in percent; no feather for
    /// a brush without one.
    brush: Option<(f32, Option<f32>)>,
    geometry: GeometryTransform,
    lens_geometry: Option<&'a LensGeometryMap>,
    zoom: f32,
    image_relative_brush_size: bool,
}

impl<'a> BrushDragInput<'a> {
    pub(crate) fn of(app: &'a CalibRawApp) -> Self {
        let brush = app.active_brush().and_then(|brush| {
            Some((
                app.brush_percent(brush, BrushSetting::Size)?,
                app.brush_percent(brush, BrushSetting::Feather),
            ))
        });
        Self {
            drag: app.preview.brush_adjust.drag,
            brush,
            geometry: app.develop.geometry,
            lens_geometry: loaded_lens_geometry(app).map(Arc::as_ref),
            zoom: app.preview.zoom,
            image_relative_brush_size: app.preferences.image_relative_brush_size,
        }
    }
}

/// The brush drag's actions this frame, and whether it holds the pointer,
/// through the frame of its release: the canvas tool, the pan and the photo
/// menu then see none of its presses.
#[derive(Default)]
pub(crate) struct BrushDragOutput {
    pub(crate) actions: Vec<BrushDragAction>,
    pub(crate) holds_pointer: bool,
}

impl Preview {
    /// The brush drag: the right button held on the photo while a brush is in
    /// use, or Ctrl+Alt (Control+Option on macOS) with the left, as in
    /// Photoshop and Capture One. Moving sideways sets the size, the ring's
    /// edge following the pointer; moving up raises the feather and down
    /// lowers it. The first few points of movement pick one of the two for
    /// the rest of the drag, so a slight wobble changes nothing else.
    ///
    /// The right button begins the drag only once its press can no longer be
    /// a click, by moving or by being held, so a right-click still opens the
    /// photo menu or sets the retouch source. With Ctrl+Alt the drag begins
    /// on the press, before the stroke it would otherwise paint.
    pub(crate) fn brush_drag(
        ui: &Ui,
        input: &BrushDragInput<'_>,
        viewport: &PreviewViewport,
    ) -> BrushDragOutput {
        let ctx = ui.ctx();
        let mut actions = Vec::new();
        if let Some(drag) = input.drag {
            let (down, pointer) = ui.input(|input| {
                (
                    input.pointer.button_down(drag.button),
                    input.pointer.latest_pos(),
                )
            });
            if !down || input.brush.is_none() {
                actions.push(BrushDragAction::End);
            } else if let Some(pointer) = pointer {
                let delta = pointer - drag.anchor;
                let axis = drag.axis.or_else(|| {
                    (delta.length() > AXIS_LOCK_POINTS).then(|| {
                        if drag.feather.is_some() && delta.y.abs() > delta.x.abs() {
                            BrushSetting::Feather
                        } else {
                            BrushSetting::Size
                        }
                    })
                });
                if let Some(axis) = axis {
                    if drag.axis.is_none() {
                        actions.push(BrushDragAction::Lock(axis));
                    }
                    let percent = match axis {
                        BrushSetting::Feather => {
                            drag.feather.unwrap_or(0.0) - delta.y / FEATHER_DRAG_POINTS * 100.0
                        }
                        _ => drag.size * (drag.radius + delta.x).max(MIN_RING_RADIUS) / drag.radius,
                    };
                    actions.push(BrushDragAction::Set(axis, percent));
                }
                ctx.set_cursor_icon(if axis == Some(BrushSetting::Feather) {
                    egui::CursorIcon::ResizeVertical
                } else {
                    egui::CursorIcon::ResizeHorizontal
                });
            }
            return BrushDragOutput {
                actions,
                holds_pointer: true,
            };
        }

        let Some((size, feather)) = input.brush else {
            return BrushDragOutput::default();
        };
        if viewport.navigating() {
            return BrushDragOutput::default();
        }
        let press = ui.input(|input| {
            if input.any_touches() {
                return None;
            }
            let pointer = &input.pointer;
            let origin = pointer.press_origin()?;
            let modifiers = input.modifiers;
            if modifiers.alt
                && modifiers.ctrl
                && pointer.button_pressed(egui::PointerButton::Primary)
            {
                return Some((egui::PointerButton::Primary, origin));
            }
            let right_held = pointer.button_down(egui::PointerButton::Secondary)
                && !pointer.primary_down()
                && !pointer.could_any_button_be_click();
            right_held.then_some((egui::PointerButton::Secondary, origin))
        });
        let Some((button, origin)) = press else {
            return BrushDragOutput::default();
        };
        let layout = viewport.layout();
        let on_photo = layout.visible_rect.contains(origin)
            && !photo_control_contains(ctx, origin)
            && ctx.layer_id_at(origin) == Some(ui.layer_id());
        let projection = layout.projection(input.geometry, input.lens_geometry);
        let Some(uv) = editable_source_uv(projection.to_source(origin)).filter(|_| on_photo) else {
            return BrushDragOutput::default();
        };
        let dab_size =
            zoom_scaled_brush_size(size / 100.0, input.zoom, input.image_relative_brush_size);
        actions.push(BrushDragAction::Begin(BrushDrag {
            anchor: origin,
            button,
            size,
            feather,
            radius: projection.brush_radius(uv, dab_size).max(MIN_RING_RADIUS),
            axis: None,
        }));
        BrushDragOutput {
            actions,
            holds_pointer: true,
        }
    }
}
