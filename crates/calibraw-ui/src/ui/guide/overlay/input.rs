//! The keys and swipes that page through the tutorial, besides the bar's
//! buttons.

use super::{TourEvent, TourView};
use eframe::egui::{self, Pos2, Rect};

/// How far across a swipe goes to turn the page, in points: about a
/// fingertip's touch target, clear of a tap that slips.
const SWIPE_DISTANCE: f32 = 48.0;

/// Right arrow or Enter for Next, left arrow for Back, Escape to close.
/// Enter is left to a focused button, which it presses.
pub(super) fn keys(ctx: &egui::Context, view: &TourView<'_>) -> Option<TourEvent> {
    let focused = ctx.memory(|memory| memory.focused().is_some());
    ctx.input_mut(|input| {
        if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
            Some(TourEvent::Close)
        } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)
            || (!focused && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
        {
            Some(TourEvent::Next)
        } else if !view.first() && input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
            Some(TourEvent::Back)
        } else {
            None
        }
    })
}

/// A swipe anywhere on `screen`: to the left for Next, to the right for Back.
/// `from` keeps where it began. The last page has nothing after it, so only
/// Done closes the tutorial and a swipe too many does not.
///
/// The page turns once the finger lifts, so moving it back calls the turn
/// off. Nothing follows the finger and nothing bounces at the first and last
/// page, on purpose: US 7,469,381 claims content that does, dragged past its
/// edge.
pub(super) fn swipe(
    ui: &egui::Ui,
    view: &TourView<'_>,
    screen: Rect,
    from: &mut Option<Pos2>,
) -> Option<TourEvent> {
    // Not `Sense::drag()`, which the Tab key would stop at.
    let response = ui.interact(screen, ui.id().with("guide-swipe"), egui::Sense::DRAG);
    let (pressed_at, pinching) =
        ui.input(|input| (input.pointer.press_origin(), input.multi_touch().is_some()));
    if response.drag_started() {
        *from = pressed_at;
    }
    if pinching {
        *from = None;
    }
    if !response.drag_stopped() {
        return None;
    }
    let from = from.take()?;
    // Escape and a long touch end a drag too, with the finger still down.
    if !view.takes_input() || !response.drag_stopped_by(egui::PointerButton::Primary) {
        return None;
    }
    let travel = response.interact_pointer_pos()? - from;
    if travel.x.abs() < SWIPE_DISTANCE || travel.x.abs() <= travel.y.abs() {
        None
    } else if travel.x < 0.0 {
        (!view.last()).then_some(TourEvent::Next)
    } else {
        (!view.first()).then_some(TourEvent::Back)
    }
}
