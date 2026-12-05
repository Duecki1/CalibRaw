//! `LensGeometryMap`: sampled lens-correction displacement between source and corrected images.

use super::*;
use rayon::prelude::*;
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub struct LensGeometryMap {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) grid_width: u32,
    pub(super) grid_height: u32,
    coordinates: Arc<[[f32; 2]]>,
    /// The inversions [`Self::corrected_positions`] samples, built
    /// on first use for one raster size and shared by every clone.
    corrected_grid: Arc<Mutex<Option<Arc<CorrectedPositions>>>>,
}

/// Corrected positions of a raster at grid points about
/// [`CORRECTED_GRID_SPACING`] raster pixels apart, the first and last on the
/// raster's first and last pixel: inverted like
/// [`LensGeometryMap::corrected_position_for_raster`], but past the raster's
/// edges too ([`LensGeometryMap::corrected_position_extended`]).
#[derive(Debug)]
pub struct CorrectedPositions {
    raster: [u32; 2],
    columns: usize,
    rows: usize,
    positions: Vec<[f32; 2]>,
}

/// Where one raster coordinate falls between a [`CorrectedPositions`] grid's
/// points on one axis. A raster's positions share their column's and row's,
/// so [`CorrectedPositions::column`] and [`CorrectedPositions::row`] run once
/// per column and row, and [`CorrectedPositions::at`] once per position.
#[derive(Clone, Copy, Debug)]
pub struct GridAxisSample {
    /// The raster coordinate, returned unchanged when it is not finite.
    source: f32,
    /// The grid points either side and the weight of the upper one; `None`
    /// for a coordinate that is not finite.
    cell: Option<(usize, usize, f32)>,
}

impl CorrectedPositions {
    /// Raster column `source_x` on the grid, for [`Self::at`].
    pub fn column(&self, source_x: f32) -> GridAxisSample {
        self.axis_sample(source_x, 0, self.columns)
    }

    /// Raster row `source_y` on the grid, for [`Self::at`].
    pub fn row(&self, source_y: f32) -> GridAxisSample {
        self.axis_sample(source_y, 1, self.rows)
    }

    fn axis_sample(&self, value: f32, axis: usize, points: usize) -> GridAxisSample {
        let cell = value.is_finite().then(|| {
            let max = self.raster[axis].saturating_sub(1) as f32;
            if points <= 1 || max <= 0.0 {
                return (0, 0, 0.0);
            }
            // The exact inversion clamps its target to the raster as well.
            let position = value.clamp(0.0, max) / max * (points - 1) as f32;
            let lower = (position.floor() as usize).min(points - 2);
            (lower, lower + 1, position - lower as f32)
        });
        GridAxisSample {
            source: value,
            cell,
        }
    }

    /// The corrected position of the raster position at `column` and `row`,
    /// bilinear between the grid's exact inversions. A coordinate that is not
    /// finite returns both unchanged.
    pub fn at(&self, column: GridAxisSample, row: GridAxisSample) -> [f32; 2] {
        let (Some((x0, x1, tx)), Some((y0, y1, ty))) = (column.cell, row.cell) else {
            return [column.source, row.source];
        };
        let max = self.raster.map(|extent| extent.saturating_sub(1) as f32);
        let load = |x: usize, y: usize| self.positions[y * self.columns + x];
        let (a, b, c, d) = (load(x0, y0), load(x1, y0), load(x0, y1), load(x1, y1));
        std::array::from_fn(|axis| {
            lerp(lerp(a[axis], b[axis], tx), lerp(c[axis], d[axis], tx), ty).clamp(0.0, max[axis])
        })
    }
}

/// Raster pixels between the points of a [`CorrectedPositions`] grid. The
/// inverse is smooth between the forward grid's points, so interpolating it
/// at this spacing stays far below a pixel off the exact inversion.
const CORRECTED_GRID_SPACING: u32 = 8;

impl LensGeometryMap {
    pub fn new(
        width: u32,
        height: u32,
        grid_width: u32,
        grid_height: u32,
        coordinates: Vec<[f32; 2]>,
    ) -> Option<Self> {
        let width = width.max(1);
        let height = height.max(1);
        let grid_width = grid_width.max(2);
        let grid_height = grid_height.max(2);
        if coordinates.len() != grid_width as usize * grid_height as usize
            || coordinates
                .iter()
                .any(|point| !point[0].is_finite() || !point[1].is_finite())
        {
            return None;
        }
        Some(Self {
            width,
            height,
            grid_width,
            grid_height,
            coordinates: coordinates.into(),
            corrected_grid: Arc::default(),
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The sampled map: its grid's width and height, and for each grid point in row order
    /// the source position it shows, in map pixels (see [`Self::source_position_for_raster`]).
    pub fn grid(&self) -> ([u32; 2], &[[f32; 2]]) {
        ([self.grid_width, self.grid_height], &self.coordinates)
    }

    /// Whether `other` is this map or a clone of it, so a result derived from
    /// one holds for the other. A cache that keeps a clone of the map it was
    /// built from can compare with it this way: the clone keeps the shared
    /// samples alive, so a later map cannot be mistaken for it.
    pub fn shares_mapping(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.grid_width == other.grid_width
            && self.grid_height == other.grid_height
            && Arc::ptr_eq(&self.coordinates, &other.coordinates)
    }

    /// The source position that corrected position `(corrected_x, corrected_y)` of a
    /// `raster_width` × `raster_height` image shows. `geometry_resample.wgsl` (calibraw-gpu)
    /// evaluates the same interpolation for export, so a change here is made there too.
    pub fn source_position_for_raster(
        &self,
        corrected_x: f32,
        corrected_y: f32,
        raster_width: u32,
        raster_height: u32,
    ) -> [f32; 2] {
        let raster_width = raster_width.max(1);
        let raster_height = raster_height.max(1);
        let map_x = scale_pixel_coordinate(corrected_x, raster_width, self.width);
        let map_y = scale_pixel_coordinate(corrected_y, raster_height, self.height);
        let mapped = self.source_position(map_x, map_y);
        [
            scale_pixel_coordinate(mapped[0], self.width, raster_width),
            scale_pixel_coordinate(mapped[1], self.height, raster_height),
        ]
    }

    pub fn corrected_position_for_raster(
        &self,
        source_x: f32,
        source_y: f32,
        raster_width: u32,
        raster_height: u32,
    ) -> [f32; 2] {
        if !source_x.is_finite() || !source_y.is_finite() {
            return [source_x, source_y];
        }
        let max_x = raster_width.saturating_sub(1) as f32;
        let max_y = raster_height.saturating_sub(1) as f32;
        let target = [source_x.clamp(0.0, max_x), source_y.clamp(0.0, max_y)];
        let mut estimate = target;
        let mut best = estimate;
        let mut best_error = f32::INFINITY;

        for _ in 0..10 {
            let mapped = self.source_position_for_raster(
                estimate[0],
                estimate[1],
                raster_width,
                raster_height,
            );
            if !mapped[0].is_finite() || !mapped[1].is_finite() {
                break;
            }
            let error = [mapped[0] - target[0], mapped[1] - target[1]];
            let residual = error[0].abs().max(error[1].abs());
            if residual < best_error {
                best_error = residual;
                best = estimate;
            }
            if residual < 1e-3 {
                return estimate;
            }

            let step = 0.5_f32;
            let sample_x = if estimate[0] + step <= max_x {
                estimate[0] + step
            } else {
                (estimate[0] - step).max(0.0)
            };
            let sample_y = if estimate[1] + step <= max_y {
                estimate[1] + step
            } else {
                (estimate[1] - step).max(0.0)
            };
            let dx = sample_x - estimate[0];
            let dy = sample_y - estimate[1];
            if dx.abs() <= 1e-6 || dy.abs() <= 1e-6 {
                break;
            }
            let mapped_x =
                self.source_position_for_raster(sample_x, estimate[1], raster_width, raster_height);
            let mapped_y =
                self.source_position_for_raster(estimate[0], sample_y, raster_width, raster_height);
            if [mapped_x[0], mapped_x[1], mapped_y[0], mapped_y[1]]
                .iter()
                .any(|value| !value.is_finite())
            {
                break;
            }
            let j00 = (mapped_x[0] - mapped[0]) / dx;
            let j10 = (mapped_x[1] - mapped[1]) / dx;
            let j01 = (mapped_y[0] - mapped[0]) / dy;
            let j11 = (mapped_y[1] - mapped[1]) / dy;
            let determinant = j00 * j11 - j01 * j10;
            let correction = if determinant.is_finite() && determinant.abs() > 1e-5 {
                [
                    (j11 * error[0] - j01 * error[1]) / determinant,
                    (-j10 * error[0] + j00 * error[1]) / determinant,
                ]
            } else {
                error
            };
            if !correction[0].is_finite() || !correction[1].is_finite() {
                break;
            }
            let next = [
                (estimate[0] - correction[0].clamp(-64.0, 64.0)).clamp(0.0, max_x),
                (estimate[1] - correction[1].clamp(-64.0, 64.0)).clamp(0.0, max_y),
            ];
            if (next[0] - estimate[0])
                .abs()
                .max((next[1] - estimate[1]).abs())
                < 1e-4
            {
                break;
            }
            estimate = next;
        }
        best
    }

    /// [`Self::corrected_position_for_raster`] for a `raster_width` ×
    /// `raster_height` raster, interpolated between exact inversions on a grid
    /// ([`CorrectedPositions::at`]): many times cheaper per position,
    /// for callers that invert every pixel of a raster, such as lens-corrected
    /// mask shapes. Built once per raster size and shared by every clone.
    pub fn corrected_positions(
        &self,
        raster_width: u32,
        raster_height: u32,
    ) -> Arc<CorrectedPositions> {
        self.corrected_grid([raster_width, raster_height])
    }

    /// The grid of exact inversions for `raster`, built if this map has none
    /// for that size yet.
    fn corrected_grid(&self, raster: [u32; 2]) -> Arc<CorrectedPositions> {
        let lock = || {
            self.corrected_grid
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        if let Some(grid) = lock().as_ref().filter(|grid| grid.raster == raster) {
            return Arc::clone(grid);
        }
        let points = |extent: u32| {
            (extent.saturating_sub(1).div_ceil(CORRECTED_GRID_SPACING) as usize + 1).max(2)
        };
        let (columns, rows) = (points(raster[0]), points(raster[1]));
        let max = raster.map(|extent| extent.saturating_sub(1) as f32);
        let coordinate = |index: usize, points: usize, max: f32| {
            if index + 1 == points {
                max
            } else {
                index as f32 * max / (points - 1) as f32
            }
        };
        // Built without the lock held; two callers at once may both build it.
        let positions = (0..columns * rows)
            .into_par_iter()
            .map(|index| {
                self.corrected_position_extended(
                    [
                        coordinate(index % columns, columns, max[0]),
                        coordinate(index / columns, rows, max[1]),
                    ],
                    raster,
                )
            })
            .collect();
        let grid = Arc::new(CorrectedPositions {
            raster,
            columns,
            rows,
            positions,
        });
        *lock() = Some(Arc::clone(&grid));
        grid
    }

    /// The corrected position of raster position `target` for a grid point
    /// of [`CorrectedPositions`]: [`Self::corrected_position_for_raster`]'s
    /// Newton inversion, but of the map continued past the raster's edges
    /// ([`Self::source_position_extended`]) and with no clamp on the estimate.
    /// A position near an edge whose correction lies just past it then keeps
    /// its true value instead of the edge, so interpolating towards it stays
    /// smooth; [`CorrectedPositions::position`] clamps what it interpolates.
    fn corrected_position_extended(&self, target: [f32; 2], raster: [u32; 2]) -> [f32; 2] {
        let forward = |position: [f32; 2]| {
            let scale = |value: f32, from: u32, to: u32| {
                scale_pixel_coordinate(value, from.max(1), to.max(1))
            };
            let mapped = self.source_position_extended(
                scale(position[0], raster[0], self.width),
                scale(position[1], raster[1], self.height),
            );
            [
                scale(mapped[0], self.width, raster[0]),
                scale(mapped[1], self.height, raster[1]),
            ]
        };
        let mut estimate = target;
        let mut best = target;
        let mut best_error = f32::INFINITY;
        for _ in 0..20 {
            let mapped = forward(estimate);
            let error = [mapped[0] - target[0], mapped[1] - target[1]];
            let residual = error[0].abs().max(error[1].abs());
            if !residual.is_finite() {
                break;
            }
            if residual < best_error {
                best_error = residual;
                best = estimate;
            }
            if residual < 1e-3 {
                break;
            }
            let step = 0.5_f32;
            let mapped_x = forward([estimate[0] + step, estimate[1]]);
            let mapped_y = forward([estimate[0], estimate[1] + step]);
            let j00 = (mapped_x[0] - mapped[0]) / step;
            let j10 = (mapped_x[1] - mapped[1]) / step;
            let j01 = (mapped_y[0] - mapped[0]) / step;
            let j11 = (mapped_y[1] - mapped[1]) / step;
            let determinant = j00 * j11 - j01 * j10;
            let correction = if determinant.is_finite() && determinant.abs() > 1e-5 {
                [
                    (j11 * error[0] - j01 * error[1]) / determinant,
                    (-j10 * error[0] + j00 * error[1]) / determinant,
                ]
            } else {
                error
            };
            if !correction[0].is_finite() || !correction[1].is_finite() {
                break;
            }
            estimate = [
                estimate[0] - correction[0].clamp(-64.0, 64.0),
                estimate[1] - correction[1].clamp(-64.0, 64.0),
            ];
        }
        best
    }

    /// [`Self::source_position`] continued linearly past the map's edges by
    /// its outermost cells, where that one holds the edge value.
    fn source_position_extended(&self, x: f32, y: f32) -> [f32; 2] {
        if !x.is_finite() || !y.is_finite() {
            return [x, y];
        }
        let axis = |value: f32, extent: u32, points: u32| {
            if extent <= 1 {
                return (0, 0, 0.0);
            }
            let position = value / (extent - 1) as f32 * (points - 1) as f32;
            let lower = (position.floor().max(0.0) as u32).min(points - 2);
            (lower, lower + 1, position - lower as f32)
        };
        let (x0, x1, tx) = axis(x, self.width, self.grid_width);
        let (y0, y1, ty) = axis(y, self.height, self.grid_height);
        let load = |px: u32, py: u32| self.coordinates[(py * self.grid_width + px) as usize];
        let (a, b, c, d) = (load(x0, y0), load(x1, y0), load(x0, y1), load(x1, y1));
        std::array::from_fn(|axis| lerp(lerp(a[axis], b[axis], tx), lerp(c[axis], d[axis], tx), ty))
    }

    fn source_position(&self, x: f32, y: f32) -> [f32; 2] {
        if !x.is_finite() || !y.is_finite() {
            return [x, y];
        }
        let gx = if self.width <= 1 {
            0.0
        } else {
            x / (self.width - 1) as f32 * (self.grid_width - 1) as f32
        };
        let gy = if self.height <= 1 {
            0.0
        } else {
            y / (self.height - 1) as f32 * (self.grid_height - 1) as f32
        };
        let gx = gx.clamp(0.0, (self.grid_width - 1) as f32);
        let gy = gy.clamp(0.0, (self.grid_height - 1) as f32);
        let x0 = gx.floor() as u32;
        let y0 = gy.floor() as u32;
        let x1 = (x0 + 1).min(self.grid_width - 1);
        let y1 = (y0 + 1).min(self.grid_height - 1);
        let tx = gx - x0 as f32;
        let ty = gy - y0 as f32;
        let load = |px: u32, py: u32| self.coordinates[(py * self.grid_width + px) as usize];
        let a = load(x0, y0);
        let b = load(x1, y0);
        let c = load(x0, y1);
        let d = load(x1, y1);
        [
            lerp(lerp(a[0], b[0], tx), lerp(c[0], d[0], tx), ty),
            lerp(lerp(a[1], b[1], tx), lerp(c[1], d[1], tx), ty),
        ]
    }
}

fn scale_pixel_coordinate(value: f32, from_extent: u32, to_extent: u32) -> f32 {
    if from_extent <= 1 || to_extent <= 1 {
        0.0
    } else {
        value * (to_extent - 1) as f32 / (from_extent - 1) as f32
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
