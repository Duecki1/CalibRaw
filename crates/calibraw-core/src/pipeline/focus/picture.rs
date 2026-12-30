//! The camera's picture of a photo, as Focus crops and Quick preview show it.

use super::sharpness::LumaPlane;
use super::{FocusAnalysis, SharpEdges, SharpnessMap};
use crate::pipeline::exif_metadata::ExifSummary;
use crate::pipeline::raw_loader::{
    load_camera_picture, CaptureMetadata, PreviewLimits, RawDisplayMetadata, RawThumbnail,
};
use anyhow::Result;
use image::RgbImage;
use rayon::prelude::*;
use std::path::Path;

/// The picture's share of the photo's long edge from which on its sharpness
/// can be judged. A Gaussian blur with a sigma of 2 pixels of a 7008-pixel
/// photo changes the sharpness measured on the whole picture 12 times, at
/// 1616 pixels 2.5 times and at 512 pixels by a tenth.
const JUDGEABLE_SCALE: f32 = 0.4;
/// Longest edge a preview may have, as a GPU texture or a JPEG may.
const MAX_PICTURE_EDGE: u32 = 65_535;
/// The picture may take this share of the memory, within the bounds below.
const MEMORY_SHARE: u64 = 16;
const MIN_PICTURE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_PICTURE_BYTES: u64 = 1024 * 1024 * 1024;

/// The photo as its file shows it, before edits: upright 8-bit sRGB at the
/// largest size the file holds, with what is known of its focus and what else
/// the EXIF read for it says.
pub struct FocusPicture {
    image: RgbImage,
    analysis: FocusAnalysis,
    settings: RawDisplayMetadata,
    capture: CaptureMetadata,
    focus_distance: f32,
}

impl FocusPicture {
    /// Reads and analyses the photo at `path`: a decode of its largest
    /// preview, about 100 MB for 33 megapixels, or a development at half size
    /// when the preview is too small to judge.
    pub fn load(path: &Path) -> Result<Self> {
        let total = crate::system_memory::total_memory_bytes().unwrap_or(MIN_PICTURE_BYTES);
        let limits = PreviewLimits {
            edge: MAX_PICTURE_EDGE,
            decoded_bytes: (total / MEMORY_SHARE).clamp(MIN_PICTURE_BYTES, MAX_PICTURE_BYTES),
        };
        let picture = load_camera_picture(path, JUDGEABLE_SCALE, limits)?;
        let judgeable = picture.scale() >= JUDGEABLE_SCALE;
        let shown_dimensions = picture.shown_dimensions();
        let image = picture.image;
        let map = SharpnessMap::measure(&luma_of(&image));
        let exif = crate::serialized_reads::run(|| ExifSummary::read_or_default(path));
        let point = exif.capture.focus;
        let area = point.and_then(|point| point.upright(shown_dimensions));
        Ok(Self {
            image,
            analysis: FocusAnalysis {
                map,
                area,
                judgeable,
            },
            settings: exif.display_metadata(shown_dimensions),
            capture: exif.capture,
            focus_distance: exif.focus_distance,
        })
    }

    pub fn dimensions(&self) -> [u32; 2] {
        [self.image.width(), self.image.height()]
    }

    pub fn analysis(&self) -> &FocusAnalysis {
        &self.analysis
    }

    /// The settings in the file's EXIF, wherever in the file it is. What only a
    /// RAW decoder finds, as in a maker note, is missing here and in
    /// [`Self::capture`].
    pub fn settings(&self) -> &RawDisplayMetadata {
        &self.settings
    }

    /// What else the file's EXIF says of the capture.
    pub fn capture(&self) -> &CaptureMetadata {
        &self.capture
    }

    /// The distance to the subject in metres; 0 when the file has none.
    pub fn focus_distance(&self) -> f32 {
        self.focus_distance
    }

    /// Its sharp edges for drawing over it, in sizes up to `maximum_edge`
    /// ([`SharpEdges::trace`]).
    pub fn sharp_edges(&self, maximum_edge: u32) -> Vec<SharpEdges> {
        let plane = luma_of(&self.image);
        SharpEdges::trace(&plane, &self.analysis.map, maximum_edge as usize)
    }

    /// The memory its pixels take.
    pub fn byte_len(&self) -> usize {
        self.image.as_raw().len()
    }

    /// The whole picture, reduced to fit `maximum_edge`.
    pub fn fitted(&self, maximum_edge: u32) -> RawThumbnail {
        let fitted = crate::thumbnail_cache::downscale_rgb_to_fit(&self.image, maximum_edge);
        opaque(fitted.width(), fitted.height(), fitted.as_raw())
    }

    /// The pixels from `origin` on, at most `size` of them as far as the
    /// picture reaches.
    pub fn region(&self, origin: [u32; 2], size: [u32; 2]) -> RawThumbnail {
        let picture = self.dimensions();
        let origin = [origin[0].min(picture[0]), origin[1].min(picture[1])];
        let [width, height] =
            std::array::from_fn(|axis| size[axis].min(picture[axis] - origin[axis]));
        let row_bytes = picture[0] as usize * 3;
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for y in origin[1]..origin[1] + height {
            let start = y as usize * row_bytes + origin[0] as usize * 3;
            rgb.extend_from_slice(&self.image.as_raw()[start..start + width as usize * 3]);
        }
        opaque(width, height, &rgb)
    }

    /// Where a square of `edge` pixels around `center`, given in fractions of
    /// the picture, starts, moved inside where it would reach over an edge.
    pub fn crop_origin(&self, center: [f32; 2], edge: u32) -> [u32; 2] {
        let picture = self.dimensions();
        std::array::from_fn(|axis| {
            let middle = (center[axis].clamp(0.0, 1.0) * picture[axis] as f32) as u32;
            middle
                .saturating_sub(edge / 2)
                .min(picture[axis].saturating_sub(edge))
        })
    }
}

fn opaque(width: u32, height: u32, rgb: &[u8]) -> RawThumbnail {
    let rgba = rgb
        .chunks_exact(3)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
        .collect();
    RawThumbnail {
        width,
        height,
        rgba,
    }
}

/// The luma of ITU-R BT.601, which JPEG stores.
fn luma_of(image: &RgbImage) -> LumaPlane {
    let samples = image
        .as_raw()
        .par_chunks_exact(3)
        .map(|pixel| {
            let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(u32::from);
            ((299 * r + 587 * g + 114 * b + 500) / 1000) as u8
        })
        .collect();
    LumaPlane {
        width: image.width() as usize,
        height: image.height() as usize,
        samples,
    }
}
