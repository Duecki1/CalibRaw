//! Geometry and colour helpers shared by the display-referred raster loaders (rendered
//! TIFF, JPEG and PNG): decoding encoded RGB into the scene-linear
//! Rec.2020 working space, and encoding it back for library thumbnails.

use super::output_color::{OutputColorSpace, OutputTransfer, OutputTransform};
use super::raw_loader::RawThumbnail;
use crate::color_math::{srgb_decode, LINEAR_DISPLAY_P3_TO_REC2020, LINEAR_SRGB_TO_REC2020};
use crate::matrix::{transform, Matrix3};
use anyhow::{anyhow, Context, Result};
use image::metadata::Orientation;
use image::RgbImage;
use rayon::prelude::*;

/// Pixel dimensions after DynamicImage::apply_orientation, including
/// the two diagonal reflections. Library probes need no pixel decode.
pub(super) fn oriented_dimensions(
    (width, height): (u32, u32),
    orientation: Orientation,
) -> [u32; 2] {
    match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => [height, width],
        _ => [width, height],
    }
}

/// How the encoded RGB samples of a rendered image map to colour.
#[derive(Clone, Copy, Debug)]
pub(super) enum EncodedColorSpace<'a> {
    /// An embedded ICC matrix/shaper profile.
    Icc(&'a [u8]),
    /// Coded primaries and transfer curve, as an H.273 `nclx` box describes
    /// them. Untagged images are sRGB by convention.
    Coded {
        primaries: Primaries,
        transfer: Transfer,
    },
}

impl EncodedColorSpace<'_> {
    pub(super) const SRGB: Self = Self::Coded {
        primaries: Primaries::Srgb,
        transfer: Transfer::Srgb,
    };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Primaries {
    Srgb,
    DisplayP3,
    Rec2020,
    ToRec2020(Matrix3),
}

impl Primaries {
    pub(super) fn from_h273(code: u16) -> Option<Self> {
        match code {
            1 => Some(Self::Srgb),
            9 => Some(Self::Rec2020),
            12 => Some(Self::DisplayP3),
            _ => None,
        }
    }

    pub(super) fn to_rec2020(self) -> Option<Matrix3> {
        match self {
            Self::Srgb => Some(LINEAR_SRGB_TO_REC2020),
            Self::DisplayP3 => Some(LINEAR_DISPLAY_P3_TO_REC2020),
            Self::Rec2020 => None,
            Self::ToRec2020(matrix) => Some(matrix),
        }
    }
}

/// Transfer curves decoded to scene-linear light where SDR diffuse white is
/// 1.0. HDR curves (PQ, HLG) keep their highlights above 1.0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Transfer {
    Srgb,
    /// BT.709, BT.601 and BT.2020 SDR camera curves, inverted as browsers do.
    Bt709,
    Gamma(f32),
    Linear,
    /// SMPTE ST 2084 (PQ), with BT.2408 reference white (203 nits) at 1.0.
    Pq,
    /// ARIB STD-B67 (HLG), with BT.2408 reference white (75% signal) at 1.0.
    Hlg,
}

/// BT.2408 HDR reference white.
const PQ_REFERENCE_WHITE_NITS: f32 = 203.0;
const HLG_REFERENCE_WHITE_SIGNAL: f32 = 0.75;

impl Transfer {
    pub(super) fn from_h273(code: u16) -> Option<Self> {
        Some(match code {
            1 | 6 | 14 | 15 => Self::Bt709,
            4 => Self::Gamma(2.2),
            5 => Self::Gamma(2.8),
            8 => Self::Linear,
            16 => Self::Pq,
            18 => Self::Hlg,
            13 => Self::Srgb,
            _ => return None,
        })
    }

    pub(super) fn decode(self, encoded: f32) -> f32 {
        match self {
            Self::Srgb => srgb_decode(encoded),
            Self::Bt709 => {
                let value = encoded.max(0.0);
                if value < 0.081 {
                    value / 4.5
                } else {
                    ((value + 0.099) / 1.099).powf(1.0 / 0.45)
                }
            }
            Self::Gamma(gamma) => encoded.max(0.0).powf(gamma),
            Self::Linear => encoded,
            Self::Pq => pq_eotf_nits(encoded) / PQ_REFERENCE_WHITE_NITS,
            Self::Hlg => hlg_inverse_oetf(encoded) / hlg_inverse_oetf(HLG_REFERENCE_WHITE_SIGNAL),
        }
    }
}

fn pq_eotf_nits(encoded: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    let power = encoded.clamp(0.0, 1.0).powf(1.0 / M2);
    let ratio = (power - C1).max(0.0) / (C2 - C3 * power);
    10_000.0 * ratio.powf(1.0 / M1)
}

/// Normalised scene light in [0, 1] from an HLG signal (BT.2100).
fn hlg_inverse_oetf(encoded: f32) -> f32 {
    const A: f32 = 0.178_832_77;
    const B: f32 = 1.0 - 4.0 * A;
    const C: f32 = 0.559_910_7;
    let value = encoded.clamp(0.0, 1.0);
    if value <= 0.5 {
        value * value / 3.0
    } else {
        (((value - C) / A).exp() + B) / 12.0
    }
}

/// Decodes encoded RGB triplets in place into linear Rec.2020. An error
/// means the ICC profile was rejected before any pixel changed, so callers
/// may retry with another colour space. Check the result with
/// [`ensure_finite`].
pub(super) fn encoded_rgb_to_scene_linear_rec2020(
    rgb: &mut [f32],
    space: EncodedColorSpace<'_>,
) -> Result<()> {
    match space {
        EncodedColorSpace::Icc(profile) => {
            super::color_profile::convert_input_rgb_to_rec2020(profile, rgb, false)
        }
        EncodedColorSpace::Coded {
            primaries,
            transfer,
        } => {
            let matrix = primaries.to_rec2020();
            rgb.par_chunks_exact_mut(3).for_each(|pixel| {
                let linear = [pixel[0], pixel[1], pixel[2]].map(|value| transfer.decode(value));
                pixel.copy_from_slice(&matrix.map_or(linear, |matrix| transform(matrix, linear)));
            });
            Ok(())
        }
    }
}

/// How samples encoded in `space` map to colour; `None` if its primaries
/// have no matrix.
pub(super) fn coding_of(space: OutputColorSpace) -> Option<(Primaries, Transfer)> {
    let transfer = match space.transfer() {
        OutputTransfer::Srgb => Transfer::Srgb,
        OutputTransfer::Gamma { u8_fixed8 } => Transfer::Gamma(f32::from(u8_fixed8) / 256.0),
    };
    Some((Primaries::ToRec2020(space.linear_to_rec2020()?), transfer))
}

/// The embedded preview `preview`, whose samples are in `space`, as the sRGB a
/// [`RawThumbnail`] holds.
pub(super) fn preview_to_srgb(
    preview: RawThumbnail,
    space: OutputColorSpace,
) -> Result<RawThumbnail> {
    if space == OutputColorSpace::Srgb {
        return Ok(preview);
    }
    let (primaries, transfer) = coding_of(space).context("preview colour space has no matrix")?;
    let mut rgb: Vec<f32> = preview
        .rgba
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .map(|value| f32::from(value) / 255.0)
        .collect();
    encoded_rgb_to_scene_linear_rec2020(
        &mut rgb,
        EncodedColorSpace::Coded {
            primaries,
            transfer,
        },
    )?;
    Ok(scene_linear_thumbnail(
        preview.width,
        preview.height,
        &rgb,
        true,
    ))
}

/// Rows [`rgb8_convert_to_srgb`] converts at a time, which bounds its float copy.
const CONVERTED_ROWS: usize = 256;

/// Converts `image` from `space` to sRGB in place.
pub(super) fn rgb8_to_srgb(image: &mut RgbImage, space: OutputColorSpace) -> Result<()> {
    if space == OutputColorSpace::Srgb {
        return Ok(());
    }
    let (primaries, transfer) = coding_of(space).context("preview colour space has no matrix")?;
    rgb8_convert_to_srgb(
        image,
        EncodedColorSpace::Coded {
            primaries,
            transfer,
        },
    )
}

/// Converts `image`, whose samples are in `space`, to sRGB in place. An
/// error means that the ICC profile was rejected before any pixel changed.
pub(super) fn rgb8_convert_to_srgb(
    image: &mut RgbImage,
    space: EncodedColorSpace<'_>,
) -> Result<()> {
    if displays_as_srgb(space)? {
        return Ok(());
    }
    let row_bytes = image.width() as usize * 3;
    if row_bytes == 0 {
        return Ok(());
    }
    for rows in image.chunks_mut(row_bytes * CONVERTED_ROWS) {
        let converted = rgb8_as_srgb(rows, space)?;
        rows.par_chunks_exact_mut(3)
            .zip(converted.par_chunks_exact(4))
            .for_each(|(pixel, rgba)| pixel.copy_from_slice(&rgba[..3]));
    }
    Ok(())
}

/// Whether every colour of a coarse grid stays within one code value, as for
/// the sRGB profile most photos embed.
fn displays_as_srgb(space: EncodedColorSpace<'_>) -> Result<bool> {
    const LEVELS: [u8; 6] = [0, 51, 102, 153, 204, 255];
    let grid: Vec<u8> = LEVELS
        .iter()
        .flat_map(|&r| {
            LEVELS
                .iter()
                .flat_map(move |&g| LEVELS.iter().flat_map(move |&b| [r, g, b]))
        })
        .collect();
    let converted = rgb8_as_srgb(&grid, space)?;
    Ok(grid
        .chunks_exact(3)
        .zip(converted.chunks_exact(4))
        .all(|(from, to)| from.iter().zip(to).all(|(a, b)| a.abs_diff(*b) <= 1)))
}

/// `rgb`, in `space`, as sRGB RGBA.
fn rgb8_as_srgb(rgb: &[u8], space: EncodedColorSpace<'_>) -> Result<Vec<u8>> {
    let mut linear: Vec<f32> = rgb.iter().map(|&value| f32::from(value) / 255.0).collect();
    encoded_rgb_to_scene_linear_rec2020(&mut linear, space)?;
    Ok(scene_linear_thumbnail(0, 0, &linear, true).rgba)
}

/// The colour space a DNG's PreviewColorSpace (tag 50970) names; `None` for
/// one it leaves unknown. Its values are 1 (grey, gamma 2.2), 2 (sRGB), 3
/// (Adobe RGB) and 4 (ProPhoto RGB).
pub(super) fn dng_preview_color_space(value: u32) -> Option<OutputColorSpace> {
    match value {
        1 | 2 => Some(OutputColorSpace::Srgb),
        3 => Some(OutputColorSpace::AdobeRgb),
        4 => Some(OutputColorSpace::ProPhotoRgb),
        _ => None,
    }
}

pub(super) fn ensure_finite(rgb: &[f32]) -> Result<()> {
    if rgb.par_iter().any(|value| !value.is_finite()) {
        return Err(anyhow!("colour conversion produced NaN or infinity"));
    }
    Ok(())
}

/// Encodes scene-linear Rec.2020 pixels as an opaque sRGB thumbnail.
pub(super) fn scene_linear_thumbnail(
    width: u32,
    height: u32,
    rgb: &[f32],
    developed: bool,
) -> RawThumbnail {
    let transform = OutputTransform::new(OutputColorSpace::Srgb).with_display_tones(developed);
    let rgba = rgb
        .par_chunks_exact(3)
        .flat_map_iter(|pixel| {
            let encoded = transform.transform_rgb([pixel[0], pixel[1], pixel[2]]);
            let [r, g, b] = encoded.map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8);
            [r, g, b, 255]
        })
        .collect();
    RawThumbnail {
        width,
        height,
        rgba,
    }
}
