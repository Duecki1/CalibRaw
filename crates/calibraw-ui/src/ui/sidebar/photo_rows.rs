//! Rows only an opened photo has, such as its camera profiles and white
//! balance. While the next photo opens there is none, and the panel below
//! them would move up and back down when it arrives.

use crate::app::CalibRawApp;
use eframe::egui::{self, Ui};

/// A photo is opening and none is shown yet.
pub(super) fn photo_loading(app: &CalibRawApp) -> bool {
    app.develop.running_load.is_some() && app.develop.loaded_raw.is_none()
}

/// Shows the rows `add` draws for the open photo and remembers the height
/// they took. While a photo is `loading`, keeps that height empty instead, so
/// the next photo of the same camera fills the same space; a photo whose rows
/// differ still changes it once it arrives.
pub(super) fn photo_rows(ui: &mut Ui, salt: &str, loading: bool, add: impl FnOnce(&mut Ui)) {
    let id = ui.id().with(("photo-rows", salt));
    if loading {
        let height = ui
            .ctx()
            .data(|data| data.get_temp::<f32>(id))
            .unwrap_or(0.0);
        if height > 0.0 {
            // The allocation adds the item spacing the rows ended with.
            let spacing = ui.spacing().item_spacing.y;
            ui.allocate_space(egui::vec2(
                ui.available_width(),
                (height - spacing).max(0.0),
            ));
        }
        return;
    }
    let top = ui.cursor().top();
    add(ui);
    let height = ui.cursor().top() - top;
    ui.ctx().data_mut(|data| data.insert_temp(id, height));
}
