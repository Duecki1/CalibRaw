//! The outline and handles of a radial, linear or freeform shape over the
//! photo, shared by the mask tool and the area tools.

use super::super::*;

/// Paints `geometry`'s outline and handles in `color`, placed through
/// `projection`: the corrected image for a mask's radial and linear
/// shapes, the native image for paths and area parts. Other geometry paints
/// nothing.
pub(super) fn paint_shape_guides(
    painter: &egui::Painter,
    projection: SourceProjection<'_>,
    geometry: &MaskGeometry,
    color: Color32,
) {
    match geometry {
        MaskGeometry::Brush { .. } => {}
        MaskGeometry::Radial {
            center,
            radius,
            rotation,
            feather,
            initialized: true,
        } => {
            let outer = projection.radial_outline(*center, *radius, *rotation, 72);
            painter.add(egui::Shape::line(outer, Stroke::new(2.0, color)));
            let inner_scale = 1.0 - feather.clamp(0.0, 1.0) * 0.98;
            let inner = projection.radial_outline(
                *center,
                [radius[0] * inner_scale, radius[1] * inner_scale],
                *rotation,
                72,
            );
            painter.add(egui::Shape::line(
                inner,
                Stroke::new(1.0, color.gamma_multiply(0.65)),
            ));
            let center_screen = projection.to_screen(*center);
            let axis_handles = projection.radial_handles(*center, *radius, *rotation);
            let rotation_handle = projection.radial_rotation_handle(*center, *radius, *rotation);
            handles::paint_stem(painter, axis_handles[0], rotation_handle, color);
            handles::paint_point(painter, center_screen, handles::POINT_RADIUS, color);
            for handle in axis_handles {
                handles::paint_point(painter, handle, handles::SECONDARY_POINT_RADIUS, color);
            }
            handles::paint_ring(
                painter,
                rotation_handle,
                handles::ROTATION_RADIUS,
                Stroke::new(2.0, color),
            );
        }
        MaskGeometry::Linear {
            start,
            end,
            feather,
            initialized: true,
        } => {
            let axis = projection.linear_axis(*start, *end, 48);
            painter.add(Shape::line(
                axis,
                Stroke::new(1.0, color.gamma_multiply(0.65)),
            ));
            let a = projection.to_screen(*start);
            let b = projection.to_screen(*end);
            let (middle, rotation_handle) = projection.linear_rotation_handle(*start, *end);

            let width_factor = feather.clamp(0.02, 1.0);
            let center_line = projection.linear_isoline(*start, *end, 0.5, 64);
            painter.add(Shape::line(center_line, Stroke::new(2.0, color)));
            for t in [0.5 - 0.5 * width_factor, 0.5 + 0.5 * width_factor] {
                let boundary = projection.linear_isoline(*start, *end, t, 64);
                painter.add(Shape::line(
                    boundary,
                    Stroke::new(1.0, color.gamma_multiply(0.65)),
                ));
            }
            // Handles go over the guide lines they sit on.
            handles::paint_stem(painter, middle, rotation_handle, color);
            handles::paint_point(painter, a, handles::POINT_RADIUS, color);
            handles::paint_point(painter, b, handles::POINT_RADIUS, color);
            handles::paint_ring(
                painter,
                rotation_handle,
                handles::ROTATION_RADIUS,
                Stroke::new(2.0, color),
            );
        }
        MaskGeometry::Path { points, .. } => {
            if points.len() >= 3 {
                let outline = crate::pipeline::path_outline_points(points, 16)
                    .into_iter()
                    .map(|uv| projection.to_screen(uv))
                    .collect::<Vec<_>>();
                painter.add(Shape::line(outline, Stroke::new(2.0, color)));
            } else if points.len() >= 2 {
                let outline = points
                    .iter()
                    .map(|point| projection.to_screen(point.position))
                    .collect::<Vec<_>>();
                painter.add(Shape::line(outline, Stroke::new(2.0, color)));
            }
            for point in points {
                let anchor = projection.to_screen(point.position);
                for handle in [point.incoming(), point.outgoing()] {
                    let dx = handle[0] - point.position[0];
                    let dy = handle[1] - point.position[1];
                    if dx * dx + dy * dy <= 1e-10 {
                        continue;
                    }
                    let handle_screen = projection.to_screen(handle);
                    handles::paint_stem(painter, anchor, handle_screen, color);
                    handles::paint_ring(
                        painter,
                        handle_screen,
                        handles::SECONDARY_POINT_RADIUS + 0.5,
                        Stroke::new(1.5, color),
                    );
                }
                handles::paint_point(painter, anchor, handles::POINT_RADIUS, color);
            }
        }
        _ => {}
    }
}
