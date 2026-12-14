//! DNG OpcodeList2 gains on the active area. A pitch-one map covers
//! the mosaic, a pitch-two map one Bayer position. Sample each grid at
//! (row / height, column / width), holding the edges, and compose gains
//! in file order on the photo's oriented lens shading grid.

use super::dng_opcodes::{self, Reader};
use crate::pipeline::{CfaKind, LensShadingMap};
use anyhow::{ensure, Context, Result};

const GAIN_MAP_OPCODE: u32 = 9;
/// Bytes of a GainMap's parameters before its gains.
const GAIN_MAP_HEADER_BYTES: usize = 76;

/// One GainMap opcode. Pixel bounds are in the stage-2 image.
struct GainMap {
    top: u32,
    left: u32,
    bottom: u32,
    right: u32,
    plane: u32,
    planes: u32,
    row_pitch: u32,
    col_pitch: u32,
    /// Map points vertically and horizontally.
    points: [usize; 2],
    /// Spacing and origin of the map points, vertical then horizontal, as
    /// fractions of the stage-2 image height and width.
    spacing: [f64; 2],
    origin: [f64; 2],
    map_planes: u32,
    /// Row-major from the top-left map point.
    gains: Vec<f32>,
}

impl GainMap {
    fn parse(params: &[u8]) -> Result<Self> {
        ensure!(
            params.len() >= GAIN_MAP_HEADER_BYTES
                && (params.len() - GAIN_MAP_HEADER_BYTES).is_multiple_of(4),
            "invalid DNG GainMap parameter size {}",
            params.len()
        );
        let mut reader = Reader::new(params);
        let [top, left, bottom, right, plane, planes, row_pitch, col_pitch] =
            [(); 8].map(|()| reader.u32());
        let points = [reader.u32()? as usize, reader.u32()? as usize];
        let spacing = [reader.f64()?, reader.f64()?];
        let origin = [reader.f64()?, reader.f64()?];
        let map_planes = reader.u32()?;
        let count = (params.len() - GAIN_MAP_HEADER_BYTES) / 4;
        ensure!(
            points[0]
                .checked_mul(points[1])
                .and_then(|n| n.checked_mul(map_planes as usize))
                == Some(count),
            "DNG GainMap gain count differs from its map size"
        );
        let gains = (0..count)
            .map(|_| reader.f32())
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            gains.iter().all(|gain| gain.is_finite() && *gain >= 0.0),
            "DNG GainMap contains invalid gains"
        );
        Ok(Self {
            top: top?,
            left: left?,
            bottom: bottom?,
            right: right?,
            plane: plane?,
            planes: planes?,
            row_pitch: row_pitch?,
            col_pitch: col_pitch?,
            points,
            spacing,
            origin,
            map_planes,
            gains,
        })
    }

    fn supported(&self, height: usize, width: usize) -> bool {
        self.plane == 0
            && self.planes == 1
            && self.map_planes == 1
            && matches!(self.row_pitch, 1 | 2)
            && self.col_pitch == self.row_pitch
            && self.top < self.row_pitch
            && self.left < self.col_pitch
            && self.bottom as usize == height
            && self.right as usize == width
            && self.points.iter().all(|&points| points >= 1)
            && self.spacing.iter().all(|s| s.is_finite() && *s > 0.0)
            && self.origin.iter().all(|o| o.is_finite())
    }

    /// The gain at stage-2 position `(row, column)` of a `height`×`width`
    /// image.
    fn gain_at(&self, row: f64, column: f64, [height, width]: [f64; 2]) -> f32 {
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
        let at = |row: usize, column: usize| f64::from(self.gains[row * self.points[1] + column]);
        let top =
            at(row, column) * (1.0 - column_fraction) + at(row, next_column) * column_fraction;
        let bottom = at(next_row, column) * (1.0 - column_fraction)
            + at(next_row, next_column) * column_fraction;
        (top * (1.0 - row_fraction) + bottom * row_fraction) as f32
    }
}

/// Both decoders supply stage-2 coordinates relative to the active area,
/// before orientation. `source_at` maps normalized output coordinates to
/// that area in pixels. `channel_at` identifies both Bayer greens separately.
pub(super) fn lens_shading(
    bytes: &[u8],
    [width, height]: [usize; 2],
    mosaic: CfaKind,
    channel_at: impl Fn(usize, usize) -> u8,
    source_at: impl Fn(f64, f64) -> (f64, f64),
) -> Result<Option<LensShadingMap>> {
    let mut layers = Vec::new();
    for opcode in dng_opcodes::opcodes(bytes).context("read DNG OpcodeList2")? {
        let parsed = if opcode.id == GAIN_MAP_OPCODE && opcode.version <= 0x0103_0000 {
            GainMap::parse(opcode.params).and_then(|map| {
                ensure!(
                    map.supported(height, width),
                    "unsupported GainMap grid, bounds, planes or pitch"
                );
                let channel = if map.row_pitch == 1 {
                    None
                } else {
                    ensure!(
                        mosaic == CfaKind::Bayer && width >= 2 && height >= 2,
                        "GainMap requires a Bayer mosaic"
                    );
                    let c = channel_at(map.left as usize, map.top as usize);
                    ensure!(c < 4, "DNG GainMap covers a non-Bayer CFA channel");
                    Some(usize::from(c))
                };
                Ok((map, channel))
            })
        } else {
            Err(anyhow::anyhow!(
                "unsupported opcode {} (version {:#010x})",
                opcode.id,
                opcode.version
            ))
        };
        match parsed {
            Ok(layer) => layers.push(layer),
            Err(error) if opcode.optional => {
                skipped_opcodes(&format!("skipped optional operation: {error:#}"))
            }
            Err(error) => {
                return Err(error.context("cannot apply required DNG OpcodeList2 operation"))
            }
        }
    }
    if layers.is_empty() {
        return Ok(None);
    }
    let extent = [height as f64, width as f64];
    let shading = LensShadingMap::from_fn(|[u, v]| {
        let (column, row) = source_at(f64::from(u), f64::from(v));
        let mut gains = [1.0; 4];
        for (map, channel) in &layers {
            let gain = map.gain_at(row, column, extent);
            if let Some(c) = channel {
                gains[*c] *= gain;
            } else {
                gains = gains.map(|value| value * gain);
            }
        }
        gains
    })
    .context("DNG GainMaps produced invalid gains")?;
    crate::diagnostics::record("DNG OpcodeList2 GainMaps applied as lens shading");
    Ok(Some(shading))
}

fn skipped_opcodes(reason: &str) {
    log::warn!("DNG OpcodeList2: {reason}");
    crate::diagnostics::record(format!("DNG OpcodeList2: {reason}"));
}
