//! The memory AI models take over from the previews.
//!
//! A GPU without memory of its own holds its graphs in the system's, where
//! Android can neither swap nor reclaim them. On a tablet with 4 GB the graphs
//! of a heavy edit and a subject model do not fit beside each other, and
//! Android ends the app (docs/M11_PERFORMANCE.md). So while content jobs run
//! and memory is short, the preview graphs are released, the canvas keeps
//! their last picture, and one rebuild shows the results of all jobs.

use super::*;
use calibraw_ai::AiFeature;

/// Models run beside the previews where the system can give this much without
/// swapping: the largest peak of a content model on a Lenovo Tab M11, 1282 MiB
/// for the subject model, and what Android needs to leave other apps alone.
const MEMORY_BESIDE_PREVIEWS: u64 = 2 << 30;

impl CalibRawApp {
    /// Whether content jobs run in memory the previews gave up, which are
    /// built again only once the last of them is done.
    pub(in crate::app) fn ai_holds_preview_memory(&self) -> bool {
        (self.ai.needs_preview_memory || self.preview.fitted_released())
            && (self.content_job_active()
                || self.ai.update.is_some()
                || self.content_consent_open()
                || self.captured_source_feeds_models())
    }

    /// Whether the previews are in the way of a model. False where the system
    /// does not tell how much memory is available.
    pub(super) fn memory_is_short_for_models(&self) -> bool {
        self.caps().constrained_memory()
            && calibraw_core::system_memory::available_memory_bytes()
                .is_some_and(|available| available < MEMORY_BESIDE_PREVIEWS)
    }

    /// Decides whether the `feature` job about to start needs the memory of
    /// the previews (`yield_preview_memory_to_ai` then releases them), and has
    /// the heap return what the work before it freed.
    pub(super) fn claim_preview_memory(&mut self, feature: AiFeature) {
        let released = self.preview.fitted_released();
        self.ai.needs_preview_memory =
            released || (!self.object_is_encoded(feature) && self.memory_is_short_for_models());
        if self.ai.needs_preview_memory {
            self.platform.release_free_memory();
        }
    }

    /// Whether the staged `feature` job refines an object whose image features
    /// are kept from its last stroke. Its small decoder runs beside the
    /// previews, which would else be built again after every stroke.
    fn object_is_encoded(&self, feature: AiFeature) -> bool {
        feature == AiFeature::Object
            && self
                .ai
                .object_cache
                .as_ref()
                .zip(self.ai.object_pending_target)
                .is_some_and(|((encoded, cache), target)| {
                    *encoded == target && self.object_models().only_decode(cache)
                })
    }

    /// Releases the preview graphs a running content job needs the memory of,
    /// each frame until a worker has given back the one it renders in.
    pub(in crate::app) fn yield_preview_memory_to_ai(&mut self, frame: &eframe::Frame) {
        if !self.ai_holds_preview_memory() {
            self.ai.needs_preview_memory = false;
            return;
        }
        if let Some(render_state) = frame.wgpu_render_state() {
            self.release_previews(render_state);
        }
    }

    /// Whether the fitted graph is released and about to be built again.
    pub(super) fn released_preview_returns(&self) -> bool {
        self.preview.fitted_released()
            && (self.preview.quality_dirty || self.preview.fitted_rebuild.is_some())
    }
}
