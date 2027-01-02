//! Format fixtures: every file in `data/formats/` is read the way CalibRaw
//! reads it, written again in the current layout, and compared with the
//! `<name>.expected.json` beside it.
//!
//! - `sidecar/*.json`: edit sidecars. `migrated` records whether CalibRaw
//!   saves the file again in the current layout, `edited` whether its edits
//!   differ from the photo's start, and `snapshots` each snapshot's edit as
//!   it is read and saved. A JSON fixture may carry `"$base": "<stem>"` to
//!   patch a sibling fixture in the same folder (`"$delete"` drops a key from
//!   the base object).
//! - `preset/*.json`: native presets (also supports `"$base"` overlays).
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
//! - `focus/*.jpg`, `focus/*.dng`: photos that state their focus point as the
//!   makes do, read as the area of the upright photo, or null for none.
//!
//! Full default layouts for sidecars, presets and mask `LocalAdjustments` are
//! pinned verbatim in `data/formats/_defaults.expected.json`. Each fixture's
//! `.expected.json` stores the lossless diff against those defaults (`"$absent"`
//! marks a default key omitted in the output), verified by round-tripping back
//! to the full output on every run.
//!
//! A file CalibRaw rejects expects `{"error": message}`. To add a case, add
//! the file and run this test with `CALIBRAW_PARITY_BLESS=1`, which writes
//! every expected file; review their diff before committing it.
//!
//! Mask assets are compared by their samples, not their PNG bytes: the bytes
//! depend on the deflate backend that the build's features select, which
//! differs between `cargo test -p calibraw-core` and a workspace build.

use base64::Engine as _;
use calibraw_core::pipeline::focus::FocusPicture;
use calibraw_core::pipeline::LocalAdjustments;
use calibraw_core::presets::xmp::read_xmp_preset_file;
use calibraw_core::presets::Preset;
use calibraw_core::sidecar;
use calibraw_core::sidecar::package::EditPackage;
use calibraw_core::sidecar::xmp_review::{
    set_xmp_review_settings, LabelNames, XmpReviewSettings, XmpReviewSync, XmpSidecarName,
};
use calibraw_core::sidecar::{ColorLabel, EditSelection, PhotoFile, PhotoFlag, PhotoReview};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

const KINDS: [(&str, &str); 11] = [
    ("sidecar", "json"),
    ("preset", "json"),
    ("xmp", "xmp"),
    ("review", "xmp"),
    ("review", "jpg"),
    ("review", "tif"),
    ("export", "json"),
    ("edit", "calibraw-edit"),
    ("edit", "calibraw"),
    ("focus", "jpg"),
    ("focus", "dng"),
];
const EXPECTED_SUFFIX: &str = ".expected.json";
const DEFAULTS_EXPECTED: &str = "_defaults.expected.json";
const ABSENT_MARKER: &str = "$absent";
const BASE_KEY: &str = "$base";
const DELETE_MARKER: &str = "$delete";

struct CanonicalDefaults {
    sidecar: Value,
    preset: Value,
    local_adjustments: Value,
}

impl CanonicalDefaults {
    fn build() -> Self {
        let edits = sidecar::default_edit_state();
        let sidecar = parse(&sidecar::encode(edits.clone()).unwrap());
        let preset = parse(
            &Preset::new("Default", "", EditSelection::ALL, &edits)
                .unwrap()
                .encode()
                .unwrap(),
        );
        let local_adjustments = serde_json::to_value(LocalAdjustments::default()).unwrap();
        Self {
            sidecar,
            preset,
            local_adjustments,
        }
    }

    fn as_value(&self) -> Value {
        json!({
            "local_adjustments": self.local_adjustments,
            "preset": self.preset,
            "sidecar": self.sidecar,
        })
    }
}

#[test]
fn format_fixtures_read_as_expected() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/formats");
    let actual_root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("formats");
    let bless = std::env::var_os("CALIBRAW_PARITY_BLESS").is_some();
    let defaults = CanonicalDefaults::build();
    let mut failures = Vec::new();

    // Pin the full default layouts verbatim so diffed fixture goldens stay
    // 100% equivalent to comparing full documents.
    let defaults_expected = root.join(DEFAULTS_EXPECTED);
    let defaults_actual = pretty(&defaults.as_value());
    if bless {
        fs::write(&defaults_expected, &defaults_actual).unwrap();
    } else if fs::read_to_string(&defaults_expected).ok().as_deref()
        != Some(defaults_actual.as_str())
    {
        let actual_path = actual_root.join(DEFAULTS_EXPECTED);
        fs::create_dir_all(actual_path.parent().unwrap()).unwrap();
        fs::write(&actual_path, &defaults_actual).unwrap();
        failures.push(format!(
            "diff {} {}",
            defaults_expected.display(),
            actual_path.display()
        ));
    }

    for (kind, extension) in KINDS {
        for input in inputs(&root.join(kind), extension) {
            let raw_actual = read(kind, &input);
            let compacted = compact_expected(kind, &raw_actual, &defaults);
            let reconstructed = expand_expected(kind, &compacted, &defaults);
            assert_eq!(
                reconstructed,
                raw_actual,
                "{}: expected-diff compaction must be lossless",
                input.display()
            );
            let actual = pretty(&compacted);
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
        "focus" => read_focus(path),
        _ => unreachable!("KINDS lists every kind"),
    };
    result.unwrap_or_else(|error| json!({ "error": error }))
}

fn read_sidecar(path: &Path) -> Result<Value, String> {
    let bytes = load_json_fixture(path)?;
    let loaded = sidecar::decode(&bytes).map_err(|error| {
        // A save replaces a sidecar whose metadata it can read, so a schema or
        // format that is refused has to be refused there as well.
        if matches!(error, sidecar::SidecarError::Unsupported(_)) {
            let metadata = sidecar::decode_sidecar_metadata(&bytes);
            assert!(
                matches!(metadata, Err(sidecar::SidecarError::Unsupported(_))),
                "{}: a save would replace a sidecar that is refused: {error}",
                path.display()
            );
        }
        error.to_string()
    })?;
    saved_sidecar(loaded)
}

/// A read sidecar and the sidecar CalibRaw saves from it.
fn saved_sidecar(loaded: sidecar::LoadedSidecar) -> Result<Value, String> {
    let start = sidecar::SidecarStart::Keep
        .fingerprint(loaded.start)
        .map_err(|error| error.to_string())?;
    let snapshots = read_snapshots(&loaded.snapshots);
    let (history, incomplete) = loaded
        .history
        .restore(&loaded.edits, loaded.stored, || false);
    let open = sidecar::OpenPhoto {
        history: history.into(),
        snapshots: loaded.snapshots,
        ..sidecar::OpenPhoto::default()
    };
    let saved = sidecar::encode_save(
        &loaded.edits,
        loaded.review,
        loaded.editing_time_ms,
        sidecar::SidecarStart::Set(start),
        None,
        Some(&open),
        None,
    )
    .map_err(|error| error.to_string())?
    .sidecar;
    let mut read = json!({
        "migrated": loaded.migrated,
        "edited": loaded.edited,
        "saved": parse(&saved.bytes),
    });
    if !loaded.history.is_empty() {
        let again = sidecar::decode(&saved.bytes).map_err(|error| error.to_string())?;
        let (restored, lost) = again.history.restore(&again.edits, again.stored, || false);
        assert!(!lost && !saved.history_trimmed);
        assert!(!again.migrated, "a saved history must not migrate again");
        assert_eq!(again.edits, loaded.edits);
        assert_eq!(again.snapshots, open.snapshots);
        assert_eq!(restored.undo, open.history.undo);
        assert_eq!(restored.redo, open.history.redo);
        read["history_incomplete"] = incomplete.into();
    }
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

fn read_focus(path: &Path) -> Result<Value, String> {
    let picture = FocusPicture::load(path).map_err(|error| error.to_string())?;
    Ok(json!({ "area": picture.analysis().area }))
}

fn read_preset(path: &Path) -> Result<Value, String> {
    let bytes = load_json_fixture(path)?;
    let preset = Preset::decode(&bytes).map_err(|error| error.to_string())?;
    Ok(parse(&preset.encode().map_err(|error| error.to_string())?))
}

/// Reads a JSON fixture, resolving `"$base": "<stem>"` overlays against a
/// sibling fixture in the same directory when present.
fn load_json_fixture(path: &Path) -> Result<Vec<u8>, String> {
    let raw = fs::read(path).unwrap();
    let Ok(Value::Object(ref object)) = serde_json::from_slice::<Value>(&raw) else {
        return Ok(raw);
    };
    if !object.contains_key(BASE_KEY) {
        return Ok(raw);
    }
    let mut visited = HashSet::new();
    let resolved = resolve_json_overlay(path, &mut visited)?;
    serde_json::to_vec(&resolved).map_err(|error| error.to_string())
}

fn resolve_json_overlay(path: &Path, visited: &mut HashSet<PathBuf>) -> Result<Value, String> {
    assert!(
        visited.insert(path.to_path_buf()),
        "cyclic {BASE_KEY} reference at {}",
        path.display()
    );
    let raw = fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let mut value: Value =
        serde_json::from_slice(&raw).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let Some(object) = value.as_object_mut() else {
        return Ok(value);
    };
    let Some(base_stem) = object.remove(BASE_KEY) else {
        return Ok(value);
    };
    let stem = base_stem
        .as_str()
        .unwrap_or_else(|| panic!("{}: {BASE_KEY} must be a string", path.display()));
    let base_path = path.with_file_name(format!("{stem}.json"));
    let mut base = resolve_json_overlay(&base_path, visited)?;
    apply_patch(&mut base, value);
    Ok(base)
}

fn apply_patch(base: &mut Value, patch: Value) {
    match (base, patch) {
        (Value::Object(base_map), Value::Object(patch_map)) => {
            for (key, value) in patch_map {
                if value.as_str() == Some(DELETE_MARKER) {
                    assert!(
                        base_map.remove(&key).is_some(),
                        "{DELETE_MARKER} referenced missing key {key:?}"
                    );
                } else if let Some(existing) = base_map.get_mut(&key) {
                    apply_patch(existing, value);
                } else {
                    assert_no_delete_markers(&value);
                    base_map.insert(key, value);
                }
            }
        }
        (slot, patch) => {
            assert_no_delete_markers(&patch);
            *slot = patch;
        }
    }
}

fn assert_no_delete_markers(value: &Value) {
    match value {
        Value::String(text) => {
            assert_ne!(
                text, DELETE_MARKER,
                "unexpected {DELETE_MARKER} in new value"
            );
        }
        Value::Array(items) => items.iter().for_each(assert_no_delete_markers),
        Value::Object(fields) => fields.values().for_each(assert_no_delete_markers),
        _ => {}
    }
}

fn compact_expected(kind: &str, value: &Value, defaults: &CanonicalDefaults) -> Value {
    if value.get("error").is_some() {
        return value.clone();
    }
    match kind {
        "sidecar" => compact_sidecar_result(value, defaults),
        "edit" => {
            let mut out = value.clone();
            if let Some(sidecar) = out.get_mut("sidecar") {
                *sidecar = compact_sidecar_result(sidecar, defaults);
            }
            out
        }
        "preset" => compact_saved(value, &defaults.preset, &defaults.local_adjustments),
        "xmp" => {
            let mut out = value.clone();
            if let Some(saved) = out.get_mut("saved") {
                *saved = compact_saved(saved, &defaults.preset, &defaults.local_adjustments);
            }
            out
        }
        _ => value.clone(),
    }
}

fn expand_expected(kind: &str, value: &Value, defaults: &CanonicalDefaults) -> Value {
    if value.get("error").is_some() {
        return value.clone();
    }
    match kind {
        "sidecar" => expand_sidecar_result(value, defaults),
        "edit" => {
            let mut out = value.clone();
            if let Some(sidecar) = out.get_mut("sidecar") {
                *sidecar = expand_sidecar_result(sidecar, defaults);
            }
            out
        }
        "preset" => expand_saved(value, &defaults.preset, &defaults.local_adjustments),
        "xmp" => {
            let mut out = value.clone();
            if let Some(saved) = out.get_mut("saved") {
                *saved = expand_saved(saved, &defaults.preset, &defaults.local_adjustments);
            }
            out
        }
        _ => value.clone(),
    }
}

fn compact_sidecar_result(value: &Value, defaults: &CanonicalDefaults) -> Value {
    let mut out = value.clone();
    if let Some(saved) = out.get_mut("saved") {
        *saved = compact_saved(saved, &defaults.sidecar, &defaults.local_adjustments);
    }
    if let Some(Value::Object(snapshots)) = out.get_mut("snapshots") {
        for snapshot in snapshots.values_mut() {
            if snapshot.get("error").is_none() {
                *snapshot = compact_saved(snapshot, &defaults.sidecar, &defaults.local_adjustments);
            }
        }
    }
    out
}

fn expand_sidecar_result(value: &Value, defaults: &CanonicalDefaults) -> Value {
    let mut out = value.clone();
    if let Some(saved) = out.get_mut("saved") {
        *saved = expand_saved(saved, &defaults.sidecar, &defaults.local_adjustments);
    }
    if let Some(Value::Object(snapshots)) = out.get_mut("snapshots") {
        for snapshot in snapshots.values_mut() {
            if snapshot.get("error").is_none() {
                *snapshot = expand_saved(snapshot, &defaults.sidecar, &defaults.local_adjustments);
            }
        }
    }
    out
}

fn compact_saved(saved: &Value, default_doc: &Value, default_adj: &Value) -> Value {
    let mut prepared = saved.clone();
    if let Some(Value::Array(masks)) = prepared.pointer_mut("/edits/masks/masks") {
        for mask in masks {
            if let Some(adjustments) = mask.get_mut("adjustments") {
                *adjustments = diff_value(adjustments, default_adj);
            }
        }
    }
    diff_value(&prepared, default_doc)
}

fn expand_saved(diff: &Value, default_doc: &Value, default_adj: &Value) -> Value {
    let mut expanded = apply_diff(default_doc, diff);
    if let Some(Value::Array(masks)) = expanded.pointer_mut("/edits/masks/masks") {
        for mask in masks {
            if let Some(adjustments) = mask.get_mut("adjustments") {
                *adjustments = apply_diff(default_adj, adjustments);
            }
        }
    }
    expanded
}

fn diff_value(actual: &Value, default: &Value) -> Value {
    match (actual, default) {
        (Value::Object(actual_map), Value::Object(default_map)) => {
            let mut diff = Map::new();
            for (key, value) in actual_map {
                match default_map.get(key) {
                    Some(default_value) if value == default_value => {}
                    Some(default_value) => {
                        diff.insert(key.clone(), diff_value(value, default_value));
                    }
                    None => {
                        diff.insert(key.clone(), value.clone());
                    }
                }
            }
            for key in default_map.keys() {
                if !actual_map.contains_key(key) {
                    diff.insert(key.clone(), Value::String(ABSENT_MARKER.to_owned()));
                }
            }
            Value::Object(diff)
        }
        _ => actual.clone(),
    }
}

fn apply_diff(default: &Value, diff: &Value) -> Value {
    match (default, diff) {
        (Value::Object(default_map), Value::Object(diff_map)) => {
            let mut out = default_map.clone();
            for (key, value) in diff_map {
                if value.as_str() == Some(ABSENT_MARKER) {
                    out.remove(key);
                } else if let Some(default_value) = default_map.get(key) {
                    out.insert(key.clone(), apply_diff(default_value, value));
                } else {
                    out.insert(key.clone(), value.clone());
                }
            }
            Value::Object(out)
        }
        _ => diff.clone(),
    }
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
            .map_err(|error| {
                error
                    .to_string()
                    .replace(&folder, "<folder>")
                    .replace("<folder>\\", "<folder>/")
            })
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
