//! The marks over a photo that show its focus: outlines on its sharp edges and a
//! box around the focus point. Quick preview in the library and the
//! Focus overlay in Develop draw the same ones.

use calibraw_core::pipeline::focus::SharpEdges;
use eframe::egui::{
    Color32, ColorImage, Context, Painter, Pos2, Shape, Stroke, TextureHandle, TextureId,
    TextureOptions,
};

/// The green cameras confirm focus with. The interface's accent is kept for
/// what is selected.
const MARK: Color32 = Color32::from_rgb(64, 255, 120);

const BOX_WIDTH: f32 = 1.5;
/// The dark line under the box, which shows it on a light photo.
const BOX_EDGE_WIDTH: f32 = 3.5;

/// The longest edge of the largest outlines, whose texture takes four bytes a
/// pixel.
const MAX_EDGE: u32 = 4096;
const CONSTRAINED_MAX_EDGE: u32 = 2048;

/// The longest edge that outlines may have, where a texture may have
/// `texture_limit`.
pub(crate) fn maximum_edge(constrained_memory: bool, texture_limit: usize) -> u32 {
    let edge = if constrained_memory {
        CONSTRAINED_MAX_EDGE
    } else {
        MAX_EDGE
    };
    edge.min(u32::try_from(texture_limit).unwrap_or(u32::MAX))
}

/// A photo's `edges` as pictures of the outlines, clear elsewhere. For a
/// worker.
pub(crate) fn outline_images(edges: &[SharpEdges]) -> Vec<ColorImage> {
    let shades: Vec<Color32> = (0..=u8::MAX)
        .map(|coverage| MARK.gamma_multiply(f32::from(coverage) / 255.0))
        .collect();
    edges
        .iter()
        .map(|edges| {
            let pixels = edges
                .coverage()
                .iter()
                .map(|&covered| shades[usize::from(covered)]);
            ColorImage::new(edges.size(), pixels.collect())
        })
        .collect()
}

/// The outlines of a photo's sharp edges, to be stretched over it.
pub(crate) struct Outlines {
    /// The largest first.
    sizes: Vec<TextureHandle>,
}

impl Outlines {
    pub(crate) fn upload(context: &Context, name: &str, images: Vec<ColorImage>) -> Self {
        let upload = |image| context.load_texture(name, image, TextureOptions::LINEAR);
        Self {
            sizes: images.into_iter().map(upload).collect(),
        }
    }

    /// The memory the textures take.
    pub(crate) fn byte_len(&self) -> usize {
        self.sizes.iter().map(TextureHandle::byte_size).sum()
    }

    /// The outlines for a photo that is `width` pixels of the screen wide: the
    /// smallest that are not enlarged, as a much larger texture would lose
    /// lines between the pixels it is drawn to.
    pub(crate) fn for_width(&self, width: f32) -> Option<TextureId> {
        let fits = |outlines: &&TextureHandle| outlines.size()[0] as f32 >= width;
        let fitting = self.sizes.iter().rev().find(fits);
        Some(fitting.or(self.sizes.first())?.id())
    }
}

/// The box around the focus point, given by its `corners` in order.
pub(crate) fn paint_box(painter: &Painter, corners: [Pos2; 4]) {
    let edge = Stroke::new(BOX_EDGE_WIDTH, Color32::from_black_alpha(120));
    for stroke in [edge, Stroke::new(BOX_WIDTH, MARK)] {
        painter.add(Shape::closed_line(corners.to_vec(), stroke));
    }
}
