//! The sharpness of the photo that is open, from its own samples.

use super::sharpness::LumaPlane;
use super::{FocusArea, SharpEdges, SharpnessMap};
use crate::color_math::srgb_encode;
use crate::pipeline::{CfaKind, LoadedRaw};
use rayon::prelude::*;

/// The share of the pixels that are darker than [`REFERENCE_LEVEL`] after the
/// exposure is evened out.
const REFERENCE_SHARE: f32 = 0.95;
/// Where the brightest parts are placed, in linear light: raw samples hold
/// headroom that a developed picture does not show.
const REFERENCE_LEVEL: f32 = 0.7;
/// One pixel of the plane in this many is read for the exposure.
const EXPOSURE_STRIDE: usize = 97;

/// The sharp edges of the decoded photo, in sizes up to `maximum_edge`
/// ([`SharpEdges::trace`]), and where the camera focused, over its whole frame
/// before lens correction and crop. `None` for a photo without pixels to
/// measure.
///
/// Runs over the whole photo: for a worker.
pub fn source_focus(
    raw: &LoadedRaw,
    maximum_edge: u32,
) -> Option<(Vec<SharpEdges>, Option<FocusArea>)> {
    let plane = match raw.scene_linear_raster() {
        Some(rgb) => raster_plane(raw, rgb),
        None => mosaic_plane(raw),
    }?;
    let map = SharpnessMap::measure(&plane);
    let edges = SharpEdges::trace(&plane, &map, maximum_edge as usize);
    let point = raw.capture_metadata.focus;
    let area = point.and_then(|point| point.upright([raw.width, raw.height]));
    Some((edges, area))
}

/// The plane of a photo whose linear luminance at a column and row `luma`
/// gives, as bright as a developed one and encoded like it.
fn encoded_plane(
    width: usize,
    height: usize,
    luma: impl Fn(usize, usize) -> f32 + Sync,
) -> Option<LumaPlane> {
    if width == 0 || height == 0 {
        return None;
    }
    let mut levels: Vec<f32> = (0..width * height)
        .step_by(EXPOSURE_STRIDE)
        .map(|index| luma(index % width, index / width))
        .collect();
    let index = ((levels.len() - 1) as f32 * REFERENCE_SHARE) as usize;
    let bright = *levels.select_nth_unstable_by(index, f32::total_cmp).1;
    let gain = if bright > 0.0 {
        REFERENCE_LEVEL / bright
    } else {
        1.0
    };
    let mut samples = vec![0; width * height];
    samples
        .par_chunks_exact_mut(width)
        .enumerate()
        .for_each(|(row, samples)| {
            for (column, sample) in samples.iter_mut().enumerate() {
                *sample = (srgb_encode(luma(column, row) * gain) * 255.0).round() as u8;
            }
        });
    Some(LumaPlane {
        width,
        height,
        samples,
    })
}

fn raster_plane(raw: &LoadedRaw, rgb: &[f32]) -> Option<LumaPlane> {
    let (width, height) = (raw.width as usize, raw.height as usize);
    if rgb.len() != width * height * 3 {
        return None;
    }
    encoded_plane(width, height, |column, row| {
        let pixel = &rgb[(row * width + column) * 3..][..3];
        (pixel[0] + 2.0 * pixel[1] + pixel[2]) / 4.0
    })
}

/// Blocks of a mosaic that hold all its colours, so half the resolution (a
/// third for X-Trans): the mean of their red, green and blue means, green
/// counting twice, in units of the as-shot white.
fn mosaic_plane(raw: &LoadedRaw) -> Option<LumaPlane> {
    let width = raw.width as usize;
    let height = raw.height as usize;
    if raw.raw_pixels.len() != width * height {
        return None;
    }
    let block = match raw.cfa_kind {
        CfaKind::Bayer | CfaKind::Monochrome => 2,
        CfaKind::XTrans => 3,
    };
    encoded_plane(width / block, height / block, |column, row| {
        let mut sums = [0.0_f32; 3];
        let mut counts = [0.0_f32; 3];
        for y in row * block..(row + 1) * block {
            for x in column * block..(column + 1) * block {
                // The fourth channel is a mosaic's second green.
                let channel = usize::from(*raw.color_indices.at(x, y)).min(3);
                let color = if channel == 3 { 1 } else { channel };
                let black = *raw.black_levels_per_pixel.at(x, y);
                let white = raw.white_levels[channel].max(black + 1.0);
                let sample = f32::from(raw.raw_pixels[y * width + x]);
                sums[color] += (sample - black) / (white - black) * raw.wb_coeffs[channel].max(0.0);
                counts[color] += 1.0;
            }
        }
        let mut total = 0.0;
        let mut weight = 0.0;
        for (color, color_weight) in [1.0, 2.0, 1.0].into_iter().enumerate() {
            if counts[color] > 0.0 {
                total += sums[color] / counts[color] * color_weight;
                weight += color_weight;
            }
        }
        (total / weight).max(0.0)
    })
}
