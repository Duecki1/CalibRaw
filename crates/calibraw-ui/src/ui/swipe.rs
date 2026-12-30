//! A sideways swipe that turns to the item before or after: the pages of a
//! tutorial or slides (`ui/guide/paging.rs`), and the photos, as the previous
//! and next photo keys do: across the fitted photo in Develop and in the
//! library's Quick preview on touch screens, and in Portrait also across the tool
//! bar below it.
//!
//! A swipe turns once the finger lifts, so moving it back calls the turn off.
//! Nothing follows the finger and nothing bounces at the first and last item,
//! on purpose: US 7,469,381 claims content that does, dragged past its edge.
//!
//! What a release turns depends on the [`SwipeRule`] of the surface.

use eframe::egui::{self, Pos2};

/// Which item a swipe asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Swipe {
    /// A swipe to the right: the item before.
    Previous,
    /// A swipe to the left: the item after.
    Next,
}

impl Swipe {
    /// Whether the swipe asks for the item after the shown one.
    pub(crate) fn forward(self) -> bool {
        self == Self::Next
    }
}

/// When a released drag is a swipe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SwipeRule {
    /// Any drag at least this far across, in points, and further across than
    /// up or down: for surfaces where a drag does nothing else.
    Distance(f32),
    /// Android's pager, for surfaces where a drag also pans: a fling, or a
    /// slower drag across most of `width` points, and mostly across.
    Pager { width: f32 },
}

// `SwipeRule::Pager` follows AndroidX `ViewPager` (`onInterceptTouchEvent`
// and `determineTargetPage`):
// <https://android.googlesource.com/platform/frameworks/support/+/refs/heads/androidx-main/viewpager/viewpager/src/main/java/androidx/viewpager/widget/ViewPager.java>.
// Only its thresholds are used here, not its code.

/// A fling turns once it has come this far across, in dp
/// (`ViewPager::MIN_DISTANCE_FOR_FLING`)...
const FLING_DISTANCE_DP: f32 = 25.0;
/// ...and leaves the screen at least this fast across, in dp per second
/// (`ViewPager::MIN_FLING_VELOCITY`).
const FLING_SPEED_DP: f32 = 400.0;
/// A slower swipe turns once it has come this share of the width across:
/// `determineTargetPage` adds 0.4 to the page offset and truncates.
const DRAG_SHARE: f32 = 0.6;
/// A pager's swipe goes across at least this many times as far as it goes up
/// or down: `onInterceptTouchEvent` takes a drag as the pager's once
/// `xDiff * 0.5f > yDiff`.
const PAGER_ACROSS_PER_DOWN: f32 = 2.0;

impl SwipeRule {
    /// How many times as far across as up or down a swipe goes, at least.
    fn across_per_down(self) -> f32 {
        match self {
            Self::Distance(_) => 1.0,
            Self::Pager { .. } => PAGER_ACROSS_PER_DOWN,
        }
    }

    /// Whether a drag that came `across` points sideways, at last `speed`
    /// points per second in its direction, turns.
    fn turns(self, ui: &egui::Ui, across: f32, speed: f32) -> bool {
        match self {
            Self::Distance(distance) => across >= distance,
            Self::Pager { width } => {
                // A point is `zoom_factor` dp, as on Android a point at an
                // interface size of 100% is a dp
                // (`ui::layout::DevelopArrangement::of`).
                let dp_per_point = ui.ctx().zoom_factor();
                let flung = across * dp_per_point > FLING_DISTANCE_DP
                    && speed * dp_per_point > FLING_SPEED_DP;
                flung || across >= DRAG_SHARE * width
            }
        }
    }
}

fn start_id(response: &egui::Response) -> egui::Id {
    response.id.with("swipe-start")
}

/// Follows a drag of `response`, which covers the swiped surface, and
/// returns the swipe it ends with by `rule`. `allowed` says whether the drag
/// may be a swipe this frame; one that was not allowed for a frame is not a
/// swipe.
pub(crate) fn follow(
    ui: &egui::Ui,
    response: &egui::Response,
    allowed: bool,
    rule: SwipeRule,
) -> Option<Swipe> {
    let id = start_id(response);
    if response.drag_started() {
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
    // Escape and a long touch end a drag too, with the finger still down.
    if !allowed || !response.drag_stopped_by(egui::PointerButton::Primary) {
        return None;
    }
    let travel = response.interact_pointer_pos()? - start;
    let across = travel.x.abs();
    if across <= rule.across_per_down() * travel.y.abs() {
        return None;
    }
    // Speed in the direction of the swipe: a finger that turned back is no
    // fling.
    let speed = ui.input(|input| input.pointer.velocity().x) * travel.x.signum();
    if !rule.turns(ui, across, speed) {
        return None;
    }
    Some(if travel.x < 0.0 {
        Swipe::Next
    } else {
        Swipe::Previous
    })
}
