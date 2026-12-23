//! The colour spaces 8- and 16-bit exports encode, and the transform that
//! encodes the pipeline's display-linear Rec.2020 (D65) into one of them.
//!
//! Every space is a matrix/TRC space defined by its primaries, white and curve.
//! The encoder derives its matrix from the same rounded colorants the embedded
//! ICC profile records ([`OutputColorSpace::pcs_colorants`]), so a
//! colour-managed reader decodes exactly what was encoded, up to the 16-bit
//! sample rounding.

use super::color_profile::{
    compress_display_brightness, compress_gamut_distances, display_linear_rec2020_to_linear_srgb,
    display_linear_rec2020_to_srgb, gamut_reach, rgb_fits_display,
};
use crate::color_math::{rec2020_to_linear_srgb, srgb_decode, srgb_encode};
use crate::matrix::{transform, Matrix3};
use std::sync::LazyLock;

/// The ICC profile connection space white (ICC.1, the PCS illuminant field),
/// D50 rounded to four decimals as every ICC profile records it.
pub const ICC_PCS_D50_XYZ: [f32; 3] = [0.9642, 1.0, 0.8249];

/// D50 PCS colorants of CalibRaw's linear Rec.2020 float profile, rounded
/// to the s15Fixed16 values in its XYZ tags. Shared by TIFF export and import.
pub fn linear_rec2020_icc_colorants() -> Matrix3 {
    [
        [0.673_424_1, 0.165_641_1, 0.125_128_6],
        [0.279_017_7, 0.675_340_2, 0.045_637_7],
        [-0.001_930_0, 0.029_978_4, 0.797_333],
    ]
    .map(|row| row.map(s15_fixed16))
}

/// An output colour space of 8- and 16-bit exports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputColorSpace {
    /// IEC 61966-2-1.
    #[default]
    Srgb,
    /// P3 primaries (SMPTE EG 432-1) with a D65 white and the sRGB curve.
    DisplayP3,
    /// Adobe RGB (1998): D65, pure gamma 563/256.
    AdobeRgb,
    /// ROMM RGB (ISO 22028-2) primaries and D50 white with a pure 1.8 gamma,
    /// as Adobe's ProPhoto RGB profile encodes it, without ROMM's linear toe
    /// below 1/512 (which falls between 8-bit codes 0 and 1).
    ProPhotoRgb,
    /// ITU-R BT.2020 primaries, D65, pure gamma 2.4 (the BT.1886 reference
    /// display without its black offset, as CSS Color 4 defines `rec2020`).
    Rec2020,
}

/// How linear output values are encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputTransfer {
    /// The IEC 61966-2-1 piecewise curve.
    Srgb,
    /// A pure power law, `encoded = linear^(1/γ)` with `γ = u8_fixed8 / 256`:
    /// the ICC u8Fixed8Number a single-entry `curv` tag stores, so the
    /// encoder and the profile use the same exponent exactly.
    Gamma { u8_fixed8: u16 },
}

impl OutputTransfer {
    /// Encodes a linear value, clamped to `[0, 1]`.
    fn encode(self, linear: f32) -> f32 {
        match self {
            Self::Srgb => srgb_encode(linear),
            Self::Gamma { u8_fixed8 } => linear.clamp(0.0, 1.0).powf(256.0 / f32::from(u8_fixed8)),
        }
    }
}

/// CIE 1931 xy chromaticities of a space's primaries and white.
struct Chromaticities {
    red: [f64; 2],
    green: [f64; 2],
    blue: [f64; 2],
    white: [f64; 2],
}

const D65_XY: [f64; 2] = [0.3127, 0.3290];

impl OutputColorSpace {
    pub const ALL: [Self; 5] = [
        Self::Srgb,
        Self::DisplayP3,
        Self::AdobeRgb,
        Self::ProPhotoRgb,
        Self::Rec2020,
    ];

    /// A stable name for settings files and the command line.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Srgb => "srgb",
            Self::DisplayP3 => "display-p3",
            Self::AdobeRgb => "adobe-rgb",
            Self::ProPhotoRgb => "prophoto-rgb",
            Self::Rec2020 => "rec2020",
        }
    }

    /// The space whose [`Self::id`] is `id`.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|space| space.id() == id)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Srgb => "sRGB",
            Self::DisplayP3 => "Display P3",
            Self::AdobeRgb => "Adobe RGB (1998)",
            Self::ProPhotoRgb => "ProPhoto RGB",
            Self::Rec2020 => "Rec. 2020",
        }
    }

    pub const fn transfer(self) -> OutputTransfer {
        match self {
            Self::Srgb | Self::DisplayP3 => OutputTransfer::Srgb,
            Self::AdobeRgb => OutputTransfer::Gamma { u8_fixed8: 563 },
            Self::ProPhotoRgb => OutputTransfer::Gamma { u8_fixed8: 461 },
            Self::Rec2020 => OutputTransfer::Gamma { u8_fixed8: 614 },
        }
    }

    /// The matrix from this space's linear RGB to the working space.
    pub(super) fn linear_to_rec2020(self) -> Option<Matrix3> {
        let space = self.chromaticities();
        rgb_to_rec2020([space.white, space.red, space.green, space.blue])
    }

    const fn chromaticities(self) -> Chromaticities {
        match self {
            Self::Srgb => Chromaticities {
                red: [0.64, 0.33],
                green: [0.30, 0.60],
                blue: [0.15, 0.06],
                white: D65_XY,
            },
            Self::DisplayP3 => Chromaticities {
                red: [0.680, 0.320],
                green: [0.265, 0.690],
                blue: [0.150, 0.060],
                white: D65_XY,
            },
            Self::AdobeRgb => Chromaticities {
                red: [0.64, 0.33],
                green: [0.21, 0.71],
                blue: [0.15, 0.06],
                white: D65_XY,
            },
            Self::ProPhotoRgb => Chromaticities {
                red: [0.7347, 0.2653],
                green: [0.1596, 0.8404],
                blue: [0.0366, 0.0001],
                white: [0.3457, 0.3585],
            },
            Self::Rec2020 => Chromaticities {
                red: [0.708, 0.292],
                green: [0.170, 0.797],
                blue: [0.131, 0.046],
                white: D65_XY,
            },
        }
    }

    /// The RGB-to-PCS matrix an ICC matrix/TRC profile records in its
    /// `rXYZ`, `gXYZ` and `bXYZ` tags (the columns): the primaries' XYZ,
    /// scaled so RGB white is the space's white at Y = 1, Bradford-adapted to
    /// [`ICC_PCS_D50_XYZ`] and rounded to s15Fixed16Number. Rounding is
    /// corrected on each row's largest entry so the columns sum exactly to the
    /// rounded PCS white the profile records: RGB white then decodes to the
    /// PCS white, neutral to every reader.
    pub fn pcs_colorants(self) -> Matrix3 {
        let space = self.chromaticities();
        let adapted = multiply64(
            self.adaptation64(),
            native_rgb_to_xyz(&space).unwrap_or(IDENTITY64),
        );
        let mut colorants = adapted.map(|row| row.map(|value| (value * 65_536.0).round() as i64));
        for (row, white) in colorants.iter_mut().zip(ICC_PCS_D50_XYZ) {
            let target = (f64::from(white) * 65_536.0).round() as i64;
            let residual = target - row.iter().sum::<i64>();
            if let Some(largest) = row.iter_mut().max_by_key(|value| value.abs()) {
                *largest += residual;
            }
        }
        colorants.map(|row| row.map(|value| value as f32 / 65_536.0))
    }

    /// The Bradford adaptation from the space's white to [`ICC_PCS_D50_XYZ`],
    /// row-major and rounded to s15Fixed16Number, for an ICC `chad` tag.
    pub fn pcs_adaptation(self) -> Matrix3 {
        self.adaptation64().map(|row| row.map(s15_fixed16))
    }

    fn adaptation64(self) -> [[f64; 3]; 3] {
        let white = xy_to_xyz(self.chromaticities().white);
        bradford64(white, ICC_PCS_D50_XYZ.map(f64::from))
    }
}

/// Encodes display-linear Rec.2020 (D65) for an 8- or 16-bit export in an
/// [`OutputColorSpace`].
///
/// Colours outside the space are compressed into it as the preview compresses
/// them into sRGB: brightness above its white at constant OKLab lightness and
/// hue, then out-of-gamut chroma by distance from the achromatic axis in the
/// space's own channels, reaching its boundary where Rec.2020's lies. Colours
/// inside it with room to spare are converted exactly. sRGB output is exactly
/// the preview's encoding.
#[derive(Clone, Copy, Debug)]
pub struct OutputTransform {
    space: OutputColorSpace,
    /// Linear sRGB to linear output RGB, through the PCS of both profiles.
    linear_srgb_to_output: Matrix3,
    /// How far Rec.2020 lies outside the space in each of its channels
    /// ([`gamut_reach`]).
    reach: [f32; 3],
    transfer: OutputTransfer,
    developed: bool,
}

impl OutputTransform {
    pub fn new(space: OutputColorSpace) -> Self {
        let srgb_to_pcs = OutputColorSpace::Srgb
            .pcs_colorants()
            .map(|row| row.map(f64::from));
        let output_to_pcs = space.pcs_colorants().map(|row| row.map(f64::from));
        // Colorants are invertible for every listed space: their primaries
        // are linearly independent chromaticities.
        let pcs_to_output = invert64(output_to_pcs).unwrap_or(IDENTITY64);
        let linear_srgb_to_output =
            multiply64(pcs_to_output, srgb_to_pcs).map(|row| row.map(|value| value as f32));
        Self {
            space,
            linear_srgb_to_output,
            reach: gamut_reach(|rgb| transform(linear_srgb_to_output, rec2020_to_linear_srgb(rgb))),
            transfer: space.transfer(),
            developed: false,
        }
    }

    /// Preserve the entire target cube when re-encoding a developed photo.
    pub fn with_display_tones(mut self, developed: bool) -> Self {
        self.developed = developed;
        self
    }

    pub fn color_space(&self) -> OutputColorSpace {
        self.space
    }

    /// Encoded output RGB in `[0, 1]` for display-linear Rec.2020 `rgb`.
    pub fn transform_rgb(&self, rgb: [f32; 3]) -> [f32; 3] {
        if self.space == OutputColorSpace::Srgb && !self.developed {
            return display_linear_rec2020_to_srgb(rgb);
        }
        self.transform_linear_output(rgb)
            .map(|value| self.transfer.encode(value))
    }

    /// 8-bit encoded output RGB for display-linear Rec.2020 `rgb`.
    ///
    /// For sRGB (`IEC 61966-2-1`), avoids per-sample `powf` via a bit-exact
    /// monotonic threshold table covering all `f32` values in `[0, 1]`.
    #[inline]
    pub fn transform_rgb_u8(&self, rgb: [f32; 3]) -> [u8; 3] {
        if self.space == OutputColorSpace::Srgb {
            let linear = if !self.developed {
                display_linear_rec2020_to_linear_srgb(rgb)
            } else {
                self.transform_linear_output(rgb)
            };
            return linear.map(srgb_linear_to_u8);
        }
        self.transform_rgb(rgb)
            .map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    fn transform_linear_output(&self, rgb: [f32; 3]) -> [f32; 3] {
        let srgb = rec2020_to_linear_srgb(rgb);
        let to_output = |value| {
            if self.space == OutputColorSpace::Srgb {
                value
            } else {
                transform(self.linear_srgb_to_output, value)
            }
        };
        let compress = || {
            let within_white =
                compress_display_brightness(srgb, |color| rgb_fits_display(to_output(color)));
            compress_gamut_distances(to_output(within_white), self.reach)
        };
        if self.developed {
            map_developed_rgb(to_output(srgb), compress)
        } else {
            compress()
        }
    }

    /// Encoded output RGB in `[0, 1]` for `srgb`, an sRGB-encoded colour in
    /// `[0, 1]`, converted exactly: a flat colour picked in sRGB, such as an
    /// export frame's, which every output space holds. Unlike
    /// [`Self::transform_rgb`] it is not compressed as light is, so sRGB
    /// output keeps the value picked.
    pub fn transform_srgb_color(&self, srgb: [f32; 3]) -> [f32; 3] {
        let srgb = srgb.map(|value| value.clamp(0.0, 1.0));
        if self.space == OutputColorSpace::Srgb {
            return srgb;
        }
        transform(self.linear_srgb_to_output, srgb.map(srgb_decode))
            .map(|value| self.transfer.encode(value))
    }
}

/// A developed pixel must not move each time it is opened and saved.
/// Fade in the existing mapping only *outside* the target cube, over the
/// same 10% span as the scene knees. Measure negative excursions relative
/// to the strongest channel so exposure alone does not change saturation.
/// Mirrors `compress_developed_srgb` in color.wgsl.
fn map_developed_rgb(rgb: [f32; 3], compress: impl FnOnce() -> [f32; 3]) -> [f32; 3] {
    let peak = rgb[0].max(rgb[1]).max(rgb[2]);
    let low = rgb[0].min(rgb[1]).min(rgb[2]);
    if peak <= 0.0 || (low >= 0.0 && peak <= 1.0) {
        return rgb;
    }
    let excess = (peak - 1.0).max(-low / peak);
    let mapped = compress();
    if excess >= 0.1 {
        return mapped;
    }
    let t = excess * 10.0;
    let weight = t * t * (3.0 - 2.0 * t);
    std::array::from_fn(|i| {
        let clipped = rgb[i].clamp(0.0, 1.0);
        clipped + weight * (mapped[i] - clipped)
    })
}

const IDENTITY64: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn s15_fixed16(value: f64) -> f32 {
    ((value * 65_536.0).round() / 65_536.0) as f32
}

fn xy_to_xyz([x, y]: [f64; 2]) -> [f64; 3] {
    [x / y, 1.0, (1.0 - x - y) / y]
}

/// Linear RGB with the supplied CIE xy chromaticities to the D65 working
/// space. Reject degenerate input instead of treating it as a valid gamut.
pub(super) fn rgb_to_rec2020([white, red, green, blue]: [[f64; 2]; 4]) -> Option<Matrix3> {
    let source = Chromaticities {
        white,
        red,
        green,
        blue,
    };
    let to_xyz = native_rgb_to_xyz(&source)?;
    let adaptation = bradford64(xy_to_xyz(white), xy_to_xyz(D65_XY));
    let from_xyz = invert64(native_rgb_to_xyz(
        &OutputColorSpace::Rec2020.chromaticities(),
    )?)?;
    let matrix = multiply64(from_xyz, multiply64(adaptation, to_xyz));
    invert64(matrix)?;
    let matrix = matrix.map(|row| row.map(|v| v as f32));
    matrix
        .iter()
        .flatten()
        .all(|v| v.is_finite())
        .then_some(matrix)
}

/// RGB to XYZ relative to the space's white (Y of white = 1).
fn native_rgb_to_xyz(space: &Chromaticities) -> Option<[[f64; 3]; 3]> {
    let [red, green, blue] = [space.red, space.green, space.blue].map(xy_to_xyz);
    let primaries = [
        [red[0], green[0], blue[0]],
        [red[1], green[1], blue[1]],
        [red[2], green[2], blue[2]],
    ];
    let white = xy_to_xyz(space.white);
    let scale = transform64(invert64(primaries)?, white);
    Some(primaries.map(|row| std::array::from_fn(|column| row[column] * scale[column])))
}

/// Linear Bradford adaptation from `source` to `target` white, in `f64`.
fn bradford64(source: [f64; 3], target: [f64; 3]) -> [[f64; 3]; 3] {
    const BRADFORD: [[f64; 3]; 3] = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    let inverse = invert64(BRADFORD).unwrap_or(IDENTITY64);
    let source_lms = transform64(BRADFORD, source);
    let target_lms = transform64(BRADFORD, target);
    let diagonal: [[f64; 3]; 3] = std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            if row == column {
                target_lms[row] / source_lms[row]
            } else {
                0.0
            }
        })
    });
    multiply64(inverse, multiply64(diagonal, BRADFORD))
}

fn multiply64(left: [[f64; 3]; 3], right: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (0..3).map(|k| left[row][k] * right[k][column]).sum())
    })
}

fn transform64(matrix: [[f64; 3]; 3], vector: [f64; 3]) -> [f64; 3] {
    matrix.map(|row| (0..3).map(|k| row[k] * vector[k]).sum())
}

/// Inverse by cofactors; `None` for a singular matrix.
fn invert64(m: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let cofactor =
        |r0: usize, r1: usize, c0: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    let adjugate = [
        [
            cofactor(1, 2, 1, 2),
            -cofactor(0, 2, 1, 2),
            cofactor(0, 1, 1, 2),
        ],
        [
            -cofactor(1, 2, 0, 2),
            cofactor(0, 2, 0, 2),
            -cofactor(0, 1, 0, 2),
        ],
        [
            cofactor(1, 2, 0, 1),
            -cofactor(0, 2, 0, 1),
            cofactor(0, 1, 0, 1),
        ],
    ];
    let determinant =
        m[0][0] * adjugate[0][0] + m[0][1] * adjugate[1][0] + m[0][2] * adjugate[2][0];
    (determinant.abs() > 1e-12).then(|| adjugate.map(|row| row.map(|value| value / determinant)))
}

struct Srgb8Table {
    base: [u8; 4096],
    threshold: [f32; 256],
}

/// Exact 8-bit sRGB encoding of `linear` in `[0, 1]`, bit-identical to
/// `(srgb_encode(linear).clamp(0.0, 1.0) * 255.0).round() as u8` without
/// per-sample `powf`.
///
/// The steepest slope of `255 * srgb_encode(x)` on `[0, 1]` is `255 * 12.92`
/// near 0, so over a bucket of width `1 / 4096` the encoded value rises by at
/// most `0.804 < 1.0`. Every bucket therefore spans at most one integer
/// transition, resolved by comparing `linear` against the exact `f32` threshold
/// for `base -> base + 1`.
#[inline]
fn srgb_linear_to_u8(linear: f32) -> u8 {
    static TABLE: LazyLock<Srgb8Table> = LazyLock::new(|| {
        let exact = |x: f32| (srgb_encode(x).clamp(0.0, 1.0) * 255.0).round() as u8;
        let base = std::array::from_fn(|i| exact(i as f32 / 4096.0));
        let mut threshold = [f32::INFINITY; 256];
        for (code, slot) in threshold.iter_mut().enumerate().take(255) {
            let target = (code + 1) as u8;
            let mut lo = 0.0f32.to_bits();
            let mut hi = 1.0f32.to_bits();
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if exact(f32::from_bits(mid)) >= target {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            *slot = f32::from_bits(lo);
        }
        Srgb8Table { base, threshold }
    });
    if linear.is_nan() || linear <= 0.0 {
        return 0;
    }
    if linear >= 1.0 {
        return 255;
    }
    let table = &*TABLE;
    // Multiplying a normal f32 by 4096.0 (2^12) is exact, so `index / 4096 <= linear`.
    let index = ((linear * 4096.0) as usize).min(4095);
    let base = table.base[index];
    base + u8::from(linear >= table.threshold[usize::from(base)])
}
