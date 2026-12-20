//! Compiling the programs of the open edit's export while the editor is idle,
//! so that the export does not wait for the driver's compiler.
//!
//! Once the open photo and its edit have been still for [`IDLE_BEFORE_WARMUP`]
//! and no open, preview or export work is pending, one background thread
//! compiles the programs exporting the photo with that edit uses
//! (`compile_export_programs`). Programs the edit does not use are never
//! compiled ahead: an optional effect's compile has crashed native drivers.
//!
//! Constrained devices start it only while the Export tab is open.
//!
//! The job runs at the OS's normal priority, as it runs only at idle. Each
//! photo and edit revision starts it once.

use super::*;
use crate::luts::ResolvedLook;
use crate::pipeline::{compile_export_programs, GpuProgramPrewarm, ProgramEdits};
use std::sync::atomic::{AtomicBool, Ordering};

/// How long the photo and its edit stay unchanged before programs compile.
const IDLE_BEFORE_WARMUP: Duration = Duration::from_secs(1);

/// The photo (its address) and edit revision a warm-up compiles for.
type WarmupKey = (usize, u64);

/// See the module docs.
#[derive(Default)]
pub(crate) struct ProgramWarmup {
    /// The photo and edit revision last compiled for.
    compiled_for: Option<WarmupKey>,
    /// The photo and edit revision waiting for the idle time, and since when.
    waiting: Option<(WarmupKey, Instant)>,
    /// While a warm-up thread runs; the thread sets it when it ends.
    running: Option<Arc<AtomicBool>>,
}

/// What the warm-up thread compiles, captured on the UI thread.
struct WarmupJob {
    device: wgpu::Device,
    queue: wgpu::Queue,
    prewarm: Arc<GpuProgramPrewarm>,
    raw: Arc<LoadedRaw>,
    exposure: ExposureParams,
    geometry: GeometryTransform,
    masks: MaskStack,
    look: Option<ResolvedLook>,
}

impl CalibRawApp {
    /// Starts the warm-up for the open photo and edit once they have been
    /// still for [`IDLE_BEFORE_WARMUP`] with no other work pending (module
    /// docs).
    pub(in crate::app) fn warm_programs_at_idle(&mut self, frame: &eframe::Frame) {
        let (Some(raw), Some(prewarm), Some(render_state)) = (
            self.develop.loaded_raw.as_ref(),
            self.export.gpu_prewarm.as_ref(),
            frame.wgpu_render_state(),
        ) else {
            return;
        };
        let key = (Arc::as_ptr(raw) as usize, self.edit_commit_revision());
        let warmup = &mut self.export.program_warmup;
        if let Some(finished) = &warmup.running {
            // The thread requests a frame when it ends.
            if !finished.load(Ordering::Acquire) {
                return;
            }
            warmup.running = None;
        }
        if warmup.compiled_for == Some(key) {
            return;
        }
        // Constrained devices warm up only while the Export tab is open, as
        // they compiled export programs ahead before: a graph built while an
        // edit renders on their fitted worker competes for little memory.
        if self.caps().constrained_memory()
            && self.ui.sidebar_tab != crate::app::develop_state::SidebarTab::Export
        {
            self.export.program_warmup.waiting = None;
            return;
        }
        let warmup = &mut self.export.program_warmup;
        let now = Instant::now();
        let since = match warmup.waiting {
            Some((waiting, since)) if waiting == key => since,
            _ => {
                warmup.waiting = Some((key, now));
                now
            }
        };
        let idle = now.saturating_duration_since(since);
        let busy = self.develop.running_load.is_some()
            || self.preview.processing_pending()
            || self.export.task.is_some()
            || crate::app::interaction::pointer_engaged(&self.egui_ctx);
        if busy {
            // Start the idle interval when foreground work stops. Once an
            // old deadline expires, requesting its remainder (zero) spins
            // the event loop for the rest of a slider drag or export.
            warmup.waiting = Some((key, now));
            self.egui_ctx.request_repaint_after(IDLE_BEFORE_WARMUP);
            return;
        }
        if idle < IDLE_BEFORE_WARMUP {
            self.egui_ctx
                .request_repaint_after(IDLE_BEFORE_WARMUP.saturating_sub(idle));
            return;
        }
        let job = WarmupJob {
            device: render_state.device.clone(),
            queue: render_state.queue.clone(),
            prewarm: Arc::clone(prewarm),
            raw: Arc::clone(raw),
            exposure: self.develop.exposure,
            geometry: self.develop.geometry,
            masks: self.masks.stack.clone(),
            look: self.look_for_export().ok().flatten(),
        };
        let finished = Arc::new(AtomicBool::new(false));
        let thread_finished = Arc::clone(&finished);
        let repaint = self.egui_ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("calibraw-program-warmup".to_owned())
            .spawn(move || {
                // A panic still ends the job, so the next edit starts another.
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run())).is_err() {
                    calibraw_core::diagnostics::record("GPU program warm-up panicked");
                }
                thread_finished.store(true, Ordering::Release);
                repaint.request_repaint();
            });
        let warmup = &mut self.export.program_warmup;
        warmup.compiled_for = Some(key);
        warmup.waiting = None;
        match spawned {
            Ok(_) => warmup.running = Some(finished),
            Err(error) => calibraw_core::diagnostics::record(format!(
                "GPU program warm-up thread could not start: {error}"
            )),
        }
    }
}

impl WarmupJob {
    fn run(self) {
        let WarmupJob {
            device,
            queue,
            prewarm,
            raw,
            exposure,
            geometry,
            masks,
            look,
        } = self;
        let started = Instant::now();
        let result = compile_export_programs(
            &device,
            &queue,
            &prewarm,
            &raw,
            ProgramEdits {
                exposure: &exposure,
                masks: &masks,
                geometry,
                look: look.as_ref(),
                full_dimensions: None,
            },
        );
        calibraw_core::diagnostics::record(match result {
            Ok(()) => format!(
                "Export programs of the open edit compiled ahead in {:.3}s",
                started.elapsed().as_secs_f64()
            ),
            Err(error) => format!("Export programs could not be compiled ahead: {error:#}"),
        });
    }
}
