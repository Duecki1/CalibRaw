//! A photo on its way from the Library into Develop: it leaves its tile and
//! flies to where Develop shows it while Develop's tools come in around it,
//! and its thumbnail stays over the place until the developed render has
//! faded in. A photo Develop switches to (the filmstrip, the previous and
//! next photo keys, Portrait's swipe) fades in at its place instead, and its
//! render fades in under it the same way.
//!
//! The Library calls [`launch`] as it opens a photo, and Develop [`switch`]
//! as it opens another. The canvas, which lays
//! the photo out, says where it goes every frame: [`show_thumbnail`] while the
//! photo opens and [`reveal`] once its render is there, so the photo lands
//! exactly where it stays, also when its place changes on the way. Nothing
//! waits for the flight: the RAW loads meanwhile.
//!
//! [`begin_frame`] is the only place time passes; everything else reads where
//! the flight is. While animations are off ([`motion::enabled`]) the photo is
//! in its place at once.

use crate::ui::guide::motion::{self, Clock, Spring};
use crate::ui::library::thumbnail_cover_uv;
use eframe::egui::{self, Color32, Rect, Ui};

/// Stiffness of the flight: about 0.22 s with a pointer, and 0.3 s on touch
/// layouts, whose photo crosses most of the screen.
const FLIGHT: f32 = 30.0;
const TOUCH_FLIGHT: f32 = 22.0;
/// The flight's spring runs to this many steps rather than to 1, as a spring
/// settles within a fixed distance of its target: that distance is then far
/// below a point on the longest way.
const WAY: f32 = 1000.0;
/// How near its end the flight has landed, in steps: below half a point.
const LANDED: f32 = 0.5;
/// How long a photo opens before its placeholder says so, and how long the
/// message takes to fade in, in seconds. Most cached photos open before that.
const MESSAGE_DELAY: f64 = 0.5;
const MESSAGE_FADE: f32 = 0.15;

/// The Library tile a photo leaves.
#[derive(Clone)]
pub(crate) struct PhotoTile {
    pub(crate) rect: Rect,
    /// The part of the screen the grid shows tiles in.
    pub(crate) clip: Rect,
    pub(crate) radius: f32,
    pub(crate) thumbnail: Thumbnail,
}

/// A photo's thumbnail and the size in pixels its aspect follows.
#[derive(Clone)]
pub(crate) struct Thumbnail {
    pub(crate) texture: egui::TextureHandle,
    pub(crate) size: [u32; 2],
}

#[derive(Clone)]
struct Flight {
    /// Where the photo comes from; `None` fades the tools in alone.
    tile: Option<PhotoTile>,
    /// What shows until the render does.
    thumbnail: Option<Thumbnail>,
    stiffness: f32,
    /// The way covered, 0 to [`WAY`].
    way: Spring,
    /// The thumbnail's opacity over the render.
    cover: Spring,
    /// The photo's opacity over the backdrop, thumbnail and render alike: it
    /// rises from 0 for a photo Develop switched to, once any of it shows.
    appear: Spring,
    /// The render is there, under the thumbnail.
    rendered: bool,
    /// When the canvas first showed the thumbnail, in egui's time.
    shown_at: Option<f64>,
    /// The frame time last passed in.
    frame: u64,
}

impl Flight {
    /// A photo in its place already, its thumbnail over it.
    fn landed(ctx: &egui::Context) -> Self {
        Self {
            tile: None,
            thumbnail: None,
            stiffness: FLIGHT,
            way: Spring::at(WAY),
            cover: Spring::at(1.0),
            appear: Spring::at(1.0),
            rendered: false,
            shown_at: None,
            frame: ctx.cumulative_frame_nr(),
        }
    }

    fn has_landed(&self) -> bool {
        self.way.value() >= WAY
    }

    /// The share of the way covered, 0 at the tile and 1 in Develop.
    fn progress(&self) -> f32 {
        (self.way.value() / WAY).clamp(0.0, 1.0)
    }

    /// Paints the thumbnail on its way to `place` on the canvas `ui` draws.
    /// It fills its rect as a tile does, cut to the rect's shape, so a square
    /// tile opens out to the whole photo. A straight way between two rects
    /// stays inside the straight way between the areas they are in, so the
    /// clip never cuts a photo that fits both.
    fn paint(&self, ui: &Ui, place: Rect, opacity: f32) {
        let Some(thumbnail) = &self.thumbnail else {
            return;
        };
        let canvas = ui.clip_rect();
        let progress = self.progress();
        let (rect, clip, radius) = match &self.tile {
            Some(tile) => (
                tile.rect.lerp_towards(&place, progress),
                tile.clip.lerp_towards(&canvas, progress),
                tile.radius * (1.0 - progress),
            ),
            None => (place, canvas, 0.0),
        };
        let uv = thumbnail_cover_uv(Some(thumbnail.size), rect.size());
        // On its way it passes over the panels beside the canvas, which are
        // drawn before it in the same layer.
        let mut painter = ui.painter().clone();
        painter.set_clip_rect(clip);
        painter.add(
            egui::epaint::RectShape::filled(rect, radius, Color32::WHITE.gamma_multiply(opacity))
                .with_texture(thumbnail.texture.id(), uv),
        );
    }
}

fn flight_id() -> egui::Id {
    egui::Id::new("calibraw-photo-flight")
}

fn flight(ctx: &egui::Context) -> Option<Flight> {
    ctx.data(|data| data.get_temp(flight_id()))
}

fn keep(ctx: &egui::Context, flight: Flight) {
    ctx.data_mut(|data| data.insert_temp(flight_id(), flight));
}

/// Ends the flight and lets go of its thumbnail.
pub(crate) fn end(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<Flight>(flight_id()));
}

/// The Library opened a photo and Develop shows from the next pass on. The
/// photo leaves `tile`; without one, as for a photo scrolled out of view or
/// without a thumbnail, only the tools come in.
pub(crate) fn launch(ctx: &egui::Context, tile: Option<PhotoTile>) {
    if !motion::enabled(ctx) {
        end(ctx);
        return;
    }
    let stiffness = if moduwu_design::Metrics::of(ctx).touch_layout {
        TOUCH_FLIGHT
    } else {
        FLIGHT
    };
    keep(
        ctx,
        Flight {
            thumbnail: tile.as_ref().map(|tile| tile.thumbnail.clone()),
            tile,
            stiffness,
            way: Spring::at(0.0),
            ..Flight::landed(ctx)
        },
    );
    ctx.request_repaint();
}

/// Develop opened another photo in place of the one it showed, and shows it
/// opening from the next pass on: the photo fades in at its place, over the
/// backdrop the last one left. A photo still on its way from the Library is
/// replaced where it is, and the tools go on coming in.
pub(crate) fn switch(ctx: &egui::Context) {
    if !motion::enabled(ctx) {
        end(ctx);
        return;
    }
    let flight = flight(ctx).unwrap_or_else(|| Flight::landed(ctx));
    keep(
        ctx,
        Flight {
            tile: None,
            thumbnail: None,
            cover: Spring::at(1.0),
            appear: Spring::at(0.0),
            rendered: false,
            shown_at: None,
            ..flight
        },
    );
    ctx.request_repaint();
}

/// Moves the flight on by this frame, before anything draws. A flight ends
/// with the visit to `develop` it belongs to.
pub(crate) fn begin_frame(ctx: &egui::Context, develop: bool) {
    let Some(mut flight) = flight(ctx) else {
        return;
    };
    if !develop {
        end(ctx);
        return;
    }
    // A pass egui runs again does not move the photo twice.
    let frame = ctx.cumulative_frame_nr();
    if std::mem::replace(&mut flight.frame, frame) == frame {
        return;
    }
    let clock = Clock::of(ctx);
    // The photo fades in once its thumbnail or its render shows.
    let appearing = flight.appear.value() < 1.0;
    if appearing && (flight.shown_at.is_some() || flight.rendered) {
        flight.appear.step(1.0, motion::FADE_IN, clock);
        ctx.request_repaint();
    }
    if !flight.has_landed() {
        flight.way.step(WAY, flight.stiffness, clock);
        if WAY - flight.way.value() < LANDED {
            flight.way = Spring::at(WAY);
        }
        ctx.request_repaint();
    } else if flight.rendered {
        flight.cover.step(0.0, motion::FADE_OUT, clock);
        ctx.request_repaint();
        if flight.cover.value() <= 0.0 && flight.appear.value() >= 1.0 {
            end(ctx);
            return;
        }
    }
    keep(ctx, flight);
}

/// Whether Develop is still coming in: the photo is on its way, or its render
/// is fading in.
pub(crate) fn arriving(ctx: &egui::Context) -> bool {
    flight(ctx).is_some_and(|flight| !flight.has_landed() || flight.rendered)
}

/// How far Develop's tools have come in, from 0 to 1 at rest.
pub(crate) fn entrance(ctx: &egui::Context) -> f32 {
    flight(ctx).map_or(1.0, |flight| flight.progress())
}

/// Fades a surface of Develop that does not slide in with its [`entrance`].
pub(crate) fn fade_in(ui: &mut Ui) {
    let entrance = entrance(ui.ctx());
    if entrance < 1.0 {
        ui.multiply_opacity(entrance);
    }
}

/// The canvas colour on the way from the Library's to `backdrop`.
pub(crate) fn canvas_color(ctx: &egui::Context, backdrop: Color32) -> Color32 {
    let entrance = entrance(ctx);
    if entrance >= 1.0 {
        return backdrop;
    }
    let library = ctx.global_style().visuals.panel_fill;
    library.lerp_to_gamma(backdrop, entrance)
}

/// Paints the `thumbnail` of a photo that is opening, on its way to `place`
/// or there, and keeps it for [`reveal`]. Returns the opacity of the message
/// that the photo is loading.
pub(crate) fn show_thumbnail(ui: &Ui, thumbnail: Thumbnail, place: Rect) -> f32 {
    let ctx = ui.ctx();
    let now = ctx.input(|input| input.time);
    let mut flight = flight(ctx).unwrap_or_else(|| Flight::landed(ctx));
    flight.thumbnail = Some(thumbnail);
    // Another photo opened while the last one's render faded in.
    flight.rendered = false;
    flight.cover = Spring::at(1.0);
    let waited = now - *flight.shown_at.get_or_insert(now) - MESSAGE_DELAY;
    let appear = flight.appear.value();
    flight.paint(ui, place, appear);
    keep(ctx, flight);
    if appear < 1.0 {
        ctx.request_repaint();
    }

    if waited < 0.0 {
        ctx.request_repaint_after_secs(-waited as f32);
        return 0.0;
    }
    let fade = motion::seconds(ctx, MESSAGE_FADE);
    if (waited as f32) < fade {
        ctx.request_repaint();
        waited as f32 / fade
    } else {
        1.0
    }
}

/// The photo's render shows at `place`: hides it behind the canvas `backdrop`
/// while the photo is on its way, then lets it fade in under the thumbnail.
/// A photo Develop switched to fades in from the backdrop as well, also one
/// without a thumbnail. Called over everything the canvas paints. The
/// thumbnail shows the finished photo; where the canvas shows another `view`
/// of it, as Crop does, the render replaces it at once.
pub(crate) fn reveal(ui: &Ui, place: Rect, backdrop: Color32, finished_view: bool) {
    let ctx = ui.ctx();
    let Some(mut flight) = flight(ctx) else {
        return;
    };
    let landed = flight.has_landed();
    let appear = flight.appear.value();
    if !motion::enabled(ctx)
        || (landed && !finished_view)
        || (flight.thumbnail.is_none() && appear >= 1.0)
    {
        if landed {
            end(ctx);
        }
        return;
    }
    let veil = if landed { 1.0 - appear } else { 1.0 };
    if veil > 0.0 {
        ui.painter()
            .rect_filled(ui.clip_rect(), 0.0, backdrop.gamma_multiply(veil));
    }
    flight.paint(ui, place, flight.cover.value() * appear);
    if !std::mem::replace(&mut flight.rendered, true) {
        ctx.request_repaint();
    }
    keep(ctx, flight);
}
