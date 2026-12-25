//! Where sessions run: the rule that puts each on a GPU provider when it fits
//! and on the CPU otherwise (`place`), the providers on offer, rebuilding on
//! the CPU when a GPU fails, and where each model ended up.

mod failure;
mod job_record;
mod memory;
mod ort_cache;
mod out_of_memory;
mod place;
mod providers;
pub(crate) mod quirks;
mod session;
mod status;

pub(crate) use failure::count_logged_gpu_error;
pub use failure::take_ai_gpu_device_loss;
pub use job_record::{end_gpu_job_records, gpu_ai_activity, gpu_job_in_progress, GpuAiActivity};
pub(crate) use job_record::{set_gpu_job_record_path, GpuJobRecord};
use place::{
    may_stay_loaded, needed_memory, place, AccelerationState, OutOfMemoryRecord, ProviderOffer,
};
pub use place::{CpuReason, GpuBuffers, GpuProvider, Placement};
pub(crate) use session::{
    create_session_with_fallback, CpuFallbackProfile, FallbackSession, SessionOptions,
};
pub use status::{ai_session_statuses, AiSessionStatus};

use crate::config::{GpuIdentity, RuntimeSource};
use crate::registry::AiModel;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

/// Rises whenever the providers new sessions may use change; a loaded session
/// of an older generation is not reused.
static PROVIDER_GENERATION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn provider_generation() -> u64 {
    PROVIDER_GENERATION.load(Ordering::Acquire)
}

static AI_ACCELERATION_ENABLED: AtomicBool = AtomicBool::new(true);

pub(crate) fn set_ai_acceleration_enabled(enabled: bool) {
    if enabled {
        failure::clear_quarantine();
    }
    if AI_ACCELERATION_ENABLED.swap(enabled, Ordering::AcqRel) != enabled {
        status::clear();
        calibraw_core::diagnostics::record(format!(
            "AI GPU acceleration {} in Settings",
            if enabled { "enabled" } else { "disabled" }
        ));
        // Switching GPU AI back on is the way to retry models that ran out
        // of memory now.
        out_of_memory::forget_all();
        PROVIDER_GENERATION.fetch_add(1, Ordering::AcqRel);
        crate::slot::unload_cold_session();
    }
}

/// Whether GPU AI is on in Settings.
fn acceleration_setting() -> bool {
    AI_ACCELERATION_ENABLED.load(Ordering::Acquire)
}

/// Whether new sessions may use a GPU provider: GPU AI is on and was not
/// switched off after a lost GPU, the editor's adapter is not a software
/// renderer, and WebGPU is not skipped on this adapter by a driver quirk.
pub fn ai_acceleration_enabled() -> bool {
    acceleration_settings().usable()
}

/// What `place` reads besides the session and the providers.
#[derive(Clone, Copy, Debug)]
struct AccelerationSettings {
    enabled: bool,
    quarantined: bool,
    software_gpu: bool,
    unreliable_gpu: bool,
    gpu_build: bool,
}

impl AccelerationSettings {
    fn usable(self) -> bool {
        self.enabled && !self.quarantined && !self.software_gpu && !self.unreliable_gpu
    }

    fn with_providers(
        self,
        providers: &[ProviderOffer],
        out_of_memory: Option<OutOfMemoryRecord>,
    ) -> AccelerationState<'_> {
        AccelerationState {
            enabled: self.enabled,
            quarantined: self.quarantined,
            software_gpu: self.software_gpu,
            unreliable_gpu: self.unreliable_gpu,
            gpu_build: self.gpu_build,
            providers,
            out_of_memory,
        }
    }
}

fn acceleration_settings() -> AccelerationSettings {
    AccelerationSettings {
        enabled: acceleration_setting(),
        quarantined: failure::quarantined(),
        software_gpu: editor_gpu().is_some_and(|gpu| gpu.device_type() == wgpu::DeviceType::Cpu),
        unreliable_gpu: editor_gpu().is_some_and(quirks::webgpu_unreliable_on_adapter),
        gpu_build: !(crate::config::runtime_source() == RuntimeSource::Automatic
            && crate::runtime::automatic_runtime_lacks_gpu_build()),
    }
}

/// Where new sessions would be placed now, for the quality ratings
/// (`suitability`), which place every model of a quality as `place` will
/// when it runs. Taking one loads no runtime (`forecast_providers`).
pub(crate) struct Forecast {
    settings: AccelerationSettings,
    offers: Vec<ProviderOffer>,
}

pub(crate) fn forecast() -> Forecast {
    let settings = acceleration_settings();
    let offers = if settings.usable() {
        providers::forecast_providers(editor_gpu())
    } else {
        Vec::new()
    };
    Forecast { settings, offers }
}

impl Forecast {
    /// Where a session of `model` would run with explicit `options` (for a
    /// model whose memory peak varies with its quality's input size).
    pub(crate) fn place_with_options(&self, model: AiModel, options: SessionOptions) -> Placement {
        let source = crate::config::model_root().join(model.spec().artifact.cache_filename);
        place(
            &options,
            &self
                .settings
                .with_providers(&self.offers, out_of_memory::lookup(&source)),
        )
    }
}

/// Whether sessions with each of `sessions`' options fit beside each other on
/// the editor's GPU now: a discrete GPU with GPU AI usable and a provider on
/// it with free memory for every measured peak plus its margin, as `place`
/// asks of each alone. False where a peak or free memory is unknown, or the
/// adapter shares the system's memory.
pub(crate) fn fit_together_on_dedicated_gpu(sessions: &[SessionOptions]) -> bool {
    let settings = acceleration_settings();
    let Some(gpu) = editor_gpu() else {
        return false;
    };
    if !settings.usable()
        || !settings.gpu_build
        || gpu.device_type() != wgpu::DeviceType::DiscreteGpu
        || sessions.iter().any(|session| !session.allow_acceleration)
    {
        return false;
    }
    let Some(needed) = sessions
        .iter()
        .map(|session| session.gpu_memory_bytes.map(needed_memory))
        .sum::<Option<u64>>()
    else {
        return false;
    };
    providers::offered_providers(Some(gpu)).iter().any(|offer| {
        !offer.shared_memory
            && offer.adapter.is_some()
            && offer.free_memory.is_some_and(|free| free >= needed)
    })
}

/// Whether the loaded runtime offers a GPU provider and found a GPU device
/// for it. Its adapter is only opened by the first session.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn loaded_runtime_offers_gpu() -> bool {
    !providers::offered_providers(None).is_empty()
}

/// The GPU the editor renders with, once the app has set it.
static EDITOR_GPU: OnceLock<GpuIdentity> = OnceLock::new();

pub(crate) fn editor_gpu() -> Option<&'static GpuIdentity> {
    EDITOR_GPU.get()
}

/// Places sessions on a provider that runs on `gpu` by its free memory.
/// Records the memory it has free in diagnostics.
pub(crate) fn set_editor_gpu(gpu: GpuIdentity) {
    let identity = format!(
        "{} {:04x}:{:04x} ({:?}, {} / {})",
        gpu.name(),
        gpu.vendor_id(),
        gpu.device_id(),
        gpu.backend(),
        gpu.driver(),
        gpu.driver_info(),
    );
    calibraw_core::diagnostics::record(match gpu.memory() {
        Some(memory) => format!(
            "editor GPU {identity}: {} MiB of {} MiB budget free",
            memory.available() >> 20,
            memory.budget >> 20
        ),
        None => format!("editor GPU {identity}: free memory not reported"),
    });
    if quirks::webgpu_unreliable_on_adapter(&gpu) {
        calibraw_core::diagnostics::record(format!(
            "AI WebGPU skipped on {identity} (known driver hang/corruption workaround; using CPU)"
        ));
    }
    if EDITOR_GPU.set(gpu).is_err() {
        log::warn!("the editor GPU was already set");
    }
}
