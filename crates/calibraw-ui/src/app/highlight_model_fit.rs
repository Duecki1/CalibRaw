//! Fitting the open photo's highlight model off the UI thread.
//!
//! Highlight reconstruction reads a model measured from the full source and
//! fitted to the white balance ([`LoadedRaw::prime_highlight_model`]). A new
//! white balance refits it from cached sensor statistics, a few milliseconds
//! on a desktop for a 33 MP photo; a new black point, highlight clip or AI
//! denoise setting first measures every photosite again. Every preview, crop
//! and proxy shares the source's cache and would do that work on the UI
//! thread when it misses, so preview dispatch waits for
//! [`HighlightModelFit::ready`] and a worker fills the cache meanwhile. The
//! previews keep their last frame until then.
//!
//! One fit runs at a time. When it ends, the next dispatch asks for the
//! exposure edited by then, so a drag fits the values the previews go on to
//! render and skips those it passed meanwhile. A fit the edit has moved on
//! from stays in the cache like any other entry, and a cached value is ready
//! at once, also while a fit for another one runs.

use crate::pipeline::{ExposureParams, LoadedRaw};
use eframe::egui;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Weak};

#[derive(Default)]
pub(crate) struct HighlightModelFit {
    running: Option<RunningFit>,
    /// The source whose fit panicked. Its model is then fitted on the UI
    /// thread before dispatch, as before this worker, instead of waited for
    /// from a fit that cannot end. A `Weak` keeps the allocation, so no other
    /// source can take its address.
    failed: Weak<LoadedRaw>,
}

struct RunningFit {
    source: Weak<LoadedRaw>,
    /// Sends once: `true` when the fit filled the cache, `false` when it
    /// panicked.
    finished: mpsc::Receiver<bool>,
}

impl HighlightModelFit {
    /// Whether the previews of `source` can render `exposure` without
    /// measuring or fitting its highlight model on the UI thread. When they
    /// cannot, starts the fit unless one is running; `context` repaints when it
    /// ends.
    pub(crate) fn ready(
        &mut self,
        context: &egui::Context,
        source: &Arc<LoadedRaw>,
        exposure: &ExposureParams,
    ) -> bool {
        let running = self.poll();
        if !source.uses_highlight_model(exposure) || source.highlight_model_primed(exposure) {
            return true;
        }
        if std::ptr::eq(self.failed.as_ptr(), Arc::as_ptr(source)) {
            source.prime_highlight_model(exposure);
            return true;
        }
        if running {
            return false;
        }
        let (sender, finished) = mpsc::channel();
        let worker_source = Arc::clone(source);
        let exposure = *exposure;
        let repaint = context.clone();
        let spawned = std::thread::Builder::new()
            .name("calibraw-highlight-fit".to_owned())
            .spawn(move || {
                let fitted = catch_unwind(AssertUnwindSafe(|| {
                    worker_source.prime_highlight_model(&exposure);
                }))
                .is_ok();
                let _ = sender.send(fitted);
                repaint.request_repaint();
            });
        match spawned {
            Ok(_) => {
                self.running = Some(RunningFit {
                    source: Arc::downgrade(source),
                    finished,
                });
                false
            }
            Err(error) => {
                calibraw_core::diagnostics::record(format!(
                    "Highlight model fit could not start ({error}); fitting on the UI thread"
                ));
                source.prime_highlight_model(&exposure);
                true
            }
        }
    }

    /// Whether a fit is still running. Records the source of one that
    /// panicked or stopped without a word.
    fn poll(&mut self) -> bool {
        let Some(fit) = &self.running else {
            return false;
        };
        let fitted = match fit.finished.try_recv() {
            Err(TryRecvError::Empty) => return true,
            Ok(fitted) => fitted,
            Err(TryRecvError::Disconnected) => false,
        };
        if !fitted {
            calibraw_core::diagnostics::record(
                "Highlight model fit failed; the photo's previews fit on the UI thread",
            );
            self.failed = fit.source.clone();
        }
        self.running = None;
        false
    }
}
