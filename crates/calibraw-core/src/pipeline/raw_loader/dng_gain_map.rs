//! The GainMap opcode of a DNG's OpcodeList2: a coarse grid of gains over the
//! stage-2 image, sampled at (row / height, column / width) and holding its
//! edges. `dng_stage2` places the maps on the photo.

use super::dng_opcodes::{Reader, Region};
use anyhow::{ensure, Result};

/// The gains of one GainMap opcode.
pub(super) struct GainMap {
    /// Map points vertically and horizontally.
    points: [usize; 2],
    /// Spacing and origin of the map points, vertical then horizontal, as
    /// fractions of the stage-2 image height and width.
    spacing: [f64; 2],
    origin: [f64; 2],
    planes: usize,
    /// Row-major from the top-left map point, its planes interleaved.
    gains: Vec<f32>,
}

impl GainMap {
    /// Reads the opcode's parameters: the region it changes and its gains.
    pub(super) fn read(params: &[u8]) -> Result<(Region, Self)> {
        let mut reader = Reader::new(params);
        let region = Region::read(&mut reader)?;
        let points = [reader.u32()? as usize, reader.u32()? as usize];
        let spacing = [reader.f64()?, reader.f64()?];
        let origin = [reader.f64()?, reader.f64()?];
        let planes = reader.u32()? as usize;
        let count = reader.remaining() / 4;
        ensure!(
            count > 0
                && reader.remaining().is_multiple_of(4)
                && points[0]
                    .checked_mul(points[1])
                    .and_then(|n| n.checked_mul(planes))
                    == Some(count),
            "DNG GainMap gain count differs from its map size"
        );
        // A single point has no neighbour for its spacing to reach.
        ensure!(
            (0..2).all(|axis| points[axis] == 1
                || (spacing[axis].is_finite() && spacing[axis] > 0.0 && origin[axis].is_finite())),
            "DNG GainMap has an invalid grid"
        );
        let gains = (0..count)
            .map(|_| reader.f32())
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            gains.iter().all(|gain| gain.is_finite() && *gain >= 0.0),
            "DNG GainMap contains invalid gains"
        );
        Ok((
            region,
            Self {
                points,
                spacing,
                origin,
                planes,
                gains,
            },
        ))
    }

    /// The map plane for the `offset`-th plane the opcode changes: planes past
    /// the map's last use its last (DNG 1.6, chapter 7).
    pub(super) fn plane(&self, offset: usize) -> usize {
        offset.min(self.planes - 1)
    }

    /// The gain of map plane `plane` at stage-2 position `(row, column)` of a
    /// `height`×`width` image.
    pub(super) fn gain_at(
        &self,
        row: f64,
        column: f64,
        [height, width]: [f64; 2],
        plane: usize,
    ) -> f32 {
        let axis = |position: f64, extent: f64, axis: usize| {
            let last = self.points[axis] - 1;
            if last == 0 {
                return (0, 0, 0.0);
            }
            let point = ((position / extent - self.origin[axis]) / self.spacing[axis])
                .clamp(0.0, last as f64);
            let index = (point as usize).min(last - 1);
            (index, index + 1, point - index as f64)
        };
        let (row, next_row, row_fraction) = axis(row, height, 0);
        let (column, next_column, column_fraction) = axis(column, width, 1);
        let at = |row: usize, column: usize| {
            f64::from(self.gains[(row * self.points[1] + column) * self.planes + plane])
        };
        let top =
            at(row, column) * (1.0 - column_fraction) + at(row, next_column) * column_fraction;
        let bottom = at(next_row, column) * (1.0 - column_fraction)
            + at(next_row, next_column) * column_fraction;
        (top * (1.0 - row_fraction) + bottom * row_fraction) as f32
    }
}
