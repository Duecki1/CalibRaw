//! Slides: what a picker offers, one thing a slide, each with a clip or an
//! image, if it has one, over its name and a sentence, and the tutorials' dots, buttons and swipe under them
//! (`paging`). They fill a phone's screen, with the clip beside the text on a
//! sideways one, and take a card over the dimmed app on a tablet.
//!
//! They are for touch, where no feature popup can explain a tile the pointer
//! rests on; only platforms with `PlatformCaps::picker_slides` show them. A
//! picker offers its [`Deck`] as it opens and draws an [`info_button`] that
//! brings the slides back; the app decides whether they show (`app::guide`).
//! Like the tutorial overlay they are an `egui::Modal` painted by hand, as a
//! Moduwu `Dialog` neither fills the screen nor moves from page to page.

use super::media::Player;
use super::motion::{self, Clock, Spring};
use super::paging::{self, GuideEvent, Paging, PagingMotion};
use super::popup::Explainer;
use crate::i18n::tr;
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The edge of the info button, in points: as tall as the row of a picker's
/// first heading.
const INFO_BUTTON: f32 = 36.0;
/// The margin around the slides' content, in points.
const MARGIN: f32 = 16.0;
/// Where there is at least this much room the slides take a card this large
/// rather than the whole screen.
const CARD_ROOM: Vec2 = Vec2::new(600.0, 600.0);
const CARD: Vec2 = Vec2::new(460.0, 640.0);
/// A placeholder's height over its width, until a clip replaces it.
const PLACEHOLDER_ASPECT: f32 = 3.0 / 4.0;
/// Less room than this in height shows the text alone.
const MIN_MEDIA: f32 = 72.0;
/// The space between the clip, the text and the controls.
const GAP: f32 = 20.0;
const TITLE_GAP: f32 = 8.0;
/// How far a slide moves as it comes and goes, as a share of its width.
const TRAVEL: f32 = 0.35;
/// The dimming behind the card.
const SCRIM_ALPHA: f32 = 0.5;

/// The slides of one picker.
#[derive(Clone)]
pub(crate) struct Deck {
    /// Saved in settings once they were shown, beside the tutorials' keys;
    /// never change an existing key.
    pub(crate) key: &'static str,
    /// Never empty.
    pub(crate) slides: Vec<Explainer>,
}

/// A deck a view asked the app to show.
#[derive(Clone)]
pub(crate) struct Request {
    pub(crate) deck: Deck,
    /// The user asked for it, rather than open its picker.
    pub(crate) asked: bool,
}

#[derive(Clone, Default)]
struct Requests {
    enabled: bool,
    request: Option<Request>,
}

fn requests_id() -> egui::Id {
    egui::Id::new("guide-slides-request")
}

/// Whether pickers offer slides. Call it before any view draws.
pub(crate) fn set_enabled(ctx: &egui::Context, enabled: bool) {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Requests>(requests_id())
            .enabled = enabled;
    });
}

/// Takes the deck a view asked for since the last call.
pub(crate) fn take_request(ctx: &egui::Context) -> Option<Request> {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Requests>(requests_id())
            .request
            .take()
    })
}

fn enabled(ctx: &egui::Context) -> bool {
    ctx.data(|data| {
        data.get_temp::<Requests>(requests_id())
            .is_some_and(|requests| requests.enabled)
    })
}

fn request(ctx: &egui::Context, deck: Deck, asked: bool) {
    if deck.slides.is_empty() {
        return;
    }
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Requests>(requests_id())
            .request = Some(Request { deck, asked });
    });
    ctx.request_repaint();
}

/// Offers the slides of a picker as `button` opens it, for the app to show
/// the first time.
pub(crate) fn offer(button: &egui::Response, deck: impl FnOnce() -> Deck) {
    if button.clicked() && enabled(&button.ctx) {
        request(&button.ctx, deck(), false);
    }
}

/// An info button at the right end of a picker's first heading, drawn at
/// `heading`, which shows the picker's slides again. Nothing where there are
/// none.
pub(crate) fn info_button(ui: &mut egui::Ui, heading: Rect, deck: impl FnOnce() -> Deck) {
    if !enabled(ui.ctx()) {
        return;
    }
    let rect = Rect::from_center_size(
        egui::pos2(
            ui.max_rect().right() - INFO_BUTTON * 0.5,
            heading.center().y,
        ),
        Vec2::splat(INFO_BUTTON),
    );
    // Over the heading's row, which it neither widens nor makes taller.
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let button = moduwu_design::ghost_icon_button(
        &mut child,
        moduwu_design::Icon::Info,
        rect.size(),
        tr("Show tutorial"),
    );
    if button.clicked() {
        request(ui.ctx(), deck(), true);
    }
}

/// What the slides show this frame.
pub(crate) struct SlidesView<'a> {
    pub(crate) slides: &'a [Explainer],
    pub(crate) paging: Paging,
    /// They fade out, then report [`GuideEvent::Finished`].
    pub(crate) closing: bool,
    /// The part of the window clear of system bars and the keyboard.
    pub(crate) safe: Rect,
}

/// The state of the slides' motion between frames.
#[derive(Default)]
pub(crate) struct SlidesMotion {
    fade: Spring,
    /// The slide shown, as a position that glides.
    turn: Spring,
    paging: PagingMotion,
    /// The controls' height when they were last drawn.
    controls: Option<f32>,
    /// The clips of the slides in view; others are dropped, so one or two are
    /// decoded at a time.
    players: BTreeMap<usize, Player>,
    /// Where the swipe under way began.
    swipe: Option<Pos2>,
}

fn slides_id() -> egui::Id {
    egui::Id::new("guide-slides")
}

/// The slides' layer, a modal one.
pub(crate) fn layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground, slides_id())
}

/// Shows the slides as `view` asks, moving them on by one frame, and returns
/// what the user asked for.
pub(crate) fn show(
    ctx: &egui::Context,
    view: &SlidesView<'_>,
    motion: &mut SlidesMotion,
) -> Option<GuideEvent> {
    let screen = ctx.content_rect();
    // Its own fade in, not the area's.
    let area = egui::Modal::default_area(slides_id())
        .anchor(egui::Align2::LEFT_TOP, Vec2::ZERO)
        .fade_in(false);
    let shown = egui::Modal::new(slides_id())
        .area(area)
        .backdrop_color(Color32::TRANSPARENT)
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            // The first frame of the area measures it unseen.
            if ui.is_sizing_pass() {
                return None;
            }
            draw(ui, screen, view, motion)
        });
    let takes_keys = view.paging.takes_input && shown.is_top_modal;
    shown
        .inner
        .or_else(|| takes_keys.then(|| paging::keys(ctx, view.paging)).flatten())
}

fn draw(
    ui: &mut egui::Ui,
    screen: Rect,
    view: &SlidesView<'_>,
    motion: &mut SlidesMotion,
) -> Option<GuideEvent> {
    let ctx = ui.ctx().clone();
    let clock = Clock::of(&ctx);
    let target = if view.closing { 0.0 } else { 1.0 };
    motion.fade.step(target, motion::SCRIM, clock);
    let page = view.paging.position as f32;
    motion.turn.step(page, motion::GLIDE, clock);
    let mut moving = motion.paging.step(view.paging, clock);
    moving |= motion.fade.value() != target || motion.turn.value() != page;

    let opacity = motion.fade.value();
    let surface = paint_surface(ui, screen, view.safe, opacity);
    let content = surface.intersect(view.safe).shrink(MARGIN);
    let controls_height = motion
        .controls
        .unwrap_or_else(|| paging::stacked_height(&ctx));
    let places = Places::of(content, controls_height);
    let texts: Vec<SlideText> = view
        .slides
        .iter()
        .map(|slide| SlideText::of(ui, slide, places.text.width()))
        .collect();
    let text_height = texts.iter().map(SlideText::height).fold(0.0, f32::max);

    let mut painter = ui.painter().with_clip_rect(surface);
    painter.multiply_opacity(opacity);
    for (index, (slide, text)) in view.slides.iter().zip(&texts).enumerate() {
        // How far the slide is from the one shown, less than 0 to its left.
        let offset = index as f32 - motion.turn.value();
        if offset.abs() >= 1.0 {
            motion.players.remove(&index);
            continue;
        }
        let shift = egui::vec2(offset * TRAVEL * content.width(), 0.0);
        let mut painter = painter.clone();
        // Both fade at the middle of a turn, so their texts never mix.
        painter.multiply_opacity((1.0 - 2.0 * offset.abs()).max(0.0));
        let player = motion
            .players
            .entry(index)
            .or_insert_with(|| Player::new(&ctx, slide.title, slide.media));
        let (media, text_at) = places.fit(player.aspect(PLACEHOLDER_ASPECT), text_height);
        if let Some(media) = media {
            player.advance(&ctx);
            let radius = moduwu_design::Metrics::of(&ctx).control_radius();
            player.paint(&ctx, &painter, media.translate(shift), radius, slide.glyph);
        }
        let place = Rect::from_min_size(text_at, egui::vec2(places.text.width(), text.height()));
        text.paint(ui, &painter, place.translate(shift));
        if index == view.paging.position {
            // Read out as one label.
            ui.interact(place, ui.id().with("guide-slide"), egui::Sense::hover())
                .widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &text.label)
                });
        }
    }

    // Under the controls, whose buttons keep their taps.
    let turned = paging::swipe_or_click(ui, view.paging, screen, &mut motion.swipe);
    let mut controls = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(places.controls)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    controls.multiply_opacity(opacity);
    let width = places.controls.width();
    let pressed = paging::stacked(&mut controls, view.paging, width, &mut motion.paging)
        .filter(|_| view.paging.takes_input);
    let height = controls.min_rect().height();
    moving |= motion.controls != Some(height);
    motion.controls = Some(height);

    if view.closing && opacity < 0.01 {
        return Some(GuideEvent::Finished);
    }
    if moving {
        ctx.request_repaint();
    }
    pressed.or(turned)
}

/// Paints what the slides are on, the whole `screen` or a card over the
/// dimmed app where `safe` has room for one, and returns it.
fn paint_surface(ui: &egui::Ui, screen: Rect, safe: Rect, opacity: f32) -> Rect {
    let visuals = ui.visuals();
    let mut painter = ui.painter().clone();
    painter.multiply_opacity(opacity);
    if safe.width() < CARD_ROOM.x || safe.height() < CARD_ROOM.y {
        painter.rect_filled(screen, 0.0, visuals.window_fill.to_opaque());
        return screen;
    }
    let dim = Color32::from_black_alpha((255.0 * SCRIM_ALPHA) as u8);
    painter.rect_filled(screen, 0.0, dim);
    let size = CARD.min(safe.size() - Vec2::splat(2.0 * MARGIN));
    let card = Rect::from_center_size(safe.center(), size);
    let radius = moduwu_design::Metrics::of(ui.ctx()).card_radius;
    super::paint_card(&painter, visuals, card, radius);
    card
}

/// Where the slides' parts go: the clip over the text over the controls, or
/// on a wide surface the clip beside the other two.
struct Places {
    /// The room for the clip and the text, or in a wide surface the clip's.
    media: Rect,
    /// The room for the text; the same as `media` where they share it.
    text: Rect,
    /// The room for the text of a slide with nothing beside it: all of the
    /// surface over the controls.
    alone: Rect,
    controls: Rect,
    beside: bool,
}

impl Places {
    fn of(content: Rect, controls_height: f32) -> Self {
        let beside = content.width() > content.height();
        let (media, column) = if beside {
            let half = (content.width() - GAP) * 0.5;
            (
                content.with_max_x(content.left() + half),
                content.with_min_x(content.right() - half),
            )
        } else {
            (content, content)
        };
        let top = (column.bottom() - controls_height).max(column.top());
        let text = column.with_max_y((top - GAP).max(column.top()));
        Self {
            media: if beside { media } else { text },
            text,
            alone: content.with_max_y(text.bottom()),
            controls: column.with_min_y(top),
            beside,
        }
    }

    /// The place of a clip `aspect` as high as it is wide, if there is one
    /// and it has room, and the top-left corner of the text, which is
    /// `text_height` tall at most: the same on slides alike, so nothing jumps
    /// from one to the next.
    fn fit(&self, aspect: Option<f32>, text_height: f32) -> (Option<Rect>, Pos2) {
        let Some(aspect) = aspect else {
            let left = self.alone.center().x - self.text.width() * 0.5;
            let top = centred_top(self.alone, text_height);
            return (None, egui::pos2(left, top));
        };
        let text_at = |top| egui::pos2(self.text.left(), top);
        let room = if self.beside {
            self.media.height()
        } else {
            self.media.height() - text_height - GAP
        };
        let height = (self.media.width() * aspect).min(room);
        let size = egui::vec2(height / aspect, height);
        let shows = height >= MIN_MEDIA;
        if self.beside {
            let media = shows.then(|| Rect::from_center_size(self.media.center(), size));
            return (media, text_at(centred_top(self.text, text_height)));
        }
        if !shows {
            return (None, text_at(centred_top(self.text, text_height)));
        }
        let top = centred_top(self.text, height + GAP + text_height);
        let left = self.media.center().x - size.x * 0.5;
        let media = Rect::from_min_size(egui::pos2(left, top), size);
        (Some(media), text_at(media.bottom() + GAP))
    }
}

/// The top of something `height` tall in the middle of `room`, or at its top
/// where it is taller.
fn centred_top(room: Rect, height: f32) -> f32 {
    room.top() + ((room.height() - height) * 0.5).max(0.0)
}

/// A slide's title and body, centred.
struct SlideText {
    title: Arc<egui::Galley>,
    body: Arc<egui::Galley>,
    /// Both, for screen readers.
    label: String,
}

impl SlideText {
    fn of(ui: &egui::Ui, slide: &Explainer, width: f32) -> Self {
        let visuals = ui.visuals();
        let layout = |text: &str, style: egui::TextStyle, color: Color32| {
            let font = style.resolve(ui.style());
            let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
            job.halign = egui::Align::Center;
            ui.painter().layout_job(job)
        };
        let body = slide.body.unwrap_or_default();
        let note = slide
            .note
            .map_or_else(String::new, |note| format!(" ({note})"));
        Self {
            title: layout(
                &format!("{}{note}", slide.title),
                egui::TextStyle::Heading,
                visuals.strong_text_color(),
            ),
            body: layout(body, egui::TextStyle::Body, visuals.text_color()),
            label: format!("{}{note}. {body}", slide.title),
        }
    }

    fn height(&self) -> f32 {
        self.title.size().y + TITLE_GAP + self.body.size().y
    }

    fn paint(&self, ui: &egui::Ui, painter: &egui::Painter, place: Rect) {
        // A centred galley is placed by its middle.
        let top = place.center_top();
        painter.galley(
            top,
            Arc::clone(&self.title),
            ui.visuals().strong_text_color(),
        );
        painter.galley(
            top + egui::vec2(0.0, self.title.size().y + TITLE_GAP),
            Arc::clone(&self.body),
            ui.visuals().text_color(),
        );
    }
}
