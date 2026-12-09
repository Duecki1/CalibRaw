//! The export frame around the preview, shown only while the Export panel is
//! open and no carousel is on. It is drawn in the frame's sRGB colour around
//! the photo's rectangle, scaled as the export scales it, and clipped to the
//! viewport; fitting keeps it in view (`transform::framed_fit`).

use super::super::*;

/// The framed file's rectangle on screen: `frame` around the photo, scaled
/// as the export scales it.
pub(in crate::ui::preview) fn framed_file_rect(frame: ExportFrame, layout: PreviewLayout) -> Rect {
    let photo = layout.image_rect;
    let placement = frame.place([photo.width(), photo.height()].map(f64::from));
    let origin = placement.photo_origin.map(|edge| edge as f32);
    let size = placement.file.map(|edge| edge as f32);
    Rect::from_min_size(
        photo.min - egui::vec2(origin[0], origin[1]),
        egui::vec2(size[0], size[1]),
    )
}

impl Preview {
    /// Paints `frame` around the photo.
    pub(in crate::ui::preview) fn paint_frame(ui: &Ui, frame: ExportFrame, layout: PreviewLayout) {
        let photo = layout.image_rect;
        let file = framed_file_rect(frame, layout);
        let [red, green, blue] = frame.color().srgb();
        let color = Color32::from_rgb(red, green, blue);
        let painter = ui.painter_at(layout.viewport_rect);
        for border in [
            Rect::from_min_max(file.min, Pos2::new(file.max.x, photo.min.y)),
            Rect::from_min_max(Pos2::new(file.min.x, photo.max.y), file.max),
            Rect::from_min_max(
                Pos2::new(file.min.x, photo.min.y),
                Pos2::new(photo.min.x, photo.max.y),
            ),
            Rect::from_min_max(
                Pos2::new(photo.max.x, photo.min.y),
                Pos2::new(file.max.x, photo.max.y),
            ),
        ] {
            if border.is_positive() {
                painter.rect_filled(border, 0.0, color);
            }
        }
    }
}
