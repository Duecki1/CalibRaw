//! The dialog that crops an image the Image effect draws, opened as the image
//! is imported and from the effect's card.

use super::*;
use crate::app::ImageCropDialog;
use crate::i18n::tr;
use crate::ui::components::graphic_thumbnail::image_size_label;

/// The picture's largest height, as a share of the window's.
const MAX_HEIGHT_SHARE: f32 = 0.5;
/// Room for the handles around the picture.
const MARGIN: f32 = 10.0;
/// How close to a handle a press grabs it.
const GRAB_RADIUS: f32 = 24.0;
/// How far a key press moves or sizes the crop, as a share of the image.
const KEY_STEP: f32 = 0.01;
/// Shows behind transparent parts, where black and white both stand out.
const BACKDROP: Color32 = Color32::from_gray(128);

pub(crate) fn show(ctx: &egui::Context, app: &mut CalibRawApp) {
    let Some(mut dialog) = app.take_image_crop() else {
        return;
    };
    let mut action = moduwu_design::DialogAction::None;
    let reset = std::cell::Cell::new(false);
    moduwu_design::Dialog::new("image-crop", tr("Crop image"))
        .size(moduwu_design::DialogSize::Wide)
        .show_with_footer(
            ctx,
            |ui| {
                show_picture(ui, &mut dialog);
                moduwu_design::toolbar_row(ui, |ui| {
                    image_size_label(ui, &dialog.view());
                    if dialog.crop != ImageCropDialog::WHOLE {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if moduwu_design::reset_button(ui, tr("Reset")).clicked() {
                                dialog.crop = ImageCropDialog::WHOLE;
                                reset.set(true);
                            }
                        });
                    }
                });
            },
            |ui| {
                action = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    tr("Apply"),
                    true,
                    false,
                    moduwu_design::DialogKeyboard {
                        // The Enter that pressed Reset only resets.
                        enter_confirms: !reset.get(),
                        ..moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER
                    },
                );
            },
        );
    match action {
        moduwu_design::DialogAction::Confirm => app.apply_image_crop(&dialog),
        moduwu_design::DialogAction::Cancel => {}
        moduwu_design::DialogAction::None => app.develop_ui.effect_graphics.crop = Some(dialog),
    }
}

/// The picture with the crop over it, which drags on its edges, corners and
/// inside change. The arrow keys move it once focused, and Page Up and Page
/// Down size it, finer with Shift.
fn show_picture(ui: &mut Ui, dialog: &mut ImageCropDialog) {
    let [width, height] = dialog.image_size();
    let size = egui::vec2(width as f32, height as f32);
    let room = egui::vec2(
        ui.available_width() - 2.0 * MARGIN,
        ui.ctx().content_rect().height() * MAX_HEIGHT_SHARE,
    );
    let fitted = size * (room.x / size.x).min(room.y / size.y);
    let (area, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), fitted.y + 2.0 * MARGIN),
        Sense::drag(),
    );
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), tr("Crop"));
        let [left, top, ..] = dialog.crop.map(|edge| edge * 100.0);
        let kept = dialog.view();
        let size = format!("{} × {}", kept.width(), kept.height());
        info.current_text_value = Some(format!("{left:.0}%, {top:.0}%, {size}"));
        info
    });
    let picture = Rect::from_center_size(area.center(), fitted);
    let screen_crop = |crop: [f32; 4]| {
        Rect::from_two_pos(
            normalized_to_screen(picture, [crop[0], crop[1]]),
            normalized_to_screen(picture, [crop[2], crop[3]]),
        )
    };
    let crop = screen_crop(dialog.crop);
    let handle_at = |point| crop_handle_at(crop, point, GRAB_RADIUS);

    if response.drag_started() {
        response.request_focus();
        let pressed = ui.input(|input| input.pointer.press_origin());
        dialog.drag = pressed.and_then(|point| {
            Some(CropDragState {
                handle: handle_at(point)?,
                start: screen_to_normalized_unclamped(picture, point),
                crop: dialog.crop,
            })
        });
    } else if !response.dragged() {
        dialog.drag = None;
    }
    let handle = match dialog.drag {
        Some(drag) => Some(drag.handle),
        None => response.hover_pos().and_then(handle_at),
    };
    if let Some(handle) = handle {
        ui.ctx().set_cursor_icon(crop_handle_cursor(handle));
    }
    // The smallest crop is a pixel.
    let least = [width, height].map(|side| 1.0 / side as f32);
    if let (Some(drag), Some(pointer)) = (dialog.drag, response.interact_pointer_pos()) {
        let pointer = screen_to_normalized_unclamped(picture, pointer);
        let delta = [pointer[0] - drag.start[0], pointer[1] - drag.start[1]];
        dialog.crop = if drag.handle == CropHandle::Move {
            moved_crop(drag.crop, delta)
        } else {
            let dragged = move_crop_edges(drag.crop, drag.handle, delta);
            sanitize_dragged_crop(dragged, drag.handle, least)
        };
    }
    let steps = handles::arrow_steps(ui, &response) * KEY_STEP;
    dialog.crop = moved_crop(dialog.crop, steps.into());
    let growth = handles::page_steps(ui, &response) * KEY_STEP;
    dialog.crop = grown_crop(dialog.crop, growth, least);

    let painter = ui.painter_at(area);
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    painter.rect_filled(picture, 0.0, BACKDROP);
    if let Some(Ok(texture)) = dialog.picture.poll(ui.ctx()) {
        painter.image(texture.id(), picture, whole, Color32::WHITE);
    }
    let crop = screen_crop(dialog.crop);
    for outside in rects_around(crop, picture) {
        painter.rect_filled(outside, 0.0, CROP_SHADE);
    }
    let width = if response.has_focus() { 3.0 } else { 2.0 };
    let border = Stroke::new(width, Color32::WHITE);
    painter.rect_stroke(crop, 0.0, border, egui::StrokeKind::Middle);
    for point in crop_handle_points(crop) {
        handles::paint_point(&painter, point, CROP_POINT_RADIUS, Color32::WHITE);
    }
}

/// `crop` moved by `delta`, as far as the image reaches.
fn moved_crop(crop: [f32; 4], delta: [f32; 2]) -> [f32; 4] {
    let within = std::array::from_fn(|axis| delta[axis].clamp(-crop[axis], 1.0 - crop[axis + 2]));
    move_crop_edges(crop, CropHandle::Move, within)
}

/// `crop` with every edge moved out by `growth`, or in where that is negative,
/// to a size between `least` and the image's.
fn grown_crop(crop: [f32; 4], growth: f32, least: [f32; 2]) -> [f32; 4] {
    let mut grown = crop;
    for (axis, least) in least.into_iter().enumerate() {
        let spare = crop[axis + 2] - crop[axis] - least;
        let growth = growth.max(spare * -0.5);
        grown[axis] = (crop[axis] - growth).max(0.0);
        grown[axis + 2] = (crop[axis + 2] + growth).min(1.0);
    }
    grown
}
