//! Images drawn over the photo: the Image effect's and the export watermark.
//! Camera match keeps the image it is fitted to as one too
//! (`camera_look::ReferenceImage`).
//!
//! A [`GraphicImage`] keeps the encoded file it was made from, which edits
//! store, and decodes its pixels the first time they are drawn. An edit read
//! from a sidecar therefore costs only its encoded bytes until an image is
//! shown, and validation can bound what decoding would take from the sizes
//! the files declare.

use crate::fnv;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::io::Cursor;
use std::sync::{Arc, OnceLock};

/// Why an image could not be read or kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphicImageError {
    /// Not a PNG, JPEG or TIFF this app reads; the reader's message.
    Unreadable(String),
    /// Wider or taller than an edit may store.
    TooLarge {
        width: u32,
        height: u32,
    },
    Empty,
    /// The reduced image could not be encoded; the encoder's message.
    Encoding(String),
}

impl fmt::Display for GraphicImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(message) => {
                write!(formatter, "not a readable PNG, JPEG or TIFF image: {message}")
            }
            Self::TooLarge { width, height } => write!(
                formatter,
                "the image is {width}×{height} pixels; images up to {edge} pixels a side can be stored",
                edge = GraphicImage::MAX_EDGE
            ),
            Self::Empty => formatter.write_str("the image is empty"),
            Self::Encoding(message) => write!(formatter, "could not store the image: {message}"),
        }
    }
}

impl std::error::Error for GraphicImageError {}

/// An image to draw over the photo: sRGB-encoded RGBA with straight alpha,
/// at most [`Self::MAX_EDGE`] pixels a side. Clones share the image.
#[derive(Clone)]
pub struct GraphicImage(Arc<ImageData>);

struct ImageData {
    /// The PNG or JPEG file the image is stored as.
    encoded: Arc<[u8]>,
    width: u32,
    height: u32,
    /// FNV-1a of `encoded`, which identifies the image.
    id: u64,
    /// The decoded pixels, once drawn.
    rgba: OnceLock<Result<Arc<[u8]>, GraphicImageError>>,
}

impl GraphicImage {
    /// The longest edge stored; [`Self::import`] reduces larger images.
    pub const MAX_EDGE: u32 = 4096;

    /// An image file the user chose (PNG, JPEG or TIFF), decoded now. It is
    /// stored as it came when it is PNG or JPEG and fits [`Self::MAX_EDGE`].
    /// Converted images are stored losslessly as PNG.
    pub fn import(bytes: &[u8]) -> Result<Self, GraphicImageError> {
        let format = image::guess_format(bytes)
            .map_err(|error| GraphicImageError::Unreadable(error.to_string()))?;
        let mut decoded = image::load_from_memory_with_format(bytes, format)
            .map_err(|error| GraphicImageError::Unreadable(error.to_string()))?;
        let reduced = decoded.width().max(decoded.height()) > Self::MAX_EDGE;
        if reduced {
            decoded = decoded.resize(
                Self::MAX_EDGE,
                Self::MAX_EDGE,
                image::imageops::FilterType::Lanczos3,
            );
        }
        let rgba = decoded.into_rgba8();
        let (width, height) = rgba.dimensions();
        if width == 0 || height == 0 {
            return Err(GraphicImageError::Empty);
        }
        let stored_as_given =
            !reduced && matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg);
        let encoded: Arc<[u8]> = if stored_as_given {
            Arc::from(bytes)
        } else {
            encode(&rgba)?.into()
        };
        let image = Self::with_size(encoded, width, height);
        let _ = image.0.rgba.set(Ok(Arc::from(rgba.into_raw())));
        Ok(image)
    }

    /// An image as an edit stores it: a PNG or JPEG file, whose size is read
    /// now and whose pixels are decoded when first drawn.
    fn from_encoded(encoded: Arc<[u8]>) -> Result<Self, GraphicImageError> {
        let reader = image::ImageReader::new(Cursor::new(&encoded[..]))
            .with_guessed_format()
            .map_err(|error| GraphicImageError::Unreadable(error.to_string()))?;
        if !matches!(
            reader.format(),
            Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
        ) {
            return Err(GraphicImageError::Unreadable(
                "edits store images as PNG or JPEG".to_owned(),
            ));
        }
        let (width, height) = reader
            .into_dimensions()
            .map_err(|error| GraphicImageError::Unreadable(error.to_string()))?;
        if width == 0 || height == 0 {
            return Err(GraphicImageError::Empty);
        }
        if width.max(height) > Self::MAX_EDGE {
            return Err(GraphicImageError::TooLarge { width, height });
        }
        Ok(Self::with_size(encoded, width, height))
    }

    fn with_size(encoded: Arc<[u8]>, width: u32, height: u32) -> Self {
        let id = encoded
            .iter()
            .fold(fnv::OFFSET_BASIS, |hash, byte| fnv::step(hash, *byte));
        Self(Arc::new(ImageData {
            encoded,
            width,
            height,
            id,
            rgba: OnceLock::new(),
        }))
    }

    pub fn width(&self) -> u32 {
        self.0.width
    }

    pub fn height(&self) -> u32 {
        self.0.height
    }

    /// Identifies the image: equal for the same stored file.
    pub fn id(&self) -> u64 {
        self.0.id
    }

    /// Bytes the decoded pixels take.
    pub fn decoded_bytes(&self) -> u64 {
        u64::from(self.0.width) * u64::from(self.0.height) * 4
    }

    /// The pixels, row by row, decoded on first use: sRGB-encoded RGBA with
    /// straight alpha.
    pub fn rgba(&self) -> Result<Arc<[u8]>, GraphicImageError> {
        self.0
            .rgba
            .get_or_init(|| {
                let decoded = image::load_from_memory(&self.0.encoded)
                    .map_err(|error| GraphicImageError::Unreadable(error.to_string()))?
                    .into_rgba8();
                if decoded.dimensions() != (self.0.width, self.0.height) {
                    return Err(GraphicImageError::Unreadable(
                        "the image's size changed as it was decoded".to_owned(),
                    ));
                }
                Ok(Arc::from(decoded.into_raw()))
            })
            .clone()
    }
}

/// `rgba` as lossless PNG, so reloading an edit gives the imported pixels.
fn encode(rgba: &image::RgbaImage) -> Result<Vec<u8>, GraphicImageError> {
    use image::ImageEncoder as _;
    let mut encoded = Vec::new();
    let (width, height) = rgba.dimensions();
    image::codecs::png::PngEncoder::new(&mut encoded)
        .write_image(
            rgba.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|error| GraphicImageError::Encoding(error.to_string()))?;
    Ok(encoded)
}

impl PartialEq for GraphicImage {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || (self.0.id == other.0.id
                && self.0.width == other.0.width
                && self.0.height == other.0.height
                && self.0.encoded == other.0.encoded)
    }
}

impl fmt::Debug for GraphicImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GraphicImage")
            .field("width", &self.0.width)
            .field("height", &self.0.height)
            .field("id", &format_args!("{:016x}", self.0.id))
            .finish_non_exhaustive()
    }
}

/// Stored as its file, in base64.
impl Serialize for GraphicImage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        crate::base64_arc_bytes::serialize(&self.0.encoded, serializer)
    }
}

impl<'de> Deserialize<'de> for GraphicImage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = crate::base64_arc_bytes::deserialize(deserializer)?;
        Self::from_encoded(encoded).map_err(serde::de::Error::custom)
    }
}
