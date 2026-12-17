//! The scrim: the dimming over the whole window, with a rounded hole for
//! each spot.

use eframe::egui::{self, Color32, Pos2, Rect};

/// The scrim's opacity over the app: enough to set the spots apart, light
/// enough that the app still reads under it.
const SCRIM_ALPHA: f32 = 0.5;
const SPOT_RADIUS: f32 = 6.0;
/// Segments of a corner's arc.
const CORNER_SEGMENTS: u32 = 8;

/// The scrim's colour at `opacity` of its full strength.
fn color(opacity: f32) -> Color32 {
    Color32::from_black_alpha((255.0 * SCRIM_ALPHA * opacity).round() as u8)
}

/// The radius of a spot's corners.
pub(super) fn spot_radius(rect: Rect) -> f32 {
    SPOT_RADIUS.min(rect.width() * 0.5).min(rect.height() * 0.5)
}

/// Which corners of `rect` (top left, top right, bottom right, bottom left)
/// lie on or in another of `rects`: where spots touch they share a square
/// edge rather than two rounded ones.
pub(super) fn shared_corners(rect: Rect, rects: &[Rect]) -> [bool; 4] {
    [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ]
    .map(|corner| {
        rects
            .iter()
            .any(|other| *other != rect && other.expand(0.5).contains(corner))
    })
}

/// The corner radii of `rect`, square where it touches another of `rects`.
pub(super) fn spot_corners(rect: Rect, rects: &[Rect]) -> egui::CornerRadius {
    let radius = spot_radius(rect);
    let [nw, ne, se, sw] =
        shared_corners(rect, rects).map(|shared| if shared { 0.0 } else { radius });
    egui::epaint::CornerRadiusF32 { nw, ne, sw, se }.into()
}

/// Paints the scrim over `screen` at `opacity` of its strength, with a hole
/// for each of `holes`. A hole whose spot fades out (its alpha under 1) is
/// filled back in as it fades.
pub(super) fn paint(ui: &egui::Ui, screen: Rect, holes: &[(Rect, f32)], opacity: f32) {
    let color = color(opacity);
    if color.a() == 0 {
        return;
    }
    let rects: Vec<Rect> = holes
        .iter()
        .map(|(rect, _)| *rect)
        .filter(|rect| rect.is_positive())
        .collect();
    let painter = ui.painter();
    painter.add(egui::Shape::mesh(mesh(screen, &rects, color)));
    for &(rect, alpha) in holes {
        if alpha < 1.0 && rect.is_positive() {
            painter.rect_filled(
                rect,
                spot_corners(rect, &rects),
                color.gamma_multiply(1.0 - alpha),
            );
        }
    }
}

/// `screen` filled with `color` but for `holes`, each with rounded corners.
/// Bands between the holes' top and bottom edges are filled where no hole
/// crosses them; a fan in each hole's corners fills it out to the corner's
/// arc. The edges are not anti-aliased: each spot's outline covers them.
fn mesh(screen: Rect, holes: &[Rect], color: Color32) -> egui::Mesh {
    let holes: Vec<Rect> = holes
        .iter()
        .map(|hole| hole.intersect(screen))
        .filter(|hole| hole.is_positive())
        .collect();
    let mut mesh = egui::Mesh::default();
    let mut edges: Vec<f32> = vec![screen.top(), screen.bottom()];
    for hole in &holes {
        edges.extend([hole.top(), hole.bottom()]);
    }
    edges.sort_by(f32::total_cmp);
    edges.dedup();
    let mut spans: Vec<(f32, f32)> = Vec::with_capacity(holes.len());
    for band in edges.windows(2) {
        let (top, bottom) = (band[0], band[1]);
        if bottom <= top {
            continue;
        }
        let middle = (top + bottom) * 0.5;
        spans.clear();
        spans.extend(
            holes
                .iter()
                .filter(|hole| hole.top() <= middle && middle < hole.bottom())
                .map(|hole| (hole.left(), hole.right())),
        );
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut left = screen.left();
        for &(start, end) in &spans {
            if start > left {
                mesh.add_colored_rect(Rect::from_x_y_ranges(left..=start, top..=bottom), color);
            }
            left = left.max(end);
        }
        if left < screen.right() {
            mesh.add_colored_rect(
                Rect::from_x_y_ranges(left..=screen.right(), top..=bottom),
                color,
            );
        }
    }
    for hole in &holes {
        let radius = spot_radius(*hole);
        if radius < 0.5 {
            continue;
        }
        // Each corner, the centre of its arc and the angle its arc starts
        // at, clockwise on screen.
        let corners = [
            (hole.left_top(), egui::vec2(radius, radius), 180.0_f32),
            (hole.right_top(), egui::vec2(-radius, radius), 270.0),
            (hole.right_bottom(), egui::vec2(-radius, -radius), 0.0),
            (hole.left_bottom(), egui::vec2(radius, -radius), 90.0),
        ];
        // A corner on or in another hole stays open.
        let shared = shared_corners(*hole, &holes);
        for ((corner, to_center, start), shared) in corners.into_iter().zip(shared) {
            if !shared {
                corner_fan(&mut mesh, corner, corner + to_center, radius, start, color);
            }
        }
    }
    mesh
}

/// Fills the area between `corner` and the quarter arc around `center`
/// starting at `start_degrees`.
fn corner_fan(
    mesh: &mut egui::Mesh,
    corner: Pos2,
    center: Pos2,
    radius: f32,
    start_degrees: f32,
    color: Color32,
) {
    let first = mesh.vertices.len() as u32;
    mesh.colored_vertex(corner, color);
    for step in 0..=CORNER_SEGMENTS {
        let angle = (start_degrees + 90.0 * step as f32 / CORNER_SEGMENTS as f32).to_radians();
        mesh.colored_vertex(
            center + radius * egui::vec2(angle.cos(), angle.sin()),
            color,
        );
    }
    for step in 0..CORNER_SEGMENTS {
        mesh.add_triangle(first, first + 1 + step, first + 2 + step);
    }
}
