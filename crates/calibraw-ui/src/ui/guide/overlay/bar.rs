//! The tutorial's bar: where the page is among the pages, Back (or, on the
//! first page, Don't show tutorials), Next or Done, and close. It sits at
//! an edge of the window, clear of the spots and callouts, and moves only
//! when what a page points at would be under it.

use super::{TourEvent, TourView, EDGE_MARGIN};
use crate::i18n::{tr, tr_fmt};
use crate::ui::guide::motion::{self, Clock, Spring};
use eframe::egui::{self, Rect, Vec2};
use moduwu_design::ButtonKind;
use std::time::Duration;

/// Narrower windows stack the bar in rows.
const STACKED_WIDTH: f32 = 520.0;
/// The space between the bar's buttons.
const GAP: f32 = 8.0;
const PADDING: f32 = 6.0;
const DOT_RADIUS: f32 = 3.0;
/// The current page's dot is drawn out this wide.
const CURRENT_DOT: f32 = 16.0;
const DOT_GAP: f32 = 6.0;
/// The stacked bar's padding, and the space between its rows.
const STACKED_PADDING: f32 = 8.0;
const STACKED_ROW_GAP: f32 = 2.0;
/// The swipe hint's hand, its distance from the bar's content edge and from
/// its word.
const HINT_GLYPH: f32 = 20.0;
const HINT_INSET: f32 = 8.0;
const HINT_GAP: f32 = 6.0;
/// How far the hand sweeps, in points, how long that takes and how often it
/// does, in seconds, and how long a frame of it lasts.
const HINT_SWEEP: f32 = 7.0;
const HINT_SWEEP_SECONDS: f64 = 0.7;
const HINT_PERIOD: f64 = 2.4;
const HINT_FRAME: f64 = 1.0 / 60.0;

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
    /// Where the current page's dot is, as a page position that glides.
    dot: Spring,
    /// When the bar was first drawn, by the input clock: the swipe hint's
    /// sweeps are timed from then.
    opened: Option<f64>,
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
        let row = moduwu_design::labelled_icon_button_height(ui.ctx());
        let height = if stacked(safe) {
            2.0 * (row + STACKED_PADDING) + STACKED_ROW_GAP
        } else {
            row + 2.0 * PADDING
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
    let position = view.position as f32;
    motion.dot.step(position, motion::GLIDE, clock);
    BarPlace {
        rect: at((x, y)),
        target: at(place),
        moving: x != across || y != up || motion.dot.value() != position,
    }
}

/// A button of the bar: its look, its label, what it asks for and how wide it
/// is.
struct Choice {
    kind: ButtonKind,
    label: &'static str,
    event: TourEvent,
    width: f32,
}

/// The bar's Back (or, on the first page, Don't show tutorials) and its Next
/// or Done, each as wide as the wider of its two labels on every page, so the
/// bar keeps its size as they change.
fn choices(ui: &egui::Ui, view: &TourView<'_>) -> [Choice; 2] {
    let choice = |kind, labels: [&'static str; 2], second: bool, event| Choice {
        kind,
        label: labels[usize::from(second)],
        event,
        width: labels
            .map(|label| moduwu_design::labelled_icon_button_width(ui, label))
            .into_iter()
            .fold(0.0, f32::max),
    };
    [
        choice(
            ButtonKind::Secondary,
            [tr("Back"), tr("Don't show tutorials")],
            view.first(),
            if view.first() {
                TourEvent::DisableTutorials
            } else {
                TourEvent::Back
            },
        ),
        choice(
            ButtonKind::Primary,
            [tr("Next"), tr("Done")],
            view.last(),
            TourEvent::Next,
        ),
    ]
}

/// Draws the bar at `rect`, faded to `opacity`, and returns the button
/// pressed. Records its size for the next frame.
pub(super) fn show(
    ui: &mut egui::Ui,
    view: &TourView<'_>,
    motion: &mut BarMotion,
    rect: Rect,
    opacity: f32,
) -> Option<TourEvent> {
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
    let dot = motion.dot.value();
    let now = ui.input(|input| input.time);
    let shown_for = now - *motion.opened.get_or_insert(now);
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
        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
        if stacked {
            show_stacked(ui, view, rect.width() - 2.0 * padding, dot, shown_for)
        } else {
            show_row(ui, view, dot)
        }
    });
    motion.size = Some(shown.response.rect.size());
    shown.inner.filter(|_| view.takes_input())
}

/// The bar's content in one row.
fn show_row(ui: &mut egui::Ui, view: &TourView<'_>, dot: f32) -> Option<TourEvent> {
    let [secondary, primary] = choices(ui, view);
    ui.horizontal(|ui| {
        if view.count > 1 {
            let height = moduwu_design::labelled_icon_button_height(ui.ctx());
            let size = egui::vec2(dots_width(view) + 2.0 * DOT_GAP, height);
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            page_dots(ui, rect, view, dot);
        }
        let secondary = button(ui, &secondary, secondary.width);
        let primary = button(ui, &primary, primary.width);
        secondary.or(primary).or(close_button(ui))
    })
    .inner
}

/// The bar's content in rows `width` wide, for narrow windows: a header over
/// the buttons, or with a single page, which has no dots, close beside them
/// where that fits. The buttons share a row, halves where both fit, else the
/// primary takes what the other leaves; where they do not fit in one, each has
/// its own.
fn show_stacked(
    ui: &mut egui::Ui,
    view: &TourView<'_>,
    width: f32,
    dot: f32,
    shown_for: f64,
) -> Option<TourEvent> {
    let [secondary, primary] = choices(ui, view);
    ui.set_width(width);
    ui.spacing_mut().item_spacing.y = STACKED_ROW_GAP;
    let beside_close = width - GAP - moduwu_design::labelled_icon_button_height(ui.ctx());
    let natural = secondary.width + GAP + primary.width;
    if view.count < 2 && natural <= beside_close {
        return ui
            .horizontal(|ui| {
                let pressed = large_button(ui, &secondary, secondary.width);
                let rest = beside_close - GAP - secondary.width;
                let pressed = pressed.or(large_button(ui, &primary, rest));
                pressed.or(close_button(ui))
            })
            .inner;
    }
    let closed = stacked_header(ui, view, width, dot, shown_for);
    let half = (width - GAP) * 0.5;
    let secondary_width = if secondary.width.max(primary.width) <= half {
        half
    } else {
        secondary.width
    };
    let pressed = if natural <= width {
        ui.horizontal(|ui| {
            let pressed = large_button(ui, &secondary, secondary_width);
            pressed.or(large_button(ui, &primary, width - GAP - secondary_width))
        })
        .inner
    } else {
        let pressed = large_button(ui, &secondary, width);
        pressed.or(large_button(ui, &primary, width))
    };
    closed.or(pressed)
}

/// The stacked bar's first row: the swipe hint, the page dots in the middle
/// and close.
fn stacked_header(
    ui: &mut egui::Ui,
    view: &TourView<'_>,
    width: f32,
    dot: f32,
    shown_for: f64,
) -> Option<TourEvent> {
    let height = moduwu_design::labelled_icon_button_height(ui.ctx());
    let (header, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let close = header.with_min_x(header.right() - height);
    let mut hint = header.with_max_x(close.left() - GAP);
    if view.count > 1 {
        let dots = Rect::from_center_size(header.center(), egui::vec2(dots_width(view), height));
        page_dots(ui, dots, view, dot);
        hint.max.x = dots.left() - GAP;
    }
    // A mouse turns the page with a swipe too, but has no use for being told.
    if moduwu_design::Metrics::of(ui.ctx()).touch_layout {
        swipe_hint(ui, hint, view, shown_for);
    }
    close_button(&mut ui.new_child(egui::UiBuilder::new().max_rect(close)))
}

/// A hand with "Swipe" beside it, or alone where `rect` has no room for the
/// word, at the left of `rect`. On the first page the hand sweeps left now and
/// then.
fn swipe_hint(ui: &egui::Ui, rect: Rect, view: &TourView<'_>, shown_for: f64) {
    let color = ui.visuals().weak_text_color();
    let hand = egui::pos2(rect.left() + HINT_INSET + HINT_GLYPH * 0.5, rect.center().y);
    let sweep = if view.first() && view.takes_input() {
        hint_sweep(ui.ctx(), shown_for)
    } else {
        0.0
    };
    moduwu_design::GlyphPlace::At(hand - egui::vec2(sweep * HINT_SWEEP, 0.0)).paint(
        ui.painter(),
        egui_phosphor::bold::HAND_SWIPE_LEFT,
        egui::FontId::proportional(HINT_GLYPH),
        color,
    );
    let font = egui::TextStyle::Small.resolve(ui.style());
    let text = ui
        .painter()
        .layout_no_wrap(tr("Swipe").to_owned(), font, color);
    let left = hand.x + HINT_GLYPH * 0.5 + HINT_GAP;
    if left + text.size().x <= rect.right() {
        let top = rect.center().y - text.size().y * 0.5;
        ui.painter().galley(egui::pos2(left, top), text, color);
    }
    ui.interact(rect, ui.id().with("guide-swipe-hint"), egui::Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, tr("Swipe")));
}

/// How far the hint's hand has swept, from 0 to 1 and back, `shown_for`
/// seconds after the bar opened. Each period starts with a rest; where
/// animations are off it only rests.
fn hint_sweep(ctx: &egui::Context, shown_for: f64) -> f32 {
    if ctx.global_style().animation_time <= 0.0 {
        return 0.0;
    }
    let sweeping = shown_for % HINT_PERIOD - (HINT_PERIOD - HINT_SWEEP_SECONDS);
    let (sweep, next_frame) = if sweeping >= 0.0 {
        let way = (sweeping / HINT_SWEEP_SECONDS) as f32;
        ((way * std::f32::consts::PI).sin(), HINT_FRAME)
    } else {
        (0.0, -sweeping)
    };
    ctx.request_repaint_after(Duration::from_secs_f64(next_frame));
    sweep
}

/// Shows the button of `choice`, and returns what it asks for once pressed.
fn button(ui: &mut egui::Ui, choice: &Choice, width: f32) -> Option<TourEvent> {
    moduwu_design::labelled_icon_button(ui, choice.kind, None, choice.label, Some(width))
        .clicked()
        .then_some(choice.event)
}

/// A [`button`] with a taller surface, for the stacked bar.
fn large_button(ui: &mut egui::Ui, choice: &Choice, width: f32) -> Option<TourEvent> {
    moduwu_design::large_labelled_icon_button(ui, choice.kind, None, choice.label, Some(width))
        .clicked()
        .then_some(choice.event)
}

fn close_button(ui: &mut egui::Ui) -> Option<TourEvent> {
    let size = Vec2::splat(moduwu_design::labelled_icon_button_height(ui.ctx()));
    moduwu_design::ghost_icon_button(ui, moduwu_design::Icon::Close, size, tr("Close tutorial"))
        .clicked()
        .then_some(TourEvent::Close)
}

/// How wide the page dots are.
fn dots_width(view: &TourView<'_>) -> f32 {
    (view.count as f32 - 1.0) * (2.0 * DOT_RADIUS + DOT_GAP) + CURRENT_DOT
}

/// A dot for each page that shows, in the middle of `rect`. The current
/// page's is drawn out wide in the accent; `dot`, the current page's position
/// as it glides, moves the wide one from page to page.
fn page_dots(ui: &egui::Ui, rect: Rect, view: &TourView<'_>, dot: f32) {
    let response = ui.interact(rect, ui.id().with("guide-dots"), egui::Sense::hover());
    let label = tr_fmt(
        "Page {page} of {count}",
        &[("page", &(view.position + 1)), ("count", &view.count)],
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &label));
    let visuals = ui.visuals();
    let (weak, strong) = (
        visuals.weak_text_color(),
        moduwu_design::selection_outline(visuals),
    );
    let mut left = rect.center().x - dots_width(view) * 0.5;
    for index in 0..view.count {
        // How much of the current page's dot this one is.
        let current = (1.0 - (index as f32 - dot).abs()).clamp(0.0, 1.0);
        let dot_width = egui::lerp(2.0 * DOT_RADIUS..=CURRENT_DOT, current);
        let pill = Rect::from_min_size(
            egui::pos2(left, rect.center().y - DOT_RADIUS),
            egui::vec2(dot_width, 2.0 * DOT_RADIUS),
        );
        ui.painter()
            .rect_filled(pill, DOT_RADIUS, weak.lerp_to_gamma(strong, current));
        left += dot_width + DOT_GAP;
    }
}
