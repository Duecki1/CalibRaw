//! The callouts: a small card for each spot with its title and a sentence
//! or two, beside the spot where there is room, with an arrow to it. A card
//! keeps its side of the spot while it still fits there, and glides when it
//! has to move.

use super::{Target, TourView};
use crate::ui::guide::motion::{self, Clock, Spring, SpringPos};
use crate::ui::guide::tour::{Spot, MAX_SPOTS};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use std::sync::Arc;

/// The widest a card's text runs, in points.
const TEXT_WIDTH: f32 = 280.0;
const PADDING: f32 = 12.0;
/// Space between a card's title and its text.
const TITLE_GAP: f32 = 4.0;
/// The gap between a card and its spot, which its arrow spans.
const GAP: f32 = 40.0;
/// The space a card slid clear of something keeps from it.
const CLEARANCE: f32 = 10.0;
/// How much more of what it keeps clear of a card may cover, in square
/// points, and still keep its side rather than move to the best one.
const KEEP_SIDE_SLACK: f32 = 1.0;
/// The arrow keeps this far from the card and the spot.
const ARROW_INSET: f32 = 4.0;
/// Shorter arrows are left out.
const MIN_ARROW: f32 = 20.0;
/// How far an arrow bows, as a share of its length.
const ARROW_BOW: f32 = 0.18;
const ARROW_WIDTH: f32 = 2.0;
const ARROW_HEAD: f32 = 9.0;
/// Stiffness of an arrow growing towards its spot.
const ARROW_GROWTH: f32 = 14.0;

/// The cards' motion between frames.
#[derive(Default)]
pub(super) struct CalloutMotion {
    shown: Option<Callouts>,
    /// The cards' fade, for a page change.
    fade: Spring,
}

/// One page's cards, which stay where they were while they fade out for the
/// next page's.
struct Callouts {
    page: usize,
    cards: [Option<Card>; MAX_SPOTS],
}

/// A card laid out for its spot.
struct Card {
    /// Where the card goes.
    target: Rect,
    /// The side of its spot it is on; `None` over the spot, where no side has
    /// room.
    side: Option<Side>,
    /// The spot it points at.
    spot: Rect,
    /// Its top-left corner as it glides to `target`.
    position: SpringPos,
    /// Fades the card on its own as its spot goes and comes back.
    alpha: Spring,
    /// How far its arrow has grown towards the spot.
    growth: Spring,
    text: Text,
}

impl Card {
    fn rect(&self) -> Rect {
        Rect::from_min_size(self.position.value(), self.target.size())
    }
}

/// A card's text, laid out.
#[derive(Clone)]
struct Text {
    title: Arc<egui::Galley>,
    body: Arc<egui::Galley>,
    /// Both, read out as one label.
    label: String,
}

impl Text {
    /// The text of `spot`, wrapped to fit `safe`, in the theme's text colours
    /// once painted.
    fn of(ui: &egui::Ui, spot: &Spot, safe: Rect) -> Self {
        let wrap = TEXT_WIDTH.min(safe.width() - 2.0 * PADDING).max(1.0);
        let style = ui.style();
        let painter = ui.painter();
        let layout = |text: &str, text_style: egui::TextStyle| {
            painter.layout(
                text.to_owned(),
                text_style.resolve(style),
                Color32::PLACEHOLDER,
                wrap,
            )
        };
        Self {
            title: layout(spot.title, egui::TextStyle::Heading),
            body: layout(spot.body, egui::TextStyle::Body),
            label: format!("{}. {}", spot.title, spot.body),
        }
    }

    /// The card's size around the text.
    fn card_size(&self) -> Vec2 {
        let (title, body) = (self.title.size(), self.body.size());
        egui::vec2(title.x.max(body.x), title.y + TITLE_GAP + body.y) + Vec2::splat(2.0 * PADDING)
    }
}

/// Where the cards are going, for the bar to keep clear of.
pub(super) fn rects(motion: &CalloutMotion) -> Vec<Rect> {
    motion
        .shown
        .iter()
        .flat_map(|shown| shown.cards.iter().flatten())
        .filter(|card| card.alpha.value() > 0.0)
        .map(|card| card.target)
        .collect()
}

/// Lays out the cards of the page shown, clear of the spots in `targets`
/// and the `bar`, and fades between pages: the shown page's cards fade out,
/// then the new page's are laid out and fade in while their arrows grow.
/// Returns whether they still move.
pub(super) fn step(
    ui: &egui::Ui,
    motion: &mut CalloutMotion,
    view: &TourView<'_>,
    targets: &[Target; MAX_SPOTS],
    safe: Rect,
    bar: Rect,
    clock: Clock,
) -> bool {
    let current = motion
        .shown
        .as_ref()
        .is_some_and(|shown| shown.page == view.page);
    if !current {
        motion.fade.step(0.0, motion::FADE_OUT, clock);
        if motion.shown.is_some() && motion.fade.value() >= 0.02 {
            return true;
        }
        motion.shown = Some(Callouts {
            page: view.page,
            cards: Default::default(),
        });
        motion.fade = Spring::at(0.0);
    }
    let Some(shown) = motion.shown.as_mut() else {
        return false;
    };
    // A card whose spot shows only once the page has faded in fades in on
    // its own.
    let late = motion.fade.value() > 0.0;
    // Cards keep clear of every spot, the bar, each other and the cards
    // waiting for their spots.
    let mut avoid: Vec<Rect> = targets.iter().filter_map(|target| target.rect()).collect();
    avoid.push(bar);
    avoid.extend(
        shown
            .cards
            .iter()
            .zip(targets)
            .filter(|(_, target)| matches!(target, Target::Pending))
            .filter_map(|(card, _)| card.as_ref().map(|card| card.target)),
    );
    let mut moving = false;
    for (index, slot) in shown.cards.iter_mut().enumerate() {
        match (view.spots.get(index), targets[index]) {
            (Some(spot), Target::Shown(target)) => {
                let text = Text::of(ui, spot, safe);
                let previous = slot.as_ref().and_then(|card| card.side);
                let (rect, side) = place(target, text.card_size(), &avoid, safe, previous);
                avoid.push(rect);
                let card = slot.get_or_insert_with(|| Card {
                    target: rect,
                    side,
                    spot: target,
                    position: SpringPos::at(rect.min),
                    alpha: Spring::at(if late { 0.0 } else { 1.0 }),
                    growth: Spring::at(0.0),
                    text: text.clone(),
                });
                card.position.step(rect.min, motion::GLIDE, clock);
                card.target = rect;
                card.side = side;
                card.spot = target;
                card.text = text;
                card.alpha.step(1.0, motion::FADE_IN, clock);
                card.growth.step(1.0, ARROW_GROWTH, clock);
                moving |= !card.position.settled(rect.min, motion::GLIDE)
                    || card.alpha.value() < 1.0
                    || card.growth.value() < 1.0;
            }
            // Its spot waits for its thing to scroll into view, and the card
            // waits where it was.
            (Some(_), Target::Pending) => {}
            // A spot that went keeps its card where it was while it fades.
            _ => {
                if let Some(card) = slot {
                    card.alpha.step(0.0, motion::FADE_OUT, clock);
                    moving |= card.alpha.value() > 0.0;
                }
            }
        }
    }
    motion.fade.step(1.0, motion::FADE_IN, clock);
    moving || motion.fade.value() < 1.0
}

/// Where the card of `size` for the spot at `target` goes, and on which side
/// of it: beside it where a side has room. Of the places beside it, the one
/// covering least of `avoid`; then one centred on the spot rather than slid
/// along it; then the one nearest the middle of the window, where panels and
/// bars are not. It keeps the side it was on, `previous`, while that covers
/// about as little. Where no side has room, it goes over the spot.
fn place(
    target: Rect,
    size: Vec2,
    avoid: &[Rect],
    safe: Rect,
    previous: Option<Side>,
) -> (Rect, Option<Side>) {
    let covered = |rect: Rect| -> f32 { avoid.iter().map(|other| overlap(rect, *other)).sum() };
    let places: Vec<Place> = Side::ALL
        .into_iter()
        .filter(|side| side.room(target, safe) >= side.needs(size))
        .flat_map(|side| {
            side.candidates(target, size, avoid, safe)
                .into_iter()
                .map(move |(rect, slid)| (side, rect, slid))
        })
        .map(|(side, rect, slid)| Place {
            side,
            rect,
            cover: covered(rect),
            slid,
            from_middle: rect.center().distance(safe.center()),
        })
        .collect();
    let order = |a: &&Place, b: &&Place| {
        a.cover
            .total_cmp(&b.cover)
            .then(a.slid.total_cmp(&b.slid))
            .then(a.from_middle.total_cmp(&b.from_middle))
    };
    let least = places
        .iter()
        .map(|place| place.cover)
        .fold(f32::INFINITY, f32::min);
    let kept = previous.and_then(|previous| {
        places
            .iter()
            .filter(|place| place.side == previous && place.cover <= least + KEEP_SIDE_SLACK)
            .min_by(order)
    });
    match kept.or_else(|| places.iter().min_by(order)) {
        Some(place) => (place.rect, Some(place.side)),
        None => (over(target, size, avoid, safe), None),
    }
}

/// A place for a card beside its spot.
struct Place {
    side: Side,
    rect: Rect,
    /// How much of what the card keeps clear of it covers, in square points.
    cover: f32,
    /// How far it slid along the spot from the middle of its side.
    slid: f32,
    /// How far it is from the middle of the window.
    from_middle: f32,
}

/// The card of `size` over the spot at `target`, where no side has room:
/// centred on it, or slid clear of what that covers of `avoid` but the spot
/// itself, whichever covers least, and of those the nearest the spot.
fn over(target: Rect, size: Vec2, avoid: &[Rect], safe: Rect) -> Rect {
    let others: Vec<Rect> = avoid
        .iter()
        .copied()
        .filter(|other| *other != target)
        .collect();
    let covered = |rect: Rect| -> f32 { others.iter().map(|other| overlap(rect, *other)).sum() };
    let centred = keep_inside(Rect::from_center_size(target.center(), size), safe);
    let slid = others
        .iter()
        .filter(|other| overlap(centred, **other) > 0.0)
        .flat_map(|other| clear_of(centred, *other))
        .map(|rect| keep_inside(rect, safe));
    std::iter::once(centred)
        .chain(slid)
        .map(|rect| (rect, covered(rect), rect.center().distance(target.center())))
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)))
        .map_or(centred, |(rect, ..)| rect)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Right,
    Left,
    Below,
    Above,
}

impl Side {
    const ALL: [Self; 4] = [Self::Right, Self::Left, Self::Below, Self::Above];

    fn room(self, target: Rect, safe: Rect) -> f32 {
        match self {
            Self::Right => safe.right() - target.right(),
            Self::Left => target.left() - safe.left(),
            Self::Below => safe.bottom() - target.bottom(),
            Self::Above => target.top() - safe.top(),
        }
    }

    fn needs(self, size: Vec2) -> f32 {
        GAP + match self {
            Self::Right | Self::Left => size.x,
            Self::Below | Self::Above => size.y,
        }
    }

    /// The card of `size` on this side of `target`: centred on it, and slid
    /// along it clear of each of `avoid` the centred one covers, as long as
    /// it still faces the spot; each with how far it slid.
    fn candidates(self, target: Rect, size: Vec2, avoid: &[Rect], safe: Rect) -> Vec<(Rect, f32)> {
        let center = target.center();
        let min = match self {
            Self::Right => egui::pos2(target.right() + GAP, center.y - size.y * 0.5),
            Self::Left => egui::pos2(target.left() - GAP - size.x, center.y - size.y * 0.5),
            Self::Below => egui::pos2(center.x - size.x * 0.5, target.bottom() + GAP),
            Self::Above => egui::pos2(center.x - size.x * 0.5, target.top() - GAP - size.y),
        };
        let centred = keep_inside(Rect::from_min_size(min, size), safe);
        // Along the side: up and down beside the spot, left and right above
        // or below it.
        let along = match self {
            Self::Right | Self::Left => 0..2,
            Self::Below | Self::Above => 2..4,
        };
        let slid = avoid
            .iter()
            .filter(|other| overlap(centred, **other) > 0.0)
            .flat_map(|other| clear_of(centred, *other)[along.clone()].to_vec())
            .map(|rect| keep_inside(rect, safe))
            .filter(|rect| self.faces(*rect, target))
            .map(|rect| (rect, rect.center().distance(centred.center())));
        std::iter::once((centred, 0.0)).chain(slid).collect()
    }

    /// Whether `card`, slid along this side of `target`, still faces it
    /// within the gap its arrow spans.
    fn faces(self, card: Rect, target: Rect) -> bool {
        match self {
            Self::Right | Self::Left => {
                card.bottom() >= target.top() - GAP && card.top() <= target.bottom() + GAP
            }
            Self::Below | Self::Above => {
                card.right() >= target.left() - GAP && card.left() <= target.right() + GAP
            }
        }
    }
}

/// `rect` moved just clear of `other`: above it, below it, left of it and
/// right of it.
fn clear_of(rect: Rect, other: Rect) -> [Rect; 4] {
    [
        egui::vec2(0.0, other.top() - CLEARANCE - rect.bottom()),
        egui::vec2(0.0, other.bottom() + CLEARANCE - rect.top()),
        egui::vec2(other.left() - CLEARANCE - rect.right(), 0.0),
        egui::vec2(other.right() + CLEARANCE - rect.left(), 0.0),
    ]
    .map(|shift| rect.translate(shift))
}

/// `rect` moved, not resized, into `bounds` as far as it fits.
fn keep_inside(rect: Rect, bounds: Rect) -> Rect {
    let mut shift = Vec2::ZERO;
    if rect.right() > bounds.right() {
        shift.x = bounds.right() - rect.right();
    }
    if rect.left() + shift.x < bounds.left() {
        shift.x = bounds.left() - rect.left();
    }
    if rect.bottom() > bounds.bottom() {
        shift.y = bounds.bottom() - rect.bottom();
    }
    if rect.top() + shift.y < bounds.top() {
        shift.y = bounds.top() - rect.top();
    }
    rect.translate(shift)
}

fn overlap(a: Rect, b: Rect) -> f32 {
    let both = a.intersect(b);
    if both.is_positive() {
        both.area()
    } else {
        0.0
    }
}

/// The cards and their arrows, as far as they have grown, faded with the
/// scrim's `opacity`: each a small card in the theme's window colours.
pub(super) fn paint(ui: &egui::Ui, motion: &CalloutMotion, opacity: f32) {
    let Some(shown) = motion.shown.as_ref() else {
        return;
    };
    let visuals = ui.visuals();
    let arrow = egui::Stroke::new(ARROW_WIDTH, moduwu_design::selection_outline(visuals));
    let radius = moduwu_design::Metrics::of(ui.ctx()).card_radius;
    for (index, card) in shown.cards.iter().enumerate() {
        let Some(card) = card else {
            continue;
        };
        let alpha = opacity * motion.fade.value() * card.alpha.value();
        if alpha <= 0.0 {
            continue;
        }
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(alpha);
        let rect = card.rect();
        if card.side.is_some() {
            if let Some((from, to)) = arrow_between(rect, card.spot) {
                paint_arrow(&painter, from, to, card.growth.value(), arrow);
            }
        }
        painter.add(visuals.popup_shadow.as_shape(rect, radius));
        painter.rect(
            rect,
            radius,
            visuals.window_fill,
            visuals.window_stroke,
            egui::StrokeKind::Inside,
        );
        let text = rect.shrink(PADDING);
        painter.galley(
            text.min,
            Arc::clone(&card.text.title),
            visuals.strong_text_color(),
        );
        painter.galley(
            text.min + egui::vec2(0.0, card.text.title.size().y + TITLE_GAP),
            Arc::clone(&card.text.body),
            visuals.text_color(),
        );
        // Read out as one label.
        let response = ui.interact(
            rect,
            ui.id().with(("guide-callout", index)),
            egui::Sense::hover(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &card.text.label)
        });
    }
}

/// The arrow from the edge of `card` facing `spot` to the nearest point of
/// the spot's edge, stopping short of both.
fn arrow_between(card: Rect, spot: Rect) -> Option<(Pos2, Pos2)> {
    let start = card.clamp(spot.center());
    let end = spot.clamp(start);
    let along = end - start;
    let length = along.length();
    if length < MIN_ARROW + 2.0 * ARROW_INSET {
        return None;
    }
    let direction = along / length;
    Some((
        start + direction * ARROW_INSET,
        end - direction * ARROW_INSET,
    ))
}

/// A slightly bowed arrow from `from` to `to`, drawn up to `growth` of its
/// length, with an open head where it has got to.
fn paint_arrow(painter: &egui::Painter, from: Pos2, to: Pos2, growth: f32, stroke: egui::Stroke) {
    if growth <= 0.0 {
        return;
    }
    let along = to - from;
    let normal = egui::vec2(-along.y, along.x) * ARROW_BOW;
    let control = from + along * 0.5 + normal;
    // A quadratic Bézier curve and its tangent.
    let point = |t: f32| -> Pos2 {
        let u = 1.0 - t;
        (from.to_vec2() * (u * u) + control.to_vec2() * (2.0 * u * t) + to.to_vec2() * (t * t))
            .to_pos2()
    };
    let tangent =
        |t: f32| -> Vec2 { (control - from) * (2.0 * (1.0 - t)) + (to - control) * (2.0 * t) };
    const STEPS: u32 = 16;
    let points: Vec<Pos2> = (0..=STEPS)
        .map(|step| point(growth * step as f32 / STEPS as f32))
        .collect();
    painter.add(egui::Shape::line(points, stroke));
    let tip = point(growth);
    let back = -tangent(growth).normalized() * ARROW_HEAD;
    let [left, right] = [-30.0_f32, 30.0]
        .map(|angle| tip + egui::emath::Rot2::from_angle(angle.to_radians()) * back);
    // One path through the tip, so the head's two strokes meet cleanly.
    painter.add(egui::Shape::line(vec![left, tip, right], stroke));
}
