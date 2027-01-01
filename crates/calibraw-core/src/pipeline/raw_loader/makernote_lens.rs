//! Lens names that a camera's maker note records only as an ID, looked up in
//! Rawler's lens table. Pentax bodies and Nikon's F-mount bodies write no
//! EXIF lens name at all, OM Digital bodies name newer versions of lenses
//! that Lensfun files under the earlier version's name, and Canon bodies name
//! many third-party lenses only by their focal range, as `17-50mm`.

use super::{LoadedRaw, RawDisplayMetadata};
use rawler::formats::tiff::Rational;
use rawler::lens::{get_lenses, LensDescription};

/// Rawler's mount names for the lenses these IDs identify.
const PENTAX_MOUNT: &str = "k-mount";
const MFT_MOUNT: &str = "MFT-mount";
const NIKON_F_MOUNT: &str = "F-mount";
const CANON_EF_MOUNT: &str = "ef-mount";

/// What LibRaw reads about the lens from a maker note.
pub(super) struct LibRawLens {
    /// `LensID`, encoded per maker; `u64::MAX` when the maker note has none.
    pub(super) id: u64,
    /// The lens's own shortest and longest focal length in millimetres
    /// (`MinFocal`, `MaxFocal`), 0 when unknown.
    pub(super) focal_range: [f32; 2],
    /// The f-number wide open at the focal length used (`MaxAp`), 0 when
    /// unknown.
    pub(super) max_aperture: f32,
}

/// Records `lens` as the maker note's lens, and as the lens itself when the
/// EXIF data names none, so the Info panel and exports show it too.
pub(super) fn record(raw: &mut LoadedRaw, lens: Option<&LensDescription>) {
    let Some(lens) = lens.filter(|lens| !lens.lens_name.trim().is_empty()) else {
        return;
    };
    fill_missing_name(&mut raw.lens_make, &mut raw.lens_model, lens);
    raw.makernote_lens_model.clone_from(&lens.lens_name);
}

/// [`record`] for a photo whose metadata alone is read.
pub(super) fn record_display(metadata: &mut RawDisplayMetadata, lens: Option<&LensDescription>) {
    if let Some(lens) = lens.filter(|lens| !lens.lens_name.trim().is_empty()) {
        fill_missing_name(&mut metadata.lens_make, &mut metadata.lens_model, lens);
    }
}

fn fill_missing_name(make: &mut String, model: &mut String, lens: &LensDescription) {
    if model.trim().is_empty() {
        make.clone_from(&lens.lens_make);
        model.clone_from(&lens.lens_model);
    }
}

/// The lens a LibRaw maker-note `LensID` names, read as Pentax, Olympus,
/// Nikon or Canon encodes it by `camera_make`. Other makers' IDs are not
/// looked up, and a Canon ID only when `exif_model` is a bare focal range.
pub(super) fn from_libraw(
    camera_make: &str,
    exif_model: &str,
    lens: &LibRawLens,
    focal_length: f32,
) -> Option<&'static LensDescription> {
    let lens_id = lens.id;
    // LibRaw stores -1 when the maker note has no lens ID.
    if lens_id == u64::MAX {
        return None;
    }
    let make = camera_make.to_ascii_lowercase();
    if make.contains("pentax") || make.contains("ricoh") {
        // LibRaw packs the two LensType bytes as `id << 8 | sub_id`.
        let id = u32::try_from(lens_id >> 8).ok()?;
        pentax((id, (lens_id & 0xff) as u32), focal_length)
    } else if make.contains("olympus") || make.starts_with("om ") {
        // LibRaw packs LensType bytes 0, 2 and 3 as Rawler's composite ID.
        let olympus_id = format!(
            "{:02X} {:02X} {:02X}",
            (lens_id >> 16) & 0xff,
            (lens_id >> 8) & 0xff,
            lens_id & 0xff
        );
        unique_name(
            get_lenses().iter().filter(|lens| {
                lens.mount == MFT_MOUNT
                    && lens.identifiers.olympus_id.as_deref() == Some(olympus_id.as_str())
            }),
            focal_length,
        )
    } else if make.contains("nikon") {
        nikon_f(lens_id, focal_length)
    } else if make.contains("canon") && is_focal_range(exif_model) {
        canon_ef(lens, focal_length)
    } else {
        None
    }
}

/// Whether a lens name is only a focal length or range, such as `17-50mm`.
/// Canon bodies write that for a lens that does not give them its name.
fn is_focal_range(model: &str) -> bool {
    model.trim().strip_suffix("mm").is_some_and(|range| {
        range.starts_with(|character: char| character.is_ascii_digit())
            && range
                .chars()
                .all(|character| character.is_ascii_digit() || matches!(character, '.' | '-'))
    })
}

/// The EF-mount lens of a Canon LensType. Third-party lenses reuse Canon's
/// IDs, so one ID stands for many lenses. As in Exiv2
/// (`printCsLensTypeByMetadata` in `src/canonmn_int.cpp`), the focal range has
/// to be the lens's own and the maximum aperture has to lie within its range.
/// Lenses that still differ after that, such as the Sigma and the Tamron
/// 17-50mm f/2.8 with ID 137, name nothing.
fn canon_ef(lens: &LibRawLens, focal_length: f32) -> Option<&'static LensDescription> {
    let id = u32::try_from(lens.id).ok()?;
    // A lens without electronic contact has ID 0 and no focal range.
    if id == 0 || lens.focal_range[0] <= 0.0 || lens.max_aperture <= 0.0 {
        return None;
    }
    unique_name(
        get_lenses().iter().filter(|entry| {
            let [Some(shortest), Some(longest)] = entry.focal_range.each_ref().map(rational) else {
                return false;
            };
            let [Some(widest), Some(narrowest)] = entry.aperture_range.each_ref().map(rational)
            else {
                return false;
            };
            // Exiv2 allows 0.1. LibRaw leaves Canon's code for a third of a
            // stop (0x0c of 0x20) unrounded, so f/6.3 reads as 6.44.
            let tolerance = |aperture: f32| (0.03 * aperture).max(0.1);
            entry.mount == CANON_EF_MOUNT
                && entry.identifiers.id == Some((id, 0))
                && (shortest - lens.focal_range[0]).abs() < 0.5
                && (longest - lens.focal_range[1]).abs() < 0.5
                && lens.max_aperture >= widest - tolerance(widest)
                && lens.max_aperture <= narrowest + tolerance(narrowest)
        }),
        focal_length,
    )
}

fn rational(value: &Rational) -> Option<f32> {
    (value.d != 0).then(|| value.n as f32 / value.d as f32)
}

/// The F-mount lens of a Nikon composite lens ID. LibRaw packs the maker
/// note's LensIDNumber, LensFStops, MinFocalLength, MaxFocalLength,
/// MaxApertureAtMinFocal, MaxApertureAtMaxFocal, MCUVersion and LensType into
/// `LensID`, first byte highest (`LibRaw::processNikonLensData` in
/// `src/metadata/nikon.cpp`), with the LensType bit of an FT-1 adapter
/// cleared. Rawler keys its table by the same eight bytes in that order
/// (`NefLensDataF::composite_id`), and marks lenses that share an ID with a
/// suffix: `… 02.1`, `… 02.2`. For a Z-mount lens, which its body names in
/// the EXIF data, LibRaw stores a 16-bit ID instead.
fn nikon_f(lens_id: u64, focal_length: f32) -> Option<&'static LensDescription> {
    if lens_id <= 0xffff {
        return None;
    }
    let id = lens_id
        .to_be_bytes()
        .map(|byte| format!("{byte:02X}"))
        .join(" ");
    unique_name(
        get_lenses().iter().filter(|lens| {
            lens.mount == NIKON_F_MOUNT
                && lens
                    .identifiers
                    .nikon_id
                    .as_deref()
                    .is_some_and(|key| key.split('.').next() == Some(id.as_str()))
        }),
        focal_length,
    )
}

/// The lens a Pentax DNG names in its `DNGPrivateData`: Pentax writes its
/// maker note there as `PENTAX \0`, a byte order mark and an IFD whose
/// offsets count from the start of the block.
pub(super) fn from_pentax_dng_private_data(
    data: &[u8],
    focal_length: f32,
) -> Option<&'static LensDescription> {
    let body = data.strip_prefix(b"PENTAX \0")?;
    let little_endian = match body.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |offset: usize| {
        let bytes: [u8; 2] = data.get(offset..offset + 2)?.try_into().ok()?;
        Some(if little_endian {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    const IFD_START: usize = 10;
    const LENS_TYPE_TAG: u16 = 0x003f;
    const BYTE_TYPE: u16 = 1;
    let entries = usize::from(u16_at(IFD_START)?);
    (0..entries).find_map(|index| {
        let entry = IFD_START + 2 + index * 12;
        if u16_at(entry)? != LENS_TYPE_TAG || u16_at(entry + 2)? != BYTE_TYPE {
            return None;
        }
        // LensType holds 2 to 4 bytes, so they sit inline in the value field.
        let value = data.get(entry + 8..entry + 10)?;
        pentax((u32::from(value[0]), u32::from(value[1])), focal_length)
    })
}

/// The K-mount lens of a Pentax LensType `(id, sub_id)`. IDs 0–2 mean no lens,
/// or a K, M or A lens without electronic identification.
fn pentax(id: (u32, u32), focal_length: f32) -> Option<&'static LensDescription> {
    if id.0 <= 2 {
        return None;
    }
    unique_name(
        get_lenses()
            .iter()
            .filter(|lens| lens.mount == PENTAX_MOUNT && lens.identifiers.id == Some(id)),
        focal_length,
    )
}

/// The one lens among `lenses`, by name. Third-party lenses can share an ID, so
/// when names differ only those covering `focal_length` are kept; a tie left
/// after that names nothing.
fn unique_name(
    lenses: impl Iterator<Item = &'static LensDescription>,
    focal_length: f32,
) -> Option<&'static LensDescription> {
    let lenses = lenses.collect::<Vec<_>>();
    let single = |lenses: &[&'static LensDescription]| {
        let first = *lenses.first()?;
        lenses
            .iter()
            .all(|lens| lens.lens_name == first.lens_name)
            .then_some(first)
    };
    single(&lenses).or_else(|| {
        let covering = lenses
            .iter()
            .copied()
            .filter(|lens| {
                let [low, high] = lens.focal_range;
                low.d != 0
                    && high.d != 0
                    && focal_length >= low.n as f32 / low.d as f32 - 0.5
                    && focal_length <= high.n as f32 / high.d as f32 + 0.5
            })
            .collect::<Vec<_>>();
        single(&covering)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canon_lens_id_names_only_an_unambiguous_lens() {
        let name = |exif_model: &str, id, focal_range, max_aperture| {
            let lens = LibRawLens {
                id,
                focal_range,
                max_aperture,
            };
            from_libraw("Canon", exif_model, &lens, focal_range[0])
                .map(|lens| lens.lens_name.as_str())
        };

        // IDs that Canon lenses share, settled by the focal range.
        let tamron = Some("Tamron AF 17-50mm f/2.8 Di-II LD Aspherical");
        assert_eq!(name("17-50mm", 161, [17.0, 50.0], 2.83), tamron);
        let sigma = Some("Sigma 70-300mm f/4-5.6 [APO] DG Macro");
        assert_eq!(name("70-300mm", 8, [70.0, 300.0], 4.0), sigma);
        assert_eq!(name("70-300mm", 8, [70.0, 300.0], 5.66), sigma);
        // The same ID and focal range, settled by the maximum aperture.
        let sigma = Some("Sigma 100-400mm f/5-6.3 DG OS HSM");
        assert_eq!(name("100-400mm", 183, [100.0, 400.0], 6.44), sigma);
        assert_eq!(name("100-400mm", 183, [100.0, 400.0], 5.19), None);
        // Sigma and Tamron 17-50mm f/2.8.
        assert_eq!(name("17-50mm", 137, [17.0, 50.0], 2.83), None);
        // No contact with the lens, an unknown ID and an unlisted range.
        assert_eq!(name("", 0, [0.0, 0.0], 0.0), None);
        assert_eq!(name("70-300mm", 0, [70.0, 300.0], 4.0), None);
        assert_eq!(name("17-50mm", u64::MAX, [17.0, 50.0], 2.83), None);
        assert_eq!(name("18-55mm", 161, [18.0, 55.0], 3.56), None);
        // A lens the body names itself keeps that name alone.
        let named = "EF28-80mm f/3.5-5.6";
        assert_eq!(name(named, 40, [28.0, 80.0], 3.56), None);
    }
}
