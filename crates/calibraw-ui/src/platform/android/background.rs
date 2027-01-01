//! Advances the app's frames while a long task runs and the activity is
//! paused (Home, app-switching, screen off, or a system dialog).
//!
//! eframe and winit only run frames while `CalibRawActivity` is resumed
//! (`onResume`..`onPause`). While the activity is paused and a long task runs,
//! the `calibraw-background` thread runs `CalibRawApp::ui` without drawing so
//! worker results are applied, saved, and followed by the next photo just as
//! in front. When the activity is destroyed (e.g. swiped out of Recents),
//! `WindowApp::on_exit` stops the background thread and exits the app cleanly.
//!
//! Only one of the two threads runs a frame at a time: `calibraw_ffi::in_front`
//! turns true before the first resumed frame and false after the last paused
//! frame. The background thread checks it while holding `state` and keeps the
//! lock for the whole frame; eframe's frames take `state` first.

use crate::app::CalibRawApp;
use eframe::egui_wgpu::RenderState;
use eframe::{egui, wgpu};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The least time between two frames without a window. The app asks for one
/// every 50 to 80 ms while a task runs, which only smooths its progress bar.
const MIN_FRAME_INTERVAL: Duration = Duration::from_millis(100);
/// The most time between them, as a worker that finished has no way to wake
/// the thread.
const MAX_FRAME_INTERVAL: Duration = Duration::from_millis(500);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing sees what a panic left behind: one while the app is locked ends
    // the process before the lock is released (`Session::with_state`).
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The app and what its frames need while the activity is alive.
pub(super) struct Session {
    ctx: egui::Context,
    task_running: Arc<AtomicBool>,
    state: Mutex<State>,
    wake: Arc<Wake>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

struct State {
    /// `None` once the activity has exited.
    app: Option<CalibRawApp>,
    /// The device and the egui renderer, which holds every texture.
    render_state: RenderState,
    /// When egui's time was 0, so that it goes on while paused.
    time_zero: Instant,
}

/// Wakes the `calibraw-background` thread.
#[derive(Default)]
struct Wake {
    /// Counts the wake-ups, so that none is missed before the wait.
    count: Mutex<u64>,
    changed: Condvar,
}

impl Wake {
    fn count(&self) -> u64 {
        *lock(&self.count)
    }

    fn notify(&self) {
        *lock(&self.count) += 1;
        self.changed.notify_all();
    }

    /// Waits for a wake-up after `seen`, `timeout` at most.
    fn wait(&self, seen: u64, timeout: Option<Duration>) {
        let count = lock(&self.count);
        let unchanged = |count: &mut u64| *count == seen;
        match timeout {
            Some(timeout) => drop(
                self.changed
                    .wait_timeout_while(count, timeout, unchanged)
                    .unwrap_or_else(PoisonError::into_inner),
            ),
            None => drop(
                self.changed
                    .wait_while(count, unchanged)
                    .unwrap_or_else(PoisonError::into_inner),
            ),
        }
    }
}

/// What the thread does next.
enum Next {
    /// Another frame after this time.
    Frame(Duration),
    /// Nothing until it is woken.
    Idle,
    /// The activity has exited.
    End,
}

impl Session {
    /// Wraps `app` for `eframe` and starts the `calibraw-background` thread.
    /// Without the thread the app still works, but only while resumed.
    pub(super) fn start(
        app: CalibRawApp,
        ctx: &egui::Context,
        render_state: &RenderState,
        task_running: Arc<AtomicBool>,
    ) -> WindowApp {
        let session = Arc::new(Self {
            ctx: ctx.clone(),
            task_running,
            state: Mutex::new(State {
                app: Some(app),
                render_state: render_state.clone(),
                time_zero: Instant::now(),
            }),
            wake: Arc::default(),
            thread: Mutex::new(None),
        });
        let wake = Arc::clone(&session.wake);
        calibraw_ffi::set_in_front_listener(Some(Box::new(move || wake.notify())));
        let running = Arc::clone(&session);
        match std::thread::Builder::new()
            .name("calibraw-background".to_owned())
            .spawn(move || running.run())
        {
            Ok(handle) => *lock(&session.thread) = Some(handle),
            Err(error) => log::error!("could not start the background thread: {error}"),
        }
        WindowApp { session }
    }

    /// Locks the state for `work`. If `work` panics, the process ends before
    /// the other thread can lock it: the app may have stopped halfway through a
    /// change, which another frame could save.
    fn with_state<T>(&self, work: impl FnOnce(&mut State) -> T) -> T {
        let mut state = lock(&self.state);
        // Declared after `state`, so it drops first, with the lock still held.
        let _abort_on_panic = AbortOnPanic;
        work(&mut state)
    }

    /// Stops the background thread and runs `CalibRawApp::on_exit`.
    fn exit(&self) {
        calibraw_ffi::set_in_front_listener(None);
        let app = self.with_state(|state| state.app.take());
        self.wake.notify();
        if let Some(handle) = lock(&self.thread).take() {
            let _ = handle.join();
        }
        if let Some(mut app) = app {
            eframe::App::on_exit(&mut app);
        }
        calibraw_core::diagnostics::flush();
    }

    /// The `calibraw-background` thread, which ends with the activity.
    fn run(&self) {
        loop {
            let seen = self.wake.count();
            match self.advance() {
                Next::Frame(after) => self.wake.wait(seen, Some(after)),
                Next::Idle => self.wake.wait(seen, None),
                Next::End => return,
            }
        }
    }

    fn advance(&self) -> Next {
        self.with_state(|state| {
            if state.app.is_none() {
                return Next::End;
            }
            // Read under the lock; see the module's documentation.
            if calibraw_ffi::in_front() {
                return Next::Idle;
            }
            if self.task_running.load(Ordering::Acquire) {
                return Next::Frame(self.run_frame(state));
            }
            Next::Idle
        })
    }

    /// Runs one frame of the app and draws nothing. Returns when the next is
    /// due.
    fn run_frame(&self, state: &mut State) -> Duration {
        let State {
            app: Some(app),
            render_state,
            time_zero,
        } = state
        else {
            return MAX_FRAME_INTERVAL;
        };
        // The window's last input without its events, so the layout stays.
        let mut input = self.ctx.input(|input| input.raw.clone());
        input.events.clear();
        input.hovered_files.clear();
        input.dropped_files.clear();
        // Nobody sees this frame, and the pause can come before the window
        // loses the focus. Messages wait for the focus (`ui/announcements.rs`).
        input.focused = false;
        input.time = Some(time_zero.elapsed().as_secs_f64());
        // The constructor eframe has for running an app without a window; the
        // app reads the render state alone from it.
        let mut frame = eframe::Frame::_new_kittest();
        frame.wgpu_render_state = Some(render_state.clone());
        let mut output = self
            .ctx
            .run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame));
        apply_textures(&mut output.textures_delta, render_state);
        // Drawing a frame would do both: hand over the texture uploads, and
        // run the callbacks of finished GPU work. If the device was lost, the
        // next frame recovers (`CalibRawApp::handle_gpu_device_loss`): one
        // here while the task runs, otherwise the window's first.
        render_state.queue.submit(std::iter::empty());
        if let Err(error) = calibraw_gpu::poll_device(&render_state.device, wgpu::PollType::Poll) {
            log::warn!("could not poll the GPU without a window: {error}");
        }
        output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(MAX_FRAME_INTERVAL, |viewport| viewport.repaint_delay)
            .clamp(MIN_FRAME_INTERVAL, MAX_FRAME_INTERVAL)
    }
}

/// Uploads the textures a frame changed and frees those it dropped, as
/// egui-wgpu's `Painter::paint_and_update_textures` does around drawing it.
fn apply_textures(delta: &mut egui::TexturesDelta, render_state: &RenderState) {
    let mut renderer = render_state.renderer.write();
    for (id, images) in delta.set.drain() {
        for image in images {
            // A part of a texture whose upload the window never got to draw.
            if !image.is_whole() && renderer.texture(&id).is_none() {
                continue;
            }
            renderer.update_texture(&render_state.device, &render_state.queue, id, &image);
        }
    }
    for id in delta.free.drain() {
        renderer.free_texture(&id);
    }
}

/// Ends the process if it is dropped by a panic, on either thread that runs the
/// app. android-activity 0.6.1 does not: `rust_glue_entry` in its
/// `native_activity/glue.rs` catches a panic of `android_main` and finishes the
/// activity, but the process lives on, where the `calibraw-background` thread
/// would go on with the app.
pub(super) struct AbortOnPanic;

impl Drop for AbortOnPanic {
    fn drop(&mut self) {
        if std::thread::panicking() {
            calibraw_core::diagnostics::flush();
            std::process::abort();
        }
    }
}

/// What eframe runs for the activity: forwards to the shared [`Session`].
pub(super) struct WindowApp {
    session: Arc<Session>,
}

impl eframe::App for WindowApp {
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.session.with_state(|state| {
            if let Some(app) = state.app.as_mut() {
                app.save(storage);
            }
        });
    }

    // Runs before every frame; waits for any background frame that is still
    // finishing.
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.session.with_state(|state| {
            if let Some(time) = input
                .time
                .and_then(|time| Duration::try_from_secs_f64(time).ok())
            {
                state.time_zero = Instant::now().checked_sub(time).unwrap_or(state.time_zero);
            }
            if let Some(app) = state.app.as_mut() {
                app.raw_input_hook(ctx, input);
            }
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.session.with_state(|state| {
            if let Some(app) = state.app.as_mut() {
                app.ui(ui, frame);
            }
        });
    }

    fn on_exit(&mut self) {
        self.session.exit();
    }
}
