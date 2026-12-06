//! Pointer edits of one shape's geometry, shared by the mask tool and the
//! area tools: brush dabs, radial and linear handles, path points and
//! object prompt strokes. Positions are normalized source coordinates.

use super::*;
use crate::pipeline::{BrushDab, ObjectStroke, PathPoint, MAX_PATH_POINTS};
use crate::ui::preview::{shortest_angle_delta, source_angle_from};

/// Upper bound on dabs in one brush component and on points in one object stroke.
/// Every change re-rasterizes all of a component's dabs and each undo step keeps
/// its own copy of them, so memory-constrained platforms get the lower bound.
pub(super) const MAX_STROKE_POINTS: usize = if PlatformCaps::CURRENT.constrained_memory() {
    16_384
} else {
    32_768
};

/// What one frame's brush samples did to a brush component.
pub(super) struct BrushPaint {
    /// At least one dab was added.
    pub(super) painted: bool,
    /// A sample was dropped because the component holds `MAX_STROKE_POINTS` dabs.
    pub(super) full: bool,
}

pub(super) fn paint_brush_dabs(
    geometry: &mut MaskGeometry,
    brush_mode: BrushMode,
    stroke: &BrushStrokeSamples,
) -> BrushPaint {
    let MaskGeometry::Brush {
        feather,
        opacity_enabled,
        opacity: brush_opacity,
        stroke_starts,
        dabs,
        ..
    } = geometry
    else {
        return BrushPaint {
            painted: false,
            full: false,
        };
    };
    let opacity = brush_mode.dab_opacity(*opacity_enabled, *brush_opacity);
    if stroke.first && !stroke.samples.is_empty() && dabs.len() < MAX_STROKE_POINTS {
        stroke_starts.push(dabs.len());
    }
    let room = MAX_STROKE_POINTS.saturating_sub(dabs.len());
    let painted = room > 0 && !stroke.samples.is_empty();
    dabs.extend(stroke.samples.iter().take(room).map(|&center| BrushDab {
        center,
        opacity,
        size: stroke.dab_size,
        feather: *feather,
    }));
    BrushPaint {
        painted,
        full: stroke.samples.len() > room,
    }
}

pub(super) fn drag_radial(
    geometry: &mut MaskGeometry,
    drag: Option<MaskDragState>,
    uv: [f32; 2],
    (source_width, source_height): (u32, u32),
) -> bool {
    let MaskGeometry::Radial {
        center,
        radius,
        rotation,
        initialized,
        ..
    } = geometry
    else {
        return false;
    };
    match drag {
        Some(MaskDragState::Create(origin)) => {
            let mut rx = (uv[0] - origin[0]).abs();
            let mut ry = (uv[1] - origin[1]).abs();
            if rx < 0.01 && ry >= 0.01 {
                rx = ry * 0.66;
            }
            if ry < 0.01 && rx >= 0.01 {
                ry = rx * 0.66;
            }
            *center = origin;
            *radius = [rx.max(0.005), ry.max(0.005)];
            *rotation = 0.0;
            *initialized = rx > 0.008 || ry > 0.008;
            true
        }
        Some(MaskDragState::MoveRadial {
            pointer: origin,
            center: original_center,
        }) => {
            center[0] = original_center[0] + uv[0] - origin[0];
            center[1] = original_center[1] + uv[1] - origin[1];
            true
        }
        Some(MaskDragState::ResizeRadial { axis }) => {
            let dx = (uv[0] - center[0]) * source_width.max(1) as f32;
            let dy = (uv[1] - center[1]) * source_height.max(1) as f32;
            let cos_r = rotation.cos();
            let sin_r = rotation.sin();
            if axis == 0 {
                radius[0] =
                    ((cos_r * dx + sin_r * dy).abs() / source_width.max(1) as f32).max(0.005);
            } else {
                radius[1] =
                    ((-sin_r * dx + cos_r * dy).abs() / source_height.max(1) as f32).max(0.005);
            }
            true
        }
        Some(MaskDragState::RotateRadial {
            pointer_angle,
            rotation: original_rotation,
        }) => {
            let current_angle = source_angle_from(*center, uv, source_width, source_height);
            *rotation = original_rotation + shortest_angle_delta(pointer_angle, current_angle);
            true
        }
        _ => false,
    }
}

pub(super) fn drag_linear(
    geometry: &mut MaskGeometry,
    drag: Option<MaskDragState>,
    uv: [f32; 2],
    (source_width, source_height): (u32, u32),
) -> bool {
    let MaskGeometry::Linear {
        start,
        end,
        initialized,
        ..
    } = geometry
    else {
        return false;
    };
    match drag {
        Some(MaskDragState::Create(origin)) => {
            *start = origin;
            *end = uv;
            let dx = end[0] - start[0];
            let dy = end[1] - start[1];
            *initialized = dx * dx + dy * dy > 0.000_025;
            true
        }
        Some(MaskDragState::LinearStart) => {
            *start = uv;
            true
        }
        Some(MaskDragState::LinearEnd) => {
            *end = uv;
            true
        }
        Some(MaskDragState::MoveLinear {
            pointer: origin,
            start: original_start,
            end: original_end,
        }) => {
            let dx = uv[0] - origin[0];
            let dy = uv[1] - origin[1];
            *start = [original_start[0] + dx, original_start[1] + dy];
            *end = [original_end[0] + dx, original_end[1] + dy];
            true
        }
        Some(MaskDragState::RotateLinear {
            pointer_angle,
            start: original_start,
            end: original_end,
        }) => {
            let midpoint = [
                (original_start[0] + original_end[0]) * 0.5,
                (original_start[1] + original_end[1]) * 0.5,
            ];
            let vector_x = (original_end[0] - original_start[0]) * source_width.max(1) as f32;
            let vector_y = (original_end[1] - original_start[1]) * source_height.max(1) as f32;
            let original_angle = vector_y.atan2(vector_x);
            let current_angle = source_angle_from(midpoint, uv, source_width, source_height);
            let angle = original_angle + shortest_angle_delta(pointer_angle, current_angle);
            let half_length = (vector_x * vector_x + vector_y * vector_y).sqrt() * 0.5;
            let half_x = angle.cos() * half_length;
            let half_y = angle.sin() * half_length;
            *start = [
                midpoint[0] - half_x / source_width.max(1) as f32,
                midpoint[1] - half_y / source_height.max(1) as f32,
            ];
            *end = [
                midpoint[0] + half_x / source_width.max(1) as f32,
                midpoint[1] + half_y / source_height.max(1) as f32,
            ];
            true
        }
        _ => false,
    }
}

pub(super) fn drag_path(
    points: &mut Vec<PathPoint>,
    drag: Option<MaskDragState>,
    uv: [f32; 2],
    (source_width, source_height): (u32, u32),
) -> bool {
    let mut changed = false;
    match drag {
        Some(MaskDragState::AddPathPoint { index, anchor }) => {
            if index == points.len() && points.len() < MAX_PATH_POINTS {
                points.push(PathPoint::corner(anchor));
                changed = true;
            }
            if let Some(point) = points.get_mut(index) {
                let dx = uv[0] - anchor[0];
                let dy = uv[1] - anchor[1];
                let px = dx * source_width.max(1) as f32;
                let py = dy * source_height.max(1) as f32;
                if px * px + py * py >= 9.0 {
                    changed |= set_symmetric_handles(point, [dx, dy]);
                }
            }
        }
        Some(MaskDragState::MovePathPoint { index }) => {
            if let Some(point) = points.get_mut(index) {
                if point.position != uv {
                    point.position = uv;
                    changed = true;
                }
            }
        }
        Some(MaskDragState::MovePathHandle { index, outgoing }) => {
            if let Some(point) = points.get_mut(index) {
                let offset = [uv[0] - point.position[0], uv[1] - point.position[1]];
                let target = if outgoing {
                    &mut point.handle_out
                } else {
                    &mut point.handle_in
                };
                if *target != offset {
                    *target = offset;
                    changed = true;
                }
            }
        }
        Some(MaskDragState::CreatePathHandles { index }) => {
            if let Some(point) = points.get_mut(index) {
                let offset = [uv[0] - point.position[0], uv[1] - point.position[1]];
                changed |= set_symmetric_handles(point, offset);
            }
        }
        _ => {}
    }
    changed
}

/// Mirror the incoming handle of a smooth point about its anchor.
fn set_symmetric_handles(point: &mut PathPoint, outgoing: [f32; 2]) -> bool {
    let incoming = [-outgoing[0], -outgoing[1]];
    if point.handle_in == incoming && point.handle_out == outgoing {
        return false;
    }
    point.handle_in = incoming;
    point.handle_out = outgoing;
    true
}

pub(super) fn extend_object_strokes(
    strokes: &mut Vec<ObjectStroke>,
    stroke: &BrushStrokeSamples,
) -> bool {
    if stroke.first {
        let Some(&first) = stroke.samples.first() else {
            return false;
        };
        strokes.push(ObjectStroke {
            points: vec![first],
            positive: true,
            brush_size: stroke.dab_size,
        });
        return true;
    }
    let Some(object_stroke) = strokes.last_mut() else {
        return false;
    };
    let before = object_stroke.points.len();
    for &point in &stroke.samples {
        if object_stroke.points.len() >= MAX_STROKE_POINTS {
            break;
        }
        object_stroke.points.push(point);
    }
    object_stroke.points.len() != before
}
