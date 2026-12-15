//! A small preview of an image drawn over the photo, beside the button that
//! replaces it: the export watermark's and each Image effect picture's.

use crate::pipeline::graphics::GraphicImage;
use eframe::egui::{self, Ui};

/// The box a thumbnail is fitted into, in control heights: twice as wide as
/// tall.
const BOX: egui::Vec2 = egui::vec2(4.0, 2.0);
/// The longest side, in pixels, of a texture [`thumbnail_texture`] uploads:
/// enough for the box on a high-density screen.
const THUMBNAIL_EDGE: u32 = 512;

/// `texture`, showing an image of `size` pixels, fitted into the thumbnail's
/// box; `alt_text` names it for assistive technology.
pub(crate) fn graphic_thumbnail(
    ui: &mut Ui,
    texture: egui::TextureId,
    size: [u32; 2],
    alt_text: &str,
) -> egui::Response {
    let bounds = BOX * moduwu_design::Metrics::of(ui.ctx()).control_height;
    let image = egui::vec2(size[0].max(1) as f32, size[1].max(1) as f32);
    let fitted = image * (bounds.x / image.x).min(bounds.y / image.y);
    ui.add(egui::Image::new((texture, fitted)).alt_text(alt_text))
}

/// `image` reduced to [`THUMBNAIL_EDGE`] and uploaded, for an image the app
/// keeps no texture of. It is kept under `id` until `id` shows another image;
/// `None` while the image cannot be decoded.
pub(crate) fn thumbnail_texture(
    ctx: &egui::Context,
    id: egui::Id,
    image: &GraphicImage,
) -> Option<egui::TextureHandle> {
    let cached = ctx.data(|data| data.get_temp::<(u64, egui::TextureHandle)>(id));
    if let Some((_, texture)) = cached.filter(|(key, _)| *key == image.id()) {
        return Some(texture);
    }
    let rgba = image.rgba().ok()?;
    // Reads the decoded pixels in place; only the reduced copy is allocated.
    let pixels = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(
        image.width(),
        image.height(),
        &rgba[..],
    )?;
    let scale = (THUMBNAIL_EDGE as f32 / image.width().max(image.height()) as f32).min(1.0);
    let [width, height] =
        [image.width(), image.height()].map(|edge| ((edge as f32 * scale).round() as u32).max(1));
    let reduced = image::imageops::thumbnail(&pixels, width, height);
    let texture = ctx.load_texture(
        "graphic-thumbnail",
        egui::ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            reduced.as_raw(),
        ),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|data| data.insert_temp(id, (image.id(), texture.clone())));
    Some(texture)
}
