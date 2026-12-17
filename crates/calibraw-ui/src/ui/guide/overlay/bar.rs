//! The tutorial's bar: where the page is among the pages, Back (or, on the
//! first page, Don't show tutorials), Next or Done, and close. It sits at
//! an edge of the window, clear of the spots and callouts, and moves only
//! when what a page points at would be under it.

use super::{covered, TourEvent, TourView, EDGE_MARGIN};
use crate::i18n::{tr, tr_fmt};
use crate::ui::guide::motion::{self, Clock, Spring};
use eframe::egui::{self, Rect, Vec2};

/// Narrower windows stack the bar in rows.
const STACKED_WIDTH: f32 = 520.0;
/// The space between the bar's buttons.
const GAP: f32 = 8.0;
const PADDING: f32 = 6.0;
const DOT_RADIUS: f32 = 3.0;
/// The current page's dot is drawn out this wide.
const CURRENT_DOT: f32 = 16.0;
const DOT_GAP: f32 = 6.0;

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

/// Moves the bar on by a frame in `safe`. It stays where it is unless that
/// covers some of `obstacles` (the spots, and the callouts as last placed),
/// and then takes the place covering clearly least of them.
pub(super) fn step(
    ui: &egui::Ui,
    motion: &mut BarMotion,
    view: &TourView<'_>,
    safe: Rect,
    obstacles: &[Rect],
    clock: Clock,
) -> BarPlace {
    // Before it was first drawn the bar's size is a guess; that frame shows
    // the scrim only beginning to fade in.
    let mut size = motion.size.unwrap_or_else(|| {
        let row = moduwu_design::labelled_icon_button_height(ui.ctx()) + 2.0 * PADDING;
        egui::vec2(360.0_f32.min(safe.width()), row)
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
    let mut least = covered(at(place), obstacles);
    if least > 0.0 {
        for other in PLACES {
            let cover = covered(at(other), obstacles);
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

/// A button of the bar: its label, what it asks for and how wide it is.
struct Choice {
    label: &'static str,
    event: TourEvent,
    width: f32,
}

/// The bar's Back (or, on the first page, Don't show tutorials) and its Next
/// or Done, each as wide as the wider of its two labels on every page, so the
/// bar keeps its size as they change.
fn choices(ui: &egui::Ui, view: &TourView<'_>) -> [Choice; 2] {
    let choice = |labels: [&'static str; 2], second: bool, event: TourEvent| Choice {
        label: labels[usize::from(second)],
        event,
        width: labels
            .map(|label| moduwu_design::labelled_icon_button_width(ui, label))
            .into_iter()
            .fold(0.0, f32::max),
    };
    [
        choice(
            [tr("Back"), tr("Don't show tutorials")],
            view.first(),
            if view.first() {
                TourEvent::DisableTutorials
            } else {
                TourEvent::Back
            },
        ),
        choice([tr("Next"), tr("Done")], view.last(), TourEvent::Next),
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
    let radius = if stacked {
        moduwu_design::Metrics::of(ui.ctx()).card_radius
    } else {
        moduwu_design::labelled_icon_button_height(ui.ctx()) * 0.5 + PADDING
    };
    let dot = motion.dot.value();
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
        .inner_margin(PADDING);
    let shown = frame.show(&mut child, |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
        if stacked {
            show_stacked(ui, view, rect.width() - 2.0 * PADDING, dot)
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
        page_dots(ui, view, dot);
        let secondary = button(ui, false, &secondary, secondary.width);
        let primary = button(ui, true, &primary, primary.width);
        secondary.or(primary).or(close_button(ui))
    })
    .inner
}

/// The bar's content in rows `width` wide, for narrow windows. Its buttons
/// share a row, halves where both fit, else the primary takes what the other
/// leaves; where they do not fit in one, each has its own.
fn show_stacked(ui: &mut egui::Ui, view: &TourView<'_>, width: f32, dot: f32) -> Option<TourEvent> {
    let [secondary, primary] = choices(ui, view);
    ui.set_width(width);
    let closed = ui
        .horizontal(|ui| {
            page_dots(ui, view, dot);
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                close_button,
            )
            .inner
        })
        .inner;
    let half = (width - GAP) * 0.5;
    let secondary_width = if secondary.width.max(primary.width) <= half {
        half
    } else {
        secondary.width
    };
    let pressed = if secondary_width + GAP + primary.width <= width {
        ui.horizontal(|ui| {
            let pressed = button(ui, false, &secondary, secondary_width);
            pressed.or(button(ui, true, &primary, width - GAP - secondary_width))
        })
        .inner
    } else {
        let pressed = button(ui, false, &secondary, width);
        pressed.or(button(ui, true, &primary, width))
    };
    closed.or(pressed)
}

/// Shows the button of `choice`, and returns what it asks for once pressed.
fn button(ui: &mut egui::Ui, primary: bool, choice: &Choice, width: f32) -> Option<TourEvent> {
    let kind = if primary {
        moduwu_design::ButtonKind::Primary
    } else {
        moduwu_design::ButtonKind::Secondary
    };
    moduwu_design::labelled_icon_button(ui, kind, None, choice.label, Some(width))
        .clicked()
        .then_some(choice.event)
}

fn close_button(ui: &mut egui::Ui) -> Option<TourEvent> {
    let size = Vec2::splat(moduwu_design::labelled_icon_button_height(ui.ctx()));
    moduwu_design::ghost_icon_button(ui, moduwu_design::Icon::Close, size, tr("Close tutorial"))
        .clicked()
        .then_some(TourEvent::Close)
}

/// A dot for each page that shows. The current page's is drawn out wide in
/// the accent; `dot`, the current page's position as it glides, moves the
/// wide one from page to page.
fn page_dots(ui: &mut egui::Ui, view: &TourView<'_>, dot: f32) {
    if view.count < 2 {
        return;
    }
    let height = moduwu_design::labelled_icon_button_height(ui.ctx());
    let dots = view.count as f32;
    let width = (dots - 1.0) * (2.0 * DOT_RADIUS + DOT_GAP) + CURRENT_DOT;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width + 2.0 * DOT_GAP, height),
        egui::Sense::hover(),
    );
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
    let mut left = rect.left() + DOT_GAP;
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
