//! Full screen's layout: the photo alone on the preview background
//! ([`crate::app::FullScreenView`]), with an exit button in the top right
//! corner while the pointer moves or after the photo is touched.

use crate::app::{CalibRawApp, ShortcutAction};
use crate::i18n::tr;
use crate::ui::icons::UiIcon;
use eframe::egui::{self, Ui};

/// How long the exit button takes to fade in and out, in seconds.
const CONTROLS_FADE: f32 = 0.15;

pub(crate) fn show(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
    let context = ui.ctx().clone();
    let canvas = ui.available_rect_before_wrap();
    let size = moduwu_design::toolbar_icon_size();
    let margin = moduwu_design::SPACE_SM;
    let exit = egui::Rect::from_min_size(
        canvas.right_top() + egui::vec2(-margin - size.x, margin),
        size,
    );
    // A pointer resting on the button keeps it.
    let (now, active) = context.input(|input| {
        let pointer = &input.pointer;
        (
            input.time,
            pointer.delta() != egui::Vec2::ZERO
                || pointer.any_pressed()
                || pointer
                    .hover_pos()
                    .is_some_and(|position| exit.contains(position)),
        )
    });
    let left = app
        .develop_ui
        .full_screen
        .as_mut()
        .and_then(|view| view.controls(now, active));
    if let Some(left) = left {
        context.request_repaint_after_secs(left as f32);
    }
    let opacity = context.animate_bool_with_time(
        egui::Id::new("full-screen-controls"),
        left.is_some(),
        crate::ui::guide::motion::seconds(&context, CONTROLS_FADE),
    );

    // Nothing else floats over the photo here.
    crate::ui::preview::remember_mask_list(&context, None);
    crate::ui::preview::remember_photo_control(&context, left.map(|_| exit));
    let swipe = app.show_preview(ui, frame, None, None);

    if opacity > 0.0 {
        show_exit_button(&context, app, exit, opacity, left.is_some());
    } else if !app.caps().is_mobile()
        && context
            .pointer_hover_pos()
            .is_some_and(|position| canvas.contains(position))
    {
        // An idle pointer leaves the photo too.
        context.set_cursor_icon(egui::CursorIcon::None);
    }
    // Once the photo's frame is drawn: opening the next one closes it.
    crate::ui::develop::follow_touch_swipe(&context, app, swipe, frame);
}

/// The exit button at `rect`, at `opacity`; it takes clicks while `shown`.
fn show_exit_button(
    context: &egui::Context,
    app: &mut CalibRawApp,
    rect: egui::Rect,
    opacity: f32,
    shown: bool,
) {
    let tip = match app.preferences.shortcuts.label(ShortcutAction::FullScreen) {
        Some(keys) => format!("{} ({keys})", tr("Exit full screen")),
        None => tr("Exit full screen").to_owned(),
    };
    egui::Area::new(egui::Id::new("full-screen-exit"))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .interactable(shown)
        .show(context, |ui| {
            ui.multiply_opacity(opacity);
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .corner_radius(moduwu_design::Metrics::of(ui.ctx()).control_radius())
                .show(ui, |ui| {
                    if moduwu_design::ghost_icon_button(
                        ui,
                        UiIcon::ExitFullScreen.glyph(),
                        rect.size(),
                        &tip,
                    )
                    .clicked()
                    {
                        app.set_full_screen(false);
                    }
                });
        });
}
