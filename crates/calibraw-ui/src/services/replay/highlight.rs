//! The area of a mask as a replay shows it: the mask's coverage, rasterized on
//! the CPU in source pixels and resampled onto the video canvas through the
//! output-to-source map export resamples the photo with
//! (`GeometryInverseMap`), so it lines up with the rendered still through crop,
//! quarter turns, flips, rotation, perspective and the lens map.

use super::frames::PhotoRect;
use crate::pipeline::geometry::GeometryInverseMap;
use crate::pipeline::{GeometryTransform, LoadedRaw, MaskStack};
use rayon::prelude::*;
use std::ops::Range;

/// Samples per output edge when finding the source region the output shows.
const BOUNDARY_SAMPLES: u32 = 64;
/// Coverage resolution of a still highlight relative to the photo on the
/// canvas. Above 1, so that rotation and perspective do not leave the
/// highlight blockier than the photo.
const COVERAGE_OVERSAMPLING: f64 = 1.5;

/// Coverage of mask `index` of `masks` on a canvas of `canvas` pixels, where
/// the photo, developed with `geometry`, lies at `photo`
/// ([`MaskProjector::coverage`]).
pub(super) fn mask_highlight(
    masks: &MaskStack,
    index: usize,
    raw: &LoadedRaw,
    geometry: GeometryTransform,
    photo: PhotoRect,
    canvas: [u32; 2],
) -> Vec<u8> {
    MaskProjector::new(raw, geometry, photo, canvas, COVERAGE_OVERSAMPLING).map_or_else(
        || vec![0u8; canvas[0] as usize * canvas[1] as usize],
        |projector| projector.coverage(masks, index),
    )
}

/// Puts masks on the video canvas over one framing of the photo.
pub(super) struct MaskProjector<'a> {
    raw: &'a LoadedRaw,
    map: GeometryInverseMap<'a>,
    photo: PhotoRect,
    canvas: [u32; 2],
    /// The canvas columns and rows the photo covers.
    visible: [Range<u32>; 2],
    /// The source pixels `[x, y, width, height]` the photo shows, and the size
    /// masks are rasterized over them.
    region: [u32; 4],
    extent: [u32; 2],
    /// The source position of each visible canvas pixel, row by row.
    positions: Vec<[f32; 2]>,
}

impl<'a> MaskProjector<'a> {
    /// For the photo developed with `geometry` and shown at `photo`. Coverage
    /// is rasterized at `oversampling` times that size. `None` when the canvas
    /// shows none of the photo.
    pub(super) fn new(
        raw: &'a LoadedRaw,
        geometry: GeometryTransform,
        photo: PhotoRect,
        canvas: [u32; 2],
        oversampling: f64,
    ) -> Option<Self> {
        let map = GeometryInverseMap::new_with_lens(
            geometry,
            raw.lens_geometry.as_deref(),
            raw.width,
            raw.height,
            photo.size[0],
            photo.size[1],
        );
        let region = shown_source_region(map, [raw.width, raw.height])?;
        let visible = photo.visible(canvas);
        let [columns, rows] = visible.clone();
        if columns.is_empty() || rows.is_empty() {
            return None;
        }
        let mut positions = vec![[0.0; 2]; columns.len() * rows.len()];
        positions
            .par_chunks_mut(columns.len())
            .zip(rows.into_par_iter())
            .for_each(|(row, y)| {
                let y = (y as i32 - photo.origin[1]) as f32;
                for (position, x) in row.iter_mut().zip(columns.clone()) {
                    *position = map.source_position((x as i32 - photo.origin[0]) as f32, y);
                }
            });
        Some(Self {
            raw,
            map,
            photo,
            canvas,
            visible,
            region,
            extent: coverage_extent(region, photo.size, oversampling),
            positions,
        })
    }

    /// Coverage of mask `index` of `masks`, one byte per canvas pixel. 255
    /// marks full coverage at the mask's full opacity, so a faint mask still
    /// shows clearly; the canvas outside the photo is 0.
    pub(super) fn coverage(&self, masks: &MaskStack, index: usize) -> Vec<u8> {
        let source_size = [self.raw.width, self.raw.height];
        let lens = self.raw.lens_geometry.as_deref();
        let values =
            masks.rasterize_layer_region(index, self.extent, self.region, source_size, lens);
        // The raster includes the mask's opacity; divide it out so the
        // highlight shows where the mask applies, not how strongly.
        let opacity = masks
            .masks
            .get(index)
            .map_or(1.0, |mask| mask.opacity.clamp(1e-6, 1.0));
        let raster = CoverageRaster {
            values: &values,
            extent: self.extent,
            region: self.region,
        };
        let [width, height] = source_size.map(|edge| edge as f32);
        let [columns, rows] = &self.visible;
        let mut canvas = vec![0u8; self.canvas[0] as usize * self.canvas[1] as usize];
        canvas
            .par_chunks_mut(self.canvas[0] as usize)
            .skip(rows.start as usize)
            .zip(self.positions.par_chunks(columns.len()))
            .for_each(|(row, positions)| {
                let row = &mut row[columns.start as usize..columns.end as usize];
                for (value, &[x, y]) in row.iter_mut().zip(positions) {
                    if x < -0.5 || y < -0.5 || x > width - 0.5 || y > height - 0.5 {
                        continue;
                    }
                    let covered = raster.sample(x, y) / opacity;
                    *value = (covered * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            });
        canvas
    }

    /// The canvas columns and rows the photo covers.
    pub(super) fn visible(&self) -> &[Range<u32>; 2] {
        &self.visible
    }

    /// The canvas size in pixels.
    pub(super) fn canvas(&self) -> [u32; 2] {
        self.canvas
    }

    /// Pixels of the photo across each canvas pixel, not counting what a
    /// perspective correction adds.
    pub(super) fn source_scale(&self) -> f32 {
        let longer = |[width, height]: [u32; 2]| width.max(height).max(1) as f32;
        longer([self.region[2], self.region[3]]) / longer(self.photo.size)
    }

    /// The photo's own size in pixels, which mask coordinates are shares of.
    pub(super) fn source_size(&self) -> [f32; 2] {
        [self.raw.width, self.raw.height].map(|edge| edge as f32)
    }

    /// The canvas position of a point of a radial or linear shape, which lie
    /// on the lens-corrected photo, in pixels of the photo from its top left
    /// corner. `None` beyond the horizon of a perspective correction.
    pub(super) fn shape_point(&self, [x, y]: [f32; 2]) -> Option<[f32; 2]> {
        // The map counts from the centre of the first pixel, on both sides.
        let output = self
            .map
            .source_from_output()
            .inverse()
            .apply([x - 0.5, y - 0.5]);
        output
            .iter()
            .all(|value| value.is_finite())
            .then(|| [0, 1].map(|axis| output[axis] + self.photo.origin[axis] as f32))
    }

    /// The canvas position of a point of a brush stroke, which lie on the
    /// photo as captured; otherwise as [`Self::shape_point`].
    pub(super) fn stroke_point(&self, point: [f32; 2]) -> Option<[f32; 2]> {
        let Some(lens) = self.raw.lens_geometry.as_deref() else {
            return self.shape_point(point);
        };
        let corrected = lens.corrected_position_for_raster(
            point[0] - 0.5,
            point[1] - 0.5,
            self.raw.width,
            self.raw.height,
        );
        self.shape_point(corrected.map(|value| value + 0.5))
    }
}

/// The source pixels `[x, y, width, height]` the output shows, or `None` when
/// it shows none of the source. The map is continuous and one to one, so the
/// output's border bounds what its interior shows.
fn shown_source_region(map: GeometryInverseMap<'_>, source_size: [u32; 2]) -> Option<[u32; 4]> {
    let [output_width, output_height] = map.output_size().map(|size| size as f32);
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for step in 0..=BOUNDARY_SAMPLES {
        let t = step as f32 / BOUNDARY_SAMPLES as f32;
        // Output pixel positions run from -0.5 to size - 0.5 across the
        // pixels' outer edges.
        let x = t * output_width - 0.5;
        let y = t * output_height - 0.5;
        for [output_x, output_y] in [
            [x, -0.5],
            [x, output_height - 0.5],
            [-0.5, y],
            [output_width - 0.5, y],
        ] {
            let position = map.source_position(output_x, output_y);
            for axis in 0..2 {
                if position[axis].is_finite() {
                    min[axis] = min[axis].min(position[axis]);
                    max[axis] = max[axis].max(position[axis]);
                }
            }
        }
    }
    // Source pixel centres sit at whole numbers; one pixel of margin keeps
    // the bilinear footprint of the outermost samples inside the region.
    let start = |axis: usize| {
        (min[axis] - 1.0)
            .floor()
            .clamp(0.0, source_size[axis] as f32) as u32
    };
    let end = |axis: usize| {
        (max[axis] + 2.0)
            .ceil()
            .clamp(0.0, source_size[axis] as f32) as u32
    };
    let [x0, y0] = [start(0), start(1)];
    let [x1, y1] = [end(0), end(1)];
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
}

/// Raster size for `region`: `oversampling` times the photo's size on the
/// canvas, never more than one sample per source pixel.
fn coverage_extent(region: [u32; 4], photo: [u32; 2], oversampling: f64) -> [u32; 2] {
    let region_edge = f64::from(region[2].max(region[3]));
    let photo_edge = f64::from(photo[0].max(photo[1]));
    let scale = (oversampling * photo_edge / region_edge).min(1.0);
    [region[2], region[3]].map(|size| ((f64::from(size) * scale).ceil() as u32).max(1))
}

/// Mask coverage over a source region, one value from 0 to 1 per raster pixel.
struct CoverageRaster<'a> {
    values: &'a [u8],
    extent: [u32; 2],
    /// The source pixels `[x, y, width, height]` the raster spans.
    region: [u32; 4],
}

impl CoverageRaster<'_> {
    /// Bilinear coverage at a source pixel position (centres at whole numbers).
    fn sample(&self, source_x: f32, source_y: f32) -> f32 {
        let [extent_width, extent_height] = self.extent;
        let [region_x, region_y, region_width, region_height] = self.region;
        // Raster pixel centres sit at half steps across the region.
        let x =
            (source_x + 0.5 - region_x as f32) * extent_width as f32 / region_width as f32 - 0.5;
        let y =
            (source_y + 0.5 - region_y as f32) * extent_height as f32 / region_height as f32 - 0.5;
        let max_x = extent_width.saturating_sub(1) as f32;
        let max_y = extent_height.saturating_sub(1) as f32;
        let x = x.clamp(0.0, max_x);
        let y = y.clamp(0.0, max_y);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = (
            (x0 + 1).min(extent_width as usize - 1),
            (y0 + 1).min(extent_height as usize - 1),
        );
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at =
            |px: usize, py: usize| f32::from(self.values[py * extent_width as usize + px]) / 255.0;
        let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * fx;
        let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * fx;
        top + (bottom - top) * fy
    }
}
