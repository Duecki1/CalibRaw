//! Compiling GPU programs while the editor is idle, so that neither an export
//! nor a newly enabled effect waits for the driver's compiler.
//!
//! Once the open photo and its edit have been still for [`IDLE_BEFORE_WARMUP`]
//! and no open, preview or export work is pending, one background thread
//! compiles, in turn:
//!
//! 1. the programs exporting the photo with its edit uses
//!    (`compile_export_programs`);
//! 2. where the fitted preview renders on the UI thread (all but constrained
//!    devices, which render it on a worker), every program of the preview's
//!    template (`TemplatePrograms::Every`). Until then the fitted preview
//!    renders a change that would compile on its worker
//!    (`delegate_fitted_render`);
//! 3. after an update, when the driver compiles every program anew, the
//!    programs most edits use for previews and exports
//!    (`TemplatePrograms::Common`, both work formats).
//!
//! Constrained devices start it only while the Export tab is open.
//!
//! The job runs at the OS's normal priority: it runs only at idle, one program
//! at a time on one thread, and stops between programs when another photo
//! opens. Each photo and edit revision starts it once.

use super::*;
use crate::luts::ResolvedLook;
use crate::pipeline::{
    compile_export_programs, GpuProgramPrewarm, ProgramEdits, RawGpuProgramTemplate,
    TemplatePrograms,
};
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
    running: Option<RunningWarmup>,
}

struct RunningWarmup {
    photo: usize,
    /// Set by the thread when it ends.
    finished: Arc<AtomicBool>,
    /// Stops the thread between programs.
    cancelled: Arc<AtomicBool>,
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
    /// The fitted preview's programs, where it renders on the UI thread.
    preview: Option<RawGpuProgramTemplate>,
    cancelled: Arc<AtomicBool>,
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
        if let Some(running) = &warmup.running {
            if running.photo != key.0 {
                running.cancelled.store(true, Ordering::Release);
            }
            // The thread requests a frame when it ends.
            if !running.finished.load(Ordering::Acquire) {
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
        let busy = self.develop.load_receiver.is_some()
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
        let cancelled = Arc::new(AtomicBool::new(false));
        let job = WarmupJob {
            device: render_state.device.clone(),
            queue: render_state.queue.clone(),
            prewarm: Arc::clone(prewarm),
            raw: Arc::clone(raw),
            exposure: self.develop.exposure,
            geometry: self.develop.geometry,
            masks: self.masks.stack.clone(),
            look: self.look_for_export().ok().flatten(),
            preview: self
                .preview
                .program_template
                .clone()
                .filter(|_| !self.caps().constrained_memory()),
            cancelled: Arc::clone(&cancelled),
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
            Ok(_) => {
                warmup.running = Some(RunningWarmup {
                    photo: key.0,
                    finished,
                    cancelled,
                });
            }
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
            preview,
            cancelled,
        } = self;
        let cancelled = || cancelled.load(Ordering::Acquire);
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
            },
        );
        calibraw_core::diagnostics::record(match result {
            Ok(()) => format!(
                "Export programs of the open edit compiled ahead in {:.3}s",
                started.elapsed().as_secs_f64()
            ),
            Err(error) => format!("Export programs could not be compiled ahead: {error:#}"),
        });
        // The photo is not needed further; another may be opening.
        drop((raw, masks, look));
        if let Some(preview) = &preview {
            compile_template(preview, TemplatePrograms::Every, &cancelled, "preview");
        }
        if cancelled() || !prewarm.common_programs_due() {
            return;
        }
        for template in prewarm.templates() {
            compile_template(&template, TemplatePrograms::Common, &cancelled, "common");
        }
        if !cancelled() {
            prewarm.note_common_programs_compiled();
        }
    }
}

/// Compiles `which` programs of `template` and records what it did.
fn compile_template(
    template: &RawGpuProgramTemplate,
    which: TemplatePrograms,
    cancelled: &dyn Fn() -> bool,
    name: &str,
) {
    let started = Instant::now();
    let compiled = template.compile_programs(which, cancelled);
    if compiled > 0 {
        calibraw_core::diagnostics::record(format!(
            "{compiled} {name} GPU programs compiled ahead in {:.3}s",
            started.elapsed().as_secs_f64()
        ));
    }
}
