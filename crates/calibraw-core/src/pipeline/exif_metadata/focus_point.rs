//! Where the camera focused, as the photo's file states it.
//!
//! Exif has a field for the subject's position, which phones write. Cameras
//! record their focus point in the maker's part of the EXIF, the maker note,
//! each make in its own way. The layouts are those of ExifTool's tag tables
//! (<https://exiftool.org/TagNames/>), which name the values as given here.
//!
//! Read are the notes that state a position in the picture. Pentax and
//! Nikon's viewfinder autofocus name one of the camera's focus points instead,
//! whose places differ from model to model. A photo focused by hand has no
//! focus point, though some cameras record where one would have been.

use super::{ascii, DEVELOP_TIFF_WRITERS};
use crate::pipeline::display_raster::oriented_dimensions;
use crate::pipeline::focus::FocusArea;
use exif::{Context, Exif, Field, In, Tag, Value};
use image::metadata::Orientation;
use std::ops::Range;

/// How far a preview's shape may differ from its photo's: they are cropped
/// by a few pixels differently.
const ASPECT_TOLERANCE: f32 = 0.02;
/// The least edge of a focus area, as a share of the photo's long edge: the
/// size of one that is stated as a point.
const MIN_AREA_EDGE: f32 = 0.04;
const DNG_PRIVATE_DATA: Tag = Tag(Context::Tiff, 0xc634);

/// The focus point of a photo, in fractions of the image as it is stored,
/// before the Orientation tag turns it upright.
#[derive(Clone, Copy, Debug)]
pub(in crate::pipeline) struct FocusPoint {
    center: [f32; 2],
    /// `[0.0, 0.0]` when only a point is stated.
    size: [f32; 2],
    frame: Frame,
    orientation: Orientation,
}

/// The image that a position is counted in, by its size in pixels.
#[derive(Clone, Copy, Debug)]
enum Frame {
    /// The one whose size the maker note states with the position. In a RAW it may
    /// be the middle of the photo.
    Stated([f32; 2]),
    /// The photo, whose size the file states elsewhere, if it does.
    Photo(Option<[f32; 2]>),
}

impl FocusPoint {
    /// A position counted in pixels of an image of `frame` pixels.
    fn in_pixels(center: [f32; 2], size: [f32; 2], frame: [f32; 2]) -> Option<Self> {
        let [width, height] = frame;
        (width > 0.0 && height > 0.0).then(|| Self {
            center: [center[0] / width, center[1] / height],
            size: [size[0] / width, size[1] / height],
            frame: Frame::Stated(frame),
            orientation: Orientation::NoTransforms,
        })
    }

    /// The point that the maker note in `exif` states.
    pub(super) fn of_maker_note(exif: &Exif) -> Option<Self> {
        let field = |tag| exif.get_field(tag, In::PRIMARY);
        let make = field(Tag::Make).and_then(ascii).unwrap_or_default();
        // The note, what holds it, its place in there, and the offset that
        // counts as the start of what holds it.
        let (note, data, note_start, origin) = match field(Tag::MakerNote).map(|field| &field.value)
        {
            Some(Value::Undefined(note, offset)) => (&note[..], exif.buf(), *offset as usize, 0),
            _ => {
                let (note, offset) = adobe_maker_note(&field(DNG_PRIVATE_DATA)?.value)?;
                (note, note, 0, offset)
            }
        };
        let is = |signature: &[u8]| note.starts_with(signature);
        // Offsets count from the start of the EXIF or of the note, and the
        // directory follows the signature (ExifTool's MakerNotes.pm).
        let in_note = |start| Directory::at(note, start);
        let in_exif = |start| {
            Some(Directory {
                origin,
                ..Directory::at(data, note_start + start)?
            })
        };
        let point = if is(b"Nikon\0\x02") {
            nikon_point(&Directory::of_tiff(note.get(10..)?)?)
        } else if is(b"FUJIFILM") {
            let start = u32::from_le_bytes(note.get(8..12)?.try_into().ok()?);
            fujifilm_point(&in_note(start as usize)?, exif_frame(field)?)
        } else if is(b"OLYMPUS\0") {
            olympus_point(&in_note(12)?)
        } else if is(b"OM SYSTEM\0") {
            olympus_point(&in_note(16)?)
        } else if is(b"OLYMP\0") {
            olympus_point(&in_exif(8)?)
        } else if is(b"Panasonic\0") {
            panasonic_point(&in_exif(12)?)
        } else if is(b"LEICA CAMERA AG\0") {
            panasonic_point(&in_exif(18)?)
        } else if is(b"LEICA\0") {
            let directory = match note.get(6..8)? {
                [0x01 | 0x04..=0x07 | 0x10 | 0x1a, 0] => in_note(8),
                [0x08..=0x0a, 0] => in_exif(8),
                _ => None,
            };
            leica_point(&directory?)
        } else if is(b"SONY DSC ") || is(b"SONY CAM ") {
            sony_point(&in_exif(12)?)
        } else if make.starts_with("SONY") {
            sony_point(&in_exif(0)?)
        } else if make.starts_with("Canon") {
            let model = field(Tag::Model).and_then(ascii).unwrap_or_default();
            canon_point(&in_exif(0)?, &model)
        } else {
            None
        }?;
        // Most makes that state fractions leave the image's size to the EXIF.
        let frame = match point.frame {
            Frame::Photo(None) => Frame::Photo(exif_frame(field)),
            frame => frame,
        };
        // Sensors lie on their side and the Orientation tag stands a photo up.
        // One stored upright was turned since, and its note was not.
        if let Frame::Stated([width, height]) | Frame::Photo(Some([width, height])) = frame {
            if height > width {
                return None;
            }
        }
        Some(Self { frame, ..point })
    }

    /// The point in the Canon note `tiff` of a CR3, which holds it as the first
    /// directory of a TIFF.
    pub(super) fn of_cr3_note(tiff: &[u8], model: &str) -> Option<Self> {
        canon_point(&Directory::of_tiff(tiff)?, model)
    }

    /// The point of the photo whose `primary` EXIF fields these are: that of
    /// its maker note, or where Exif's SubjectArea (0x9214) or SubjectLocation
    /// (0xA214) says the subject is
    /// (<https://www.awaresystems.be/imaging/tiff/tifftags/privateifd/exif/subjectarea.html>).
    pub(super) fn of_photo<'a>(
        noted: Option<Self>,
        primary: impl Fn(Tag) -> Option<&'a Field> + Copy,
    ) -> Option<Self> {
        let orientation = primary(Tag::Orientation)
            .and_then(|field| field.value.get_uint(0))
            .and_then(|value| Orientation::from_exif(u8::try_from(value).ok()?))
            .unwrap_or(Orientation::NoTransforms);
        let point = noted.or_else(|| subject_point(primary))?;
        Some(Self {
            orientation,
            ..point
        })
    }

    /// The focus area in the upright photo of `dimensions`; `None` when it
    /// lies outside the image or marks nothing, as (0, 0) does, or when the
    /// position counts in an image that is not the photo, such as the one it
    /// was cropped from.
    pub(in crate::pipeline) fn upright(&self, dimensions: [u32; 2]) -> Option<FocusArea> {
        let [width, height] =
            oriented_dimensions(dimensions.into(), self.orientation).map(|edge| edge as f32);
        let inside = |share: f32| share > 0.0 && share < 1.0;
        if !self.center.into_iter().all(inside) {
            return None;
        }
        let photo = [width, height];
        let covered = match self.frame {
            Frame::Stated(frame) => covered_part(frame, photo)?,
            Frame::Photo(Some(size)) if !same_shape(size, photo) => return None,
            Frame::Photo(_) => [1.0; 2],
        };
        let least = width.max(height) * MIN_AREA_EDGE;
        let [x, y] = std::array::from_fn(|axis| 0.5 + (self.center[axis] - 0.5) * covered[axis]);
        // A long photo's short edge may be less than that.
        let edge = |size: f32, photo: f32| size.max(least / photo).min(1.0);
        let w = edge(self.size[0] * covered[0], width);
        let h = edge(self.size[1] * covered[1], height);
        let (center, size) = match self.orientation {
            Orientation::NoTransforms => ([x, y], [w, h]),
            Orientation::FlipHorizontal => ([1.0 - x, y], [w, h]),
            Orientation::Rotate180 => ([1.0 - x, 1.0 - y], [w, h]),
            Orientation::FlipVertical => ([x, 1.0 - y], [w, h]),
            Orientation::Rotate90FlipH => ([y, x], [h, w]),
            Orientation::Rotate90 => ([1.0 - y, x], [h, w]),
            Orientation::Rotate270FlipH => ([1.0 - y, 1.0 - x], [h, w]),
            Orientation::Rotate270 => ([y, 1.0 - x], [h, w]),
        };
        Some(FocusArea { center, size })
    }
}

/// The part of a `photo` that `frame`, both in pixels, takes along each axis:
/// all of it, or its middle in a RAW that holds the whole sensor of a photo
/// taken in another shape. `None` when the frame is neither.
fn covered_part(frame: [f32; 2], photo: [f32; 2]) -> Option<[f32; 2]> {
    if same_shape(frame, photo) {
        return Some([1.0; 2]);
    }
    let part = [frame[0] / photo[0], frame[1] / photo[1]];
    let whole = part.map(|part| (part - 1.0).abs() <= ASPECT_TOLERANCE);
    (whole.contains(&true)
        && part
            .iter()
            .zip(whole)
            .all(|(part, whole)| whole || *part < 1.0))
    .then(|| part.map(|part| part.min(1.0)))
}

fn same_shape(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] / a[1] / (b[0] / b[1]) - 1.0).abs() <= ASPECT_TOLERANCE
}

/// The maker note in the DNGPrivateData of a RAW that Adobe's programs converted
/// to DNG, and the offset it had in that RAW: after "Adobe", records of a name, a
/// big-endian length and content, padded to an even length, of which "MakN" holds
/// the byte order, the offset and the note (ExifTool's `ProcessAdobeData` and
/// `ProcessAdobeMakN`).
fn adobe_maker_note(private: &Value) -> Option<(&[u8], usize)> {
    let (Value::Byte(private) | Value::Undefined(private, _)) = private else {
        return None;
    };
    let long = |bytes: &[u8]| Some(u32::from_be_bytes(*bytes.first_chunk()?) as usize);
    let mut records = private.strip_prefix(b"Adobe\0")?;
    loop {
        let (name, rest) = records.split_first_chunk::<4>()?;
        let (record, following) = rest.get(4..)?.split_at_checked(long(rest)?)?;
        if name == b"MakN" {
            return Some((record.get(6..)?, long(record.get(2..)?)?));
        }
        records = following.get(record.len() % 2..)?;
    }
}

/// The size of the image as the EXIF states it.
fn exif_frame<'a>(field: impl Fn(Tag) -> Option<&'a Field>) -> Option<[f32; 2]> {
    let edge = |tag| field(tag)?.value.get_uint(0).filter(|edge| *edge > 0);
    Some([
        edge(Tag::PixelXDimension)? as f32,
        edge(Tag::PixelYDimension)? as f32,
    ])
}

/// Exif's subject position: a point, a circle by its diameter or a rectangle by
/// its size, in pixels of the image.
///
/// Not read from CalibRaw's own exports, which carry the fields of a photo that
/// they may crop and turn.
fn subject_point<'a>(primary: impl Fn(Tag) -> Option<&'a Field> + Copy) -> Option<FocusPoint> {
    let software = primary(Tag::Software).and_then(ascii).unwrap_or_default();
    let exported = |writer: &&[u8]| software.as_bytes().starts_with(writer);
    if DEVELOP_TIFF_WRITERS.iter().any(exported) {
        return None;
    }
    let values = |tag| -> Option<Vec<f32>> {
        let values = primary(tag)?.value.iter_uint()?;
        Some(values.map(|value| value as f32).collect())
    };
    let position = values(Tag::SubjectArea).or_else(|| values(Tag::SubjectLocation))?;
    let (center, size) = match position[..] {
        [x, y] => ([x, y], [0.0; 2]),
        [x, y, diameter] => ([x, y], [diameter; 2]),
        [x, y, width, height] => ([x, y], [width, height]),
        _ => return None,
    };
    in_photo_pixels(center, size, exif_frame(primary)?)
}

/// CanonAFInfo2 (0x0026), AFInfo3 (0x003c) of the same layout, or the older
/// CanonAFInfo (0x0012): the autofocus areas around the image's middle and
/// which of them are in focus. The area around those is taken.
fn canon_point(note: &Directory, model: &str) -> Option<FocusPoint> {
    let newer = [0x0026, 0x003c]
        .into_iter()
        .find_map(|tag| note.shorts(tag).filter(|record| record.len() > 8));
    let count_at = if newer.is_some() { 2 } else { 0 };
    let record = newer.or_else(|| note.shorts(0x0012))?;
    // AFAreaMode 0 is "Off (Manual Focus)"; the older record has none.
    if count_at == 2 && record[1] == 0 {
        return None;
    }
    let count = usize::from(*record.get(count_at)?);
    let [width, height] = [*record.get(count_at + 4)?, *record.get(count_at + 5)?].map(f32::from);
    let signed = |index: usize| record.get(index).map(|&value| f32::from(value as i16));
    // The newer record gives each area a size, the older all the same one.
    let (sizes, columns) = if count_at == 2 { (8, 2) } else { (6, 0) };
    let positions = if count_at == 2 {
        sizes + columns * count
    } else {
        8
    };
    let in_focus = positions + 2 * count;
    let mut bounds: Option<[f32; 4]> = None;
    for area in 0..count {
        let flags = *record.get(in_focus + area / 16)?;
        if flags & (1 << (area % 16)) == 0 {
            continue;
        }
        let (w, h) = if count_at == 2 {
            (signed(sizes + area)?, signed(sizes + count + area)?)
        } else {
            (signed(sizes)?, signed(sizes + 1)?)
        };
        let (x, y) = (signed(positions + area)?, signed(positions + count + area)?);
        let [left, top, right, bottom] = bounds.unwrap_or([
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ]);
        bounds = Some([
            left.min(x - w / 2.0),
            top.min(y - h / 2.0),
            right.max(x + w / 2.0),
            bottom.max(y + h / 2.0),
        ]);
    }
    let [left, top, right, bottom] = bounds?;
    // Up is positive on an EOS, down on a PowerShot.
    let down = if model.contains("EOS") { -1.0 } else { 1.0 };
    let center = [
        width / 2.0 + (left + right) / 2.0,
        height / 2.0 + (top + bottom) / 2.0 * down,
    ];
    FocusPoint::in_pixels(center, [right - left, bottom - top], [width, height])
}

/// AFInfo2 (0x00b7): the image's size, then the area's middle and size, at a
/// place that depends on the record's version. They are set for autofocus on
/// the sensor.
fn nikon_point(note: &Directory) -> Option<FocusPoint> {
    // FocusMode (0x0007) is "MF" or "Manual".
    if note
        .bytes(0x0007)
        .is_some_and(|mode| mode.starts_with(b"M"))
    {
        return None;
    }
    let record = note.bytes(0x00b7)?;
    // AFDetectionMethod 1 is contrast detection.
    let on_sensor = *record.get(4)? == 1;
    let coordinates_available = *record.get(7)? == 1;
    let (start, stated) = match record.get(..4)? {
        b"0100" => (0x10, on_sensor),
        b"0101" => (0x46, on_sensor),
        b"0300" | b"0301" => (0x2a, coordinates_available),
        b"0400" | b"0401" | b"0402" => (0x3e, coordinates_available),
        _ => return None,
    };
    if !stated {
        return None;
    }
    let values = note.as_shorts(record.get(start..start + 12)?);
    let [width, height, x, y, w, h] = <[u16; 6]>::try_from(values).ok()?.map(f32::from);
    FocusPoint::in_pixels([x, y], [w, h], [width, height])
}

/// FocusLocation (0x2027): the image's size and the point in it; and
/// FocusFrameSize (0x2037), whose third value says whether it is set.
fn sony_point(note: &Directory) -> Option<FocusPoint> {
    let location = <[u16; 4]>::try_from(note.shorts(0x2027)?).ok()?;
    let [width, height, x, y] = location.map(f32::from);
    // Without a focus point the image's middle is recorded. FocusMode (0x201b)
    // 0 is manual focus, but some cameras always say so.
    let manual = note
        .bytes(0x201b)
        .is_some_and(|mode| mode.first() == Some(&0));
    if manual && [x, y] == [width / 2.0, height / 2.0] {
        return None;
    }
    let size = match note.shorts(0x2037).as_deref() {
        Some(&[w, h, set]) if set != 0 => [f32::from(w), f32::from(h)],
        _ => [0.0; 2],
    };
    FocusPoint::in_pixels([x, y], size, [width, height])
}

/// FocusPixel (0x1023), in pixels of the image whose size the EXIF states.
fn fujifilm_point(note: &Directory, frame: [f32; 2]) -> Option<FocusPoint> {
    // FocusMode (0x1021) 1 is manual focus.
    if note.shorts(0x1021)?.first() == Some(&1) {
        return None;
    }
    let point = <[u16; 2]>::try_from(note.shorts(0x1023)?).ok()?;
    in_photo_pixels(point.map(f32::from), [0.0; 2], frame)
}

/// AFPointPosition (0x004d) and AFAreaSize (0x00de) in fractions of the image,
/// both far above 1 where there is none; and the image's size as the camera made
/// it, PanasonicImageWidth (0x004b) and PanasonicImageHeight (0x004c), which
/// stays when a program crops the photo.
fn panasonic_point(note: &Directory) -> Option<FocusPoint> {
    // FocusMode (0x0007) 2 is manual focus.
    if note.shorts(0x0007)?.first() == Some(&2) {
        return None;
    }
    let size = note.rationals(0x00de).unwrap_or_default();
    let edge = |tag| Some(note.long(note.bytes(tag)?)? as f32).filter(|edge| *edge > 0.0);
    Some(FocusPoint {
        size: match size[..] {
            [w, h] if w <= 1.0 && h <= 1.0 => [w, h],
            _ => [0.0; 2],
        },
        frame: Frame::Photo(edge(0x004b).zip(edge(0x004c)).map(<[f32; 2]>::from)),
        ..fraction_point(&note.rationals(0x004d)?)?
    })
}

/// AFPointPosition (0x044d) in fractions of the image. The Focus-Points plug-in
/// (<https://github.com/musselwhizzle/Focus-Points>) takes a negative one for
/// manual focus.
fn leica_point(note: &Directory) -> Option<FocusPoint> {
    fraction_point(&note.rationals(0x044d)?)
}

/// AFPointSelected (0x0305) of the CameraSettings (0x2020): after a value
/// without a meaning, the area's middle in fractions of the image. OM cameras
/// add its size in AFTargetInfo (0x030a): the frame's size, then the area's
/// corner and size.
fn olympus_point(note: &Directory) -> Option<FocusPoint> {
    let settings = note.directory(0x2020)?;
    // FocusProcess (0x0302) 0 is "AF Not Used".
    if settings.shorts(0x0302)?.first() == Some(&0) {
        return None;
    }
    let size = match settings.shorts(0x030a).as_deref() {
        Some(&[frame_width, frame_height, _, _, w, h, ..])
            if frame_width > 0 && frame_height > 0 =>
        {
            [
                f32::from(w) / f32::from(frame_width),
                f32::from(h) / f32::from(frame_height),
            ]
        }
        _ => [0.0; 2],
    };
    Some(FocusPoint {
        size,
        ..fraction_point(settings.rationals(0x0305)?.get(1..3)?)?
    })
}

/// A position in pixels of the photo, whose size is stated apart from it.
fn in_photo_pixels(center: [f32; 2], size: [f32; 2], photo: [f32; 2]) -> Option<FocusPoint> {
    Some(FocusPoint {
        frame: Frame::Photo(Some(photo)),
        ..FocusPoint::in_pixels(center, size, photo)?
    })
}

/// A point stated in fractions of the image.
fn fraction_point(position: &[f32]) -> Option<FocusPoint> {
    Some(FocusPoint {
        center: position.try_into().ok()?,
        size: [0.0; 2],
        frame: Frame::Photo(None),
        orientation: Orientation::NoTransforms,
    })
}

/// A directory of a maker note, laid out as one of a TIFF (TIFF 6.0, section 2).
pub(super) struct Directory<'a> {
    data: &'a [u8],
    /// The offset by which the directory means the start of `data`.
    origin: usize,
    first_entry: usize,
    entry_count: usize,
    little_endian: bool,
}

impl<'a> Directory<'a> {
    /// The directory at `start`, whose offsets count from the start of `data`.
    /// Programs that rewrite an EXIF in the other byte order leave the note as
    /// it was, so the order is told from the number of entries, which is below
    /// 256, as ExifTool does.
    pub(super) fn at(data: &'a [u8], start: usize) -> Option<Self> {
        let [first, second] = data.get(start..)?.first_chunk::<2>().copied()?;
        Some(Self {
            data,
            origin: 0,
            first_entry: start + 2,
            entry_count: usize::from(first.max(second)),
            little_endian: first >= second,
        })
    }

    /// The first directory of a TIFF.
    fn of_tiff(data: &'a [u8]) -> Option<Self> {
        let offset = data.get(4..8)?.try_into().ok()?;
        let start = match data.get(..2)? {
            b"II" => u32::from_le_bytes(offset),
            b"MM" => u32::from_be_bytes(offset),
            _ => return None,
        };
        Self::at(data, start as usize)
    }

    /// Where in `data` the value of `tag` is.
    fn place(&self, tag: u16) -> Option<Range<usize>> {
        let (position, entry) = (0..self.entry_count)
            .map(|index| self.first_entry + index * 12)
            .map_while(|position| Some((position, self.data.get(position..position + 12)?)))
            .find(|(_, entry)| self.short(entry) == Some(tag))?;
        let value_size = match self.short(&entry[2..])? {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        let length = (self.long(&entry[4..])? as usize).checked_mul(value_size)?;
        // A value of up to four bytes is in the entry in place of its offset.
        let start = if length <= 4 {
            position + 8
        } else {
            self.offset(&entry[8..])?
        };
        Some(start..start.checked_add(length)?)
    }

    fn bytes(&self, tag: u16) -> Option<&'a [u8]> {
        self.data.get(self.place(tag)?)
    }

    pub(super) fn shorts(&self, tag: u16) -> Option<Vec<u16>> {
        Some(self.as_shorts(self.bytes(tag)?))
    }

    fn as_shorts(&self, bytes: &[u8]) -> Vec<u16> {
        bytes
            .chunks_exact(2)
            .filter_map(|pair| self.short(pair))
            .collect()
    }

    /// Rationals, signed or not: a denominator of 0 gives a value outside any
    /// image.
    fn rationals(&self, tag: u16) -> Option<Vec<f32>> {
        let values = self.bytes(tag)?.chunks_exact(8).filter_map(|pair| {
            let part = |bytes| Some(self.long(bytes)? as i32 as f32);
            Some(part(pair)? / part(&pair[4..])?)
        });
        Some(values.collect())
    }

    /// The directory that `tag` holds or points to.
    fn directory(&self, tag: u16) -> Option<Directory<'a>> {
        let place = self.place(tag)?;
        let start = if place.len() == 4 {
            self.offset(self.data.get(place)?)?
        } else {
            place.start
        };
        Some(Self {
            origin: self.origin,
            ..Self::at(self.data, start)?
        })
    }

    /// The place in `data` that the offset in `bytes` means.
    fn offset(&self, bytes: &[u8]) -> Option<usize> {
        (self.long(bytes)? as usize).checked_sub(self.origin)
    }

    fn short(&self, bytes: &[u8]) -> Option<u16> {
        let bytes = *bytes.first_chunk()?;
        Some(if self.little_endian {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    fn long(&self, bytes: &[u8]) -> Option<u32> {
        let bytes = *bytes.first_chunk()?;
        Some(if self.little_endian {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }
}
