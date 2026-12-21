//! Progress over a whole replay, whose stills render on one thread while
//! another encodes the frames that show them.

use super::ReplayProgress;
use crate::i18n::{tr, tr_fmt};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Frames encoded between two reports.
const REPORT_INTERVAL_FRAMES: usize = 3;

/// How a replay's stills render, which decides how much of its time they take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StillCost {
    /// From one reduced copy of the photo, mostly while frames encode.
    Reduced,
    /// Each through a tiled export of the whole photo, which the encoder
    /// waits for.
    Export,
}

impl StillCost {
    /// Share of the progress the stills fill; encoding fills the rest.
    const fn progress_share(self) -> f32 {
        match self {
            Self::Reduced => 0.1,
            Self::Export => 0.85,
        }
    }
}

/// Reports a replay's progress from both of its threads. The reported share
/// never falls.
pub(super) struct ProgressTracker<'a> {
    state: Mutex<TrackerState<'a>>,
}

struct TrackerState<'a> {
    report: &'a mut (dyn FnMut(ReplayProgress) + Send),
    still_cost: StillCost,
    stills: usize,
    /// Stills finished, and how far the next one is, from 0 to 1.
    rendered: usize,
    rendering: f32,
    total_frames: usize,
    completed_frames: usize,
    /// What the renderer does, shown while the encoder has nothing to encode.
    render_phase: String,
    encode_phase: Option<String>,
    /// The highest share reported.
    fraction: f32,
}

impl TrackerState<'_> {
    fn send(&mut self) {
        let share = self.still_cost.progress_share();
        let rendered = (self.rendered as f32 + self.rendering) / self.stills.max(1) as f32;
        let encoded = self.completed_frames as f32 / self.total_frames.max(1) as f32;
        self.fraction = self
            .fraction
            .max(share * rendered + (1.0 - share) * encoded)
            .min(1.0);
        (self.report)(ReplayProgress {
            fraction: self.fraction,
            phase: self
                .encode_phase
                .as_ref()
                .unwrap_or(&self.render_phase)
                .clone(),
            completed_frames: self.completed_frames,
            total_frames: self.total_frames,
        });
    }
}

impl<'a> ProgressTracker<'a> {
    pub(super) fn new(
        report: &'a mut (dyn FnMut(ReplayProgress) + Send),
        stills: usize,
        total_frames: usize,
    ) -> Self {
        Self {
            state: Mutex::new(TrackerState {
                report,
                still_cost: StillCost::Reduced,
                stills,
                rendered: 0,
                rendering: 0.0,
                total_frames,
                completed_frames: 0,
                render_phase: String::new(),
                encode_phase: None,
                fraction: 0.0,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, TrackerState<'a>> {
        // Every method leaves plain counters behind, usable after a panic.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn set_still_cost(&self, cost: StillCost) {
        self.lock().still_cost = cost;
    }

    /// The still `label` names is `fraction` of the way there, from 0 to 1.
    pub(super) fn still_rendering(&self, label: &str, fraction: f32) {
        let mut state = self.lock();
        state.rendering = fraction;
        state.render_phase = tr_fmt("Rendering {label}…", &[("label", &label)]);
        state.send();
    }

    pub(super) fn still_rendered(&self) {
        let mut state = self.lock();
        state.rendered += 1;
        state.rendering = 0.0;
        state.send();
    }

    /// The encoder has encoded all it has until the next still is rendered.
    pub(super) fn waiting_for_still(&self) {
        self.lock().encode_phase = None;
    }

    pub(super) fn frames_encoded(&self, count: u32, phase: &str) {
        let mut state = self.lock();
        let before = state.completed_frames;
        state.completed_frames += count as usize;
        let due = state.completed_frames == state.total_frames
            || state.completed_frames / REPORT_INTERVAL_FRAMES != before / REPORT_INTERVAL_FRAMES;
        if state.encode_phase.as_deref() != Some(phase) {
            state.encode_phase = Some(phase.to_owned());
        }
        if due {
            state.send();
        }
    }

    /// Every frame is encoded; the file is being completed.
    pub(super) fn finalizing(&self) {
        let mut state = self.lock();
        state.fraction = 1.0;
        state.encode_phase = Some(tr("Finalizing MP4…").to_owned());
        state.send();
    }
}
