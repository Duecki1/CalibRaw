//! The EXIF of the camera RAW containers kamadak-exif does not recognize: Canon
//! CR3, Fujifilm RAF, Panasonic RW2 and Olympus ORF. All but ORF keep it near the
//! start of the file, so no more than that is read.

use super::{ascii, FocusPoint, MAX_EXIF_SCAN_BYTES, TIFF_HEAD_BYTES};
use anyhow::{Context, Result};
use exif::{Context as ExifContext, Exif, Field, In, Rational, Reader, Tag, Value};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

/// How much of an embedded JPEG is read. Its EXIF is one segment of at most 64 KiB
/// ahead of the image data.
const JPEG_HEAD_BYTES: u64 = 128 * 1024;

/// Where a RAF header holds the big-endian offset of its JPEG (ExifTool's
/// `ProcessRAF`).
const RAF_JPEG_OFFSET: u64 = 84;

/// JpgFromRaw in an RW2's first directory, a JPEG with the photo's full EXIF; the
/// RW2's own Exif IFD leaves fields out (ExifTool's PanasonicRaw tag table).
const RW2_JPG_FROM_RAW: u16 = 0x002e;

/// The box inside a CR3's `moov` that holds Canon's metadata boxes
/// (<https://github.com/lclevy/canon_cr3>).
const CR3_METADATA_UUID: [u8; 16] = [
    0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48,
];

/// What a container's EXIF holds.
pub(super) struct Contents {
    pub(super) fields: Vec<Field>,
    /// The focus point its maker note states.
    pub(super) focus: Option<FocusPoint>,
}

impl From<Exif> for Contents {
    fn from(exif: Exif) -> Self {
        Self {
            fields: exif.fields().cloned().collect(),
            focus: FocusPoint::of_maker_note(&exif),
        }
    }
}

/// The EXIF of `file`, or `None` when it is none of these containers.
pub(super) fn read_contents(file: &mut File) -> Result<Option<Contents>> {
    let signature = read_at(file, 0, 12)?;
    let is = |magic: &[u8]| signature.starts_with(magic);
    let contents = if is(b"FUJIFILM") {
        raf_exif(file)?.into()
    } else if is(b"IIU\0") {
        rw2_exif(file)?.into()
    } else if is(b"IIRO") || is(b"IIRS") || is(b"MMOR") {
        orf_exif(file)?.into()
    } else if signature.ends_with(b"ftypcrx ") {
        cr3_contents(file)?
    } else {
        return Ok(None);
    };
    Ok(Some(contents))
}

fn raf_exif(file: &mut File) -> Result<Exif> {
    let mut offset = [0; 4];
    file.seek(SeekFrom::Start(RAF_JPEG_OFFSET))?;
    file.read_exact(&mut offset).context("read RAF header")?;
    jpeg_exif(file, u32::from_be_bytes(offset))
}

fn rw2_exif(file: &mut File) -> Result<Exif> {
    let head = read_at(file, 0, TIFF_HEAD_BYTES)?;
    let offset = rw2_jpeg_offset(&head).context("RW2 embeds no JPEG")?;
    jpeg_exif(file, offset)
}

/// Where the JPEG of the RW2 that starts with `head` is. An RW2 is a little-endian
/// TIFF with a magic number of its own.
fn rw2_jpeg_offset(head: &[u8]) -> Option<u32> {
    let long = |bytes: &[u8]| Some(u32::from_le_bytes(bytes.try_into().ok()?));
    let directory = head.get(long(head.get(4..8)?)? as usize..)?;
    let count = u16::from_le_bytes(directory.get(..2)?.try_into().ok()?);
    let entry = directory[2..]
        .chunks_exact(12)
        .take(usize::from(count))
        .find(|entry| entry[..2] == RW2_JPG_FROM_RAW.to_le_bytes())?;
    long(&entry[8..])
}

/// Like a TIFF, an ORF is read whole when its head does not hold all of its fields:
/// the maker note can take more than a megabyte, and programs that add a location
/// write its directory after it.
fn orf_exif(file: &mut File) -> Result<Exif> {
    let head = orf_as_tiff(file, TIFF_HEAD_BYTES)?;
    match Reader::new().read_raw(head) {
        Ok(exif) => Ok(exif),
        Err(_) => parse_tiff(orf_as_tiff(file, MAX_EXIF_SCAN_BYTES)?),
    }
}

/// Up to `length` bytes of an ORF, which is a TIFF but for its magic number
/// (ExifTool's `DoProcessTIFF`), with that of a TIFF.
fn orf_as_tiff(file: &mut File, length: u64) -> Result<Vec<u8>> {
    let mut bytes = read_at(file, 0, length)?;
    let magic = if bytes.starts_with(b"II") {
        42u16.to_le_bytes()
    } else {
        42u16.to_be_bytes()
    };
    bytes
        .get_mut(2..4)
        .context("ORF is truncated")?
        .copy_from_slice(&magic);
    Ok(bytes)
}

/// A CR3 keeps each EXIF directory, and the maker note, in a box of its own, as the
/// first directory of a TIFF (<https://github.com/lclevy/canon_cr3>).
fn cr3_contents(file: &mut File) -> Result<Contents> {
    let head = read_at(file, 0, TIFF_HEAD_BYTES)?;
    let metadata = boxes(&head)
        .find(|(kind, _)| kind == b"moov")
        .and_then(|(_, moov)| {
            boxes(moov)
                .filter(|(kind, _)| kind == b"uuid")
                .find_map(|(_, body)| body.strip_prefix(&CR3_METADATA_UUID))
        })
        .context("CR3 has no Canon metadata")?;
    let mut fields = Vec::new();
    for (kind, body) in boxes(metadata) {
        let context = match &kind {
            b"CMT1" => ExifContext::Tiff,
            b"CMT2" => ExifContext::Exif,
            b"CMT4" => ExifContext::Gps,
            _ => continue,
        };
        // A damaged directory does not take the others with it.
        let Ok(exif) = parse_tiff(body.to_vec()) else {
            continue;
        };
        fields.extend(
            exif.fields()
                .filter(|field| {
                    field.ifd_num == In::PRIMARY && field.tag.context() == ExifContext::Tiff
                })
                .map(|field| cr3_field(field, context)),
        );
    }
    let model = fields
        .iter()
        .find(|field| field.tag == Tag::Model)
        .and_then(ascii)
        .unwrap_or_default();
    let focus = boxes(metadata)
        .find(|(kind, _)| kind == b"CMT3")
        .and_then(|(_, note)| FocusPoint::of_cr3_note(note, &model));
    Ok(Contents { fields, focus })
}

/// `field` of a metadata box as the field of `context`'s directory it is.
fn cr3_field(field: &Field, context: ExifContext) -> Field {
    let number = field.tag.number();
    let mut value = field.value.clone();
    // Canon leaves the seconds out of GPSLatitude, GPSLongitude and GPSTimeStamp,
    // which Exif defines as three values (Rawler 0.8.0, `Cr3Decoder::raw_metadata`).
    if let (ExifContext::Gps, 0x0002 | 0x0004 | 0x0007, Value::Rational(parts)) =
        (context, number, &mut value)
    {
        if parts.len() == 2 {
            parts.push(Rational { num: 0, denom: 1 });
        }
    }
    Field {
        tag: Tag(context, number),
        ifd_num: In::PRIMARY,
        value,
    }
}

/// The boxes in `container` as type and content (ISO/IEC 14496-12, 4.2), up to the
/// first that is not whole. The 64-bit and open-ended sizes, 1 and 0, end it too: only
/// the image data, which follows the metadata, needs them.
fn boxes(mut container: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(container.get(..4)?.try_into().ok()?) as usize;
        let kind = container.get(4..8)?.try_into().ok()?;
        let content = container.get(8..size)?;
        container = &container[size..];
        Some((kind, content))
    })
}

/// The EXIF of the JPEG at `offset`.
fn jpeg_exif(file: &mut File, offset: u32) -> Result<Exif> {
    let head = read_at(file, u64::from(offset), JPEG_HEAD_BYTES)?;
    let payload = exif::get_exif_attr_from_jpeg(&mut head.as_slice())
        .context("find the EXIF of the embedded JPEG")?;
    parse_tiff(payload)
}

/// Parses what can be read of `tiff`.
fn parse_tiff(tiff: Vec<u8>) -> Result<Exif> {
    let mut reader = Reader::new();
    reader.continue_on_error(true);
    reader
        .read_raw(tiff)
        .or_else(|error| error.distill_partial_result(|_| {}))
        .context("read EXIF metadata")
}

/// Up to `length` bytes of `file` from `offset`.
fn read_at(file: &mut File, offset: u64, length: u64) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(length).read_to_end(&mut bytes)?;
    Ok(bytes)
}
