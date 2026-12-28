//! The Showcase style: a short vertical video for social apps. It draws each
//! mask of the edit over the photo without them, one fading into the next,
//! shows the finished edit and ends on the brand card.

use super::drawing::{draw_guides, DrawnMask, MaskOverlay};
use super::frames::{crossfade, smootherstep, smoothstep, tint_areas, Canvas, Framing};
use super::highlight::MaskProjector;
use super::plan::ShowcasePlan;
use super::progress::ProgressTracker;
use super::stills::{cropped_size, Picture, StillRenderer};
use super::video::{ramp, FrameSink, OUTRO_FRAMES, REPLAY_FPS};
use super::{ensure_not_cancelled, ReplayError, ReplayProgress, ReplayRequest};
use crate::i18n::tr;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// The size social apps show full screen, 9:16.
const SHOWCASE_SIZE: [u32; 2] = [1080, 1920];

/// The photo before the first mask, or before the edit where there is none.
const LEAD_IN_FRAMES: u32 = 12;
const PLAIN_FRAMES: u32 = 45;
/// Each mask, though many take no longer than [`ALL_MASKS_FRAMES`] together
/// unless that leaves each less than the shortest.
const MASK_FRAMES: u32 = 42;
const SHORTEST_MASK_FRAMES: u32 = 18;
const ALL_MASKS_FRAMES: u32 = 480;
/// A mask fades in as its drawing begins, while the one before fades out.
const MASK_FADE_FRAMES: u32 = 12;
/// The photo again before the edit appears; the last mask fades out in it.
const PAUSE_FRAMES: u32 = 18;
const REVEAL_FRAMES: u32 = 24;
const EDIT_HOLD_FRAMES: u32 = 75;

/// Renders the showcase of `request` and encodes it into the file at `path`.
pub(super) fn encode_showcase(
    request: &ReplayRequest,
    path: &Path,
    staging_dir: PathBuf,
    cancellation: &AtomicBool,
    progress: &mut (dyn FnMut(ReplayProgress) + Send),
) -> Result<(), ReplayError> {
    let [width, height] = SHOWCASE_SIZE;
    let canvas = Canvas {
        size: request
            .platform
            .replay_encoder_size(width, height, REPLAY_FPS)
            .into(),
        framing: Framing::Showcase,
    };
    let plan = ShowcasePlan::new(request);
    let geometry = plan.after.geometry;
    let photo = canvas.place(cropped_size(&request.raw, geometry));
    let projector = MaskProjector::new(&request.raw, geometry, photo, canvas.size, 1.0);
    let mut masks = Vec::new();
    if let Some(projector) = &projector {
        for &index in &plan.masks {
            ensure_not_cancelled(cancellation)?;
            masks.extend(DrawnMask::new(projector, &plan.after.masks, index));
        }
    }
    let before = plan.before(request, !masks.is_empty());
    ensure_not_cancelled(cancellation)?;
    let count = masks.len() as u32;
    let mask_frames = (ALL_MASKS_FRAMES / count.max(1)).clamp(SHORTEST_MASK_FRAMES, MASK_FRAMES);
    let lead_in = if masks.is_empty() {
        PLAIN_FRAMES
    } else {
        LEAD_IN_FRAMES
    };
    let total = lead_in
        + mask_frames * count
        + PAUSE_FRAMES
        + REVEAL_FRAMES
        + EDIT_HOLD_FRAMES
        + OUTRO_FRAMES;
    let progress = ProgressTracker::new(progress, 2, total as usize);

    let mut renderer = StillRenderer::new(
        request,
        canvas,
        staging_dir,
        cancellation,
        &progress,
        &plan.after,
        std::iter::once(geometry),
    );
    // The finished edit has the most masks, so it renders first.
    let after = renderer.render(tr("final edit"), &plan.after)?;
    let before = renderer.render(tr("original"), &before)?;
    // Releases the GPU before the encoder has the rest of the work.
    drop(renderer);

    let sink = FrameSink::start(
        &*request.platform,
        path,
        canvas.size,
        true,
        cancellation,
        &progress,
    )?;
    let mut showcase = Showcase {
        sink,
        width: canvas.size[0],
        visible: photo.visible(canvas.size),
        scratch: vec![0u8; before.len()],
        before,
        leaving: None,
    };
    showcase.photo(lead_in)?;
    for mask in &masks {
        showcase.mask(mask, mask_frames)?;
    }
    showcase.photo(PAUSE_FRAMES)?;
    showcase.reveal(&after)?;
    showcase
        .sink
        .outro(&after, canvas.size, &mut showcase.scratch)?;
    showcase.sink.finish()
}

/// Composes the showcase's frames in order.
struct Showcase<'a> {
    sink: FrameSink<'a>,
    /// Pixels in each row of a frame.
    width: u32,
    /// The columns and rows of a frame the photo covers.
    visible: [Range<u32>; 2],
    /// The photo without its masks.
    before: Picture,
    /// The frame being composed.
    scratch: Vec<u8>,
    /// The last mask while it fades out, and the frames it has done so for.
    leaving: Option<(MaskOverlay, u32)>,
}

impl Showcase<'_> {
    /// Encodes the photo without its masks as the next frame, under the mask
    /// that is fading out and `overlay` at an opacity.
    fn show(
        &mut self,
        overlay: Option<(&MaskOverlay, f32)>,
        phase: &str,
    ) -> Result<(), ReplayError> {
        self.scratch.copy_from_slice(&self.before);
        if let Some((leaving, shown)) = self.leaving.take() {
            let shown = shown + 1;
            if shown < MASK_FADE_FRAMES {
                self.lay(&leaving, 1.0 - fade(shown));
                self.leaving = Some((leaving, shown));
            }
        }
        if let Some((overlay, opacity)) = overlay {
            self.lay(overlay, opacity);
        }
        self.sink.emit(&self.scratch, 1, phase)
    }

    /// Lays a mask over the frame being composed.
    fn lay(&mut self, overlay: &MaskOverlay, opacity: f32) {
        tint_areas(&mut self.scratch, &overlay.areas, opacity);
        draw_guides(
            &mut self.scratch,
            self.width,
            &self.visible,
            &overlay.guides,
            opacity,
        );
    }

    /// Shows the photo without its masks for `frames` frames.
    fn photo(&mut self, frames: u32) -> Result<(), ReplayError> {
        for _ in 0..frames {
            self.show(None, tr("Original"))?;
        }
        Ok(())
    }

    /// Draws `mask` over the photo and holds it for the rest of `frames` frames.
    fn mask(&mut self, mask: &DrawnMask<'_>, frames: u32) -> Result<(), ReplayError> {
        let drawn = frames * 7 / 10;
        let at = |step: u32| mask.at(step as f32 / drawn as f32);
        let mut overlay = at(1);
        for step in 1..=frames {
            if (2..=drawn).contains(&step) {
                overlay = at(step);
            }
            self.show(Some((&overlay, fade(step))), tr("Drawing masks"))?;
        }
        self.leaving = Some((overlay, 0));
        Ok(())
    }

    /// Fades into the finished edit and holds it.
    fn reveal(&mut self, after: &[u8]) -> Result<(), ReplayError> {
        for step in 0..REVEAL_FRAMES {
            let amount = smootherstep(ramp(step, REVEAL_FRAMES));
            crossfade(&self.before, after, amount, &mut self.scratch);
            self.sink
                .emit(&self.scratch, 1, tr("Revealing final edit"))?;
        }
        self.sink
            .emit(after, EDIT_HOLD_FRAMES, tr("Holding final edit"))
    }
}

/// The opacity of a mask `frames` frames after it began to fade in.
fn fade(frames: u32) -> f32 {
    smoothstep(frames as f32 / MASK_FADE_FRAMES as f32)
}
