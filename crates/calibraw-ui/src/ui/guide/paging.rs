//! Paging through a tutorial or slides: the dots, the buttons, the
//! swipe hint, the keys, the swipe and the click, which both share.

use super::motion::{self, Clock, Spring};
use crate::i18n::{tr, tr_fmt};
use eframe::egui::{self, Pos2, Rect, Vec2};
use moduwu_design::ButtonKind;
use std::time::Duration;

/// What the user asked of a tutorial or of slides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GuideEvent {
    Next,
    Back,
    Close,
    /// Close and offer no more tutorials.
    DisableTutorials,
    /// It finished fading out and is gone.
    Finished,
}

/// Where the page shown is among the pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Paging {
    /// From 0.
    pub(crate) position: usize,
    pub(crate) count: usize,
    /// Whether the user's answers count: not while it fades out or waits
    /// under a dialog.
    pub(crate) takes_input: bool,
    /// Whether the first page offers to show no more tutorials in place of
    /// Back: not for one the user asked for.
    pub(crate) can_disable: bool,
    /// Whether a click anywhere beside the buttons is Next: for a mouse. On a
    /// touchscreen a tap is too easily a slip.
    pub(crate) click_turns: bool,
}

impl Paging {
    const fn first(self) -> bool {
        self.position == 0
    }

    const fn last(self) -> bool {
        self.position + 1 >= self.count
    }
}

/// The space between the buttons.
const GAP: f32 = 8.0;
const DOT_RADIUS: f32 = 3.0;
/// The current page's dot is drawn out this wide.
const CURRENT_DOT: f32 = 16.0;
const DOT_GAP: f32 = 6.0;
/// The space between the rows of [`stacked`].
const STACKED_ROW_GAP: f32 = 2.0;
/// The swipe hint's hand, its distance from the controls' edge and from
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

/// The motion of the dots and the swipe hint between frames.
#[derive(Default)]
pub(super) struct PagingMotion {
    /// Where the current page's dot is, as a page position that glides.
    dot: Spring,
    /// When the hint was first drawn, by the input clock: its sweeps are
    /// timed from then.
    opened: Option<f64>,
}

impl PagingMotion {
    /// Moves the dots on by a frame; returns whether they still move.
    pub(super) fn step(&mut self, paging: Paging, clock: Clock) -> bool {
        let position = paging.position as f32;
        self.dot.step(position, motion::GLIDE, clock);
        self.dot.value() != position
    }
}

/// How far across a swipe goes to turn the page, in points: about a
/// fingertip's touch target, clear of a tap that slips.
const SWIPE_DISTANCE: f32 = 48.0;

/// Right arrow or Enter for Next, left arrow for Back, Escape to close.
/// Enter is left to a focused button, which it presses.
pub(super) fn keys(ctx: &egui::Context, paging: Paging) -> Option<GuideEvent> {
    let focused = ctx.memory(|memory| memory.focused().is_some());
    ctx.input_mut(|input| {
        if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
            Some(GuideEvent::Close)
        } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)
            || (!focused && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
        {
            Some(GuideEvent::Next)
        } else if !paging.first() && input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)
        {
            Some(GuideEvent::Back)
        } else {
            None
        }
    })
}

/// A swipe anywhere on `screen`: to the left for Next, which is Done on the
/// last page, to the right for Back; or, where [`Paging::click_turns`], a
/// click for Next. `from` keeps where the swipe began.
///
/// The page turns once the finger lifts, so moving it back calls the turn
/// off. Nothing follows the finger and nothing bounces at the first and last
/// page, on purpose: US 7,469,381 claims content that does, dragged past its
/// edge.
pub(super) fn swipe_or_click(
    ui: &egui::Ui,
    paging: Paging,
    screen: Rect,
    from: &mut Option<Pos2>,
) -> Option<GuideEvent> {
    // Not `Sense::drag()` or `click()`, which the Tab key would stop at.
    let sense = if paging.click_turns {
        egui::Sense::DRAG | egui::Sense::CLICK
    } else {
        egui::Sense::DRAG
    };
    let response = ui.interact(screen, ui.id().with("guide-swipe"), sense);
    if response.clicked() && paging.takes_input {
        return Some(GuideEvent::Next);
    }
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
    if !paging.takes_input || !response.drag_stopped_by(egui::PointerButton::Primary) {
        return None;
    }
    let travel = response.interact_pointer_pos()? - from;
    if travel.x.abs() < SWIPE_DISTANCE || travel.x.abs() <= travel.y.abs() {
        None
    } else if travel.x < 0.0 {
        Some(GuideEvent::Next)
    } else {
        (!paging.first()).then_some(GuideEvent::Back)
    }
}

/// A button of the controls: its look, its label, what it asks for and how wide it
/// is.
struct Choice {
    /// Back is off on a first page that has nowhere to go back to.
    enabled: bool,
    kind: ButtonKind,
    label: &'static str,
    event: GuideEvent,
    width: f32,
}

/// Back (or, on the first page, Don't show tutorials) and its Next
/// or Done, each as wide as the wider of its two labels on every page, so the
/// controls keep their size as they change.
fn choices(ui: &egui::Ui, paging: Paging) -> [Choice; 2] {
    let choice = |enabled, kind, labels: [&'static str; 2], second: bool, event| Choice {
        enabled,
        kind,
        label: labels[usize::from(second)],
        event,
        width: labels
            .map(|label| moduwu_design::labelled_icon_button_width(ui, label))
            .into_iter()
            .fold(0.0, f32::max),
    };
    let disables = paging.can_disable && paging.first();
    let disable = if paging.can_disable {
        tr("Don't show tutorials")
    } else {
        tr("Back")
    };
    [
        choice(
            disables || !paging.first(),
            ButtonKind::Secondary,
            [tr("Back"), disable],
            disables,
            if disables {
                GuideEvent::DisableTutorials
            } else {
                GuideEvent::Back
            },
        ),
        choice(
            true,
            ButtonKind::Primary,
            [tr("Next"), tr("Done")],
            paging.last(),
            GuideEvent::Next,
        ),
    ]
}

/// The controls in one row.
pub(super) fn row(ui: &mut egui::Ui, paging: Paging, motion: &PagingMotion) -> Option<GuideEvent> {
    let [secondary, primary] = choices(ui, paging);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        if paging.count > 1 {
            let height = moduwu_design::labelled_icon_button_height(ui.ctx());
            let size = egui::vec2(dots_width(paging) + 2.0 * DOT_GAP, height);
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            page_dots(ui, rect, paging, motion.dot.value());
        }
        let secondary = button(ui, &secondary, secondary.width);
        let primary = button(ui, &primary, primary.width);
        secondary.or(primary).or(close_button(ui))
    })
    .inner
}

/// About how tall [`stacked`] is, for a layout made before it was drawn.
pub(super) fn stacked_height(ctx: &egui::Context) -> f32 {
    2.0 * moduwu_design::labelled_icon_button_height(ctx) + STACKED_ROW_GAP
}

/// The controls in rows `width` wide, for narrow windows: a header over
/// the buttons, or with a single page, which has no dots, close beside them
/// where that fits. The buttons share a row, halves where both fit, else the
/// primary takes what the other leaves; where they do not fit in one, each has
/// its own.
pub(super) fn stacked(
    ui: &mut egui::Ui,
    paging: Paging,
    width: f32,
    motion: &mut PagingMotion,
) -> Option<GuideEvent> {
    let [secondary, primary] = choices(ui, paging);
    ui.set_width(width);
    ui.spacing_mut().item_spacing = egui::vec2(GAP, STACKED_ROW_GAP);
    let beside_close = width - GAP - moduwu_design::labelled_icon_button_height(ui.ctx());
    let natural = secondary.width + GAP + primary.width;
    if paging.count < 2 && natural <= beside_close {
        return ui
            .horizontal(|ui| {
                let pressed = large_button(ui, &secondary, secondary.width);
                let rest = beside_close - GAP - secondary.width;
                let pressed = pressed.or(large_button(ui, &primary, rest));
                pressed.or(close_button(ui))
            })
            .inner;
    }
    let closed = stacked_header(ui, paging, width, motion);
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

/// The first of the stacked rows: the swipe hint, the page dots in the middle
/// and close.
fn stacked_header(
    ui: &mut egui::Ui,
    paging: Paging,
    width: f32,
    motion: &mut PagingMotion,
) -> Option<GuideEvent> {
    let height = moduwu_design::labelled_icon_button_height(ui.ctx());
    let (header, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let close = header.with_min_x(header.right() - height);
    let mut hint = header.with_max_x(close.left() - GAP);
    if paging.count > 1 {
        // Room on both sides for close and for the hint's hand, which shows
        // without its word where the dots leave no more.
        let beside = height.max(HINT_INSET + HINT_GLYPH) + GAP;
        let dots = if dots_width(paging) <= width - 2.0 * beside {
            let size = egui::vec2(dots_width(paging), height);
            let dots = Rect::from_center_size(header.center(), size);
            page_dots(ui, dots, paging, motion.dot.value());
            dots
        } else {
            page_number(ui, header.center(), paging)
        };
        hint.max.x = dots.left() - GAP;
    }
    // A mouse turns the page with a swipe too, but has no use for being told.
    if moduwu_design::Metrics::of(ui.ctx()).touch_layout {
        let now = ui.input(|input| input.time);
        let shown_for = now - *motion.opened.get_or_insert(now);
        swipe_hint(ui, hint, paging, shown_for);
    }
    close_button(&mut ui.new_child(egui::UiBuilder::new().max_rect(close)))
}

/// A hand with "Swipe" beside it, or alone where `rect` has no room for the
/// word, at the left of `rect`. On the first page the hand sweeps left now and
/// then.
fn swipe_hint(ui: &egui::Ui, rect: Rect, paging: Paging, shown_for: f64) {
    let color = ui.visuals().weak_text_color();
    let hand = egui::pos2(rect.left() + HINT_INSET + HINT_GLYPH * 0.5, rect.center().y);
    let sweep = if paging.first() && paging.takes_input {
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
/// seconds after the controls opened. Each period starts with a rest; where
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
fn button(ui: &mut egui::Ui, choice: &Choice, width: f32) -> Option<GuideEvent> {
    ui.add_enabled_ui(choice.enabled, |ui| {
        moduwu_design::labelled_icon_button(ui, choice.kind, None, choice.label, Some(width))
    })
    .inner
    .clicked()
    .then_some(choice.event)
}

/// A [`button`] with a taller surface, for the stacked rows.
fn large_button(ui: &mut egui::Ui, choice: &Choice, width: f32) -> Option<GuideEvent> {
    ui.add_enabled_ui(choice.enabled, |ui| {
        moduwu_design::large_labelled_icon_button(ui, choice.kind, None, choice.label, Some(width))
    })
    .inner
    .clicked()
    .then_some(choice.event)
}

fn close_button(ui: &mut egui::Ui) -> Option<GuideEvent> {
    let size = Vec2::splat(moduwu_design::labelled_icon_button_height(ui.ctx()));
    moduwu_design::ghost_icon_button(ui, moduwu_design::Icon::Close, size, tr("Close tutorial"))
        .clicked()
        .then_some(GuideEvent::Close)
}

/// How wide the page dots are.
fn dots_width(paging: Paging) -> f32 {
    (paging.count as f32 - 1.0) * (2.0 * DOT_RADIUS + DOT_GAP) + CURRENT_DOT
}

/// The current page's number and how many there are, centred at `center`, where
/// there are too many pages for dots. Returns where it is.
fn page_number(ui: &egui::Ui, center: Pos2, paging: Paging) -> Rect {
    let color = ui.visuals().weak_text_color();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = format!("{} / {}", paging.position + 1, paging.count);
    let text = ui.painter().layout_no_wrap(text, font, color);
    let rect = Rect::from_center_size(center, text.size());
    ui.painter().galley(rect.min, text, color);
    page_label(ui, rect, paging);
    rect
}

/// Names the page for screen readers at `rect`.
fn page_label(ui: &egui::Ui, rect: Rect, paging: Paging) {
    let response = ui.interact(rect, ui.id().with("guide-dots"), egui::Sense::hover());
    let label = tr_fmt(
        "Page {page} of {count}",
        &[("page", &(paging.position + 1)), ("count", &paging.count)],
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &label));
}

/// A dot for each page that shows, in the middle of `rect`. The current
/// page's is drawn out wide in the accent; `dot`, the current page's position
/// as it glides, moves the wide one from page to page.
fn page_dots(ui: &egui::Ui, rect: Rect, paging: Paging, dot: f32) {
    page_label(ui, rect, paging);
    let visuals = ui.visuals();
    let (weak, strong) = (
        visuals.weak_text_color(),
        moduwu_design::selection_outline(visuals),
    );
    let mut left = rect.center().x - dots_width(paging) * 0.5;
    for index in 0..paging.count {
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
