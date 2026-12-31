//! Each feature's model code: preparing the input, running its sessions and
//! turning the output into a mask, a fill or denoised pixels. Sessions,
//! downloads and the worker thread come from the rest of the crate.

pub mod auto_wb;
pub mod denoise;
pub mod depth;
mod false_sky;
mod mask_refine;
pub mod masks;
pub mod object;
pub mod people;
pub mod remove;
pub mod sky;
pub mod subject;

use anyhow::{Context, Result};
use image::{ImageBuffer, Rgba};
use rayon::prelude::*;

const IMAGENET_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const IMAGENET_STD: [f32; 3] = [0.229, 0.224, 0.225];

/// Planar RGB normalized with the ImageNet mean and deviation, the input
/// BiRefNet, SkySeg, Depth Anything, SAM, RF-DETR and Sapiens2 were trained
/// on.
pub(crate) fn normalized_rgb_input(resized: &ImageBuffer<Rgba<u8>, Vec<u8>>) -> Result<Vec<f32>> {
    let (input_width, input_height) = resized.dimensions();
    let width = usize::try_from(input_width).context("AI input width overflow")?;
    let height = usize::try_from(input_height).context("AI input height overflow")?;
    let plane = width
        .checked_mul(height)
        .context("AI input dimensions overflow")?;
    let values = plane.checked_mul(3).context("AI input size overflow")?;
    let mut input = Vec::new();
    input
        .try_reserve_exact(values)
        .context("reserve AI input tensor")?;
    input.resize(values, 0.0);
    if plane == 0 {
        return Ok(input);
    }
    let raw = resized.as_raw();
    let (plane_r, rest) = input.split_at_mut(plane);
    let (plane_g, plane_b) = rest.split_at_mut(plane);
    plane_r
        .par_chunks_mut(width)
        .zip(plane_g.par_chunks_mut(width))
        .zip(plane_b.par_chunks_mut(width))
        .zip(raw.par_chunks_exact(width * 4))
        .for_each(|(((row_r, row_g), row_b), rgba_row)| {
            for (((r, g), b), pixel) in row_r
                .iter_mut()
                .zip(row_g.iter_mut())
                .zip(row_b.iter_mut())
                .zip(rgba_row.chunks_exact(4))
            {
                *r = (pixel[0] as f32 / 255.0 - IMAGENET_MEAN[0]) / IMAGENET_STD[0];
                *g = (pixel[1] as f32 / 255.0 - IMAGENET_MEAN[1]) / IMAGENET_STD[1];
                *b = (pixel[2] as f32 / 255.0 - IMAGENET_MEAN[2]) / IMAGENET_STD[2];
            }
        });
    Ok(input)
}

/// The input size, width and height, of a model that sees a `width` ×
/// `height` photo scaled to `edge` pixels on its longer side, the aspect
/// ratio kept, each side rounded up to a multiple of `multiple`.
pub(crate) fn fitted_input_size(edge: u32, multiple: u32, width: u32, height: u32) -> (u32, u32) {
    let scale = f64::from(edge) / f64::from(width.max(height));
    let side = |extent: u32| {
        let patches = (f64::from(extent) * scale / f64::from(multiple)).ceil() as u32;
        patches.clamp(1, edge / multiple) * multiple
    };
    (side(width), side(height))
}

/// The probability a logit stands for, without overflow for large ones.
pub(crate) fn sigmoid_probability(logit: f32) -> f32 {
    if logit >= 0.0 {
        1.0 / (1.0 + (-logit).exp())
    } else {
        let exponential = logit.exp();
        exponential / (1.0 + exponential)
    }
}
