//! Crop handles: hit testing, cursors and aspect-constrained dragging.

use super::*;

pub(in crate::ui::preview) fn crop_handle_points(rect: Rect) -> [Pos2; 8] {
    [
        rect.left_top(),
        rect.right_top(),
        rect.left_bottom(),
        rect.right_bottom(),
        Pos2::new(rect.center().x, rect.top()),
        Pos2::new(rect.center().x, rect.bottom()),
        Pos2::new(rect.left(), rect.center().y),
        Pos2::new(rect.right(), rect.center().y),
    ]
}

/// The crop handle under `pointer`: corners first, then anywhere along an
/// edge, then the interior. Grab zones shrink on small crops so the interior
/// stays reachable for moving.
pub(in crate::ui::preview) fn crop_handle_at(
    rect: Rect,
    pointer: Pos2,
    radius: f32,
) -> Option<CropHandle> {
    let radius = radius.min(rect.width().min(rect.height()) * 0.3).max(6.0);
    let corners = [
        (CropHandle::TopLeft, rect.left_top()),
        (CropHandle::TopRight, rect.right_top()),
        (CropHandle::BottomLeft, rect.left_bottom()),
        (CropHandle::BottomRight, rect.right_bottom()),
    ];
    if let Some((handle, _)) = corners
        .into_iter()
        .map(|(handle, point)| (handle, point.distance(pointer)))
        .filter(|(_, distance)| *distance <= radius)
        .min_by(|a, b| a.1.total_cmp(&b.1))
    {
        return Some(handle);
    }
    let within_x = (rect.left()..=rect.right()).contains(&pointer.x);
    let within_y = (rect.top()..=rect.bottom()).contains(&pointer.y);
    let edges = [
        (CropHandle::Top, (pointer.y - rect.top()).abs(), within_x),
        (
            CropHandle::Bottom,
            (pointer.y - rect.bottom()).abs(),
            within_x,
        ),
        (CropHandle::Left, (pointer.x - rect.left()).abs(), within_y),
        (
            CropHandle::Right,
            (pointer.x - rect.right()).abs(),
            within_y,
        ),
    ];
    if let Some((handle, _, _)) = edges
        .into_iter()
        .filter(|(_, distance, within)| *within && *distance <= radius)
        .min_by(|a, b| a.1.total_cmp(&b.1))
    {
        return Some(handle);
    }
    rect.contains(pointer).then_some(CropHandle::Move)
}

/// The pointer shape for hovering or dragging a crop handle on screen.
pub(in crate::ui::preview) fn crop_handle_cursor(handle: CropHandle) -> egui::CursorIcon {
    match handle {
        CropHandle::Move => egui::CursorIcon::Move,
        CropHandle::Left | CropHandle::Right => egui::CursorIcon::ResizeHorizontal,
        CropHandle::Top | CropHandle::Bottom => egui::CursorIcon::ResizeVertical,
        CropHandle::TopLeft | CropHandle::BottomRight => egui::CursorIcon::ResizeNwSe,
        CropHandle::TopRight | CropHandle::BottomLeft => egui::CursorIcon::ResizeNeSw,
    }
}

pub(in crate::ui::preview) fn sanitize_dragged_crop(
    mut crop: [f32; 4],
    handle: CropHandle,
) -> [f32; 4] {
    let min = GeometryTransform::MIN_CROP_EXTENT;
    match handle {
        CropHandle::Left | CropHandle::TopLeft | CropHandle::BottomLeft => {
            crop[0] = crop[0].clamp(0.0, crop[2] - min);
        }
        CropHandle::Right | CropHandle::TopRight | CropHandle::BottomRight => {
            crop[2] = crop[2].clamp(crop[0] + min, 1.0);
        }
        _ => {}
    }
    match handle {
        CropHandle::Top | CropHandle::TopLeft | CropHandle::TopRight => {
            crop[1] = crop[1].clamp(0.0, crop[3] - min);
        }
        CropHandle::Bottom | CropHandle::BottomLeft | CropHandle::BottomRight => {
            crop[3] = crop[3].clamp(crop[1] + min, 1.0);
        }
        _ => {}
    }
    crop
}

pub(in crate::ui::preview) fn is_crop_corner(handle: CropHandle) -> bool {
    matches!(
        handle,
        CropHandle::TopLeft
            | CropHandle::TopRight
            | CropHandle::BottomLeft
            | CropHandle::BottomRight
    )
}

pub(in crate::ui::preview) fn constrain_crop_corner_aspect(
    app: &CalibRawApp,
    original_crop: [f32; 4],
    pointer: [f32; 2],
    handle: CropHandle,
) -> Option<[f32; 4]> {
    let raw = app.develop.loaded_raw.as_ref()?;
    let normalized_ratio = app
        .develop
        .geometry
        .normalized_crop_aspect(raw.width, raw.height)?;

    let (anchor_x, anchor_y, x_sign, y_sign) = match handle {
        CropHandle::TopLeft => (original_crop[2], original_crop[3], -1.0, -1.0),
        CropHandle::TopRight => (original_crop[0], original_crop[3], 1.0, -1.0),
        CropHandle::BottomLeft => (original_crop[2], original_crop[1], -1.0, 1.0),
        CropHandle::BottomRight => (original_crop[0], original_crop[1], 1.0, 1.0),
        _ => return None,
    };

    let desired_width = (pointer[0] - anchor_x).abs();
    let desired_height = (pointer[1] - anchor_y).abs();

    let inv_ratio = 1.0 / normalized_ratio;
    let projected_width =
        (desired_width + desired_height * inv_ratio) / (1.0 + inv_ratio * inv_ratio);

    let max_width_from_x = if x_sign < 0.0 {
        anchor_x
    } else {
        1.0 - anchor_x
    };
    let max_height_from_y = if y_sign < 0.0 {
        anchor_y
    } else {
        1.0 - anchor_y
    };
    let max_width = max_width_from_x.min(max_height_from_y * normalized_ratio);

    let min_extent = crate::pipeline::GeometryTransform::MIN_CROP_EXTENT;
    let min_width = min_extent.max(min_extent * normalized_ratio);
    let width = projected_width.clamp(min_width.min(max_width), max_width);
    let height = width / normalized_ratio;

    let dragged_x = anchor_x + x_sign * width;
    let dragged_y = anchor_y + y_sign * height;
    Some(match handle {
        CropHandle::TopLeft => [dragged_x, dragged_y, anchor_x, anchor_y],
        CropHandle::TopRight => [anchor_x, dragged_y, dragged_x, anchor_y],
        CropHandle::BottomLeft => [dragged_x, anchor_y, anchor_x, dragged_y],
        CropHandle::BottomRight => [anchor_x, anchor_y, dragged_x, dragged_y],
        _ => return None,
    })
}

/// `crop` after dragging the edge `handle`, reshaped so width / height equals
/// `normalized_ratio` (both in normalized source units). The perpendicular
/// extent stays centred and the opposite edge stays put. The dragged extent
/// stops once the perpendicular one fills the frame, as a dragged corner does.
pub(in crate::ui::preview) fn constrain_crop_aspect(
    mut crop: [f32; 4],
    handle: CropHandle,
    normalized_ratio: f32,
) -> [f32; 4] {
    let min = GeometryTransform::MIN_CROP_EXTENT;
    // `crop` is [left, top, right, bottom]: axis 0 is x, axis 1 is y. `ratio`
    // is the dragged extent over the perpendicular one.
    let (along, ratio) = match handle {
        CropHandle::Left | CropHandle::Right => (0, normalized_ratio),
        CropHandle::Top | CropHandle::Bottom => (1, normalized_ratio.recip()),
        _ => return crop,
    };
    let across = 1 - along;
    // Both extents lie in [min, 1], so the dragged one lies in
    // [max(min, min * ratio), min(1, ratio)].
    let max_extent = ratio.min(1.0);
    let min_extent = min.max(min * ratio).min(max_extent);
    let extent = (crop[along + 2] - crop[along]).clamp(min_extent, max_extent);
    // Rounding past 1 would make the clamp below panic (lower bound above upper).
    let perpendicular = (extent / ratio).min(1.0);
    let center = (crop[across] + crop[across + 2]) * 0.5;
    crop[across] = (center - perpendicular * 0.5).clamp(0.0, 1.0 - perpendicular);
    crop[across + 2] = crop[across] + perpendicular;
    // The opposite edge moves only if `min_extent` grew the crop past the frame.
    if matches!(handle, CropHandle::Left | CropHandle::Top) {
        crop[along + 2] = crop[along + 2].max(extent);
        crop[along] = crop[along + 2] - extent;
    } else {
        crop[along] = crop[along].min(1.0 - extent);
        crop[along + 2] = crop[along] + extent;
    }
    crop
}

/// Resizes the workspace crop `start` towards `proposed` (both in crop
/// workspace coordinates) and returns the stored crop that stays inside the
/// transformed source. Each workspace edge stops independently, so a corner
/// dragged into one source edge keeps following the pointer along that edge
/// while the undragged edges stay where they are on screen. Only for
/// unconstrained aspect ratios: the edges are not kept in proportion.
pub(in crate::ui::preview) fn constrain_free_workspace_crop_resize(
    geometry: GeometryTransform,
    start: [f32; 4],
    proposed: [f32; 4],
    source_width: u32,
    source_height: u32,
) -> [f32; 4] {
    const EPSILON: f32 = 1e-6;
    let min = GeometryTransform::MIN_CROP_EXTENT;
    let to_stored = |crop| crop_from_workspace(geometry, crop, source_width, source_height);
    let fits = |crop: [f32; 4]| {
        let stored = to_stored(crop);
        stored
            .iter()
            .all(|value| (-EPSILON..=1.0 + EPSILON).contains(value))
            && crop[2] - crop[0] >= min - EPSILON
            && crop[3] - crop[1] >= min - EPSILON
            && geometry.contains_crop(stored, source_width, source_height)
    };
    // Shrinking the whole drag first keeps a valid crop to grow edges from.
    let stored = geometry.constrain_crop_drag_to_transformed_source(
        to_stored(start),
        to_stored(proposed),
        source_width,
        source_height,
    );
    if !geometry.contains_crop(stored, source_width, source_height) {
        return stored;
    }
    let mut crop = crop_to_workspace(geometry, stored, source_width, source_height);
    // A second pass lets an edge use room freed by the other one.
    for _ in 0..2 {
        for edge in 0..4 {
            if crop[edge] == proposed[edge] {
                continue;
            }
            let from = crop[edge];
            let mut low = 0.0_f32;
            let mut high = 1.0_f32;
            for _ in 0..24 {
                let mid = (low + high) * 0.5;
                let mut candidate = crop;
                candidate[edge] = from + (proposed[edge] - from) * mid;
                if fits(candidate) {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            crop[edge] = from + (proposed[edge] - from) * low * 0.999_999;
        }
    }
    GeometryTransform {
        crop: to_stored(crop),
        ..geometry
    }
    .sanitized()
    .crop
}
