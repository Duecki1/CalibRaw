//! The window state eframe saves between launches (its `persistence`
//! feature, which only desktop builds enable).

use eframe::egui;
use serde::{Deserialize, Serialize};

/// eframe's key for the window's state.
const WINDOW_KEY: &str = "window";

/// egui-winit 0.36's `WindowSettings`, whose fields are private: positions in
/// physical pixels, the inner size in points.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct SavedWindow {
    inner_position_pixels: Option<egui::Pos2>,
    outer_position_pixels: Option<egui::Pos2>,
    fullscreen: bool,
    maximized: bool,
    inner_size_points: Option<egui::Vec2>,
}

/// Saves the window eframe stored under its `"window"` key out of full
/// screen: `maximized`, and `size` (in points) where known, as it was before.
pub(crate) fn save_window_out_of_full_screen(
    storage: &mut dyn eframe::Storage,
    maximized: bool,
    size: Option<egui::Vec2>,
) {
    let Some(mut saved) = eframe::get_value::<SavedWindow>(storage, WINDOW_KEY) else {
        return;
    };
    saved.fullscreen = false;
    saved.maximized = maximized;
    if size.is_some() {
        saved.inner_size_points = size;
    }
    eframe::set_value(storage, WINDOW_KEY, &saved);
}
