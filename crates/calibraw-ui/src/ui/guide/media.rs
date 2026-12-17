//! What a feature popup or a slide shows besides its text: a clip, a
//! placeholder until there is one, or nothing.

use super::clip::Clip;
use eframe::egui::{self, Color32, Pos2, Rect};
use std::time::Duration;

const PLACEHOLDER_GLYPH: f32 = 28.0;
/// The placeholder's shimmer crosses it in this many seconds and repaints
/// at most this often.
const SHIMMER_PERIOD: f64 = 1.6;
const SHIMMER_FRAME: f32 = 1.0 / 30.0;

/// What a popup or slide shows besides its text.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Media {
    /// Nothing: the text is all there is.
    Nothing,
    /// A placeholder until the feature has a clip: its glyph on a faint
    /// panel with a soft shimmer.
    Placeholder,
    /// An animated or still WebP, at most 640 px wide, or 960 px if still.
    Clip(&'static [u8]),
}

/// Media as it plays. A clip that fails to decode gives way to the
/// placeholder.
pub(super) struct Player {
    /// What it plays, for the log.
    title: &'static str,
    playing: Playing,
}

enum Playing {
    Nothing,
    Placeholder,
    Clip(Box<Clip>),
}

impl Player {
    pub(super) fn new(ctx: &egui::Context, title: &'static str, media: Media) -> Self {
        let playing = match media {
            Media::Nothing => Playing::Nothing,
            Media::Placeholder => Playing::Placeholder,
            Media::Clip(bytes) => match Clip::new(ctx, title, bytes) {
                Ok(clip) => Playing::Clip(Box::new(clip)),
                Err(error) => {
                    log::warn!("the clip of “{title}” could not be decoded: {error}");
                    Playing::Placeholder
                }
            },
        };
        Self { title, playing }
    }

    /// Shows the clip's frame due now.
    pub(super) fn advance(&mut self, ctx: &egui::Context) {
        let Playing::Clip(clip) = &mut self.playing else {
            return;
        };
        if let Err(error) = clip.advance(ctx) {
            log::warn!("the clip of “{}” could not be played: {error}", self.title);
            self.playing = Playing::Placeholder;
        }
    }

    /// Its height over its width, `placeholder` for the placeholder; `None`
    /// where there is nothing to show.
    pub(super) fn aspect(&self, placeholder: f32) -> Option<f32> {
        match &self.playing {
            Playing::Nothing => None,
            Playing::Placeholder => Some(placeholder),
            Playing::Clip(clip) => {
                let size = clip.size();
                Some(size.y / size.x.max(1.0))
            }
        }
    }

    /// Fills `rect` with the clip's frame, or with the placeholder, which
    /// shows `glyph`.
    pub(super) fn paint(
        &self,
        ctx: &egui::Context,
        painter: &egui::Painter,
        rect: Rect,
        radius: f32,
        glyph: moduwu_design::Glyph<'static>,
    ) {
        match &self.playing {
            Playing::Nothing => {}
            Playing::Placeholder => paint_placeholder(ctx, painter, rect, radius, glyph),
            Playing::Clip(clip) => {
                painter.add(
                    egui::epaint::RectShape::filled(rect, radius, Color32::WHITE).with_texture(
                        clip.texture().id(),
                        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
                    ),
                );
            }
        }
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
