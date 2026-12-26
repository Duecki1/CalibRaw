//! CascadePSP's refinement of an object mask's edges, for
//! [`ObjectMaskQuality::High`](super::ObjectMaskQuality::High): its fast
//! mode (the global step only) on the box around the object.

use crate::models::mask_refine::{mask_crop_above, merge_crop_pass};
use crate::models::normalized_rgb_input;
use crate::placement::FallbackSession;
use crate::registry::{AiModel, InputShape};
use crate::slot::{with_model_session, ModelRetention};
use anyhow::{Context, Result};
use image::{imageops::FilterType, ImageBuffer, Luma, Rgba};
use ort::value::Tensor;
use std::path::Path;

/// The longest long side the crop is scaled to.
const LONGEST_EDGE: u32 = AiModel::CascadePsp.spec().input.edge();
/// Each side of the input is padded to a multiple of this, so the stride-8
/// features divide into the pyramid pooling's bins of 1, 2, 3 and 6.
const MULTIPLE: u32 = match AiModel::CascadePsp.spec().input {
    InputShape::Fitted { multiple, .. } => multiple,
    InputShape::Square { .. }
    | InputShape::Tiled { .. }
    | InputShape::Prompted { .. }
    | InputShape::Stretched { .. } => panic!("CascadePSP takes a fitted input"),
};
/// The most pixels of the padded input. The GPU memory and the CPU time
/// grow with them: on WebGPU, 720 x 720 peaked at 6508 MiB (the peak in
/// the registry) and 816 x 816 ran out of 10.4 GB. A square crop is scaled to 720, a
/// crop twice as wide as tall to 912. On the DIS5K validation set after
/// HQ-SAM 2 the boundary IoU at 0.2% of the diagonal was 0.389 at a long
/// side of 720 and 0.407 at 912.
const MAX_PIXELS: u32 = 720 * 720;
const _: () = assert!(LONGEST_EDGE.is_multiple_of(MULTIPLE) && MULTIPLE * MULTIPLE <= MAX_PIXELS);
/// The refined box: the mask above one half, grown on every side by this
/// share of its longer side, so the object's whole outline and some of its
/// surroundings are in view.
const BOX_EXPAND: f32 = 0.15;
const OBJECT_THRESHOLD: u8 = 128;

/// Replaces `mask` (one byte per pixel of `source`) within the box around
/// its object with CascadePSP's refinement of it; outside the box the mask
/// stays as it is. An empty mask is left unchanged.
///
/// The box is scaled to the longest long side up to `LONGEST_EDGE`, in steps
/// of `MULTIPLE`, at which the input has at most `MAX_PIXELS`
/// (Catmull-Rom up, triangle down) and padded right and
/// bottom to multiples of `MULTIPLE`, with 0 in the ImageNet-normalized
/// image and -1 in the mask, as CascadePSP pads. The model sees the mask
/// thresholded at one half, in [-1, 1]; its probabilities are scaled back
/// over the box.
pub(super) fn refine_object_edges(
    model_path: &Path,
    source: &ImageBuffer<Rgba<u8>, Vec<u8>>,
    mask: &mut [u8],
) -> Result<()> {
    let (width, height) = source.dimensions();
    let Some(crop) = mask_crop_above(mask, width, height, OBJECT_THRESHOLD, BOX_EXPAND) else {
        return Ok(());
    };
    let crop_image =
        image::imageops::crop_imm(source, crop.x, crop.y, crop.width, crop.height).to_image();
    let coarse = ImageBuffer::<Luma<u8>, _>::from_fn(crop.width, crop.height, |x, y| {
        let index = (crop.y + y) as usize * width as usize + (crop.x + x) as usize;
        Luma([if mask[index] >= OBJECT_THRESHOLD {
            255
        } else {
            0
        }])
    });

    let spec = AiModel::CascadePsp.spec();
    // One session per job: it holds gigabytes of WebGPU buffers, and the
    // next job needs the SAM sessions first anyway.
    let (refined, fitted) = with_model_session(
        AiModel::CascadePsp,
        model_path,
        spec.session,
        ModelRetention::OneShot,
        |session| {
            let input = CascadeInput::new(&crop_image, &coarse)?;
            let fitted = input.fitted();
            Ok((run_three_passes(session, input)?, fitted))
        },
    )?;

    let content = ImageBuffer::<Luma<f32>, _>::from_fn(fitted.width, fitted.height, |x, y| {
        Luma([refined[y as usize * fitted.padded_width as usize + x as usize]])
    });
    let restored = image::imageops::resize(&content, crop.width, crop.height, FilterType::Triangle);
    let refined_crop = restored
        .as_raw()
        .iter()
        .map(|probability| (probability.clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect::<Vec<_>>();
    merge_crop_pass(mask, width, height, crop, &refined_crop, 0);
    Ok(())
}

/// Where the scaled crop is in the padded input, in pixels: its top left
/// `width` x `height`, in rows `padded_width` long.
#[derive(Clone, Copy)]
struct Fitted {
    width: u32,
    height: u32,
    padded_width: u32,
}

/// The crop and its coarse mask, scaled and padded for the model.
struct CascadeInput {
    width: u32,
    height: u32,
    padded_width: u32,
    padded_height: u32,
    image: Vec<f32>,
    mask: Vec<f32>,
}

impl CascadeInput {
    fn new(
        crop: &ImageBuffer<Rgba<u8>, Vec<u8>>,
        coarse: &ImageBuffer<Luma<u8>, Vec<u8>>,
    ) -> Result<Self> {
        let (crop_width, crop_height) = crop.dimensions();
        let long_side = crop_width.max(crop_height) as f32;
        let padded = |side: u32| side.div_ceil(MULTIPLE) * MULTIPLE;
        let mut edge = LONGEST_EDGE;
        let (scale, width, height) = loop {
            let scale = edge as f32 / long_side;
            let width = ((crop_width as f32 * scale).round() as u32).clamp(1, edge);
            let height = ((crop_height as f32 * scale).round() as u32).clamp(1, edge);
            if edge == MULTIPLE || padded(width) * padded(height) <= MAX_PIXELS {
                break (scale, width, height);
            }
            edge -= MULTIPLE;
        };
        let (padded_width, padded_height) = (padded(width), padded(height));
        let image_filter = if scale > 1.0 {
            FilterType::CatmullRom
        } else {
            FilterType::Triangle
        };
        let fitted_image = image::imageops::resize(crop, width, height, image_filter);
        let fitted_mask = image::imageops::resize(coarse, width, height, FilterType::Triangle);

        let (width_px, height_px) = (width as usize, height as usize);
        let padded_width_px = padded_width as usize;
        let plane = padded_width_px * padded_height as usize;
        let fitted_plane = width_px * height_px;
        let pixels = normalized_rgb_input(&fitted_image)?;
        let mut image = vec![0.0f32; 3 * plane];
        let mut mask = vec![-1.0f32; plane];
        for y in 0..height_px {
            let target = y * padded_width_px;
            let row = y * width_px;
            for channel in 0..3 {
                let from = channel * fitted_plane + row;
                let to = channel * plane + target;
                image[to..to + width_px].copy_from_slice(&pixels[from..from + width_px]);
            }
            for x in 0..width_px {
                mask[target + x] = f32::from(fitted_mask.as_raw()[row + x]) / 127.5 - 1.0;
            }
        }
        Ok(Self {
            width,
            height,
            padded_width,
            padded_height,
            image,
            mask,
        })
    }

    fn fitted(&self) -> Fitted {
        Fitted {
            width: self.width,
            height: self.height,
            padded_width: self.padded_width,
        }
    }

    fn shape(&self, channels: usize) -> [usize; 4] {
        [
            1,
            channels,
            self.padded_height as usize,
            self.padded_width as usize,
        ]
    }
}

/// The three passes of CascadePSP's fast mode (`RefinementModule.forward`):
/// each takes the guides the previous one made, the first the mask itself.
/// Returns the last pass's probabilities over the padded input, by row.
fn run_three_passes(session: &mut FallbackSession, input: CascadeInput) -> Result<Vec<f32>> {
    let plane = input.shape(1);
    let image = Tensor::from_array((input.shape(3), input.image))
        .context("create CascadePSP image input")?;
    let mask = Tensor::from_array((plane, input.mask)).context("create CascadePSP mask input")?;
    let first = run_pass(session, &image, &mask, &mask, &mask, plane)?;
    let coarse = guide(first.coarse, plane)?;
    let second = run_pass(session, &image, &mask, &coarse, &coarse, plane)?;
    let (coarse, medium) = (guide(second.coarse, plane)?, guide(second.medium, plane)?);
    Ok(run_pass(session, &image, &mask, &coarse, &medium, plane)?.refined)
}

fn guide(values: Vec<f32>, plane: [usize; 4]) -> Result<Tensor<f32>> {
    Tensor::from_array((plane, values)).context("create CascadePSP guide")
}

/// One pass's outputs over the padded input, by row.
struct PassOutputs {
    coarse: Vec<f32>,
    medium: Vec<f32>,
    refined: Vec<f32>,
}

fn run_pass(
    session: &mut FallbackSession,
    image: &Tensor<f32>,
    mask: &Tensor<f32>,
    guide_coarse: &Tensor<f32>,
    guide_medium: &Tensor<f32>,
    plane: [usize; 4],
) -> Result<PassOutputs> {
    session.run_with_fallback("CascadePSP inference", |ort_session, _accelerated| {
        let outputs = ort_session
            .run(ort::inputs![image, mask, guide_coarse, guide_medium])
            .context("run CascadePSP")?;
        let output = |index: usize, label: &str| -> Result<Vec<f32>> {
            let value = outputs
                .values()
                .nth(index)
                .with_context(|| format!("CascadePSP returned no {label}"))?;
            let (shape, values) = value
                .try_extract_tensor::<f32>()
                .with_context(|| format!("read CascadePSP {label}"))?;
            let expected = plane.map(|side| side as i64);
            anyhow::ensure!(
                shape[..] == expected,
                "unexpected CascadePSP {label} shape {shape:?}"
            );
            anyhow::ensure!(
                values.iter().all(|value| value.is_finite()),
                "CascadePSP {label} contains non-finite values"
            );
            Ok(values.to_vec())
        };
        Ok(PassOutputs {
            coarse: output(0, "coarse guide")?,
            medium: output(1, "medium guide")?,
            refined: output(2, "refinement")?,
        })
    })
}
