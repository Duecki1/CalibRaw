//! Fitting the open photo's highlight model off the UI thread.
//!
//! Highlight reconstruction reads a model measured from the full source and
//! fitted to the white balance ([`LoadedRaw::prime_highlight_model`]). A new
//! white balance refits it from cached sensor statistics, a few milliseconds
//! on a desktop for a 33 MP photo; a new black point, highlight clip or AI
//! denoise setting first measures every photosite again, about 200 ms there.
//! Every preview, crop and proxy shares the source's cache and would do that
//! work on the UI thread when it misses, so a worker fills the cache instead:
//!
//! - An edit whose model is not cached waits ([`HighlightModelFit::admit`])
//!   while the previews go on rendering the exposure they have.
//! - One fit runs at a time. Once it ends, the previews render the edit it
//!   was fitted for and the next fit starts for the newest edit, which
//!   replaced any that waited before it ([`HighlightModelFit::advance`]). A
//!   drag so updates the preview with every fit, at most one fit behind the
//!   slider, skipping the values it passed meanwhile.
//! - An exposure the previews take another way (a document, a lens
//!   correction, a card switch) ends the wait, as it renders the edit as it
//!   is. Dispatch still waits for that exposure's model
//!   ([`HighlightModelFit::ready`]).
//!
//! A fit the edit has moved on from stays in the cache like any other entry,
//! and an edit whose model is cached renders at once, also while a fit runs.

use crate::pipeline::{ExposureParams, LoadedRaw};
use eframe::egui;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Weak};

#[derive(Default)]
pub(crate) struct HighlightModelFit {
    running: Option<RunningFit>,
    /// The newest edit, whose model is not fitted yet.
    waiting: Option<WaitingEdit>,
    /// The edit the last fit ended for, until [`Self::advance`] hands it to
    /// the previews.
    fitted: Option<ExposureParams>,
    /// The source whose fit panicked. Its model is then fitted on the UI
    /// thread, as before this worker, instead of waited for from a fit that
    /// cannot end. A `Weak` keeps the allocation, so no other source can take
    /// its address.
    failed: Weak<LoadedRaw>,
}

#[derive(Clone, Copy)]
struct WaitingEdit {
    edit: ExposureParams,
    /// What the previews rendered when the edit began to wait, or the fitted
    /// edit handed to them since. A different one was set another way, which
    /// ends the wait.
    shown: ExposureParams,
}

struct RunningFit {
    source: Weak<LoadedRaw>,
    exposure: ExposureParams,
    /// Sends once: `true` when the fit filled the cache, `false` when it
    /// panicked.
    finished: mpsc::Receiver<bool>,
}

impl HighlightModelFit {
    /// The exposure the previews of `source`, which render `shown`, take for
    /// the edit `edited`: `edited` itself when its model is ready, else `None`
    /// while it waits for its fit.
    pub(crate) fn admit(
        &mut self,
        context: &egui::Context,
        source: &Arc<LoadedRaw>,
        shown: &ExposureParams,
        edited: ExposureParams,
    ) -> Option<ExposureParams> {
        self.poll(source);
        if self.model_ready(source, &edited) {
            self.waiting = None;
            return Some(edited);
        }
        self.waiting = Some(WaitingEdit {
            edit: edited,
            shown: *shown,
        });
        if self.running.is_none() && self.start(context, source, edited) {
            self.waiting = None;
            return Some(edited);
        }
        None
    }

    /// The exposure the previews of `source`, which render `shown`, take next:
    /// the waiting edit once its model is ready, else the edit a fit ended for
    /// since. Starts the waiting edit's fit when none runs.
    pub(crate) fn advance(
        &mut self,
        context: &egui::Context,
        source: &Arc<LoadedRaw>,
        shown: &ExposureParams,
    ) -> Option<ExposureParams> {
        self.poll(source);
        let fitted = self.fitted.take();
        if self.waiting.is_some_and(|waiting| waiting.shown != *shown) {
            self.waiting = None;
        }
        let waiting = self.waiting?;
        if self.model_ready(source, &waiting.edit) {
            self.waiting = None;
            return Some(waiting.edit);
        }
        if self.running.is_none() && self.start(context, source, waiting.edit) {
            self.waiting = None;
            return Some(waiting.edit);
        }
        let fitted = fitted.filter(|fitted| fitted != shown)?;
        self.waiting = Some(WaitingEdit {
            shown: fitted,
            ..waiting
        });
        Some(fitted)
    }

    /// Whether the previews of `source` can render `exposure` without
    /// measuring or fitting its highlight model on the UI thread. When they
    /// cannot, starts the fit unless one is running.
    pub(crate) fn ready(
        &mut self,
        context: &egui::Context,
        source: &Arc<LoadedRaw>,
        exposure: &ExposureParams,
    ) -> bool {
        self.poll(source);
        if self.model_ready(source, exposure) {
            return true;
        }
        self.running.is_none() && self.start(context, source, *exposure)
    }

    /// Drops the waiting edit and a fitted one not rendered yet: they belong
    /// to the document that was open.
    pub(crate) fn forget_edits(&mut self) {
        self.waiting = None;
        self.fitted = None;
    }

    /// Whether `exposure` needs no fit on this thread: it uses no highlight
    /// model, or its model is cached. For a source whose fit panicked, fits it
    /// here.
    fn model_ready(&self, source: &Arc<LoadedRaw>, exposure: &ExposureParams) -> bool {
        if !source.uses_highlight_model(exposure) || source.highlight_model_primed(exposure) {
            return true;
        }
        if std::ptr::eq(self.failed.as_ptr(), Arc::as_ptr(source)) {
            source.prime_highlight_model(exposure);
            return true;
        }
        false
    }

    /// Starts fitting `exposure`'s model; `context` repaints when it ends. A
    /// fit that cannot start runs here instead, and returns `true`.
    fn start(
        &mut self,
        context: &egui::Context,
        source: &Arc<LoadedRaw>,
        exposure: ExposureParams,
    ) -> bool {
        let (sender, finished) = mpsc::channel();
        let worker_source = Arc::clone(source);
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
                    exposure,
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

    /// Ends the running fit if it has ended. Keeps the edit it fitted for
    /// `source` in `fitted`, and records the source of a fit that panicked or
    /// stopped without a word.
    fn poll(&mut self, source: &Arc<LoadedRaw>) {
        let Some(fit) = &self.running else {
            return;
        };
        let succeeded = match fit.finished.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(succeeded) => succeeded,
            Err(TryRecvError::Disconnected) => false,
        };
        let Some(fit) = self.running.take() else {
            return;
        };
        if !succeeded {
            calibraw_core::diagnostics::record(
                "Highlight model fit failed; the photo's previews fit on the UI thread",
            );
            self.failed = fit.source;
        } else if std::ptr::eq(fit.source.as_ptr(), Arc::as_ptr(source)) {
            self.fitted = Some(fit.exposure);
        }
    }
}
