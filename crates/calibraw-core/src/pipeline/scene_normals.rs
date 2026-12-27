//! Surface normals of a depth map.
//!
//! The depth model's map has two traits that rule out a plain derivative:
//! - It blurs outlines over a few pixels. The ramp from a near surface to the
//!   one behind it is no surface, but its derivative is a wall that turns away
//!   from the camera.
//! - It ripples slightly, and steps by a few percent where one thing lies on
//!   another (a collar on a neck).
//!
//! So each pixel first takes the plane through its closest neighbours, and
//! then the vote of a wider disc in which pixels count by how much they face
//! the camera. Ramps and steps are thin and turned away, so the surfaces on
//! either side outvote them. A surface that is seen at a grazing angle as a
//! whole, like the ground, keeps its normal: every vote in the disc is weak
//! alike there.
//!
//! Camera frame as [`SceneNormals`]. An image point is `(x, y)`, the tangents
//! of its direction from the camera axis.

use super::{DisparityMap, MaskImage, SceneCamera, SceneNormals};
use rayon::prelude::*;

/// Radius and standard deviation of the voting disc, in depth-map pixels. The
/// model's ripples follow its 14-pixel patches at every inference size, so
/// both are independent of the map's size.
const VOTE_RADIUS: isize = 7;
const VOTE_SIGMA: f32 = 3.5;
const VOTE_PASSES: usize = 2;
/// Standard deviation of a vote's weight in the log of distance: surfaces that
/// lie further apart than a few times this do not mix.
const VOTE_SIGMA_LOG_DEPTH: f32 = 0.03;
/// The least such weight. A pixel within a ramp is alone at its distance and
/// takes the normal of the surfaces around it through this.
const VOTE_DEPTH_FLOOR: f32 = 1e-3;
/// The least cosine between a normal and the direction to the camera that a
/// vote is weighted with (squared).
const VOTE_LEAST_FACING: f32 = 0.02;

type Normal = [f32; 3];
const TOWARD_CAMERA: Normal = [0.0, 0.0, -1.0];

impl SceneNormals {
    /// The normals of a depth map of `width` by `height` pixels, octahedrally
    /// encoded. By row, `inverse_depth` holds `1 / z`, positive and in any
    /// unit, and `sky` the probability of sky; `focal_tan` is
    /// [`SceneCamera::focal_tan`]. `None` when the sizes do not match.
    pub fn of_inverse_depth(
        inverse_depth: &[f32],
        sky: &[f32],
        width: u32,
        height: u32,
        focal_tan: f32,
    ) -> Option<Self> {
        let (w, h) = (width as usize, height as usize);
        let count = w.checked_mul(h)?;
        if count == 0 || inverse_depth.len() != count || sky.len() != count {
            return None;
        }
        let map = DepthMap {
            inverse_depth,
            width: w,
            height: h,
            pixel: 2.0 * focal_tan / w.min(h) as f32,
        };
        let mut normals = map.plane_normals();
        let log_depth: Vec<f32> = inverse_depth.par_iter().map(|&i| -i.ln()).collect();
        for _ in 0..VOTE_PASSES {
            normals = map.vote(&normals, &log_depth, sky);
        }

        let (x, y): (Vec<u8>, Vec<u8>) = normals
            .par_iter()
            .zip(sky)
            .map(|(&[x, y, z], &sky)| {
                // Sky faces the camera, and its soft edge turns there gradually.
                let surface = 1.0 - sky.clamp(0.0, 1.0);
                let normal = unit([x * surface, y * surface, z * surface - (1.0 - surface)]);
                let [x, y] = Self::encode_octahedral(normal);
                (x, y)
            })
            .unzip();
        Self::new_octahedral(
            MaskImage::new(width, height, x)?,
            MaskImage::new(width, height, y)?,
        )
    }

    /// The normals of a stored depth result; `None` when its sky has another
    /// size than its disparity. Distant surfaces are less exact than through
    /// [`Self::of_inverse_depth`], because few of the disparity's 16 bits are
    /// left for them.
    pub(crate) fn of_disparity(
        disparity: &DisparityMap,
        sky: &MaskImage,
        camera: &SceneCamera,
    ) -> Option<Self> {
        if (sky.width, sky.height) != (disparity.width(), disparity.height()) {
            return None;
        }
        // Half the farthest anchor's, so that the few disparities below it stay
        // positive.
        let least = 0.5 / camera.distance(camera.anchors[1]);
        let inverse_depth: Vec<f32> = disparity
            .values()
            .iter()
            .map(|&value| (1.0 / camera.distance(DisparityMap::decode(value))).max(least))
            .collect();
        let sky: Vec<f32> = sky.pixels.iter().map(|&p| f32::from(p) / 255.0).collect();
        Self::of_inverse_depth(
            &inverse_depth,
            &sky,
            disparity.width(),
            disparity.height(),
            camera.focal_tan,
        )
    }
}

struct DepthMap<'a> {
    inverse_depth: &'a [f32],
    width: usize,
    height: usize,
    /// The size of a pixel as a tangent.
    pixel: f32,
}

/// Piecewise-linear lookup table for `exp(-u) + VOTE_DEPTH_FLOOR` over `u in [0, 16]`.
/// Step size 1/32 gives max interpolation error < 1.2e-4 (vs 0.004 octahedral 8-bit LSB)
/// while avoiding 120M+ `libm::expf` calls per depth map on mobile CPUs.
const EXP_LUT_MAX_U: f32 = 16.0;
const EXP_LUT_SCALE: f32 = 32.0;
const EXP_LUT_LEN: usize = (EXP_LUT_MAX_U * EXP_LUT_SCALE) as usize + 2;

fn depth_weight_lut() -> &'static [f32; EXP_LUT_LEN] {
    static LUT: std::sync::OnceLock<[f32; EXP_LUT_LEN]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let u = i as f32 / EXP_LUT_SCALE;
            (-u).exp() + VOTE_DEPTH_FLOOR
        })
    })
}

impl DepthMap<'_> {
    /// The image point of a pixel's centre.
    fn point(&self, x: usize, y: usize) -> [f32; 2] {
        [
            (x as f32 + 0.5 - 0.5 * self.width as f32) * self.pixel,
            (y as f32 + 0.5 - 0.5 * self.height as f32) * self.pixel,
        ]
    }

    /// The normal of the plane through each pixel and its eight neighbours.
    ///
    /// A plane `n · P = c` holds the points `P = z (x, y, 1)`, so
    /// `1 / z = n · (x, y, 1) / c` is linear in the image point: `n` is
    /// proportional to its two derivatives and its value at the camera axis.
    fn plane_normals(&self) -> Vec<Normal> {
        let mut normals = vec![TOWARD_CAMERA; self.inverse_depth.len()];
        normals
            .par_chunks_mut(self.width)
            .enumerate()
            .for_each(|(row, normals)| {
                for (column, normal) in normals.iter_mut().enumerate() {
                    let [x, y] = self.point(column, row);
                    let here = self.inverse_depth[row * self.width + column];
                    let along_x = self.derivative(column, row, false);
                    let along_y = self.derivative(column, row, true);
                    let axis = here - x * along_x - y * along_y;
                    // Negated to face the camera. Off the axis a visible
                    // surface can still lean away from the image plane; the
                    // encoding filters without a seam only up to there.
                    *normal = unit([-along_x, -along_y, (-axis).min(0.0)]);
                }
            });
        normals
    }

    /// The derivative of inverse depth along x, or along y with `vertical`, per
    /// unit of the image point: a central difference, one-sided at the border,
    /// averaged (1, 2, 1) across the other axis.
    fn derivative(&self, column: usize, row: usize, vertical: bool) -> f32 {
        let (along, along_size, across, across_size) = if vertical {
            (row, self.height, column, self.width)
        } else {
            (column, self.width, row, self.height)
        };
        let (from, to) = (along.saturating_sub(1), (along + 1).min(along_size - 1));
        if from == to {
            return 0.0;
        }
        let at = |along: usize, across: usize| {
            let (column, row) = if vertical {
                (across, along)
            } else {
                (along, across)
            };
            self.inverse_depth[row * self.width + column]
        };
        let sum = [
            (across.saturating_sub(1), 0.25),
            (across, 0.5),
            ((across + 1).min(across_size - 1), 0.25),
        ]
        .into_iter()
        .map(|(across, share)| share * (at(to, across) - at(from, across)))
        .sum::<f32>();
        sum / ((to - from) as f32 * self.pixel)
    }

    /// One pass of the vote (module docs).
    fn vote(&self, normals: &[Normal], log_depth: &[f32], sky: &[f32]) -> Vec<Normal> {
        let weighted_normals: Vec<Normal> = normals
            .par_iter()
            .enumerate()
            .map(|(index, normal)| {
                let [x, y] = self.point(index % self.width, index / self.width);
                let ray = unit([x, y, 1.0]);
                let facing = -(normal[0] * ray[0] + normal[1] * ray[1] + normal[2] * ray[2]);
                let facing = facing.max(VOTE_LEAST_FACING);
                let vote = (1.0 - sky[index]).clamp(0.0, 1.0) * facing * facing;
                [normal[0] * vote, normal[1] * vote, normal[2] * vote]
            })
            .collect();
        let near = |distance: isize| {
            (-((distance * distance) as f32) / (2.0 * VOTE_SIGMA * VOTE_SIGMA)).exp()
        };
        let near: [f32; VOTE_RADIUS as usize + 1] = std::array::from_fn(|d| near(d as isize));
        let neg_range = 0.5 / (VOTE_SIGMA_LOG_DEPTH * VOTE_SIGMA_LOG_DEPTH);
        let exp_lut = depth_weight_lut();

        let mut voted = vec![TOWARD_CAMERA; normals.len()];
        voted
            .par_chunks_mut(self.width)
            .enumerate()
            .for_each(|(row, voted)| {
                for (column, voted) in voted.iter_mut().enumerate() {
                    let index = row * self.width + column;
                    if sky[index] >= 1.0 {
                        continue;
                    }
                    let center_log_depth = log_depth[index];
                    let mut sum = [0.0f32; 3];
                    for dy in -VOTE_RADIUS..=VOTE_RADIUS {
                        let Some(y) = row.checked_add_signed(dy).filter(|y| *y < self.height)
                        else {
                            continue;
                        };
                        // One more than the squared radius rounds the disc.
                        let reach = (VOTE_RADIUS * VOTE_RADIUS + 1 - dy * dy).isqrt();
                        let reach = reach.min(VOTE_RADIUS) as usize;
                        let from = column.saturating_sub(reach);
                        let to = (column + reach).min(self.width - 1);
                        let row_base = y * self.width;
                        let depth_slice = &log_depth[row_base + from..=row_base + to];
                        let wn_slice = &weighted_normals[row_base + from..=row_base + to];
                        let mut row_sum = [0.0f32; 3];
                        for (dx_idx, (&other_depth, wn)) in
                            depth_slice.iter().zip(wn_slice).enumerate()
                        {
                            let x = from + dx_idx;
                            let step = other_depth - center_log_depth;
                            let u = step * step * neg_range;
                            let w_depth = if u < EXP_LUT_MAX_U {
                                let pos = u * EXP_LUT_SCALE;
                                let idx = pos as usize;
                                let frac = pos - idx as f32;
                                // SAFETY/BOUNDS: u < 16.0 => idx <= 511, idx + 1 <= 512 < EXP_LUT_LEN (514).
                                exp_lut[idx] + (exp_lut[idx + 1] - exp_lut[idx]) * frac
                            } else {
                                VOTE_DEPTH_FLOOR
                            };
                            let weight = near[x.abs_diff(column)] * w_depth;
                            row_sum[0] += weight * wn[0];
                            row_sum[1] += weight * wn[1];
                            row_sum[2] += weight * wn[2];
                        }
                        let wy = near[dy.unsigned_abs()];
                        sum[0] += row_sum[0] * wy;
                        sum[1] += row_sum[1] * wy;
                        sum[2] += row_sum[2] * wy;
                    }
                    *voted = unit(sum);
                }
            });
        voted
    }
}

/// `vector` at length 1, or the direction to the camera when it has none.
fn unit(vector: [f32; 3]) -> Normal {
    let length = vector.iter().map(|part| part * part).sum::<f32>().sqrt();
    if length.is_finite() && length > 0.0 {
        vector.map(|part| part / length)
    } else {
        TOWARD_CAMERA
    }
}
