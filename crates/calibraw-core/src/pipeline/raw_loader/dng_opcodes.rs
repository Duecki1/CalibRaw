//! DNG opcode lists (DNG specification 1.4, chapter 6), read for the
//! operations of OpcodeList2 (`dng_stage2`) and the bad pixel opcodes of
//! OpcodeList1 (`libraw_loader::declared_defects`), and reported where a
//! decoder skips them. A list is a count, then
//! each opcode's ID, DNG version, flags, parameter size and parameters; the
//! specification stores opcode lists big-endian whatever the file's byte
//! order.

use crate::pipeline::{CfaKind, EmbeddedLensWarp, FramePlacement, WarpPlane};
use anyhow::{ensure, Result};
use std::sync::Arc;

/// One opcode of a list, with its parameters still unread.
pub(super) struct Opcode<'a> {
    pub(super) id: u32,
    pub(super) version: u32,
    pub(super) optional: bool,
    pub(super) params: &'a [u8],
}

/// The opcodes of the list `bytes`, in order.
pub(super) fn opcodes(bytes: &[u8]) -> Result<Vec<Opcode<'_>>> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut reader = Reader::new(bytes);
    let count = reader.u32()?;
    let mut opcodes = Vec::new();
    for _ in 0..count {
        let id = reader.u32()?;
        let version = reader.u32()?;
        let flags = reader.u32()?;
        let size = reader.u32()? as usize;
        let params = reader.take(size)?;
        opcodes.push(Opcode {
            id,
            version,
            optional: flags & 1 != 0,
            params,
        });
    }
    Ok(opcodes)
}

/// The part of an image an opcode changes: every `row_pitch`-th row and
/// `col_pitch`-th column of a rectangle, in a range of planes.
pub(super) struct Region {
    top: usize,
    left: usize,
    bottom: usize,
    right: usize,
    plane: usize,
    planes: usize,
    row_pitch: usize,
    col_pitch: usize,
}

impl Region {
    /// Reads the eight numbers these opcodes' parameters start with.
    pub(super) fn read(reader: &mut Reader<'_>) -> Result<Self> {
        let mut next = || reader.u32().map(|value| value as usize);
        let region = Self {
            top: next()?,
            left: next()?,
            bottom: next()?,
            right: next()?,
            plane: next()?,
            planes: next()?,
            row_pitch: next()?,
            col_pitch: next()?,
        };
        ensure!(
            region.top < region.bottom
                && region.left < region.right
                && region.planes > 0
                && region.row_pitch > 0
                && region.col_pitch > 0,
            "invalid opcode area, planes or pitch"
        );
        Ok(region)
    }

    pub(super) fn first_plane(&self) -> usize {
        self.plane
    }

    /// Affected rows.
    pub(super) fn rows(&self) -> usize {
        (self.bottom - self.top).div_ceil(self.row_pitch)
    }

    /// Affected columns.
    pub(super) fn columns(&self) -> usize {
        (self.right - self.left).div_ceil(self.col_pitch)
    }

    /// Which of the affected rows an affected `row` is.
    pub(super) fn row_index(&self, row: usize) -> usize {
        (row - self.top) / self.row_pitch
    }

    /// Which of the affected columns an affected `column` is.
    pub(super) fn column_index(&self, column: usize) -> usize {
        (column - self.left) / self.col_pitch
    }

    pub(super) fn contains(&self, row: usize, column: usize, plane: usize) -> bool {
        (self.top..self.bottom).contains(&row)
            && (self.left..self.right).contains(&column)
            && plane >= self.plane
            && plane - self.plane < self.planes
            && (row - self.top).is_multiple_of(self.row_pitch)
            && (column - self.left).is_multiple_of(self.col_pitch)
    }

    /// Whether every pixel of the rectangle is affected.
    pub(super) fn is_dense(&self) -> bool {
        self.row_pitch == 1 && self.col_pitch == 1
    }

    /// Whether the affected pixels repeat every two rows and columns.
    pub(super) fn repeats_every_two(&self) -> bool {
        self.row_pitch <= 2 && self.col_pitch <= 2
    }

    /// Whether the affected rows and columns run on to every edge of a
    /// `height`×`width` image, which leaves no pixel of their pitch out.
    pub(super) fn reaches_edges(&self, height: usize, width: usize) -> bool {
        self.top < self.row_pitch
            && self.left < self.col_pitch
            && self.top + self.rows() * self.row_pitch >= height
            && self.left + self.columns() * self.col_pitch >= width
    }
}

/// The name DNG 1.4 gives opcode `id` (chapter 6; the `dngOpcode_*` IDs of
/// Adobe's DNG SDK, `dng_opcodes.h`), or `None` for an ID it does not define.
fn opcode_name(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "WarpRectilinear",
        2 => "WarpFisheye",
        3 => "FixVignetteRadial",
        4 => "FixBadPixelsConstant",
        5 => "FixBadPixelsList",
        6 => "TrimBounds",
        7 => "MapTable",
        8 => "MapPolynomial",
        9 => "GainMap",
        10 => "DeltaPerRow",
        11 => "DeltaPerColumn",
        12 => "ScalePerRow",
        13 => "ScalePerColumn",
        _ => return None,
    })
}

/// The WarpRectilinear opcode ID and the newest version CalibRaw reads.
const WARP_RECTILINEAR: u32 = 1;
const WARP_RECTILINEAR_VERSION: u32 = 0x0103_0000;

/// The parameters of a WarpRectilinear opcode.
struct WarpRectilinear {
    planes: Vec<WarpPlane>,
    /// The optical centre as fractions of the image width and height.
    center: [f64; 2],
}

/// The lens correction OpcodeList3 `bytes` builds into a photo placed at
/// `placement`. The list corrects the demosaiced (stage 3) image, and the
/// decode applies none of it, so a DNG whose camera wrote a required lens
/// correction still opens; the edit applies its WarpRectilinear on request.
/// `None`, with the reason recorded, when there is none to offer.
pub(super) fn built_in_lens_warp(
    bytes: &[u8],
    placement: FramePlacement,
    cfa_kind: CfaKind,
) -> Option<Arc<EmbeddedLensWarp>> {
    let warp = opcode_list_3_warp(bytes)?;
    EmbeddedLensWarp::new(warp.planes, warp.center, placement, cfa_kind)
        .map(Arc::new)
        .map_err(|error| {
            log::warn!("DNG OpcodeList3: WarpRectilinear is not offered: {error:#}");
            crate::diagnostics::record(format!(
                "DNG OpcodeList3: WarpRectilinear is not offered: {error:#}"
            ));
        })
        .ok()
}

/// The WarpRectilinear of OpcodeList3 `bytes`, which the photo offers as its
/// built-in lens correction; its other opcodes are recorded as not applied
/// ([`report_unapplied`]). `None`, with the warp recorded as not applied too,
/// when the list holds no single WarpRectilinear that reads.
fn opcode_list_3_warp(bytes: &[u8]) -> Option<WarpRectilinear> {
    let Ok(opcodes) = opcodes(bytes) else {
        report_unapplied(bytes, 3);
        return None;
    };
    let mut warps = opcodes
        .iter()
        .filter(|opcode| opcode.id == WARP_RECTILINEAR);
    let warp = match (warps.next(), warps.next()) {
        (Some(warp), None) => warp,
        // None to offer, or a chain of warps CalibRaw does not compose.
        _ => {
            report_unapplied(bytes, 3);
            return None;
        }
    };
    let read = if warp.version <= WARP_RECTILINEAR_VERSION {
        warp_rectilinear(warp.params)
    } else {
        Err(anyhow::anyhow!(
            "version {:#010x} is newer than CalibRaw reads",
            warp.version
        ))
    };
    let others = opcodes
        .iter()
        .filter(|opcode| opcode.id != WARP_RECTILINEAR)
        .map(|opcode| (opcode.id, opcode.optional))
        .collect::<Vec<_>>();
    match read {
        Ok(read) => {
            report_skipped(&others, 3);
            crate::diagnostics::record(
                "DNG OpcodeList3: WarpRectilinear offered as the built-in lens correction",
            );
            Some(read)
        }
        Err(error) => {
            log::warn!("DNG OpcodeList3: WarpRectilinear is unreadable: {error:#}");
            crate::diagnostics::record(format!(
                "DNG OpcodeList3: WarpRectilinear is unreadable: {error:#}"
            ));
            report_skipped(&others, 3);
            None
        }
    }
}

/// Reads WarpRectilinear parameters (DNG 1.4, chapter 6; the layout
/// `dng_opcode_WarpRectilinear` reads in Adobe's DNG SDK): the plane count,
/// then per plane four radial and two tangential coefficients, then the
/// optical centre's horizontal and vertical fraction, all big-endian. The
/// SDK accepts one to four planes and refuses a size that does not match.
fn warp_rectilinear(params: &[u8]) -> Result<WarpRectilinear> {
    const MAX_PLANES: usize = 4;
    let mut reader = Reader::new(params);
    let count = reader.u32()? as usize;
    ensure!(
        (1..=MAX_PLANES).contains(&count),
        "WarpRectilinear has {count} planes"
    );
    ensure!(
        params.len() == 4 + count * 6 * 8 + 2 * 8,
        "WarpRectilinear has {} bytes of parameters for {count} planes",
        params.len()
    );
    let mut planes = Vec::with_capacity(count);
    for _ in 0..count {
        let radial = [reader.f64()?, reader.f64()?, reader.f64()?, reader.f64()?];
        let tangential = [reader.f64()?, reader.f64()?];
        planes.push(WarpPlane { radial, tangential });
    }
    let center = [reader.f64()?, reader.f64()?];
    Ok(WarpRectilinear { planes, center })
}

/// Records that the decode applies none of the opcodes of `bytes`,
/// OpcodeList`list`. It never fails, so a file whose list this decoder cannot
/// run still opens, uncorrected, as it did before CalibRaw read the list. A
/// list that cannot be read is recorded too.
pub(super) fn report_unapplied(bytes: &[u8], list: u8) {
    match opcodes(bytes) {
        Ok(opcodes) => report_skipped(
            &opcodes
                .iter()
                .map(|opcode| (opcode.id, opcode.optional))
                .collect::<Vec<_>>(),
            list,
        ),
        Err(error) => {
            log::warn!("DNG OpcodeList{list} is unreadable and not applied: {error:#}");
            crate::diagnostics::record(format!(
                "DNG OpcodeList{list} is unreadable and not applied: {error:#}"
            ));
        }
    }
}

/// Records that opcodes `skipped`, `(ID, optional)` pairs of OpcodeList`list`,
/// are not applied, with a warning when one is required.
pub(super) fn report_skipped(skipped: &[(u32, bool)], list: u8) {
    if skipped.is_empty() {
        return;
    }
    let described = skipped
        .iter()
        .map(|&(id, optional)| {
            let name = opcode_name(id).map_or_else(|| format!("opcode {id}"), str::to_owned);
            let kind = if optional { "optional" } else { "required" };
            format!("{name} ({kind})")
        })
        .collect::<Vec<_>>()
        .join(", ");
    let message = format!("DNG OpcodeList{list} is not applied: {described}");
    if skipped.iter().any(|&(_, optional)| !optional) {
        log::warn!("{message}");
    }
    crate::diagnostics::record(message);
}

/// Big-endian reader over an opcode list or an opcode's parameters.
pub(super) struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    pub(super) fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        ensure!(len <= self.bytes.len(), "truncated DNG opcode list");
        let (taken, rest) = self.bytes.split_at(len);
        self.bytes = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into()?)
    }

    /// Bytes not read yet.
    pub(super) fn remaining(&self) -> usize {
        self.bytes.len()
    }

    pub(super) fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub(super) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub(super) fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_be_bytes(self.array()?))
    }

    pub(super) fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_be_bytes(self.array()?))
    }
}
