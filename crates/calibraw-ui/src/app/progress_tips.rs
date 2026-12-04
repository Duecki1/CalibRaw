//! Which tip the progress dialogs and the desktop task indicator show
//! (`ui::progress_tips` holds the tips). One tip shows at a time, shared by
//! whatever progress is on screen; it moves on every few seconds, and each
//! new wait starts with the tip after the last one shown.

use super::*;
use crate::ui::progress_tips::{ProgressTipView, TipDevice, PROGRESS_TIPS};

/// Seconds each tip shows before the next.
const PROGRESS_TIP_SECONDS: f64 = 10.0;

/// The tips taking turns.
pub(crate) struct ProgressTipTurns {
    /// Index into [`PROGRESS_TIPS`] of the next tip to show.
    pub(in crate::app) next: usize,
    /// The tip showing and the egui time, in seconds, it appeared; `None`
    /// while no progress shows a tip.
    showing: Option<(usize, f64)>,
    /// A view asked for the tip this frame.
    shown_this_frame: bool,
}

impl Default for ProgressTipTurns {
    /// Starts at a tip picked from the clock, so a fresh start of the app
    /// does not always begin with the same one.
    fn default() -> Self {
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        Self {
            next: (seconds % PROGRESS_TIPS.len() as u64) as usize,
            showing: None,
            shown_this_frame: false,
        }
    }
}

impl ProgressTipTurns {
    /// The index of the tip to show at egui time `now`, moving to the next
    /// once the current one has shown for [`PROGRESS_TIP_SECONDS`].
    fn current(&mut self, now: f64) -> usize {
        self.shown_this_frame = true;
        match self.showing {
            Some((index, since)) if now - since < PROGRESS_TIP_SECONDS => index,
            _ => {
                let index = self.next % PROGRESS_TIPS.len();
                self.next = (index + 1) % PROGRESS_TIPS.len();
                self.showing = Some((index, now));
                index
            }
        }
    }
}

impl CalibRawApp {
    /// The tip for a progress view drawn this frame.
    pub(crate) fn progress_tip(&mut self, ctx: &egui::Context) -> ProgressTipView {
        let index = self.ui.progress_tips.current(ctx.input(|input| input.time));
        ProgressTipView {
            tip: &PROGRESS_TIPS[index],
            device: TipDevice {
                touch: moduwu_design::Metrics::of(ctx).touch_layout,
                folders: self.caps().has_folders(),
            },
        }
    }

    /// Ends the frame's progress views: when none asked for a tip, the next
    /// wait starts with a new one.
    pub(in crate::app) fn end_progress_tips(&mut self) {
        let turns = &mut self.ui.progress_tips;
        if !std::mem::take(&mut turns.shown_this_frame) {
            turns.showing = None;
        }
    }
}
