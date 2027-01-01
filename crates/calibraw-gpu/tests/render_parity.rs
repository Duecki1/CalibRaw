//! Render parity: every case in `data/render-parity/` is exported and compared
//! with its golden image.
//!
//! A case is `<input>/<name>.json`, a CalibRaw sidecar whose missing fields
//! keep their default values, so it lists only what it changes; a sidecar the
//! app saved works as it is. `<input>` names the synthetic photo it develops
//! (see [`input`]). The golden is `<name>.png` beside it, a 16-bit PNG in the
//! input's output colour space (sRGB unless the input names another).
//!
//! A `masks-<input>` case exports the masks of its edit instead, as the app's
//! mask export writes them: `<name>-mask-<NN>.png` beside it is mask `NN`'s
//! golden, 16-bit greyscale coverage, compared as the colour goldens are.
//!
//! A `merge-<merge>` case develops the master that one of the library's merges makes of a
//! photo sequence in `data/formats/merge/` ([`merged_input`]).
//!
//! Cases render on the machine's GPU, or wgpu's software adapter without one
//! (Mesa's lavapipe in CI). GPUs round differently, so a render matches when
//! the mean colour of every [`BLOCK_EDGE`]-pixel square stays within
//! [`BLOCK_TOLERANCE`] of the golden: rounding that moves single pixels, such
//! as a grain cell or mask edge, averages out, while a changed tone or colour
//! does not. `CALIBRAW_PARITY_BLESS=1` rewrites every golden; review the
//! changed images before committing them. A failing case leaves its render and
//! an amplified difference image in `target/tmp/render-parity/`.
//!
//! The edit is rendered as the export path receives it, from the source the
//! app prepares first (`SourceCorrections`): hot pixels repaired and the lens
//! corrected, at the photo's full size before a binned input is binned. The
//! synthetic photos name no lens, so only manual corrections apply. What else
//! the app prepares before an export is not covered: LUTs and the source images
//! of range, depth and AI masks.

use calibraw_core::luts::ResolvedLook;
use calibraw_core::sidecar::{self, EditState};
use calibraw_gpu::pipeline::stack::StackBlend;
use calibraw_gpu::pipeline::{
    build_proxy, denoise_burst, export_mask_pngs, merge_hdr_bracket, merge_panorama,
    spawn_tiled_export, stack_exposures, stack_focus, CameraColorModel, CameraProfileChoice,
    CameraProfileMode, CameraWhiteBalanceModel, CfaKind, CompactPixelMap, ExportBitDepth,
    ExportEvent, ExportFiles, ExportFormat, ExportMetadata, ExportSettings, ExportTarget,
    GpuProgramPrewarm, LinearSampleFormat, LoadedRaw, LocalAdjustments, MaskPngJob, MergeJob,
    MergeOptions, OutputColorSpace, PanoramaOptions, ProfileColor, ProxySpec, RasterClipping,
    SourceCorrections, TileSpec, TiledExportJob, ToneCurve,
};
use calibraw_gpu::{
    request_headless_device, wgpu, HeadlessAdapter, HeadlessDevice, HeadlessDeviceRequest,
};
use image::{ImageBuffer, Rgb, RgbImage};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc};

type Rgb16Image = ImageBuffer<Rgb<u16>, Vec<u16>>;

/// Divisible by the 2×2 Bayer and 6×6 X-Trans patterns.
const WIDTH: u32 = 288;
const HEIGHT: u32 = 192;
/// Edge of the squares whose mean colours are compared.
const BLOCK_EDGE: u32 = 8;
/// How far a square's mean may move in any channel, in output units (two
/// 8-bit levels).
const BLOCK_TOLERANCE: f32 = 2.0 / 255.0;

#[test]
fn rendered_cases_match_their_goldens() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/render-parity");
    let output = Path::new(env!("CARGO_TARGET_TMPDIR")).join("render-parity");
    fs::create_dir_all(&output).unwrap();
    let bless = std::env::var_os("CALIBRAW_PARITY_BLESS").is_some();
    let gpu = request_headless_device(&HeadlessDeviceRequest {
        label: "render parity",
        adapter: HeadlessAdapter::PreferredOrSoftware(wgpu::PowerPreference::HighPerformance),
        texture_dimension: wgpu::Limits::default().max_texture_dimension_2d,
    })
    .unwrap_or_else(|error| panic!("render parity needs a GPU adapter: {error}"));

    let program_prewarm = Arc::new(GpuProgramPrewarm::on_demand(Some(
        output.join("pipeline-cache"),
    )));
    let defaults = CaseDefaults::build();
    let mut cached_inputs: HashMap<String, Input> = HashMap::new();
    let mut cached_input = |name: &str| -> Input {
        if let Some(found) = cached_inputs.get(name) {
            return found.clone();
        }
        let built = match name.strip_prefix("merge-") {
            Some(merge) => merged_input(merge, &gpu, &program_prewarm, &output),
            None => input(name),
        };
        cached_inputs.insert(name.to_owned(), built.clone());
        built
    };

    let mut failures = Vec::new();
    for case in cases(&root) {
        let input_name = case
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy();
        let name = format!(
            "{input_name}-{}",
            case.file_stem().unwrap().to_string_lossy()
        );
        // Each render beside the golden it is compared with.
        let mut renders = Vec::new();
        if let Some(path) = input_name
            .strip_prefix("thumbnail-")
            .and_then(image_fixture)
        {
            // Library thumbnails are already display encoded. Compare them
            // directly, without passing through a second view transform.
            let rendered = output.join(format!("{name}.png"));
            let thumb = calibraw_core::pipeline::load_raw_thumbnail(&path, WIDTH / 2).unwrap();
            image::save_buffer(
                &rendered,
                &thumb.rgba,
                thumb.width,
                thumb.height,
                image::ColorType::Rgba8,
            )
            .unwrap();
            renders.push((rendered, case.with_extension("png")));
        } else if let Some(input_name) = input_name.strip_prefix("masks-") {
            let stem = case.file_stem().unwrap().to_string_lossy();
            let edits = edits(&case, &defaults);
            let files: Vec<_> = (1..=edits.masks.masks.len())
                .map(|number| {
                    let file = format!("-mask-{number:02}.png");
                    (
                        output.join(format!("{name}{file}")),
                        case.with_file_name(format!("{stem}{file}")),
                    )
                })
                .collect();
            let targets: Vec<_> = files.iter().map(|(rendered, _)| rendered.clone()).collect();
            export_masks(cached_input(input_name), edits, &targets);
            renders.extend(files);
        } else {
            let rendered = output.join(format!("{name}.png"));
            let edits = edits(&case, &defaults);
            render(
                &gpu.device,
                &gpu.queue,
                &program_prewarm,
                with_camera_profile(cached_input(&input_name), &edits),
                edits,
                TileSpec::default(),
                &rendered,
            );
            let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
            renders.push((rendered, case.with_extension("png")));
        }
        for (rendered, golden) in renders {
            let name = rendered.file_stem().unwrap().to_string_lossy();
            if bless {
                fs::copy(&rendered, &golden).unwrap();
                continue;
            }
            let actual = image::open(&rendered).unwrap().into_rgb16();
            let Ok(expected) = image::open(&golden) else {
                // Goldens are local-only (gitignored), so CI has none to compare.
                if std::env::var_os("CI").is_some() {
                    continue;
                }
                failures.push(format!("{name}: no golden at {}", golden.display()));
                continue;
            };
            let expected = expected.into_rgb16();
            let difference = largest_block_difference(&expected, &actual);
            if difference > BLOCK_TOLERANCE {
                let diff = output.join(format!("{name}.diff.png"));
                difference_image(&expected, &actual).save(&diff).unwrap();
                failures.push(format!(
                    "{name}: a square's mean moved by {:.1} 8-bit levels; see {} and {}",
                    difference * 255.0,
                    rendered.display(),
                    diff.display()
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "rendered on {}; bless with CALIBRAW_PARITY_BLESS=1 if the change is intended:\n{}",
        gpu.adapter_info.name,
        failures.join("\n")
    );
}

/// Every case, sorted so failures list in a stable order.
fn cases(root: &Path) -> Vec<PathBuf> {
    let mut cases = Vec::new();
    for input in fs::read_dir(root).unwrap() {
        for entry in fs::read_dir(input.unwrap().path()).unwrap() {
            let path = entry.unwrap().path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                cases.push(path);
            }
        }
    }
    cases.sort();
    assert!(!cases.is_empty(), "{} has no cases", root.display());
    cases
}

struct CaseDefaults {
    document: Value,
    mask: Value,
    component: Value,
}

impl CaseDefaults {
    fn build() -> Self {
        let document =
            serde_json::from_slice(&sidecar::encode(sidecar::default_edit_state()).unwrap())
                .unwrap();
        let mask = json!({
            "adjustments": LocalAdjustments::default(),
            "adjustments_enabled": true,
            "components": [],
            // Matches LocalMask::effect (retires with that legacy field in v2.0.0).
            "effect": "Adjustment",
            "enabled": true,
            "invert": false,
            "name": "Mask",
            "opacity": 1.0,
        });
        let component = json!({
            "combine": "Add",
            "enabled": true,
            "invert": false,
            "name": "Component",
        });
        Self {
            document,
            mask,
            component,
        }
    }
}

/// The case's sidecar, its missing fields (including omitted mask and
/// component defaults) taken from a default edit.
fn edits(case: &Path, defaults: &CaseDefaults) -> EditState {
    let mut document = defaults.document.clone();
    let changes: Value = serde_json::from_slice(&fs::read(case).unwrap())
        .unwrap_or_else(|error| panic!("{}: {error}", case.display()));
    merge(&mut document, changes);
    if let Some(Value::Array(masks)) = document.pointer_mut("/edits/masks/masks") {
        for mask in masks {
            let mut merged = defaults.mask.clone();
            merge(&mut merged, mask.take());
            if let Some(Value::Array(components)) = merged.get_mut("components") {
                for component in components {
                    let mut merged_component = defaults.component.clone();
                    merge(&mut merged_component, component.take());
                    *component = merged_component;
                }
            }
            *mask = merged;
        }
    }
    sidecar::decode(&serde_json::to_vec(&document).unwrap())
        .unwrap_or_else(|error| panic!("{}: {error}", case.display()))
        .edits
}

/// Overwrites `base` with `changes`, merging objects field by field.
fn merge(base: &mut Value, changes: Value) {
    match (base, changes) {
        (Value::Object(base), Value::Object(changes)) => {
            for (key, value) in changes {
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, changes) => *base = changes,
    }
}

/// A case's synthetic photo ([`input`]).
#[derive(Clone)]
struct Input {
    raw: LoadedRaw,
    /// Developed at half its size, reduced as a preview's proxy is (a mosaic
    /// binned to RGB, a raster averaged), after the source corrections.
    binned: bool,
    /// The colour space the case is exported in.
    color_space: OutputColorSpace,
}

/// The input with the camera profile the edit chooses, applied to the decode as the app
/// applies it. The cases have no profile folder, so a DCP cannot be chosen.
fn with_camera_profile(mut input: Input, edits: &EditState) -> Input {
    let choice = CameraProfileChoice::from_saved(edits.camera_profile.as_deref(), None);
    if choice != CameraProfileChoice::Automatic {
        input.raw = input
            .raw
            .with_camera_profile_selection(CameraProfileMode::Automatic, None, &choice)
            .expect("the input keeps what its colour was read from")
            .unwrap();
        assert_eq!(input.raw.profile_color.profile_choice, choice);
    }
    input
}

/// Photosites of the `-hot` inputs that read far too bright, as `(x, y,
/// level)`, the level a share of the range from black to white. Each lies
/// where its four nearest photosites of its channel are darker than an eighth
/// of it, so removal finds it, in the dark end and the middle of the exposure
/// ramp, the colour patches, the gratings and the hue sweep, at and below
/// saturation; two lie side by side, photosites of different colours. The
/// last is on the left edge, which removal leaves alone. In `mono-hot`, whose
/// photosites all record luminance, the pair are each other's neighbours and
/// those at full level in the colour patches and the hue sweep have
/// neighbours brighter than an eighth of them, so
/// removal leaves them too.
const HOT_PHOTOSITES: [(u32, u32, f32); 9] = [
    (37, 9, 1.0),
    (150, 30, 0.6),
    (40, 20, 1.0),
    (41, 20, 1.0),
    (62, 52, 1.0),
    (203, 118, 1.0),
    (101, 153, 1.0),
    (240, 182, 0.4),
    (0, 100, 1.0),
];

/// The tone curve of the `-profile-tone` inputs' camera profile, as a DCP's
/// ProfileToneCurve holds it: linear in and out, from (0, 0) to (1, 1),
/// lifting the midtones and flattening towards white as camera profiles do.
const PROFILE_TONE_CURVE: [[f32; 2]; 7] = [
    [0.0, 0.0],
    [0.02, 0.035],
    [0.1, 0.22],
    [0.25, 0.48],
    [0.5, 0.78],
    [0.75, 0.93],
    [1.0, 1.0],
];

/// The image in `data/formats/image` that `<format>-<stem>` names, or `None`
/// for a synthetic photo's name.
fn image_fixture(name: &str) -> Option<PathBuf> {
    let (format @ ("png" | "jpg" | "tif" | "dng"), stem) = name.split_once('-')? else {
        return None;
    };
    Some(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/formats/image")
            .join(format!("{stem}.{format}")),
    )
}

/// The master of `merge`, written to `output` and opened as the editor opens it. Its
/// sequence of synthetic photos lies in `data/formats/merge/`:
/// - `night`: a tripod's view of moving stars and a passing light over a ground that is lit
///   in the second photo, with two hot photosites and half the exposure in the fourth;
/// - `burst`: handheld and noisy, with a ball that moves and the lens covered in the last;
/// - `bracket`: exposures two stops apart of a dark room with a bright window;
/// - `focus`: focused on the left, the middle and the right;
/// - `panorama`: views turned by 22 degrees, the last half a stop darker.
fn merged_input(
    merge: &str,
    gpu: &HeadlessDevice,
    program_prewarm: &Arc<GpuProgramPrewarm>,
    output: &Path,
) -> Input {
    let sequence = match merge {
        "hdr" => "bracket",
        "burst-denoise" => "burst",
        "long-exposure" | "light-trails" | "star-trails" => "night",
        "focus-stack" => "focus",
        "panorama" => "panorama",
        _ => panic!("unknown merge {merge:?}"),
    };
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/formats/merge")
        .join(sequence);
    let mut photos: Vec<PathBuf> = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    photos.sort();
    // As the library's dialog opens for each.
    let options = MergeOptions {
        align: sequence != "night",
        remove_hot_pixels: merge == "star-trails",
        ..MergeOptions::default()
    };
    let job = MergeJob {
        device: &gpu.device,
        queue: &gpu.queue,
        photos: &photos,
        options,
        denoise: None,
        program_prewarm: Some(Arc::clone(program_prewarm)),
    };
    let path = output.join(format!("merge-{merge}.tif"));
    let mut file = fs::File::create(&path).unwrap();
    let progress = |_| true;
    let merged = match merge {
        "hdr" => merge_hdr_bracket(job, progress),
        "burst-denoise" => denoise_burst(job, progress),
        "long-exposure" => stack_exposures(job, StackBlend::Average, progress),
        "focus-stack" => stack_focus(job, progress),
        "panorama" => {
            merge_panorama(job, PanoramaOptions::default(), Some(output), progress)
                .and_then(|master| master.write_tiff(&mut file, progress))
                .unwrap_or_else(|error| panic!("{merge}: {error:#}"));
            return file_input(&path);
        }
        _ => stack_exposures(job, StackBlend::Brightest, progress),
    };
    merged
        .and_then(|master| master.write_tiff(&mut file))
        .unwrap_or_else(|error| panic!("{merge}: {error:#}"));
    file_input(&path)
}

/// A photo file, decoded as the editor decodes it, including its colour metadata and DNG
/// sensor corrections.
fn file_input(path: &Path) -> Input {
    Input {
        raw: calibraw_core::pipeline::load_raw_file(path)
            .unwrap_or_else(|error| panic!("{}: {error:#}", path.display())),
        binned: false,
        color_space: OutputColorSpace::Srgb,
    }
}

/// The synthetic photo a case develops:
/// - `png-<stem>`, `jpg-<stem>`, `tif-<stem>` and `dng-<stem>`: the corresponding image in
///   `data/formats/image`;
/// - `scene`: the test scene as scene-linear Rec.2020, which skips the sensor
///   stages;
/// - `bayer` and `xtrans`: the scene seen through an RGGB or X-Trans mosaic,
///   with black level, white balance, clipped highlights and noise;
/// - `mono`: the scene's luminance seen by a sensor without colour filters,
///   with the mosaics' black level, clipped highlights and noise and no white
///   balance;
/// - `linear`: the scene as a LinearRaw DNG holds it, camera RGB demosaiced
///   already, with the mosaics' white balance, clipped highlights and noise;
/// - `bayer-hot`, `xtrans-hot` and `mono-hot`: those mosaics with
///   [`HOT_PHOTOSITES`];
/// - `<mosaic>-binned`, `linear-binned` and file inputs with `-binned`: reduced as a preview proxy
///   ([`Input::binned`]);
/// - `<mosaic>-profile-tone`: a mosaic whose camera profile has a tone curve
///   ([`PROFILE_TONE_CURVE`]);
/// - `<input>-<colour space>`: any of these exported in a colour space other
///   than sRGB, named by its `OutputColorSpace::id` (`scene-display-p3`).
fn input(name: &str) -> Input {
    for space in OutputColorSpace::ALL {
        if let Some(input_name) = name.strip_suffix(&format!("-{}", space.id())) {
            return Input {
                color_space: space,
                ..input(input_name)
            };
        }
    }
    if let Some(sensor) = name.strip_suffix("-profile-tone") {
        let mut input = input(sensor);
        let mut color = ProfileColor::clone(&input.raw.profile_color);
        color.camera_profile.tone_curve =
            Some(ToneCurve::new(PROFILE_TONE_CURVE.to_vec()).unwrap());
        input.raw.profile_color = Arc::new(color);
        return input;
    }
    if let Some(sensor) = name.strip_suffix("-binned") {
        return Input {
            binned: true,
            ..input(sensor)
        };
    }
    if let Some(path) = image_fixture(name) {
        return file_input(&path);
    }
    if let Some(sensor) = name.strip_suffix("-hot") {
        let mut raw = input(sensor).raw;
        let samples = raw.raw_pixels.make_mut();
        for (x, y, level) in HOT_PHOTOSITES {
            samples[(y * WIDTH + x) as usize] = (BLACK + level * (WHITE - BLACK)).round() as u16;
        }
        return Input {
            raw,
            binned: false,
            color_space: OutputColorSpace::Srgb,
        };
    }
    let scene: Vec<f32> = (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).flat_map(move |x| scene(x, y)))
        .collect();
    let raster = LoadedRaw::from_scene_linear_rec2020(WIDTH, HEIGHT, scene.clone()).unwrap();
    // As-shot white balance: red and blue reach the sensor weaker than green.
    const WB: [f32; 4] = [2.1, 1.0, 1.6, 1.0];
    // Scene white lands at half the sensor's range, so the top of the
    // exposure ramp and the specular spots clip.
    const SCENE_WHITE: f32 = 0.5;
    // The level a sensor sample at `(x, y)` records for `light`, a scene
    // value as it reaches the photosite, as a share of the range from black
    // to white.
    let record = |x: u32, y: u32, light: f32| {
        let signal = light * SCENE_WHITE;
        let noise = (hash(x, y) - 0.5) * 0.004 * (signal + 0.01).sqrt();
        (signal + noise).clamp(0.0, 1.0)
    };
    // The level a sample of `channel`'s scene value records.
    let sensor = |x: u32, y: u32, channel: usize, wb: f32| {
        record(x, y, scene[(y * WIDTH + x) as usize * 3 + channel] / wb)
    };
    // The level a photosite without a colour filter records: the scene's
    // Rec. 2020 luminance, with no white balance.
    let luminance_sensor = |x: u32, y: u32| {
        let index = (y * WIDTH + x) as usize * 3;
        let [red, green, blue] = [scene[index], scene[index + 1], scene[index + 2]];
        record(x, y, 0.2627 * red + 0.6780 * green + 0.0593 * blue)
    };
    // Colour indices: 0 red, 1 green, 2 blue, 3 the second Bayer green.
    let (cfa_kind, period, pattern) = match name {
        "scene" => {
            return Input {
                raw: raster,
                binned: false,
                color_space: OutputColorSpace::Srgb,
            }
        }
        "linear" => {
            let rgb: Vec<f32> = (0..WIDTH * HEIGHT)
                .flat_map(|index| {
                    let (x, y) = (index % WIDTH, index / WIDTH);
                    (0..3).map(move |channel| sensor(x, y, channel, WB[channel]))
                })
                .collect();
            // The identity camera matrix with a white-balance model, which
            // makes the raster camera RGB before white balance.
            let color = ProfileColor {
                white_balance_model: Some(CameraWhiteBalanceModel {
                    base_wb: WB,
                    cdesc: *b"RGBG",
                    base_cct: 5000.0,
                    color: CameraColorModel::Matrix {
                        xyz_to_camera: [
                            [1.0, 0.0, 0.0],
                            [0.0, 1.0, 0.0],
                            [0.0, 0.0, 1.0],
                            [0.0; 3],
                        ],
                    },
                }),
                ..ProfileColor::default()
            };
            let raw = LoadedRaw {
                raster_clipping: RasterClipping::of_linear_raw(&rgb, LinearSampleFormat::Integer),
                scene_linear_raster: Some(rgb.into()),
                wb_coeffs: WB,
                profile_color: Arc::new(color),
                ..raster
            };
            assert!(raw.is_camera_linear_raster() && raw.raster_clipping.is_recorded());
            return Input {
                raw,
                binned: false,
                color_space: OutputColorSpace::Srgb,
            };
        }
        "bayer" => (CfaKind::Bayer, 2, vec![0, 1, 3, 2]),
        "xtrans" => (CfaKind::XTrans, 6, XTRANS.concat()),
        // Every photosite is a green index, as the decoders give one.
        "mono" => (CfaKind::Monochrome, 1, vec![1]),
        _ => panic!(
            "unknown input {name:?}; use scene, linear, bayer, xtrans or mono, each mosaic \
             optionally with -hot, then -binned and then -profile-tone, linear optionally with \
             -binned, and any optionally with a colour space"
        ),
    };
    let monochrome = cfa_kind == CfaKind::Monochrome;
    let pixels = (0..WIDTH * HEIGHT)
        .map(|index| {
            let (x, y) = (index % WIDTH, index / WIDTH);
            let level = if monochrome {
                luminance_sensor(x, y)
            } else {
                let color = usize::from(pattern[((y % period) * period + x % period) as usize]);
                sensor(x, y, [0, 1, 2, 1][color], WB[color])
            };
            (BLACK + level * (WHITE - BLACK)).round() as u16
        })
        .collect::<Vec<_>>();
    let raw = LoadedRaw {
        cfa_kind,
        raw_pixels: pixels.into(),
        scene_linear_raster: None,
        color_indices: CompactPixelMap::repeating(WIDTH, HEIGHT, period, period, pattern),
        wb_coeffs: if monochrome { [1.0; 4] } else { WB },
        black_levels: [BLACK; 4],
        black_levels_per_pixel: CompactPixelMap::repeating(WIDTH, HEIGHT, 1, 1, vec![BLACK]),
        white_levels: [WHITE; 4],
        ..raster
    };
    Input {
        raw,
        binned: false,
        color_space: OutputColorSpace::Srgb,
    }
}

/// The black and white levels of the synthetic mosaics.
const BLACK: f32 = 512.0;
const WHITE: f32 = 16383.0;

const XTRANS: [[u8; 6]; 6] = [
    [1, 1, 0, 1, 1, 2],
    [1, 1, 2, 1, 1, 0],
    [2, 0, 1, 0, 2, 1],
    [1, 1, 2, 1, 1, 0],
    [1, 1, 0, 1, 1, 2],
    [0, 2, 1, 2, 0, 1],
];

/// Scene-linear Rec.2020 at a pixel, in four bands from top to bottom: an
/// exposure ramp from -8 to +4 EV around mid grey, saturated and pale colour
/// patches, gratings that get finer to the right, and a hue sweep that fades
/// to black with bright specular spots.
fn scene(x: u32, y: u32) -> [f32; 3] {
    let u = (x as f32 + 0.5) / WIDTH as f32;
    let v = (y as f32 + 0.5) / HEIGHT as f32;
    let band = (v * 4.0) as u32;
    let local_v = v * 4.0 - band as f32;
    match band {
        0 => [0.18 * (12.0 * u - 8.0).exp2(); 3],
        1 => {
            let hue = (u * 12.0).floor() / 12.0;
            let saturation = if local_v < 0.5 { 0.9 } else { 0.35 };
            hue_color(hue, saturation, 0.25)
        }
        2 => {
            let frequency = 2.0 + 60.0 * u * u;
            let wave = (std::f32::consts::TAU * frequency * u).sin();
            let edge = if (x / 24 + y / 12).is_multiple_of(2) {
                1.0
            } else {
                0.6
            };
            let value = 0.18 * edge * (1.0 + 0.8 * wave);
            [value, value * 0.95, value * 0.85]
        }
        _ => {
            let spot = ((x % 72) as f32 - 36.0).hypot((y % 48) as f32 - 24.0) < 3.0;
            if spot {
                [6.0, 5.5, 4.0]
            } else {
                hue_color(u, 0.6, 0.4 * (1.0 - local_v))
            }
        }
    }
}

/// A colour of `hue` (0 to 1 around the wheel), `saturation` and luminance
/// near `level`.
fn hue_color(hue: f32, saturation: f32, level: f32) -> [f32; 3] {
    let channel = |offset: f32| {
        let angle = std::f32::consts::TAU * (hue - offset);
        level * (1.0 + saturation * angle.cos())
    };
    [channel(0.0), channel(1.0 / 3.0), channel(2.0 / 3.0)]
}

/// Deterministic noise in 0..1 for a pixel.
fn hash(x: u32, y: u32) -> f32 {
    let mut value = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
    value ^= value >> 15;
    value = value.wrapping_mul(0x2C1B_3C6D);
    value ^= value >> 12;
    (value & 0xFFFF) as f32 / 65535.0
}

fn render(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    program_prewarm: &Arc<GpuProgramPrewarm>,
    input: Input,
    edits: EditState,
    tile_spec: TileSpec,
    path: &Path,
) {
    // As the app renders an edit, with the cards that are switched off at rest.
    let edits = edits.into_applied();
    let color_space = input.color_space;
    let binned = input.binned;
    let raw = corrected_source(input.raw, &edits, path);
    let raw = if binned {
        build_proxy(
            &raw,
            ProxySpec {
                max_edge: WIDTH / 2,
            },
        )
    } else {
        raw
    };
    // As the app renders an edit's camera look; the cases name no LUT.
    let look = ResolvedLook::of_edit(None, edits.camera_match.look());
    let receiver = spawn_tiled_export(
        ExportFormat::Png,
        TiledExportJob {
            device: device.clone(),
            queue: queue.clone(),
            raw: Arc::new(raw),
            geometry: edits.geometry.sanitized(),
            exposure: edits.exposure,
            masks: Arc::unwrap_or_clone(edits.masks),
            remove: Arc::unwrap_or_clone(edits.remove),
            look,
            local_white_balance: edits.local_white_balance,
            files: ExportFiles::Single(ExportTarget::File(path.to_path_buf())),
            tile_spec,
            settings: ExportSettings {
                keep_metadata: false,
                bit_depth: ExportBitDepth::Sixteen,
                color_space,
                ..ExportSettings::default()
            },
            metadata: ExportMetadata::default(),
            cancellation: Arc::new(AtomicBool::new(false)),
            program_prewarm: Some(Arc::clone(program_prewarm)),
        },
    );
    loop {
        match receiver.recv() {
            Ok(ExportEvent::Finished(result)) => {
                result.unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                return;
            }
            Ok(_) => {}
            Err(_) => panic!("{}: the export stopped without finishing", path.display()),
        }
    }
}

/// The source the app prepares from `raw` before it renders `edits`
/// (`SourceCorrections`); `path` names the case in a panic.
fn corrected_source(raw: LoadedRaw, edits: &EditState, path: &Path) -> LoadedRaw {
    let corrections = SourceCorrections {
        hot_pixels: edits.exposure.removes_hot_pixels(),
        lens: edits.lens.requested_correction(&raw),
    };
    corrections
        .apply(&raw)
        .unwrap_or_else(|error| panic!("{}: lens correction: {error:#}", path.display()))
        .unwrap_or(raw)
}

/// Writes every mask of `edits` as the app's mask export does, mask `i` to
/// `targets[i]`, from the full-size source (a binned input is not binned).
fn export_masks(input: Input, edits: EditState, paths: &[PathBuf]) {
    let edits = edits.into_applied();
    let raw = corrected_source(input.raw, &edits, &paths[0]);
    let job = MaskPngJob {
        raw: Arc::new(raw),
        geometry: edits.geometry.sanitized(),
        layers: (0..edits.masks.masks.len()).collect(),
        masks: Arc::unwrap_or_clone(edits.masks),
    };
    let targets: Vec<_> = paths
        .iter()
        .map(|path| ExportTarget::File(path.clone()))
        .collect();
    export_mask_pngs(&job, &targets, &AtomicBool::new(false), &mut |_, _| {})
        .unwrap_or_else(|error| panic!("{}: {error:#}", paths[0].display()));
}

/// The largest change of a square's mean in any channel, in output units;
/// 1 when the sizes differ.
fn largest_block_difference(expected: &Rgb16Image, actual: &Rgb16Image) -> f32 {
    if expected.dimensions() != actual.dimensions() {
        return 1.0;
    }
    let (width, height) = actual.dimensions();
    let mut largest = 0.0_f32;
    for top in (0..height).step_by(BLOCK_EDGE as usize) {
        for left in (0..width).step_by(BLOCK_EDGE as usize) {
            let mut sums = [0.0_f64; 3];
            let mut count = 0.0;
            for y in top..(top + BLOCK_EDGE).min(height) {
                for x in left..(left + BLOCK_EDGE).min(width) {
                    let (Rgb(expected), Rgb(actual)) =
                        (expected.get_pixel(x, y), actual.get_pixel(x, y));
                    for (sum, channel) in sums.iter_mut().zip(0..3) {
                        *sum += f64::from(actual[channel]) - f64::from(expected[channel]);
                    }
                    count += 1.0;
                }
            }
            for sum in sums {
                largest = largest.max((sum.abs() / count / 65535.0) as f32);
            }
        }
    }
    largest
}

/// Each channel's difference, sixteen times brighter.
fn difference_image(expected: &Rgb16Image, actual: &Rgb16Image) -> RgbImage {
    RgbImage::from_fn(actual.width(), actual.height(), |x, y| {
        let (Rgb(expected), Rgb(actual)) = match expected.get_pixel_checked(x, y) {
            Some(expected) => (expected, actual.get_pixel(x, y)),
            None => return Rgb([255; 3]),
        };
        Rgb(std::array::from_fn(|channel| {
            let difference = f32::from(expected[channel].abs_diff(actual[channel])) / 65535.0;
            (difference * 16.0 * 255.0).min(255.0) as u8
        }))
    })
}
