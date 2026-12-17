//! Rows only an opened photo has, such as its camera profiles and white
//! balance. While the next photo opens there is none, and the panel below
//! them would move up and back down when it arrives.

use crate::ui::photo_contents;
use eframe::egui::{self, Ui};

/// Shows the rows `add` draws for the open photo and remembers the height
/// they took. While a photo is `loading`, keeps that height empty instead, so
/// the next photo of the same camera fills the same space. A photo whose rows
/// differ still changes it once it arrives: as the rows fade in
/// ([`photo_contents::shown`]), what is below them moves to its place.
pub(super) fn photo_rows(ui: &mut Ui, salt: &str, loading: bool, add: impl FnOnce(&mut Ui)) {
    let id = ui.id().with(("photo-rows", salt));
    let remembered = |ui: &Ui, id| ui.ctx().data(|data| data.get_temp::<f32>(id));
    let kept = remembered(ui, id).unwrap_or(0.0);
    if loading {
        if kept > 0.0 {
            // The allocation adds the item spacing the rows ended with.
            let spacing = ui.spacing().item_spacing.y;
            ui.allocate_space(egui::vec2(ui.available_width(), (kept - spacing).max(0.0)));
        }
        return;
    }
    let top = ui.cursor().top();
    let shown = photo_contents::shown(ui.ctx());
    if shown >= 1.0 {
        add(ui);
        let height = ui.cursor().top() - top;
        ui.ctx().data_mut(|data| data.insert_temp(id, height));
        return;
    }

    // The rows' own height is known once they are drawn, so they are cut off
    // at the height on the way to what they took the last frame.
    let arriving = id.with("arriving");
    let height = egui::lerp(kept..=remembered(ui, arriving).unwrap_or(kept), shown);
    let (clip, opacity) = (ui.clip_rect(), ui.opacity());
    ui.shrink_clip_rect(egui::Rect::from_x_y_ranges(
        clip.x_range(),
        top..=top + height,
    ));
    photo_contents::fade_in(ui);
    add(ui);
    ui.set_clip_rect(clip);
    ui.set_opacity(opacity);
    let rows = ui.cursor().top() - top;
    ui.ctx().data_mut(|data| data.insert_temp(arriving, rows));
    ui.add_space(height - rows);
}
