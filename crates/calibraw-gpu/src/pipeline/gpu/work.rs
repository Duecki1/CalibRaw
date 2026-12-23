//! GPU work cut into submissions that each run for a short time.
//!
//! A driver ends work that keeps the GPU busy too long in one piece: Adreno
//! resets the device when one submission runs for about two seconds, Mali
//! stops a job after a few. The UI's frames also wait behind whatever was
//! submitted before them. How long a pass runs depends on the GPU, the photo
//! and the edit, so it is measured rather than assumed per device:
//!
//! - A stage is encoded through a [`WorkEncoder`], which closes a command
//!   buffer (a *chunk*) whenever the passes in it are expected to run for
//!   [`CHUNK_TARGET`] ([`PREVIEW_CHUNK_TARGET`] where the UI's frames wait
//!   behind them), and submits each chunk as it closes.
//! - A pass expected to run longer on its own is dispatched in bands of
//!   workgroup rows, one chunk each. Its entry point adds the band's first
//!   row to its invocation (`dispatch_id` in common.wgsl), so the pass
//!   writes the same texels whatever its bands.
//! - A pass that was never measured runs in bands of [`PROBE_WORKGROUPS`].
//! - The scene bake's passes ([`WorkEncoder::dispatch_whole`]) take no bands,
//!   and its shadow faces ([`WorkEncoder::draw_rows`]) are drawn in ranges of
//!   mesh rows. Both are measured and share chunks like any other pass.
//! - Every chunk's time is measured when the GPU reports it done and kept
//!   per pass for the process ([`Costs`]).
//!
//! On a fast GPU a stage stays one submission, as before; a slow one gets as
//! many as its speed requires.

use super::program_compile::ProgramDemand;
use super::resources::{dispatch_compute, GpuBudgetReservation};
use super::wait::{wait_for_submission, GpuWait};
use crate::stage_timing::{self, StageTiming};
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The GPU time one submission is sized for. A twentieth of the shortest
/// driver limit known (Adreno's two seconds), because an estimate is only
/// corrected after a chunk ran longer than expected.
pub(super) const CHUNK_TARGET: Duration = Duration::from_millis(100);

/// The GPU time one submission of a preview is sized for while a worker renders
/// it. A UI frame waits for the submission the GPU runs, so this is how far a
/// dragged control falls behind the pointer: two frames of a 60 Hz screen. The
/// extra waits made renders 8% slower on a Mali-G52, and 16 ms made them 15%
/// slower there and up to 50% on a Mali-G710.
pub(super) const PREVIEW_CHUNK_TARGET: Duration = Duration::from_millis(33);

/// `target`, or `CALIBRAW_GPU_CHUNK_MS` milliseconds (fractions allowed),
/// which makes a fast GPU cut its work like a slow one to check that bands
/// render the same picture.
fn chunk_target(target: Duration) -> Duration {
    static FORCED: OnceLock<Option<Duration>> = OnceLock::new();
    FORCED
        .get_or_init(|| {
            std::env::var("CALIBRAW_GPU_CHUNK_MS")
                .ok()
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|milliseconds| *milliseconds > 0.0)
                .map(|milliseconds| Duration::from_secs_f64(milliseconds / 1_000.0))
        })
        .unwrap_or(target)
}

/// The workgroups in one band of a pass that was never measured: 16,000
/// pixels at 8x8 invocations. The slowest pass seen (X-Trans homogeneity on
/// an Adreno 830) needs over 4 microseconds per pixel, which lost the device
/// with bands of half a megapixel.
const PROBE_WORKGROUPS: u64 = 256;

/// Workgroups in one band on Mali-G68 r38p1. With an 8192 workgroup limit
/// the driver stops a 127x64 capture-deconvolution band during export; 2048
/// keeps preview drags and exports stable with practically the same
/// interaction latency as 4096.
const MALI_R38P1_WORKGROUPS: u64 = 2048;

/// A chunk that took this many times its estimate raises the estimates of
/// its passes.
const RAISE_ABOVE: f64 = 1.5;

/// Chunks reported done within this time of each other finished before the
/// same poll, so only their sum is known.
const SAME_POLL: Duration = Duration::from_millis(1);

/// Chunks that finished before one poll within this time have their
/// estimates lowered to their sum. Above it the sum says too little about
/// each pass: a later, larger render regroups them.
const LOWER_BELOW: Duration = Duration::from_millis(25);

/// The vertices in one range of a draw that was never measured: as many
/// shader invocations as a probe band has ([`PROBE_WORKGROUPS`]).
const PROBE_VERTICES: u64 = PROBE_WORKGROUPS * 64;

/// The invocation rows of a workgroup of every banded pass.
const WORKGROUP_ROWS: u32 = 8;

/// The bytes of `DispatchBand` in common.wgsl.
const BAND_BYTES: u64 = 16;

/// How a program's dispatches are measured and cut.
#[derive(Clone, Copy, Debug)]
pub(super) struct PassWork {
    /// Identifies the program's entry point in [`Costs`].
    key: u64,
    /// Whether the entry point adds the band's first row to its invocation.
    banded: bool,
    /// Driver-specific execution bound, independent of timing estimates.
    max_band_workgroups: u64,
    /// A worker must finish this band before queueing another
    /// ([`Pacing::Bands`]).
    pace_each_band: bool,
}

/// Conservative execution bound shared by banded processing and export geometry.
/// This identifies the measured driver, rather than imposing its workaround on all Mali GPUs.
pub(super) fn driver_workgroup_limit(adapter: &wgpu::AdapterInfo) -> Option<u64> {
    // SM-A336B and Xiaomi 11T, Mali-G68/Mali-G77 MC9 r32p1: adaptive bands
    // lose the device during X100V export. Limiting recalculation alone moves
    // the failure to homogeneity; limiting Markesteijn still leaves large
    // finish/NR submissions. Keep every band conservative on that driver,
    // without changing shader arithmetic.
    //
    // SM-X510 (Galaxy Tab S9 FE), Mali-G68 r38p1: adaptive bands lose the
    // device in the high-resolution RAW preview and in export capture
    // deconvolution. An 8192 workgroup limit still drops the device on export
    // (127x64 capture passes); 2048-workgroup bands stay stable at the same
    // drag latency as 4096 and with a small export-time cost.
    let limited = adapter.backend == wgpu::Backend::Vulkan
        && adapter.vendor == 0x13b5
        && (adapter.name == "Mali-G68" || adapter.name == "Mali-G77 MC9");
    if !limited {
        return None;
    }
    if adapter.driver_info.contains("r32p1") {
        return Some(PROBE_WORKGROUPS);
    }
    if adapter.driver_info.contains("r38p1") {
        return Some(MALI_R38P1_WORKGROUPS);
    }
    None
}

/// Workgroups in one dispatch of a pass that submits outside `WorkEncoder` and bounds its own
/// rectangles (export geometry and output finishing): [`driver_workgroup_limit`] where it
/// applies, one megapixel of 8x8 workgroups otherwise.
pub(super) fn separate_dispatch_workgroups(adapter: &wgpu::AdapterInfo) -> u32 {
    driver_workgroup_limit(adapter).map_or(16_384, |limit| limit as u32)
}

/// Submits `encoder`, one bounded dispatch of a pass outside `WorkEncoder`, records it as
/// `description` for device-loss diagnostics and waits for it, so the next dispatch may reuse
/// its parameters and the GPU never holds more than one. `operation` names it in errors.
pub(super) fn submit_and_wait(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: wgpu::CommandEncoder,
    operation: &str,
    description: String,
    wait: GpuWait<'_>,
) -> anyhow::Result<()> {
    use super::wait::GpuWaitError;
    let submission = submit_tracked(queue, encoder, description);
    wait_for_submission(device, &submission, operation, wait).map_err(|error| match error {
        GpuWaitError::Poll(error) => anyhow::anyhow!("GPU poll failed during {operation}: {error}"),
        GpuWaitError::Stopped { waited } => {
            anyhow::anyhow!("{operation} stopped after {} s", waited.as_secs())
        }
        GpuWaitError::LimitReached { waited } => {
            anyhow::anyhow!("{operation} did not finish within {} s", waited.as_secs())
        }
    })
}

/// Submits `encoder`, one bounded dispatch of a pass outside `WorkEncoder`, and records it as
/// `description` for device-loss diagnostics until the GPU reports it done. The caller waits
/// for the returned submission before it submits another dispatch of the pass.
pub(super) fn submit_tracked(
    queue: &wgpu::Queue,
    encoder: wgpu::CommandEncoder,
    description: String,
) -> wgpu::SubmissionIndex {
    let submitted = Instant::now();
    let tracked = InFlight::begin(description, submitted);
    let submission = queue.submit(Some(encoder.finish()));
    queue.on_submitted_work_done(move || tracked.finish(submitted.elapsed()));
    submission
}

/// Identifies entry point `entry` in [`Costs`].
fn cost_key(entry: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    entry.hash(&mut hasher);
    hasher.finish()
}

impl PassWork {
    /// The work of entry point `entry`, banded when its shader says so
    /// ([`super::shaders::entry_reads_dispatch_band`]).
    pub(super) fn for_entry(device: &wgpu::Device, entry: &str) -> Self {
        let adapter = device.adapter_info();
        let pace_each_band = entry == "gather_defocus"
            && adapter.backend == wgpu::Backend::Vulkan
            && adapter.vendor == 0x13b5
            && adapter.device == 0x74021000;
        // On the Redmi BXM-8-256 two 48x5 map bands finished, then the
        // adaptive 48x26 dispatch stalled until the driver reset the GPU.
        let max_band_workgroups = if entry == "build_styled_glow_map_level"
            && adapter.backend == wgpu::Backend::Vulkan
            && adapter.vendor == 0x1010
            && adapter.device == 0x35010101
            && adapter.driver_info == "25.1@6715691"
        {
            PROBE_WORKGROUPS
        } else if pace_each_band {
            // On the M11 cheap empty blur bins trained the estimator to send
            // 63 x 94 groups at once. An occupied bin then held presentation
            // for seconds. A typical fitted row here has 63 groups.
            64
        } else {
            driver_workgroup_limit(&adapter).unwrap_or(u64::MAX)
        };
        Self {
            key: cost_key(entry),
            banded: super::shaders::entry_reads_dispatch_band(entry),
            max_band_workgroups,
            pace_each_band,
        }
    }

    /// The same entry point compiled as another program (an effect set, a
    /// demosaic variant), which has its own cost.
    fn variant(self, variant: u64) -> u64 {
        self.key ^ variant.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    }
}

/// Horizontal step (in pixels, 4 workgroups of 8) between precomputed X-origin
/// slabs in [`DispatchBands`] for bounded export tile dispatches.
const REGION_X_STEP: u32 = 32;
/// Number of non-zero X-origin slabs (covering origins 32..=512 px).
const REGION_X_SLABS: u32 = 16;

/// Sub-rectangle of a 2D image pass to dispatch, in workgroup coordinates.
#[derive(Clone, Copy, Debug)]
pub(super) struct DispatchRect {
    /// 0 for `origin.x = 0`, or `1..=REGION_X_SLABS` for `origin.x = x_slab * 32`.
    x_slab: u32,
    columns: u32,
    row_start: u32,
    rows: u32,
}

/// The first rows (and optional X-origin slabs for export tiles) a band can
/// start at, one uniform per band entry, bound with a dynamic offset as
/// `dispatch_band` (common.wgsl). Immutable after creation so concurrent
/// submissions and overlapping export tiles never race on it.
pub(super) struct DispatchBands {
    buffer: wgpu::Buffer,
    /// Bytes between two entries.
    stride: u32,
    entries: u32,
    /// Rows per non-zero X-origin slab (0 when bounded X slabs are not allocated).
    region_rows: u32,
    _reservation: GpuBudgetReservation,
}

impl DispatchBands {
    /// Cover every supported 2D texture grid, including effect maps larger
    /// than the source image and padded pyramid levels. Bind groups retain
    /// this buffer, so its capacity cannot grow when an effect is enabled.
    /// `region_rows` reserves immutable X-origin slabs (for export tiles) up
    /// to that many workgroup rows; pass 0 for previews.
    pub(super) fn new(device: &wgpu::Device, region_rows: u32) -> anyhow::Result<Self> {
        let stride = device
            .limits()
            .min_uniform_buffer_offset_alignment
            .max(BAND_BYTES as u32);
        let entries = device
            .limits()
            .max_texture_dimension_2d
            .div_ceil(WORKGROUP_ROWS)
            .max(1);
        let region_rows = region_rows.min(entries);
        let total_entries = u64::from(entries) + u64::from(REGION_X_SLABS) * u64::from(region_rows);
        let reservation = GpuBudgetReservation::acquire_bytes(
            device,
            "dispatch band origins",
            u64::from(stride) * total_entries,
        )?;
        let mut bytes = vec![0u8; stride as usize * total_entries as usize];
        for row in 0..entries as usize {
            let origin = [0u32, row as u32 * WORKGROUP_ROWS, 0, 0];
            let offset = row * stride as usize;
            bytes[offset..offset + BAND_BYTES as usize]
                .copy_from_slice(bytemuck::cast_slice(&origin));
        }
        if region_rows > 0 {
            for slab in 1..=REGION_X_SLABS {
                let origin_x = slab * REGION_X_STEP;
                let base_entry = entries as usize + (slab - 1) as usize * region_rows as usize;
                for row in 0..region_rows as usize {
                    let origin = [origin_x, row as u32 * WORKGROUP_ROWS, 0, 0];
                    let offset = (base_entry + row) * stride as usize;
                    bytes[offset..offset + BAND_BYTES as usize]
                        .copy_from_slice(bytemuck::cast_slice(&origin));
                }
            }
        }
        let buffer = super::resources::create_initialized_buffer(
            device,
            "calibraw dispatch bands",
            &bytes,
            wgpu::BufferUsages::UNIFORM,
        );
        Ok(Self {
            buffer,
            stride,
            entries,
            region_rows,
            _reservation: reservation,
        })
    }

    pub(super) fn binding(&self, binding: u32) -> wgpu::BindGroupEntry<'_> {
        wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &self.buffer,
                offset: 0,
                size: wgpu::BufferSize::new(BAND_BYTES),
            }),
        }
    }

    /// Computes a [`DispatchRect`] covering tile-local pixel rectangle
    /// `[rx, ry, rw, rh]` inside a `width`×`height` image.
    pub(super) fn rect_for(
        &self,
        [rx, ry, rw, rh]: [u32; 4],
        width: u32,
        height: u32,
    ) -> DispatchRect {
        let x_start = rx.min(width);
        let x_end = rx.saturating_add(rw).min(width);
        let y_start = ry.min(height);
        let y_end = ry.saturating_add(rh).min(height);
        if x_start >= x_end || y_start >= y_end {
            return DispatchRect {
                x_slab: 0,
                columns: 0,
                row_start: 0,
                rows: 0,
            };
        }
        let y0_wg = y_start / WORKGROUP_ROWS;
        let y1_wg = y_end.div_ceil(WORKGROUP_ROWS);
        let x_slab = if self.region_rows > 0 && y1_wg <= self.region_rows {
            (x_start / REGION_X_STEP).min(REGION_X_SLABS)
        } else {
            0
        };
        let origin_x = x_slab * REGION_X_STEP;
        // Banded image passes use 8×8 workgroups (`WORKGROUP_ROWS` wide and high).
        let columns = x_end.saturating_sub(origin_x).div_ceil(WORKGROUP_ROWS);
        DispatchRect {
            x_slab,
            columns,
            row_start: y0_wg,
            rows: y1_wg.saturating_sub(y0_wg),
        }
    }

    /// The dynamic offset of the band starting at workgroup row `row` in `x_slab`.
    fn offset(&self, row: u32, x_slab: u32) -> Option<u32> {
        if x_slab == 0 {
            (row < self.entries).then(|| row * self.stride)
        } else if x_slab <= REGION_X_SLABS && row < self.region_rows {
            let entry = self.entries + (x_slab - 1) * self.region_rows + row;
            Some(entry * self.stride)
        } else {
            None
        }
    }
}

/// The layout entry of `dispatch_band` (common.wgsl).
pub(super) fn dispatch_band_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: wgpu::BufferSize::new(BAND_BYTES),
        },
        count: None,
    }
}

/// Part of a pass in a chunk.
#[derive(Clone, Copy)]
struct Share {
    key: u64,
    /// The workgroups dispatched, or the vertices of a draw.
    workgroups: u64,
}

impl Share {
    /// How long the share is expected to run; `None` when its program was
    /// never measured.
    fn estimate(self) -> Option<Duration> {
        costs()
            .per_workgroup(self.key)
            .map(|nanoseconds| Duration::from_nanos((nanoseconds * self.workgroups as f64) as u64))
    }
}

/// A draw without vertex buffers whose image does not depend on the order of
/// its primitives, cut between rows of vertices ([`WorkEncoder::draw_rows`]).
pub(super) struct RowDraw<'a> {
    /// The render pass and the draw's cost.
    pub(super) label: &'static str,
    pub(super) pipeline: &'a wgpu::RenderPipeline,
    pub(super) bind_group: &'a wgpu::BindGroup,
    /// The depth target, cleared to 0 first.
    pub(super) target: &'a wgpu::TextureView,
    /// Edge of the square viewport at the target's origin.
    pub(super) viewport: u32,
    pub(super) rows: u32,
    pub(super) row_vertices: u32,
    pub(super) instance: u32,
}

/// One compute pass of the processing pipeline: group 0 is the pass's own
/// bind group, 1 the scene-tone uniforms with the dispatch band, 2 the
/// effects uniforms.
pub(super) struct PassDispatch<'a> {
    pub(super) label: &'a str,
    pub(super) pipeline: &'a wgpu::ComputePipeline,
    pub(super) bind_groups: [&'a wgpu::BindGroup; 3],
    pub(super) workgroups: [u32; 3],
    /// The band origins bound in group 1.
    pub(super) bands: &'a DispatchBands,
    /// Optional sub-rectangle to dispatch for banded 2D passes.
    pub(super) region: Option<DispatchRect>,
    pub(super) work: PassWork,
    /// Which program of the entry point `pipeline` is; 0 for its only one.
    pub(super) variant: u64,
}

/// Maximum submitted processing chunks per pipeline, across stages and repaints.
/// wgpu keeps the command pool of every encoder that was ever alive at the
/// same time and never frees it, and a pool holds command buffers in batches
/// of 16 (about 2.5 MB of GPU memory on Adreno), so the number alive together
/// has to stay small. Encoding a whole stage first left 5,000 command buffers
/// (800 MB) behind after one export, and the driver then failed to allocate.
const MAX_IN_FLIGHT: usize = 12;

/// When an encoder waits for the GPU, besides at [`MAX_IN_FLIGHT`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pacing {
    /// Never: the UI thread.
    None,
    /// Whenever a chunk's worth of work is outstanding, which a worker thread
    /// does so that the UI's frames reach the GPU between its chunks.
    Chunks,
    /// Also after each band of a pass that asks for it
    /// ([`PassWork::pace_each_band`]).
    Bands,
}

/// Where a [`WorkEncoder`]'s chunks go.
enum Target<'a> {
    /// Each chunk is submitted when it closes.
    Queue {
        queue: &'a wgpu::Queue,
        submissions: &'a Mutex<VecDeque<wgpu::SubmissionIndex>>,
        pacing: Pacing,
    },
    /// Nothing is submitted: one command buffer that is dropped, to compile
    /// the programs a stage uses.
    Discard,
}

/// The rows of `left`, expected to run for `rest`, that run for at most
/// `target`; at least one.
fn fitting_rows(left: u32, rest: Duration, target: Duration) -> u32 {
    if rest <= target {
        return left;
    }
    let share = target.as_secs_f64() / rest.as_secs_f64();
    ((f64::from(left) * share) as u32).clamp(1, left)
}

/// The rows of `left` that hold `probe` units of work, `per_row` in each; at
/// least one.
fn probe_rows(probe: u64, per_row: u64, left: u32) -> u32 {
    u32::try_from(probe / per_row.max(1))
        .unwrap_or(u32::MAX)
        .clamp(1, left)
}

/// Encodes a stage as chunks and submits each as soon as it is closed.
/// Commands other than passes go to the open chunk through `Deref`, in order
/// with the passes.
pub(super) struct WorkEncoder<'a> {
    device: &'a wgpu::Device,
    target: Target<'a>,
    /// The GPU time one chunk is sized for.
    chunk_target: Duration,
    label: &'static str,
    encoder: wgpu::CommandEncoder,
    open: Vec<Share>,
    open_description: String,
    /// The estimate of the open chunk; `None` with an unmeasured pass.
    open_estimate: Option<Duration>,
    /// The estimate of what was submitted since the last wait.
    outstanding: Duration,
    /// For an encoder that only collects the programs its passes would use
    /// ([`Self::collecting`]); its passes encode nothing.
    demands: Option<Vec<ProgramDemand>>,
}

impl Deref for WorkEncoder<'_> {
    type Target = wgpu::CommandEncoder;

    fn deref(&self) -> &wgpu::CommandEncoder {
        &self.encoder
    }
}

impl DerefMut for WorkEncoder<'_> {
    fn deref_mut(&mut self) -> &mut wgpu::CommandEncoder {
        &mut self.encoder
    }
}

impl<'a> WorkEncoder<'a> {
    /// A stage whose chunks go to `queue`, each sized for `chunk` of GPU time
    /// ([`CHUNK_TARGET`] or [`PREVIEW_CHUNK_TARGET`]).
    pub(super) fn new(
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        label: &'static str,
        submissions: &'a Mutex<VecDeque<wgpu::SubmissionIndex>>,
        pacing: Pacing,
        chunk: Duration,
    ) -> Self {
        Self {
            chunk_target: chunk_target(chunk),
            ..Self::with_target(
                device,
                Target::Queue {
                    queue,
                    submissions,
                    pacing,
                },
                label,
            )
        }
    }

    /// A stage that is encoded and dropped ([`Target::Discard`]).
    pub(super) fn discarded(device: &'a wgpu::Device, label: &'static str) -> Self {
        Self::with_target(device, Target::Discard, label)
    }

    /// A stage whose passes are not encoded: each notes the program it would
    /// use ([`Self::program_demands`]), for compiling them before the stage
    /// is encoded (`program_compile`). Other commands are encoded and dropped
    /// as with [`Self::discarded`].
    pub(super) fn collecting(device: &'a wgpu::Device, label: &'static str) -> Self {
        Self {
            demands: Some(Vec::new()),
            ..Self::discarded(device, label)
        }
    }

    /// Where a pass notes its program instead of encoding, for an encoder
    /// that collects them ([`Self::collecting`]).
    pub(super) fn program_demands(&mut self) -> Option<&mut Vec<ProgramDemand>> {
        self.demands.as_mut()
    }

    /// The programs the passes noted ([`Self::collecting`]).
    pub(super) fn into_program_demands(self) -> Vec<ProgramDemand> {
        self.demands.unwrap_or_default()
    }

    fn with_target(device: &'a wgpu::Device, target: Target<'a>, label: &'static str) -> Self {
        Self {
            device,
            target,
            chunk_target: chunk_target(CHUNK_TARGET),
            label,
            encoder: Self::begin(device, label),
            open: Vec::new(),
            open_description: String::new(),
            open_estimate: Some(Duration::ZERO),
            outstanding: Duration::ZERO,
            demands: None,
        }
    }

    fn begin(device: &wgpu::Device, label: &'static str) -> wgpu::CommandEncoder {
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) })
    }

    /// Closes the open chunk and submits it, so what is encoded next is its
    /// own submission.
    pub(super) fn cut(&mut self) {
        self.cut_chunk(false);
    }

    fn cut_chunk(&mut self, wait_if_paced: bool) {
        if matches!(self.target, Target::Discard) || crate::gpu_errors::device_was_lost() {
            return;
        }
        let encoder = std::mem::replace(&mut self.encoder, Self::begin(self.device, self.label));
        self.submit_chunk(encoder, wait_if_paced);
    }

    /// Submits `encoder`, which holds the open chunk.
    fn submit_chunk(&mut self, encoder: wgpu::CommandEncoder, wait_if_paced: bool) {
        // A failed pacing wait may have published terminal device loss.
        // Do not submit the rest of this stage to an invalid device; its
        // readback and the UI's recovery report the original failure.
        if crate::gpu_errors::device_was_lost() {
            return;
        }
        let shares = std::mem::take(&mut self.open);
        let description = std::mem::take(&mut self.open_description);
        let estimate = self.open_estimate.replace(Duration::ZERO);
        let Target::Queue {
            queue,
            submissions,
            pacing,
        } = self.target
        else {
            return;
        };
        // Serialize admission and submission for this graph. Completion and
        // device-loss callbacks do not take this lock.
        let mut pending = submissions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pending.len() == MAX_IN_FLIGHT {
            if !self.wait_for_chunk(&pending[0], "GPU work in flight") {
                return;
            }
            pending.pop_front();
        }
        if crate::gpu_errors::device_was_lost() {
            return;
        }
        let submission = queue.submit(Some(encoder.finish()));
        if !shares.is_empty() {
            self.outstanding += estimate.unwrap_or(self.chunk_target);
            let submitted = Instant::now();
            let in_flight = InFlight::begin(description, submitted);
            queue.on_submitted_work_done(move || {
                let ran = costs().chunk_done(&shares, estimate, submitted, Instant::now());
                in_flight.finish(ran);
            });
        }
        if pacing != Pacing::None && (wait_if_paced || self.outstanding >= self.chunk_target) {
            if self.wait_for_chunk(&submission, "paced GPU work") {
                pending.clear();
                self.outstanding = Duration::ZERO;
            }
        } else {
            pending.push_back(submission);
        }
    }

    /// A required wait that fails ends processing on this device. Continuing
    /// would either exceed the limit or present a partially rendered stage.
    fn wait_for_chunk(&self, submission: &wgpu::SubmissionIndex, operation: &str) -> bool {
        match wait_for_submission(self.device, submission, operation, GpuWait::Limited) {
            Ok(()) => true,
            Err(error) => {
                crate::gpu_errors::report_device_failure(format!("{operation}: {error:?}"));
                false
            }
        }
    }

    /// Closes the open chunk unless work expected to run for `estimate` fits
    /// into it.
    fn make_room(&mut self, estimate: Option<Duration>) {
        let fits = matches!(
            (self.open_estimate, estimate),
            (Some(open), Some(next)) if open + next <= self.chunk_target
        );
        if !fits && !self.open.is_empty() {
            self.cut();
        }
    }

    /// Counts work just encoded, `description` for diagnostics, toward the
    /// open chunk.
    fn add_share(
        &mut self,
        share: Share,
        estimate: Option<Duration>,
        description: std::fmt::Arguments<'_>,
    ) {
        self.open.push(share);
        if !self.open_description.is_empty() {
            self.open_description.push_str(", ");
        }
        let _ = self.open_description.write_fmt(description);
        self.open_estimate = match (self.open_estimate, estimate) {
            (Some(open), Some(next)) => Some(open + next),
            _ => None,
        };
    }

    /// Encodes a pass of a shader that reads no dispatch band (the scene
    /// bake), so it is one dispatch however long it runs. `label` is its
    /// entry point.
    pub(super) fn dispatch_whole(
        &mut self,
        label: &str,
        pipeline: &wgpu::ComputePipeline,
        bind_group: &wgpu::BindGroup,
        workgroups: [u32; 3],
    ) {
        let share = Share {
            key: cost_key(label),
            workgroups: workgroups.map(u64::from).iter().product(),
        };
        if share.workgroups == 0 || crate::gpu_errors::device_was_lost() {
            return;
        }
        let estimate = share.estimate();
        self.make_room(estimate);
        dispatch_compute(
            &mut self.encoder,
            label,
            pipeline,
            &[bind_group],
            workgroups,
        );
        let [columns, rows, layers] = workgroups;
        self.add_share(
            share,
            estimate,
            format_args!("{label} {columns}x{rows}x{layers}"),
        );
        if estimate.is_none() {
            self.cut();
        }
    }

    /// Encodes `draw`, in ranges of its rows where it is expected to run
    /// longer than a chunk as a whole. Every range after the first
    /// keeps the depth of the ones before it, so the target ends the same
    /// whatever its ranges.
    pub(super) fn draw_rows(&mut self, draw: &RowDraw<'_>) {
        let key = cost_key(draw.label);
        let share = |rows: u32| Share {
            key,
            workgroups: u64::from(rows) * u64::from(draw.row_vertices),
        };
        let cuts = !matches!(self.target, Target::Discard);
        let mut row = 0;
        while row < draw.rows {
            if crate::gpu_errors::device_was_lost() {
                return;
            }
            let left = draw.rows - row;
            let range = if cuts {
                match share(left).estimate() {
                    Some(rest) => fitting_rows(left, rest, self.chunk_target),
                    None => probe_rows(PROBE_VERTICES, u64::from(draw.row_vertices), left),
                }
            } else {
                left
            };
            let estimate = share(range).estimate();
            self.make_room(estimate);
            self.encode_draw(draw, row..row + range);
            self.add_share(
                share(range),
                estimate,
                format_args!("{} rows {row}..{}", draw.label, row + range),
            );
            if range < draw.rows || estimate.is_none() {
                self.cut();
            }
            row += range;
        }
    }

    fn encode_draw(&mut self, draw: &RowDraw<'_>, rows: std::ops::Range<u32>) {
        let timestamps = stage_timing::next_pass(draw.label);
        let load = if rows.start == 0 {
            wgpu::LoadOp::Clear(0.0)
        } else {
            wgpu::LoadOp::Load
        };
        let mut pass = self.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(draw.label),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: draw.target,
                depth_ops: Some(wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: timestamps
                .as_ref()
                .map(stage_timing::PassTimestamps::render_writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(draw.pipeline);
        pass.set_bind_group(0, draw.bind_group, &[]);
        let edge = draw.viewport as f32;
        pass.set_viewport(0.0, 0.0, edge, edge, 0.0, 1.0);
        pass.draw(
            rows.start * draw.row_vertices..rows.end * draw.row_vertices,
            draw.instance..draw.instance + 1,
        );
    }

    /// Encodes `pass`, in bands where it is expected to run longer than a
    /// chunk as a whole. Each band is sized from what is known
    /// when it is encoded, so a pass measured while its first bands ran
    /// takes the rest in bands of the right size.
    pub(super) fn dispatch(&mut self, pass: PassDispatch<'_>) {
        let [mut columns, mut rows, layers] = pass.workgroups;
        let (x_slab, row_start) = match pass.region {
            Some(rect) if pass.work.banded => {
                columns = rect.columns;
                rows = rect.rows;
                (rect.x_slab, rect.row_start)
            }
            _ => (0, 0),
        };
        if columns == 0 || rows == 0 || layers == 0 {
            return;
        }
        let key = pass.work.variant(pass.variant);
        let row_workgroups = u64::from(columns) * u64::from(layers);
        let banded = pass.work.banded && !matches!(self.target, Target::Discard);

        let row_end = row_start + rows;
        let mut row = row_start;
        while row < row_end {
            if crate::gpu_errors::device_was_lost() {
                return;
            }
            // Every banded grid is a 2D texture bounded by the device limit
            // used to allocate the table. Never enlarge a band to hide a
            // missing origin: that would bypass both execution bounds.
            let offset = pass
                .bands
                .offset(row, x_slab)
                .expect("dispatch band table covers every supported 2D texture row");
            let left = row_end - row;
            let share = |band_rows: u32| Share {
                key,
                workgroups: row_workgroups * u64::from(band_rows),
            };
            let mut band = if banded {
                match share(left).estimate() {
                    Some(rest) => fitting_rows(left, rest, self.chunk_target),
                    None => probe_rows(PROBE_WORKGROUPS, row_workgroups, left),
                }
            } else {
                left
            };
            if banded {
                let limit = (pass.work.max_band_workgroups / row_workgroups).max(1);
                band = band.min(u32::try_from(limit).unwrap_or(u32::MAX));
            }
            let band_estimate = share(band).estimate();
            let whole_pass = row == row_start && band == rows;
            // A band is a chunk of its own; whole passes share a chunk until
            // it reaches the target.
            // A driver-bounded band on a worker must also bound the queue
            // ahead of presentation, even if a previous band was empty.
            let paced_band = banded
                && pass.work.pace_each_band
                && matches!(
                    self.target,
                    Target::Queue {
                        pacing: Pacing::Bands,
                        ..
                    }
                );
            let fits = !paced_band
                && match (self.open_estimate, band_estimate) {
                    (Some(open), Some(band)) => whole_pass && open + band <= self.chunk_target,
                    _ => false,
                };
            if !fits && !self.open.is_empty() {
                self.cut();
            }
            self.encode_band(&pass, offset, [columns, band, layers]);
            self.add_share(
                share(band),
                band_estimate,
                format_args!("{} {columns}x{band}x{layers}", pass.label),
            );
            if paced_band || !whole_pass || band_estimate.is_none() {
                self.cut_chunk(paced_band);
            }
            row += band;
        }
    }

    fn encode_band(&mut self, pass: &PassDispatch<'_>, band_offset: u32, workgroups: [u32; 3]) {
        let timestamps = stage_timing::next_pass(pass.label);
        let mut compute = self
            .encoder
            .begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(pass.label),
                timestamp_writes: timestamps
                    .as_ref()
                    .map(stage_timing::PassTimestamps::writes),
            });
        compute.set_pipeline(pass.pipeline);
        compute.set_bind_group(0, pass.bind_groups[0], &[]);
        compute.set_bind_group(1, pass.bind_groups[1], &[band_offset]);
        compute.set_bind_group(2, pass.bind_groups[2], &[]);
        compute.dispatch_workgroups(workgroups[0], workgroups[1], workgroups[2]);
    }

    /// Submits the last chunk. `timing` timed the stage's passes.
    pub(super) fn submit(mut self, timing: Option<StageTiming>) {
        if crate::gpu_errors::device_was_lost() {
            return;
        }
        let pending = stage_timing::resolve(timing, &mut self.encoder);
        let encoder = std::mem::replace(&mut self.encoder, Self::begin(self.device, self.label));
        self.submit_chunk(encoder, false);
        if let Some(pending) = pending {
            pending.report();
        }
    }
}

/// A chunk that ran at most this long ([`CostState::chunk_done`]'s bound)
/// or longer is recorded in diagnostics with its passes.
const SLOW_CHUNK: Duration = Duration::from_millis(500);

/// A chunk the GPU has not reported done.
pub(super) struct InFlight {
    id: u64,
}

struct InFlightChunk {
    id: u64,
    description: String,
    submitted: Instant,
}

fn in_flight() -> std::sync::MutexGuard<'static, Vec<InFlightChunk>> {
    static IN_FLIGHT: Mutex<Vec<InFlightChunk>> = Mutex::new(Vec::new());
    // Entries are added and removed whole.
    IN_FLIGHT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl InFlight {
    pub(super) fn begin(description: String, submitted: Instant) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        calibraw_core::diagnostics::trace(format!(
            "GPU chunk submit id={id} thread={:?}: {description}",
            std::thread::current().id(),
        ));
        in_flight().push(InFlightChunk {
            id,
            description,
            submitted,
        });
        Self { id }
    }

    /// Forgets the chunk, which ran for at most `ran`.
    pub(super) fn finish(self, ran: Duration) {
        let chunk = {
            let mut chunks = in_flight();
            chunks
                .iter()
                .position(|chunk| chunk.id == self.id)
                .map(|index| chunks.remove(index))
        };
        if let Some(chunk) = chunk {
            calibraw_core::diagnostics::trace(format!(
                "GPU chunk complete id={} elapsed_upper_ms={:.1}: {}",
                chunk.id,
                ran.as_secs_f64() * 1_000.0,
                chunk.description,
            ));
            if ran >= SLOW_CHUNK {
                calibraw_core::diagnostics::record(format!(
                    "GPU chunk ran up to {:.0} ms: {}",
                    ran.as_secs_f64() * 1_000.0,
                    chunk.description
                ));
            }
        }
    }
}

/// The chunks the GPU has not reported done, oldest first, for the record of
/// a lost device: "submitted 2140 ms ago: xtrans_markesteijn_homogeneity
/// 229x36x1".
pub(crate) fn in_flight_summary() -> Option<String> {
    let chunks = in_flight();
    if chunks.is_empty() {
        return None;
    }
    let now = Instant::now();
    let mut summary = String::new();
    for chunk in chunks.iter().take(8) {
        if !summary.is_empty() {
            summary.push_str("; ");
        }
        let _ = write!(
            summary,
            "submitted {:.0} ms ago: {}",
            now.saturating_duration_since(chunk.submitted).as_secs_f64() * 1_000.0,
            chunk.description
        );
    }
    if chunks.len() > 8 {
        let _ = write!(summary, "; and {} more", chunks.len() - 8);
    }
    Some(summary)
}

/// What the GPU needs per workgroup of each program, measured from the
/// chunks it finished.
///
/// The GPU reports a chunk done when the device is next polled, so a chunk's
/// time is only bounded: it ran between the poll before the previous report
/// and this one. Estimates are those upper bounds. They rise when a chunk
/// takes [`RAISE_ABOVE`] times its estimate and fall to a smaller bound, so
/// an error makes submissions shorter than needed, not longer.
struct Costs {
    state: Mutex<CostState>,
}

#[derive(Default)]
struct CostState {
    /// Nanoseconds per workgroup, by [`PassWork::variant`].
    per_workgroup: HashMap<u64, f64>,
    /// When the last chunk was reported done.
    last_done: Option<Instant>,
    /// When the last chunk of the group before the current one was reported.
    previous_group_done: Option<Instant>,
    /// The earliest the current group's work can have started.
    group_floor: Option<Instant>,
    group_started: Option<Instant>,
    /// The chunks reported done by the same poll as the last one.
    group: Vec<Share>,
}

fn costs() -> &'static Costs {
    static COSTS: OnceLock<Costs> = OnceLock::new();
    COSTS.get_or_init(|| Costs {
        state: Mutex::default(),
    })
}

impl Costs {
    fn lock(&self) -> std::sync::MutexGuard<'_, CostState> {
        // Every update leaves the table usable, so a panic elsewhere cannot
        // leave it half written.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn per_workgroup(&self, key: u64) -> Option<f64> {
        self.lock().per_workgroup.get(&key).copied()
    }

    fn chunk_done(
        &self,
        shares: &[Share],
        estimate: Option<Duration>,
        submitted: Instant,
        now: Instant,
    ) -> Duration {
        self.lock().chunk_done(shares, estimate, submitted, now)
    }
}

impl CostState {
    fn chunk_done(
        &mut self,
        shares: &[Share],
        estimate: Option<Duration>,
        submitted: Instant,
        now: Instant,
    ) -> Duration {
        let same_poll = self
            .last_done
            .is_some_and(|last| now.saturating_duration_since(last) <= SAME_POLL);
        if !same_poll {
            self.close_group();
            // The work of this group started after the chunk before it
            // finished, which was after the poll that reported the group
            // before that.
            self.group_floor = self.previous_group_done;
            self.previous_group_done = self.last_done;
            self.group_started = None;
        }
        self.last_done = Some(now);
        let started = self
            .group_floor
            .map_or(submitted, |floor| floor.max(submitted));
        self.group_started.get_or_insert(started);
        let ran = now.saturating_duration_since(started);
        let bound = ran.as_nanos() as f64;

        // A chunk that ran longer than expected: its passes cost more than
        // was known, in unknown shares.
        if let Some(estimate) = estimate {
            let estimate = estimate.as_nanos() as f64;
            if estimate > 0.0 && bound > estimate * RAISE_ABOVE {
                let scale = bound / estimate;
                for key in distinct_keys(shares) {
                    if let Some(cost) = self.per_workgroup.get_mut(&key) {
                        *cost *= scale;
                    }
                }
            }
        }
        // No pass of the chunk took longer than the chunk.
        for share in shares {
            let limit = bound / share.workgroups.max(1) as f64;
            self.per_workgroup
                .entry(share.key)
                .and_modify(|cost| *cost = cost.min(limit))
                .or_insert(limit);
        }
        self.group.extend_from_slice(shares);
        ran
    }

    /// Lowers the estimates of a group that finished quickly to its total
    /// time: together its chunks took no longer.
    fn close_group(&mut self) {
        let group = std::mem::take(&mut self.group);
        let (Some(started), Some(done)) = (self.group_started, self.last_done) else {
            return;
        };
        let total = done.saturating_duration_since(started);
        if group.is_empty() || total > LOWER_BELOW {
            return;
        }
        let estimate: f64 = group
            .iter()
            .filter_map(|share| {
                self.per_workgroup
                    .get(&share.key)
                    .map(|cost| cost * share.workgroups as f64)
            })
            .sum();
        // A total below the clock's resolution says nothing.
        let total = total.as_nanos().max(100_000) as f64;
        if estimate > total {
            let scale = total / estimate;
            for key in distinct_keys(&group) {
                if let Some(cost) = self.per_workgroup.get_mut(&key) {
                    *cost *= scale;
                }
            }
        }
    }
}

fn distinct_keys(shares: &[Share]) -> Vec<u64> {
    let mut keys: Vec<u64> = shares.iter().map(|share| share.key).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}
