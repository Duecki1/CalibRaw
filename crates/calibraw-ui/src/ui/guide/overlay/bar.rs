//! The tutorial's bar: where the page is among the pages, Back (or, on the
//! first page, Don't show tutorials), Next or Done, and close. It sits at
//! an edge of the window, clear of the spots and callouts, and moves only
//! when what a page points at would be under it.

use super::{TourEvent, TourView, EDGE_MARGIN};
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
    let covered = |place: (f32, f32)| -> f32 {
        let rect = at(place);
        obstacles
            .iter()
            .map(|other| {
                let both = rect.intersect(*other);
                if both.is_positive() {
                    both.area()
                } else {
                    0.0
                }
            })
            .sum()
    };
    let mut place = motion.place.unwrap_or(PLACES[0]);
    let mut least = covered(place);
    if least > 0.0 {
        for other in PLACES {
            let cover = covered(other);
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

/// Draws the bar at `rect`, faded to `opacity`, and returns the button
/// pressed. Its buttons are as wide on every page, so the bar keeps its size
/// as the labels change. Records its size for the next frame.
pub(super) fn show(
    ui: &mut egui::Ui,
    view: &TourView<'_>,
    motion: &mut BarMotion,
    rect: Rect,
    opacity: f32,
) -> Option<TourEvent> {
    let mut event = None;
    let visuals = ui.visuals().clone();
    let stacked = stacked(view.safe.shrink(EDGE_MARGIN));
    let height = moduwu_design::labelled_icon_button_height(ui.ctx());
    let radius = if stacked {
        moduwu_design::Metrics::of(ui.ctx()).card_radius
    } else {
        height * 0.5 + PADDING
    };
    let (dont_show, back, next, done) = (
        tr("Don't show tutorials"),
        tr("Back"),
        tr("Next"),
        tr("Done"),
    );
    let secondary = if view.position == 0 {
        (dont_show, TourEvent::DisableTutorials)
    } else {
        (back, TourEvent::Back)
    };
    let primary = (
        if view.position + 1 >= view.count {
            done
        } else {
            next
        },
        TourEvent::Next,
    );
    let natural = |labels: [&str; 2]| {
        labels
            .map(|label| moduwu_design::labelled_icon_button_width(ui, label))
            .into_iter()
            .fold(0.0, f32::max)
    };
    let (secondary_width, primary_width) = (natural([dont_show, back]), natural([next, done]));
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
        ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
        let takes_input = !view.closing && !view.paused;
        let mut clicked = |response: egui::Response, choice: TourEvent| {
            if response.clicked() && takes_input {
                event = Some(choice);
            }
        };
        let close_size = Vec2::splat(height);
        if stacked {
            let width = rect.width() - 2.0 * PADDING;
            ui.set_width(width);
            ui.horizontal(|ui| {
                page_dots(ui, view, height, dot);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    clicked(close_button(ui, close_size), TourEvent::Close);
                });
            });
            // Halves where both fit, else the primary takes what the other
            // leaves, else a row each.
            let half = (width - GAP) * 0.5;
            let secondary_width = if secondary_width.max(primary_width) <= half {
                half
            } else {
                secondary_width
            };
            if secondary_width + GAP + primary_width <= width {
                ui.horizontal(|ui| {
                    clicked(button(ui, false, secondary.0, secondary_width), secondary.1);
                    let rest = width - GAP - secondary_width;
                    clicked(button(ui, true, primary.0, rest), primary.1);
                });
            } else {
                clicked(button(ui, false, secondary.0, width), secondary.1);
                clicked(button(ui, true, primary.0, width), primary.1);
            }
        } else {
            ui.horizontal(|ui| {
                page_dots(ui, view, height, dot);
                clicked(button(ui, false, secondary.0, secondary_width), secondary.1);
                clicked(button(ui, true, primary.0, primary_width), primary.1);
                clicked(close_button(ui, close_size), TourEvent::Close);
            });
        }
    });
    motion.size = Some(shown.response.rect.size());
    event
}

fn button(ui: &mut egui::Ui, primary: bool, label: &str, width: f32) -> egui::Response {
    let kind = if primary {
        moduwu_design::ButtonKind::Primary
    } else {
        moduwu_design::ButtonKind::Secondary
    };
    moduwu_design::labelled_icon_button(ui, kind, None, label, Some(width))
}

fn close_button(ui: &mut egui::Ui, size: Vec2) -> egui::Response {
    moduwu_design::ghost_icon_button(ui, moduwu_design::Icon::Close, size, tr("Close tutorial"))
}

/// A dot for each page that shows. The current page's is drawn out wide in
/// the accent; `dot`, the current page's position as it glides, moves the
/// wide one from page to page.
fn page_dots(ui: &mut egui::Ui, view: &TourView<'_>, height: f32, dot: f32) {
    if view.count < 2 {
        return;
    }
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
