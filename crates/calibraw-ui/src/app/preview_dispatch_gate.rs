//! At most one batch of preview GPU work in flight.
//!
//! Each frame dispatches the pending preview stages. On a GPU slower than
//! the display, frames would queue work faster than it runs: the preview
//! falls behind the slider, and the UI's own frames wait behind the queue.
//! The gate closes when a frame submits preview work and opens once the GPU
//! has finished everything submitted until then. Meanwhile edits only update
//! the target parameters, so the next batch renders the newest ones and no
//! obsolete render is ever queued.
//!
//! The gate also times the batches it waits for, which tells how fast the GPU
//! is at the size the preview is rendered (`median_latency_ms`), and whether
//! the UI's frames would wait too long behind them (`holds_up_frames`).

use super::CalibRawApp;
use crate::pipeline::{GpuParams, LoadedRaw};
use eframe::{egui, wgpu};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The batches the median is taken over.
const LATENCY_WINDOW: usize = 5;
/// Fewer samples than this say nothing: the first batches of a session also
/// wait for shader programs to compile.
const MIN_LATENCY_SAMPLES: usize = 3;

/// Batches with a median above this go to a worker, which leaves the GPU to
/// the UI's frames in between: more than two frames of a 60 Hz screen, behind
/// which a dragged control visibly trails the pointer. A batch of the UI thread
/// is timed when the next frame polls the device, so one of up to two frames
/// counts as 33.3 ms and the next longer one as 50 ms; this lies between them.
const HOLDS_UP_FRAMES_ABOVE_MS: f32 = 40.0;

/// A median below this lets the UI thread render the batches again. The gap
/// covers what a worker adds to them, its thread and the pauses between its
/// submissions, and keeps a drag from switching back and forth.
const HOLDS_UP_FRAMES_BELOW_MS: f32 = 20.0;

/// The kinds of batch that are timed: all but `Batch::Other`.
const TIMED_BATCH_KINDS: usize = 3;

/// How long a batch took.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BatchTime {
    /// From the request until the picture was there.
    pub elapsed: Duration,
    /// The part of `elapsed` that went into rendering. A worker's steps also
    /// wait for the UI thread's next frame to hand the graph on, which is no
    /// load on the GPU and would make any batch look slow.
    pub rendering: Duration,
}

impl BatchTime {
    /// A batch that was rendered in one go.
    pub(crate) fn uninterrupted(elapsed: Duration) -> Self {
        Self {
            elapsed,
            rendering: elapsed,
        }
    }
}

/// The last few batch times, in milliseconds.
#[derive(Debug, Default)]
struct LatencyWindow {
    samples: [f32; LATENCY_WINDOW],
    /// [`BatchTime::rendering`] of the same batches.
    rendering: [f32; LATENCY_WINDOW],
    len: usize,
    next: usize,
    /// Every batch timed so far.
    total: u64,
    /// See [`PreviewDispatchGate::holds_up_frames`].
    holds_up_frames: bool,
}

impl LatencyWindow {
    fn record(&mut self, time: BatchTime) {
        self.samples[self.next] = time.elapsed.as_secs_f32() * 1_000.0;
        self.rendering[self.next] = time.rendering.as_secs_f32() * 1_000.0;
        self.next = (self.next + 1) % LATENCY_WINDOW;
        self.len = (self.len + 1).min(LATENCY_WINDOW);
        self.total += 1;
        if let Some(median) = self.median_of(&self.rendering) {
            self.holds_up_frames = median > HOLDS_UP_FRAMES_ABOVE_MS
                || (self.holds_up_frames && median >= HOLDS_UP_FRAMES_BELOW_MS);
        }
    }

    fn median(&self) -> Option<f32> {
        self.median_of(&self.samples)
    }

    /// The median, which one slow batch (a shader compiling, a window moving)
    /// does not move, once there are enough samples.
    fn median_of(&self, samples: &[f32; LATENCY_WINDOW]) -> Option<f32> {
        if self.len < MIN_LATENCY_SAMPLES {
            return None;
        }
        let mut sorted = *samples;
        let sorted = &mut sorted[..self.len];
        sorted.sort_by(f32::total_cmp);
        Some(sorted[sorted.len() / 2])
    }
}

/// Which batches a time belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Batch {
    /// The fitted preview at the size it is shown.
    Fitted,
    /// The reduced preview shown while a control is dragged.
    Interactive,
    /// A zoomed-in update: the crop at the size it is shown, with whatever
    /// else the edit made necessary.
    Detail,
    /// Anything else: the navigation graph, a build.
    Other,
}

#[derive(Clone, Debug)]
pub(crate) struct PreviewDispatchGate {
    open: Arc<AtomicBool>,
    compiling_edit: Arc<AtomicBool>,
    /// The windows of the timed kinds (`Batch::window`).
    latency: Arc<Mutex<[LatencyWindow; TIMED_BATCH_KINDS]>>,
}

impl Default for PreviewDispatchGate {
    fn default() -> Self {
        Self {
            open: Arc::new(AtomicBool::new(true)),
            compiling_edit: Arc::default(),
            latency: Arc::default(),
        }
    }
}

/// Release the slot even if the worker unwinds or fails to start. Back off
/// on failure so a system short on threads does not spin trying to start one.
struct EditCompile {
    running: Arc<AtomicBool>,
    repaint: egui::Context,
    finished: bool,
}

impl Drop for EditCompile {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        if self.finished {
            self.repaint.request_repaint();
        } else {
            self.repaint.request_repaint_after(Duration::from_secs(1));
        }
    }
}

impl CalibRawApp {
    /// Whether this thread may render `params` in a graph of `raw`: the driver
    /// compiles a program the first time an edit needs it (Saturation, Texture,
    /// Dehaze, ...), which takes from tenths of a second to seconds and would
    /// freeze the dragged control, and on Android the pause callback, which
    /// waits for this thread. Until then the caller leaves its stage pending: a
    /// worker compiles, and the frame it requests rechecks the latest edit.
    pub(super) fn edit_programs_ready(&self, params: &GpuParams, raw: &LoadedRaw) -> bool {
        let Some(template) = self.preview.program_template.as_ref() else {
            return true;
        };
        let Some(compile) = template.pending_edit_programs(params, raw) else {
            return true;
        };
        let running = &self.preview.dispatch_gate.compiling_edit;
        if !running.swap(true, Ordering::AcqRel) {
            let job = EditCompile {
                running: Arc::clone(running),
                repaint: self.egui_ctx.clone(),
                finished: false,
            };
            if let Err(error) = std::thread::Builder::new()
                .name("calibraw-preview-compile".to_owned())
                .spawn(move || {
                    let mut job = job;
                    compile();
                    job.finished = true;
                })
            {
                log::error!("Could not start preview program compilation: {error}");
            }
        }
        false
    }
}

impl PreviewDispatchGate {
    /// Whether a worker compiles programs a pending stage waits for
    /// (`CalibRawApp::edit_programs_ready`).
    pub(super) fn compiling_edit(&self) -> bool {
        self.compiling_edit.load(Ordering::Acquire)
    }

    /// Whether the previous batch has finished, so the next may be submitted.
    /// Polls `device` without blocking first: wgpu reports finished work only
    /// when the device is maintained, and an idle app submits nothing else.
    pub(crate) fn poll_open(&self, device: &wgpu::Device) -> bool {
        if !self.open.load(Ordering::Acquire) {
            // A failed poll means a lost device, which cannot render the
            // preview anyway; `gpu_recovery` restarts the app where it can.
            let _ = calibraw_gpu::poll_device(device, wgpu::PollType::Poll);
        }
        self.open.load(Ordering::Acquire)
    }

    /// Closes the gate until the GPU has finished the work submitted to
    /// `queue` so far; then it opens and requests a frame of `repaint`, which
    /// submits the next batch. The time the batch took joins the latency
    /// window of its kind. It is seen when the device is next polled, so it is
    /// accurate to about a frame.
    pub(crate) fn close_until_idle(
        &self,
        queue: &wgpu::Queue,
        repaint: &egui::Context,
        batch: Batch,
        started: Instant,
    ) {
        self.open.store(false, Ordering::Release);
        let open = Arc::clone(&self.open);
        let latency = Arc::clone(&self.latency);
        let repaint = repaint.clone();
        queue.on_submitted_work_done(move || {
            if let Some(window) = Self::window(batch) {
                latency
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)[window]
                    .record(BatchTime::uninterrupted(started.elapsed()));
            }
            open.store(true, Ordering::Release);
            repaint.request_repaint();
        });
    }

    /// Notes the time of a batch a worker rendered, which this gate did not
    /// wait for.
    pub(crate) fn record_worker_render(&self, batch: Batch, time: BatchTime) {
        if let Some(window) = Self::window(batch) {
            self.latency
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)[window]
                .record(time);
        }
    }

    fn window(batch: Batch) -> Option<usize> {
        match batch {
            Batch::Fitted => Some(0),
            Batch::Interactive => Some(1),
            Batch::Detail => Some(2),
            Batch::Other => None,
        }
    }

    /// How many batches of `batch` have finished since the graph was installed.
    pub(crate) fn completed(&self, batch: Batch) -> u64 {
        Self::window(batch).map_or(0, |window| {
            self.latency
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)[window]
                .total
        })
    }

    /// One expensive sharp render can justify reducing the next drag before
    /// enough samples accumulate to move the median. Cheap outliers still
    /// need confirmation from the median before leaving reduced mode.
    pub(crate) fn drag_latency_ms(&self, batch: Batch, engage_above_ms: f32) -> Option<f32> {
        let windows = self
            .latency
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let window = &windows[Self::window(batch)?];
        let last = window.samples[(window.next + LATENCY_WINDOW - 1) % LATENCY_WINDOW];
        if window.len > 0 && last > engage_above_ms {
            Some(last)
        } else {
            window.median()
        }
    }

    /// Whether a batch of this kind keeps the GPU busy for so long that the
    /// UI's frames, which run behind it, fall behind the pointer. Such a batch
    /// is rendered on a worker, in pieces the frames get between. `Other` never
    /// does: it is not timed.
    pub(crate) fn holds_up_frames(&self, batch: Batch) -> bool {
        Self::window(batch).is_some_and(|window| {
            self.latency
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)[window]
                .holds_up_frames
        })
    }

    /// The replacement graph has a different workload. A callback for the
    /// old graph still opens the shared gate but writes to its old windows.
    pub(crate) fn forget_timings(&mut self) {
        self.latency = Arc::default();
    }

    /// The median time of the last batches of `batch` in milliseconds, or
    /// `None` before there are enough (or for `Other`, which is not timed).
    pub(crate) fn median_latency_ms(&self, batch: Batch) -> Option<f32> {
        let window = Self::window(batch)?;
        self.latency
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[window]
            .median()
    }
}
