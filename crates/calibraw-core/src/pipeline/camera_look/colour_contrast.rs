//! Whether a camera look exaggerates the fine colour differences in the photo.
//!
//! The errors a fit is judged by compare blurred colours one by one. A matrix
//! with large entries of opposite sign can keep them small and still pull
//! neighbouring tones of one colour apart, so that skin breaks up into red and
//! orange patches. The fit therefore also compares how much a*, b* vary around
//! their local mean, for each group of colours: a look may bring the render's
//! colour contrast to the camera's, but not far beyond both.

use super::colour_groups::{can_be_judged, group_index, GROUPS, GROUP_LABELS};
use super::delta_e::linear_srgb_to_lab;
use super::image::{blur, RgbPlane};
use crate::color_math::srgb_decode_signed;

/// Standard deviation of the local mean, in working pixels.
const LOCAL_SIGMA: f32 = 3.0;
/// Where [`blur`] stops reading, in working pixels.
const LOCAL_REACH: usize = 9;
/// The colour contrast a look may leave, as a multiple of the larger of the
/// preview's and the canonical render's.
const MAX_CONTRAST: f32 = 1.4;
/// Contrast, as CIELAB ΔC from the local mean, that is too small to see as
/// patches, whatever it is a multiple of.
const INVISIBLE_CONTRAST: f32 = 1.0;

/// The colour contrast a look leaves in one group of colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColourContrast {
    /// The group's name, for diagnostics.
    pub label: &'static str,
    /// Root mean square distance of a*, b* from their local mean under the
    /// look.
    pub looked: f32,
    /// The larger of the preview's and the canonical render's.
    pub reference: f32,
}

impl ColourContrast {
    /// The look's contrast as a multiple of the reference's.
    pub fn ratio(&self) -> f32 {
        self.looked / self.reference.max(INVISIBLE_CONTRAST)
    }

    /// Whether the look leaves the colours about as smooth as they were.
    pub fn is_acceptable(&self) -> bool {
        self.ratio() <= MAX_CONTRAST
    }
}

/// The contrast of the preview and the canonical render, which the looks tried
/// on a photo are compared with.
pub(super) struct ContrastReference {
    /// The compared pixels and the group each belongs to.
    pixels: Vec<(usize, usize)>,
    /// Per group; `None` for one too small to judge.
    contrast: [Option<f32>; GROUPS],
}

impl ContrastReference {
    /// `preview` holds the aligned preview in linear sRGB, `None` where it does
    /// not reach; `usable` names the pixels clipped in no image.
    pub(super) fn new(
        preview: &[Option<[f32; 3]>],
        canonical: &RgbPlane,
        usable: impl Fn(usize) -> bool,
    ) -> Self {
        let (width, height) = (canonical.width, canonical.height);
        // The canonical colour stands in where the preview does not reach. No
        // compared pixel's local mean reads it.
        let preview_lab = lab_plane(
            width,
            height,
            preview
                .iter()
                .zip(&canonical.pixels)
                .map(|(preview, canonical)| preview.unwrap_or(*canonical)),
        );
        let canonical_lab = lab_plane(width, height, canonical.pixels.iter().copied());
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                // The preview covers an upright rectangle, so it covers the
                // window of the local mean when it covers its corners.
                let columns = [
                    x.saturating_sub(LOCAL_REACH),
                    (x + LOCAL_REACH).min(width - 1),
                ];
                let rows = [
                    y.saturating_sub(LOCAL_REACH),
                    (y + LOCAL_REACH).min(height - 1),
                ];
                let covered = rows.iter().all(|row| {
                    columns
                        .iter()
                        .all(|column| preview[row * width + column].is_some())
                });
                let index = y * width + x;
                if covered && usable(index) {
                    pixels.push((index, group_index(preview_lab.pixels[index])));
                }
            }
        }
        let mut counts = [0_usize; GROUPS];
        for &(_, group) in &pixels {
            counts[group] += 1;
        }
        let preview_contrast = group_contrast(&pixels, &preview_lab);
        let canonical_contrast = group_contrast(&pixels, &canonical_lab);
        let contrast = std::array::from_fn(|group| {
            can_be_judged(counts[group], pixels.len())
                .then(|| preview_contrast[group].max(canonical_contrast[group]))
        });
        Self { pixels, contrast }
    }

    /// The group whose contrast `looked`, the photo's sRGB-encoded pixels under
    /// a look, exaggerates most; `None` when no group is large enough to judge.
    pub(super) fn worst(
        &self,
        (width, height): (usize, usize),
        looked: impl Iterator<Item = [f32; 3]>,
    ) -> Option<ColourContrast> {
        let lab = lab_plane(
            width,
            height,
            looked.map(|encoded| encoded.map(srgb_decode_signed)),
        );
        group_contrast(&self.pixels, &lab)
            .into_iter()
            .zip(self.contrast)
            .zip(GROUP_LABELS)
            .filter_map(|((looked, reference), label)| {
                Some(ColourContrast {
                    label,
                    looked,
                    reference: reference?,
                })
            })
            .max_by(|first, second| first.ratio().total_cmp(&second.ratio()))
    }
}

/// Linear sRGB `pixels` in CIELAB.
fn lab_plane(width: usize, height: usize, pixels: impl Iterator<Item = [f32; 3]>) -> RgbPlane {
    RgbPlane {
        width,
        height,
        pixels: pixels.map(linear_srgb_to_lab).collect(),
    }
}

/// The root mean square distance of a*, b* from their local mean in each group
/// of `pixels`, 0 for an empty one.
fn group_contrast(pixels: &[(usize, usize)], lab: &RgbPlane) -> [f32; GROUPS] {
    let local_mean = blur(lab, LOCAL_SIGMA);
    let mut sums = [(0.0_f64, 0_usize); GROUPS];
    for &(index, group) in pixels {
        let [_, a, b] = lab.pixels[index];
        let [_, mean_a, mean_b] = local_mean.pixels[index];
        let (sum, count) = &mut sums[group];
        *sum += f64::from((a - mean_a).powi(2) + (b - mean_b).powi(2));
        *count += 1;
    }
    sums.map(|(sum, count)| (sum / count.max(1) as f64).sqrt() as f32)
}
