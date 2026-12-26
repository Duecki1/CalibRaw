//! Sky masks: from SkySeg U2Net at Low quality, from the sky that the scene
//! depth model predicts beside the depth at High.

use super::depth::{self, RawScene, SceneDepthQuality};
use super::false_sky::{DoubtfulSky, SECOND_LOOK};
use super::masks::mask_model_retention;
use super::{mask_refine, normalized_rgb_input};
use crate::placement::FallbackSession;
use crate::registry::{AiModel, ModelInfo};
use crate::run_times;
use crate::slot::with_model_session;
use anyhow::{Context, Result};
use calibraw_core::pipeline::{MaskImage, SceneDepth, SceneNormalEncoding};
use image::{imageops::FilterType, GrayImage, ImageBuffer, Rgba};
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use std::path::Path;

const INPUT_EDGE: u32 = AiModel::SkySeg.spec().info().input.edge();

/// Which model finds the sky. Serialized in the performance settings; keep
/// the names stable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyMaskQuality {
    /// SkySeg U2Net at 320 px.
    #[default]
    Low,
    /// The scene depth model at [`Self::DEPTH_QUALITY`], without the false
    /// sky below the real one (`false_sky`).
    High,
}

impl SkyMaskQuality {
    pub const ALL: &'static [Self] = &[Self::Low, Self::High];

    /// The size High runs the scene depth model at: the largest this device
    /// offers, whatever the scene depth quality is set to. At 504 px the
    /// model loses thin wires that Low keeps.
    pub(crate) const DEPTH_QUALITY: SceneDepthQuality =
        SceneDepthQuality::AVAILABLE[SceneDepthQuality::AVAILABLE.len() - 1];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::High => "High",
        }
    }

    pub(crate) const fn ai_model(self) -> AiModel {
        match self {
            Self::Low => AiModel::SkySeg,
            Self::High => AiModel::Depth,
        }
    }

    pub const fn model(self) -> ModelInfo {
        self.ai_model().spec().info()
    }

    /// The longer side of the image the model sees.
    pub const fn input_edge(self) -> u32 {
        match self {
            Self::Low => INPUT_EDGE,
            Self::High => Self::DEPTH_QUALITY.edge(),
        }
    }

    /// Whether the model is on disk, without hashing it
    /// (`ModelSpec::is_present`).
    pub fn model_is_present(self, path: &Path) -> bool {
        self.ai_model().spec().is_present(path)
    }

    /// The sky this quality predicts at its first look, where `depth` of the
    /// same photo already holds it: made by the current scene depth model, at
    /// least at the size this quality runs at.
    pub fn sky_of(self, depth: &SceneDepth) -> Option<&MaskImage> {
        let sky = depth.sky();
        // Only results of retired models have the older normals
        // (`calibraw_core::migrations`, `scene_depth_model`).
        let current = depth.normals().encoding() == SceneNormalEncoding::Octahedral;
        (self == Self::High && current && sky.width.max(sky.height) >= self.input_edge())
            .then_some(sky)
    }
}

/// The sky of `image`, one probability per pixel, from `quality`'s model, and
/// what the scene depth model predicted with it at High.
pub(super) fn sky_mask(
    model_path: &Path,
    quality: SkyMaskQuality,
    image: &ImageBuffer<Rgba<u8>, Vec<u8>>,
    check_cancelled: impl Fn() -> Result<()>,
) -> Result<(Vec<u8>, Option<RawScene>)> {
    let (sky, scene) = match quality {
        SkyMaskQuality::Low => (skyseg(model_path, image)?, None),
        SkyMaskQuality::High => {
            let quality = SkyMaskQuality::DEPTH_QUALITY;
            // Both looks in one lease: phones unload the model after it.
            depth::with_depth_model(model_path, quality, |model| {
                let scene = depth::raw_scene(model, quality, image)?;
                let mut sky = scene.sky()?;
                if let Some(doubtful) = DoubtfulSky::find(&sky) {
                    check_cancelled()?;
                    sky = second_look(model, doubtful, &sky, image)?;
                }
                Ok((sky, Some(scene)))
            })?
        }
    };
    check_cancelled()?;
    Ok((at_photo_edges(&sky, image)?, scene))
}

/// `sky`, the photo's from [`SkyMaskQuality::sky_of`], as High makes it:
/// without the `doubtful` areas found in it that are false. Loads the model.
pub(super) fn settled_sky(
    model_path: &Path,
    doubtful: DoubtfulSky,
    sky: &MaskImage,
    image: &ImageBuffer<Rgba<u8>, Vec<u8>>,
) -> Result<MaskImage> {
    depth::with_depth_model(model_path, SECOND_LOOK, |model| {
        second_look(model, doubtful, sky, image)
    })
}

/// The ratings share the time of High's first look with scene depth, which
/// has no second one, so this one is not counted.
fn second_look(
    model: &mut FallbackSession,
    doubtful: DoubtfulSky,
    sky: &MaskImage,
    image: &ImageBuffer<Rgba<u8>, Vec<u8>>,
) -> Result<MaskImage> {
    let second = run_times::unrated(|| depth::scene_sky(model, SECOND_LOOK, image))?;
    doubtful.settle(sky, second)
}

/// `sky` at the size of `image`, its edges aligned onto the photo's RGB edges
/// with a scale-invariant 3-channel RGB guided filter.
pub(super) fn at_photo_edges(
    sky: &MaskImage,
    image: &ImageBuffer<Rgba<u8>, Vec<u8>>,
) -> Result<Vec<u8>> {
    let sky_long = sky.width.max(sky.height).max(1) as f32;
    let photo_long = image.width().max(image.height()).max(1) as f32;
    // Span ~1.5 sky-model texels so the linear colour model covers the upscaled
    // transition without bleeding across distant rooftops or tree limbs.
    let radius = ((1.5 * photo_long / sky_long).round() as usize).clamp(2, 10);
    let sky = GrayImage::from_raw(sky.width, sky.height, sky.pixels.to_vec())
        .context("the sky mask does not match its size")?;
    let mut mask =
        image::imageops::resize(&sky, image.width(), image.height(), FilterType::Triangle)
            .into_raw();
    mask_refine::guided_filter_rgb_u8(
        image.as_raw(),
        &mut mask,
        image.width(),
        image.height(),
        radius,
        0.05,
        1e-4,
    )?;
    Ok(mask)
}

/// SkySeg's sky at its own output size.
fn skyseg(model_path: &Path, image: &ImageBuffer<Rgba<u8>, Vec<u8>>) -> Result<MaskImage> {
    let resized = image::imageops::resize(image, INPUT_EDGE, INPUT_EDGE, FilterType::Lanczos3);
    let input = Tensor::from_array((
        [1usize, 3, INPUT_EDGE as usize, INPUT_EDGE as usize],
        normalized_rgb_input(&resized)?,
    ))
    .context("create sky segmentation input tensor")?;
    let (output_width, output_height, sky_probabilities) = with_model_session(
        AiModel::SkySeg,
        model_path,
        AiModel::SkySeg.spec().session,
        mask_model_retention(true),
        |session| {
            session.run_with_fallback("SkySeg ONNX inference", |ort_session, _| {
                let outputs = ort_session
                    .run(ort::inputs![&input])
                    .context("run SkySeg ONNX inference")?;
                let output = outputs
                    .get("1959")
                    .context("SkySeg returned no primary sky output")?;
                let (shape, probabilities) = output
                    .try_extract_tensor::<f32>()
                    .context("read SkySeg output tensor")?;
                let (width, height) = validate_output_shape(shape, probabilities.len())?;
                Ok((width, height, sky_probabilities_to_mask(probabilities)?))
            })
        },
    )?;
    MaskImage::new(output_width, output_height, sky_probabilities)
        .context("SkySeg returned an invalid sky mask")
}

fn validate_output_shape(shape: &[i64], len: usize) -> Result<(u32, u32)> {
    anyhow::ensure!(
        shape.len() == 4 && shape[0] == 1 && shape[1] == 1,
        "unexpected SkySeg output shape {shape:?}; expected [1, 1, H, W]"
    );
    let height = usize::try_from(shape[2]).context("invalid SkySeg output height")?;
    let width = usize::try_from(shape[3]).context("invalid SkySeg output width")?;
    anyhow::ensure!(
        width > 0 && height > 0 && width <= INPUT_EDGE as usize && height <= INPUT_EDGE as usize,
        "SkySeg output dimensions are invalid: {shape:?}"
    );
    anyhow::ensure!(
        len == width * height,
        "SkySeg output tensor length does not match {shape:?}"
    );
    Ok((width as u32, height as u32))
}

fn sky_probabilities_to_mask(probabilities: &[f32]) -> Result<Vec<u8>> {
    let mut result = Vec::with_capacity(probabilities.len());
    for &probability in probabilities {
        anyhow::ensure!(probability.is_finite(), "SkySeg returned non-finite values");
        result.push((probability.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    }
    Ok(result)
}
