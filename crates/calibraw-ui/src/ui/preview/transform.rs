use super::*;

mod crop_handles;
mod crop_workspace;
mod source_projection;
pub(super) use crop_handles::*;
pub(super) use crop_workspace::*;
pub(crate) use source_projection::*;

pub(super) fn fitted_image_size(available: egui::Vec2, image_aspect: f32) -> egui::Vec2 {
    let available_aspect = available.x / available.y.max(1.0);
    if available_aspect > image_aspect {
        egui::vec2(available.y * image_aspect, available.y)
    } else {
        egui::vec2(available.x, available.x / image_aspect.max(f32::EPSILON))
    }
}

/// What a `width` × `height` photo is fitted to the canvas as: its aspect,
/// and the share of the fitted size the photo takes. With `frame` (the
/// export's, drawn while the Export panel is open) the frame is fitted whole
/// around the centred photo, reaching as far each side as its wider border on
/// that axis.
pub(super) fn framed_fit(
    frame: Option<crate::pipeline::ExportFrame>,
    width: f32,
    height: f32,
) -> (f32, egui::Vec2) {
    let photo_aspect = width / height.max(1.0);
    let Some(frame) = frame else {
        return (photo_aspect, egui::Vec2::splat(1.0));
    };
    let placement = frame.place([f64::from(width), f64::from(height)]);
    let extent = |axis: usize, photo: f32| {
        let before = placement.photo_origin[axis] as f32;
        let after = placement.file[axis] as f32 - photo - before;
        photo + 2.0 * before.max(after).max(0.0)
    };
    let (framed_width, framed_height) = (extent(0, width), extent(1, height));
    (
        framed_width / framed_height.max(f32::EPSILON),
        egui::vec2(
            width / framed_width.max(f32::EPSILON),
            height / framed_height.max(f32::EPSILON),
        ),
    )
}

pub(super) fn zoomed_image_rect(
    outer_rect: Rect,
    base_size: egui::Vec2,
    zoom: f32,
    center: [f32; 2],
) -> Rect {
    let size = base_size * zoom;
    let min = Pos2::new(
        outer_rect.center().x - center[0] * size.x,
        outer_rect.center().y - center[1] * size.y,
    );
    Rect::from_min_size(min, size)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn transform_preview_about_screen_points(
    outer_rect: Rect,
    reach: Rect,
    current_image_rect: Rect,
    base_size: egui::Vec2,
    zoom: &mut f32,
    center: &mut [f32; 2],
    anchor_screen: Pos2,
    target_screen: Pos2,
    zoom_factor: f32,
) -> bool {
    if !zoom_factor.is_finite()
        || zoom_factor <= 0.0
        || !anchor_screen.is_finite()
        || !target_screen.is_finite()
    {
        return false;
    }
    let previous_zoom = *zoom;
    let previous_center = *center;
    let anchor_uv = [
        (anchor_screen.x - current_image_rect.left()) / current_image_rect.width().max(1.0),
        (anchor_screen.y - current_image_rect.top()) / current_image_rect.height().max(1.0),
    ];

    *zoom = (previous_zoom * zoom_factor).clamp(MIN_PREVIEW_ZOOM, MAX_PREVIEW_ZOOM);
    let new_size = base_size * *zoom;
    let new_min = Pos2::new(
        target_screen.x - anchor_uv[0] * new_size.x,
        target_screen.y - anchor_uv[1] * new_size.y,
    );
    *center = [
        (outer_rect.center().x - new_min.x) / new_size.x.max(1.0),
        (outer_rect.center().y - new_min.y) / new_size.y.max(1.0),
    ];
    clamp_preview_center(center, outer_rect, reach, new_size);

    (*zoom - previous_zoom).abs() > f32::EPSILON
        || (center[0] - previous_center[0]).abs() > f32::EPSILON
        || (center[1] - previous_center[1]).abs() > f32::EPSILON
}

/// Limits `center`, the point of an `image` this large shown at the centre of
/// `viewport`: the image covers the viewport on an axis it is larger on and is
/// centred on one it fits. Where `reach` ends inside the viewport, such as at
/// a bar over it, the image's edge can also move in as far as there.
pub(super) fn clamp_preview_center(
    center: &mut [f32; 2],
    viewport: Rect,
    reach: Rect,
    image: egui::Vec2,
) {
    let middle = viewport.center();
    for (axis, center_axis) in center.iter_mut().enumerate() {
        let image_axis = image[axis];
        let half_visible = if image_axis <= viewport.size()[axis] + 0.5 {
            0.5
        } else {
            (viewport.size()[axis] / (2.0 * image_axis)).clamp(0.0, 0.5)
        };
        let before = (middle[axis] - reach.min[axis]) / image_axis.max(1.0);
        let after = (reach.max[axis] - middle[axis]) / image_axis.max(1.0);
        *center_axis = center_axis.clamp(half_visible.min(before), 1.0 - half_visible.min(after));
    }
}

pub(super) fn preview_uv_changed(
    left: crate::app::PreviewUvRect,
    right: crate::app::PreviewUvRect,
) -> bool {
    left.min
        .into_iter()
        .chain(left.max)
        .zip(right.min.into_iter().chain(right.max))
        .any(|(left, right)| (left - right).abs() > 1e-6)
}

pub(super) fn screen_to_normalized_unclamped(rect: Rect, point: Pos2) -> [f32; 2] {
    [
        (point.x - rect.left()) / rect.width().max(1.0),
        (point.y - rect.top()) / rect.height().max(1.0),
    ]
}

pub(super) fn normalized_to_screen(rect: Rect, point: [f32; 2]) -> Pos2 {
    Pos2::new(
        rect.left() + point[0] * rect.width(),
        rect.top() + point[1] * rect.height(),
    )
}
