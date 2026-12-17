//! The tutorial overlay: a scrim ([`scrim`]) that dims the whole window but
//! for the spots a page points at, each outlined in the accent like a
//! selection dragged across a desktop, a small card with an arrow for each
//! ([`callout`]), and a bar of buttons to page through the tutorial
//! ([`bar`]). This module moves them on each frame and paints them.
//!
//! It is an `egui::Modal` painted by hand rather than a Moduwu `Dialog`: it
//! covers the window and leaves holes in its backdrop, which a dialog cannot.
//! A dialog that opens over it stacks above it, as a modal shown later does,
//! and the overlay stays drawn under it, paused. Its motion ([`TourMotion`])
//! never cuts: the spots glide from one page's things to the next page's,
//! the cards fade out and the next page's fade in, and closing fades it all
//! with the scrim before the overlay goes.

mod bar;
mod callout;
mod scrim;

use super::anchors;
use super::motion::{self, Clock, Spring, SpringRect};
use super::tour::{Spot, MAX_SPOTS};
use eframe::egui::{self, Color32, Rect, Vec2};

/// How far a spot reaches beyond what it points at, in points.
const SPOT_MARGIN: f32 = 6.0;
/// The width of a spot's outline.
const OUTLINE_WIDTH: f32 = 1.5;
/// The accent's share of a spot's fill.
const SPOT_TINT: f32 = 0.12;
/// A thing that shows less than this across, in points, gets no spot.
const MIN_SPOT: f32 = 24.0;
/// How long a spot whose thing is drawn but not in view, as it scrolls
/// there, waits where it was, in seconds.
const HOLD_SECONDS: f64 = 0.6;
/// The margin kept free around the window's edges, in points.
const EDGE_MARGIN: f32 = 16.0;

/// What the user asked of the tutorial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TourEvent {
    Next,
    Back,
    Close,
    /// Close and offer no more tutorials.
    DisableTutorials,
    /// The overlay finished fading out and is gone.
    Finished,
}

/// What the overlay shows this frame.
pub(crate) struct TourView<'a> {
    /// The page shown, as an index into the tutorial's pages; a change moves
    /// the overlay to it.
    pub(crate) page: usize,
    pub(crate) spots: &'a [Spot],
    /// Where the page is among the pages that show, from 0, and how many
    /// show.
    pub(crate) position: usize,
    pub(crate) count: usize,
    /// The overlay fades out, then reports [`TourEvent::Finished`].
    pub(crate) closing: bool,
    /// Something is in front of the overlay: it stays drawn and moving but
    /// takes no input.
    pub(crate) paused: bool,
    /// The part of the window clear of system bars and the keyboard.
    pub(crate) safe: Rect,
}

/// Where a spot goes this frame.
#[derive(Clone, Copy)]
enum Target {
    /// Around its thing, which shows here.
    Shown(Rect),
    /// Its thing is drawn but not in view yet, as it scrolls there: the spot
    /// and its card wait where they were.
    Pending,
    /// Its page has no such spot, or its thing went.
    Gone,
}

impl Target {
    const fn rect(self) -> Option<Rect> {
        match self {
            Self::Shown(rect) => Some(rect),
            Self::Pending | Self::Gone => None,
        }
    }
}

/// One spot's place on screen as it moves.
struct Slot {
    rect: SpringRect,
    /// Fades the spot out once its thing is gone, while it closes up.
    alpha: Spring,
    /// Where the spot last went, which it closes up towards once it goes.
    target: Rect,
}

/// The state of the overlay's motion between frames. A new tutorial starts
/// from [`Default`].
#[derive(Default)]
pub(crate) struct TourMotion {
    scrim: Spring,
    slots: [Option<Slot>; MAX_SPOTS],
    /// Since when each spot's thing has been drawn out of view, by the input
    /// clock.
    held: [Option<f64>; MAX_SPOTS],
    /// The page `held` is for.
    page: Option<usize>,
    callouts: callout::CalloutMotion,
    bar: bar::BarMotion,
}

fn overlay_id() -> egui::Id {
    egui::Id::new("guide-tour")
}

/// The overlay's layer, a modal one.
pub(crate) fn layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground, overlay_id())
}

/// Shows the tutorial overlay as `view` asks, moving it on by one frame,
/// and returns what the user asked for.
pub(crate) fn show(
    ctx: &egui::Context,
    view: &TourView<'_>,
    motion: &mut TourMotion,
) -> Option<TourEvent> {
    let screen = ctx.content_rect();
    // Its own fade in, not the area's.
    let area = egui::Modal::default_area(overlay_id())
        .anchor(egui::Align2::LEFT_TOP, Vec2::ZERO)
        .fade_in(false);
    let shown = egui::Modal::new(overlay_id())
        .area(area)
        .backdrop_color(Color32::TRANSPARENT)
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            // The first frame of the area measures it unseen: the motion
            // starts in the frame after it.
            if ui.is_sizing_pass() {
                return None;
            }
            draw(ui, screen, view, motion)
        });
    // Keys go to a dialog in front of it.
    let takes_keys = !view.closing && !view.paused && shown.is_top_modal;
    shown
        .inner
        .or_else(|| takes_keys.then(|| keys(ctx, view)).flatten())
}

fn draw(
    ui: &mut egui::Ui,
    screen: Rect,
    view: &TourView<'_>,
    motion: &mut TourMotion,
) -> Option<TourEvent> {
    let ctx = ui.ctx().clone();
    let clock = Clock::of(&ctx);
    let safe = view.safe.shrink(EDGE_MARGIN);
    if motion.page != Some(view.page) {
        motion.page = Some(view.page);
        motion.held = [None; MAX_SPOTS];
    }
    let targets = targets(&ctx, view, screen, &mut motion.held);
    // A spot waiting for its thing checks again until it gives up.
    let mut moving = targets
        .iter()
        .any(|target| matches!(target, Target::Pending));

    let shown = if view.closing { 0.0 } else { 1.0 };
    motion.scrim.step(shown, motion::SCRIM, clock);
    moving |= motion.scrim.value() != shown;
    for (slot, target) in motion.slots.iter_mut().zip(targets) {
        moving |= step_slot(slot, target, clock);
    }
    // The bar keeps clear of the spots and of the cards as last placed; the
    // cards then keep clear of the bar where it goes.
    let mut obstacles: Vec<Rect> = targets.iter().filter_map(|target| target.rect()).collect();
    obstacles.extend(callout::rects(&motion.callouts));
    let bar = bar::step(ui, &mut motion.bar, view, safe, &obstacles, clock);
    moving |= bar.moving;
    moving |= callout::step(
        ui,
        &mut motion.callouts,
        view,
        &targets,
        safe,
        bar.target,
        clock,
    );

    // Closing fades everything with the scrim alone, the spots staying open.
    let opacity = motion.scrim.value();
    let holes: Vec<(Rect, f32)> = motion
        .slots
        .iter()
        .flatten()
        .map(|slot| (slot.rect.value(), slot.alpha.value()))
        .collect();
    scrim::paint(ui, screen, &holes, opacity);
    paint_spots(ui, &holes, opacity);
    callout::paint(ui, &motion.callouts, opacity);
    let event = bar::show(ui, view, &mut motion.bar, bar.rect, opacity);

    if view.closing && opacity < 0.01 {
        return Some(TourEvent::Finished);
    }
    if moving {
        ctx.request_repaint();
    }
    event
}

/// Where each spot of the page shown goes: around the part of its thing
/// that shows, if enough of it shows. A spot whose thing is drawn but out of
/// view waits for it for [`HOLD_SECONDS`], counted in `held`.
fn targets(
    ctx: &egui::Context,
    view: &TourView<'_>,
    screen: Rect,
    held: &mut [Option<f64>; MAX_SPOTS],
) -> [Target; MAX_SPOTS] {
    let now = ctx.input(|input| input.time);
    let shown: [Option<Rect>; MAX_SPOTS] = std::array::from_fn(|index| {
        view.spots
            .get(index)
            .and_then(|spot| anchors::shown(ctx, spot.anchor))
            .filter(|shown| shown.width() >= MIN_SPOT && shown.height() >= MIN_SPOT)
    });
    std::array::from_fn(|index| {
        let Some(spot) = view.spots.get(index) else {
            held[index] = None;
            return Target::Gone;
        };
        if let Some(rect) = shown[index] {
            held[index] = None;
            return Target::Shown(spot_rect(rect, &shown, screen));
        }
        if anchors::marked(ctx, spot.anchor) {
            let since = *held[index].get_or_insert(now);
            if now - since < HOLD_SECONDS {
                return Target::Pending;
            }
        }
        Target::Gone
    })
}

/// The spot around `rect`: grown by [`SPOT_MARGIN`], but only halfway
/// towards a neighbour among `others` it would meet, so neighbouring spots
/// share one edge rather than cross.
fn spot_rect(rect: Rect, others: &[Option<Rect>], screen: Rect) -> Rect {
    // Left, top, right and bottom.
    let mut grow = [SPOT_MARGIN; 4];
    for other in others.iter().flatten().filter(|other| **other != rect) {
        // How far apart they are across and down, less than 0 where they
        // overlap.
        let gap_x = (other.left() - rect.right()).max(rect.left() - other.right());
        let gap_y = (other.top() - rect.bottom()).max(rect.top() - other.bottom());
        if gap_x.max(gap_y) >= 2.0 * SPOT_MARGIN {
            continue;
        }
        // They face each other across the wider gap.
        let (side, gap) = if gap_x >= gap_y {
            (
                if other.center().x > rect.center().x {
                    2
                } else {
                    0
                },
                gap_x,
            )
        } else {
            (
                if other.center().y > rect.center().y {
                    3
                } else {
                    1
                },
                gap_y,
            )
        };
        grow[side] = grow[side].min((gap * 0.5).max(0.0));
    }
    Rect::from_min_max(
        rect.min - egui::vec2(grow[0], grow[1]),
        rect.max + egui::vec2(grow[2], grow[3]),
    )
    .intersect(screen.shrink(OUTLINE_WIDTH))
}

/// Moves `slot` towards `target`: a new spot is dragged open from its
/// top-left corner, one whose thing went closes up towards its own and
/// fades, and one whose thing is on its way waits. Returns whether it still
/// moves.
fn step_slot(slot: &mut Option<Slot>, target: Target, clock: Clock) -> bool {
    match (slot.as_mut(), target) {
        (Some(slot), Target::Shown(target)) => {
            slot.target = target;
            slot.rect.step(target, clock);
            slot.alpha.step(1.0, motion::FADE_IN, clock);
            !slot.rect.settled(target) || slot.alpha.value() < 1.0
        }
        (None, Target::Shown(target)) => {
            let mut opened = Slot {
                rect: SpringRect::collapsed_at(target),
                alpha: Spring::at(1.0),
                target,
            };
            opened.rect.step(target, clock);
            *slot = Some(opened);
            true
        }
        (Some(waiting), Target::Pending) => {
            waiting.rect.step(waiting.target, clock);
            !waiting.rect.settled(waiting.target)
        }
        (Some(gone), Target::Gone) => {
            let closed = Rect::from_min_size(gone.target.min, Vec2::ZERO);
            gone.rect.step(closed, clock);
            gone.alpha.step(0.0, motion::FADE_OUT, clock);
            if gone.alpha.value() < 0.01 {
                *slot = None;
            }
            true
        }
        (None, Target::Pending | Target::Gone) => false,
    }
}

/// Each spot's tint and outline, in the accent, as a desktop draws a
/// selection being dragged. Spots that touch share a square corner.
fn paint_spots(ui: &egui::Ui, holes: &[(Rect, f32)], opacity: f32) {
    let visuals = ui.visuals();
    let tint = visuals.selection.bg_fill;
    let outline = moduwu_design::selection_outline(visuals);
    let rects: Vec<Rect> = holes
        .iter()
        .map(|(rect, _)| *rect)
        .filter(|rect| rect.is_positive())
        .collect();
    let painter = ui.painter();
    for &(rect, alpha) in holes {
        if !rect.is_positive() {
            continue;
        }
        let alpha = alpha * opacity;
        let corners = scrim::spot_corners(rect, &rects);
        painter.rect_filled(rect, corners, tint.gamma_multiply(SPOT_TINT * alpha));
        painter.rect_stroke(
            rect,
            corners,
            egui::Stroke::new(OUTLINE_WIDTH, outline.gamma_multiply(alpha)),
            egui::StrokeKind::Middle,
        );
    }
}

/// Right arrow or Enter for Next, left arrow for Back, Escape to close.
/// Enter is left to a focused button, which it presses.
fn keys(ctx: &egui::Context, view: &TourView<'_>) -> Option<TourEvent> {
    let focused = ctx.memory(|memory| memory.focused().is_some());
    ctx.input_mut(|input| {
        if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
            Some(TourEvent::Close)
        } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)
            || (!focused && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
        {
            Some(TourEvent::Next)
        } else if view.position > 0
            && input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)
        {
            Some(TourEvent::Back)
        } else {
            None
        }
    })
}
