//! The look, pointer reach and keyboard steps of handles drawn over the
//! photo, shared by the mask shapes, the crop frame, effect controls and the
//! export watermark. Every handle carries a light outline and a dark halo so
//! it stays visible on any part of an image.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke};

/// Pointer reach of a point handle (a shape's center, end or axis handle, a
/// light), in points.
pub(super) const POINT_REACH: f32 = 22.0;
/// Pointer reach of a rotation knob.
pub(super) const ROTATION_REACH: f32 = 24.0;
/// Pointer reach of a path anchor point.
pub(super) const PATH_POINT_REACH: f32 = 20.0;
/// Pointer reach of a guide line or a curve handle.
pub(super) const GUIDE_REACH: f32 = 18.0;

/// Radius of a primary point handle.
pub(super) const POINT_RADIUS: f32 = 5.0;
/// Radius of a secondary point handle, such as a radial shape's axis handle.
pub(super) const SECONDARY_POINT_RADIUS: f32 = 4.0;
/// Radius of a rotation knob ring.
pub(super) const ROTATION_RADIUS: f32 = 6.0;

const OUTLINE: Color32 = Color32::WHITE;
const OUTLINE_WIDTH: f32 = 1.5;

fn halo() -> Color32 {
    Color32::from_black_alpha(130)
}

/// A filled point handle with an outline and a dark halo.
pub(super) fn paint_point(painter: &egui::Painter, center: Pos2, radius: f32, fill: Color32) {
    painter.circle_filled(center, radius + OUTLINE_WIDTH, halo());
    painter.circle_filled(center, radius, fill);
    painter.circle_stroke(center, radius, Stroke::new(OUTLINE_WIDTH, OUTLINE));
}

/// A hollow ring handle (a rotation knob, a curve handle, a depth cue) with a
/// dark halo on both sides of the stroke.
pub(super) fn paint_ring(painter: &egui::Painter, center: Pos2, radius: f32, stroke: Stroke) {
    painter.circle_stroke(center, radius, Stroke::new(stroke.width + 2.0, halo()));
    painter.circle_stroke(center, radius, stroke);
}

/// A guide line over the photo, such as a band edge, with a dark halo.
pub(super) fn paint_guide(painter: &egui::Painter, points: Vec<Pos2>, stroke: Stroke) {
    painter.add(egui::Shape::line(
        points.clone(),
        Stroke::new(stroke.width + 2.0, Color32::from_black_alpha(90)),
    ));
    painter.add(egui::Shape::line(points, stroke));
}

/// A thin connector from a shape to one of its handles.
pub(super) fn paint_stem(painter: &egui::Painter, from: Pos2, to: Pos2, color: Color32) {
    painter.line_segment([from, to], Stroke::new(1.0, color.gamma_multiply(0.72)));
}

/// A rounded value label centered below `anchor` by `offset` points, as shown
/// while a handle is hovered or dragged.
pub(super) fn paint_value_label(painter: &egui::Painter, anchor: Pos2, offset: f32, text: String) {
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(11.5), Color32::WHITE);
    let pill = Rect::from_center_size(
        anchor + egui::vec2(0.0, offset),
        galley.size() + egui::vec2(12.0, 6.0),
    );
    painter.rect_filled(pill, pill.height() * 0.5, Color32::from_black_alpha(190));
    painter.galley(pill.center() - galley.size() * 0.5, galley, Color32::WHITE);
}

/// Keyboard steps of a handle: one step per arrow press, a fifth of a step
/// with Shift, as Shift scrolls finely.
pub(super) const FINE_STEP: f32 = 0.2;

/// Arrow presses on a focused handle this frame, as steps right and down.
pub(super) fn arrow_steps(ui: &egui::Ui, response: &egui::Response) -> egui::Vec2 {
    use egui::Key;
    let presses = |key| key_steps(ui, response, key);
    egui::vec2(
        presses(Key::ArrowRight) - presses(Key::ArrowLeft),
        presses(Key::ArrowDown) - presses(Key::ArrowUp),
    )
}

/// Page Up presses minus Page Down presses on a focused handle this frame.
pub(super) fn page_steps(ui: &egui::Ui, response: &egui::Response) -> f32 {
    key_steps(ui, response, egui::Key::PageUp) - key_steps(ui, response, egui::Key::PageDown)
}

/// Presses of `key` on a focused handle this frame, a fifth of a step each
/// with Shift. They are consumed so they do not also browse photos.
pub(super) fn key_steps(ui: &egui::Ui, response: &egui::Response, key: egui::Key) -> f32 {
    use egui::Modifiers;
    if !response.has_focus() {
        return 0.0;
    }
    ui.input_mut(|input| {
        // Shift first: an unmodified key also matches presses with Shift.
        [(Modifiers::SHIFT, FINE_STEP), (Modifiers::NONE, 1.0)]
            .into_iter()
            .map(|(modifiers, scale)| input.count_and_consume_key(modifiers, key) as f32 * scale)
            .sum()
    })
}
