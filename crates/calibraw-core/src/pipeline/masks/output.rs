//! A mask's coverage in an export's output frame, for writing it as an image
//! that lies over the exported photo.
//!
//! The coverage is the one the export applies (components combined, then the
//! mask's invert and opacity; [`MaskRegion`]), rasterized in native photo
//! space and resampled through the export's own output map
//! ([`GeometryInverseMap`]: crop, quarter turns, flips, rotation, perspective,
//! aspect stretch and lens). The export resamples the developed photo through
//! the same map with its own filter, so the two agree within interpolation,
//! not bit for bit.
//!
//! Coordinates: native pixel centres lie at integers, as
//! [`GeometryInverseMap::source_position`] returns them; output pixel `(0, 0)`
//! is the top-left one. Samples are unorm16: 0 is not selected, 65535 fully
//! selected.

use super::*;
use crate::pipeline::geometry::GeometryInverseMap;
use crate::pipeline::{mask_region_texture_extent, GeometryTransform};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

/// Output rows of one strip and columns of one tile.
const TILE_EDGE: u32 = 512;
/// The longest edge a tile's native region is rasterized at; a larger region
/// is rasterized smaller, as the export does with its mask atlas
/// ([`mask_region_texture_extent`]). It bounds a tile's coverage at 64 MB.
const MAX_REGION_EDGE: u32 = 4096;

/// The output frame of an export of a photo `raw_size` pixels large.
#[derive(Clone, Copy, Debug)]
pub struct MaskOutput<'a> {
    raw_size: [u32; 2],
    lens: Option<&'a LensGeometryMap>,
    geometry: GeometryTransform,
    size: [u32; 2],
}

/// Why [`MaskOutput::write_layer`] stopped.
#[derive(Debug)]
pub enum MaskOutputError {
    Cancelled,
    /// The sink failed.
    Io(std::io::Error),
}

impl fmt::Display for MaskOutputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("cancelled"),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for MaskOutputError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cancelled => None,
            Self::Io(error) => Some(error),
        }
    }
}

impl<'a> MaskOutput<'a> {
    /// The full-size output of `geometry` over a photo of `raw_width` ×
    /// `raw_height` native pixels whose lens map is `lens`, as an export
    /// without resize or frame writes it.
    pub fn new(
        raw_width: u32,
        raw_height: u32,
        lens: Option<&'a LensGeometryMap>,
        geometry: GeometryTransform,
    ) -> Self {
        let geometry = geometry.sanitized();
        let (width, height) = geometry.crop_pixel_dimensions(raw_width, raw_height);
        Self {
            raw_size: [raw_width.max(1), raw_height.max(1)],
            lens,
            geometry,
            size: [width, height],
        }
    }

    /// Width and height of the output, in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Writes the coverage of `masks.masks[layer]` over the output, top to
    /// bottom, handing `sink` whole rows (unorm16, native endian), up to
    /// [`TILE_EDGE`] at a time. A layer the stack lacks writes zeros.
    /// `cancel` is checked between tiles.
    pub fn write_layer(
        &self,
        masks: &MaskStack,
        layer: usize,
        cancel: &AtomicBool,
        mut sink: impl FnMut(&[u16]) -> std::io::Result<()>,
    ) -> Result<(), MaskOutputError> {
        // Rasterizing a layer reads only that mask and the subject
        // refinement, so a stack of the one mask covers the same and each
        // tile's crop copies one mask instead of all of them.
        let single = MaskStack {
            masks: masks.masks.get(layer).cloned().into_iter().collect(),
            global_effects: Vec::new(),
            scene_depth: None,
            selected_mask: None,
            selected_component: None,
            subject_refinement: masks.subject_refinement.clone(),
        };
        let [raw_width, raw_height] = self.raw_size;
        // Grow, Feather and range filters read a neighbourhood, so a tile's
        // region keeps the margin the export's tiles keep
        // (`tile_mask_source_region` in calibraw-gpu).
        let margin = single.raster_margin_pixels(raw_width, raw_height);
        let [width, height] = self.size;
        let map = GeometryInverseMap::new_with_lens(
            self.geometry,
            self.lens,
            raw_width,
            raw_height,
            width,
            height,
        );
        let row_len = width as usize;
        let mut strip = vec![0u16; row_len * TILE_EDGE as usize];
        let mut positions = Vec::with_capacity((TILE_EDGE * TILE_EDGE) as usize);
        for top in (0..height).step_by(TILE_EDGE as usize) {
            let rows = TILE_EDGE.min(height - top);
            for left in (0..width).step_by(TILE_EDGE as usize) {
                if cancel.load(Ordering::Acquire) {
                    return Err(MaskOutputError::Cancelled);
                }
                let columns = TILE_EDGE.min(width - left);
                positions.clear();
                positions.par_extend((0..rows).into_par_iter().flat_map_iter(|row| {
                    (0..columns).map(move |column| {
                        map.source_position((left + column) as f32, (top + row) as f32)
                    })
                }));
                let tile = strip.par_chunks_mut(row_len).take(rows as usize);
                let Some(region) = source_region(&positions, margin, self.raw_size) else {
                    tile.for_each(|row| row[left as usize..(left + columns) as usize].fill(0));
                    continue;
                };
                let extent = mask_region_texture_extent(region, MAX_REGION_EDGE);
                let coverage = single
                    .region(region, self.raw_size)
                    .rasterize_layer_coverage(0, extent, self.lens);
                let raster = RegionRaster {
                    coverage: &coverage,
                    region,
                    extent,
                    raw_size: self.raw_size,
                };
                tile.zip(positions.par_chunks(columns as usize))
                    .for_each(|(row, positions)| {
                        let row = &mut row[left as usize..(left + columns) as usize];
                        for (sample, &[x, y]) in row.iter_mut().zip(positions) {
                            let value = raster.sample(x, y).clamp(0.0, 1.0);
                            *sample = (value * 65535.0 + 0.5) as u16;
                        }
                    });
                raster_buffers::recycle(coverage);
            }
            sink(&strip[..row_len * rows as usize]).map_err(MaskOutputError::Io)?;
        }
        Ok(())
    }
}

/// The native region `[x, y, width, height]` a tile whose output pixels show
/// `positions` reads: their bounds, grown by one pixel for the bilinear
/// neighbours and by `margin`, within the photo. `None` when the tile shows
/// none of the photo.
fn source_region(positions: &[[f32; 2]], margin: u32, raw_size: [u32; 2]) -> Option<[u32; 4]> {
    let [raw_width, raw_height] = raw_size.map(|edge| edge as f32);
    let (low, high) = positions
        .iter()
        .filter(|[x, y]| in_photo(*x, *y, raw_width, raw_height))
        .fold(
            ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]),
            |(low, high), &[x, y]| {
                (
                    [low[0].min(x), low[1].min(y)],
                    [high[0].max(x), high[1].max(y)],
                )
            },
        );
    if low[0] > high[0] {
        return None;
    }
    let reach = 1 + i64::from(margin);
    let start =
        |value: f32, edge: u32| (value.floor() as i64 - reach).clamp(0, i64::from(edge - 1));
    let end = |value: f32, edge: u32, start: i64| {
        (value.ceil() as i64 + reach + 1).clamp(start + 1, i64::from(edge))
    };
    let x0 = start(low[0], raw_size[0]);
    let y0 = start(low[1], raw_size[1]);
    let x1 = end(high[0], raw_size[0], x0);
    let y1 = end(high[1], raw_size[1], y0);
    Some([x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
}

/// Whether native position `(x, y)` lies on the photo: within half a pixel
/// of its outer pixel centres, the rule of `sample_thumbnail_rgba_bilinear`
/// and of the export's resampler.
fn in_photo(x: f32, y: f32, width: f32, height: f32) -> bool {
    x.is_finite()
        && y.is_finite()
        && x >= -0.5
        && y >= -0.5
        && x <= width - 0.5
        && y <= height - 0.5
}

/// A layer's coverage rasterized over a native region.
struct RegionRaster<'a> {
    coverage: &'a [f32],
    region: [u32; 4],
    extent: [u32; 2],
    raw_size: [u32; 2],
}

impl RegionRaster<'_> {
    /// The coverage at native position `(x, y)`, bilinearly interpolated; 0
    /// off the photo.
    fn sample(&self, x: f32, y: f32) -> f32 {
        let [raw_width, raw_height] = self.raw_size.map(|edge| edge as f32);
        if !in_photo(x, y, raw_width, raw_height) || self.coverage.is_empty() {
            return 0.0;
        }
        let [width, height] = self.extent;
        // Raster pixel `i` spans native `[x0 - 0.5 + i / s, x0 - 0.5 + (i + 1) / s]`
        // for scale `s = extent / region`, so its centre lies at
        // `x0 - 0.5 + (i + 0.5) / s`; at `s = 1` raster pixels are native ones.
        let raster = |position: f32, origin: u32, region: u32, extent: u32| {
            let scale = extent as f32 / region.max(1) as f32;
            ((position - origin as f32 + 0.5) * scale - 0.5).clamp(0.0, (extent - 1) as f32)
        };
        let u = raster(x, self.region[0], self.region[2], width);
        let v = raster(y, self.region[1], self.region[3], height);
        let (x0, y0) = (u.floor() as u32, v.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
        let (tx, ty) = (u - x0 as f32, v - y0 as f32);
        let load = |px: u32, py: u32| self.coverage[py as usize * width as usize + px as usize];
        let top = load(x0, y0) * (1.0 - tx) + load(x1, y0) * tx;
        let bottom = load(x0, y1) * (1.0 - tx) + load(x1, y1) * tx;
        top * (1.0 - ty) + bottom * ty
    }
}
