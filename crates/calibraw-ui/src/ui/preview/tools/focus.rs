//! The Focus overlay over the photo in Develop.

use super::super::*;
use crate::app::FocusMarks;
use crate::i18n::tr;
use crate::ui::focus_marks;
use crate::ui::preview::viewport::PreviewViewport;

impl Preview {
    /// Paints the outlines on the photo's sharp edges and the box around its
    /// focus point where its crop, turns and lens correction put them.
    pub(crate) fn paint_focus_marks(ui: &Ui, viewport: &PreviewViewport, marks: &FocusMarks) {
        let layout = viewport.layout();
        let projection = viewport.projection();
        let whole_texture = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let whole_photo = [0.0, 0.0, 1.0, 1.0];
        let place = |spot| {
            if viewport.crop_preview {
                projection.to_crop_workspace(spot)
            } else {
                projection.to_screen(spot)
            }
        };
        let paint_outlines = if viewport.crop_preview {
            paint_crop_workspace_overlay_texture
        } else {
            paint_final_geometry_overlay_texture
        };
        // The photo's width where its middle is, as a tilt gives it more than one.
        let width = 2.0 * place([0.25, 0.5]).distance(place([0.75, 0.5]));
        if let Some(outlines) = marks
            .outlines
            .for_width(width * ui.ctx().pixels_per_point())
        {
            paint_outlines(ui, outlines, projection, whole_texture, whole_photo);
        }

        let Some(area) = marks.area else {
            return;
        };
        let [x, y] = area.center;
        let [half_width, half_height] = area.size.map(|size| size * 0.5);
        let corners = source_uv_corners([
            x - half_width,
            y - half_height,
            x + half_width,
            y + half_height,
        ])
        .map(place);
        let painter = ui.painter_at(layout.visible_rect);
        focus_marks::paint_box(&painter, corners);
    }

    /// Says that the photo's focus is still being measured.
    pub(in crate::ui::preview) fn paint_focus_progress(ui: &Ui, layout: PreviewLayout) {
        layout.paint_status_chip(ui, tr("Checking the focus…"));
    }
}
