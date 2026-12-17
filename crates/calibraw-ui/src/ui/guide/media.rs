//! What a feature popup or a slide shows besides its text: a clip, or
//! a placeholder until there is one.

use super::clip::Clip;
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use std::time::Duration;

const PLACEHOLDER_GLYPH: f32 = 28.0;
/// The placeholder's shimmer crosses it in this many seconds and repaints
/// at most this often.
const SHIMMER_PERIOD: f64 = 1.6;
const SHIMMER_FRAME: f32 = 1.0 / 30.0;

/// What a popup or slide shows besides its text.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Media {
    /// A placeholder until the feature has a clip: its glyph on a faint
    /// panel with a soft shimmer.
    Placeholder,
    /// An animated or still WebP, at most 640 px wide.
    Clip(&'static [u8]),
}

/// Media as it plays: the decoded clip, or the placeholder where there is none
/// or it fails to decode.
pub(super) struct Player {
    /// What it plays, for the log.
    title: &'static str,
    clip: Option<Clip>,
}

impl Player {
    pub(super) fn new(ctx: &egui::Context, title: &'static str, media: Media) -> Self {
        let clip = match media {
            Media::Placeholder => None,
            Media::Clip(bytes) => Clip::new(ctx, title, bytes)
                .inspect_err(|error| {
                    log::warn!("the clip of “{title}” could not be decoded: {error}");
                })
                .ok(),
        };
        Self { title, clip }
    }

    /// Shows the clip's frame due now.
    pub(super) fn advance(&mut self, ctx: &egui::Context) {
        let Some(clip) = self.clip.as_mut() else {
            return;
        };
        if let Err(error) = clip.advance(ctx) {
            log::warn!("the clip of “{}” could not be played: {error}", self.title);
            self.clip = None;
        }
    }

    /// The clip's size in pixels; `None` for the placeholder.
    pub(super) fn size(&self) -> Option<Vec2> {
        self.clip.as_ref().map(Clip::size)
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
        match &self.clip {
            Some(clip) => {
                painter.add(
                    egui::epaint::RectShape::filled(rect, radius, Color32::WHITE).with_texture(
                        clip.texture().id(),
                        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
                    ),
                );
            }
            None => paint_placeholder(ctx, painter, rect, radius, glyph),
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
