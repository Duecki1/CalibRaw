//! The change between the Library, Develop and Settings: what the last tab
//! showed fades out over the new one, which is there and takes input from the
//! first frame.
//!
//! egui draws only the tab that shows, so [`TabTransition`] keeps the shapes
//! of the last frame and paints them again while they fade. They are compared
//! by the tab they were laid out for, so every way of changing it (the top
//! bar, a shortcut, Back, work that opens a photo) looks the same. A photo on
//! its way from its Library tile has a change of its own
//! ([`crate::ui::photo_flight`]), and while animations are off
//! ([`motion::enabled`]) the tabs change at once.

use crate::app::AppTab;
use crate::ui::guide::motion::{self, Clock, Spring};
use eframe::egui::{self, epaint::ClippedShape, LayerId, Order, Rect, TextureId};

/// One frame of a tab.
#[derive(Default)]
struct Picture {
    /// From back to front.
    shapes: Vec<ClippedShape>,
    /// The screen the shapes were laid out for, in points, and its pixels per
    /// point, which text is rasterized for.
    screen: Option<(Rect, f32)>,
}

impl Picture {
    /// Takes over what the views drew in this pass: their panels, the
    /// surfaces floating over them and open menus, but no tooltips.
    fn capture(&mut self, ctx: &egui::Context) {
        self.shapes.clear();
        self.screen = Some(screen(ctx));
        // Areas only: the fading picture's own layer is none, so a change
        // during a change does not stack pictures.
        let areas: Vec<LayerId> = ctx.memory(|memory| memory.layer_ids().collect());
        let layers = std::iter::once(LayerId::background()).chain(
            [Order::Middle, Order::Foreground]
                .into_iter()
                .flat_map(|order| areas.iter().copied().filter(move |id| id.order == order)),
        );
        ctx.graphics(|graphics| {
            for list in layers.filter_map(|layer| graphics.get(layer)) {
                self.shapes.extend(list.all_entries().cloned());
            }
        });
    }

    /// Paints the picture over the views and below dialogs and menus. An
    /// egui layer that is no area is drawn after the areas of its order
    /// (`GraphicLayers::drain`, egui 0.36.2 layers.rs).
    fn paint(&self, ctx: &egui::Context, opacity: f32) {
        let mut painter = ctx.layer_painter(LayerId::new(
            Order::Middle,
            egui::Id::new("calibraw-tab-transition"),
        ));
        painter.set_opacity(opacity);
        let textures = ctx.tex_manager();
        for ClippedShape { clip_rect, shape } in &self.shapes {
            // The Library lets go of thumbnails while Develop shows.
            let texture = shape.texture_id();
            let gone =
                matches!(texture, TextureId::Managed(_)) && textures.read().meta(texture).is_none();
            if !gone {
                painter.set_clip_rect(*clip_rect);
                painter.add(shape.clone());
            }
        }
    }

    fn forget_photo(&mut self) {
        self.shapes
            .retain(|clipped| !matches!(clipped.shape.texture_id(), TextureId::User(_)));
    }
}

fn screen(ctx: &egui::Context) -> (Rect, f32) {
    (ctx.content_rect(), ctx.pixels_per_point())
}

#[derive(Default)]
pub(crate) struct TabTransition {
    /// The tab of the last frame.
    tab: Option<AppTab>,
    last_frame: Picture,
    /// What the last tab showed, while it fades.
    outgoing: Picture,
    /// The opacity of `outgoing`, 0 at rest.
    opacity: Spring,
    /// The frame time last passed in.
    frame: u64,
}

impl TabTransition {
    /// Moves the change on by this frame, which is laid out for `tab`, or
    /// starts one. After [`crate::ui::photo_flight::begin_frame`], which ends
    /// the flights of a Develop that no longer shows.
    pub(crate) fn begin_frame(&mut self, ctx: &egui::Context, tab: AppTab) {
        let previous = self.tab.replace(tab);
        if !motion::enabled(ctx) {
            *self = Self {
                tab: self.tab,
                ..Self::default()
            };
            return;
        }
        if previous != Some(tab) {
            std::mem::swap(&mut self.outgoing, &mut self.last_frame);
            self.opacity = Spring::at(1.0);
        }
        if self.opacity.value() <= 0.0 {
            return;
        }
        // A photo from the Library brings Develop in around it, and shapes
        // laid out for another screen are out of place on this one.
        if crate::ui::photo_flight::arriving(ctx) || self.outgoing.screen != Some(screen(ctx)) {
            self.end();
            return;
        }
        // A pass egui runs again does not fade the picture twice.
        let frame = ctx.cumulative_frame_nr();
        if std::mem::replace(&mut self.frame, frame) != frame {
            self.opacity.step(0.0, motion::FADE_IN, Clock::of(ctx));
        }
        if self.opacity.value() > 0.0 {
            ctx.request_repaint();
        } else {
            self.end();
        }
    }

    /// After every view and dialog of the frame: paints the fading picture
    /// and keeps this frame for the next change. Not for a pass laid out for
    /// a tab that was left during it, whose content is missing.
    pub(crate) fn end_frame(&mut self, ctx: &egui::Context) {
        if !motion::enabled(ctx) || ctx.will_discard() {
            return;
        }
        self.last_frame.capture(ctx);
        let opacity = self.opacity.value();
        if opacity > 0.0 {
            self.outgoing.paint(ctx, opacity);
        }
    }

    /// Textures of Develop's preview were freed, which the shapes kept here
    /// may show.
    pub(crate) fn preview_textures_released(&mut self) {
        self.last_frame.forget_photo();
        self.outgoing.forget_photo();
    }

    fn end(&mut self) {
        self.outgoing = Picture::default();
        self.opacity = Spring::at(0.0);
    }
}
