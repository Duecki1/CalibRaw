//! What a Remove job fills: a brush stroke or an area-tool selection, as a
//! native-pixel mask.

use super::*;
use crate::pipeline::{Area, MaskCombineMode, MaskGeometry};
use rayon::prelude::*;

/// The longest edge, in pixels, at which a selection's bounds are
/// rasterized. Larger selections are rasterized smaller and sampled up: an
/// edge a few native pixels off is covered by the dilation.
const SELECTION_RASTER_EDGE: u32 = 2048;
/// The longest edge of the whole-image pass that finds a selection's bounds.
const BOUNDS_RASTER_EDGE: u32 = 1024;
/// Coverage at least this strong is filled.
const SELECTED_COVERAGE: f32 = 0.5;

/// The area tools Remove offers. A linear gradient would select half the
/// photo, and range masks scattered pixels, which Big-LaMa does not fill well.
pub const REMOVE_AREA_KINDS: [MaskKind; 4] = [
    MaskKind::Brush,
    MaskKind::Object,
    MaskKind::Path,
    MaskKind::Radial,
];

/// What a Remove job is asked to fill.
#[derive(Clone, Debug, PartialEq)]
pub enum RemoveSelection {
    Brush(RemoveBrushStroke),
    Area(Area),
}

impl RemoveSelection {
    /// The stroke's saved area and the dilated native mask to fill, in an
    /// image of `width` by `height` pixels; `None` when nothing is selected.
    ///
    /// A selection made only of added brush strokes fills as a brush stroke
    /// does, and is saved as one.
    pub fn into_target(self, width: u32, height: u32) -> Option<(RemoveArea, RemoveMask)> {
        let area = match self {
            Self::Brush(brush) => return brush_target(brush, width, height),
            Self::Area(area) => area,
        };
        if let Some(brush) = brushed_only(&area, width, height) {
            return brush_target(brush, width, height);
        }
        let kind = area.parts().first()?.kind;
        let mask = selection_mask(&area, width, height)?;
        let dilation = (mask.max_half_width() * 0.06).round().clamp(1.0, 12.0) as u32;
        let mask = mask.dilated(dilation, width, height);
        Some((RemoveArea::Selection { kind }, mask))
    }
}

fn brush_target(
    mut brush: RemoveBrushStroke,
    width: u32,
    height: u32,
) -> Option<(RemoveArea, RemoveMask)> {
    if brush.dilation_radius == 0 {
        brush.dilation_radius = adaptive_remove_dilation(&brush.points);
    }
    let mask = rasterize_remove_brush(width, height, &brush)?;
    Some((RemoveArea::Brush(brush), mask))
}

/// The brush stroke an area made only of added, full-strength brush parts
/// amounts to, in native pixels.
fn brushed_only(area: &Area, width: u32, height: u32) -> Option<RemoveBrushStroke> {
    let shortest = width.min(height).max(1) as f32;
    let mut points = Vec::new();
    for part in area.parts() {
        let MaskGeometry::Brush { dabs, .. } = &part.geometry else {
            return None;
        };
        if part.combine != MaskCombineMode::Add
            || part.invert
            || part.opacity < 1.0
            || dabs.iter().any(|dab| dab.opacity <= 0.0)
        {
            return None;
        }
        points.extend(dabs.iter().map(|dab| RemoveBrushPoint {
            x: dab.center[0] * width as f32,
            y: dab.center[1] * height as f32,
            radius: dab.size * shortest,
        }));
    }
    (!points.is_empty() && points.len() <= REMOVE_MAX_POINTS_PER_STROKE).then_some(
        RemoveBrushStroke {
            points,
            dilation_radius: 0,
        },
    )
}

/// The pixels of an image of `width` by `height` that `area` selects.
fn selection_mask(area: &Area, width: u32, height: u32) -> Option<RemoveMask> {
    let bounds = selection_bounds(area, width, height)?;
    let scale = (SELECTION_RASTER_EDGE as f32 / bounds.width.max(bounds.height) as f32).min(1.0);
    let extent = [
        ((bounds.width as f32 * scale).round() as u32).max(1),
        ((bounds.height as f32 * scale).round() as u32).max(1),
    ];
    let coverage = area.coverage(
        extent,
        [bounds.x, bounds.y, bounds.width, bounds.height],
        [width, height],
    );
    let pixels = if extent == [bounds.width, bounds.height] {
        coverage
            .iter()
            .map(|&value| selected(value))
            .collect::<Vec<_>>()
    } else {
        sample_up(&coverage, extent, bounds)
    };
    RemoveMask { bounds, pixels }.shrunk()
}

fn selected(coverage: f32) -> u8 {
    if coverage >= SELECTED_COVERAGE {
        255
    } else {
        0
    }
}

/// Bilinear `coverage` of `extent` pixels over `bounds`, thresholded at
/// each native pixel of `bounds`.
fn sample_up(coverage: &[f32], extent: [u32; 2], bounds: NativeRect) -> Vec<u8> {
    let axis = |index: u32, native: u32, raster: u32| {
        let position = ((index as f32 + 0.5) * raster as f32 / native as f32 - 0.5)
            .clamp(0.0, (raster - 1) as f32);
        let lower = position.floor() as usize;
        let upper = (lower + 1).min(raster as usize - 1);
        (lower, upper, position - lower as f32)
    };
    let columns = (0..bounds.width)
        .map(|x| axis(x, bounds.width, extent[0]))
        .collect::<Vec<_>>();
    let row_stride = extent[0] as usize;
    let mut pixels = vec![0u8; bounds.width as usize * bounds.height as usize];
    pixels
        .par_chunks_mut(bounds.width as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let (y0, y1, fy) = axis(y as u32, bounds.height, extent[1]);
            let top = &coverage[y0 * row_stride..][..row_stride];
            let bottom = &coverage[y1 * row_stride..][..row_stride];
            for (pixel, &(x0, x1, fx)) in row.iter_mut().zip(&columns) {
                let upper = top[x0] + (top[x1] - top[x0]) * fx;
                let lower = bottom[x0] + (bottom[x1] - bottom[x0]) * fx;
                *pixel = selected(upper + (lower - upper) * fy);
            }
        });
    pixels
}

/// The native bounds of what `area` covers, found on a small whole-image
/// raster and widened by two of its pixels so no covered native pixel falls
/// outside.
fn selection_bounds(area: &Area, width: u32, height: u32) -> Option<NativeRect> {
    if width == 0 || height == 0 {
        return None;
    }
    let scale = (BOUNDS_RASTER_EDGE as f32 / width.max(height) as f32).min(1.0);
    let extent = [
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    ];
    let coverage = area.coverage(extent, [0, 0, width, height], [width, height]);
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for (index, &value) in coverage.iter().enumerate() {
        if value > 0.0 {
            let (x, y) = (index as u32 % extent[0], index as u32 / extent[0]);
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    if right <= left || bottom <= top {
        return None;
    }
    let native = |raster: u32, native: u32, extent: u32| {
        ((raster as u64 * native as u64).div_ceil(extent as u64) as u32).min(native)
    };
    let x0 = native(left.saturating_sub(2), width, extent[0]).saturating_sub(1);
    let y0 = native(top.saturating_sub(2), height, extent[1]).saturating_sub(1);
    let x1 = native((right + 2).min(extent[0]), width, extent[0]);
    let y1 = native((bottom + 2).min(extent[1]), height, extent[1]);
    Some(NativeRect {
        x: x0,
        y: y0,
        width: x1.saturating_sub(x0).max(1),
        height: y1.saturating_sub(y0).max(1),
    })
}

impl RemoveMask {
    /// The mask grown by `radius` native pixels, within an image of `width`
    /// by `height` pixels.
    pub fn dilated(&self, radius: u32, width: u32, height: u32) -> Self {
        if radius == 0 {
            return self.clone();
        }
        let x0 = self.bounds.x.saturating_sub(radius);
        let y0 = self.bounds.y.saturating_sub(radius);
        let x1 = self.bounds.right().saturating_add(radius).min(width);
        let y1 = self.bounds.bottom().saturating_add(radius).min(height);
        let bounds = NativeRect {
            x: x0,
            y: y0,
            width: x1.saturating_sub(x0),
            height: y1.saturating_sub(y0),
        };
        // Pad by one pixel: the chamfer passes leave the border as it starts.
        let grid_width = bounds.width as usize + 2;
        let grid_height = bounds.height as usize + 2;
        let mut distance = vec![CHAMFER_FAR; grid_width * grid_height];
        for y in bounds.y..bounds.bottom() {
            for x in bounds.x..bounds.right() {
                if self.contains_global(x, y) {
                    let index =
                        (y - bounds.y + 1) as usize * grid_width + (x - bounds.x + 1) as usize;
                    distance[index] = 0;
                }
            }
        }
        chamfer_distances(&mut distance, grid_width, grid_height);
        let reach = radius * CHAMFER_ORTHOGONAL;
        let mut pixels = vec![0u8; bounds.width as usize * bounds.height as usize];
        for (y, row) in pixels.chunks_exact_mut(bounds.width as usize).enumerate() {
            let grid_row = &distance[(y + 1) * grid_width + 1..][..bounds.width as usize];
            for (pixel, &distance) in row.iter_mut().zip(grid_row) {
                if distance <= reach {
                    *pixel = 255;
                }
            }
        }
        Self { bounds, pixels }
    }
}
