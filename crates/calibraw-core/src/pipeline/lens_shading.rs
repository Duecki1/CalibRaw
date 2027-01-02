//! `LensShadingMap`: lens vignetting gains the GPU applies to a sensor mosaic
//! or camera-linear raster after highlight reconstruction.

use std::sync::Arc;

/// Lens vignetting correction of a sensor mosaic as linear gains per CFA
/// channel (red, green, blue, second Bayer green) on a fixed
/// [`Self::EDGE`]×[`Self::EDGE`] grid over the whole photo.
///
/// The gains are not baked into the mosaic. Highlight reconstruction applies
/// them to its output, so clip detection and the highlight model see the
/// recorded sensor values, and brightened corners are neither taken for
/// clipped samples nor limited to the 16-bit mosaic range.
///
/// Node `(i, j)` sits at normalized position `(i, j) / (EDGE - 1)` of the
/// photo's pixel-centre extent: pixel `x` of a `W`-pixel-wide photo is at
/// `x / (W - 1)`. Crops, proxies and tiles of the photo therefore share one
/// map; the GPU places each with its tile origin and full-image extent.
#[derive(Clone, Debug, PartialEq)]
pub struct LensShadingMap {
    /// Row-major from the top-left node.
    gains: Arc<[[f32; 4]]>,
    vignetting: LensVignetting,
}

/// What the edit's lens correction did to a photo's vignetting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LensVignetting {
    /// Nothing: the photo has at most the shading it was decoded with.
    #[default]
    Uncorrected,
    /// The user's own stops, which add to what a camera look gives the corners.
    Manual,
    /// A lens profile corrects all of it, in place of a camera look.
    Profile,
}

impl LensShadingMap {
    /// Nodes along each axis. Vignetting varies smoothly, so bilinear
    /// interpolation between nodes stays within about 0.02% of a 2-stop
    /// radial falloff.
    pub const EDGE: u32 = 129;

    /// Samples `gain` at every node, given the node's normalized position.
    /// Returns `None` unless every gain is finite and non-negative.
    pub fn from_fn(gain: impl Fn([f32; 2]) -> [f32; 4]) -> Option<Self> {
        let last = (Self::EDGE - 1) as f32;
        let gains: Arc<[[f32; 4]]> = (0..Self::EDGE)
            .flat_map(|row| (0..Self::EDGE).map(move |column| [column, row]))
            .map(|[column, row]| gain([column as f32 / last, row as f32 / last]))
            .collect();
        gains
            .iter()
            .flatten()
            .all(|value| value.is_finite() && *value >= 0.0)
            .then_some(Self {
                gains,
                vignetting: LensVignetting::Uncorrected,
            })
    }

    /// This lens correction, made as `vignetting` says, applied after
    /// `earlier`, the shading the photo already carries (a DNG's own GainMap):
    /// their gains multiply node by node.
    pub fn after(self, earlier: Option<&Self>, vignetting: LensVignetting) -> Self {
        let Some(earlier) = earlier else {
            return Self { vignetting, ..self };
        };
        let gains = self
            .gains
            .iter()
            .zip(earlier.gains.iter())
            .map(|(later, earlier)| {
                std::array::from_fn(|channel| later[channel] * earlier[channel])
            })
            .collect();
        Self { gains, vignetting }
    }

    /// The lens correction that is part of the gains.
    pub fn vignetting(&self) -> LensVignetting {
        self.vignetting
    }

    /// The node gains, row-major from the top-left node.
    pub fn gains(&self) -> &[[f32; 4]] {
        &self.gains
    }

    /// Bilinearly interpolated RGB shading gains `[R, 0.5*(G1 + G2), B]` at
    /// normalized image position `(u, v) in [0, 1]`, matching
    /// `highlights.wgsl::lens_shading_gains`.
    pub fn sample_rgb(&self, u: f32, v: f32) -> [f32; 3] {
        let edge = Self::EDGE as usize;
        let last = (edge - 1) as f32;
        let gx = u.clamp(0.0, 1.0) * last;
        let gy = v.clamp(0.0, 1.0) * last;
        let x0 = (gx.floor() as usize).min(edge - 2);
        let y0 = (gy.floor() as usize).min(edge - 2);
        let fx = (gx - x0 as f32).clamp(0.0, 1.0);
        let fy = (gy - y0 as f32).clamp(0.0, 1.0);
        let a = self.gains[y0 * edge + x0];
        let b = self.gains[y0 * edge + x0 + 1];
        let c = self.gains[(y0 + 1) * edge + x0];
        let d = self.gains[(y0 + 1) * edge + x0 + 1];
        let mix = |i: usize| {
            let top = a[i] * (1.0 - fx) + b[i] * fx;
            let bot = c[i] * (1.0 - fx) + d[i] * fx;
            top * (1.0 - fy) + bot * fy
        };
        [mix(0), 0.5 * (mix(1) + mix(3)), mix(2)]
    }
}
