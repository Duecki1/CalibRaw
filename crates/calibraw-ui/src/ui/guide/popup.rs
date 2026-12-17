//! Feature popups: a card beside a control that says what it does, with its
//! title, a sentence and a clip, shown once the pointer rests on the control.
//!
//! A view hands its control's response to [`explain`], which records the
//! request; the app shows the popup at the end of the frame ([`show`]),
//! when nothing is in front of it. Touch layouts, where nothing rests on a
//! control, and a user who turned the popups off get the text as the
//! control's tooltip instead.

use super::clip::Clip;
use super::motion::{self, Clock, Spring};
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
const PLACEHOLDER_GLYPH: f32 = 28.0;
/// The placeholder's shimmer crosses it in this many seconds and repaints
/// at most this often.
const SHIMMER_PERIOD: f64 = 1.6;
const SHIMMER_FRAME: f32 = 1.0 / 30.0;

/// What a popup shows besides its text.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Media {
    /// A placeholder until the feature has a clip: its glyph on a faint
    /// panel with a soft shimmer.
    Placeholder,
    /// An animated or still WebP, at most 640 px wide.
    Clip(&'static [u8]),
}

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
    /// The decoded clip; `None` shows the placeholder.
    clip: Option<Clip>,
    /// The control the popup moves on to, once its content has dipped out.
    next: Option<Request>,
    /// When the pointer left the control, if it did.
    left_at: Option<f64>,
    alpha: Spring,
    /// The content's fade as it changes to the next control's.
    content: Spring,
    left: Spring,
    top: Spring,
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
    let clip = decode(ctx, &request.explainer);
    let mut shown = Shown {
        request,
        clip,
        next: None,
        left_at: None,
        alpha: Spring::at(0.0),
        content: Spring::at(1.0),
        left: Spring::default(),
        top: Spring::default(),
        height: Spring::default(),
    };
    let layout = Layout::of(ctx, &shown);
    let place = placement(ctx, &request, layout.size);
    shown.left = Spring::at(place.x);
    shown.top = Spring::at(place.y);
    shown.height = Spring::at(layout.size.y);
    shown
}

fn decode(ctx: &egui::Context, explainer: &Explainer) -> Option<Clip> {
    let Media::Clip(bytes) = explainer.media else {
        return None;
    };
    match Clip::new(ctx, explainer.title, bytes) {
        Ok(clip) => Some(clip),
        Err(error) => {
            log::warn!(
                "the clip of the “{}” popup could not be decoded: {error}",
                explainer.title
            );
            None
        }
    }
}

/// Moves the popup on by one frame and paints it. Returns whether it has
/// faded out and is gone.
fn step(ctx: &egui::Context, shown: &mut Shown, closing: bool, clock: Clock) -> bool {
    let mut moving = false;
    shown.alpha.step(
        if closing { 0.0 } else { 1.0 },
        if closing {
            motion::FADE_OUT
        } else {
            motion::FADE_IN
        },
        clock,
    );
    if closing && shown.alpha.value() < 0.01 {
        return true;
    }
    moving |= shown.alpha.value() != if closing { 0.0 } else { 1.0 };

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
                shown.clip = decode(ctx, &next.explainer);
            }
            shown.request = next;
        }
        moving = true;
    } else {
        shown.content.step(1.0, motion::FADE_IN, clock);
        moving |= shown.content.value() < 1.0;
    }

    if let Some(clip) = shown.clip.as_mut() {
        if let Err(error) = clip.advance(ctx) {
            log::warn!(
                "the clip of the “{}” popup could not be played: {error}",
                shown.request.explainer.title
            );
            shown.clip = None;
        }
    }
    let layout = Layout::of(ctx, shown);
    let place = placement(ctx, &shown.request, layout.size);
    shown.left.step(place.x, motion::GLIDE, clock);
    shown.top.step(place.y, motion::GLIDE, clock);
    shown.height.step(layout.size.y, motion::GLIDE, clock);
    moving |= shown.left.value() != place.x
        || shown.top.value() != place.y
        || shown.height.value() != layout.size.y;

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
    media: Rect,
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
        let aspect = shown.clip.as_ref().map_or(PLACEHOLDER_ASPECT, |clip| {
            clip.size().y / clip.size().x.max(1.0)
        });
        let media = Rect::from_min_size(
            egui::pos2(PADDING, PADDING),
            egui::vec2(inner, inner * aspect),
        );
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
        let mut height = media.bottom() + moduwu_design::SPACE_SM + title.size().y;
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
}

/// The layer the popup is painted on, over menus.
fn layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("guide-popup"))
}

fn paint(ctx: &egui::Context, shown: &Shown, layout: &Layout) {
    let rect = Rect::from_min_size(
        egui::pos2(shown.left.value(), shown.top.value()),
        egui::vec2(layout.size.x, shown.height.value()),
    );
    let mut painter = ctx.layer_painter(layer());
    painter.multiply_opacity(shown.alpha.value());
    let style = ctx.global_style();
    let visuals = &style.visuals;
    let radius = moduwu_design::Metrics::of(ctx).card_radius;
    painter.add(visuals.popup_shadow.as_shape(rect, radius));
    painter.rect(
        rect,
        radius,
        visuals.window_fill,
        visuals.window_stroke,
        egui::StrokeKind::Inside,
    );
    // The content changes height under the frame as it glides to its own.
    let mut content = painter.with_clip_rect(rect.shrink(1.0));
    content.multiply_opacity(shown.content.value());
    let origin = rect.min.to_vec2();
    let media = layout.media.translate(origin);
    let media_radius = (radius - PADDING * 0.5).max(2.0);
    match shown.clip.as_ref() {
        Some(clip) => {
            content.add(
                egui::epaint::RectShape::filled(media, media_radius, Color32::WHITE).with_texture(
                    clip.texture().id(),
                    Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
                ),
            );
        }
        None => paint_placeholder(
            ctx,
            &content,
            media,
            media_radius,
            shown.request.explainer.glyph,
        ),
    }
    let mut cursor = egui::pos2(media.left(), media.bottom() + moduwu_design::SPACE_SM);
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

/// A faint panel with the control's glyph, which a soft band of light
/// crosses again and again until a clip replaces it.
fn paint_placeholder(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    glyph: moduwu_design::Glyph<'static>,
) {
    let visuals = ctx.global_style().visuals.clone();
    painter.rect_filled(rect, radius, visuals.faint_bg_color);
    let clipped = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let time = ctx.input(|input| input.time);
    let phase = (time % SHIMMER_PERIOD / SHIMMER_PERIOD) as f32;
    let band = rect.height() * 0.8;
    // The band runs from fully left of the panel to fully right of it.
    let x =
        rect.left() - band - rect.height() + phase * (rect.width() + 2.0 * band + rect.height());
    let light = if visuals.dark_mode {
        Color32::from_white_alpha(14)
    } else {
        Color32::from_black_alpha(10)
    };
    let mut mesh = egui::Mesh::default();
    // A slanted band whose edges fade out: the middle is lit, the sides
    // clear.
    let slant = egui::vec2(rect.height(), 0.0);
    let (top, bottom) = (rect.top(), rect.bottom());
    let columns = [
        (x, Color32::TRANSPARENT),
        (x + band * 0.5, light),
        (x + band, Color32::TRANSPARENT),
    ];
    for (offset, (column, color)) in columns.iter().enumerate() {
        mesh.colored_vertex(egui::pos2(*column, bottom), *color);
        mesh.colored_vertex(egui::pos2(*column, top) + slant, *color);
        if offset > 0 {
            let base = (offset as u32 - 1) * 2;
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 2, base + 3);
        }
    }
    clipped.add(egui::Shape::mesh(mesh));
    moduwu_design::GlyphPlace::At(rect.center()).paint(
        painter,
        glyph,
        egui::FontId::proportional(PLACEHOLDER_GLYPH),
        visuals.weak_text_color(),
    );
    ctx.request_repaint_after(Duration::from_secs_f32(SHIMMER_FRAME));
}
