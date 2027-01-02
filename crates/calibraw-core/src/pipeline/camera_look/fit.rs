//! Fitting a [`CameraLook`] to a photo's embedded preview.
//!
//! The fit compares the camera's preview with the canonical render of the
//! photo (`ExposureParams::source_reference`, as-shot white balance), never
//! the current edit. Both are reduced to a working size of at most
//! [`WORKING_EDGE`] pixels, blurred, and the preview is aligned to the
//! render by a search over scale and offset on luminance ranks, so a
//! different crop or aspect is tolerated and tone differences do not steer
//! the alignment. Pixels clipped to white in either image, near black in the
//! preview or on strong edges, where a residual misalignment would dominate,
//! are left out. A quarter of the remaining pixels, in a block pattern, are
//! held out and score the fit; the rest train it with a Cauchy-weighted
//! (robust) loss.
//!
//! Bright coloured light, such as LEDs, clips one or two channels of the
//! preview and can fill most of a photo. Its other channels are compared as
//! any pixel's; a clipped one only says that the camera's value was at least
//! that high, so it counts only while the look stays below it. This is least
//! squares over the uncensored observations and "only the censored ones
//! falling above the estimated regression line" (J. Friedman and W. Stuetzle,
//! in Miller and Halpern, "Regression with censored data", Biometrika 69,
//! 1982, section 2.6), solved by repeated least squares ([`completed_targets`]).
//!
//! Many cameras brighten the corners of their JPEG to undo the lens's
//! vignetting, which the RAW keeps. No map from colour to colour can follow
//! that: a skin tone at the centre and a shirt at the edge need different
//! corrections, and a fit that is not told bends the matrix until it separates
//! them by what little their colours differ. The corner exposure is therefore
//! found first ([`search_corners`]) and every later stage is fitted on top of
//! it. One that agrees only a little better is kept only if the finished look
//! is clearly better with it. The look renders it, unless a lens profile
//! already corrects the vignetting; then it only accounts for what the
//! profile's correction and the camera's differ by.
//!
//! The stages are fitted in order: the exposure offset matching the median
//! luminance (each candidate is rendered again), the tone curve and matrix
//! alternately, then the residual grid on what they leave. The guard keeps
//! the residual only if it improves the held-out CIEDE2000 enough and the
//! baked table has no folds, falls back to the curve and matrix under the
//! same test against the canonical render, and otherwise fits no look.
//! The fit repeats with a bounded camera-space correction estimated from
//! training pixels. Both candidates compete on the same held-out pixels.
//!
//! One curve and matrix cannot suit every colour, and least squares lets the
//! colours that fill the frame decide: a blue curtain can cost the red that
//! skin needs while the average error still falls. The guard therefore also
//! refuses a look that moves any group of colours clearly further from the
//! preview ([`super::colour_groups`]) or exaggerates the fine differences
//! within it ([`super::colour_contrast`]). Only then the fit is tried again in
//! other ways ([`FitApproach`]), so a photo whose first fit keeps its colours
//! is not affected.
//!
//! Neither the errors nor the guard see colours the photo lacks. The matrix is
//! therefore also held to keep greys neutral: by a small weight where the photo
//! shows greys that can disagree ([`NEUTRAL_SHARE`]), and exactly where it shows
//! too few ([`Neutrals`]). Without it, a fit to coloured light alone turns the
//! few pale highlights among it yellow or orange.
//!
//! A colour render is never fitted to an effectively greyscale preview (such
//! as a camera's B/W creative style): the preview has no colour to train a
//! colour look, and a look fitted to it only partly desaturates and tints
//! the photo. Such a preview leaves the photo without a look, in its
//! natural colour. A monochrome sensor's render is greyscale too, and keeps
//! the exposure and curve fit. Toned B/W styles (sepia) carry colour and are
//! still fitted.

use super::bake::BakeCheck;
use super::colour_contrast::{ColourContrast, ContrastReference};
use super::colour_groups::{has_neutrals, worst_colour_group, ColourGroupChange, ComparedColour};
use super::delta_e::{ciede2000, linear_srgb_to_lab};
use super::image::{
    align, blur, decode_linear, luminance_ranks, rank_correlation, resample_area, sample_bilinear,
    trim_preview_borders, RgbPlane,
};
use super::solve::{median, SymmetricMatrix};
use super::{
    trilinear_corners, CameraBalance, CameraLook, LookCurve, ResidualGrid, SceneOffsets,
    LOOK_CURVE_KNOTS, MAX_CORNER_EV, MAX_LOOK_EXPOSURE_EV, RESIDUAL_GRID_POINTS,
    RESIDUAL_GRID_SIZE,
};
use crate::color_math::{srgb_decode_signed, srgb_encode, srgb_encode_signed};
use crate::luts::CubeLut;
use crate::matrix::{self, Matrix3, IDENTITY3};
use crate::pipeline::{LensVignetting, RawThumbnail};
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

pub use super::image::FitAlignment;

/// Previews with a shorter long edge are too coarse to fit.
pub const MIN_PREVIEW_EDGE: u32 = 320;
/// The long edge of the images the fit compares, in pixels.
const WORKING_EDGE: usize = 256;
/// Blur applied to both working images, in working pixels.
const BLUR_SIGMA: f32 = 1.0;
/// Alignments whose rank correlation is lower do not show the same picture.
const MIN_ALIGNMENT_CORRELATION: f32 = 0.95;
/// Encoded values at or above this are treated as clipped: a channel by
/// itself, and the pixel to white when all three are.
const CLIP_HIGH: f32 = 0.97;
/// Preview pixels whose brightest channel is below this are near black.
const CLIP_LOW: f32 = 0.02;
/// Encoded luminance change per working pixel above which a pixel lies on a
/// strong edge. Half a pixel of misalignment there shifts a colour by about
/// one CIEDE2000 unit.
const EDGE_GRADIENT: f32 = 0.02;
/// The fit keeps at least this share of the aligned pixels, the flattest
/// ones, however strong the edges.
const MIN_FLAT_SHARE: f32 = 0.3;
/// Side of the blocks that alternate between training and held out, in
/// working pixels.
const HOLDOUT_BLOCK: usize = 16;
/// Fewer training samples than this cannot fit a look.
const MIN_TRAINING_SAMPLES: usize = 1500;
/// CIEDE2000 at which a sample's robust weight halves.
const ROBUST_SCALE: f32 = 5.0;
/// Median luminance difference, in EV, at which the exposure search stops.
const EXPOSURE_TOLERANCE: f32 = 0.03;
/// Renders the exposure search may make after the canonical one.
const EXPOSURE_RENDERS: usize = 3;
/// Corner exposures the search renders lie this far apart, in EV, before the
/// last one refines them.
const CORNER_STEP: f32 = 0.5;
/// A corner exposure that removes at least this share of the brightness
/// disagreement is taken as the camera's; a smaller one must also earn its
/// place in the finished look. Of 13 Demo and TestFiles photos with one
/// (2027-01), 8 lie at 0.60 to 0.95 and 5 at 0.18 to 0.33, and two of those 5
/// fit no better with it.
const CLEAR_CORNER_SHARE: f32 = 0.5;
/// Rounds of the curve and matrix alternation.
const CURVE_MATRIX_ROUNDS: usize = 4;
/// Rounds of the residual grid fit.
const RESIDUAL_ROUNDS: usize = 2;
/// Weight of the curve's second differences, per unit of training weight.
const CURVE_SMOOTHNESS: f64 = 0.02;
/// Pull of the curve knots towards the identity, per unit of training
/// weight; it only decides knots no sample reaches.
const CURVE_IDENTITY_PULL: f64 = 1e-4;
/// Pull of the matrix towards the identity, relative to the mean diagonal
/// of its normal equations.
const MATRIX_IDENTITY_PULL: f64 = 1e-3;
/// Encoded greys the matrix is held to keep neutral, as the render shows them.
const NEUTRAL_ANCHORS: [f32; 3] = [0.25, 0.5, 0.75];
/// Weight of [`NEUTRAL_ANCHORS`] together, as a share of the training weight.
/// Greys the photo does hold outweigh it, so a camera's own tint is still
/// matched. From 0.02 to 0.1 the errors differ little (2026-12).
const NEUTRAL_SHARE: f64 = 0.05;
/// Weight of the residual grid's Laplacian, per unit of training weight.
const RESIDUAL_SMOOTHNESS: f64 = 0.01;
/// Pull of the residual towards zero, per unit of training weight.
const RESIDUAL_ZERO_PULL: f64 = 1e-4;
/// Training weight near a lattice point, as a share of the total, at which
/// its residual is kept at half strength. Points with less support fade to
/// the curve and matrix alone.
const RESIDUAL_HALF_SUPPORT: f64 = 1e-3;
/// Side of the CIELAB a*, b* cells whose training samples count as one
/// colour in [`FitApproach::ByColour`].
const COLOUR_CELL: f32 = 8.0;
/// A colour's total weight in [`FitApproach::ByColour`] grows with its area
/// to the power of one minus this. Measured on 254 Demo and TestFiles photos
/// (2026-12): 0.35 to 0.65 differ little.
const COLOUR_BALANCE: f32 = 0.5;
/// Colours rarer than this share of the training samples are weighted as if
/// they had it, so single odd pixels gain no influence.
const MIN_COLOUR_SHARE: f32 = 0.002;

/// Mean held-out CIEDE2000 improvement over the canonical render a look
/// must reach, absolute and as a share of the canonical render's mean.
/// Measured on the Demo photos (2026-11): 67 of 74 reach it; below it a
/// look's change is too small to see.
const MIN_LOOK_GAIN: f32 = 0.5;
const MIN_LOOK_GAIN_SHARE: f32 = 0.25;
/// Mean held-out CIEDE2000 improvement over the curve and matrix the
/// residual grid must reach, absolute and as a share of their mean. About
/// one Demo photo in seven keeps its residual.
const MIN_RESIDUAL_GAIN: f32 = 0.2;
const MIN_RESIDUAL_GAIN_SHARE: f32 = 0.15;
/// How much the residual grid may raise the held-out 90th percentile over
/// the curve and matrix.
const MAX_RESIDUAL_P90_RISE: f32 = 0.05;

#[derive(Debug)]
pub enum CameraLookFitError {
    /// The preview's long edge is below [`MIN_PREVIEW_EDGE`].
    PreviewTooSmall { edge: u32 },
    /// The preview is effectively greyscale, so it carries no colour for a
    /// colour photo's look.
    AchromaticPreview,
    /// A render the fit asked for failed.
    Render(anyhow::Error),
    /// No scale and offset overlays the preview on the render, or the best
    /// one does not show the same picture.
    Alignment { correlation: Option<f32> },
    /// Too few pixels survived clipping and edge removal.
    TooFewSamples { samples: usize },
    /// The normal equations of a stage could not be solved.
    Solve,
}

impl fmt::Display for CameraLookFitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PreviewTooSmall { edge } => write!(
                formatter,
                "the embedded preview is {edge} pixels; at least {MIN_PREVIEW_EDGE} are needed"
            ),
            Self::AchromaticPreview => formatter.write_str(
                "the embedded preview is black and white, so a colour look cannot be matched to it",
            ),
            Self::Render(error) => write!(formatter, "the photo could not be rendered: {error:#}"),
            Self::Alignment {
                correlation: Some(correlation),
            } => write!(
                formatter,
                "the embedded preview does not match the photo (correlation {correlation:.3})"
            ),
            Self::Alignment { correlation: None } => {
                formatter.write_str("the embedded preview does not overlap the photo")
            }
            Self::TooFewSamples { samples } => write!(
                formatter,
                "only {samples} pixels of the preview can be compared; at least {MIN_TRAINING_SAMPLES} are needed"
            ),
            Self::Solve => formatter.write_str("the camera look could not be solved"),
        }
    }
}

impl std::error::Error for CameraLookFitError {}

/// A stage of the model, in the order the fit adds them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitStage {
    /// The canonical render without a look.
    Canonical,
    /// With the exposure offset, the corner exposure and any camera-space
    /// correction.
    Exposure,
    /// With the exposure offset and the tone curve.
    Curve,
    /// With the exposure offset, curve and matrix.
    Matrix,
    /// With the residual grid as well.
    Residual,
    /// Curve and matrix baked into the LUT that renders them.
    BakedMatrix,
    /// Curve, matrix and residual baked into the LUT that renders them.
    BakedResidual,
}

impl FitStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Canonical => "canonical",
            Self::Exposure => "+exp/WB",
            Self::Curve => "+curve",
            Self::Matrix => "+matrix",
            Self::Residual => "+residual",
            Self::BakedMatrix => "baked c+m",
            Self::BakedResidual => "baked full",
        }
    }
}

/// Held-out CIEDE2000 of one stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageScore {
    pub stage: FitStage,
    pub mean: f32,
    pub p90: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitVerdict {
    /// Curve, matrix and residual.
    Full,
    /// The residual was rejected; curve and matrix only.
    CurveAndMatrix,
    /// No look improves the match enough.
    Rejected,
}

/// How a look is fitted. The next one is tried only when the guard refused
/// a look for what it does to a group of colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitApproach {
    /// Every pixel counts the same, so colours count by their area.
    ByArea,
    /// Pixels of common colours count less.
    ByColour,
    /// Only the exposure, the balance and the tone curve, without a matrix or
    /// residual that could trade one colour for another.
    CurveOnly,
}

impl FitApproach {
    /// Every approach, in the order they are tried.
    const ALL: [Self; 3] = [Self::ByArea, Self::ByColour, Self::CurveOnly];

    pub fn label(self) -> &'static str {
        match self {
            Self::ByArea => "area",
            Self::ByColour => "colour",
            Self::CurveOnly => "curve",
        }
    }
}

/// The outcome of [`fit_camera_look`].
#[derive(Clone, Debug)]
pub struct CameraLookFit {
    /// The look the guard accepted; `None` when [`Self::verdict`] is
    /// [`FitVerdict::Rejected`].
    pub look: Option<CameraLook>,
    pub verdict: FitVerdict,
    /// The approach that led to the verdict.
    pub approach: FitApproach,
    /// The group of colours served worst by the accepted look, or by the
    /// curve and matrix on rejection. `None` when no group is large enough
    /// to judge, and for a greyscale render.
    pub worst_colour: Option<ColourGroupChange>,
    /// The same for the group of colours whose contrast the look raises most.
    pub worst_contrast: Option<ColourContrast>,
    /// The guard rejected the fit only because of `worst_colour` or
    /// `worst_contrast`.
    spoils_colour: bool,
    pub alignment: FitAlignment,
    /// Every stage's held-out score, also of stages the guard rejected.
    pub scores: Vec<StageScore>,
    pub training_samples: usize,
    pub held_out_samples: usize,
    /// The bake of the curve and matrix, and of the full model.
    pub curve_matrix_bake: BakeCheck,
    pub full_bake: BakeCheck,
    /// Held-out error of the look that actually renders, or the canonical render on rejection.
    pub selected: StageScore,
    /// The full model, whatever the verdict, for diagnostics.
    pub full_look: CameraLook,
}

impl CameraLookFit {
    pub fn score(&self, stage: FitStage) -> Option<StageScore> {
        self.scores
            .iter()
            .copied()
            .find(|score| score.stage == stage)
    }
}

/// Fits the camera's look from its embedded `preview`. For each trial
/// `render` applies scene offsets to the canonical edit, exactly as for a
/// saved look. It returns an sRGB-encoded RGBA8 image of the whole photo,
/// oriented as the preview, at about the preview's size.
///
/// `vignetting` is what the edit's lens correction did to the photo
/// (`LoadedRaw::lens_vignetting`), which the render contains. The camera may
/// have corrected more or less than that, and the fit accounts for the
/// difference. The look adds what manual stops lack, but leaves the corners to
/// a lens profile, and never darkens them; the scores then exclude the
/// difference that remains.
pub fn fit_camera_look(
    preview: &RawThumbnail,
    vignetting: LensVignetting,
    mut render: impl FnMut(SceneOffsets) -> anyhow::Result<RawThumbnail>,
) -> Result<CameraLookFit, CameraLookFitError> {
    let edge = preview.width.max(preview.height);
    if edge < MIN_PREVIEW_EDGE {
        return Err(CameraLookFitError::PreviewTooSmall { edge });
    }
    let canonical = render(SceneOffsets::NONE).map_err(CameraLookFitError::Render)?;
    // A B/W preview of a colour photo (see the module doc). A photo whose
    // chroma cannot be told goes on to the fit, which rejects it if needed.
    if image_chroma(preview) == Some(Chroma::Grey)
        && image_chroma(&canonical) == Some(Chroma::Colour)
    {
        return Err(CameraLookFitError::AchromaticPreview);
    }
    let preview = &trim_preview_borders(
        preview,
        canonical.width as f32 / canonical.height.max(1) as f32,
    );
    let frame = WorkingFrame::new(&canonical, preview);
    let canonical_plane = frame.render_plane(&canonical);
    let preview_plane = frame.preview_plane(preview);
    let mut render_plane = |scene| {
        render(scene)
            .map(|image| frame.render_plane(&image))
            .map_err(CameraLookFitError::Render)
    };
    let align_preview = |render: &RgbPlane| {
        align(render, &preview_plane).ok_or(CameraLookFitError::Alignment { correlation: None })
    };
    let alignment = align_preview(&canonical_plane)?;
    let corners = search_corners(
        &canonical_plane,
        &preview_plane,
        &alignment,
        vignetting != LensVignetting::Uncorrected,
        &mut render_plane,
    )?;
    let mut fit = |corner_ev, plane, alignment| {
        let planes = [&canonical_plane, plane, &preview_plane];
        fit_at_corners(corner_ev, planes, alignment, vignetting, &mut render_plane)
    };
    let Some(corners) = corners else {
        return fit(0.0, &canonical_plane, alignment);
    };
    // Dark corners pull the alignment too.
    let brightened = align_preview(&corners.plane)
        .and_then(|alignment| fit(corners.ev, &corners.plane, alignment));
    if corners.share >= CLEAR_CORNER_SHARE {
        return brightened;
    }
    let unchanged = fit(0.0, &canonical_plane, alignment)?;
    Ok(match brightened {
        Ok(brightened) if clearly_improves(&unchanged, &brightened) => brightened,
        _ => unchanged,
    })
}

/// Fits the look with the corners at `corner_ev`. The planes are the canonical
/// render, the same with these corners, and the preview, which `alignment`
/// lays over the second.
fn fit_at_corners(
    corner_ev: f32,
    [canonical_plane, corner_plane, preview_plane]: [&RgbPlane; 3],
    alignment: FitAlignment,
    vignetting: LensVignetting,
    render_plane: &mut impl FnMut(SceneOffsets) -> Result<RgbPlane, CameraLookFitError>,
) -> Result<CameraLookFit, CameraLookFitError> {
    if alignment.correlation < MIN_ALIGNMENT_CORRELATION {
        return Err(CameraLookFitError::Alignment {
            correlation: Some(alignment.correlation),
        });
    }
    let aligned = AlignedPreview::new(corner_plane, preview_plane, &alignment);

    let (exposure_ev, best) = search_exposure(&aligned, corner_plane, &mut |exposure_ev| {
        render_plane(SceneOffsets {
            exposure_ev,
            corner_ev,
            ..SceneOffsets::NONE
        })
    })?;
    let exposed_plane = best.as_ref().unwrap_or(corner_plane);

    // What the photo looks like without the look: with its own corners, unless
    // the look leaves them as they are.
    let leaves_corners = vignetting == LensVignetting::Profile || corner_ev < 0.0;
    let (look_corner_ev, unmatched_plane) = if leaves_corners {
        (0.0, corner_plane)
    } else {
        (corner_ev, canonical_plane)
    };
    let scene = SceneOffsets {
        exposure_ev,
        corner_ev: look_corner_ev,
        ..SceneOffsets::NONE
    };
    let samples = aligned.samples(unmatched_plane, exposed_plane);
    if samples.training.len() < MIN_TRAINING_SAMPLES {
        return Err(CameraLookFitError::TooFewSamples {
            samples: samples.training.len(),
        });
    }

    if samples.is_achromatic() {
        return fit_model(FitApproach::ByArea, scene, alignment, &samples);
    }
    let mut probe = |balance| {
        render_plane(SceneOffsets {
            exposure_ev,
            corner_ev,
            balance,
        })
    };
    let balanced = match estimate_balance(&samples.training, &mut probe)? {
        Some(balance) => Some((balance, samples.with_render(&probe(balance)?))),
        None => None,
    };

    let [first, others @ ..] = FitApproach::ALL;
    let fit = |approach| fit_approach(approach, scene, alignment, &samples, balanced.as_ref());
    let mut result = fit(first)?;
    if !result.spoils_colour {
        return Ok(result);
    }
    for approach in others {
        log::debug!(
            "camera match by {} refused: {:?}, {:?}",
            result.approach.label(),
            result.worst_colour,
            result.worst_contrast
        );
        // One that cannot be solved leaves the photo as rejected as it was.
        if let Ok(next) = fit(approach) {
            result = next;
        }
        if result.look.is_some() {
            break;
        }
    }
    Ok(result)
}

/// The better of the fits with the as-shot white balance and with the
/// correction `balanced` holds.
fn fit_approach(
    approach: FitApproach,
    scene: SceneOffsets,
    alignment: FitAlignment,
    samples: &SampleSet,
    balanced: Option<&(CameraBalance, SampleSet)>,
) -> Result<CameraLookFit, CameraLookFitError> {
    let mut baseline = fit_model(approach, scene, alignment, samples)?;
    let Some((balance, balanced)) = balanced else {
        return Ok(baseline);
    };
    let scene = SceneOffsets {
        balance: *balance,
        ..scene
    };
    let Ok(candidate) = fit_model(approach, scene, alignment, balanced) else {
        return Ok(baseline);
    };
    if !clearly_improves(&baseline, &candidate) {
        baseline.spoils_colour |= baseline.look.is_none() && candidate.spoils_colour;
        return Ok(baseline);
    }
    Ok(candidate)
}

/// Whether `candidate`, which corrects more than `baseline`, earns it: it must
/// clearly reduce at least one error measure of the selected look and raise
/// neither, so near-ties keep the simpler look.
fn clearly_improves(baseline: &CameraLookFit, candidate: &CameraLookFit) -> bool {
    let mean_gain = baseline.selected.mean - candidate.selected.mean;
    let p90_gain = baseline.selected.p90 - candidate.selected.p90;
    mean_gain > 0.0 && p90_gain >= 0.0 && (mean_gain >= 0.05 || p90_gain >= 0.10)
}

/// How the matrix is held to keep greys neutral.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Neutrals {
    /// By [`NEUTRAL_ANCHORS`], which the greys the photo shows outweigh.
    Favoured,
    /// Exactly, for a photo with too few greys to tell what its camera does to
    /// them, such as one lit by coloured LEDs: the white-point preserving least
    /// squares of G. D. Finlayson and M. S. Drew, "Constrained least-squares
    /// regression in color spaces", J. Electronic Imaging 6(4), 1997.
    Kept,
}

/// A finite difference of each channel through the actual render gives
/// the local change of Lab a* and b* per probe. Solve for a global cast on
/// training pixels only. Favour neutrals and downweight colour outliers.
fn estimate_balance(
    training: &[Sample],
    probe: &mut impl FnMut(CameraBalance) -> Result<RgbPlane, CameraLookFitError>,
) -> Result<Option<CameraBalance>, CameraLookFitError> {
    const STEP: f32 = 0.125;
    let red = probe(CameraBalance([STEP, 0.0]))?;
    let blue = probe(CameraBalance([0.0, STEP]))?;
    let mut normal = SymmetricMatrix::zeros(2);
    let mut rhs = [0.0; 2];
    // A pixel with a clipped channel shows no cast that can be trusted.
    for sample in training.iter().filter(|sample| !sample.is_clipped()) {
        let lab = linear_srgb_to_lab(sample.render.map(srgb_decode_signed));
        let target = sample.preview_lab;
        let chroma = target[1].hypot(target[2]);
        let error = (target[1] - lab[1]).hypot(target[2] - lab[2]);
        let weight = 1.0 / (1.0 + (chroma / 20.0).powi(2) + (error / 10.0).powi(2));
        let probes = [&red, &blue].map(|plane| linear_srgb_to_lab(plane.pixels[sample.index]));
        for channel in 1..=2 {
            let gradient = probes.map(|p| f64::from(p[channel] - lab[channel]));
            for i in 0..2 {
                let w = f64::from(weight) * gradient[i];
                rhs[i] += w * f64::from(target[channel] - lab[channel]);
                for (j, value) in gradient.iter().enumerate() {
                    normal.add(i, j, w * value);
                }
            }
        }
    }
    if normal.solve(&mut rhs, 1).is_none() {
        return Ok(None);
    }
    let ev = rhs.map(|v| (v as f32 * STEP).clamp(-CameraBalance::MAX_EV, CameraBalance::MAX_EV));
    Ok(CameraBalance::try_from(ev)
        .ok()
        .filter(|_| ev.iter().any(|v| v.abs() >= 0.02)))
}

/// The same model and acceptance tests apply to either white balance.
fn fit_model(
    approach: FitApproach,
    scene: SceneOffsets,
    alignment: FitAlignment,
    samples: &SampleSet,
) -> Result<CameraLookFit, CameraLookFitError> {
    let SampleSet {
        training, held_out, ..
    } = samples;
    let neutrals = samples.neutrals();
    // A grey render (a monochrome sensor's) shows only the neutral axis: the
    // matrix and the residual grid would be fitted to colours the photo never
    // has, and would bend toning added later. Only the exposure and the
    // per-channel curves, which can still follow a toned preview, are fitted.
    let achromatic = samples.is_achromatic();
    let curve_alone = achromatic || approach == FitApproach::CurveOnly;
    let shares = match approach {
        FitApproach::ByColour => colour_shares(training),
        FitApproach::ByArea | FitApproach::CurveOnly => vec![1.0; training.len()],
    };
    let mut weights = shares.clone();
    let identity = CameraLook::new(scene, LookCurve::identity(), IDENTITY3, None);
    let mut targets = completed_targets(training, &identity);
    let mut curve_only = None;
    let mut curve_matrix = identity.clone();
    for round in 0..CURVE_MATRIX_ROUNDS {
        let curve = fit_curve(training, &targets, &weights, &curve_matrix.matrix)?;
        if round == 0 {
            curve_only = Some(CameraLook::new(scene, curve.clone(), IDENTITY3, None));
        }
        let with_curve = CameraLook::new(scene, curve, curve_matrix.matrix, None);
        let matrix = if curve_alone {
            IDENTITY3
        } else {
            fit_matrix(training, &targets, &weights, &with_curve.curve, neutrals)?
        };
        curve_matrix = CameraLook::new(scene, with_curve.curve, matrix, None);
        weights = robust_weights(training, &shares, |sample| {
            curve_matrix.map_display(sample.render)
        });
        targets = completed_targets(training, &curve_matrix);
    }
    let curve_only = curve_only.unwrap_or_else(|| identity.clone());

    let mut full = curve_matrix.clone();
    for _ in 0..if curve_alone { 0 } else { RESIDUAL_ROUNDS } {
        let grid = fit_residual(training, &targets, &weights, &curve_matrix)?;
        full = CameraLook::new(
            scene,
            curve_matrix.curve.clone(),
            curve_matrix.matrix,
            Some(grid),
        );
        weights = robust_weights(training, &shares, |sample| full.map_display(sample.render));
        targets = completed_targets(training, &full);
    }

    let curve_matrix_lut = curve_matrix.bake();
    let full_lut = full.bake();
    let curve_matrix_bake = curve_matrix.check_folds();
    let full_bake = full.check_folds();

    let scores = vec![
        score(FitStage::Canonical, held_out, |sample| sample.canonical),
        score(FitStage::Exposure, held_out, |sample| sample.render),
        score(FitStage::Curve, held_out, |sample| {
            curve_only.map_display(sample.render)
        }),
        score(FitStage::Matrix, held_out, |sample| {
            curve_matrix.map_display(sample.render)
        }),
        score(FitStage::Residual, held_out, |sample| {
            full.map_display(sample.render)
        }),
        score(FitStage::BakedMatrix, held_out, |sample| {
            curve_matrix_lut.sample_tetrahedral(sample.render)
        }),
        score(FitStage::BakedResidual, held_out, |sample| {
            full_lut.sample_tetrahedral(sample.render)
        }),
    ];
    let stage = |stage| {
        scores
            .iter()
            .copied()
            .find(|score| score.stage == stage)
            .unwrap_or(StageScore {
                stage,
                mean: f32::INFINITY,
                p90: f32::INFINITY,
            })
    };
    let canonical = stage(FitStage::Canonical);
    let baked_curve_matrix = stage(FitStage::BakedMatrix);
    let baked_full = stage(FitStage::BakedResidual);
    // A look must clearly improve the match and never worsen its worst part.
    let improves = |look: StageScore| {
        let gain = canonical.mean - look.mean;
        gain >= MIN_LOOK_GAIN
            && gain >= MIN_LOOK_GAIN_SHARE * canonical.mean
            && look.p90 <= canonical.p90
    };
    // The render's own hue is undefined when it is grey, and the curve cannot
    // turn it.
    let worst_colour = |lut: &CubeLut| {
        (!achromatic)
            .then(|| samples.worst_colour(|sample| lut.sample_tetrahedral(sample.render)))
            .flatten()
    };
    let curve_matrix_colour = worst_colour(&curve_matrix_lut);
    let full_colour = worst_colour(&full_lut);
    let worst_contrast = |lut: &CubeLut| {
        (!achromatic)
            .then(|| samples.worst_contrast(|render| lut.sample_tetrahedral(render)))
            .flatten()
    };
    let curve_matrix_contrast = worst_contrast(&curve_matrix_lut);
    let full_contrast = worst_contrast(&full_lut);
    let keeps_colours = |colour: Option<ColourGroupChange>, contrast: Option<ColourContrast>| {
        colour.is_none_or(|colour| colour.is_acceptable())
            && contrast.is_none_or(|contrast| contrast.is_acceptable())
    };

    let curve_matrix_fits = improves(baked_curve_matrix) && !curve_matrix_bake.has_folds();
    let residual_gain = baked_curve_matrix.mean - baked_full.mean;
    let full_fits = improves(baked_full)
        && residual_gain >= MIN_RESIDUAL_GAIN
        && residual_gain >= MIN_RESIDUAL_GAIN_SHARE * baked_curve_matrix.mean
        && baked_full.p90 <= baked_curve_matrix.p90 + MAX_RESIDUAL_P90_RISE
        && !full_bake.has_folds();
    let (verdict, look) = if full_fits && keeps_colours(full_colour, full_contrast) {
        (FitVerdict::Full, Some(full.clone()))
    } else if curve_matrix_fits && keeps_colours(curve_matrix_colour, curve_matrix_contrast) {
        (FitVerdict::CurveAndMatrix, Some(curve_matrix))
    } else {
        (FitVerdict::Rejected, None)
    };
    let selected = match verdict {
        FitVerdict::Full => baked_full,
        FitVerdict::CurveAndMatrix => baked_curve_matrix,
        FitVerdict::Rejected => canonical,
    };
    let (worst_colour, worst_contrast) = match verdict {
        FitVerdict::Full => (full_colour, full_contrast),
        FitVerdict::CurveAndMatrix | FitVerdict::Rejected => {
            (curve_matrix_colour, curve_matrix_contrast)
        }
    };
    Ok(CameraLookFit {
        selected,
        spoils_colour: look.is_none() && (full_fits || curve_matrix_fits),
        look,
        verdict,
        approach,
        worst_colour,
        worst_contrast,
        alignment,
        scores,
        training_samples: training.len(),
        held_out_samples: held_out.len(),
        curve_matrix_bake,
        full_bake,
        full_look: full,
    })
}

/// The working sizes of the render and the preview. The preview is scaled
/// so that, where the two have different aspects, it spans the render
/// along the axis it covers fully, as a camera crops a wider or taller
/// preview from the sensor's centre.
struct WorkingFrame {
    render_size: (usize, usize),
    preview_size: (usize, usize),
}

impl WorkingFrame {
    fn new(render: &RawThumbnail, preview: &RawThumbnail) -> Self {
        let (render_width, render_height) = (render.width as f32, render.height as f32);
        let long = render_width.max(render_height);
        let scale = (WORKING_EDGE as f32 / long).min(1.0);
        let render_size = (
            ((render_width * scale).round() as usize).max(8),
            ((render_height * scale).round() as usize).max(8),
        );
        let coverage =
            (preview.width as f32 / render_width).max(preview.height as f32 / render_height);
        let preview_scale = scale / coverage;
        let preview_size = (
            ((preview.width as f32 * preview_scale).round() as usize).max(8),
            ((preview.height as f32 * preview_scale).round() as usize).max(8),
        );
        Self {
            render_size,
            preview_size,
        }
    }

    fn render_plane(&self, image: &RawThumbnail) -> RgbPlane {
        let plane = resample_area(
            &decode_linear(image),
            self.render_size.0,
            self.render_size.1,
        );
        blur(&plane, BLUR_SIGMA)
    }

    fn preview_plane(&self, image: &RawThumbnail) -> RgbPlane {
        let plane = resample_area(
            &decode_linear(image),
            self.preview_size.0,
            self.preview_size.1,
        );
        blur(&plane, BLUR_SIGMA)
    }
}

/// The preview resampled onto the working render's pixels, in linear sRGB;
/// `None` where it does not reach.
struct AlignedPreview {
    width: usize,
    height: usize,
    pixels: Vec<Option<[f32; 3]>>,
}

/// Largest difference between an sRGB-encoded render's channels that still
/// counts as grey: the render is quantized to 8 bits, and rounding may leave
/// a grey's channels one level apart.
const ACHROMATIC_TOLERANCE: f32 = 1.5 / 255.0;

/// Whether an sRGB-encoded colour is grey ([`ACHROMATIC_TOLERANCE`]).
fn is_achromatic([red, green, blue]: [f32; 3]) -> bool {
    (red - green).abs() < ACHROMATIC_TOLERANCE && (green - blue).abs() < ACHROMATIC_TOLERANCE
}

/// Largest difference between a pixel's brightest and darkest channel, in
/// 8-bit levels, that counts as grey in a whole image. JPEG rounding can
/// leave a grey pixel's channels a level or two apart.
const GREY_IMAGE_SPREAD: u8 = 2;
/// Share of an image's usable pixels, in percent, that must be grey
/// ([`GREY_IMAGE_SPREAD`]) for the image to be greyscale. Measured on
/// 512-pixel previews: Sony B/W creative-style and monochrome-sensor previews
/// are wholly grey. Of 6,465 colour previews (mostly Sony, some Canon, Nikon,
/// Fujifilm, Olympus, Panasonic, Pentax and DNG) all but two stay below 75%;
/// the two are near-black misfires (98% and 99.8%).
const MIN_GREY_IMAGE_PERCENT: u64 = 99;

/// Whether an image shows colour.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Chroma {
    Grey,
    Colour,
}

/// The [`Chroma`] of an 8-bit sRGB RGBA image, judged on the pixels a fit
/// could use: near-black and clipped pixels ([`CLIP_LOW`], [`CLIP_HIGH`])
/// are grey whatever the scene, so a dark or blown frame would otherwise
/// look like a B/W one. `None` when fewer than [`MIN_TRAINING_SAMPLES`]
/// pixels are usable, too few to tell and too few for a fit.
fn image_chroma(image: &RawThumbnail) -> Option<Chroma> {
    let (mut usable, mut grey) = (0_u64, 0_u64);
    for pixel in image.rgba.chunks_exact(4) {
        let max = pixel[0].max(pixel[1]).max(pixel[2]);
        let min = pixel[0].min(pixel[1]).min(pixel[2]);
        if (CLIP_LOW..CLIP_HIGH).contains(&(f32::from(max) / 255.0)) {
            usable += 1;
            grey += u64::from(max - min <= GREY_IMAGE_SPREAD);
        }
    }
    if usable < MIN_TRAINING_SAMPLES as u64 {
        return None;
    }
    Some(if grey * 100 >= usable * MIN_GREY_IMAGE_PERCENT {
        Chroma::Grey
    } else {
        Chroma::Colour
    })
}

/// One compared pixel, sRGB-encoded.
#[derive(Clone, Copy)]
struct Sample {
    index: usize,
    /// The render with the trial exposure and balance.
    render: [f32; 3],
    /// The canonical render, without it.
    canonical: [f32; 3],
    /// The preview's colour in CIELAB.
    preview_lab: [f32; 3],
    preview: [f32; 3],
}

impl Sample {
    /// Whether any channel is clipped in the preview or either render.
    fn is_clipped(&self) -> bool {
        [self.preview, self.render, self.canonical]
            .iter()
            .flatten()
            .any(|&value| value >= CLIP_HIGH)
    }
}

/// A linear sRGB plane sRGB-encoded.
fn encoded(plane: &RgbPlane) -> RgbPlane {
    RgbPlane {
        width: plane.width,
        height: plane.height,
        pixels: plane
            .pixels
            .iter()
            .map(|rgb| rgb.map(srgb_encode))
            .collect(),
    }
}

/// Whether an sRGB-encoded colour is clipped in every channel, so that it
/// tells nothing about the light.
fn is_blown(rgb: [f32; 3]) -> bool {
    rgb.iter().all(|&value| value >= CLIP_HIGH)
}

/// The preview's sRGB-encoded values the next least-squares step fits, given
/// `look`, the fit so far. A clipped channel is a lower bound: it is the target
/// while the look stays below it, and the look's own value, which leaves no
/// error, once it is above. With these targets a least-squares step never
/// raises the one-sided error the module doc describes, as their squared error
/// is nowhere below it and equals it at `look`.
fn completed_targets(samples: &[Sample], look: &CameraLook) -> Vec<[f32; 3]> {
    samples
        .iter()
        .map(|sample| {
            if sample.preview.iter().all(|&value| value < CLIP_HIGH) {
                return sample.preview;
            }
            let mapped = look.map_display_unclamped(sample.render);
            std::array::from_fn(|channel| match sample.preview[channel] {
                value if value >= CLIP_HIGH => value.max(mapped[channel]),
                value => value,
            })
        })
        .collect()
}

struct SampleSet {
    training: Vec<Sample>,
    held_out: Vec<Sample>,
    /// The whole render the samples' `render` comes from, sRGB-encoded.
    render: RgbPlane,
    contrast: Rc<ContrastReference>,
}

impl SampleSet {
    /// Whether the training pixels of the render show no colour.
    fn is_achromatic(&self) -> bool {
        self.training
            .iter()
            .all(|sample| is_achromatic(sample.render))
    }

    /// How to treat greys, by whether the render shows enough of them that are
    /// not clipped.
    fn neutrals(&self) -> Neutrals {
        let compared = self
            .training
            .iter()
            .chain(&self.held_out)
            .filter(|sample| !sample.is_clipped());
        if has_neutrals(
            compared.map(|sample| linear_srgb_to_lab(sample.render.map(srgb_decode_signed))),
        ) {
            Neutrals::Favoured
        } else {
            Neutrals::Kept
        }
    }

    /// The same pixels of another render. The positions stay identical,
    /// including newly clipped pixels: losing a difficult colour could
    /// otherwise improve the score.
    fn with_render(&self, render: &RgbPlane) -> Self {
        let rendered = |samples: &[Sample]| {
            samples
                .iter()
                .map(|sample| Sample {
                    render: render.pixels[sample.index].map(srgb_encode),
                    ..*sample
                })
                .collect()
        };
        Self {
            training: rendered(&self.training),
            held_out: rendered(&self.held_out),
            render: encoded(render),
            contrast: Rc::clone(&self.contrast),
        }
    }

    /// The group of colours `map` serves worst. Judged on training and
    /// held-out pixels, as a small group may have few or none held out, but
    /// not on clipped ones: clipping turns a colour's hue, which names its
    /// group and is what the groups are compared by. Clipped pixels count in
    /// the held-out scores.
    fn worst_colour(&self, map: impl Fn(&Sample) -> [f32; 3]) -> Option<ColourGroupChange> {
        let lab = |encoded: [f32; 3]| linear_srgb_to_lab(encoded.map(srgb_decode_signed));
        worst_colour_group(
            self.training
                .iter()
                .chain(&self.held_out)
                .filter(|sample| !sample.is_clipped())
                .map(|sample| ComparedColour {
                    preview: sample.preview_lab,
                    canonical: lab(sample.canonical),
                    looked: lab(map(sample)),
                }),
        )
    }

    /// The group of colours whose contrast `map`, from the render's
    /// sRGB-encoded colour, raises most.
    fn worst_contrast(&self, map: impl Fn([f32; 3]) -> [f32; 3]) -> Option<ColourContrast> {
        let size = (self.render.width, self.render.height);
        self.contrast
            .worst(size, self.render.pixels.iter().copied().map(map))
    }
}

impl AlignedPreview {
    fn new(render: &RgbPlane, preview: &RgbPlane, alignment: &FitAlignment) -> Self {
        let mut pixels = Vec::with_capacity(render.width * render.height);
        for y in 0..render.height {
            for x in 0..render.width {
                let (px, py) = alignment.map(
                    (render.width, render.height),
                    (preview.width, preview.height),
                    x as f32,
                    y as f32,
                );
                pixels.push(sample_bilinear(preview, px, py, |value| value));
            }
        }
        Self {
            width: render.width,
            height: render.height,
            pixels,
        }
    }

    /// The training and held-out samples where no image is clipped to white
    /// and neither has a strong edge.
    fn samples(&self, canonical: &RgbPlane, exposed: &RgbPlane) -> SampleSet {
        let encode = |rgb: [f32; 3]| rgb.map(srgb_encode);
        let luminance = |rgb: [f32; 3]| 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        let gradient = |value: &dyn Fn(usize, usize) -> Option<f32>, x: usize, y: usize| {
            let horizontal = match (value(x.wrapping_sub(1), y), value(x + 1, y)) {
                (Some(left), Some(right)) => (right - left) * 0.5,
                _ => return None,
            };
            let vertical = match (value(x, y.wrapping_sub(1)), value(x, y + 1)) {
                (Some(top), Some(bottom)) => (bottom - top) * 0.5,
                _ => return None,
            };
            Some(horizontal.hypot(vertical))
        };
        let preview_luminance = |x: usize, y: usize| {
            (x < self.width && y < self.height)
                .then(|| self.pixels[y * self.width + x])
                .flatten()
                .map(|rgb| luminance(encode(rgb)))
        };
        let render_luminance = |x: usize, y: usize| {
            (x < self.width && y < self.height).then(|| luminance(encode(exposed.at(x, y))))
        };

        let mut candidates = Vec::new();
        for y in 0..self.height {
            for x in 0..self.width {
                let Some(preview) = self.pixels[y * self.width + x].map(encode) else {
                    continue;
                };
                let render = encode(exposed.at(x, y));
                let canonical_rgb = encode(canonical.at(x, y));
                let near_black = preview.iter().all(|&value| value < CLIP_LOW);
                if near_black || [preview, render, canonical_rgb].into_iter().any(is_blown) {
                    continue;
                }
                let (Some(preview_edge), Some(render_edge)) = (
                    gradient(&preview_luminance, x, y),
                    gradient(&render_luminance, x, y),
                ) else {
                    continue;
                };
                candidates.push((
                    x,
                    y,
                    preview_edge.max(render_edge),
                    render,
                    canonical_rgb,
                    preview,
                ));
            }
        }
        // Strong edges are dropped, but never so many that fewer than
        // MIN_FLAT_SHARE of the candidates remain.
        let mut strengths: Vec<f32> = candidates.iter().map(|candidate| candidate.2).collect();
        strengths.sort_by(f32::total_cmp);
        let keep_index = ((strengths.len() as f32 * MIN_FLAT_SHARE) as usize)
            .min(strengths.len().saturating_sub(1));
        let limit = strengths
            .get(keep_index)
            .map_or(EDGE_GRADIENT, |share_limit| share_limit.max(EDGE_GRADIENT));

        let mut training = Vec::new();
        let mut held_out = Vec::new();
        for (x, y, edge, render, canonical, preview) in candidates {
            if edge > limit {
                continue;
            }
            let sample = Sample {
                index: y * self.width + x,
                render,
                canonical,
                preview_lab: linear_srgb_to_lab(preview.map(srgb_decode_signed)),
                preview,
            };
            let (bx, by) = (x / HOLDOUT_BLOCK, y / HOLDOUT_BLOCK);
            if (bx + 3 * by) % 4 == 0 {
                held_out.push(sample);
            } else {
                training.push(sample);
            }
        }
        let unclipped = |rgb: [f32; 3]| encode(rgb).iter().all(|&value| value < CLIP_HIGH);
        let contrast = ContrastReference::new(&self.pixels, canonical, |index| {
            [canonical, exposed]
                .iter()
                .all(|plane| unclipped(plane.pixels[index]))
                && self.pixels[index].is_some_and(unclipped)
        });
        SampleSet {
            training,
            held_out,
            render: encoded(exposed),
            contrast: Rc::new(contrast),
        }
    }
}

/// The corner exposure [`search_corners`] found.
struct Corners {
    ev: f32,
    /// The canonical render with it.
    plane: RgbPlane,
    /// How much of the disagreement between the brightness of the render and
    /// the preview, one minus the correlation, it removes.
    share: f32,
}

/// The corner exposure at which the render's brightness agrees best with the
/// preview's; `None` when that is nearest to none.
///
/// The agreement is the correlation of the luminance ranks the images are
/// aligned by, so neither the exposure nor the tone curve, which are not known
/// yet, affects it. It rises up to the camera's corner exposure and falls
/// beyond, so the search walks from zero in steps of [`CORNER_STEP`] until it
/// falls and places the maximum on the parabola through the last three
/// renders. With `may_darken` it also walks below zero, for an edit whose lens
/// correction may have brightened the corners more than the camera did.
fn search_corners(
    canonical: &RgbPlane,
    preview: &RgbPlane,
    alignment: &FitAlignment,
    may_darken: bool,
    render: &mut impl FnMut(SceneOffsets) -> Result<RgbPlane, CameraLookFitError>,
) -> Result<Option<Corners>, CameraLookFitError> {
    let preview_ranks = luminance_ranks(preview);
    let agreement =
        |plane: &RgbPlane| rank_correlation(&luminance_ranks(plane), &preview_ranks, alignment);
    let without = agreement(canonical);
    let mut trial = |ev| {
        let plane = render(SceneOffsets {
            corner_ev: ev,
            ..SceneOffsets::NONE
        })?;
        let correlation = agreement(&plane);
        Ok((ev, correlation, plane))
    };
    let directions: &[f32] = if may_darken { &[1.0, -1.0] } else { &[1.0] };
    for direction in directions {
        let step = direction * CORNER_STEP;
        let mut before = without;
        let mut best = trial(step)?;
        if best.1 <= without {
            continue;
        }
        while (best.0 + step).abs() <= MAX_CORNER_EV {
            let next = trial(best.0 + step)?;
            if next.1 > best.1 {
                before = best.1;
                best = next;
                continue;
            }
            // Positive, as the best lies above the one before it.
            let curvature = 2.0 * best.1 - before - next.1;
            let peak = best.0 + 0.5 * step * (next.1 - before) / curvature;
            if peak != best.0 {
                let refined = trial(peak)?;
                if refined.1 > best.1 {
                    best = refined;
                }
            }
            break;
        }
        let (ev, correlation, plane) = best;
        let share = (correlation - without) / (1.0 - without);
        log::debug!("camera match corners at {ev:+.2} EV, {share:.2} of the disagreement");
        return Ok(Some(Corners { ev, plane, share }));
    }
    Ok(None)
}

/// The exposure offset in EV at which the render's median luminance over
/// the compared pixels matches the preview's, by the secant method on
/// renders of candidate offsets. Pixels with a clipped channel are compared
/// too: leaving them out would match the dark part of a photo alone, and the
/// median does not move with how far the values above it are clipped (J. L.
/// Powell, "Least absolute deviations estimation for the censored regression
/// model", J. Econometrics 25, 1984).
fn search_exposure(
    aligned: &AlignedPreview,
    canonical: &RgbPlane,
    render: &mut impl FnMut(f32) -> Result<RgbPlane, CameraLookFitError>,
) -> Result<(f32, Option<RgbPlane>), CameraLookFitError> {
    let luminance = |rgb: [f32; 3]| 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    // The pixels compared stay those not blown in the canonical render.
    let mut indices = Vec::new();
    let mut preview_luminance = Vec::new();
    for (index, preview) in aligned.pixels.iter().enumerate() {
        let Some(preview) = preview else { continue };
        let blown = [*preview, canonical.pixels[index]]
            .into_iter()
            .any(|rgb| is_blown(rgb.map(srgb_encode)));
        let near_black = preview.iter().all(|&value| srgb_encode(value) < CLIP_LOW);
        if !blown && !near_black {
            indices.push(index);
            preview_luminance.push(luminance(*preview));
        }
    }
    if indices.len() < MIN_TRAINING_SAMPLES {
        return Err(CameraLookFitError::TooFewSamples {
            samples: indices.len(),
        });
    }
    let preview_median = median(&mut preview_luminance).max(1e-5);
    let difference = |plane: &RgbPlane| {
        let mut values: Vec<f32> = indices
            .iter()
            .map(|&index| luminance(plane.pixels[index]))
            .collect();
        (preview_median / median(&mut values).max(1e-5)).log2()
    };

    let mut previous = (0.0_f32, difference(canonical));
    let mut best = previous;
    let mut best_plane = None;
    if previous.1.abs() <= EXPOSURE_TOLERANCE {
        return Ok((0.0, None));
    }
    // The tone mapper's mid-tone slope is near 1.3 in log display luminance
    // per EV; the secant steps refine that first guess.
    let mut current_ev = (previous.1 / 1.3).clamp(-MAX_LOOK_EXPOSURE_EV, MAX_LOOK_EXPOSURE_EV);
    for _ in 0..EXPOSURE_RENDERS {
        let plane = render(current_ev)?;
        let current = (current_ev, difference(&plane));
        if current.1.abs() < best.1.abs() {
            best = current;
            best_plane = Some(plane);
        }
        if current.1.abs() <= EXPOSURE_TOLERANCE {
            break;
        }
        let slope = (current.1 - previous.1) / (current.0 - previous.0);
        if !slope.is_finite() || slope.abs() < 1e-3 {
            break;
        }
        let next =
            (current.0 - current.1 / slope).clamp(-MAX_LOOK_EXPOSURE_EV, MAX_LOOK_EXPOSURE_EV);
        previous = current;
        current_ev = next;
    }
    Ok((best.0, best_plane))
}

/// Cauchy weights of the samples' CIEDE2000 under `map`, times `shares`.
fn robust_weights(
    samples: &[Sample],
    shares: &[f32],
    map: impl Fn(&Sample) -> [f32; 3],
) -> Vec<f32> {
    samples
        .iter()
        .zip(shares)
        .map(|(sample, share)| {
            let error = sample_delta_e(sample, map(sample)) / ROBUST_SCALE;
            share / (1.0 + error * error)
        })
        .collect()
}

/// Weights that keep a colour's influence from growing in step with its area
/// ([`COLOUR_BALANCE`]), with a mean of one.
fn colour_shares(samples: &[Sample]) -> Vec<f32> {
    let cell = |sample: &Sample| {
        let [_, a, b] = sample.preview_lab;
        [a, b].map(|value| (value / COLOUR_CELL).floor() as i32)
    };
    let mut counts = HashMap::<[i32; 2], usize>::new();
    for sample in samples {
        *counts.entry(cell(sample)).or_default() += 1;
    }
    let least = MIN_COLOUR_SHARE * samples.len() as f32;
    let mut shares: Vec<f32> = samples
        .iter()
        .map(|sample| {
            let count = counts.get(&cell(sample)).copied().unwrap_or(0) as f32;
            count.max(least).max(1.0).powf(-COLOUR_BALANCE)
        })
        .collect();
    let mean = shares.iter().sum::<f32>() / shares.len().max(1) as f32;
    for share in &mut shares {
        *share /= mean;
    }
    shares
}

fn sample_delta_e(sample: &Sample, encoded: [f32; 3]) -> f32 {
    ciede2000(
        linear_srgb_to_lab(encoded.map(srgb_decode_signed)),
        sample.preview_lab,
    )
}

fn score(stage: FitStage, samples: &[Sample], map: impl Fn(&Sample) -> [f32; 3]) -> StageScore {
    let mut errors: Vec<f32> = samples
        .iter()
        .map(|sample| sample_delta_e(sample, map(sample)))
        .collect();
    let mean = errors.iter().sum::<f32>() / errors.len().max(1) as f32;
    errors.sort_by(f32::total_cmp);
    let p90 = errors
        .get((errors.len() as f32 * 0.9) as usize)
        .or(errors.last())
        .copied()
        .unwrap_or(0.0);
    StageScore { stage, mean, p90 }
}

/// The tone curve that best maps each channel of the render onto the
/// preview's channel with `matrix`'s effect removed, smoothed, then made
/// monotone.
fn fit_curve(
    samples: &[Sample],
    targets: &[[f32; 3]],
    weights: &[f32],
    matrix: &Matrix3,
) -> Result<LookCurve, CameraLookFitError> {
    let inverse = matrix::invert(*matrix).ok_or(CameraLookFitError::Solve)?;
    let knots = LOOK_CURVE_KNOTS;
    let last = (knots - 1) as f32;
    let mut normal = SymmetricMatrix::zeros(knots);
    let mut rhs = vec![0.0_f64; knots];
    let mut total = 0.0_f64;
    for ((sample, target), &weight) in samples.iter().zip(targets).zip(weights) {
        let target = matrix::transform(inverse, target.map(srgb_decode_signed))
            .map(|value| srgb_encode_signed(value).clamp(-0.1, 1.2));
        for (input, target) in sample.render.into_iter().zip(target) {
            let position = input.clamp(0.0, 1.0) * last;
            let cell = position.floor().min(last - 1.0);
            let index = cell as usize;
            let fraction = f64::from(position - cell);
            let weight = f64::from(weight);
            let basis = [(index, 1.0 - fraction), (index + 1, fraction)];
            for &(row, a) in &basis {
                for &(column, b) in &basis {
                    normal.add(row, column, weight * a * b);
                }
                rhs[row] += weight * a * f64::from(target);
            }
            total += weight;
        }
    }
    let smoothness = CURVE_SMOOTHNESS * total;
    for centre in 1..knots - 1 {
        let taps = [(centre - 1, 1.0), (centre, -2.0), (centre + 1, 1.0)];
        for &(row, a) in &taps {
            for &(column, b) in &taps {
                normal.add(row, column, smoothness * a * b);
            }
        }
    }
    let pull = CURVE_IDENTITY_PULL * total;
    for (knot, value) in rhs.iter_mut().enumerate() {
        normal.add(knot, knot, pull);
        *value += pull * knot as f64 / last as f64;
    }
    let support: Vec<f64> = (0..knots).map(|knot| normal.diagonal(knot)).collect();
    normal.solve(&mut rhs, 1).ok_or(CameraLookFitError::Solve)?;
    let monotone = pool_adjacent_violators(&rhs, &support);
    let knots: [f32; LOOK_CURVE_KNOTS] = std::array::from_fn(|index| monotone[index] as f32);
    LookCurve::from_knots(knots).ok_or(CameraLookFitError::Solve)
}

/// The weighted least-squares non-decreasing sequence closest to `values`.
fn pool_adjacent_violators(values: &[f64], weights: &[f64]) -> Vec<f64> {
    // Blocks of (mean, weight, length).
    let mut blocks: Vec<(f64, f64, usize)> = Vec::with_capacity(values.len());
    for (&value, &weight) in values.iter().zip(weights) {
        blocks.push((value, weight.max(1e-12), 1));
        while blocks.len() > 1 && blocks[blocks.len() - 2].0 > blocks[blocks.len() - 1].0 {
            let (mean_b, weight_b, length_b) = blocks.pop().unwrap_or((0.0, 0.0, 0));
            let (mean_a, weight_a, length_a) = blocks.pop().unwrap_or((0.0, 0.0, 0));
            let weight = weight_a + weight_b;
            blocks.push((
                (mean_a * weight_a + mean_b * weight_b) / weight,
                weight,
                length_a + length_b,
            ));
        }
    }
    blocks
        .into_iter()
        .flat_map(|(mean, _, length)| std::iter::repeat_n(mean, length))
        .collect()
}

/// The 3×3 matrix in linear sRGB that best maps the curved render onto the
/// preview. Each sample's error is weighted by the slope of the sRGB
/// encoding at the preview's value, so it counts as it would in encoded
/// values. `neutrals` says how greys stay neutral.
fn fit_matrix(
    samples: &[Sample],
    targets: &[[f32; 3]],
    weights: &[f32],
    curve: &LookCurve,
    neutrals: Neutrals,
) -> Result<Matrix3, CameraLookFitError> {
    let linear = |encoded: f32| f64::from(srgb_decode_signed(curve.evaluate(encoded)));
    let total: f64 = weights.iter().map(|&weight| f64::from(weight)).sum();
    let anchor_weight = NEUTRAL_SHARE * total / NEUTRAL_ANCHORS.len() as f64;
    let mut rows = IDENTITY3;
    for (row_index, row) in rows.iter_mut().enumerate() {
        if neutrals == Neutrals::Kept {
            *row = fit_neutral_row(row_index, samples, targets, weights, linear)?;
            continue;
        }
        let mut normal = SymmetricMatrix::zeros(3);
        let mut rhs = vec![0.0_f64; 3];
        for grey in NEUTRAL_ANCHORS.map(linear) {
            let slope = encoding_slope(grey);
            let weight = anchor_weight * slope * slope * grey * grey;
            for (a, value) in rhs.iter_mut().enumerate() {
                for b in 0..3 {
                    normal.add(a, b, weight);
                }
                *value += weight;
            }
        }
        for ((sample, target), &weight) in samples.iter().zip(targets).zip(weights) {
            let input = sample.render.map(linear);
            let target = f64::from(srgb_decode_signed(target[row_index]));
            let slope = encoding_slope(target);
            let weight = f64::from(weight) * slope * slope;
            for a in 0..3 {
                for b in 0..3 {
                    normal.add(a, b, weight * input[a] * input[b]);
                }
                rhs[a] += weight * input[a] * target;
            }
        }
        let pull =
            MATRIX_IDENTITY_PULL * (0..3).map(|index| normal.diagonal(index)).sum::<f64>() / 3.0;
        for (index, value) in rhs.iter_mut().enumerate() {
            normal.add(index, index, pull);
            *value += pull * f64::from(u8::from(index == row_index));
        }
        normal.solve(&mut rhs, 1).ok_or(CameraLookFitError::Solve)?;
        *row = [rhs[0] as f32, rhs[1] as f32, rhs[2] as f32];
    }
    matrix::invert(rows).ok_or(CameraLookFitError::Solve)?;
    Ok(rows)
}

/// The row [`fit_matrix`] fits for output `channel` with its entries summing to
/// one, so that a grey keeps its value ([`Neutrals::Kept`]). The channel's own
/// entry is one minus the other two, which leaves an unconstrained fit of
/// `target - input[channel]` to how far the other channels lie from it.
fn fit_neutral_row(
    channel: usize,
    samples: &[Sample],
    targets: &[[f32; 3]],
    weights: &[f32],
    linear: impl Fn(f32) -> f64,
) -> Result<[f32; 3], CameraLookFitError> {
    let others = [(channel + 1) % 3, (channel + 2) % 3];
    let mut normal = SymmetricMatrix::zeros(2);
    let mut rhs = [0.0_f64; 2];
    for ((sample, target), &weight) in samples.iter().zip(targets).zip(weights) {
        let input = sample.render.map(&linear);
        let target = f64::from(srgb_decode_signed(target[channel]));
        let slope = encoding_slope(target);
        let weight = f64::from(weight) * slope * slope;
        let distance = others.map(|other| input[other] - input[channel]);
        for a in 0..2 {
            for b in 0..2 {
                normal.add(a, b, weight * distance[a] * distance[b]);
            }
            rhs[a] += weight * distance[a] * (target - input[channel]);
        }
    }
    let pull = MATRIX_IDENTITY_PULL * (normal.diagonal(0) + normal.diagonal(1)) / 2.0;
    for index in 0..2 {
        normal.add(index, index, pull);
    }
    normal.solve(&mut rhs, 1).ok_or(CameraLookFitError::Solve)?;
    let mut row = [0.0; 3];
    row[others[0]] = rhs[0] as f32;
    row[others[1]] = rhs[1] as f32;
    row[channel] = (1.0 - rhs[0] - rhs[1]) as f32;
    Ok(row)
}

/// The derivative of the sRGB encoding at linear `value`, floored where the
/// encoding's slope stops rising.
fn encoding_slope(value: f64) -> f64 {
    let value = value.max(0.003_130_8);
    1.055 / 2.4 * value.powf(1.0 / 2.4 - 1.0)
}

/// The smooth residual grid over what `base` leaves, with lattice points
/// faded by the training weight around them.
fn fit_residual(
    samples: &[Sample],
    targets: &[[f32; 3]],
    weights: &[f32],
    base: &CameraLook,
) -> Result<ResidualGrid, CameraLookFitError> {
    let points = RESIDUAL_GRID_POINTS;
    let mut normal = SymmetricMatrix::zeros(points);
    let mut rhs = vec![0.0_f64; points * 3];
    let mut support = vec![0.0_f64; points];
    let mut total = 0.0_f64;
    for ((sample, target), &weight) in samples.iter().zip(targets).zip(weights) {
        // Only the lower end is clamped: a completed target may lie above 1.
        let mapped = base
            .map_display_unclamped(sample.render)
            .map(|value| value.max(0.0));
        let residual: [f64; 3] =
            std::array::from_fn(|channel| f64::from(target[channel] - mapped[channel]));
        let (corners, corner_weights) = trilinear_corners(sample.render);
        let weight = f64::from(weight);
        for (a, &corner_a) in corners.iter().enumerate() {
            let weight_a = f64::from(corner_weights[a]);
            if weight_a == 0.0 {
                continue;
            }
            for (b, &corner_b) in corners.iter().enumerate() {
                normal.add(
                    corner_a,
                    corner_b,
                    weight * weight_a * f64::from(corner_weights[b]),
                );
            }
            for channel in 0..3 {
                rhs[corner_a * 3 + channel] += weight * weight_a * residual[channel];
            }
            support[corner_a] += weight * weight_a;
        }
        total += weight;
    }

    let size = RESIDUAL_GRID_SIZE;
    let index = |r: usize, g: usize, b: usize| r + size * (g + size * b);
    let smoothness = RESIDUAL_SMOOTHNESS * total;
    let mut taps = Vec::with_capacity(7);
    for b in 0..size {
        for g in 0..size {
            for r in 0..size {
                // Laplacian with the grid's faces as reflecting boundaries.
                taps.clear();
                let centre = index(r, g, b);
                let coordinates = [r, g, b];
                for axis in 0..3 {
                    for direction in [-1_isize, 1] {
                        let neighbour = coordinates[axis] as isize + direction;
                        if (0..size as isize).contains(&neighbour) {
                            let mut moved = coordinates;
                            moved[axis] = neighbour as usize;
                            taps.push((index(moved[0], moved[1], moved[2]), 1.0));
                        }
                    }
                }
                let degree = taps.len() as f64;
                taps.push((centre, -degree));
                for &(row, a) in &taps {
                    for &(column, c) in &taps {
                        normal.add(row, column, smoothness * a * c);
                    }
                }
            }
        }
    }
    let pull = RESIDUAL_ZERO_PULL * total;
    for point in 0..points {
        normal.add_symmetric(point, point, pull);
    }
    normal.solve(&mut rhs, 3).ok_or(CameraLookFitError::Solve)?;

    // Support is averaged over each point's 3×3×3 neighbourhood, so the
    // fade does not follow the noise of single cells.
    let half_support = RESIDUAL_HALF_SUPPORT * total;
    let mut values = Vec::with_capacity(points);
    for b in 0..size {
        for g in 0..size {
            for r in 0..size {
                let mut sum = 0.0;
                let mut count = 0.0;
                for db in -1_isize..=1 {
                    for dg in -1_isize..=1 {
                        for dr in -1_isize..=1 {
                            let (nr, ng, nb) = (r as isize + dr, g as isize + dg, b as isize + db);
                            let range = 0..size as isize;
                            if range.contains(&nr) && range.contains(&ng) && range.contains(&nb) {
                                sum += support[index(nr as usize, ng as usize, nb as usize)];
                                count += 1.0;
                            }
                        }
                    }
                }
                let neighbourhood = sum / count;
                let confidence = neighbourhood / (neighbourhood + half_support);
                let point = index(r, g, b);
                values.push(std::array::from_fn(|channel| {
                    (rhs[point * 3 + channel] * confidence) as f32
                }));
            }
        }
    }
    ResidualGrid::new(values).ok_or(CameraLookFitError::Solve)
}
