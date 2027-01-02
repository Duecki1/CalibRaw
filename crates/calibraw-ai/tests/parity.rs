//! AI parity harness: every published model runs one fixed input from the
//! Demo photos through its public job API and is compared with a golden
//! output stored in `data/ai-parity/`. This is the "same output" proof for
//! restructuring AI code and changing how sessions are placed.
//!
//! Every test is `#[ignore]`d: it needs the Demo photos, the models and an
//! ONNX Runtime, and some cases need a wgpu adapter. Run all of them with
//!
//! ```sh
//! CALIBRAW_PARITY_PHOTOS=/path/to/Demo \
//!   cargo test --locked -p calibraw-ai --test parity -- --ignored --nocapture
//! ```
//!
//! Environment:
//!
//! - `CALIBRAW_PARITY_PHOTOS` (required): the Demo photo folder. Inputs are
//!   pinned by SHA-256, so a changed photo fails instead of silently moving
//!   the baseline.
//! - `CALIBRAW_PARITY_MODELS`: the model folder; defaults to the desktop model
//!   folder the app downloads into.
//! - `CALIBRAW_PARITY_DOWNLOAD=1`: download missing models into it.
//! - `CALIBRAW_PARITY_RUNTIME`: an ONNX Runtime library to load instead of
//!   the automatic runtime.
//! - `CALIBRAW_PARITY_GPU=1`: keep GPU acceleration on, to compare GPU
//!   sessions with the CPU goldens. Without it every session runs on the CPU.
//! - `CALIBRAW_PARITY_BLESS=1`: write the goldens and their SHA-256 pins from
//!   this run instead of comparing. CPU sessions only.
//!
//! Goldens are CPU outputs at the revision that blessed them, so CPU runs of
//! unchanged code report "bit-identical". The tolerances are for GPU
//! sessions and for float reordering in restructured code. Only Remove renders
//! on the GPU before inference, so its goldens are specific to the
//! adapter that blessed them.
//!
//! Golden formats: masks, sky, normals and alpha are 8-bit grayscale PNGs;
//! scene disparity and Bayer denoise output are 16-bit grayscale PNGs of
//! stored values and sensor codes; a scene camera is a text file of its
//! values; linear RGB is a 16-bit RGB PNG whose samples are IEEE float16 bit
//! patterns, so it round-trips exactly. `SHA256SUMS` pins every golden in
//! `sha256sum` format.

use calibraw_ai::models::denoise::{spawn_ai_denoise, AiDenoiseJob, AiDenoiseQuality};
use calibraw_ai::models::depth::{self, SceneDepthQuality};
use calibraw_ai::models::masks::{spawn_ai_mask, AiMaskModel, AiMaskResult, AiMaskWorkerRequest};
use calibraw_ai::models::object::{
    spawn_object_mask, ObjectInferenceCache, ObjectMaskEvent, ObjectMaskQuality, ObjectMaskRequest,
    ObjectMaskWorkerRequest, ObjectModels,
};
use calibraw_ai::models::people::{
    content_fingerprint, spawn_people_mask, PeopleAnalysis, PeopleAnalysisFile, PeopleMaskProgress,
    PeopleMaskRequest, PeopleMaskWorkerRequest, PeopleModels, PeopleSegmentation, PeopleSource,
    PeopleTarget,
};
use calibraw_ai::models::remove::{self, spawn_remove, RemoveRequest};
use calibraw_ai::models::sky::SkyMaskQuality;
use calibraw_ai::models::subject::{SubjectMaskQuality, SubjectModelPrecision};
use calibraw_ai::pipeline::{
    crop_raw, load_raw_embedded_thumbnail, load_raw_file, CfaKind, ExposureParams, LoadedRaw,
    MaskImage, ObjectStroke, PersonPart, RemoveBrushPoint, RemoveBrushStroke, RemoveEditState,
    RemoveSelection, SceneCamera, SceneDepth,
};
use calibraw_ai::{
    AiConfigChange, AiDownloads, AiJobEvent, AiSessionStatus, CpuReason, ModelFiles, Placement,
    RuntimeSource, Sha256,
};
use calibraw_gpu::wgpu;
use calibraw_gpu::{
    request_headless_device, HeadlessAdapter, HeadlessDevice, HeadlessDeviceRequest,
};
use half::f16;
use image::{imageops::FilterType, GrayImage, ImageBuffer, Luma, Rgb, RgbaImage};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const GOLDEN_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/ai-parity");
const PINS: &str = "SHA256SUMS";

/// A Demo photo, relative to `CALIBRAW_PARITY_PHOTOS`.
struct Photo {
    path: &'static str,
    sha256: &'static str,
}

/// A ship below a cliff under an overcast sky: subject, sky, depth and object
/// prompts all have a clear target.
const SCENE_PHOTO: Photo = Photo {
    path: "Demo3.5/DSC01000.jpg",
    sha256: "a46fff617da3b759054b9821fec1c524171f218aa040cb92faa6b0976f8cb394",
};
/// A singer with long two-toned hair, bare arms and a patterned dress, a
/// hand and microphone before her face: face, hair, clothes and skin all
/// have a clear target. A Panasonic RAW in the `TestFiles` folder beside the
/// Demo photos.
const PEOPLE_PHOTO: Photo = Photo {
    path: "../TestFiles/hair/1094425.RW2",
    sha256: "0bd06d1597fd467718629244fc561bed8ae56ea38ac65c1c7d079682c4459a44",
};
/// A lake that mirrors the sky, below hills: High's first look takes parts of
/// it for sky. A Fujifilm RAW in the `TestFiles` folder.
const LAKE_PHOTO: Photo = Photo {
    path: "../TestFiles/5083704748.raf",
    sha256: "cfc70904f37f2a60d5cc39246a09dd218f0d2d7c2e1cbdf8942fd72ba2f32e7a",
};
const BAYER_RAW: Photo = Photo {
    path: "Demo1/DSC00950.arw",
    sha256: "91762691cba4b6653848eef8deebf30d956bab9b7c44192272fc008ba9e4b5e4",
};
const XTRANS_RAW: Photo = Photo {
    path: "Demo1/DSCF3284.raf",
    sha256: "0fc9d989f900fea0a5ac658f812da7bbd12d4ba70a7206380177b5496bfb1252",
};

/// Long edge of the mask input, about the size of the editor preview the
/// app passes to mask jobs.
const SCENE_EDGE: u32 = 1024;
/// Edge of the RAW crops. A multiple of 6, so crops keep the X-Trans phase,
/// and large enough to cross both tile boundaries.
const DENOISE_CROP_EDGE: u32 = 504;
const REMOVE_CROP_EDGE: u32 = 768;

// ---------------------------------------------------------------------------
// Cases

#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the BiRefNet 768 model and ONNX Runtime"]
fn subject_low_float32() {
    subject_case(
        "subject-low-fp32",
        SubjectMaskQuality::Low,
        SubjectModelPrecision::Float32,
    );
}

#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the BiRefNet 768 float16 model and ONNX Runtime"]
fn subject_low_float16() {
    subject_case(
        "subject-low-fp16",
        SubjectMaskQuality::Low,
        SubjectModelPrecision::Float16,
    );
}

#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the BiRefNet model and ONNX Runtime"]
fn subject_medium_float32() {
    subject_case(
        "subject-medium-fp32",
        SubjectMaskQuality::Medium,
        SubjectModelPrecision::Float32,
    );
}

#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the BiRefNet float16 model and ONNX Runtime"]
fn subject_medium_float16() {
    subject_case(
        "subject-medium-fp16",
        SubjectMaskQuality::Medium,
        SubjectModelPrecision::Float16,
    );
}

/// Medium's model plus the cropped refinement pass, which only High runs.
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the BiRefNet model and ONNX Runtime"]
fn subject_high_float32() {
    subject_case(
        "subject-high-fp32",
        SubjectMaskQuality::High,
        SubjectModelPrecision::Float32,
    );
}

#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the SkySeg model and ONNX Runtime"]
fn sky() {
    let harness = Harness::lock();
    let output = harness.sky_job(harness.scene(), SkyMaskQuality::Low, None);
    harness.check("sky", Tolerance::MaskIou(0.995), &output);
}

/// DA3Metric-Large's sky at its largest input, then the same mask from scene
/// depth the photo already has at that size.
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the depth model and ONNX Runtime"]
fn sky_high() {
    let harness = Harness::lock();
    sky_high_case(&harness, "sky-high", harness.scene());
    let coarse = harness.scene_depth(harness.scene(), SceneDepthQuality::Low);
    assert!(
        SkyMaskQuality::High.sky_of(&coarse).is_none(),
        "Low depth is too coarse"
    );
}

/// The same with false sky in a lake, which the second look removes.
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the depth model and ONNX Runtime"]
fn sky_high_lake() {
    let harness = Harness::lock();
    let lake = harness.raw_preview(&LAKE_PHOTO);
    sky_high_case(&harness, "sky-high-lake", &lake);
}

fn sky_high_case(harness: &Harness, name: &str, scene: &RgbaImage) {
    let quality = SkyMaskQuality::High;
    let output = harness.sky_job(scene, quality, None);
    harness.check(name, Tolerance::MaskIou(0.995), &output);

    let depth = harness.scene_depth(scene, SceneDepthQuality::High);
    let sky = quality.sky_of(&depth).expect("High depth holds High's sky");
    let reused = harness.sky_job(scene, quality, Some(sky.clone()));
    harness.check(name, Tolerance::MaskIou(0.995), &reused);
}

/// DA3Metric-Large at Low quality (504 px): disparity, sky, octahedral normals
/// and exact metric camera.
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the depth model and ONNX Runtime"]
fn depth_low() {
    depth_case("depth-low", SceneDepthQuality::Low);
}

/// DA3Metric-Large at Medium quality (756 px).
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the depth model and ONNX Runtime"]
fn depth_medium() {
    depth_case("depth-medium", SceneDepthQuality::Medium);
}

/// DA3Metric-Large at High quality (1008 px).
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the depth model and ONNX Runtime"]
fn depth_high() {
    depth_case("depth-high", SceneDepthQuality::High);
}

fn depth_case(name: &str, quality: SceneDepthQuality) {
    let harness = Harness::lock();
    let output = harness.depth_job(quality);
    harness.check(
        name,
        Tolerance::SceneDepth {
            // One 8-bit level of mean and 24 of maximum.
            disparity: (257.0, 24 * 257),
            levels: (1.0, 24),
            camera: 0.02,
        },
        &output,
    );
}

/// SAM 2.1 encoder and decoder: one positive stroke along the ship's hull,
/// then a background stroke on the water, which reuses the encoder output
/// and runs the decoder only.
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the SAM 2.1 models and ONNX Runtime"]
fn object() {
    let harness = Harness::lock();
    let hull = ObjectStroke {
        points: line([0.50, 0.905], [0.84, 0.905], 12),
        positive: true,
        brush_size: 0.015,
    };
    let (output, cache) = harness.object_job(ObjectMaskQuality::Low, vec![hull.clone()], 0.0, None);
    harness.check("object", Tolerance::MaskIou(0.98), &output);

    let (refined, _) = harness.object_job(
        ObjectMaskQuality::Low,
        vec![hull.clone()],
        0.55,
        Some(cache.clone()),
    );
    harness.check("object-refined", Tolerance::MaskIou(0.98), &refined);

    let water = ObjectStroke {
        points: line([0.30, 0.97], [0.45, 0.97], 6),
        positive: false,
        brush_size: 0.015,
    };
    let (output, _) =
        harness.object_job(ObjectMaskQuality::Low, vec![hull, water], 0.0, Some(cache));
    harness.check("object-decoder-only", Tolerance::MaskIou(0.98), &output);
}

/// HQ-SAM 2, and HQ-SAM 2 with CascadePSP's edge refinement, on the painted
/// hull.
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the HQ-SAM 2 and CascadePSP models and ONNX Runtime"]
fn object_quality() {
    let harness = Harness::lock();
    for (quality, name) in [
        (ObjectMaskQuality::Medium, "object-medium"),
        (ObjectMaskQuality::High, "object-high"),
    ] {
        let (output, _) = harness.object_job(quality, vec![painted_hull()], 0.0, None);
        harness.check(name, Tolerance::MaskIou(0.98), &output);
    }
}

/// A cancelled object job ends soon, whether it is loading a model, in the
/// middle of a run or between runs, and leaves the sessions as they were: the
/// next job's mask is the golden one.
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the HQ-SAM 2 and CascadePSP models and ONNX Runtime"]
fn object_cancelled() {
    /// Above the longest step that cannot be stopped: one graph node, or the
    /// optimization of a model's graph while it loads.
    const LONGEST_WAIT: Duration = Duration::from_secs(3);
    let harness = Harness::lock();
    for after in [0, 200, 1_000, 2_500, 5_000, 8_000].map(Duration::from_millis) {
        let cancellation = Arc::new(AtomicBool::new(false));
        let events = harness.object_events(
            ObjectMaskQuality::High,
            vec![painted_hull()],
            0.0,
            None,
            &cancellation,
        );
        while !matches!(events.recv(), Ok(AiJobEvent::Progress(_))) {}
        if let Ok(AiJobEvent::Finished(_)) = events.recv_timeout(after) {
            eprintln!("object-cancelled: the job ended within {after:.1?}");
            break;
        }
        cancellation.store(true, Ordering::Release);
        let cancelled = Instant::now();
        let result = events.iter().find_map(|event| match event {
            AiJobEvent::Finished(result) => Some(result),
            _ => None,
        });
        let waited = cancelled.elapsed();
        eprintln!("object-cancelled: ended {waited:.2?} after a cancel at {after:.1?}");
        match result {
            Some(Err(error)) => assert!(error.contains("cancelled"), "{error}"),
            Some(Ok(_)) => panic!("a cancelled job returned a mask"),
            None => panic!("a job ended without its result"),
        }
        assert!(
            waited < LONGEST_WAIT,
            "a cancelled job ran on for {waited:.1?}"
        );
    }
    let (output, _) = harness.object_job(ObjectMaskQuality::High, vec![painted_hull()], 0.0, None);
    harness.check("object-high", Tolerance::MaskIou(0.98), &output);
}

/// RF-DETR-Seg and Sapiens2: the face and hair of the most prominent person,
/// from a job that finds and segments everyone and keeps the analysis beside
/// the photo; then their clothes and skin from the analysis read back, which
/// runs no model; then the entire person at high quality from it, which runs
/// only BiRefNet; then the entire person as a device without Sapiens2 makes
/// it, from a job that runs RF-DETR-Seg and BiRefNet.
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the RF-DETR-Seg, Sapiens2 and BiRefNet models and ONNX Runtime"]
fn people() {
    let harness = Harness::lock();
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("parity.calibraw-people");
    let photo = harness.photo(&PEOPLE_PHOTO);
    let raw = Arc::new(
        load_raw_file(&photo).unwrap_or_else(|error| panic!("load {}: {error:#}", photo.display())),
    );
    let remove = Arc::new(RemoveEditState::default());
    let (output, anchors, ran_models) = harness.people_job(
        Vec::new(),
        &[PersonPart::FaceNeck, PersonPart::Hair],
        PeopleSegmentation::BodyParts,
        None,
        Some(PeopleAnalysisFile {
            path: path.clone(),
            raw: Arc::clone(&raw),
            remove: Arc::clone(&remove),
        }),
    );
    assert!(
        ran_models,
        "a first people job finds and segments the person"
    );
    harness.check("people-face-hair", Tolerance::MaskIou(0.98), &output);

    let content = content_fingerprint(&raw, &remove).expect("fingerprint the people photo");
    let analysis = PeopleAnalysis::load(&path, content)
        .expect("read the kept people analysis")
        .expect("the kept analysis is of the people photo");
    let (output, _, ran_models) = harness.people_job(
        anchors.clone(),
        &[PersonPart::Clothes, PersonPart::BodySkin],
        PeopleSegmentation::BodyParts,
        Some(analysis.clone()),
        None,
    );
    assert!(
        !ran_models,
        "an analysed person's other parts need no model"
    );
    harness.check("people-clothes-skin", Tolerance::MaskIou(0.98), &output);

    let (output, _, ran_models) = harness.people_job(
        anchors.clone(),
        &[PersonPart::EntirePerson],
        PeopleSegmentation::OutlinedBodyParts,
        Some(analysis),
        None,
    );
    assert!(ran_models, "a high-quality mask runs BiRefNet");
    harness.check("people-entire-high", Tolerance::MaskIou(0.98), &output);

    let (output, _, ran_models) = harness.people_job(
        anchors,
        &[PersonPart::EntirePerson],
        PeopleSegmentation::Outline,
        None,
        None,
    );
    assert!(ran_models, "an outline runs RF-DETR-Seg and BiRefNet");
    harness.check("people-entire-outline", Tolerance::MaskIou(0.98), &output);
}

/// Each model through the Remove job: a short stroke on a RAW crop. Scene
/// rendering runs on the GPU in every mode.
#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the Remove models, ONNX Runtime and a wgpu adapter"]
fn remove() {
    let harness = Harness::lock();
    let raw = Arc::new(harness.centre_crop(&BAYER_RAW, CfaKind::Bayer, REMOVE_CROP_EDGE));
    let gpu = harness.gpu_device();
    let centre = REMOVE_CROP_EDGE as f32 / 2.0;
    let brush = RemoveBrushStroke {
        points: line([centre - 60.0, centre], [centre + 60.0, centre + 20.0], 9)
            .into_iter()
            .map(|[x, y]| RemoveBrushPoint { x, y, radius: 18.0 })
            .collect(),
        dilation_radius: 0,
    };
    for (quality, name) in [
        (remove::RemoveQuality::BigLama, "remove"),
        (remove::RemoveQuality::Flux512, "remove-flux-512"),
        (remove::RemoveQuality::Flux1024, "remove-flux-1024"),
    ] {
        let events = spawn_remove(RemoveRequest {
            device: gpu.device.clone(),
            queue: gpu.queue.clone(),
            raw: Arc::clone(&raw),
            exposure: ExposureParams::default(),
            existing: RemoveEditState::default(),
            selection: RemoveSelection::Brush(brush.clone()),
            opacity: 1.0,
            model_root: harness.models.clone(),
            quality,
            downloads: harness.downloads(),
            program_prewarm: None,
            cancellation: Arc::new(AtomicBool::new(false)),
        });
        let stroke = finish(events, |event| match event {
            AiJobEvent::Finished(result) => Some(result),
            _ => None,
        });
        let [patch] = stroke.patches.as_slice() else {
            panic!(
                "the parity stroke must plan one Remove pass, found {}",
                stroke.patches.len()
            );
        };
        let bounds = patch.bounds;
        let output = Output::Inpaint {
            origin: [bounds.x, bounds.y],
            rgb: LinearRgb {
                width: bounds.width,
                height: bounds.height,
                bits: patch.rgb_scene16f.to_vec(),
            },
            alpha: Plane {
                width: bounds.width,
                height: bounds.height,
                values: patch.alpha.to_vec(),
            },
        };
        harness.check(name, Tolerance::Psnr(40.0), &output);
    }
}

#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the Greycard models and ONNX Runtime"]
fn denoise_bayer() {
    let harness = Harness::lock();
    let raw = harness.centre_crop(&BAYER_RAW, CfaKind::Bayer, DENOISE_CROP_EDGE);
    let raw = Arc::new(raw);
    for (quality, name) in [
        (AiDenoiseQuality::GreycardFast, "denoise-bayer"),
        (AiDenoiseQuality::GreycardBest, "denoise-best-bayer"),
    ] {
        let output = harness.denoise_job(Arc::clone(&raw), quality);
        harness.check(
            name,
            Tolerance::Codes {
                mean: 2.0,
                max: 256,
            },
            &output,
        );
    }
}

#[test]
#[ignore = "needs CALIBRAW_PARITY_PHOTOS, the Greycard models and ONNX Runtime"]
fn denoise_xtrans() {
    let harness = Harness::lock();
    let raw = harness.centre_crop(&XTRANS_RAW, CfaKind::XTrans, DENOISE_CROP_EDGE);
    let raw = Arc::new(raw);
    for (quality, name) in [
        (AiDenoiseQuality::GreycardFast, "denoise-xtrans"),
        (AiDenoiseQuality::GreycardBest, "denoise-best-xtrans"),
    ] {
        let output = harness.denoise_job(Arc::clone(&raw), quality);
        harness.check(
            name,
            Tolerance::Linear {
                mean: 2e-4,
                max: 2e-2,
            },
            &output,
        );
    }
}

fn subject_case(name: &str, quality: SubjectMaskQuality, precision: SubjectModelPrecision) {
    let harness = Harness::lock();
    let model_path = harness.models.join(quality.model(precision).cache_filename);
    let output = harness.mask_job(AiMaskModel::Subject, model_path, (quality, precision));
    // Float32 stays at 0.995 (WebGPU achieves 1.00000); float16 on thin 1-px
    // rigging without guided-filter blur has ~0.065/255 mean CPU-vs-GPU drift.
    let min_iou = match precision {
        SubjectModelPrecision::Float32 => 0.995,
        SubjectModelPrecision::Float16 => 0.985,
    };
    harness.check(name, Tolerance::MaskIou(min_iou), &output);
}

// ---------------------------------------------------------------------------
// Harness

/// Settings from the environment. Holding a `Harness` serializes the cases:
/// sessions are large, and acceleration is a process-wide setting.
struct Harness {
    _serial: MutexGuard<'static, ()>,
    photos: PathBuf,
    models: PathBuf,
    download: bool,
    gpu: bool,
    bless: bool,
}

fn run_mask_job(request: AiMaskWorkerRequest) -> AiMaskResult {
    let events = spawn_ai_mask(request, Arc::new(AtomicBool::new(false)));
    finish(events, |event| match event {
        AiJobEvent::Finished(result) => Some(result),
        _ => None,
    })
}

impl Harness {
    fn lock() -> Self {
        static SERIAL: Mutex<()> = Mutex::new(());
        // A failed case poisons the lock; the next case is still valid.
        let serial = SERIAL
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let photos = PathBuf::from(
            std::env::var_os("CALIBRAW_PARITY_PHOTOS")
                .expect("set CALIBRAW_PARITY_PHOTOS to the Demo photo folder"),
        );
        let models = std::env::var_os("CALIBRAW_PARITY_MODELS")
            .map_or_else(calibraw_ai::desktop_model_root, PathBuf::from);
        let runtime =
            std::env::var_os("CALIBRAW_PARITY_RUNTIME").map_or(RuntimeSource::Automatic, |path| {
                let path = PathBuf::from(path);
                let sha256 = Sha256::of_file(&path)
                    .unwrap_or_else(|error| panic!("hash {}: {error:#}", path.display()));
                RuntimeSource::Manual { path, sha256 }
            });
        let flag = |name: &str| std::env::var_os(name).is_some_and(|value| value == "1");
        let gpu = flag("CALIBRAW_PARITY_GPU");
        let bless = flag("CALIBRAW_PARITY_BLESS");
        assert!(
            !(gpu && bless),
            "goldens come from CPU sessions; unset CALIBRAW_PARITY_GPU to bless"
        );
        calibraw_ai::update(AiConfigChange::Runtime(runtime));
        calibraw_ai::update(AiConfigChange::Acceleration(gpu));
        Self {
            _serial: serial,
            photos,
            models,
            download: flag("CALIBRAW_PARITY_DOWNLOAD"),
            gpu,
            bless,
        }
    }

    /// `CALIBRAW_PARITY_DOWNLOAD=1` downloads the models and the automatic
    /// ONNX Runtime; otherwise both must be installed.
    fn downloads(&self) -> AiDownloads {
        AiDownloads {
            models: if self.download {
                ModelFiles::Download
            } else {
                ModelFiles::Installed
            },
            runtime: self.download,
        }
    }

    fn photo(&self, photo: &Photo) -> PathBuf {
        let path = self.photos.join(photo.path);
        let sha256 = Sha256::of_file(&path)
            .unwrap_or_else(|error| panic!("hash {}: {error:#}", path.display()));
        assert_eq!(
            sha256.as_str(),
            photo.sha256,
            "{} changed; the parity inputs are pinned",
            path.display()
        );
        path
    }

    /// `SCENE_PHOTO` scaled to `SCENE_EDGE`, decoded once per process.
    fn scene(&self) -> &'static RgbaImage {
        static SCENE: OnceLock<RgbaImage> = OnceLock::new();
        SCENE.get_or_init(|| self.scaled(&SCENE_PHOTO))
    }

    /// `PEOPLE_PHOTO`'s preview, decoded once per process.
    fn people_scene(&self) -> &'static RgbaImage {
        static PEOPLE: OnceLock<RgbaImage> = OnceLock::new();
        PEOPLE.get_or_init(|| self.raw_preview(&PEOPLE_PHOTO))
    }

    /// A RAW's embedded preview at up to `SCENE_EDGE`, which the CPU decodes
    /// the same way on every machine, unlike a GPU render.
    fn raw_preview(&self, photo: &Photo) -> RgbaImage {
        let path = self.photo(photo);
        let preview = load_raw_embedded_thumbnail(&path, SCENE_EDGE)
            .unwrap_or_else(|error| panic!("preview of {}: {error:#}", path.display()));
        RgbaImage::from_raw(preview.width, preview.height, preview.rgba)
            .expect("a preview holds width x height RGBA pixels")
    }

    fn scaled(&self, photo: &Photo) -> RgbaImage {
        let path = self.photo(photo);
        let image = image::open(&path)
            .unwrap_or_else(|error| panic!("decode {}: {error}", path.display()))
            .into_rgba8();
        let scale = SCENE_EDGE as f32 / image.width().max(image.height()) as f32;
        let width = (image.width() as f32 * scale).round() as u32;
        let height = (image.height() as f32 * scale).round() as u32;
        image::imageops::resize(&image, width, height, FilterType::Triangle)
    }

    /// A centred square crop of a RAW, with offsets on a 6-pixel grid so
    /// Bayer and X-Trans phases match the full frame.
    fn centre_crop(&self, photo: &Photo, cfa: CfaKind, edge: u32) -> LoadedRaw {
        let path = self.photo(photo);
        let raw = load_raw_file(&path)
            .unwrap_or_else(|error| panic!("load {}: {error:#}", path.display()));
        assert_eq!(raw.cfa_kind, cfa, "{} has an unexpected CFA", photo.path);
        assert!(raw.width >= edge && raw.height >= edge);
        let x = (raw.width - edge) / 2 / 6 * 6;
        let y = (raw.height - edge) / 2 / 6 * 6;
        crop_raw(&raw, x, y, edge, edge)
    }

    fn gpu_device(&self) -> HeadlessDevice {
        let device = request_headless_device(&HeadlessDeviceRequest {
            label: "AI parity",
            adapter: HeadlessAdapter::PreferredOrSoftware(wgpu::PowerPreference::HighPerformance),
            texture_dimension: 8192,
        })
        .unwrap_or_else(|error| panic!("{error}"));
        eprintln!("wgpu adapter: {}", device.adapter_info.name);
        device
    }

    fn mask_job(
        &self,
        model: AiMaskModel,
        model_path: PathBuf,
        (subject_quality, subject_precision): (SubjectMaskQuality, SubjectModelPrecision),
    ) -> Output {
        self.probability(AiMaskWorkerRequest {
            subject_quality,
            subject_precision,
            ..self.mask_request(self.scene(), model, model_path)
        })
    }

    /// The sky job at `quality`, or from `known_sky`.
    fn sky_job(
        &self,
        scene: &RgbaImage,
        sky_quality: SkyMaskQuality,
        known_sky: Option<MaskImage>,
    ) -> Output {
        let model_path = self.models.join(sky_quality.model().cache_filename);
        self.probability(AiMaskWorkerRequest {
            sky_quality,
            known_sky,
            ..self.mask_request(scene, AiMaskModel::Sky, model_path)
        })
    }

    fn probability(&self, request: AiMaskWorkerRequest) -> Output {
        let model = request.model;
        let (AiMaskResult::Probability(mask) | AiMaskResult::Sky { mask, .. }) =
            run_mask_job(request)
        else {
            panic!("a {} job returns a probability mask", model.noun());
        };
        Output::Mask(plane(&mask))
    }

    /// The depth job at `quality`, without EXIF focal length.
    fn depth_job(&self, quality: SceneDepthQuality) -> Output {
        Output::scene_depth(&self.scene_depth(self.scene(), quality))
    }

    fn scene_depth(&self, scene: &RgbaImage, scene_depth_quality: SceneDepthQuality) -> SceneDepth {
        let model_path = self.models.join(depth::MODEL.cache_filename);
        let AiMaskResult::SceneDepth(depth) = run_mask_job(AiMaskWorkerRequest {
            scene_depth_quality,
            ..self.mask_request(scene, AiMaskModel::Depth, model_path)
        }) else {
            panic!("the depth job returns scene depth");
        };
        depth
    }

    /// A `model` job on `scene` at every default quality.
    fn mask_request(
        &self,
        scene: &RgbaImage,
        model: AiMaskModel,
        model_path: PathBuf,
    ) -> AiMaskWorkerRequest {
        AiMaskWorkerRequest {
            model,
            subject_quality: Default::default(),
            subject_precision: Default::default(),
            sky_quality: Default::default(),
            known_sky: None,
            scene_depth_quality: Default::default(),
            focal_length_35mm: None,
            model_path,
            downloads: self.downloads(),
            width: scene.width(),
            height: scene.height(),
            rgba: scene.as_raw().clone(),
        }
    }

    fn object_events(
        &self,
        quality: ObjectMaskQuality,
        strokes: Vec<ObjectStroke>,
        edge_refine: f32,
        cache: Option<ObjectInferenceCache>,
        cancellation: &Arc<AtomicBool>,
    ) -> mpsc::Receiver<ObjectMaskEvent> {
        let scene = self.scene();
        spawn_object_mask(ObjectMaskWorkerRequest {
            models: ObjectModels::new(quality, &self.models),
            downloads: self.downloads(),
            inference: ObjectMaskRequest {
                source_width: scene.width(),
                source_height: scene.height(),
                source_rgba: scene.as_raw().clone(),
                brush_size: strokes[0].brush_size,
                strokes,
                edge_refine,
                cache,
            },
            cancellation: Arc::clone(cancellation),
        })
    }

    fn object_job(
        &self,
        quality: ObjectMaskQuality,
        strokes: Vec<ObjectStroke>,
        edge_refine: f32,
        cache: Option<ObjectInferenceCache>,
    ) -> (Output, ObjectInferenceCache) {
        let cancellation = Arc::new(AtomicBool::new(false));
        let events = self.object_events(quality, strokes, edge_refine, cache, &cancellation);
        let result = finish(events, |event| match event {
            AiJobEvent::Finished(result) => Some(result),
            _ => None,
        });
        let output = Output::Mask(Plane {
            width: result.width,
            height: result.height,
            values: result.mask,
        });
        (output, result.cache)
    }

    /// One people mask of `parts`, the anchors of the people it selected, and
    /// whether the job ran a model.
    fn people_job(
        &self,
        anchors: Vec<[f32; 2]>,
        parts: &[PersonPart],
        segmentation: PeopleSegmentation,
        analysis: Option<PeopleAnalysis>,
        keep: Option<PeopleAnalysisFile>,
    ) -> (Output, Vec<[f32; 2]>, bool) {
        let scene = self.people_scene();
        let models = PeopleModels::new(segmentation, &self.models, SubjectModelPrecision::Float32);
        let events = spawn_people_mask(PeopleMaskWorkerRequest {
            models,
            downloads: self.downloads(),
            request: PeopleMaskRequest {
                source: PeopleSource {
                    width: scene.width(),
                    height: scene.height(),
                    rgba: Arc::from(scene.as_raw().as_slice()),
                },
                analysis,
                targets: vec![PeopleTarget {
                    anchors,
                    parts: parts.iter().copied().collect::<BTreeSet<_>>(),
                }],
                keep,
            },
            cancellation: Arc::new(AtomicBool::new(false)),
        });
        let mut ran_models = false;
        let mut masks = None;
        finish(events, |event| match event {
            AiJobEvent::Progress(PeopleMaskProgress::Masks(sent)) => {
                masks = Some(sent);
                None
            }
            AiJobEvent::Progress(PeopleMaskProgress::NotKept(error)) => {
                panic!("the people analysis was not kept: {error}")
            }
            AiJobEvent::Progress(_) => {
                ran_models = true;
                None
            }
            AiJobEvent::Finished(result) => Some(result),
            AiJobEvent::DownloadProgress(_) => None,
        });
        let masks = masks.expect("the job sends its masks");
        let [Some(mask)] = <[_; 1]>::try_from(masks).expect("one mask per target") else {
            panic!("the people photo has a person");
        };
        let anchors = mask.anchors;
        let output = Output::Mask(Plane {
            width: mask.width,
            height: mask.height,
            values: mask.mask,
        });
        (output, anchors, ran_models)
    }

    fn denoise_job(&self, raw: Arc<LoadedRaw>, quality: AiDenoiseQuality) -> Output {
        let (width, height) = (raw.width, raw.height);
        let events = spawn_ai_denoise(
            self.models.clone(),
            raw,
            AiDenoiseJob::Infer {
                quality,
                save_to: None,
                downloads: self.downloads(),
            },
            Arc::new(AtomicBool::new(false)),
        );
        let image = finish(events, |event| match event {
            AiJobEvent::Finished(result) => Some(result),
            _ => None,
        });
        assert_eq!((image.width, image.height), (width, height));
        // The Bayer model returns denoised sensor codes, the X-Trans model
        // camera RGB.
        match (image.bayer_cfa(), image.camera_rgb16f()) {
            (Some(codes), _) => Output::Cfa(Codes {
                width,
                height,
                values: codes.to_vec(),
            }),
            (None, Some(rgb)) => Output::Linear(LinearRgb {
                width,
                height,
                bits: rgb.to_vec(),
            }),
            (None, None) => panic!("AI denoise returned no pixels"),
        }
    }

    /// Compares `output` with the golden `name`, or writes it when blessing.
    fn check(&self, name: &str, tolerance: Tolerance, output: &Output) {
        // Statuses accumulate per model name over the process.
        let statuses = calibraw_ai::ai_session_statuses();
        let sessions = statuses
            .iter()
            .map(|status| format!("{} on {}", status.model_name, status.label()))
            .collect::<Vec<_>>();
        eprintln!("{name}: sessions so far: {}", sessions.join(", "));
        let directory = Path::new(GOLDEN_DIR);
        let files = output.files(name);
        if self.bless {
            fs::create_dir_all(directory).expect("create data/ai-parity");
            let mut pins = read_pins(directory);
            for (file, bytes) in &files {
                let path = directory.join(file);
                fs::write(&path, bytes).unwrap_or_else(|error| panic!("write {file}: {error}"));
                pins.insert(
                    file.clone(),
                    Sha256::of_file(&path).expect("hash golden").to_string(),
                );
            }
            write_pins(directory, &pins);
            eprintln!("{name}: blessed {} files", files.len());
            return;
        }
        let pins = read_pins(directory);
        let mut golden = BTreeMap::new();
        for (file, _) in &files {
            let path = directory.join(file);
            let expected = pins.get(file).unwrap_or_else(|| {
                panic!("no golden {file}; bless with CALIBRAW_PARITY_BLESS=1 on the CPU")
            });
            let actual = Sha256::of_file(&path)
                .unwrap_or_else(|error| panic!("hash golden {file}: {error:#}"));
            assert_eq!(
                actual.as_str(),
                expected,
                "golden {file} does not match {PINS}"
            );
            golden.insert(file.clone(), fs::read(&path).expect("read golden"));
        }
        let golden = Output::decode(output, name, &golden);
        match compare(tolerance, &golden, output) {
            Ok(report) => eprintln!("{name}: {report}"),
            Err(report) => panic!("{name}: {report}"),
        }
        let on_cpu = |status: &AiSessionStatus| matches!(status.placement, Placement::Cpu { reason } if reason != CpuReason::CpuOnly);
        if self.gpu && statuses.iter().any(on_cpu) {
            eprintln!("{name}: warning: a session ran on the CPU");
        }
    }
}

/// Drains `events` until the job finishes and returns its result.
fn finish<E, T>(
    events: mpsc::Receiver<E>,
    mut finished: impl FnMut(E) -> Option<Result<T, String>>,
) -> T {
    for event in events {
        if let Some(result) = finished(event) {
            return result.unwrap_or_else(|error| panic!("AI job failed: {error}"));
        }
    }
    panic!("AI job ended without a result");
}

/// The ship's hull in the scene photo, painted over in two passes, as the
/// Object tool is used.
fn painted_hull() -> ObjectStroke {
    let mut points = line([0.48, 0.89], [0.87, 0.89], 24);
    points.extend(line([0.87, 0.91], [0.48, 0.91], 24));
    ObjectStroke {
        points,
        positive: true,
        brush_size: 0.012,
    }
}

/// `count` evenly spaced points from `from` to `to`.
fn line(from: [f32; 2], to: [f32; 2], count: usize) -> Vec<[f32; 2]> {
    (0..count)
        .map(|index| {
            let t = index as f32 / (count - 1) as f32;
            [
                from[0] + (to[0] - from[0]) * t,
                from[1] + (to[1] - from[1]) * t,
            ]
        })
        .collect()
}

fn read_pins(directory: &Path) -> BTreeMap<String, String> {
    let Ok(text) = fs::read_to_string(directory.join(PINS)) else {
        return BTreeMap::new();
    };
    text.lines()
        .filter_map(|line| line.split_once("  "))
        .map(|(sha256, file)| (file.to_owned(), sha256.to_owned()))
        .collect()
}

fn write_pins(directory: &Path, pins: &BTreeMap<String, String>) {
    let mut text = String::new();
    for (file, sha256) in pins {
        let _ = writeln!(text, "{sha256}  {file}");
    }
    fs::write(directory.join(PINS), text).expect("write SHA256SUMS");
}

// ---------------------------------------------------------------------------
// Outputs and metrics

struct Plane {
    width: u32,
    height: u32,
    values: Vec<u8>,
}

/// One RAW sensor code per pixel, as stored by the Bayer denoiser.
struct Codes {
    width: u32,
    height: u32,
    values: Vec<u16>,
}

/// Linear RGB (scene or camera) as float16 bit patterns, interleaved.
struct LinearRgb {
    width: u32,
    height: u32,
    bits: Vec<u16>,
}

impl LinearRgb {
    fn values(&self) -> impl Iterator<Item = f32> + '_ {
        self.bits.iter().map(|bits| f16::from_bits(*bits).to_f32())
    }
}

enum Output {
    /// Probability mask, 0–255.
    Mask(Plane),
    /// A depth result: stored disparity, sky probability, the x and y of the
    /// normals (`SceneNormals`), and the camera.
    SceneDepth {
        disparity: Codes,
        sky: Plane,
        normal_x: Plane,
        normal_y: Plane,
        camera: SceneCamera,
    },
    Cfa(Codes),
    Linear(LinearRgb),
    /// One Remove patch at `origin` in the crop.
    Inpaint {
        origin: [u32; 2],
        rgb: LinearRgb,
        alpha: Plane,
    },
}

impl Output {
    fn scene_depth(depth: &SceneDepth) -> Self {
        let disparity = depth.disparity();
        Self::SceneDepth {
            disparity: Codes {
                width: disparity.width(),
                height: disparity.height(),
                values: disparity.values().to_vec(),
            },
            sky: plane(depth.sky()),
            normal_x: plane(depth.normals().x()),
            normal_y: plane(depth.normals().y()),
            camera: *depth.camera(),
        }
    }

    /// Golden file names and contents.
    fn files(&self, name: &str) -> Vec<(String, Vec<u8>)> {
        match self {
            Self::Mask(plane) => vec![(format!("{name}.png"), png_l8(plane))],
            Self::SceneDepth {
                disparity,
                sky,
                normal_x,
                normal_y,
                camera,
            } => vec![
                (format!("{name}.png"), png_l16(disparity)),
                (format!("{name}-sky.png"), png_l8(sky)),
                (format!("{name}-normal-x.png"), png_l8(normal_x)),
                (format!("{name}-normal-y.png"), png_l8(normal_y)),
                (
                    format!("{name}-camera.txt"),
                    format!(
                        "{} {} {} {} {} {}\n",
                        camera.focal_tan,
                        camera.fit[0],
                        camera.fit[1],
                        camera.anchors[0],
                        camera.anchors[1],
                        camera.frame_relief
                    )
                    .into_bytes(),
                ),
            ],
            Self::Cfa(codes) => vec![(format!("{name}.png"), png_l16(codes))],
            Self::Linear(rgb) => vec![(format!("{name}.png"), png_f16(rgb))],
            Self::Inpaint { origin, rgb, alpha } => vec![
                (format!("{name}.png"), png_f16(rgb)),
                (format!("{name}-alpha.png"), png_l8(alpha)),
                (
                    format!("{name}-origin.txt"),
                    format!("{} {}\n", origin[0], origin[1]).into_bytes(),
                ),
            ],
        }
    }

    /// The golden of the same kind as `like`, from its `files`.
    fn decode(like: &Self, name: &str, files: &BTreeMap<String, Vec<u8>>) -> Self {
        let file = |suffix: &str| &files[&format!("{name}{suffix}")];
        match like {
            Self::Mask(_) => Self::Mask(decode_l8(file(".png"))),
            Self::SceneDepth { .. } => {
                let camera = String::from_utf8_lossy(file("-camera.txt"))
                    .split_whitespace()
                    .map(|value| value.parse().expect("golden camera"))
                    .collect::<Vec<f32>>();
                Self::SceneDepth {
                    disparity: decode_l16(file(".png")),
                    sky: decode_l8(file("-sky.png")),
                    normal_x: decode_l8(file("-normal-x.png")),
                    normal_y: decode_l8(file("-normal-y.png")),
                    camera: SceneCamera {
                        focal_tan: camera[0],
                        fit: [camera[1], camera[2]],
                        anchors: [camera[3], camera[4]],
                        frame_relief: camera[5],
                    },
                }
            }
            Self::Cfa(_) => Self::Cfa(decode_l16(file(".png"))),
            Self::Linear(_) => Self::Linear(decode_f16(file(".png"))),
            Self::Inpaint { .. } => {
                let origin = String::from_utf8_lossy(file("-origin.txt"))
                    .split_whitespace()
                    .map(|value| value.parse().expect("golden origin"))
                    .collect::<Vec<u32>>();
                Self::Inpaint {
                    origin: [origin[0], origin[1]],
                    rgb: decode_f16(file(".png")),
                    alpha: decode_l8(file("-alpha.png")),
                }
            }
        }
    }
}

fn plane(image: &MaskImage) -> Plane {
    Plane {
        width: image.width,
        height: image.height,
        values: image.pixels.to_vec(),
    }
}

fn png_l8(plane: &Plane) -> Vec<u8> {
    let image = GrayImage::from_raw(plane.width, plane.height, plane.values.clone())
        .expect("plane dimensions");
    encode_png(&image)
}

fn png_l16(codes: &Codes) -> Vec<u8> {
    let image =
        ImageBuffer::<Luma<u16>, _>::from_raw(codes.width, codes.height, codes.values.clone())
            .expect("CFA dimensions");
    encode_png(&image)
}

fn png_f16(rgb: &LinearRgb) -> Vec<u8> {
    let image = ImageBuffer::<Rgb<u16>, _>::from_raw(rgb.width, rgb.height, rgb.bits.clone())
        .expect("RGB dimensions");
    encode_png(&image)
}

fn encode_png<P>(image: &ImageBuffer<P, Vec<P::Subpixel>>) -> Vec<u8>
where
    P: image::PixelWithColorType,
    [P::Subpixel]: image::EncodableLayout,
{
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encode golden PNG");
    bytes.into_inner()
}

fn decode_l8(bytes: &[u8]) -> Plane {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .expect("decode golden PNG");
    let image::DynamicImage::ImageLuma8(image) = image else {
        panic!("golden mask is not 8-bit grayscale");
    };
    Plane {
        width: image.width(),
        height: image.height(),
        values: image.into_raw(),
    }
}

fn decode_l16(bytes: &[u8]) -> Codes {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .expect("decode golden PNG");
    let image::DynamicImage::ImageLuma16(image) = image else {
        panic!("golden CFA is not 16-bit grayscale");
    };
    Codes {
        width: image.width(),
        height: image.height(),
        values: image.into_raw(),
    }
}

fn decode_f16(bytes: &[u8]) -> LinearRgb {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .expect("decode golden PNG");
    let image::DynamicImage::ImageRgb16(image) = image else {
        panic!("golden linear RGB is not 16-bit RGB");
    };
    LinearRgb {
        width: image.width(),
        height: image.height(),
        bits: image.into_raw(),
    }
}

#[derive(Clone, Copy, Debug)]
enum Tolerance {
    /// Minimum intersection over union of the masks thresholded at 50%.
    MaskIou(f64),
    /// Largest mean and maximum absolute difference in RAW sensor codes.
    Codes { mean: f64, max: u16 },
    /// Scene depth: the mean and maximum absolute difference of the disparity
    /// in stored values and of the sky and normals in 8-bit levels, and the
    /// largest relative difference of a camera value.
    SceneDepth {
        disparity: (f64, u16),
        levels: (f64, u8),
        camera: f32,
    },
    /// Largest mean and maximum absolute difference in linear units.
    Linear { mean: f32, max: f32 },
    /// Minimum PSNR of the RGB in dB, with peak 1.0 (scene-linear white).
    /// Alpha comes from the brush, not the model, and must match exactly.
    Psnr(f64),
}

/// Compares two planes of 16-bit codes like [`compare_levels`].
fn compare_codes(
    mean: f64,
    max: u16,
    golden: &Codes,
    actual: &Codes,
) -> Result<Result<String, String>, String> {
    same_size(golden.width, golden.height, actual.width, actual.height)?;
    if golden.values == actual.values {
        return Ok(Ok("bit-identical".to_owned()));
    }
    let mut sum = 0u64;
    let mut actual_max = 0u16;
    for (&golden, &actual) in golden.values.iter().zip(&actual.values) {
        let difference = golden.abs_diff(actual);
        sum += u64::from(difference);
        actual_max = actual_max.max(difference);
    }
    let actual_mean = sum as f64 / golden.values.len().max(1) as f64;
    let report =
        format!("mean {actual_mean:.3} (limit {mean}), max {actual_max} (limit {max}) codes");
    Ok(if actual_mean <= mean && actual_max <= max {
        Ok(report)
    } else {
        Err(report)
    })
}

/// Compares two 8-bit planes: `Err` when their sizes differ, otherwise a
/// one-line report, `Err` when `actual` is outside `mean` and `max` levels.
fn compare_levels(
    mean: f64,
    max: u8,
    golden: &Plane,
    actual: &Plane,
) -> Result<Result<String, String>, String> {
    same_size(golden.width, golden.height, actual.width, actual.height)?;
    if golden.values == actual.values {
        return Ok(Ok("bit-identical".to_owned()));
    }
    let (actual_mean, actual_max) = level_differences(&golden.values, &actual.values);
    let report =
        format!("mean {actual_mean:.3} (limit {mean}), max {actual_max} (limit {max}) levels");
    Ok(if actual_mean <= mean && actual_max <= max {
        Ok(report)
    } else {
        Err(report)
    })
}

/// A one-line report, `Err` when `actual` is outside `tolerance`.
fn compare(tolerance: Tolerance, golden: &Output, actual: &Output) -> Result<String, String> {
    match (tolerance, golden, actual) {
        (Tolerance::MaskIou(minimum), Output::Mask(golden), Output::Mask(actual)) => {
            same_size(golden.width, golden.height, actual.width, actual.height)?;
            if golden.values == actual.values {
                return Ok("bit-identical".to_owned());
            }
            let (mut intersection, mut union) = (0u64, 0u64);
            for (&golden, &actual) in golden.values.iter().zip(&actual.values) {
                let (golden, actual) = (golden >= 128, actual >= 128);
                intersection += u64::from(golden && actual);
                union += u64::from(golden || actual);
            }
            let iou = if union == 0 {
                1.0
            } else {
                intersection as f64 / union as f64
            };
            let (mean, max) = level_differences(&golden.values, &actual.values);
            let report = format!("IoU {iou:.5} (minimum {minimum}), mean {mean:.3}, max {max}");
            if iou >= minimum {
                Ok(report)
            } else {
                Err(report)
            }
        }
        (
            Tolerance::SceneDepth {
                disparity: (disparity_mean, disparity_max),
                levels: (mean, max),
                camera: camera_tolerance,
            },
            Output::SceneDepth {
                disparity,
                sky,
                normal_x,
                normal_y,
                camera,
            },
            Output::SceneDepth {
                disparity: actual_disparity,
                sky: actual_sky,
                normal_x: actual_x,
                normal_y: actual_y,
                camera: actual_camera,
            },
        ) => {
            let mut reports = Vec::new();
            let report = compare_codes(disparity_mean, disparity_max, disparity, actual_disparity)?;
            let mut within = report.is_ok();
            reports.push(format!(
                "disparity: {}",
                report.unwrap_or_else(|error| error)
            ));
            for (part, golden, actual) in [
                ("sky", sky, actual_sky),
                ("normal x", normal_x, actual_x),
                ("normal y", normal_y, actual_y),
            ] {
                let report = compare_levels(mean, max, golden, actual)?;
                within &= report.is_ok();
                reports.push(format!("{part}: {}", report.unwrap_or_else(|error| error)));
            }
            let values = |camera: &SceneCamera| {
                [
                    camera.focal_tan,
                    camera.fit[0],
                    camera.fit[1],
                    camera.anchors[0],
                    camera.anchors[1],
                    camera.frame_relief,
                ]
            };
            let camera_difference = values(camera)
                .into_iter()
                .zip(values(actual_camera))
                .map(|(golden, actual)| (golden - actual).abs() / golden.abs().max(1e-6))
                .fold(0.0f32, f32::max);
            within &= camera_difference <= camera_tolerance;
            reports.push(format!(
                "camera: relative {camera_difference:.4} (limit {camera_tolerance})"
            ));
            let report = reports.join("; ");
            if within {
                Ok(report)
            } else {
                Err(report)
            }
        }
        (Tolerance::Codes { mean, max }, Output::Cfa(golden), Output::Cfa(actual)) => {
            compare_codes(mean, max, golden, actual)?
        }
        (Tolerance::Linear { mean, max }, Output::Linear(golden), Output::Linear(actual)) => {
            same_size(golden.width, golden.height, actual.width, actual.height)?;
            if golden.bits == actual.bits {
                return Ok("bit-identical".to_owned());
            }
            let (actual_mean, actual_max) = linear_differences(golden, actual)?;
            let report = format!(
                "mean {actual_mean:.2e} (limit {mean:.0e}), max {actual_max:.2e} (limit {max:.0e})"
            );
            if actual_mean <= mean && actual_max <= max {
                Ok(report)
            } else {
                Err(report)
            }
        }
        (
            Tolerance::Psnr(minimum),
            Output::Inpaint {
                origin: golden_origin,
                rgb: golden_rgb,
                alpha: golden_alpha,
            },
            Output::Inpaint { origin, rgb, alpha },
        ) => {
            if golden_origin != origin {
                return Err(format!("patch at {origin:?}, golden at {golden_origin:?}"));
            }
            same_size(golden_rgb.width, golden_rgb.height, rgb.width, rgb.height)?;
            if golden_alpha.values != alpha.values {
                return Err("patch alpha differs".to_owned());
            }
            if golden_rgb.bits == rgb.bits {
                return Ok("bit-identical".to_owned());
            }
            let mut squared = 0.0f64;
            for (golden, actual) in golden_rgb.values().zip(rgb.values()) {
                if !actual.is_finite() {
                    return Err("patch contains non-finite values".to_owned());
                }
                squared += f64::from(golden - actual).powi(2);
            }
            let mse = squared / golden_rgb.bits.len() as f64;
            let psnr = -10.0 * mse.log10();
            let report = format!("PSNR {psnr:.2} dB (minimum {minimum})");
            if psnr >= minimum {
                Ok(report)
            } else {
                Err(report)
            }
        }
        _ => Err("golden and output are different kinds".to_owned()),
    }
}

fn same_size(golden_width: u32, golden_height: u32, width: u32, height: u32) -> Result<(), String> {
    if (golden_width, golden_height) == (width, height) {
        Ok(())
    } else {
        Err(format!(
            "output is {width}x{height}, golden {golden_width}x{golden_height}"
        ))
    }
}

/// Mean and maximum absolute difference of two equally long 8-bit planes.
fn level_differences(golden: &[u8], actual: &[u8]) -> (f64, u8) {
    let mut sum = 0u64;
    let mut max = 0u8;
    for (&golden, &actual) in golden.iter().zip(actual) {
        let difference = golden.abs_diff(actual);
        sum += u64::from(difference);
        max = max.max(difference);
    }
    (sum as f64 / golden.len().max(1) as f64, max)
}

fn linear_differences(golden: &LinearRgb, actual: &LinearRgb) -> Result<(f32, f32), String> {
    let mut sum = 0.0f64;
    let mut max = 0.0f32;
    for (golden, actual) in golden.values().zip(actual.values()) {
        if !actual.is_finite() {
            return Err("output contains non-finite values".to_owned());
        }
        let difference = (golden - actual).abs();
        sum += f64::from(difference);
        max = max.max(difference);
    }
    Ok(((sum / golden.bits.len().max(1) as f64) as f32, max))
}

/// The metrics themselves run without models or photos.
mod metrics {
    use super::*;

    fn mask(values: Vec<u8>) -> Output {
        Output::Mask(Plane {
            width: values.len() as u32,
            height: 1,
            values,
        })
    }

    #[test]
    fn mask_iou_thresholds_at_half() {
        let golden = mask(vec![0, 200, 200, 200]);
        assert_eq!(
            compare(
                Tolerance::MaskIou(1.0),
                &golden,
                &mask(vec![0, 200, 200, 200])
            ),
            Ok("bit-identical".to_owned())
        );
        // One of three foreground pixels drops out: IoU 2/3.
        assert!(compare(
            Tolerance::MaskIou(0.66),
            &golden,
            &mask(vec![0, 200, 200, 10])
        )
        .is_ok());
        assert!(compare(
            Tolerance::MaskIou(0.67),
            &golden,
            &mask(vec![0, 200, 200, 10])
        )
        .is_err());
        // Soft changes on the same side of 50% keep IoU 1.
        assert!(compare(
            Tolerance::MaskIou(1.0),
            &golden,
            &mask(vec![100, 129, 255, 200])
        )
        .is_ok());
    }

    #[test]
    fn linear_rgb_round_trips_through_png_exactly() {
        let bits = [0.0f32, 1.0, -0.5, 65504.0, 1e-7, 0.333]
            .map(|value| f16::from_f32(value).to_bits())
            .to_vec();
        let rgb = LinearRgb {
            width: 2,
            height: 1,
            bits: bits.clone(),
        };
        assert_eq!(decode_f16(&png_f16(&rgb)).bits, bits);
    }

    #[test]
    fn linear_and_psnr_limits_apply() {
        let rgb = |values: &[f32]| LinearRgb {
            width: 1,
            height: 1,
            bits: values.iter().map(|v| f16::from_f32(*v).to_bits()).collect(),
        };
        let tolerance = Tolerance::Linear {
            mean: 0.01,
            max: 0.02,
        };
        let golden = Output::Linear(rgb(&[0.5, 0.5, 0.5]));
        assert!(compare(tolerance, &golden, &Output::Linear(rgb(&[0.51, 0.5, 0.5]))).is_ok());
        assert!(compare(tolerance, &golden, &Output::Linear(rgb(&[0.6, 0.5, 0.5]))).is_err());
        assert!(compare(
            tolerance,
            &golden,
            &Output::Linear(rgb(&[f32::NAN, 0.5, 0.5]))
        )
        .is_err());

        let inpaint = |values: &[f32], alpha: u8| Output::Inpaint {
            origin: [4, 8],
            rgb: rgb(values),
            alpha: Plane {
                width: 1,
                height: 1,
                values: vec![alpha],
            },
        };
        let golden = inpaint(&[0.5, 0.5, 0.5], 255);
        // An error of 0.01 everywhere is 40 dB.
        assert!(compare(
            Tolerance::Psnr(39.9),
            &golden,
            &inpaint(&[0.51, 0.51, 0.51], 255)
        )
        .is_ok());
        assert!(compare(
            Tolerance::Psnr(40.5),
            &golden,
            &inpaint(&[0.51, 0.51, 0.51], 255)
        )
        .is_err());
        assert!(compare(
            Tolerance::Psnr(0.0),
            &golden,
            &inpaint(&[0.5, 0.5, 0.5], 254)
        )
        .is_err());
    }
}
