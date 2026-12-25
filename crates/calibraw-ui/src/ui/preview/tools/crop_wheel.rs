//! The angle wheel under the photo in Crop, and the cursor that shows where a
//! drag turns the photo.
//!
//! The wheel is a ruler of degrees that moves with the pointer under a fixed
//! needle, like the rim of a wheel around the photo: dragged to the right, its
//! lower side and the photo turn counter-clockwise. A double tap levels the
//! photo again. On the focused wheel ← and → step the angle, Page Up and Page
//! Down take ten steps, and Delete resets it; Shift makes a drag or a step
//! finer.

use super::super::handles::{key_steps, FINE_STEP};
use super::super::*;
use crate::app::{CropTurn, CropWheelAction};
use crate::i18n::tr;
use crate::ui::photo_flight;
use egui_phosphor::bold;

/// The painted wheel's height, that of Compare, beside which it sits in the
/// overlay layouts.
const HEIGHT: f32 = 34.0;
/// The height that takes a finger, as Compare's.
const TOUCH_HEIGHT: f32 = 48.0;
const MIN_WIDTH: f32 = 140.0;
const MAX_WIDTH: f32 = 320.0;
/// Space between the wheel and what it sits beside, and a docked canvas's
/// lower edge.
const GAP: f32 = 8.0;
/// Space it keeps from the sides in the overlay layouts, as Compare does.
const OVERLAY_INSET: f32 = 12.0;
/// A canvas lower than this many wheels has no room for one.
const MIN_CANVAS_HEIGHTS: f32 = 5.0;
/// Space a docked canvas keeps under the fitted photo: the wheel, its gap to
/// the edge, and a crop handle's radius and some air above it.
const DOCKED_ROOM: f32 = HEIGHT + GAP + 12.0;
/// Points the ruler moves by for one degree. A tenth of a degree, the
/// smallest step, is then about one point.
const POINTS_PER_DEGREE: f32 = 8.0;
/// Degrees between the ruler's longer marks.
const MAJOR_DEGREES: i32 = 5;
/// Degrees one arrow press steps by, a fifth of it with Shift.
const KEY_STEP: f32 = 0.5;
/// Arrow presses in one press of Page Up or Page Down.
const PAGE_STEPS: f32 = 10.0;

/// Where the wheel takes the pointer on `canvas`, the part of the preview no
/// panel covers: centred at its lower edge, or right of Compare where that
/// floats there. `None` where it has no room.
pub(in crate::ui::preview) fn crop_wheel_rect(ctx: &egui::Context, canvas: Rect) -> Option<Rect> {
    if canvas.height() < MIN_CANVAS_HEIGHTS * HEIGHT {
        return None;
    }
    let compare = photo_control(ctx);
    // Compare floats over the photo in the overlay layouts only; a docked
    // canvas has the filmstrip toggle in its corner instead.
    let side = if compare.is_some() {
        OVERLAY_INSET
    } else {
        2.0 * GAP + moduwu_design::toolbar_icon_size().x
    };
    let mut left = canvas.left() + side;
    let right = canvas.right() - side;
    let mut middle = canvas.bottom() - GAP - HEIGHT * 0.5;
    // Side by side, Compare may be on the other view.
    if let Some(compare) = compare.filter(|compare| canvas.contains_rect(*compare)) {
        left = compare.right() + GAP;
        middle = compare.center().y;
    }
    let width = (right - left).min(MAX_WIDTH);
    if width < MIN_WIDTH {
        return None;
    }
    let center = canvas
        .center()
        .x
        .clamp(left + width * 0.5, right - width * 0.5);
    let height = if moduwu_design::Metrics::of(ctx).touch_layout {
        TOUCH_HEIGHT
    } else {
        HEIGHT
    };
    Some(Rect::from_center_size(
        Pos2::new(center, middle),
        egui::vec2(width, height),
    ))
}

/// The space to keep under, and so also over, the photo fitted on a docked
/// `canvas` in Crop, for the wheel to clear its lower handles.
pub(in crate::ui::preview) fn crop_wheel_room(canvas: Rect) -> f32 {
    if canvas.height() < MIN_CANVAS_HEIGHTS * HEIGHT {
        0.0
    } else {
        DOCKED_ROOM
    }
}

impl Preview {
    /// Shows the wheel at `rect` ([`crop_wheel_rect`]) with the photo's fine `rotation` in degrees,
    /// and returns what it did. While not `enabled`, as during a pinch, it
    /// only shows the angle.
    pub(in crate::ui::preview) fn crop_wheel_action(
        ui: &Ui,
        rect: Rect,
        rotation: f32,
        enabled: bool,
    ) -> Option<CropWheelAction> {
        let response = ui.interact(rect, ui.id().with("crop-wheel"), Sense::click_and_drag());
        if response.drag_started() || response.clicked() {
            response.request_focus();
        }
        if response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        describe(ui, &response, rotation);
        paint_wheel(ui, rotation, &response);
        if enabled {
            wheel_input(ui, &response, rotation)
        } else {
            None
        }
    }

    /// Shows the turn cursor where a press would turn the photo, and during
    /// the drag it started. `turns_at` tells for the pointer's position.
    pub(in crate::ui::preview) fn show_turn_cursor(
        ui: &Ui,
        turn: Option<CropTurn>,
        turns_at: impl FnOnce(Pos2) -> bool,
    ) {
        const RADIUS: f32 = 13.0;
        const GLYPH_SIZE: f32 = 17.0;
        let (pointer, touched, down) = ui.input(|input| {
            (
                input.pointer.latest_pos(),
                input.any_touches(),
                input.pointer.any_down(),
            )
        });
        // A finger covers it, and the wheel has a cursor of its own.
        let Some(pointer) = pointer.filter(|_| !touched) else {
            return;
        };
        let shown = match turn {
            Some(CropTurn::Pressed { .. } | CropTurn::Around { .. }) => true,
            Some(CropTurn::Wheel { .. }) => false,
            None => !down && turns_at(pointer),
        };
        if !shown {
            return;
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        let painter = ui.painter();
        painter.circle_filled(pointer, RADIUS, Color32::from_black_alpha(150));
        moduwu_design::Glyph::from(bold::ARROWS_CLOCKWISE).paint(
            painter,
            pointer,
            GLYPH_SIZE,
            Color32::WHITE,
        );
    }
}

/// What the pointer, the keyboard or assistive technology did to the wheel.
fn wheel_input(ui: &Ui, response: &egui::Response, rotation: f32) -> Option<CropWheelAction> {
    use egui::Key;
    if moduwu_design::double_tapped(response) {
        return Some(CropWheelAction::Set(0.0));
    }
    if response.drag_started() {
        return Some(CropWheelAction::Grab);
    }
    if response.dragged() {
        let fine = if ui.input(|input| input.modifiers.shift) {
            FINE_STEP
        } else {
            1.0
        };
        // The ruler follows the pointer, so moving right brings lower angles
        // under the needle.
        let degrees = -response.drag_delta().x / POINTS_PER_DEGREE * fine;
        return (degrees != 0.0).then_some(CropWheelAction::Turn(degrees));
    }

    let presses = |key| key_steps(ui, response, key);
    if presses(Key::Delete) + presses(Key::Backspace) > 0.0 {
        return Some(CropWheelAction::Set(0.0));
    }
    let mut steps = presses(Key::ArrowRight) - presses(Key::ArrowLeft)
        + PAGE_STEPS * (presses(Key::PageUp) - presses(Key::PageDown));
    let requested = ui.input(|input| {
        use egui::accesskit::{Action, ActionData};
        let count = |action| input.num_accesskit_action_requests(response.id, action) as f32;
        steps += count(Action::Increment) - count(Action::Decrement);
        input
            .accesskit_action_requests(response.id, Action::SetValue)
            .filter_map(|request| match request.data {
                Some(ActionData::NumericValue(value)) => Some(value as f32),
                _ => None,
            })
            .last()
    });
    requested
        .or_else(|| (steps != 0.0).then_some(rotation + steps * KEY_STEP))
        .map(CropWheelAction::Set)
}

/// Tells assistive technology that the wheel is a slider of degrees.
fn describe(ui: &Ui, response: &egui::Response, rotation: f32) {
    let enabled = ui.is_enabled();
    response
        .widget_info(|| egui::WidgetInfo::slider(enabled, f64::from(rotation), tr("Angle wheel")));
    let max = f64::from(GeometryTransform::MAX_ROTATION_DEGREES);
    ui.ctx().accesskit_node_builder(response.id, |builder| {
        use egui::accesskit::Action;
        builder.set_min_numeric_value(-max);
        builder.set_max_numeric_value(max);
        builder.set_numeric_value_step(f64::from(KEY_STEP));
        if enabled {
            builder.add_action(Action::SetValue);
            builder.add_action(Action::Increment);
            builder.add_action(Action::Decrement);
        }
    });
}

/// Paints the wheel as a surface like Compare's: the angle over the ruler,
/// which fades towards its ends, and a slider's fill from 0° to the needle.
fn paint_wheel(ui: &Ui, rotation: f32, response: &egui::Response) {
    /// The marks' lower end above the wheel's lower edge, and their lengths.
    const MARK_INSET: f32 = 6.0;
    const MINOR_MARK: f32 = 4.0;
    const MAJOR_MARK: f32 = 8.0;
    const NEEDLE: f32 = 10.0;
    const TEXT_MIDDLE: f32 = 9.5;

    let rect = moduwu_design::pixel_box(
        Rect::from_center_size(
            response.rect.center(),
            egui::vec2(response.rect.width(), HEIGHT),
        ),
        ui.pixels_per_point(),
    );
    let mut painter = ui.painter().clone();
    painter.multiply_opacity(photo_flight::entrance(ui.ctx()));
    let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
    let held = response.dragged() || response.is_pointer_button_down_on();
    painter.rect_filled(
        rect,
        radius,
        Color32::from_black_alpha(if held { 190 } else { 150 }),
    );
    if response.has_focus() && !held {
        painter.rect_stroke(
            rect.expand(2.0),
            radius + 2.0,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Outside,
        );
    }

    let base = rect.bottom() - MARK_INSET;
    let center = rect.center().x;
    let half = rect.width() * 0.5 - GAP;
    let max = GeometryTransform::MAX_ROTATION_DEGREES;
    let in_view = half / POINTS_PER_DEGREE;
    let first = (rotation - in_view).max(-max).ceil() as i32;
    let last = (rotation + in_view).min(max).floor() as i32;
    for degree in first..=last {
        let offset = (degree as f32 - rotation) * POINTS_PER_DEGREE;
        let x = center + offset;
        let nearness = 1.0 - (offset / half).powi(2);
        let major = degree % MAJOR_DEGREES == 0;
        let (length, strength) = if major {
            (MAJOR_MARK, 0.9)
        } else {
            (MINOR_MARK, 0.55)
        };
        let color = Color32::WHITE.gamma_multiply(strength * nearness.clamp(0.0, 1.0));
        painter.vline(x, (base - length)..=base, Stroke::new(1.0, color));
    }
    let zero = center + (-rotation * POINTS_PER_DEGREE).clamp(-half, half);
    painter.hline(
        zero.min(center)..=zero.max(center),
        base + 1.0,
        Stroke::new(2.0, moduwu_design::selection_outline(ui.visuals())),
    );
    painter.vline(
        center,
        (base - NEEDLE)..=(base + 2.0),
        Stroke::new(2.0, Color32::WHITE),
    );
    painter.text(
        Pos2::new(center, rect.top() + TEXT_MIDDLE),
        egui::Align2::CENTER_CENTER,
        angle_text(rotation),
        egui::FontId::proportional(11.5),
        Color32::WHITE,
    );
}

/// `degrees` with one decimal and its sign, as the Angle slider shows them.
fn angle_text(degrees: f32) -> String {
    let tenths = (degrees * 10.0).round() / 10.0;
    let sign = if tenths < 0.0 {
        "\u{2212}"
    } else if tenths > 0.0 {
        "+"
    } else {
        ""
    };
    format!("{sign}{:.1}°", tenths.abs())
}
