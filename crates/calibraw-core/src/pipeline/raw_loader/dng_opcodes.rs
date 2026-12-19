//! DNG opcode lists (DNG specification 1.4, chapter 6), read for the GainMaps
//! of OpcodeList2 (`dng_gain_map`) and the bad pixel opcodes of
//! OpcodeList1 (`libraw_loader::declared_defects`), and reported where a
//! decoder skips them. A list is a count, then
//! each opcode's ID, DNG version, flags, parameter size and parameters; the
//! specification stores opcode lists big-endian whatever the file's byte
//! order.

use crate::pipeline::WarpPlane;
use anyhow::{ensure, Result};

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

/// A decoder that cannot run this stage may only skip optional opcodes.
pub(super) fn require_optional(bytes: &[u8], list: u8) -> Result<()> {
    for opcode in opcodes(bytes)? {
        ensure!(
            opcode.optional,
            "cannot apply required DNG OpcodeList{list} opcode {}",
            opcode.id
        );
        crate::diagnostics::record(format!(
            "Skipped optional DNG OpcodeList{list} opcode {}",
            opcode.id
        ));
    }
    Ok(())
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
pub(super) struct WarpRectilinear {
    pub(super) planes: Vec<WarpPlane>,
    /// The optical centre as fractions of the image width and height.
    pub(super) center: [f64; 2],
}

/// The WarpRectilinear of OpcodeList3 `bytes`, which the photo offers as its
/// built-in lens correction; its other opcodes are recorded as not applied
/// ([`report_unapplied`]). `None`, with the warp recorded as not applied too,
/// when the list holds no single WarpRectilinear that reads.
pub(super) fn opcode_list_3_warp(bytes: &[u8]) -> Option<WarpRectilinear> {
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
/// OpcodeList`list`. Unlike [`require_optional`] it never fails, so a file
/// whose list this decoder cannot run still opens, uncorrected, as it did
/// before CalibRaw read the list. A list that cannot be read is recorded too.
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
fn report_skipped(skipped: &[(u32, bool)], list: u8) {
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
