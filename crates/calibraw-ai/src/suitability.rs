//! How well each AI quality suits this device, for the quality settings in
//! Settings and setup: where its models run, about how long one use takes
//! and whether it fits in memory, rated [`Fit::Good`], [`Fit::Slow`] or
//! [`Fit::TooHeavy`]. The best Good quality of a feature is recommended, or
//! its first quality where none is Good.
//!
//! - **Where:** each model of a quality is placed as `placement::place` will
//!   place it when it runs (`placement::forecast`): on the GPU while it has
//!   room, otherwise on the CPU, for a reason the rating keeps.
//! - **Time:** what the model took here for that quality (`run_times`), or
//!   else its reference time (`references`) times this device's speed
//!   factor (`gpu_factor`, `cpu_factor`). A use is the sum over its models,
//!   loading included where a use loads them, as `run_times` measures it.
//! - **Memory:** the largest RAM need of its models against the RAM this
//!   device has (`RAM_SHARES`). A model on a GPU of its own needs none;
//!   where the GPU shares the system's memory (Android) it needs its GPU
//!   peak.
//! - **Fit:** the worse of time against its feature's limits (`Pace`) and
//!   memory.

use crate::config::{constrained_cpu_sessions, GpuIdentity, MemoryClass, CAPABILITIES};
use crate::models::depth::SceneDepthQuality;
use crate::models::object::ObjectMaskQuality;
use crate::models::people::{PeopleMaskQuality, PeopleSegmentation, FOREGROUND_QUALITY};
use crate::models::sky::SkyMaskQuality;
use crate::models::subject::{SubjectMaskQuality, SubjectModelPrecision};
use crate::placement::{self, CpuReason, GpuBuffers, Placement};
use crate::registry::AiModel;
use crate::run_times::{self, RunDevice};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;

/// A quality of an AI feature that has a quality setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityChoice {
    Subject(SubjectMaskQuality),
    People(PeopleMaskQuality),
    Object(ObjectMaskQuality),
    SceneDepth(SceneDepthQuality),
    /// A sky mask from SkySeg.
    SkySeg,
}

impl From<SubjectMaskQuality> for QualityChoice {
    fn from(quality: SubjectMaskQuality) -> Self {
        Self::Subject(quality)
    }
}

impl From<PeopleMaskQuality> for QualityChoice {
    fn from(quality: PeopleMaskQuality) -> Self {
        Self::People(quality)
    }
}

impl From<ObjectMaskQuality> for QualityChoice {
    fn from(quality: ObjectMaskQuality) -> Self {
        Self::Object(quality)
    }
}

impl From<SceneDepthQuality> for QualityChoice {
    fn from(quality: SceneDepthQuality) -> Self {
        Self::SceneDepth(quality)
    }
}

impl From<SkyMaskQuality> for QualityChoice {
    /// High's use is a run of the scene depth model, whose times it shares.
    fn from(quality: SkyMaskQuality) -> Self {
        match quality {
            SkyMaskQuality::Low => Self::SkySeg,
            SkyMaskQuality::High => Self::SceneDepth(SkyMaskQuality::DEPTH_QUALITY),
        }
    }
}

/// How often a feature's model work runs, which sets how long a use may
/// take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pace {
    /// Object: on every new selection while painting.
    Interactive,
    /// Subject, People, Sky and Scene depth: once per photo, then cached.
    PerPhoto,
}

impl Pace {
    /// The longest Good and the longest Slow use, in seconds. Object High
    /// takes about 4.5 s per new selection on the reference GPU, loading its
    /// three models included, and 16 s on the reference CPU.
    const fn limits(self) -> (f32, f32) {
        match self {
            Self::Interactive => (5.0, 12.0),
            Self::PerPhoto => (8.0, 25.0),
        }
    }
}

impl QualityChoice {
    /// Names its run times (`run_times`). Saved; keep the names stable.
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Subject(SubjectMaskQuality::Low) => "subject-low",
            Self::Subject(SubjectMaskQuality::Medium) => "subject-medium",
            Self::Subject(SubjectMaskQuality::High) => "subject-high",
            Self::People(PeopleMaskQuality::Medium) => "people-medium",
            Self::People(PeopleMaskQuality::High) => "people-high",
            Self::Object(ObjectMaskQuality::Low) => "object-low",
            Self::Object(ObjectMaskQuality::Medium) => "object-medium",
            Self::Object(ObjectMaskQuality::High) => "object-high",
            Self::SceneDepth(SceneDepthQuality::Low) => "scene-depth-low",
            Self::SceneDepth(SceneDepthQuality::Medium) => "scene-depth-medium",
            Self::SceneDepth(SceneDepthQuality::High) => "scene-depth-high",
            Self::SkySeg => "sky-low",
        }
    }

    const fn pace(self) -> Pace {
        match self {
            Self::Object(_) => Pace::Interactive,
            Self::Subject(_) | Self::People(_) | Self::SceneDepth(_) | Self::SkySeg => {
                Pace::PerPhoto
            }
        }
    }

    /// The models one use runs, as its jobs choose them now.
    fn models(self) -> Vec<AiModel> {
        let manual_runtime = matches!(
            crate::config::runtime_source(),
            crate::config::RuntimeSource::Manual { .. }
        );
        let subject_model = |quality: SubjectMaskQuality| {
            quality.ai_model(SubjectModelPrecision::for_current_sessions(
                quality,
                manual_runtime,
            ))
        };
        match self {
            Self::Subject(quality) => vec![subject_model(quality)],
            Self::People(quality) => match quality.segmentation() {
                PeopleSegmentation::Outline => {
                    vec![AiModel::PersonDetector, subject_model(FOREGROUND_QUALITY)]
                }
                PeopleSegmentation::BodyParts => {
                    vec![AiModel::PersonDetector, AiModel::BodyParts]
                }
                PeopleSegmentation::OutlinedBodyParts => vec![
                    AiModel::PersonDetector,
                    subject_model(FOREGROUND_QUALITY),
                    AiModel::BodyParts,
                ],
            },
            Self::Object(quality) => quality.models().to_vec(),
            Self::SceneDepth(_) => vec![AiModel::Depth],
            Self::SkySeg => vec![AiModel::SkySeg],
        }
    }
}

/// Seconds a model of a quality took per use, loading included where a use
/// loads it (as `run_times` measures), median of three jobs.
#[derive(Clone, Copy, Debug)]
struct Seconds {
    gpu: f32,
    cpu: f32,
}

/// One model of a quality on the reference machines.
#[derive(Clone, Copy, Debug)]
struct Reference {
    model: AiModel,
    /// An NVIDIA GeForce RTX 4070 Ti with 12 GB (WebGPU on Vulkan, Linux)
    /// and a Ryzen 7 5700X3D (16 threads), on a 1024 px photo
    /// (December 2026).
    desktop: Seconds,
    /// The process's peak RAM above its idle 0.3 GiB while the model ran on
    /// the desktop CPU, in MiB.
    desktop_ram_mib: u64,
    /// A Pixel 7 Pro (Android 17), where the quality is offered on phones.
    /// The CPU times (4 threads) are measured in the app on the same photo,
    /// loading included (a phone loads the session for every job); Scene
    /// depth's are not measured yet. The GPU times (WebGPU on the
    /// Mali-G710) are not measured yet: estimates, until a device's own
    /// times replace them. A phone's RAM above idle matched the desktop's
    /// within 20 %, so `desktop_ram_mib` serves both.
    phone: Option<Seconds>,
}

const fn reference(model: AiModel, gpu: f32, cpu: f32, desktop_ram_mib: u64) -> Reference {
    Reference {
        model,
        desktop: Seconds { gpu, cpu },
        desktop_ram_mib,
        phone: None,
    }
}

impl Reference {
    const fn phone(mut self, gpu: f32, cpu: f32) -> Self {
        self.phone = Some(Seconds { gpu, cpu });
        self
    }
}

/// The reference measurements of `quality`'s models. Models a quality may
/// run in either precision appear in both, with the float16 GPU times also
/// given for float32.
const fn references(quality: QualityChoice) -> &'static [Reference] {
    match quality {
        QualityChoice::Subject(SubjectMaskQuality::Low) => SUBJECT_LOW,
        QualityChoice::Subject(SubjectMaskQuality::Medium) => SUBJECT_MEDIUM,
        QualityChoice::Subject(SubjectMaskQuality::High) => SUBJECT_HIGH,
        QualityChoice::People(PeopleMaskQuality::Medium) => PEOPLE_MEDIUM,
        QualityChoice::People(PeopleMaskQuality::High) => PEOPLE_HIGH,
        QualityChoice::Object(ObjectMaskQuality::Low) => OBJECT_LOW,
        QualityChoice::Object(ObjectMaskQuality::Medium) => OBJECT_MEDIUM,
        QualityChoice::Object(ObjectMaskQuality::High) => OBJECT_HIGH,
        QualityChoice::SceneDepth(SceneDepthQuality::Low) => SCENE_DEPTH_LOW,
        QualityChoice::SceneDepth(SceneDepthQuality::Medium) => SCENE_DEPTH_MEDIUM,
        QualityChoice::SceneDepth(SceneDepthQuality::High) => SCENE_DEPTH_HIGH,
        QualityChoice::SkySeg => SKY_LOW,
    }
}

const SUBJECT_LOW: &[Reference] = &[
    reference(AiModel::BiRefNetLowFp16, 0.55, 1.6, 1050).phone(2.1, 8.7),
    reference(AiModel::BiRefNetLow, 0.55, 1.6, 1050).phone(2.1, 8.7),
];

const SUBJECT_MEDIUM: &[Reference] = &[
    reference(AiModel::BiRefNet, 0.7, 2.7, 1900).phone(3.6, 12.1),
    reference(AiModel::BiRefNetFp16, 0.7, 2.7, 1900).phone(3.6, 12.1),
];

const SUBJECT_HIGH: &[Reference] = &[
    reference(AiModel::BiRefNet, 1.35, 5.6, 1900),
    reference(AiModel::BiRefNetFp16, 1.35, 5.6, 1900),
];

const PEOPLE_MEDIUM: &[Reference] = &[
    reference(AiModel::PersonDetector, 0.62, 0.45, 400).phone(1.5, 1.74),
    reference(AiModel::BodyParts, 3.3, 9.0, 2700).phone(9.0, 37.8),
];

const PEOPLE_HIGH: &[Reference] = &[
    reference(AiModel::PersonDetector, 0.6, 0.47, 400),
    reference(AiModel::BiRefNet, 2.6, 4.7, 1900),
    reference(AiModel::BiRefNetFp16, 2.6, 4.7, 1900),
    reference(AiModel::BodyParts, 3.1, 10.7, 2700),
];

const OBJECT_LOW: &[Reference] = &[
    reference(AiModel::SamEncoder, 1.2, 1.65, 1050).phone(3.0, 5.18),
    reference(AiModel::SamDecoder, 0.3, 0.1, 300).phone(0.6, 0.44),
];

/// On the phone the selection's crop grew twice (`object.rs`), so its
/// encoder ran three times.
const OBJECT_MEDIUM: &[Reference] = &[
    reference(AiModel::SamHqEncoder, 3.2, 6.1, 2400).phone(20.0, 66.5),
    reference(AiModel::SamHqDecoder, 0.31, 0.13, 300).phone(0.6, 1.85),
];

const OBJECT_HIGH: &[Reference] = &[
    reference(AiModel::SamHqEncoder, 2.9, 6.0, 2400),
    reference(AiModel::SamHqDecoder, 0.31, 0.13, 300),
    reference(AiModel::CascadePsp, 1.3, 10.0, 2600),
];

// DA3Metric-Large (fp16 weights, per-head attention, unfolded on CPU):
// measured on RTX 4070 Ti WebGPU (load + run: 2.0 / 2.1 / 2.5 s) and desktop
// CPU (load + run: 3.0 / 6.7 / 9.7 s; RAM above idle: 1015 / 1213 / 1545 MiB).
// Phone times are estimates for 4-thread CPU until measured on-device.
const SCENE_DEPTH_LOW: &[Reference] =
    &[reference(AiModel::Depth, 2.0, 3.0, 1050).phone(10.0, 10.0)];

const SCENE_DEPTH_MEDIUM: &[Reference] =
    &[reference(AiModel::Depth, 2.1, 6.7, 1250).phone(22.0, 22.0)];

const SCENE_DEPTH_HIGH: &[Reference] = &[reference(AiModel::Depth, 2.5, 9.7, 1550)];

// Phone times are estimates until measured on-device: on a Lenovo Tab M11's
// CPU SkySeg took 7.1 s where BiRefNet Low took 31.6 s
// (docs/M11_PERFORMANCE.md), so the same share of BiRefNet Low's 8.7 s here.
const SKY_LOW: &[Reference] = &[reference(AiModel::SkySeg, 0.54, 0.43, 670).phone(2.0, 2.0)];

/// Shares of the RAM a use's peak may take: Good up to the first, Slow up to
/// the second, beyond it TooHeavy. Android ends apps that hold too much
/// beside the system and the RAW preview well before RAM is full.
const RAM_SHARES: (f32, f32) = match CAPABILITIES.memory {
    MemoryClass::Standard => (0.5, 0.75),
    MemoryClass::Constrained => (0.3, 0.45),
};

/// How well a quality suits this device; ordered from best.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    Good,
    /// Works, but a use takes long or a large share of the RAM.
    Slow,
    /// A use takes very long or may not fit in memory.
    TooHeavy,
}

/// Where a quality's models run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Processor {
    Gpu,
    /// Every model on the CPU, for the first model's reason.
    Cpu(CpuReason),
    /// Some on the GPU, the others on the CPU for the first of their reasons.
    GpuAndCpu(CpuReason),
}

/// RAM a use needs where that limits its fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryNeed {
    pub needed: u64,
    pub total: u64,
}

/// How a quality suits this device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QualityRating {
    pub quality: QualityChoice,
    pub fit: Fit,
    /// The quality to pick for this feature on this device.
    pub recommended: bool,
    pub processor: Processor,
    /// About how long one use takes: a Subject or People mask, a new Object
    /// selection, or a photo's scene depth.
    pub seconds: f32,
    /// Every model's time was measured on this device rather than estimated.
    pub measured: bool,
    /// Bytes of its models that are not downloaded yet.
    pub download_bytes: u64,
    /// The RAM it needs, where that lowers its fit.
    pub memory: Option<MemoryNeed>,
}

/// What the ratings read of the device, taken at most every
/// `SNAPSHOT_LIFETIME` so the ratings do not change from frame to frame,
/// and again once GPU AI is switched on or off.
struct Snapshot {
    taken: Instant,
    provider_generation: u64,
    forecast: placement::Forecast,
    total_ram: Option<u64>,
}

const SNAPSHOT_LIFETIME: Duration = Duration::from_secs(2);

fn snapshot() -> Arc<Snapshot> {
    static SNAPSHOT: Mutex<Option<Arc<Snapshot>>> = Mutex::new(None);
    let mut cached = SNAPSHOT.lock().unwrap_or_else(PoisonError::into_inner);
    let generation = placement::provider_generation();
    if let Some(snapshot) = cached.as_ref().filter(|snapshot| {
        snapshot.provider_generation == generation && snapshot.taken.elapsed() < SNAPSHOT_LIFETIME
    }) {
        return Arc::clone(snapshot);
    }
    let snapshot = Arc::new(Snapshot {
        taken: Instant::now(),
        provider_generation: generation,
        forecast: placement::forecast(),
        total_ram: calibraw_core::system_memory::total_memory_bytes(),
    });
    *cached = Some(Arc::clone(&snapshot));
    snapshot
}

/// How much slower than the reference GPU this device's GPU is assumed to
/// be, until its own times are measured. Assumptions, not measurements:
/// discrete GPUs by the memory they may use, as larger cards are faster
/// ones (the budget is what other programs leave: a 12 GB card on a desktop
/// reports 10 to 11 GiB, an 8 GB card about 7);
/// integrated GPUs and Apple's at what such GPUs run compute at against the
/// reference. Phones use the phone reference as it is.
fn gpu_factor(gpu: Option<&GpuIdentity>) -> f32 {
    if CAPABILITIES.memory == MemoryClass::Constrained {
        return 1.0;
    }
    let Some(gpu) = gpu else {
        return 5.0;
    };
    match (gpu.backend(), gpu.device_type()) {
        (wgpu::Backend::Metal, _) => 3.0,
        (_, wgpu::DeviceType::DiscreteGpu) => match gpu.memory().map(|memory| memory.budget) {
            Some(budget) if budget >= 9 << 30 => 1.0,
            Some(budget) if budget >= 6 << 30 => 1.5,
            _ => 2.5,
        },
        _ => 5.0,
    }
}

/// How much slower than the reference CPU this device's CPU sessions are
/// assumed to be: phones by `ConstrainedCpuSessions::slowdown`, others by
/// their physical core count against the reference's 8 physical cores
/// (Ryzen 7 5700X3D), assuming cores as fast as the reference's.
fn cpu_factor() -> f32 {
    match CAPABILITIES.memory {
        MemoryClass::Constrained => constrained_cpu_sessions().slowdown,
        MemoryClass::Standard => {
            if let Some(cores) = calibraw_core::system_memory::physical_core_count() {
                (8.0 / cores.max(1) as f32).max(1.0)
            } else {
                let threads = std::thread::available_parallelism().map_or(4, usize::from);
                (16.0 / threads as f32).max(1.0)
            }
        }
    }
}

/// Rates `qualities`, the qualities of one feature from lowest to highest,
/// and recommends one of them.
pub fn rate(qualities: &[QualityChoice]) -> Vec<QualityRating> {
    let snapshot = snapshot();
    let gpu = placement::editor_gpu();
    let shared_memory_gpu = CAPABILITIES.memory == MemoryClass::Constrained
        || gpu.is_some_and(|gpu| gpu.device_type() == wgpu::DeviceType::IntegratedGpu);
    let (gpu_factor, cpu_factor) = (gpu_factor(gpu), cpu_factor());
    let mut ratings: Vec<QualityRating> = qualities
        .iter()
        .map(|&quality| {
            rate_one(
                quality,
                &snapshot,
                shared_memory_gpu,
                gpu_factor,
                cpu_factor,
            )
        })
        .collect();
    let recommended = ratings
        .iter()
        .rposition(|rating| rating.fit == Fit::Good)
        .unwrap_or(0);
    if let Some(rating) = ratings.get_mut(recommended) {
        rating.recommended = true;
    }
    ratings
}

fn rate_one(
    quality: QualityChoice,
    snapshot: &Snapshot,
    shared_memory_gpu: bool,
    gpu_factor: f32,
    cpu_factor: f32,
) -> QualityRating {
    let root = crate::config::model_root();
    let constrained = CAPABILITIES.memory == MemoryClass::Constrained;
    let mut seconds = 0.0;
    let mut measured = true;
    let mut download_bytes = 0;
    let mut ram_needed = 0;
    let mut on_gpu = false;
    let mut cpu_reason = None;
    for model in quality.models() {
        let spec = model.spec();
        if !spec.is_present(&root.join(spec.artifact.cache_filename)) {
            download_bytes += spec.artifact.bytes;
        }
        let reference = references(quality)
            .iter()
            .find(|reference| reference.model == model);
        let times = reference.map(|reference| match (constrained, reference.phone) {
            (true, Some(phone)) => phone,
            _ => reference.desktop,
        });
        let options = match (quality, model) {
            (QualityChoice::SceneDepth(depth_quality), AiModel::Depth) => {
                depth_quality.session_options()
            }
            _ => model.session_options(),
        };
        let placement = snapshot.forecast.place_with_options(model, options);
        let device = match placement {
            Placement::Gpu { buffers, .. } => {
                on_gpu = true;
                if shared_memory_gpu {
                    let peak = options
                        .gpu_peak_for(buffers, true)
                        .or(options.gpu_peak(GpuBuffers::Cached));
                    ram_needed = ram_needed.max(peak.unwrap_or(0));
                }
                RunDevice::Gpu
            }
            Placement::Cpu { reason } => {
                cpu_reason.get_or_insert(reason);
                if let Some(reference) = reference {
                    ram_needed = ram_needed.max(reference.desktop_ram_mib * MIB);
                }
                RunDevice::Cpu
            }
        };
        seconds += match run_times::measured_seconds(quality, model, device) {
            Some(measured) => measured,
            None => {
                measured = false;
                match (device, times) {
                    (RunDevice::Gpu, Some(times)) => times.gpu * gpu_factor,
                    (RunDevice::Cpu, Some(times)) => times.cpu * cpu_factor,
                    (_, None) => 0.0,
                }
            }
        };
    }
    let processor = match (on_gpu, cpu_reason) {
        (true, None) => Processor::Gpu,
        (true, Some(reason)) => Processor::GpuAndCpu(reason),
        (false, reason) => Processor::Cpu(reason.unwrap_or(CpuReason::CpuOnly)),
    };
    let (good, slow) = quality.pace().limits();
    let time_fit = if seconds <= good {
        Fit::Good
    } else if seconds <= slow {
        Fit::Slow
    } else {
        Fit::TooHeavy
    };
    let memory_fit = match snapshot.total_ram {
        Some(total) if ram_needed > 0 => {
            let share = ram_needed as f32 / total as f32;
            if share <= RAM_SHARES.0 {
                Fit::Good
            } else if share <= RAM_SHARES.1 {
                Fit::Slow
            } else {
                Fit::TooHeavy
            }
        }
        _ => Fit::Good,
    };
    QualityRating {
        quality,
        fit: time_fit.max(memory_fit),
        recommended: false,
        processor,
        seconds,
        measured,
        download_bytes,
        memory: match snapshot.total_ram {
            Some(total) if memory_fit > Fit::Good && memory_fit >= time_fit => Some(MemoryNeed {
                needed: ram_needed,
                total,
            }),
            _ => None,
        },
    }
}
