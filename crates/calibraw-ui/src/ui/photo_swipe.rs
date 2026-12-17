//! Portrait's swipe between photos: a one-finger swipe across the fitted
//! photo, or across the tool bar below it, opens the one before or after
//! it, as the previous and next photo keys do.
//!
//! The photo turns once the finger lifts, so moving it back calls the turn
//! off. Nothing follows the finger and nothing bounces at the first and last
//! photo, on purpose, as with the guide's pages (`ui/guide/paging.rs`):
//! US 7,469,381 claims content that does, dragged past its edge.
//!
//! When a release turns the photo follows Android's pager, AndroidX
//! `ViewPager` (`onInterceptTouchEvent` and `determineTargetPage`):
//! <https://android.googlesource.com/platform/frameworks/support/+/refs/heads/androidx-main/viewpager/viewpager/src/main/java/androidx/viewpager/widget/ViewPager.java>.
//! Only its thresholds are used here, not its code.

use eframe::egui::{self, Pos2};

/// Which photo a swipe asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PhotoSwipe {
    /// A swipe to the right: the photo before.
    Previous,
    /// A swipe to the left: the photo after.
    Next,
}

impl PhotoSwipe {
    /// Whether the swipe asks for the photo after the shown one.
    pub(crate) fn forward(self) -> bool {
        self == Self::Next
    }
}

/// A fling turns the photo once it has come this far across, in dp
/// (`ViewPager::MIN_DISTANCE_FOR_FLING`)...
const FLING_DISTANCE_DP: f32 = 25.0;
/// ...and leaves the screen at least this fast across, in dp per second
/// (`ViewPager::MIN_FLING_VELOCITY`).
const FLING_SPEED_DP: f32 = 400.0;
/// A slower swipe turns it once it has come this share of the canvas width
/// across: `determineTargetPage` adds 0.4 to the page offset and truncates.
const DRAG_SHARE: f32 = 0.6;
/// A swipe goes across at least this many times as far as it goes up or
/// down: `onInterceptTouchEvent` takes a drag as the pager's once
/// `xDiff * 0.5f > yDiff`.
const ACROSS_PER_DOWN: f32 = 2.0;

fn start_id(response: &egui::Response) -> egui::Id {
    response.id.with("photo-swipe-start")
}

/// Follows a primary drag of `response`, the canvas over the photo or the
/// tool bar, and returns the swipe it ends with. `allowed` says whether the
/// drag may be a swipe this frame; one that was not allowed for a frame is
/// not a swipe. `width` is the width, in points, of what is swiped, which a
/// slow swipe is measured against.
pub(crate) fn follow(
    ui: &egui::Ui,
    response: &egui::Response,
    allowed: bool,
    width: f32,
) -> Option<PhotoSwipe> {
    let id = start_id(response);
    if response.drag_started_by(egui::PointerButton::Primary) {
        // egui starts a drag once the pointer has moved; it began at the press.
        if let Some(start) = ui.input(|input| input.pointer.press_origin()) {
            ui.data_mut(|data| data.insert_temp(id, start));
        }
    }
    let start = ui.data(|data| data.get_temp::<Pos2>(id))?;
    let ended = response.drag_stopped();
    if !allowed || ended {
        ui.data_mut(|data| data.remove::<Pos2>(id));
    }
    // Escape ends a drag too, with the finger still down.
    if !allowed || !response.drag_stopped_by(egui::PointerButton::Primary) {
        return None;
    }
    let travel = response.interact_pointer_pos()? - start;
    if travel.x.abs() <= ACROSS_PER_DOWN * travel.y.abs() {
        return None;
    }
    // A point is `zoom_factor` dp, as on Android a point at an interface size
    // of 100% is a dp (`ui::layout::DevelopArrangement::of`).
    let dp_per_point = ui.ctx().zoom_factor();
    let across = travel.x.abs();
    // Speed in the direction of the swipe: a finger that turned back is no
    // fling.
    let speed = ui.input(|input| input.pointer.velocity().x) * travel.x.signum();
    let flung = across * dp_per_point > FLING_DISTANCE_DP && speed * dp_per_point > FLING_SPEED_DP;
    if !flung && across < DRAG_SHARE * width {
        return None;
    }
    Some(if travel.x < 0.0 {
        PhotoSwipe::Next
    } else {
        PhotoSwipe::Previous
    })
}
