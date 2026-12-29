//! What a Camera match look is fitted to: the photo's own embedded preview,
//! or an image of the same photo the user chose.

use crate::pipeline::graphics::{GraphicImage, GraphicImageError};
use crate::pipeline::{load_raw_embedded_thumbnail, RawThumbnail};
use anyhow::Context as _;
use image::codecs::jpeg::JpegEncoder;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The picture whose look Camera match gives the photo.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum MatchReference {
    /// The JPEG preview the camera embedded in the RAW.
    #[default]
    EmbeddedPreview,
    /// An image the user chose.
    Image(ReferenceImage),
}

impl MatchReference {
    pub fn image(&self) -> Option<&ReferenceImage> {
        match self {
            Self::EmbeddedPreview => None,
            Self::Image(image) => Some(image),
        }
    }
}

/// An image of the photo to fit its look to, such as the JPEG the camera
/// saved beside the RAW or one developed in another editor. The edit keeps a
/// copy reduced to [`Self::MAX_EDGE`], which is all a fit reads, so the photo
/// can be fitted again without the file. Clones share the image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "GraphicImage", into = "GraphicImage")]
pub struct ReferenceImage(GraphicImage);

impl ReferenceImage {
    /// The longest edge kept, twice the size a fit compares at.
    pub const MAX_EDGE: u32 = 512;
    /// Of the kept copy, whose chroma the encoder does not subsample. The fit
    /// averages and blurs it to half its size.
    const JPEG_QUALITY: u8 = 95;

    /// Reads the image file at `path` upright and in sRGB, whatever its
    /// orientation tag and color profile say.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let RawThumbnail {
            width,
            height,
            rgba,
        } = load_raw_embedded_thumbnail(path, Self::MAX_EDGE)?;
        let pixels =
            image::RgbaImage::from_raw(width, height, rgba).context("the image has no pixels")?;
        let mut encoded = Vec::new();
        JpegEncoder::new_with_quality(&mut encoded, Self::JPEG_QUALITY)
            .encode_image(&image::DynamicImage::ImageRgba8(pixels).to_rgb8())
            .context("could not store the image")?;
        Ok(Self::try_from(GraphicImage::import(&encoded)?)?)
    }

    /// The kept copy, to show it.
    pub fn picture(&self) -> &GraphicImage {
        &self.0
    }

    /// The pixels a fit compares the photo with (`fit_camera_look`).
    pub fn preview(&self) -> Result<RawThumbnail, GraphicImageError> {
        Ok(RawThumbnail {
            width: self.0.width(),
            height: self.0.height(),
            rgba: self.0.rgba()?.to_vec(),
        })
    }
}

impl TryFrom<GraphicImage> for ReferenceImage {
    type Error = GraphicImageError;

    /// Refuses an image larger than [`Self::MAX_EDGE`], which no version
    /// stores.
    fn try_from(image: GraphicImage) -> Result<Self, Self::Error> {
        let (width, height) = (image.width(), image.height());
        if width.max(height) > Self::MAX_EDGE {
            return Err(GraphicImageError::TooLarge { width, height });
        }
        Ok(Self(image))
    }
}

impl From<ReferenceImage> for GraphicImage {
    fn from(reference: ReferenceImage) -> Self {
        reference.0
    }
}
