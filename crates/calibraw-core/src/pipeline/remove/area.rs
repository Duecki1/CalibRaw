//! What a Remove job fills: a brush stroke or an area-tool selection, as a
//! native-pixel mask.

use super::*;
use crate::pipeline::masks::mask_grow_radius;
use crate::pipeline::{Area, MaskCombineMode, MaskGeometry};
/// Bound temporary coverage buffers without downsampling the final selection.
const COVERAGE_CHUNK_PIXELS: u32 = 2048 * 2048;
/// The longest edge of the whole-image pass that finds a selection's bounds.
const BOUNDS_RASTER_EDGE: u32 = 1024;
/// Coverage at least this strong is filled.
const SELECTED_COVERAGE: f32 = 0.5;
/// The Grow added to an Object part, 0.25% of the photo's shorter edge. A
/// model's outline runs along the object, but the object's blur and glow reach
/// past it. A fill that stops at the outline leaves them as a rim, and matches
/// its colours to them. They were measured to fade out 5 to 12 native pixels
/// from the outline at 20 to 33 megapixels
/// (docs/rework/DENOISE_REMOVE_MODELS.md, "Object fringes and specks").
const OBJECT_FRINGE_GROW: f32 = 0.05;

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

/// What a Remove job fills.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoveTarget {
    /// How the stroke is saved.
    pub area: RemoveArea,
    /// The native pixels to fill: what was drawn, and objects with their
    /// fringe.
    pub mask: RemoveMask,
    /// Native pixels the mask reaches past an object's outline; 0 without one.
    pub(super) fringe: u32,
}

impl RemoveSelection {
    /// What to fill in an image of `width` by `height` pixels; `None` when
    /// nothing is selected.
    ///
    /// A selection made only of added brush strokes fills as a brush stroke
    /// does, and is saved as one.
    pub fn into_target(self, width: u32, height: u32) -> Option<RemoveTarget> {
        let area = match self {
            Self::Brush(brush) => return brush_target(brush, width, height),
            Self::Area(area) => area,
        };
        if let Some(brush) = brushed_only(&area, width, height) {
            return brush_target(brush, width, height);
        }
        let kind = area.parts().first()?.kind;
        let selected = selection_mask(&area, width, height)?;
        let (mask, fringe) = with_object_fringe(area, selected, width, height);
        Some(RemoveTarget {
            area: RemoveArea::Selection { kind },
            mask,
            fringe,
        })
    }
}

/// `selected`, the pixels `area` selects, with the fringe of the objects it
/// adds, and how many native pixels that reaches. Drawn parts and
/// subtractions keep their edges.
fn with_object_fringe(
    mut area: Area,
    mut selected: RemoveMask,
    width: u32,
    height: u32,
) -> (RemoveMask, u32) {
    let mut added = false;
    for part in area.parts_mut() {
        if part.combine == MaskCombineMode::Subtract {
            continue;
        }
        if let MaskGeometry::Object { grow, .. } = &mut part.geometry {
            *grow += OBJECT_FRINGE_GROW;
            added = true;
        }
    }
    if !added {
        return (selected, 0);
    }
    let Some(mut grown) = selection_mask(&area, width, height) else {
        return (selected, 0);
    };
    // Growing also surrounds what a later part subtracts, and stray specks.
    // Only a fringe beside an object that is still selected counts.
    let fringe = mask_grow_radius(width.min(height) as f32, OBJECT_FRINGE_GROW).ceil() as u32;
    grown.intersect(&selected.without_specks().dilated(fringe, width, height));
    selected.add(&grown);
    (selected, fringe)
}

fn brush_target(mut brush: RemoveBrushStroke, width: u32, height: u32) -> Option<RemoveTarget> {
    // The mask used for compositing must match the painted area.
    brush.dilation_radius = 0;
    let mask = rasterize_remove_brush(width, height, &brush)?;
    Some(RemoveTarget {
        area: RemoveArea::Brush(brush),
        mask,
        fringe: 0,
    })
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
        if !part.enabled
            || part.combine != MaskCombineMode::Add
            || part.invert
            || part.opacity < 1.0
            || dabs
                .iter()
                .any(|dab| dab.opacity < 1.0 || dab.feather > 0.0 || dab.size > 0.5)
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
    let mut pixels = Vec::with_capacity(bounds.width as usize * bounds.height as usize);
    let columns = bounds.width as usize;
    let rows = (COVERAGE_CHUNK_PIXELS / bounds.width).max(1);
    // Rows beyond a chunk that decide its coverage, where a part is grown.
    let margin = area.shape_margin([width, height]);
    for y in (bounds.y..bounds.bottom()).step_by(rows as usize) {
        let n = rows.min(bounds.bottom() - y);
        let top = y.saturating_sub(margin).max(bounds.y);
        let bottom = (y + n).saturating_add(margin).min(bounds.bottom());
        let coverage = area.coverage(
            [bounds.width, bottom - top],
            [bounds.x, top, bounds.width, bottom - top],
            [width, height],
        );
        pixels.extend(
            coverage
                .into_iter()
                .skip((y - top) as usize * columns)
                .take(n as usize * columns)
                .map(|value| if value >= SELECTED_COVERAGE { 255 } else { 0 }),
        );
    }
    RemoveMask { bounds, pixels }.shrunk()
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
    /// Extra context hidden from the model only. The patch alpha still comes
    /// from the exact mask to fill, including subtractions and holes.
    pub fn inference_context(&self, area: &RemoveArea, width: u32, height: u32) -> Self {
        let radius = match area {
            RemoveArea::Brush(brush) => adaptive_remove_dilation(&brush.points),
            RemoveArea::Selection { .. } => {
                (self.max_half_width() * 0.06).round().clamp(1.0, 12.0) as u32
            }
        };
        self.dilated(radius, width, height)
    }

    /// The mask grown by `radius` native pixels, within an image of `width`
    /// by `height` pixels.
    fn dilated(&self, radius: u32, width: u32, height: u32) -> Self {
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
