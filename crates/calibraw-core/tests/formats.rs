//! Format fixtures: every file in `data/formats/` is read the way CalibRaw
//! reads it, written again in the current layout, and compared with the
//! `<name>.expected.json` beside it.
//!
//! - `sidecar/*.json`: edit sidecars. `migrated` records whether CalibRaw
//!   saves the file again in the current layout, `edited` whether its edits
//!   differ from the photo's start, and `snapshots` each snapshot's edit as
//!   it is read and saved.
//! - `preset/*.json`: native presets.
//! - `xmp/*.xmp`: Lightroom and Camera Raw presets, with the warnings the
//!   import shows.
//! - `review/*.xmp`, `review/*.jpg`, `review/*.tif`: ratings, flags and color
//!   labels in XMP, read with XMP sync on and red and green renamed
//!   ([`use_xmp_reviews`]). An XMP file is the sidecar of a RAW named after
//!   it, an image carries its packet embedded. `saved` holds the XMP sidecar
//!   after saving each of three reviews, `read_back` the review then read.
//! - `export/*.json`: the XMP packet an export embeds for a `review` (or
//!   none) and the AI-edit mark when `ai_edited`, with the same label names.
//! - `edit/*.calibraw-edit`: edit files as the library's Import edit reads
//!   them: the photo, the LUT and fonts they carry (by size) and those they
//!   lack, and their sidecar read as a `sidecar` fixture is.
//!   `edit/*.calibraw` is a bare sidecar, read as an edit file of the photo
//!   its name names.
//!
//! A file CalibRaw rejects expects `{"error": message}`. To add a case, add
//! the file and run this test with `CALIBRAW_PARITY_BLESS=1`, which writes
//! every expected file; review their diff before committing it.
//!
//! Mask assets are compared by their samples, not their PNG bytes: the bytes
//! depend on the deflate backend that the build's features select, which
//! differs between `cargo test -p calibraw-core` and a workspace build.

use base64::Engine as _;
use calibraw_core::presets::xmp::read_xmp_preset_file;
use calibraw_core::presets::Preset;
use calibraw_core::sidecar;
use calibraw_core::sidecar::package::EditPackage;
use calibraw_core::sidecar::xmp_review::{
    set_xmp_review_settings, LabelNames, XmpReviewSettings, XmpReviewSync, XmpSidecarName,
};
use calibraw_core::sidecar::{ColorLabel, PhotoFile, PhotoFlag, PhotoReview};
use serde_json::{json, Value};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

const KINDS: [(&str, &str); 9] = [
    ("sidecar", "json"),
    ("preset", "json"),
    ("xmp", "xmp"),
    ("review", "xmp"),
    ("review", "jpg"),
    ("review", "tif"),
    ("export", "json"),
    ("edit", "calibraw-edit"),
    ("edit", "calibraw"),
];
const EXPECTED_SUFFIX: &str = ".expected.json";

#[test]
fn format_fixtures_read_as_expected() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/formats");
    let actual_root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("formats");
    let bless = std::env::var_os("CALIBRAW_PARITY_BLESS").is_some();
    let mut failures = Vec::new();
    for (kind, extension) in KINDS {
        for input in inputs(&root.join(kind), extension) {
            let actual = pretty(&read(kind, &input));
            let name = input.file_stem().unwrap().to_string_lossy().into_owned();
            let expected_path = input.with_file_name(format!("{name}{EXPECTED_SUFFIX}"));
            if bless {
                fs::write(&expected_path, &actual).unwrap();
                continue;
            }
            if fs::read_to_string(&expected_path).ok().as_deref() != Some(actual.as_str()) {
                let actual_path = actual_root.join(kind).join(format!("{name}.json"));
                fs::create_dir_all(actual_path.parent().unwrap()).unwrap();
                fs::write(&actual_path, &actual).unwrap();
                failures.push(format!(
                    "diff {} {}",
                    expected_path.display(),
                    actual_path.display()
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} fixture(s) differ; bless with CALIBRAW_PARITY_BLESS=1 if the change is intended:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The fixtures of one kind, sorted so failures list in a stable order.
fn inputs(folder: &Path, extension: &str) -> Vec<PathBuf> {
    let mut inputs: Vec<_> = fs::read_dir(folder)
        .unwrap_or_else(|error| panic!("{}: {error}", folder.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            path.extension().is_some_and(|found| found == extension)
                && !name.ends_with(EXPECTED_SUFFIX)
        })
        .collect();
    inputs.sort();
    assert!(!inputs.is_empty(), "{} has no fixtures", folder.display());
    inputs
}

fn read(kind: &str, path: &Path) -> Value {
    let result = match kind {
        "sidecar" => read_sidecar(path),
        "preset" => read_preset(path),
        "xmp" => read_xmp(path),
        "review" => read_review(path),
        "export" => read_export(path),
        "edit" => read_edit(path),
        _ => unreachable!("KINDS lists every kind"),
    };
    result.unwrap_or_else(|error| json!({ "error": error }))
}

fn read_sidecar(path: &Path) -> Result<Value, String> {
    let loaded = sidecar::decode(&fs::read(path).unwrap()).map_err(|error| error.to_string())?;
    saved_sidecar(loaded)
}

/// A read sidecar and the sidecar CalibRaw saves from it.
fn saved_sidecar(loaded: sidecar::LoadedSidecar) -> Result<Value, String> {
    let start = sidecar::SidecarStart::Keep
        .fingerprint(loaded.start)
        .map_err(|error| error.to_string())?;
    let snapshots = read_snapshots(&loaded.snapshots);
    let saved = sidecar::encode_with_review_and_editing_time(
        loaded.edits,
        loaded.review,
        loaded.editing_time_ms,
        start,
        loaded.snapshots,
    )
    .map_err(|error| error.to_string())?;
    let mut read = json!({
        "migrated": loaded.migrated,
        "edited": loaded.edited,
        "saved": parse(&saved.bytes),
    });
    if !snapshots.is_empty() {
        read["snapshots"] = snapshots.into();
    }
    Ok(read)
}

/// Each snapshot by its name, read and saved as a sidecar of its own.
fn read_snapshots(snapshots: &sidecar::Snapshots) -> serde_json::Map<String, Value> {
    snapshots
        .infos()
        .map(|info| {
            let saved = snapshots.decode(info.id).and_then(sidecar::encode);
            let read = saved.map_or_else(
                |error| json!({ "error": error.to_string() }),
                |bytes| parse(&bytes),
            );
            (info.name, read)
        })
        .collect()
}

fn read_edit(path: &Path) -> Result<Value, String> {
    let package = EditPackage::read_path(path).map_err(|error| error.to_string())?;
    let luts: Vec<_> = package
        .luts()
        .iter()
        .map(|lut| json!({ "id": lut.id, "name": lut.name, "bytes": lut.bytes.len() }))
        .collect();
    let fonts: Vec<_> = package
        .fonts()
        .iter()
        .map(|font| json!({ "id": font.id, "bytes": font.bytes.len() }))
        .collect();
    Ok(json!({
        "photo": package.photo(),
        "luts": luts,
        "fonts": fonts,
        "missing": package.missing(),
        "sidecar": saved_sidecar(package.into_sidecar())?,
    }))
}

fn read_preset(path: &Path) -> Result<Value, String> {
    let preset = Preset::decode(&fs::read(path).unwrap()).map_err(|error| error.to_string())?;
    Ok(parse(&preset.encode().map_err(|error| error.to_string())?))
}

fn read_xmp(path: &Path) -> Result<Value, String> {
    let (import, _) = read_xmp_preset_file(path).map_err(|error| error.to_string())?;
    let saved = import.preset.encode().map_err(|error| error.to_string())?;
    Ok(json!({ "warnings": import.warnings, "saved": parse(&saved) }))
}

/// Turns XMP sync on, with names for two labels as a user might give them.
fn use_xmp_reviews() {
    let mut label_names = LabelNames::default();
    label_names.set_custom(ColorLabel::Red, "Rot");
    label_names.set_custom(ColorLabel::Green, "Grün & gut");
    set_xmp_review_settings(XmpReviewSettings {
        sync: XmpReviewSync::ReadWrite,
        sidecar_name: XmpSidecarName::WithExtension,
        label_names,
    });
}

fn read_review(path: &Path) -> Result<Value, String> {
    use_xmp_reviews();
    let read = sidecar::load_photo_review(&PhotoFile::original(review_photo(path)))
        .map_err(|error| error.to_string())?;
    let mut saved = serde_json::Map::new();
    let reviews = [
        (
            "picked_two_stars",
            PhotoReview {
                flag: PhotoFlag::Picked,
                rating: 2,
                ..PhotoReview::default()
            },
        ),
        (
            "rejected",
            PhotoReview {
                flag: PhotoFlag::Rejected,
                ..PhotoReview::default()
            },
        ),
        (
            "green",
            PhotoReview {
                label: ColorLabel::Green,
                ..PhotoReview::default()
            },
        ),
    ];
    for (label, review) in reviews {
        let photo = PhotoFile::original(review_photo(path));
        let folder = photo.path().parent().unwrap().display().to_string();
        let result = sidecar::save_photo_review(&photo, review)
            // Messages name the file; the folder differs between machines.
            .map_err(|error| error.to_string().replace(&folder, "<folder>"))
            .and_then(|()| {
                let xmp = fs::read_to_string(sidecar::xmp_sidecar_path_for_raw(photo.path()))
                    .map_err(|error| error.to_string())?;
                let read_back =
                    sidecar::load_photo_review(&photo).map_err(|error| error.to_string())?;
                Ok(json!({ "xmp": xmp.lines().collect::<Vec<_>>(), "read_back": read_back }))
            });
        saved.insert(
            label.to_owned(),
            result.unwrap_or_else(|error| json!({ "error": error })),
        );
    }
    Ok(json!({ "read": read, "saved": saved }))
}

fn read_export(path: &Path) -> Result<Value, String> {
    #[derive(serde::Deserialize)]
    struct ExportCase {
        review: Option<PhotoReview>,
        ai_edited: bool,
    }
    use_xmp_reviews();
    let case: ExportCase =
        serde_json::from_slice(&fs::read(path).unwrap()).map_err(|error| error.to_string())?;
    let packet = sidecar::xmp_review::export_packet(case.review, case.ai_edited);
    Ok(json!({ "packet": packet.as_deref().map(|packet| packet.lines().collect::<Vec<_>>()) }))
}

/// A fresh copy of the photo a review fixture belongs to, alone in its folder.
fn review_photo(fixture: &Path) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("formats/review-photos")
        .join(fixture.file_name().unwrap());
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let extension = fixture.extension().unwrap().to_string_lossy();
    if extension == "xmp" {
        let photo = folder.join("photo.raf");
        fs::copy(fixture, sidecar::xmp_sidecar_path_for_raw(&photo)).unwrap();
        photo
    } else {
        let photo = folder.join(format!("photo.{extension}"));
        fs::copy(fixture, &photo).unwrap();
        photo
    }
}

fn parse(bytes: &[u8]) -> Value {
    let mut value = serde_json::from_slice(bytes).expect("CalibRaw writes JSON");
    decode_pngs(&mut value);
    value
}

/// Replaces every `png` field, a base64 grayscale PNG, with its rows of
/// samples. A snapshot's names one in the table its snapshots share.
fn decode_pngs(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields.iter_mut() {
                match field {
                    Value::String(encoded) if key == "png" && !encoded.starts_with("shared:") => {
                        *field = png_rows(encoded);
                    }
                    _ => decode_pngs(field),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(decode_pngs),
        _ => {}
    }
}

fn png_rows(encoded: &str) -> Value {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .expect("PNG assets are base64");
    let mut reader = png::Decoder::new(Cursor::new(bytes))
        .read_info()
        .expect("mask assets are PNGs");
    let mut samples = vec![0; reader.output_buffer_size().expect("PNG size")];
    let frame = reader.next_frame(&mut samples).expect("decode PNG asset");
    let values: Vec<u16> = match frame.bit_depth {
        png::BitDepth::Sixteen => samples
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect(),
        _ => samples.iter().map(|&sample| u16::from(sample)).collect(),
    };
    json!({
        "bit_depth": frame.bit_depth as u8,
        "rows": values.chunks(frame.width as usize).collect::<Vec<_>>(),
    })
}

/// Indented JSON that keeps arrays of numbers, such as curve points, on one
/// line, so expected files stay short enough to review.
fn pretty(value: &Value) -> String {
    fn numeric(value: &Value) -> bool {
        match value {
            Value::Number(_) => true,
            Value::Array(items) => items.iter().all(numeric),
            _ => false,
        }
    }
    fn write(value: &Value, indent: usize, out: &mut String) {
        let pad = "  ".repeat(indent + 1);
        let (open, close, items): (_, _, Vec<_>) = match value {
            Value::Object(fields) if !fields.is_empty() => (
                '{',
                '}',
                fields
                    .iter()
                    .map(|(key, field)| (Some(key), field))
                    .collect(),
            ),
            Value::Array(items) if !items.is_empty() && !numeric(value) => {
                ('[', ']', items.iter().map(|item| (None, item)).collect())
            }
            _ => {
                out.push_str(&value.to_string());
                return;
            }
        };
        out.push(open);
        for (index, (key, item)) in items.iter().enumerate() {
            out.push_str(if index == 0 { "\n" } else { ",\n" });
            out.push_str(&pad);
            if let Some(key) = key {
                out.push_str(&Value::String((*key).clone()).to_string());
                out.push_str(": ");
            }
            write(item, indent + 1, out);
        }
        out.push('\n');
        out.push_str(&"  ".repeat(indent));
        out.push(close);
    }
    let mut out = String::new();
    write(value, 0, &mut out);
    out.push('\n');
    out
}
