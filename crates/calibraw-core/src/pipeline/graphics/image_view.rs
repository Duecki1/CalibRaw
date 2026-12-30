//! The part of an image that is drawn: all of it, or what its crop keeps.

use super::image::{GraphicImage, GraphicImageError};
use crate::fnv;
use std::sync::Arc;

/// An image within a crop. Renderers see only the cropped pixels.
#[derive(Clone, Debug)]
pub struct ImageView {
    image: GraphicImage,
    rect: [u32; 4],
}

impl ImageView {
    /// `image` within `crop`, or all of it without one. The part of a crop
    /// beyond the image is left out, down to the image's last pixel.
    pub fn new(image: GraphicImage, crop: Option<[u32; 4]>) -> Self {
        let size = [image.width(), image.height()];
        let [left, top, right, bottom] = crop.unwrap_or([0, 0, size[0], size[1]]);
        let start = [left.min(size[0] - 1), top.min(size[1] - 1)];
        let rect = [
            start[0],
            start[1],
            right.clamp(start[0] + 1, size[0]),
            bottom.clamp(start[1] + 1, size[1]),
        ];
        Self { image, rect }
    }

    pub fn image(&self) -> &GraphicImage {
        &self.image
    }

    /// Left, top, right and bottom, in the image's pixels.
    pub fn rect(&self) -> [u32; 4] {
        self.rect
    }

    pub fn width(&self) -> u32 {
        self.rect[2] - self.rect[0]
    }

    pub fn height(&self) -> u32 {
        self.rect[3] - self.rect[1]
    }

    /// Identifies what is drawn: equal for the same part of the same image.
    pub fn id(&self) -> u64 {
        self.rect
            .iter()
            .flat_map(|edge| edge.to_le_bytes())
            .fold(self.image.id(), fnv::step)
    }

    /// The cropped pixels, decoded on first use.
    pub fn pixels(&self) -> Result<ImagePixels, GraphicImageError> {
        let [left, top, ..] = self.rect.map(|edge| edge as usize);
        let stride = self.image.width() as usize * 4;
        Ok(ImagePixels {
            rgba: self.image.rgba()?,
            first: top * stride + left * 4,
            stride,
            row_bytes: self.width() as usize * 4,
        })
    }
}

/// The pixels of an [`ImageView`]: sRGB-encoded RGBA with straight alpha.
pub struct ImagePixels {
    /// The whole image's.
    rgba: Arc<[u8]>,
    /// Byte of the view's top-left pixel.
    first: usize,
    stride: usize,
    row_bytes: usize,
}

impl ImagePixels {
    /// Row `y` of the view.
    pub fn row(&self, y: usize) -> &[u8] {
        let start = self.first + y * self.stride;
        &self.rgba[start..start + self.row_bytes]
    }
}
