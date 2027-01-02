//! Creating a session where `place` puts it, and rebuilding it on the CPU
//! when its GPU provider fails.

use super::failure::{
    quarantine_after_device_loss, GpuFailure, LoggedGpuErrors, RunFailure, SetupFailure,
};
use super::job_record::{GpuJobRecord, GpuSessionRecord};
use super::memory::ensure_cpu_memory_available;
use super::ort_cache::{self, OrtCacheEntry};
use super::out_of_memory;
use super::place::{CpuReason, GpuBuffers, GpuProvider, Placement, ProviderOffer};
use super::providers::{cpu_provider, offered_providers, with_gpu_provider};
use super::quirks::{self, WebGpuCpuNodes};
use super::status::publish_status;
use crate::config::{constrained_cpu_sessions, MemoryClass, CAPABILITIES};
use crate::job_stop;
use crate::registry::AiModel;
use crate::run_times::{self, RunDevice};
use anyhow::{Context, Result};
use ort::session::{
    builder::{GraphOptimizationLevel, SessionBuilder},
    RunOptions, Session, SessionInputs, SessionOutputs,
};
use std::path::{Path, PathBuf};
use std::time::Instant;

const MIB: u64 = 1 << 20;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CpuFallbackProfile {
    #[default]
    Default,
    /// Where `quirks::sam_encoder_cpu_needs_unfused_graph`: no graph
    /// optimizations and no arena allocator.
    SamEncoder,
    /// Keeps float16 weights unfolded by disabling `ConstantFolding` while
    /// still running basic (`Level1`) graph optimizations on CPU sessions.
    /// For DA3Metric-Large this keeps peak CPU RAM at ~0.9–1.5 GiB across
    /// 504/756/1008 px (instead of unfolding into a full float32 copy in RAM),
    /// runs ~16% faster than `GraphOptimizationLevel::Disable` with
    /// bit-identical outputs, and avoids ORT's `NchwcTransformer` bicubic
    /// `Resize` error at higher optimization levels.
    UnfoldedWeightsBasic,
    /// Keeps float16 weights unfolded by disabling `ConstantFolding` while
    /// running full (`Level3`) graph optimizations on CPU sessions. For
    /// Sapiens2 0.4B this runs faster than `Disable` while lowering peak CPU
    /// RAM (~2.0 GiB with `.ort` mmap, ~2.3 GiB from `.onnx`).
    UnfoldedWeightsAll,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SessionOptions {
    pub(crate) model_name: &'static str,
    pub(crate) allow_acceleration: bool,
    pub(crate) cpu_fallback_profile: CpuFallbackProfile,
    /// Peak GPU memory of one inference, in bytes, as `registry` measured it.
    /// `place` keeps the session off a GPU whose adapter has less free,
    /// margin included: allocations beyond it fail, or on Windows overcommit
    /// video memory, which pages until the slowdown ends in a driver reset.
    pub(crate) gpu_memory_bytes: Option<u64>,
    /// Peak GPU memory of one inference with `GpuBuffers::Released`, in
    /// bytes, where it is lower than `gpu_memory_bytes`; `place` releases
    /// buffers only for models that have one.
    pub(crate) released_gpu_memory_bytes: Option<u64>,
    /// Total system-RAM peak of one GPU inference on an adapter that shares
    /// system memory (`ProviderOffer::shared_memory`), where CPU-side weight
    /// unfolding plus GPU buffers draw from the same pool (fp16-weight models
    /// like DA3Metric-Large and Sapiens2).
    pub(crate) shared_memory_gpu_bytes: Option<u64>,
    /// Peak CPU memory of creating and running a fresh session, in bytes.
    /// On iOS it must fit in the process allowance, with a margin, before
    /// loading the model. Unknown peaks are not subject to admission.
    pub(crate) cpu_memory_bytes: Option<u64>,
    /// Nodes its WebGPU sessions run on the CPU (`quirks::WebGpuCpuNodes`).
    pub(crate) webgpu_cpu_nodes: WebGpuCpuNodes,
    /// Prefer `GpuBuffers::Cached` (`bucket`) even on shared-memory adapters:
    /// for one-shot fixed-shape tiled models (Greycard) that run dozens of
    /// identical tiles and unload immediately after the job.
    pub(crate) prefer_cached_gpu_buffers: bool,
    /// Keep the CPU arena allocator enabled on desktop for small one-shot
    /// tiled models whose peak arena fits easily in memory (~275 MiB) and
    /// speeds up repeated tile runs.
    pub(crate) prefer_cpu_arena: bool,
}

impl SessionOptions {
    pub(crate) const fn new(model_name: &'static str) -> Self {
        Self {
            model_name,
            allow_acceleration: true,
            cpu_fallback_profile: CpuFallbackProfile::Default,
            gpu_memory_bytes: None,
            released_gpu_memory_bytes: None,
            shared_memory_gpu_bytes: None,
            cpu_memory_bytes: None,
            webgpu_cpu_nodes: WebGpuCpuNodes::None,
            prefer_cached_gpu_buffers: false,
            prefer_cpu_arena: false,
        }
    }

    pub(crate) const fn with_gpu_memory(mut self, bytes: u64) -> Self {
        self.gpu_memory_bytes = Some(bytes);
        self
    }

    pub(crate) const fn with_released_gpu_memory(mut self, bytes: u64) -> Self {
        self.released_gpu_memory_bytes = Some(bytes);
        self
    }

    pub(crate) const fn with_shared_memory_gpu_memory(mut self, bytes: u64) -> Self {
        self.shared_memory_gpu_bytes = Some(bytes);
        self
    }

    /// The measured peak of a GPU session handling released buffers as
    /// `buffers` says.
    pub(crate) const fn gpu_peak(&self, buffers: GpuBuffers) -> Option<u64> {
        match (buffers, self.released_gpu_memory_bytes) {
            (GpuBuffers::Released, Some(peak)) => Some(peak),
            _ => self.gpu_memory_bytes,
        }
    }

    /// The measured peak of a GPU session on `offer` (accounting for
    /// CPU+GPU double allocation on shared-memory adapters when known).
    pub(crate) const fn gpu_peak_for(
        &self,
        buffers: GpuBuffers,
        shared_memory: bool,
    ) -> Option<u64> {
        if shared_memory {
            if let Some(peak) = self.shared_memory_gpu_bytes {
                return Some(peak);
            }
        }
        self.gpu_peak(buffers)
    }

    pub(crate) const fn with_cpu_memory(mut self, bytes: u64) -> Self {
        self.cpu_memory_bytes = Some(bytes);
        self
    }

    pub(crate) const fn with_webgpu_cpu_nodes(mut self, nodes: WebGpuCpuNodes) -> Self {
        self.webgpu_cpu_nodes = nodes;
        self
    }

    pub(crate) const fn with_cpu_fallback_profile(mut self, profile: CpuFallbackProfile) -> Self {
        self.cpu_fallback_profile = profile;
        self
    }

    pub(crate) const fn with_prefer_cached_gpu_buffers(mut self) -> Self {
        self.prefer_cached_gpu_buffers = true;
        self
    }

    pub(crate) const fn with_prefer_cpu_arena(mut self) -> Self {
        self.prefer_cpu_arena = true;
        self
    }

    pub(crate) const fn cpu_only(mut self) -> Self {
        self.allow_acceleration = false;
        self
    }
}

/// Where a session of `options` for the model at `source` runs now, and the
/// providers on offer. The providers are only queried when the session may
/// use one.
fn current_placement(source: &Path, options: &SessionOptions) -> (Placement, Vec<ProviderOffer>) {
    let settings = super::acceleration_settings();
    let offers = if options.allow_acceleration && settings.usable() {
        offered_providers(super::editor_gpu())
    } else {
        Vec::new()
    };
    let placement = place_on(source, options, settings, &offers);
    (placement, offers)
}

fn place_on(
    source: &Path,
    options: &SessionOptions,
    settings: super::AccelerationSettings,
    offers: &[ProviderOffer],
) -> Placement {
    super::place(
        options,
        &settings.with_providers(offers, out_of_memory::lookup(source)),
    )
}

fn configure_common_builder(mut builder: SessionBuilder) -> Result<SessionBuilder> {
    builder = builder
        .with_memory_pattern(false)
        .map_err(|error| anyhow::anyhow!("disable ONNX Runtime memory pattern: {error}"))?;
    Ok(builder)
}

/// CPU graph optimization strategy for a session, together with the stable
/// tag mixed into `.ort` cache keys (`OrtCacheEntry::resolve`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CpuGraphOpt {
    Disable,
    BasicNoConstantFolding,
    AllNoConstantFolding,
    All,
}

impl CpuGraphOpt {
    const fn of(options: &SessionOptions) -> Self {
        match options.cpu_fallback_profile {
            CpuFallbackProfile::SamEncoder if quirks::sam_encoder_cpu_needs_unfused_graph() => {
                Self::Disable
            }
            CpuFallbackProfile::UnfoldedWeightsBasic => Self::BasicNoConstantFolding,
            CpuFallbackProfile::UnfoldedWeightsAll => Self::AllNoConstantFolding,
            CpuFallbackProfile::Default | CpuFallbackProfile::SamEncoder => Self::All,
        }
    }

    const fn cache_tag(self) -> &'static str {
        match self {
            Self::Disable => "opt0",
            Self::BasicNoConstantFolding => "opt1-nocf",
            Self::AllNoConstantFolding => "opt3-nocf",
            Self::All => "opt3",
        }
    }
}

/// Physical CPU cores to run desktop CPU inference on: matching physical cores
/// avoids SMT/Hyper-Threading contention on AVX2/AVX-512 SIMD units (measured
/// 10–25% faster than logical threads across Greycard, BiRefNet, Big-LaMa and
/// RF-DETR on a 4c/8t Core i5-1135G7).
fn desktop_cpu_threads() -> usize {
    static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *THREADS.get_or_init(|| {
        let cores = calibraw_core::system_memory::physical_core_count()
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, usize::from))
            .max(1);
        calibraw_core::diagnostics::record(format!(
            "AI desktop CPU sessions: {cores} intra-op threads"
        ));
        cores
    })
}

fn configure_cpu_builder(
    mut builder: SessionBuilder,
    options: &SessionOptions,
) -> Result<SessionBuilder> {
    // Sets `session.set_denormal_as_zero=1` (MXCSR FTZ+DAZ on x86, FPCR FZ on
    // ARM; ONNX Runtime `onnxruntime_session_options_config_keys.h`). Prevents
    // 100x+ x86 microcode penalties on subnormal weights/activations: cut
    // CascadePSP 720x720 CPU time from ~359 s to ~18 s (~20x speedup) with
    // bit-identical outputs (`max_diff = 0`) across all 14 published models.
    builder = builder
        .with_flush_to_zero()
        .map_err(|error| anyhow::anyhow!("enable ONNX Runtime flush-to-zero: {error}"))?;
    match CAPABILITIES.memory {
        MemoryClass::Constrained => {
            // Every model runs beside the RAW preview here, where the system
            // ends apps that grow too large. Bound the thread pool and keep idle
            // threads from spinning. `cpu_provider` decides the arena allocator.
            let sessions = constrained_cpu_sessions();
            builder = builder
                .with_parallel_execution(false)
                .map_err(|error| anyhow::anyhow!("force sequential CPU execution: {error}"))?
                .with_intra_threads(sessions.threads)
                .map_err(|error| anyhow::anyhow!("limit CPU inference threads: {error}"))?
                .with_intra_op_spinning(false)
                .map_err(|error| anyhow::anyhow!("disable CPU thread spinning: {error}"))?
                .with_prepacking(sessions.prepacking)
                .map_err(|error| anyhow::anyhow!("configure CPU weight prepacking: {error}"))?;
        }
        MemoryClass::Standard => {
            builder = builder
                .with_parallel_execution(false)
                .map_err(|error| anyhow::anyhow!("force sequential CPU execution: {error}"))?
                .with_intra_threads(desktop_cpu_threads())
                .map_err(|error| anyhow::anyhow!("limit CPU inference threads: {error}"))?;
        }
    }
    match CpuGraphOpt::of(options) {
        CpuGraphOpt::Disable => {
            builder = builder
                .with_optimization_level(GraphOptimizationLevel::Disable)
                .map_err(|error| {
                    anyhow::anyhow!("disable ONNX CPU graph optimizations: {error}")
                })?;
        }
        CpuGraphOpt::BasicNoConstantFolding => {
            builder = builder
                .with_optimization_level(GraphOptimizationLevel::Level1)
                .map_err(|error| {
                    anyhow::anyhow!("set basic ONNX CPU graph optimizations: {error}")
                })?
                .with_disabled_optimizers("ConstantFolding")
                .map_err(|error| {
                    anyhow::anyhow!("disable ConstantFolding for unfolded weights: {error}")
                })?;
        }
        CpuGraphOpt::AllNoConstantFolding => {
            builder = builder
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|error| anyhow::anyhow!("set full ONNX CPU graph optimizations: {error}"))?
                .with_disabled_optimizers("ConstantFolding")
                .map_err(|error| {
                    anyhow::anyhow!("disable ConstantFolding for unfolded weights: {error}")
                })?;
        }
        CpuGraphOpt::All => {}
    }
    Ok(builder)
}

/// Loads the model at `source`, giving up soon after the job is cancelled.
/// ONNX Runtime asks its load cancellation flag between the steps of a load
/// and before each weight it copies (`IsLoadCancellationFlagSet` in
/// `inference_session.cc` and `session_state_utils.cc`).
fn commit_model(builder: &mut SessionBuilder, source: &Path) -> Result<Session> {
    job_stop::ensure_running()?;
    let canceler = builder.canceler();
    let loaded = job_stop::stoppable(
        || {
            let _ = canceler.cancel();
        },
        || builder.commit_from_file(source),
    );
    job_stop::ensure_running()?;
    loaded.with_context(|| format!("load ONNX model from {}", source.display()))
}

fn build_cpu_session_builder(options: &SessionOptions) -> Result<SessionBuilder> {
    let builder = Session::builder().context("create CPU ONNX Runtime session")?;
    let builder = configure_common_builder(builder)?;
    configure_cpu_builder(builder, options)?
        .with_execution_providers([cpu_provider(options).error_on_failure()])
        .map_err(|error| anyhow::anyhow!("configure ONNX CPU execution provider: {error}"))
}

fn create_cpu_session_inner(
    model: AiModel,
    source: &Path,
    options: &SessionOptions,
) -> Result<Session> {
    // Check before loading: the peak already includes the model's weights.
    ensure_cpu_memory_available(options)?;
    let cache = OrtCacheEntry::resolve(model, source, CpuGraphOpt::of(options).cache_tag());
    if let Some(entry) = &cache {
        if let Some(cached_path) = entry.existing_path() {
            match build_cpu_session_builder(options)
                .and_then(ort_cache::configure_mmap_load)
                .and_then(|mut builder| commit_model(&mut builder, cached_path))
            {
                Ok(session) => return Ok(session),
                Err(error) => {
                    // A cancelled load says nothing about the file.
                    job_stop::ensure_running()?;
                    log::warn!(
                        "AI {}: cached ORT model {} failed to load ({error:#}); rebuilding from ONNX",
                        options.model_name,
                        cached_path.display()
                    );
                    entry.invalidate();
                }
            }
        }
        if entry.may_create() {
            if let Some(pending) = entry.begin_write() {
                let saved = build_cpu_session_builder(options)
                    .and_then(|builder| ort_cache::configure_ort_save(builder, pending.temp_path()))
                    .and_then(|mut builder| commit_model(&mut builder, source));
                match saved {
                    Ok(session) => {
                        pending.finish();
                        return Ok(session);
                    }
                    Err(error) => {
                        job_stop::ensure_running()?;
                        log::warn!(
                            "AI {}: saving ORT cache for {} failed ({error:#}); retrying plain ONNX load",
                            options.model_name,
                            source.display()
                        );
                    }
                }
            }
        }
    }
    let mut builder = build_cpu_session_builder(options)?;
    commit_model(&mut builder, source)
}

fn create_accelerated_session(
    source: &Path,
    options: &SessionOptions,
    offer: &ProviderOffer,
    buffers: GpuBuffers,
) -> Result<Session> {
    let name = offer.provider.name();
    let builder =
        Session::builder().with_context(|| format!("create {name} ONNX Runtime session"))?;
    let builder = configure_common_builder(builder)?;
    let mut builder = with_gpu_provider(builder, offer, buffers, options, super::editor_gpu())?;
    commit_model(&mut builder, source)
}

/// A session during one `FallbackSession::run_with_fallback`, whose runs end
/// soon after the job is cancelled.
pub(crate) struct StoppableRuns<'a> {
    session: &'a mut Session,
    options: &'a RunOptions,
}

impl StoppableRuns<'_> {
    /// `Session::run`, failing when the job is cancelled meanwhile.
    pub(crate) fn run<'i, 'v: 'i, const N: usize>(
        &mut self,
        inputs: impl Into<SessionInputs<'i, 'v, N>>,
    ) -> ort::Result<SessionOutputs<'_>> {
        self.session.run_with_options(inputs, self.options)
    }
}

/// Runs `run` on `session`, ending its inference soon after the job is
/// cancelled. ONNX Runtime asks the terminate flag before each node of the
/// graph and then ends the run on its providers as usual (`RunSince` in
/// `stream_execution_context.cc`, `InferenceSession::RunImpl`), so the session
/// stays usable.
fn run_stoppable<T>(
    session: &mut Session,
    accelerated: bool,
    run: impl FnOnce(&mut StoppableRuns<'_>, bool) -> Result<T>,
) -> Result<T> {
    job_stop::ensure_running()?;
    let options = RunOptions::new().context("create ONNX Runtime run options")?;
    job_stop::stoppable(
        || {
            let _ = options.terminate();
        },
        || {
            let mut runs = StoppableRuns {
                session,
                options: &options,
            };
            run(&mut runs, accelerated)
        },
    )
}

pub(crate) struct FallbackSession {
    session: Session,
    /// The model it runs, which its run times are noted for (`run_times`).
    model: AiModel,
    source: PathBuf,
    options: SessionOptions,
    placement: Placement,
    /// Bytes free on the GPU provider's adapter when the session was placed
    /// on it, where known; `None` on the CPU.
    gpu_free_before: Option<u64>,
    /// The WebGPU errors ONNX Runtime had logged when this GPU session was
    /// created; it is checked against them after each run, so an error
    /// logged after a run returned fails the next one.
    logged_gpu_errors: LoggedGpuErrors,
    /// Records the session while it is loaded on a GPU; `None` on the CPU.
    /// Declared after `session`, so it ends after the session was dropped.
    gpu_record: Option<GpuSessionRecord>,
}

/// RAII guard enabling x86 SSE flush-to-zero (FTZ, MXCSR bit 15) and
/// denormals-are-zero (DAZ, MXCSR bit 6) on the calling thread during a CPU
/// inference call, restoring the previous MXCSR on drop.
///
/// Primary sources:
/// - Intel 64 and IA-32 Architectures Software Developer's Manual, Vol. 1,
///   §10.2.3 (MXCSR Control and Status Register): bit 6 = DAZ (`0x0040`),
///   bit 15 = FTZ (`0x8000`).
/// - ONNX Runtime `session.set_denormal_as_zero=1` sets FTZ+DAZ on its
///   intra-op pool workers (`onnxruntime/core/platform/threadpool.cc`), but
///   leaves the calling thread's MXCSR untouched when executing its partition
///   of parallel ops. On CascadePSP with a real photo mask, that left the
///   calling thread stuck at 98% CPU for >90 s while the 3 ORT workers sat
///   idle at 10%.
struct ScopedDenormalAsZero {
    #[cfg(target_arch = "x86_64")]
    previous_mxcsr: u32,
}

impl ScopedDenormalAsZero {
    fn enter() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            const MXCSR_DAZ: u32 = 1 << 6;
            const MXCSR_FTZ: u32 = 1 << 15;
            let mut prev: u32 = 0;
            // SAFETY: SSE/MXCSR is baseline on x86_64. `stmxcsr`/`ldmxcsr`
            // read and write only the calling thread's MXCSR control register
            // through valid stack slots; `Drop` restores `prev`.
            unsafe {
                std::arch::asm!(
                    "stmxcsr [{slot}]",
                    slot = in(reg) &raw mut prev,
                    options(nostack, preserves_flags),
                );
                let next = prev | MXCSR_DAZ | MXCSR_FTZ;
                std::arch::asm!(
                    "ldmxcsr [{slot}]",
                    slot = in(reg) &raw const next,
                    options(nostack, preserves_flags),
                );
            }
            Self {
                previous_mxcsr: prev,
            }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            Self {}
        }
    }
}

impl Drop for ScopedDenormalAsZero {
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        {
            let prev = self.previous_mxcsr;
            // SAFETY: Restores the calling thread's exact MXCSR saved in
            // `enter` from a valid stack slot.
            unsafe {
                std::arch::asm!(
                    "ldmxcsr [{slot}]",
                    slot = in(reg) &raw const prev,
                    options(nostack, preserves_flags),
                );
            }
        }
    }
}

impl FallbackSession {
    /// Records this session's GPU job while the returned value lives; `None`
    /// for CPU sessions.
    pub(crate) fn record_gpu_job(&self) -> Option<GpuJobRecord> {
        match self.placement {
            Placement::Gpu { provider, .. } => Some(GpuJobRecord::begin(
                self.options.model_name,
                provider.name(),
            )),
            Placement::Cpu { .. } => None,
        }
    }

    pub(crate) fn on_gpu(&self) -> bool {
        matches!(self.placement, Placement::Gpu { .. })
    }

    pub(crate) fn run_device(&self) -> RunDevice {
        if self.on_gpu() {
            RunDevice::Gpu
        } else {
            RunDevice::Cpu
        }
    }

    /// Whether this session is on the CPU only because GPU memory was short,
    /// and the GPU now has room for it, so the next job should get a new
    /// session instead of reusing this one. After running out of memory,
    /// "room" is what `out_of_memory` allows.
    pub(crate) fn gpu_now_fits(&self) -> bool {
        match self.placement {
            Placement::Cpu { reason } if reason.memory_bound() => matches!(
                current_placement(&self.source, &self.options).0,
                Placement::Gpu { .. }
            ),
            _ => false,
        }
    }

    /// Whether this session may stay loaded after its job. A WebGPU session
    /// keeps its peak in cached buffers, so it stays only while its adapter
    /// keeps the margin `place` asked for beside it (`may_stay_loaded`),
    /// which leaves the editor room. CPU sessions may stay. Records why when
    /// it may not.
    pub(crate) fn may_stay_loaded(&self) -> bool {
        let Placement::Gpu { provider, buffers } = self.placement else {
            return true;
        };
        let offer = offered_providers(super::editor_gpu())
            .into_iter()
            .find(|offer| offer.provider == provider);
        let shared_memory = offer.as_ref().is_some_and(|offer| offer.shared_memory);
        let peak = self.options.gpu_peak_for(buffers, shared_memory);
        let free = offer.and_then(|offer| offer.free_memory);
        if super::may_stay_loaded(free, peak) {
            return true;
        }
        calibraw_core::diagnostics::record(format!(
            "AI {}: unloading its {} session after the job, {} MiB of GPU memory free, {} MiB kept free beside it",
            self.options.model_name,
            provider.name(),
            free.unwrap_or_default() / MIB,
            peak.map_or(0, |peak| super::needed_memory(peak) - peak) / MIB
        ));
        false
    }

    /// Runs `run` on this session, and on a CPU session in its place when
    /// its GPU provider fails. Notes how long a run took for the job's run
    /// times (`run_times`), except a run that had to move to the CPU, whose
    /// time includes the failed attempt and the new session. Fails soon after
    /// the job is cancelled, without moving the session.
    pub(crate) fn run_with_fallback<T, F>(&mut self, operation: &str, mut run: F) -> Result<T>
    where
        F: FnMut(&mut StoppableRuns<'_>, bool) -> Result<T>,
    {
        let started = Instant::now();
        let Placement::Gpu { provider, .. } = self.placement else {
            let _ftz = ScopedDenormalAsZero::enter();
            let value = run_stoppable(&mut self.session, false, &mut run);
            drop(_ftz);
            job_stop::ensure_running()?;
            let value = value?;
            run_times::note_run(self.model, RunDevice::Cpu, started.elapsed());
            return Ok(value);
        };
        let result = run_stoppable(&mut self.session, true, &mut run);
        let failure = match GpuFailure::check(operation, result, self.logged_gpu_errors.since()) {
            Ok(value) => {
                out_of_memory::forget(&self.source);
                run_times::note_run(self.model, RunDevice::Gpu, started.elapsed());
                return Ok(value);
            }
            Err(failure) => failure,
        };
        let failed = provider.name();
        let model_name = self.options.model_name;
        let run_failure = RunFailure::of(&failure);
        let gpu_error = failure.into_error();
        let reason = match run_failure {
            RunFailure::StopJob => {
                quarantine_after_device_loss(operation, failed, &gpu_error);
                return Err(gpu_error.context(format!(
                    "{operation} failed on {failed}; the AI job was stopped before CPU fallback"
                )));
            }
            RunFailure::RerunOnCpu(reason) => reason,
        };
        // A run the job's cancellation ended did not fail.
        job_stop::ensure_running()?;
        if reason == CpuReason::OutOfMemory {
            out_of_memory::record(&self.source, self.gpu_free_before);
        }
        log::warn!("{operation} failed on {failed}; rebuilding {model_name} on CPU: {gpu_error:#}");
        calibraw_core::diagnostics::record(format!(
            "AI {model_name}: {failed} inference failed ({reason}); switching to CPU fallback"
        ));

        let cpu_session = create_cpu_session_inner(self.model, &self.source, &self.options)
            .with_context(|| {
                format!(
                    "rebuild {model_name} on CPU after {failed} inference failure: {gpu_error:#}"
                )
            })?;
        self.session = cpu_session;
        self.placement = Placement::Cpu { reason };
        self.gpu_free_before = None;
        self.gpu_record = None;
        publish_status(model_name, self.placement, None);

        log::info!("{model_name} now uses CPU fallback after {failed} runtime failure");
        let _ftz = ScopedDenormalAsZero::enter();
        run_stoppable(&mut self.session, false, &mut run).with_context(|| {
            format!("{operation} failed on {failed} ({gpu_error:#}) and again on CPU fallback")
        })
    }
}

pub(crate) fn create_session_with_fallback(
    model: AiModel,
    source: impl AsRef<Path>,
    options: SessionOptions,
) -> Result<FallbackSession> {
    let source = source.as_ref().to_path_buf();
    let (mut placement, mut offers) = current_placement(&source, &options);
    let mut setup_failures = Vec::new();

    let reason = loop {
        let (provider, buffers) = match placement {
            Placement::Gpu { provider, buffers } => (provider, buffers),
            Placement::Cpu { reason } if setup_failures.is_empty() => break reason,
            Placement::Cpu { .. } => break CpuReason::GpuFailed,
        };
        let offer = take_offer(&mut offers, provider);
        match try_gpu_session(&source, &options, &offer, buffers) {
            Ok((session, logged_gpu_errors, gpu_record)) => {
                let gpu_free_before = offer.free_memory;
                publish_status(options.model_name, placement, offer.adapter);
                return Ok(FallbackSession {
                    session,
                    model,
                    source,
                    options,
                    placement,
                    gpu_free_before,
                    logged_gpu_errors,
                    gpu_record: Some(gpu_record),
                });
            }
            Err(failure) => {
                job_stop::ensure_running()?;
                let name = provider.name();
                let error = failure.error();
                setup_failures.push(format!("{name}: {error:#}"));
                if let SetupFailure::Cpu(reason) = SetupFailure::of(&failure) {
                    if reason == CpuReason::OutOfMemory {
                        out_of_memory::record(&source, offer.free_memory);
                    }
                    log::warn!(
                        "AI {} ran out of GPU memory creating its {name} session; using the CPU for this job: {error:#}",
                        options.model_name
                    );
                    break reason;
                }
                log::warn!(
                    "AI {} could not initialize {name}; trying the next provider: {error:#}",
                    options.model_name
                );
                placement = place_on(&source, &options, super::acceleration_settings(), &offers);
            }
        }
    };

    calibraw_core::diagnostics::record(format!("AI {} creating CPU session", options.model_name));
    let started = std::time::Instant::now();
    let session = create_cpu_session_inner(model, &source, &options).with_context(|| {
        if setup_failures.is_empty() {
            format!("create CPU ONNX session for {}", options.model_name)
        } else {
            format!(
                "create CPU fallback for {} after accelerated providers failed: {}",
                options.model_name,
                setup_failures.join(" | ")
            )
        }
    })?;
    log::info!(
        "AI {} uses CPU for {} ({reason})",
        options.model_name,
        source.display()
    );
    calibraw_core::diagnostics::record(format!(
        "AI {} execution provider: CPU, {reason} (session created in {:.3}s)",
        options.model_name,
        started.elapsed().as_secs_f64()
    ));
    let placement = Placement::Cpu { reason };
    publish_status(options.model_name, placement, None);

    Ok(FallbackSession {
        session,
        model,
        source,
        options,
        placement,
        gpu_free_before: None,
        logged_gpu_errors: LoggedGpuErrors::now(),
        gpu_record: None,
    })
}

/// Removes and returns `provider`'s offer, so a provider that failed is not
/// placed on again.
fn take_offer(offers: &mut Vec<ProviderOffer>, provider: GpuProvider) -> ProviderOffer {
    let index = offers
        .iter()
        .position(|offer| offer.provider == provider)
        .expect("`place` only picks an offered provider");
    offers.remove(index)
}

/// A session on `offer`'s provider, with the WebGPU errors logged before it
/// was created and its record as a loaded model, which takes over from the
/// record of its creation as a job.
fn try_gpu_session(
    source: &Path,
    options: &SessionOptions,
    offer: &ProviderOffer,
    buffers: GpuBuffers,
) -> std::result::Result<(Session, LoggedGpuErrors, GpuSessionRecord), GpuFailure> {
    let name = offer.provider.name();
    let mut memory = match (
        offer.free_memory,
        options.gpu_peak_for(buffers, offer.shared_memory),
    ) {
        (Some(free), Some(peak)) => format!(
            ", {} MiB free, {} MiB needed",
            free / MIB,
            super::needed_memory(peak) / MIB
        ),
        _ => String::new(),
    };
    if buffers == GpuBuffers::Released {
        memory.push_str(", buffers released after use");
    }
    calibraw_core::diagnostics::record(format!(
        "AI {} creating {name} session{memory}",
        options.model_name
    ));
    let started = std::time::Instant::now();
    let _record = GpuJobRecord::begin(options.model_name, name);
    let logged_gpu_errors = LoggedGpuErrors::now();
    // Creating the session uploads the model's weights.
    let created = create_accelerated_session(source, options, offer, buffers);
    let session = GpuFailure::check("creating the session", created, logged_gpu_errors.since())?;
    log::info!(
        "AI {} uses {name} for {}",
        options.model_name,
        source.display()
    );
    calibraw_core::diagnostics::record(format!(
        "AI {} execution provider: {name} (session created in {:.3}s)",
        options.model_name,
        started.elapsed().as_secs_f64()
    ));
    let gpu_record = GpuSessionRecord::begin(options.model_name, name);
    Ok((session, logged_gpu_errors, gpu_record))
}
