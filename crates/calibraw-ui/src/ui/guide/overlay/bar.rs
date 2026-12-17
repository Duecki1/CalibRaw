//! The tutorial's bar: where the page is among the pages, Back (or, on the
//! first page, Don't show tutorials), Next or Done, and close. It sits at
//! an edge of the window, clear of the spots and callouts, and moves only
//! when what a page points at would be under it.

use super::{TourView, EDGE_MARGIN};
use crate::ui::guide::motion::{self, Clock, Spring};
use crate::ui::guide::paging::{self, GuideEvent, PagingMotion};
use eframe::egui::{self, Rect, Vec2};

/// Narrower windows stack the bar in rows.
const STACKED_WIDTH: f32 = 520.0;
/// The bar's padding, in one row and stacked.
const PADDING: f32 = 6.0;
const STACKED_PADDING: f32 = 8.0;

/// The places the bar may take, as fractions of the room it has across
/// (0 left, 1 right) and down (0 bottom, 1 top), the bottom middle first.
const PLACES: [(f32, f32); 6] = [
    (0.5, 0.0),
    (0.0, 0.0),
    (1.0, 0.0),
    (0.5, 1.0),
    (0.0, 1.0),
    (1.0, 1.0),
];

/// The bar's motion between frames.
#[derive(Default)]
pub(super) struct BarMotion {
    /// The place chosen, one of [`PLACES`].
    place: Option<(f32, f32)>,
    /// Where the bar is across and down as it glides to its place, so a bar
    /// that changes size keeps to its edges.
    across: Option<Spring>,
    up: Option<Spring>,
    /// The bar's size when it was last drawn.
    size: Option<Vec2>,
    paging: PagingMotion,
}

/// The bar's place this frame, the place it moves to and whether it or its
/// dots still move.
pub(super) struct BarPlace {
    pub(super) rect: Rect,
    pub(super) target: Rect,
    pub(super) moving: bool,
}

/// Whether the bar is stacked in rows in `safe`, the room it has.
fn stacked(safe: Rect) -> bool {
    safe.width() + 2.0 * EDGE_MARGIN < STACKED_WIDTH
}

/// Moves the bar on by a frame in `safe`. `covers` says how much the bar at a
/// place, and the cards around it, would cover of each other and the spots. It
/// stays where it is unless that is something, and then takes the place where
/// it is clearly least.
pub(super) fn step(
    ui: &egui::Ui,
    motion: &mut BarMotion,
    view: &TourView<'_>,
    safe: Rect,
    covers: impl Fn(Rect) -> f32,
    clock: Clock,
) -> BarPlace {
    // Before it was first drawn the bar's size is a guess; that frame shows
    // the scrim only beginning to fade in.
    let mut size = motion.size.unwrap_or_else(|| {
        let height = if stacked(safe) {
            paging::stacked_height(ui.ctx()) + 2.0 * STACKED_PADDING
        } else {
            moduwu_design::labelled_icon_button_height(ui.ctx()) + 2.0 * PADDING
        };
        egui::vec2(360.0_f32.min(safe.width()), height)
    });
    if stacked(safe) {
        size.x = safe.width();
    }
    let at = |(across, up): (f32, f32)| {
        let x = egui::lerp(safe.left()..=safe.right() - size.x, across);
        let y = egui::lerp(safe.bottom() - size.y..=safe.top(), up);
        Rect::from_min_size(egui::pos2(x, y), size)
    };
    let mut place = motion.place.unwrap_or(PLACES[0]);
    let mut least = covers(at(place));
    if least > 0.0 {
        for other in PLACES {
            let cover = covers(at(other));
            // Clearly less, so the bar does not wander for a sliver.
            if cover + 1.0 < least {
                (place, least) = (other, cover);
            }
        }
    }
    motion.place = Some(place);
    let (across, up) = place;
    let [x, y] = [(&mut motion.across, across), (&mut motion.up, up)].map(|(spring, to)| {
        let spring = spring.get_or_insert_with(|| Spring::at(to));
        spring.step(to, motion::GLIDE, clock);
        spring.value()
    });
    let turning = motion.paging.step(view.paging, clock);
    BarPlace {
        rect: at((x, y)),
        target: at(place),
        moving: x != across || y != up || turning,
    }
}

/// Draws the bar at `rect`, faded to `opacity`, and returns the button
/// pressed. Records its size for the next frame.
pub(super) fn show(
    ui: &mut egui::Ui,
    view: &TourView<'_>,
    motion: &mut BarMotion,
    rect: Rect,
    opacity: f32,
) -> Option<GuideEvent> {
    let visuals = ui.visuals().clone();
    let stacked = stacked(view.safe.shrink(EDGE_MARGIN));
    let (radius, padding) = if stacked {
        (
            moduwu_design::Metrics::of(ui.ctx()).card_radius,
            STACKED_PADDING,
        )
    } else {
        let height = moduwu_design::labelled_icon_button_height(ui.ctx());
        (height * 0.5 + PADDING, PADDING)
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.multiply_opacity(opacity);
    let frame = egui::Frame::new()
        .fill(visuals.window_fill)
        .stroke(visuals.window_stroke)
        .shadow(visuals.popup_shadow)
        .corner_radius(radius)
        .inner_margin(padding);
    let shown = frame.show(&mut child, |ui| {
        if stacked {
            paging::stacked(
                ui,
                view.paging,
                rect.width() - 2.0 * padding,
                &mut motion.paging,
            )
        } else {
            paging::row(ui, view.paging, &motion.paging)
        }
    });
    motion.size = Some(shown.response.rect.size());
    shown.inner.filter(|_| view.paging.takes_input)
}
