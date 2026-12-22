//! Notes in the diagnostics which part of a frame held the UI thread.
//!
//! The UI thread must not wait for the GPU, for storage or for a worker:
//! Android stops an app whose input goes unanswered for five seconds
//! (<https://developer.android.com/topic/performance/vitals/anr>), and shows
//! only what the thread did at that moment, often long after the cause.

use std::time::{Duration, Instant};

/// A part of a frame that takes longer than this is noted: people see it as a
/// stall, and no part should come near it.
const NOTED: Duration = Duration::from_millis(250);

pub(super) struct FrameWatch {
    part_started: Instant,
}

impl FrameWatch {
    pub(super) fn start() -> Self {
        Self {
            part_started: Instant::now(),
        }
    }

    /// Ends the part of the frame called `name`; the next one starts now.
    pub(super) fn end_part(&mut self, name: &str) {
        let elapsed = self.part_started.elapsed();
        if elapsed > NOTED {
            calibraw_core::diagnostics::record(format!(
                "UI thread held for {:.2}s by {name}",
                elapsed.as_secs_f64()
            ));
        }
        self.part_started = Instant::now();
    }
}
