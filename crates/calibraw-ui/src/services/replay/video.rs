//! The replay's timeline: composes the video's frames from the stage pictures
//! and feeds them to the platform's encoder.

use super::frames::{
    brand_outro_frame, crossfade, draw_stage_title, highlight_mask, smootherstep, split_frame,
    stage_title_alpha, BRAND_TITLE,
};
use super::plan::ReplayStage;
use super::progress::ProgressTracker;
use super::stills::{Picture, StagePicture};
use super::{android, desktop, ensure_not_cancelled, ReplayError};
use crate::i18n::{tr, tr_fmt};
use crate::platform::{Platform, VideoEncoder};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;

pub(super) const REPLAY_FPS: u32 = 30;
const SPLIT_HOLD_FRAMES: u32 = 30;
const SPLIT_SWEEP_FRAMES: u32 = 27;
const FULL_FRAME_HOLD_FRAMES: u32 = 30;
const STAGE_TRANSITION_FRAMES: u32 = 24;
const STAGE_HOLD_FRAMES: u32 = 30;
/// A mask's highlight fades in over the photo before the mask applies.
const HIGHLIGHT_FADE_FRAMES: u32 = 12;
const HIGHLIGHT_HOLD_FRAMES: u32 = 24;
const FINAL_HOLD_FRAMES: u32 = 45;
const OUTRO_FADE_TO_BLACK_FRAMES: u32 = 18;
const OUTRO_BRAND_FADE_FRAMES: u32 = 12;
const OUTRO_HOLD_FRAMES: u32 = 60;
/// Frames [`FrameSink::outro`] takes.
pub(super) const OUTRO_FRAMES: u32 =
    OUTRO_FADE_TO_BLACK_FRAMES + OUTRO_BRAND_FADE_FRAMES + OUTRO_HOLD_FRAMES;

// Every hold has to outlive its own fades, otherwise a stage could leave a half-faded frame on
// screen. These are relationships between constants, so they are checked at compile time.
const _: () = assert!(SPLIT_HOLD_FRAMES >= REPLAY_FPS);
const _: () = assert!(FULL_FRAME_HOLD_FRAMES >= REPLAY_FPS);
const _: () = assert!(STAGE_HOLD_FRAMES >= REPLAY_FPS);
const _: () = assert!(FINAL_HOLD_FRAMES >= REPLAY_FPS);
const _: () = assert!(OUTRO_HOLD_FRAMES >= REPLAY_FPS * 2);

/// Frames a stage takes: the highlight of its mask, if it has one, then the
/// crossfade into its picture and a hold on it.
fn stage_frames(stage: &ReplayStage) -> u32 {
    let highlight = if stage.highlight.is_some() {
        HIGHLIGHT_FADE_FRAMES + HIGHLIGHT_HOLD_FRAMES
    } else {
        0
    };
    highlight + STAGE_TRANSITION_FRAMES + STAGE_HOLD_FRAMES
}

pub(super) fn total_replay_frames(stages: &[ReplayStage]) -> u32 {
    SPLIT_HOLD_FRAMES
        + SPLIT_SWEEP_FRAMES * 2
        + FULL_FRAME_HOLD_FRAMES * 2
        + stages.iter().map(stage_frames).sum::<u32>()
        + FINAL_HOLD_FRAMES
        + OUTRO_FRAMES
}

/// How far frame `frame` of a transition of `frames` frames is, from 0 on its
/// first frame to 1 on its last.
pub(super) fn ramp(frame: u32, frames: u32) -> f32 {
    if frames <= 1 {
        1.0
    } else {
        frame as f32 / (frames - 1) as f32
    }
}

/// The encoder the platform's `VideoEncoder` capability names. Dropping it
/// unfinished stops the encoder.
enum FrameWriter {
    Ffmpeg(desktop::ReplayFrameWriter),
    Platform(android::ReplayFrameWriter),
}

impl FrameWriter {
    fn start(
        platform: &dyn Platform,
        path: &Path,
        canvas: [u32; 2],
        for_upload: bool,
    ) -> Result<Self, String> {
        let [width, height] = canvas;
        Ok(match platform.caps().video_encoder {
            VideoEncoder::Ffmpeg => Self::Ffmpeg(desktop::ReplayFrameWriter::start(
                path, width, height, for_upload,
            )?),
            VideoEncoder::Platform => Self::Platform(android::ReplayFrameWriter::start(
                platform, path, width, height,
            )?),
        })
    }

    /// `rgb`, a frame of the size the writer was started with, as the next
    /// `count` frames.
    fn write_frames(&mut self, rgb: &[u8], count: u32) -> Result<(), String> {
        match self {
            Self::Ffmpeg(writer) => writer.write_frames(rgb, count),
            Self::Platform(writer) => writer.write_frames(rgb, count),
        }
    }

    fn finish(self) -> Result<(), String> {
        match self {
            Self::Ffmpeg(writer) => writer.finish(),
            Self::Platform(writer) => writer.finish(),
        }
    }
}

/// Takes the composed frames, with cancellation and progress.
pub(super) struct FrameSink<'a> {
    writer: FrameWriter,
    cancellation: &'a AtomicBool,
    progress: &'a ProgressTracker<'a>,
}

impl<'a> FrameSink<'a> {
    /// Starts encoding frames of `canvas` pixels into the file at `path`. A
    /// video `for_upload` keeps finer detail, since social apps compress it
    /// again, and has the BT.709 colours they take HD video for; the platform's
    /// encoder makes no difference.
    pub(super) fn start(
        platform: &dyn Platform,
        path: &Path,
        canvas: [u32; 2],
        for_upload: bool,
        cancellation: &'a AtomicBool,
        progress: &'a ProgressTracker<'a>,
    ) -> Result<Self, ReplayError> {
        Ok(Self {
            writer: FrameWriter::start(platform, path, canvas, for_upload)?,
            cancellation,
            progress,
        })
    }

    /// Completes the file.
    pub(super) fn finish(self) -> Result<(), ReplayError> {
        self.progress.finalizing();
        Ok(self.writer.finish()?)
    }

    /// Ends a video whose frames have `canvas` pixels: a fade from `last`, its
    /// last picture, to black, then the brand card. Composes in `scratch`, a
    /// whole frame.
    pub(super) fn outro(
        &mut self,
        last: &[u8],
        [width, height]: [u32; 2],
        scratch: &mut [u8],
    ) -> Result<(), ReplayError> {
        let brand = brand_outro_frame(width, height)?;
        let black = vec![0u8; last.len()];
        for frame in 0..OUTRO_FADE_TO_BLACK_FRAMES {
            let t = smootherstep(ramp(frame, OUTRO_FADE_TO_BLACK_FRAMES));
            crossfade(last, &black, t, scratch);
            self.emit(scratch, 1, tr("Ending replay"))?;
        }
        for frame in 0..OUTRO_BRAND_FADE_FRAMES {
            let t = smootherstep(ramp(frame, OUTRO_BRAND_FADE_FRAMES));
            crossfade(&black, &brand, t, scratch);
            self.emit(scratch, 1, BRAND_TITLE)?;
        }
        self.emit(&brand, OUTRO_HOLD_FRAMES, BRAND_TITLE)
    }

    /// Encodes `frame` as the next `count` frames.
    pub(super) fn emit(
        &mut self,
        frame: &[u8],
        count: u32,
        phase: &str,
    ) -> Result<(), ReplayError> {
        ensure_not_cancelled(self.cancellation)?;
        self.writer.write_frames(frame, count)?;
        self.progress.frames_encoded(count, phase);
        Ok(())
    }
}

/// The title of the stage being shown.
struct StageTitle<'a> {
    text: &'a str,
    phase: String,
    /// The stage's next frame, and how many it has.
    frame: u32,
    total: u32,
}

/// Composes the replay's frames and encodes them.
pub(super) struct ReplayEncoder<'a> {
    sink: FrameSink<'a>,
    canvas: [u32; 2],
    /// The frame being composed.
    scratch: Vec<u8>,
}

impl<'a> ReplayEncoder<'a> {
    /// Starts encoding frames of `canvas` pixels into the file at `path`.
    pub(super) fn start(
        platform: &dyn Platform,
        path: &Path,
        canvas: [u32; 2],
        cancellation: &'a AtomicBool,
        progress: &'a ProgressTracker<'a>,
    ) -> Result<Self, ReplayError> {
        let [width, height] = canvas;
        Ok(Self {
            sink: FrameSink::start(platform, path, canvas, false, cancellation, progress)?,
            canvas,
            scratch: vec![0u8; width as usize * height as usize * 3],
        })
    }

    /// Encodes the whole replay, taking the picture of each of `stages` from
    /// `pictures` when its turn comes.
    pub(super) fn encode(
        &mut self,
        original: Picture,
        final_edit: &Picture,
        stages: &[ReplayStage],
        pictures: &Receiver<Result<StagePicture, ReplayError>>,
    ) -> Result<(), ReplayError> {
        self.intro(&original, final_edit)?;
        let mut previous = original;
        for stage in stages {
            self.sink.progress.waiting_for_still();
            let next = pictures.recv().map_err(|_| {
                ReplayError::Failed(tr("replay render worker stopped unexpectedly").to_owned())
            })??;
            self.stage(stage, next.highlight.as_deref(), &previous, &next.photo)?;
            previous = next.photo;
        }
        drop(previous);
        self.sink
            .emit(final_edit, FINAL_HOLD_FRAMES, tr("Holding final edit"))?;
        self.sink.outro(final_edit, self.canvas, &mut self.scratch)
    }

    /// Completes the file.
    pub(super) fn finish(self) -> Result<(), ReplayError> {
        self.sink.finish()
    }

    /// Before / after: a split view that sweeps to the final edit and back.
    fn intro(&mut self, original: &[u8], final_edit: &[u8]) -> Result<(), ReplayError> {
        self.split(original, final_edit, 0.5);
        self.sink
            .emit(&self.scratch, SPLIT_HOLD_FRAMES, tr("Before / after"))?;
        for frame in 0..SPLIT_SWEEP_FRAMES {
            let t = smootherstep(ramp(frame, SPLIT_SWEEP_FRAMES));
            self.split(original, final_edit, 0.5 * (1.0 - t));
            self.sink
                .emit(&self.scratch, 1, tr("Revealing final edit"))?;
        }
        self.sink
            .emit(final_edit, FULL_FRAME_HOLD_FRAMES, tr("Final edit"))?;
        for frame in 0..SPLIT_SWEEP_FRAMES {
            let t = smootherstep(ramp(frame, SPLIT_SWEEP_FRAMES));
            self.split(original, final_edit, t);
            self.sink
                .emit(&self.scratch, 1, tr("Returning to original"))?;
        }
        self.sink
            .emit(original, FULL_FRAME_HOLD_FRAMES, tr("Original"))
    }

    fn split(&mut self, original: &[u8], final_edit: &[u8], divider: f32) {
        let [width, _] = self.canvas;
        split_frame(original, final_edit, width, divider, &mut self.scratch);
    }

    /// The [`stage_frames`] of `stage`: the highlight of its mask, drawn from
    /// `highlight`, the mask's coverage
    /// ([`super::highlight::mask_highlight`]), then a crossfade from
    /// `previous` to `next` while the highlight fades, and a hold on `next`.
    /// The stage's title shows throughout.
    fn stage(
        &mut self,
        stage: &ReplayStage,
        highlight: Option<&[u8]>,
        previous: &[u8],
        next: &[u8],
    ) -> Result<(), ReplayError> {
        let mut title = StageTitle {
            text: &stage.title,
            phase: tr_fmt("Applying {stage}", &[("stage", &stage.title)]),
            frame: 0,
            total: stage_frames(stage),
        };
        if let Some(coverage) = highlight {
            for step in 0..HIGHLIGHT_FADE_FRAMES {
                let amount = smootherstep(ramp(step, HIGHLIGHT_FADE_FRAMES));
                self.emit_titled(&mut title, 1, |frame| {
                    frame.copy_from_slice(previous);
                    highlight_mask(frame, coverage, amount);
                })?;
            }
            self.emit_titled(&mut title, HIGHLIGHT_HOLD_FRAMES, |frame| {
                frame.copy_from_slice(previous);
                highlight_mask(frame, coverage, 1.0);
            })?;
        }
        for step in 0..STAGE_TRANSITION_FRAMES {
            let t = smootherstep(ramp(step, STAGE_TRANSITION_FRAMES));
            self.emit_titled(&mut title, 1, |frame| {
                crossfade(previous, next, t, frame);
                if let Some(coverage) = highlight {
                    highlight_mask(frame, coverage, 1.0 - t);
                }
            })?;
        }
        self.emit_titled(&mut title, STAGE_HOLD_FRAMES, |frame| {
            frame.copy_from_slice(next);
        })
    }

    /// Encodes the picture `compose` draws under the stage's title for `count`
    /// frames. Frames whose title is equally opaque are the same, so each run
    /// of them is composed once.
    fn emit_titled(
        &mut self,
        title: &mut StageTitle<'_>,
        count: u32,
        compose: impl Fn(&mut [u8]),
    ) -> Result<(), ReplayError> {
        let [width, height] = self.canvas;
        let end = title.frame + count;
        while title.frame < end {
            let alpha = stage_title_alpha(title.frame, title.total);
            let next = (title.frame + 1..end)
                .find(|&frame| stage_title_alpha(frame, title.total) != alpha)
                .unwrap_or(end);
            compose(&mut self.scratch);
            draw_stage_title(&mut self.scratch, width, height, title.text, alpha);
            self.sink
                .emit(&self.scratch, next - title.frame, &title.phase)?;
            title.frame = next;
        }
        Ok(())
    }
}
