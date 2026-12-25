//! A DNG's OpcodeList2, applied to the stage-2 image: the ActiveArea's samples
//! as linear reference values, black at 0 and white at 1 (DNG 1.6, chapters 5
//! and 7). The operations run in file order.
//!
//! A GainMap that reaches the whole photo is not baked into the samples: it
//! becomes the photo's lens shading, which the GPU applies after highlight
//! reconstruction, so clipped samples stay recognizable and brightened ones
//! keep their range. It stays in the samples where it changes only a part of
//! the photo, or where a later operation needs its result.
//!
//! The specification clips the image to 0..=1 after each operation. A mosaic
//! departs from it in two ways, as the rest of the decode does: samples below
//! black keep their distance to it, so read noise still averages to black, and
//! samples at white stay there, so highlight reconstruction finds them.

use super::dng_gain_map::GainMap;
use super::dng_opcodes::{self, Opcode, Reader, Region};
use super::CompactPixelMap;
use crate::pipeline::{CfaKind, LensShadingMap};
use anyhow::{bail, ensure, Context, Result};
use rayon::prelude::*;

const MAP_TABLE: u32 = 7;
const MAP_POLYNOMIAL: u32 = 8;
const GAIN_MAP: u32 = 9;
const DELTA_PER_ROW: u32 = 10;
const DELTA_PER_COLUMN: u32 = 11;
const SCALE_PER_ROW: u32 = 12;
const SCALE_PER_COLUMN: u32 = 13;
/// The DNG version that defined these opcodes.
const OPCODE_VERSION: u32 = 0x0103_0000;

/// What the stage-2 image records at each pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage2Layout {
    /// One plane, a sensor mosaic.
    Mosaic(CfaKind),
    /// Three planes, a demosaiced LinearRaw image.
    Rgb,
}

impl Stage2Layout {
    fn planes(self) -> usize {
        match self {
            Self::Mosaic(_) => 1,
            Self::Rgb => 3,
        }
    }
}

enum Axis {
    Row,
    Column,
}

/// How an operation changes a sample.
enum Change {
    /// A table over the 16-bit range; samples past its end take its last entry.
    Table(Vec<u16>),
    /// Coefficients in increasing order.
    Polynomial(Vec<f64>),
    Gain(GainMap),
    /// One value for each affected row or column.
    Offset(Axis, Vec<f32>),
    Scale(Axis, Vec<f32>),
}

struct Operation {
    region: Region,
    change: Change,
}

impl Operation {
    fn read(opcode: &Opcode<'_>, planes: usize) -> Result<Self> {
        ensure!(
            opcode.version <= OPCODE_VERSION,
            "version {:#010x} is newer than CalibRaw reads",
            opcode.version
        );
        let mut reader = Reader::new(opcode.params);
        let (region, change) = match opcode.id {
            GAIN_MAP => {
                let (region, map) = GainMap::read(opcode.params)?;
                (region, Change::Gain(map))
            }
            MAP_TABLE => {
                let region = Region::read(&mut reader)?;
                let count = reader.u32()? as usize;
                ensure!(
                    count > 0 && count.checked_mul(2) == Some(reader.remaining()),
                    "MapTable size differs from its entries"
                );
                let table = (0..count).map(|_| reader.u16()).collect::<Result<_>>()?;
                (region, Change::Table(table))
            }
            MAP_POLYNOMIAL => {
                const MAX_DEGREE: usize = 8;
                let region = Region::read(&mut reader)?;
                let degree = reader.u32()? as usize;
                ensure!(
                    degree <= MAX_DEGREE && reader.remaining() == (degree + 1) * 8,
                    "MapPolynomial of degree {degree} has {} bytes of coefficients",
                    reader.remaining()
                );
                let coefficients = (0..=degree)
                    .map(|_| reader.f64())
                    .collect::<Result<Vec<_>>>()?;
                ensure!(
                    coefficients.iter().all(|value| value.is_finite()),
                    "MapPolynomial has non-finite coefficients"
                );
                (region, Change::Polynomial(coefficients))
            }
            DELTA_PER_ROW | DELTA_PER_COLUMN | SCALE_PER_ROW | SCALE_PER_COLUMN => {
                let region = Region::read(&mut reader)?;
                let (axis, lines) = if matches!(opcode.id, DELTA_PER_ROW | SCALE_PER_ROW) {
                    (Axis::Row, region.rows())
                } else {
                    (Axis::Column, region.columns())
                };
                let count = reader.u32()? as usize;
                ensure!(
                    count == lines && count.checked_mul(4) == Some(reader.remaining()),
                    "{count} values for {lines} rows or columns"
                );
                let values = (0..count)
                    .map(|_| reader.f32())
                    .collect::<Result<Vec<_>>>()?;
                ensure!(
                    values.iter().all(|value| value.is_finite()),
                    "non-finite row or column values"
                );
                let change = if matches!(opcode.id, DELTA_PER_ROW | DELTA_PER_COLUMN) {
                    Change::Offset(axis, values)
                } else {
                    Change::Scale(axis, values)
                };
                (region, change)
            }
            _ => bail!("unsupported in OpcodeList2"),
        };
        ensure!(
            region.first_plane() < planes,
            "changes a plane the image does not have"
        );
        Ok(Self { region, change })
    }

    /// Whether the operation is a gain per CFA position, one of a set.
    fn is_photosite_gain(&self) -> bool {
        matches!(self.change, Change::Gain(_)) && !self.region.is_dense()
    }

    /// Whether the operation multiplies, so gains may move past it.
    fn is_multiplicative(&self) -> bool {
        matches!(self.change, Change::Gain(_) | Change::Scale(..))
    }

    /// `value`, a linear reference value at stage-2 position `row`, `column`
    /// of `plane` in an image of `extent` (height, width), after this
    /// operation and before clipping.
    fn apply(&self, value: f32, [row, column]: [usize; 2], plane: usize, extent: [f64; 2]) -> f32 {
        if !self.region.contains(row, column, plane) {
            return value;
        }
        let line = |axis: &Axis| match axis {
            Axis::Row => self.region.row_index(row),
            Axis::Column => self.region.column_index(column),
        };
        match &self.change {
            Change::Table(table) => {
                let last = table.len() - 1;
                let position = value.clamp(0.0, 1.0) * f32::from(u16::MAX);
                let index = (position as usize).min(last);
                let next = (index + 1).min(last);
                let fraction = (position - index as f32).min(1.0);
                let [low, high] = [index, next].map(|i| f32::from(table[i]));
                (low + (high - low) * fraction) / f32::from(u16::MAX)
            }
            Change::Polynomial(coefficients) => {
                let x = f64::from(value.clamp(0.0, 1.0));
                coefficients
                    .iter()
                    .rev()
                    .fold(0.0, |sum, coefficient| sum * x + coefficient) as f32
            }
            Change::Gain(map) => {
                let plane = map.plane(plane - self.region.first_plane());
                value * map.gain_at(row as f64, column as f64, extent, plane)
            }
            Change::Offset(axis, values) => value + values[line(axis)],
            Change::Scale(axis, values) => value * values[line(axis)],
        }
    }
}

/// A sensor mosaic's samples with the levels that normalize them.
pub(super) struct MosaicSamples<'a> {
    pub(super) width: usize,
    pub(super) samples: &'a mut [u16],
    pub(super) color_indices: &'a CompactPixelMap<u8>,
    pub(super) black_levels: &'a mut [f32; 4],
    pub(super) black_levels_per_pixel: &'a mut CompactPixelMap<f32>,
    pub(super) white_levels: &'a mut [f32; 4],
}

/// The operations of an OpcodeList2, placed on the photo.
pub(super) struct Stage2Corrections {
    /// Height and width of the stage-2 image.
    extent: [f64; 2],
    /// Gain maps the GPU applies, each with the map plane of every
    /// [`LensShadingMap`] channel it changes.
    shading: Vec<(GainMap, [Option<usize>; 4])>,
    /// What the samples take, in file order.
    operations: Vec<Operation>,
}

impl Stage2Corrections {
    /// Reads OpcodeList2 `bytes` for a stage-2 image of `width`×`height`
    /// pixels. `channel_at` gives the CFA channel of a stage-2 column and row,
    /// telling both Bayer greens apart. What CalibRaw cannot apply is skipped
    /// and recorded, so the photo still opens.
    pub(super) fn read(
        bytes: &[u8],
        [width, height]: [usize; 2],
        layout: Stage2Layout,
        channel_at: impl Fn(usize, usize) -> u8,
    ) -> Self {
        let mut corrections = Self {
            extent: [height as f64, width as f64],
            shading: Vec::new(),
            operations: Vec::new(),
        };
        let Ok(opcodes) = dng_opcodes::opcodes(bytes) else {
            dng_opcodes::report_unapplied(bytes, 2);
            return corrections;
        };
        let mut skipped = Vec::new();
        let mut gain_skipped = false;
        let mut operations = Vec::new();
        for opcode in &opcodes {
            match Operation::read(opcode, layout.planes()) {
                Ok(operation) => operations.push((opcode, operation)),
                Err(error) => {
                    crate::diagnostics::record(format!(
                        "DNG OpcodeList2 opcode {}: {error:#}",
                        opcode.id
                    ));
                    gain_skipped |= opcode.id == GAIN_MAP;
                    skipped.push((opcode.id, opcode.optional));
                }
            }
        }
        // One map per CFA position makes up a set; a part of it would tint
        // the photo.
        if gain_skipped {
            operations.retain(|(opcode, operation)| {
                let keep = !operation.is_photosite_gain();
                if !keep {
                    skipped.push((opcode.id, opcode.optional));
                }
                keep
            });
        }
        dng_opcodes::report_skipped(&skipped, 2);

        // From the last operation back: a gain may only leave the samples when
        // nothing after it needs its result.
        let mut movable = true;
        for (_, operation) in operations.into_iter().rev() {
            movable &= operation.is_multiplicative();
            let Operation { region, change } = operation;
            let channels = movable
                .then(|| shading_channels(&region, [width, height], layout, &channel_at))
                .flatten();
            match (change, channels) {
                (Change::Gain(map), Some(channels)) => {
                    let first = region.first_plane();
                    let planes = channels.map(|plane| plane.map(|plane| map.plane(plane - first)));
                    corrections.shading.push((map, planes));
                }
                (change, _) => corrections.operations.push(Operation { region, change }),
            }
        }
        corrections.shading.reverse();
        corrections.operations.reverse();
        if !corrections.operations.is_empty() {
            crate::diagnostics::record(format!(
                "DNG OpcodeList2: {} operations applied to the samples",
                corrections.operations.len()
            ));
        }
        corrections
    }

    /// The photo's lens shading. `source_at` maps normalized output
    /// coordinates to the stage-2 image in pixels, column then row.
    pub(super) fn lens_shading(
        &self,
        source_at: impl Fn(f64, f64) -> (f64, f64),
    ) -> Result<Option<LensShadingMap>> {
        if self.shading.is_empty() {
            return Ok(None);
        }
        let shading = LensShadingMap::from_fn(|[u, v]| {
            let (column, row) = source_at(f64::from(u), f64::from(v));
            let mut gains = [1.0; 4];
            for (map, planes) in &self.shading {
                for (gain, plane) in gains.iter_mut().zip(planes) {
                    if let Some(plane) = plane {
                        *gain *= map.gain_at(row, column, self.extent, *plane);
                    }
                }
            }
            gains
        })
        .context("DNG GainMaps produced invalid gains")?;
        crate::diagnostics::record("DNG OpcodeList2 GainMaps applied as lens shading");
        Ok(Some(shading))
    }

    /// Applies the operations to `rgb`, linear reference values of an image
    /// `width` pixels wide. `source_at` gives the stage-2 column and row of an
    /// output pixel.
    pub(super) fn apply_to_rgb(
        &self,
        rgb: &mut [f32],
        width: usize,
        source_at: impl Fn(usize, usize) -> (usize, usize) + Sync,
    ) {
        if self.operations.is_empty() {
            return;
        }
        rgb.par_chunks_mut(width * 3)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, pixel) in row.chunks_exact_mut(3).enumerate() {
                    let (column, row) = source_at(x, y);
                    for (plane, value) in pixel.iter_mut().enumerate() {
                        *value = self.operations.iter().fold(
                            value.clamp(0.0, 1.0),
                            |value, operation| {
                                operation
                                    .apply(value, [row, column], plane, self.extent)
                                    .clamp(0.0, 1.0)
                            },
                        );
                    }
                }
            });
    }

    /// Applies the operations to the samples of `mosaic`; `source_at` as in
    /// [`Self::apply_to_rgb`]. Returns the factor every sample and level was
    /// multiplied by: a curve needs finer steps than a sensor of few bits
    /// stores, so its codes are spread over the 16-bit range first.
    pub(super) fn apply_to_mosaic(
        &self,
        mosaic: MosaicSamples<'_>,
        source_at: impl Fn(usize, usize) -> (usize, usize) + Sync,
    ) -> u16 {
        let MosaicSamples {
            width,
            samples,
            color_indices,
            black_levels,
            black_levels_per_pixel,
            white_levels,
        } = mosaic;
        if self.operations.is_empty() {
            return 1;
        }
        let curved = self
            .operations
            .iter()
            .any(|operation| matches!(operation.change, Change::Table(_) | Change::Polynomial(_)));
        let spread = if curved {
            let highest = white_levels.iter().copied().fold(
                f32::from(samples.par_iter().copied().max().unwrap_or(0)),
                f32::max,
            );
            ((f32::from(u16::MAX) / highest.max(1.0)) as u16).max(1)
        } else {
            1
        };
        if spread > 1 {
            let factor = f32::from(spread);
            *black_levels = black_levels.map(|level| level * factor);
            *white_levels = white_levels.map(|level| level * factor);
            *black_levels_per_pixel = CompactPixelMap::repeating(
                black_levels_per_pixel.width,
                black_levels_per_pixel.height,
                black_levels_per_pixel.storage_width(),
                black_levels_per_pixel.storage_height(),
                black_levels_per_pixel
                    .storage_slice()
                    .iter()
                    .map(|level| level * factor)
                    .collect(),
            );
        }
        let (blacks, whites) = (&*black_levels_per_pixel, &*white_levels);
        samples
            .par_chunks_mut(width)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, sample) in row.iter_mut().enumerate() {
                    *sample *= spread;
                    let black = *blacks.at(x, y);
                    let white = whites[usize::from(*color_indices.at(x, y)).min(3)];
                    let range = white - black;
                    let recorded = (f32::from(*sample) - black) / range;
                    // A malformed black pattern can reach white, which leaves
                    // the sample no reference value to change.
                    if range <= 0.0 || !recorded.is_finite() || recorded >= 1.0 {
                        continue;
                    }
                    let (column, row) = source_at(x, y);
                    let value = self.operations.iter().fold(recorded, |value, operation| {
                        let changed = operation.apply(value, [row, column], 0, self.extent);
                        // A curve is defined from black up; what lies
                        // below keeps its distance to where black goes.
                        let below = match operation.change {
                            Change::Table(_) | Change::Polynomial(_)
                                if operation.region.contains(row, column, 0) =>
                            {
                                value.min(0.0)
                            }
                            _ => 0.0,
                        };
                        (changed + below).min(1.0)
                    });
                    if value != recorded {
                        *sample = (black + value * range)
                            .round()
                            .clamp(0.0, f32::from(u16::MAX))
                            as u16;
                    }
                }
            });
        spread
    }
}

/// The image plane each lens shading channel (red, green, blue, second Bayer
/// green) takes `region`'s gain from; `None` when lens shading cannot stand in
/// for a gain there, as it changes whole channels over the whole photo.
fn shading_channels(
    region: &Region,
    [width, height]: [usize; 2],
    layout: Stage2Layout,
    channel_at: &impl Fn(usize, usize) -> u8,
) -> Option<[Option<usize>; 4]> {
    if !region.reaches_edges(height, width) {
        return None;
    }
    match layout {
        Stage2Layout::Rgb if region.is_dense() => {
            Some([0, 1, 2, 1].map(|plane| region.contains(0, 0, plane).then_some(plane)))
        }
        Stage2Layout::Mosaic(_) if region.is_dense() => Some([Some(0); 4]),
        Stage2Layout::Mosaic(CfaKind::Bayer)
            if region.repeats_every_two() && width >= 2 && height >= 2 =>
        {
            let mut channels = [None; 4];
            for (row, column) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                if region.contains(row, column, 0) {
                    *channels.get_mut(usize::from(channel_at(column, row)))? = Some(0);
                }
            }
            Some(channels)
        }
        Stage2Layout::Rgb | Stage2Layout::Mosaic(_) => None,
    }
}
