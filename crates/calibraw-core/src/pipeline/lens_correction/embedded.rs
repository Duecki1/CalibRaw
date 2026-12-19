//! A DNG's built-in lens correction: the WarpRectilinear opcode a camera or a
//! converter writes into OpcodeList3 (DNG 1.4, chapter 6), which the
//! specification applies to the demosaiced (stage 3) image.
//!
//! The model is the one Adobe's DNG SDK implements (`dng_lens_correction.cpp`
//! in DNG SDK 1.4: `dng_warp_params_rectilinear`, `dng_filter_warp` and
//! `dng_opcode_WarpRectilinear`); the code is CalibRaw's own. Per colour
//! plane, a corrected pixel at offset `d` from the optical centre, normalized
//! by the centre's largest distance to an image corner (`n = d / R`, `r² =
//! min(|n|², 1)`), shows the source pixel at
//!
//! ```text
//! centre + R · (n · (kr0 + kr1 r² + kr2 r⁴ + kr3 r⁶) + t)
//! t.x = kt1 (r² + 2 n.x²) + 2 kt0 n.x n.y
//! t.y = kt0 (r² + 2 n.y²) + 2 kt1 n.x n.y
//! ```
//!
//! Pixel positions are pixel indices of the stage-3 image, which spans the
//! DNG's ActiveArea, and the centre is `(cx · width, cy · height)`. CalibRaw
//! has no stage-3 image: green's warp becomes the photo's
//! [`crate::pipeline::LensGeometryMap`],
//! applied after demosaicing like a Lensfun distortion, and red and blue are
//! first resampled in the mosaic by what sets them apart from green, as
//! Lensfun's TCA correction moves them ([`super::super::mosaic_resample`]).

use crate::pipeline::mosaic_resample::{resample_mosaic, RowBatch};
use crate::pipeline::{
    measure_capture_radius, CfaKind, LateralChromaticAberration, LoadedRaw, PixelLayout,
};
use anyhow::{anyhow, ensure, Result};
use std::sync::Arc;

/// The warp of one colour plane: radial `kr0..kr3` and tangential `kt0, kt1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarpPlane {
    pub radial: [f64; 4],
    pub tangential: [f64; 2],
}

/// How the decode turned the stage-3 image into the photo's pixels, as
/// LibRaw orients a mosaic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameOrientation {
    Upright,
    Turned180,
    /// Turned 90° counter-clockwise.
    TurnedLeft,
    /// Turned 90° clockwise.
    TurnedRight,
}

/// A DNG's WarpRectilinear, placed on the photo it was decoded with.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedLensWarp {
    /// One plane for every colour, or one per colour in the order red, green
    /// and blue.
    planes: Vec<WarpPlane>,
    /// The optical centre in stage-3 pixels.
    center: [f64; 2],
    /// The centre's largest distance to a stage-3 image corner, in pixels.
    norm_radius: f64,
    /// Width and height of the stage-3 image.
    frame: [u32; 2],
    orientation: FrameOrientation,
}

impl EmbeddedLensWarp {
    /// The warp with `planes` and optical centre `center`, fractions of the
    /// stage-3 width and height, on a `frame`-sized stage-3 image that the
    /// decode oriented by `orientation` and whose sensor records `cfa_kind`.
    /// Fails where the DNG SDK refuses the opcode (`IsValid`,
    /// `IsValidForNegative`): a centre outside the image, or a plane count
    /// other than one or the image's colour count. Non-finite coefficients and
    /// colour filters other than RGB are refused too.
    pub fn new(
        planes: Vec<WarpPlane>,
        center: [f64; 2],
        frame: [u32; 2],
        orientation: FrameOrientation,
        cfa_kind: CfaKind,
    ) -> Result<Self> {
        let colors = match cfa_kind {
            CfaKind::Monochrome => 1,
            CfaKind::Bayer | CfaKind::XTrans => 3,
        };
        ensure!(
            planes.len() == 1 || planes.len() == colors,
            "WarpRectilinear has {} planes for a {colors}-colour image",
            planes.len()
        );
        ensure!(
            planes.iter().all(|plane| plane
                .radial
                .iter()
                .chain(&plane.tangential)
                .all(|value| value.is_finite())),
            "WarpRectilinear has non-finite coefficients"
        );
        ensure!(
            center.iter().all(|value| (0.0..=1.0).contains(value)),
            "WarpRectilinear centre {center:?} is outside the image"
        );
        ensure!(
            frame[0] > 0 && frame[1] > 0,
            "WarpRectilinear has an empty image"
        );
        let [width, height] = frame.map(f64::from);
        let center = [center[0] * width, center[1] * height];
        let norm_radius = [[0.0, 0.0], [width, 0.0], [0.0, height], [width, height]]
            .iter()
            .map(|corner| (corner[0] - center[0]).hypot(corner[1] - center[1]))
            .fold(0.0, f64::max);
        Ok(Self {
            planes,
            center,
            norm_radius,
            frame,
            orientation,
        })
    }

    /// Whether red or blue warp differently from green.
    fn shifts_colors(&self) -> bool {
        self.planes.len() == 3
            && (self.planes[0] != self.planes[1] || self.planes[2] != self.planes[1])
    }

    /// The plane of RGB channel `channel`; a single plane serves every colour,
    /// as the DNG SDK propagates its first plane (`PropagateToAllPlanes`).
    fn plane(&self, channel: usize) -> &WarpPlane {
        self.planes.get(channel).unwrap_or(&self.planes[0])
    }

    /// The photo's width and height: the stage-3 frame, turned.
    fn oriented_extent(&self) -> [u32; 2] {
        let [width, height] = self.frame;
        match self.orientation {
            FrameOrientation::Upright | FrameOrientation::Turned180 => [width, height],
            FrameOrientation::TurnedLeft | FrameOrientation::TurnedRight => [height, width],
        }
    }

    /// The stage-3 position of photo position `point`; LibRaw's
    /// `oriented_source_pos` on continuous positions.
    fn photo_to_frame(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [width, height] = self.frame.map(|extent| f64::from(extent) - 1.0);
        match self.orientation {
            FrameOrientation::Upright => [x, y],
            FrameOrientation::Turned180 => [width - x, height - y],
            FrameOrientation::TurnedLeft => [width - y, x],
            FrameOrientation::TurnedRight => [y, height - x],
        }
    }

    /// The photo position of stage-3 position `point`, the inverse of
    /// [`Self::photo_to_frame`].
    fn frame_to_photo(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [width, height] = self.frame.map(|extent| f64::from(extent) - 1.0);
        match self.orientation {
            FrameOrientation::Upright => [x, y],
            FrameOrientation::Turned180 => [width - x, height - y],
            FrameOrientation::TurnedLeft => [y, width - x],
            FrameOrientation::TurnedRight => [height - y, x],
        }
    }

    /// The stage-3 source position that corrected stage-3 position `point`
    /// shows in plane `plane` (module documentation).
    fn warp(&self, plane: &WarpPlane, [x, y]: [f64; 2]) -> [f64; 2] {
        let [center_x, center_y] = self.center;
        let radius = self.norm_radius;
        let [nx, ny] = [(x - center_x) / radius, (y - center_y) / radius];
        let r2 = (nx * nx + ny * ny).min(1.0);
        let [k0, k1, k2, k3] = plane.radial;
        let ratio = k0 + r2 * (k1 + r2 * (k2 + r2 * k3));
        let [kt0, kt1] = plane.tangential;
        let tangential_x = kt1 * (r2 + 2.0 * nx * nx) + 2.0 * kt0 * nx * ny;
        let tangential_y = kt0 * (r2 + 2.0 * ny * ny) + 2.0 * kt1 * nx * ny;
        [
            center_x + radius * (nx * ratio + tangential_x),
            center_y + radius * (ny * ratio + tangential_y),
        ]
    }

    /// The corrected stage-3 position whose green source is `source`: the
    /// inverse of green's [`Self::warp`]. A lens warp moves pixels by a
    /// fraction of their distance to the centre, so the fixed-point iteration
    /// `p ← p + (source − warp(p))` converges; it stops below a thousandth of
    /// a pixel.
    fn unwarp_green(&self, source: [f64; 2]) -> [f64; 2] {
        const ITERATIONS: usize = 12;
        const TOLERANCE: f64 = 1e-3;
        let green = self.plane(1);
        let mut position = source;
        for _ in 0..ITERATIONS {
            let warped = self.warp(green, position);
            let step = [source[0] - warped[0], source[1] - warped[1]];
            position = [position[0] + step[0], position[1] + step[1]];
            if step[0].abs() < TOLERANCE && step[1].abs() < TOLERANCE {
                break;
            }
        }
        position
    }

    /// The photo position that corrected photo position `point` shows in RGB
    /// channel `channel`.
    fn source_position(&self, channel: usize, point: [f32; 2]) -> [f32; 2] {
        let frame = self.photo_to_frame(point.map(f64::from));
        self.frame_to_photo(self.warp(self.plane(channel), frame))
            .map(|value| value as f32)
    }

    /// Fills `coordinates` for the rows of `batch` of a `width`-pixel photo
    /// with the positions red and blue are resampled from, green's own
    /// position for green: red and blue at a pixel of the green-corrected
    /// mosaic come from where their warp takes the corrected position whose
    /// green the geometry map later moves there.
    fn fill_color_shift(&self, batch: RowBatch, width: usize, coordinates: &mut [f32]) {
        for local_y in 0..batch.rows {
            let y = (batch.y + local_y) as f64;
            let row = &mut coordinates[local_y * width * 6..(local_y + 1) * width * 6];
            for (x, pixel) in row.chunks_exact_mut(6).enumerate() {
                let point = [x as f64, y];
                let corrected = self.unwarp_green(self.photo_to_frame(point));
                let [red, blue] = [0, 2].map(|channel| {
                    self.frame_to_photo(self.warp(self.plane(channel), corrected))
                        .map(|value| value as f32)
                });
                pixel.copy_from_slice(&[
                    red[0],
                    red[1],
                    point[0] as f32,
                    point[1] as f32,
                    blue[0],
                    blue[1],
                ]);
            }
        }
    }
}

/// `raw`, a sensor mosaic, corrected by the WarpRectilinear its DNG carries
/// ([`LoadedRaw::embedded_lens_warp`]).
pub(super) fn apply_embedded_lens_correction(raw: &LoadedRaw) -> Result<LoadedRaw> {
    let warp = raw
        .embedded_lens_warp
        .as_deref()
        .ok_or_else(|| anyhow!("the photo carries no built-in lens correction"))?;
    ensure!(
        raw.pixel_layout() == PixelLayout::Mosaic,
        "the built-in lens correction applies to a sensor mosaic"
    );
    ensure!(
        warp.oriented_extent() == [raw.width, raw.height],
        "the built-in lens correction was read for a {:?} image, not {}x{}",
        warp.oriented_extent(),
        raw.width,
        raw.height
    );
    let geometry = super::geometry_map(raw, |point| warp.source_position(1, point))
        .ok_or_else(|| anyhow!("the built-in lens correction produced an invalid map"))?;
    let mut corrected = if warp.shifts_colors() {
        let width = raw.width as usize;
        let mut resampled = resample_mosaic(
            raw,
            |batch, coordinates| warp.fill_color_shift(batch, width, coordinates),
            "DNG built-in lens correction",
        );
        // Red and blue moved onto green; measure what is left.
        resampled.lateral_chromatic_aberration = LateralChromaticAberration::estimate(&resampled);
        // Resampling blurs the mosaic, so its radius is measured again.
        resampled.capture_radius = measure_capture_radius(&resampled);
        resampled
    } else {
        // The correction only adds the geometry map, as a manual distortion does.
        raw.clone()
    };
    corrected.lens_geometry = Some(Arc::new(geometry));
    crate::diagnostics::record("DNG built-in lens correction (WarpRectilinear) applied");
    Ok(corrected)
}
