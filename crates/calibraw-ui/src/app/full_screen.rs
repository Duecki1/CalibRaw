//! Full screen: Develop shows the photo alone, in a full-screen window on
//! desktops and with the system bars hidden on phones and tablets.
//!
//! The view keeps navigation (zoom, pan, the held original, Compare) and the
//! photo keys, and shows no tool: nothing on the photo is picked, dragged or
//! painted, and no tool's aids are drawn. F turns it on and off, and Escape,
//! Back, its exit button or leaving Develop end it. It is not saved.

use super::*;

/// How long the exit button shows after the pointer last moved or the photo
/// was last touched, in seconds.
const CONTROLS_SHOWN: f64 = 2.5;

/// Develop's Full screen view, while it is on.
pub(crate) struct FullScreenView {
    /// What the view changed to fill the screen, which ending it undoes.
    screen: ScreenBefore,
    /// When the exit button stops showing, in egui's input time.
    controls_until: f64,
}

/// The screen before Full screen.
#[derive(Clone, Copy)]
enum ScreenBefore {
    /// A phone or tablet, whose system bars the view hides.
    SystemBars,
    /// A window that was full screen already, and stays so.
    FullScreenWindow,
    /// A window the view made full screen: whether it was maximized and its
    /// inner size in points, which the saved window state keeps
    /// ([`CalibRawApp::keep_saved_window_out_of_full_screen`]).
    Window {
        maximized: bool,
        size: Option<egui::Vec2>,
    },
}

impl FullScreenView {
    /// Whether the exit button shows this frame at input time `now`, given
    /// whether the pointer moved or the photo was pressed (`active`), and
    /// how long, in seconds, it still shows.
    pub(crate) fn controls(&mut self, now: f64, active: bool) -> Option<f64> {
        if active {
            self.controls_until = now + CONTROLS_SHOWN;
        }
        let left = self.controls_until - now;
        (left > 0.0).then_some(left)
    }
}

impl CalibRawApp {
    pub(crate) fn full_screen(&self) -> bool {
        self.develop_ui.full_screen.is_some()
    }

    pub(crate) fn toggle_full_screen(&mut self) {
        self.set_full_screen(!self.full_screen());
    }

    /// Turns Full screen on, in Develop only, or off.
    pub(crate) fn set_full_screen(&mut self, on: bool) {
        if on == self.full_screen() || (on && self.ui.active_tab != AppTab::Develop) {
            return;
        }
        let ctx = self.egui_ctx.clone();
        if on {
            let screen = if self.caps().is_desktop() {
                let viewport = ctx.input(|input| input.viewport().clone());
                if viewport.fullscreen == Some(true) {
                    ScreenBefore::FullScreenWindow
                } else {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                    ScreenBefore::Window {
                        maximized: viewport.maximized == Some(true),
                        size: viewport.inner_rect.map(|rect| rect.size()),
                    }
                }
            } else {
                self.set_system_bars_hidden(true);
                ScreenBefore::SystemBars
            };
            // Nothing on the photo is picked or dragged in the view, as when
            // another tool opens.
            self.develop_ui.cancel_area_picker();
            self.develop_ui.cancel_point_color_preview();
            self.cancel_mask_point_color_preview();
            self.develop_ui.cancel_crop_drags();
            self.develop_ui.full_screen = Some(FullScreenView {
                screen,
                controls_until: ctx.input(|input| input.time) + CONTROLS_SHOWN,
            });
        } else if let Some(view) = self.develop_ui.full_screen.take() {
            match view.screen {
                ScreenBefore::SystemBars => self.set_system_bars_hidden(false),
                ScreenBefore::FullScreenWindow => {}
                ScreenBefore::Window { .. } => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                }
            }
        }
        ctx.request_repaint();
    }

    fn set_system_bars_hidden(&self, hidden: bool) {
        if let Err(error) = self.platform.set_system_bars_hidden(hidden) {
            log::warn!("{error}");
        }
    }

    /// eframe saves the window's state, full screen included, under its
    /// `"window"` key just before [`eframe::App::save`]. A window that only
    /// Full screen made full screen is saved as it was before instead, so
    /// the next start does not open full screen without the view and its way
    /// out.
    pub(super) fn keep_saved_window_out_of_full_screen(&self, storage: &mut dyn eframe::Storage) {
        if let Some(FullScreenView {
            screen: ScreenBefore::Window { maximized, size },
            ..
        }) = self.develop_ui.full_screen
        {
            crate::platform::save_window_out_of_full_screen(storage, maximized, size);
        }
    }
}
