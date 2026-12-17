//! Feature popups: a card beside a control that says what it does, with its
//! title, a sentence and a clip or an image, shown once the pointer rests on the control.
//!
//! A view hands its control's response to [`explain`], which records the
//! request; the app shows the popup at the end of the frame ([`show`]),
//! when nothing is in front of it. Touch layouts, where nothing rests on a
//! control, and a user who turned the popups off get the text as the
//! control's tooltip instead.

use super::media::{Media, Player};
use super::motion::{self, Clock, Spring, SpringPos};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use std::sync::Arc;
use std::time::Duration;

/// How long the pointer rests on a control before its popup opens, in
/// seconds. One popup open, the next control's takes over at once.
const DWELL: f64 = 0.45;
/// How long a popup stays after the pointer left its control, so moving to
/// the next control takes it over rather than closing it.
const LINGER: f64 = 0.12;
const WIDTH: f32 = 280.0;
const PADDING: f32 = 12.0;
/// The space between the popup and the panel or control it explains.
const GAP: f32 = 8.0;
const MARGIN: f32 = 8.0;
/// A placeholder's shape, until a clip replaces it.
const PLACEHOLDER_ASPECT: f32 = 9.0 / 16.0;
/// What a popup says about a control.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Explainer {
    pub(crate) title: &'static str,
    pub(crate) body: Option<&'static str>,
    /// A second paragraph in smaller type.
    pub(crate) detail: Option<&'static str>,
    /// A word beside the title, such as Experimental.
    pub(crate) note: Option<&'static str>,
    pub(crate) media: Media,
    /// The control's glyph, which the placeholder shows.
    pub(crate) glyph: moduwu_design::Glyph<'static>,
}

impl Explainer {
    pub(crate) fn new(
        title: &'static str,
        glyph: impl Into<moduwu_design::Glyph<'static>>,
    ) -> Self {
        Self {
            title,
            body: None,
            detail: None,
            note: None,
            media: Media::Placeholder,
            glyph: glyph.into(),
        }
    }

    pub(crate) fn body(mut self, body: Option<&'static str>) -> Self {
        self.body = body;
        self
    }

    pub(crate) fn detail(mut self, detail: &'static str) -> Self {
        self.detail = Some(detail);
        self
    }

    pub(crate) fn note(mut self, note: Option<&'static str>) -> Self {
        self.note = note;
        self
    }

    pub(crate) fn clip(mut self, bytes: &'static [u8]) -> Self {
        self.media = Media::Clip(bytes);
        self
    }

    /// Shows `image`, a still WebP, or without one the text alone.
    pub(crate) fn image(mut self, image: Option<&'static [u8]>) -> Self {
        self.media = image.map_or(Media::Nothing, Media::Clip);
        self
    }

    /// The tooltip shown where popups are not: the sentence and the note.
    fn tooltip(&self, ui: &mut egui::Ui) {
        if let Some(body) = self.body {
            ui.label(body);
        }
        if let Some(note) = self.note {
            ui.weak(note);
        }
    }
}

/// The control the pointer is on this frame.
#[derive(Clone, Copy)]
struct Request {
    id: egui::Id,
    rect: Rect,
    /// The panel or menu the control is in, which the popup keeps clear of.
    container: Rect,
    explainer: Explainer,
}

#[derive(Clone, Copy, Default)]
struct Requests {
    enabled: bool,
    request: Option<Request>,
}

fn requests_id() -> egui::Id {
    egui::Id::new("guide-popup-request")
}

/// Whether controls offer popups this frame. Call it before any view draws.
pub(crate) fn set_enabled(ctx: &egui::Context, enabled: bool) {
    ctx.data_mut(|data| {
        data.insert_temp(
            requests_id(),
            Requests {
                enabled,
                request: None,
            },
        );
    });
}

/// Explains `response`'s control with the popup `explainer` makes, once the
/// pointer rests on it; where popups are off, its text is the control's
/// tooltip. A popup with neither a sentence nor a clip would only repeat the
/// control's name, so such a control gets the tooltip too. A disabled
/// control keeps its own disabled tooltip.
pub(crate) fn explain(
    ui: &egui::Ui,
    response: egui::Response,
    explainer: impl FnOnce() -> Explainer,
) -> egui::Response {
    if !response.enabled() || !response.hovered() {
        return response;
    }
    let ctx = ui.ctx();
    let enabled = ctx.data(|data| {
        data.get_temp::<Requests>(requests_id())
            .is_some_and(|requests| requests.enabled)
    });
    let explainer = explainer();
    let says_more = explainer.body.is_some() || matches!(explainer.media, Media::Clip(_));
    if !enabled || !says_more {
        if explainer.body.is_none() && explainer.note.is_none() {
            return response;
        }
        return response.on_hover_ui(|ui| explainer.tooltip(ui));
    }
    if !ctx.input(|input| input.pointer.any_down()) {
        let request = Request {
            id: response.id,
            rect: response.rect,
            container: container(ui),
            explainer,
        };
        ctx.data_mut(|data| {
            data.get_temp_mut_or_default::<Requests>(requests_id())
                .request = Some(request);
        });
    }
    response
}

/// The panel or menu `ui` is in: the menu or other area its layer shows,
/// or in a panel its visible part.
fn container(ui: &egui::Ui) -> Rect {
    let layer = ui.layer_id();
    (layer.order != egui::Order::Background)
        .then(|| ui.ctx().memory(|memory| memory.area_rect(layer.id)))
        .flatten()
        .unwrap_or_else(|| ui.clip_rect())
}

/// The popup shown, if any, and where the pointer rests.
#[derive(Default)]
pub(crate) struct PopupState {
    /// The control the pointer is on and when it got there.
    resting: Option<(egui::Id, f64)>,
    shown: Option<Shown>,
}

struct Shown {
    request: Request,
    media: Player,
    /// The control the popup moves on to, once its content has dipped out.
    next: Option<Request>,
    /// When the pointer left the control, if it did.
    left_at: Option<f64>,
    alpha: Spring,
    /// The content's fade as it changes to the next control's.
    content: Spring,
    /// Its top-left corner as it glides to the control's place.
    position: SpringPos,
    height: Spring,
}

impl PopupState {
    /// Closes the popup at once, as a tutorial or dialog takes the screen.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Shows the popup of the control the pointer rests on, if `allowed`, moving
/// it on by one frame. Call it after every view has drawn.
pub(crate) fn show(ctx: &egui::Context, state: &mut PopupState, allowed: bool) {
    let request = ctx
        .data_mut(|data| {
            data.get_temp_mut_or_default::<Requests>(requests_id())
                .request
                .take()
        })
        .filter(|_| allowed);
    if !allowed {
        state.clear();
        return;
    }
    let now = ctx.input(|input| input.time);
    let clock = Clock::of(ctx);
    match request {
        Some(request) => {
            let since = match state.resting {
                Some((id, since)) if id == request.id => since,
                _ => now,
            };
            state.resting = Some((request.id, since));
            let rested = now - since >= DWELL;
            match state.shown.as_mut() {
                // Another control's popup is open: this one takes over.
                Some(shown) => {
                    shown.left_at = None;
                    if shown.request.id == request.id {
                        shown.request = request;
                        shown.next = None;
                    } else {
                        shown.next = Some(request);
                    }
                }
                None if rested => state.shown = Some(open(ctx, request)),
                None => {
                    ctx.request_repaint_after(Duration::from_secs_f64(DWELL - (now - since)));
                }
            }
        }
        None => {
            state.resting = None;
            if let Some(shown) = state.shown.as_mut() {
                shown.left_at.get_or_insert(now);
                shown.next = None;
            }
        }
    }
    let Some(shown) = state.shown.as_mut() else {
        return;
    };
    let closing = shown.left_at.is_some_and(|left| now - left >= LINGER);
    if shown.left_at.is_some() && !closing {
        ctx.request_repaint_after(Duration::from_secs_f64(LINGER));
    }
    if step(ctx, shown, closing, clock) {
        state.shown = None;
    }
}

/// Opens the popup of `request`, decoding its clip.
fn open(ctx: &egui::Context, request: Request) -> Shown {
    let explainer = &request.explainer;
    let media = Player::new(ctx, explainer.title, explainer.media);
    let mut shown = Shown {
        request,
        media,
        next: None,
        left_at: None,
        alpha: Spring::at(0.0),
        content: Spring::at(1.0),
        position: SpringPos::default(),
        height: Spring::default(),
    };
    let layout = Layout::of(ctx, &shown);
    let place = placement(ctx, &request, layout.size);
    shown.position = SpringPos::at(place);
    shown.height = Spring::at(layout.size.y);
    shown
}

/// Moves the popup on by one frame and paints it. Returns whether it has
/// faded out and is gone.
fn step(ctx: &egui::Context, shown: &mut Shown, closing: bool, clock: Clock) -> bool {
    let (opacity, fade) = if closing {
        (0.0, motion::FADE_OUT)
    } else {
        (1.0, motion::FADE_IN)
    };
    shown.alpha.step(opacity, fade, clock);
    if closing && shown.alpha.value() < 0.01 {
        return true;
    }
    let mut moving = shown.alpha.value() != opacity;

    // The content dips out, changes to the next control's and comes back.
    if let Some(next) = shown.next {
        shown.content.step(0.0, motion::FADE_OUT, clock);
        if shown.content.value() < 0.02 {
            shown.next = None;
            let same_media = matches!(
                (shown.request.explainer.media, next.explainer.media),
                (Media::Clip(a), Media::Clip(b)) if std::ptr::eq(a, b)
            );
            if !same_media {
                shown.media = Player::new(ctx, next.explainer.title, next.explainer.media);
            }
            shown.request = next;
        }
        moving = true;
    } else {
        shown.content.step(1.0, motion::FADE_IN, clock);
        moving |= shown.content.value() < 1.0;
    }

    shown.media.advance(ctx);
    let layout = Layout::of(ctx, shown);
    let place = placement(ctx, &shown.request, layout.size);
    shown.position.step(place, motion::GLIDE, clock);
    shown.height.step(layout.size.y, motion::GLIDE, clock);
    moving |= shown.position.value() != place || shown.height.value() != layout.size.y;

    paint(ctx, shown, &layout);
    if moving {
        ctx.request_repaint();
    }
    false
}

/// Where the popup of `request`, `size` large, goes: beside the panel or
/// menu its control is in, left of it or else right of it, level with the
/// control; else above that panel; else above or below the control.
fn placement(ctx: &egui::Context, request: &Request, size: Vec2) -> Pos2 {
    let screen = ctx.content_rect().shrink(MARGIN);
    let container = request.container;
    let control = request.rect;
    let level = (control.center().y - size.y * 0.5)
        .min(screen.bottom() - size.y)
        .max(screen.top());
    let across = (control.center().x - size.x * 0.5)
        .min(screen.right() - size.x)
        .max(screen.left());
    if container.left() - GAP - size.x >= screen.left() {
        egui::pos2(container.left() - GAP - size.x, level)
    } else if container.right() + GAP + size.x <= screen.right() {
        egui::pos2(container.right() + GAP, level)
    } else if container.top() - GAP - size.y >= screen.top() {
        egui::pos2(across, container.top() - GAP - size.y)
    } else if control.top() - GAP - size.y >= screen.top() {
        egui::pos2(across, control.top() - GAP - size.y)
    } else {
        egui::pos2(
            across,
            (control.bottom() + GAP).min(screen.bottom() - size.y),
        )
    }
}

/// The popup's content laid out, from its top-left corner.
struct Layout {
    size: Vec2,
    /// Where the clip goes, if there is something to show.
    media: Option<Rect>,
    title: Arc<egui::Galley>,
    note: Option<Arc<egui::Galley>>,
    body: Option<Arc<egui::Galley>>,
    detail: Option<Arc<egui::Galley>>,
}

impl Layout {
    fn of(ctx: &egui::Context, shown: &Shown) -> Self {
        let explainer = &shown.request.explainer;
        let style = ctx.global_style();
        let visuals = &style.visuals;
        let inner = WIDTH - 2.0 * PADDING;
        let media = shown.media.aspect(PLACEHOLDER_ASPECT).map(|aspect| {
            Rect::from_min_size(
                egui::pos2(PADDING, PADDING),
                egui::vec2(inner, inner * aspect),
            )
        });
        let body_font = egui::TextStyle::Body.resolve(&style);
        let small_font = egui::TextStyle::Small.resolve(&style);
        let painter = ctx.layer_painter(layer());
        let layout = |text: &str, font: egui::FontId, color: Color32, wrap: f32| {
            painter.layout(text.to_owned(), font, color, wrap)
        };
        let note = explainer
            .note
            .map(|note| layout(note, small_font.clone(), visuals.weak_text_color(), inner));
        let note_room = note
            .as_ref()
            .map_or(0.0, |note| note.size().x + moduwu_design::SPACE_SM);
        let mut title_font = body_font.clone();
        title_font.size = style
            .text_styles
            .get(&egui::TextStyle::Heading)
            .map_or(body_font.size, |font| font.size);
        let title = layout(
            explainer.title,
            title_font,
            visuals.strong_text_color(),
            (inner - note_room).max(1.0),
        );
        let body = explainer
            .body
            .map(|body| layout(body, body_font.clone(), visuals.text_color(), inner));
        let detail = explainer
            .detail
            .map(|detail| layout(detail, small_font, visuals.weak_text_color(), inner));
        let mut height = Self::text_top(media) + title.size().y;
        for text in [&body, &detail].into_iter().flatten() {
            height += moduwu_design::SPACE_XS + text.size().y;
        }
        Self {
            size: egui::vec2(WIDTH, height + PADDING),
            media,
            title,
            note,
            body,
            detail,
        }
    }

    /// Where the text starts, under `media` if there is any.
    fn text_top(media: Option<Rect>) -> f32 {
        media.map_or(PADDING, |media| media.bottom() + moduwu_design::SPACE_SM)
    }
}

/// The layer the popup is painted on, over menus.
fn layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("guide-popup"))
}

fn paint(ctx: &egui::Context, shown: &Shown, layout: &Layout) {
    let rect = Rect::from_min_size(
        shown.position.value(),
        egui::vec2(layout.size.x, shown.height.value()),
    );
    let mut painter = ctx.layer_painter(layer());
    painter.multiply_opacity(shown.alpha.value());
    let style = ctx.global_style();
    let visuals = &style.visuals;
    let radius = moduwu_design::Metrics::of(ctx).card_radius;
    super::paint_card(&painter, visuals, rect, radius);
    // The content changes height under the frame as it glides to its own.
    let mut content = painter.with_clip_rect(rect.shrink(1.0));
    content.multiply_opacity(shown.content.value());
    if let Some(media) = layout.media {
        shown.media.paint(
            ctx,
            &content,
            media.translate(rect.min.to_vec2()),
            (radius - PADDING * 0.5).max(2.0),
            shown.request.explainer.glyph,
        );
    }
    let mut cursor = rect.min + egui::vec2(PADDING, Layout::text_top(layout.media));
    content.galley(cursor, layout.title.clone(), visuals.strong_text_color());
    if let Some(note) = &layout.note {
        let title_row = layout
            .title
            .rows
            .first()
            .map_or(layout.title.size().y, |row| row.height());
        content.galley(
            egui::pos2(
                cursor.x + layout.title.size().x + moduwu_design::SPACE_SM,
                cursor.y + (title_row - note.size().y) * 0.5,
            ),
            note.clone(),
            visuals.weak_text_color(),
        );
    }
    cursor.y += layout.title.size().y;
    for text in [&layout.body, &layout.detail].into_iter().flatten() {
        cursor.y += moduwu_design::SPACE_XS;
        content.galley(cursor, text.clone(), visuals.text_color());
        cursor.y += text.size().y;
    }
}
