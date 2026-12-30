//! Edit replay: renders the photo at each edit stage and encodes a 30 FPS
//! MP4 that replays the edit category by category, or card by card and mask
//! by mask, or a short vertical video of its masks ([`ReplayDetail`]).
//!
//! Blocks its worker thread, which encodes, while a second thread renders the
//! stages' pictures ahead of it. Progress is reported through a callback and
//! the MP4 is published atomically at the destination.
//!
//! - `plan`: the stages and the edit state after each;
//! - `stills`: the photo at each state, from one reduced copy of it
//!   (`reduced`) or, where the GPU has no room for one, tiled exports;
//! - `highlight`: the area of the mask a stage applies;
//! - `video`: the timeline, whose frames `frames` composes;
//! - `showcase`: the Showcase style, for which `drawing` draws the masks;
//! - `desktop` (FFmpeg) and `android` (the platform codec, MediaCodec on
//!   Android): the encoders, of which the platform's `VideoEncoder`
//!   capability picks one.

mod drawing;
mod frames;
mod highlight;
mod plan;
mod progress;
mod reduced;
mod showcase;
mod stills;
mod video;

mod android;
mod desktop;
use desktop::ensure_ffmpeg_available;

use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{
    ExposureParams, GeometryTransform, GpuProgramPrewarm, LoadedRaw, MaskStack, RemoveEditState,
};
use crate::platform::{Platform, VideoEncoder};
use calibraw_core::file_ops::{replace_file, staging_directory, sync_parent_directory};
use calibraw_gpu::wgpu;
use frames::{replay_canvas_dimensions, Canvas, Framing};
pub(crate) use plan::ReplayDetail;
use plan::{replay_stage_plan, ReplayRenderState, ReplayStage};
use progress::ProgressTracker;
use showcase::encode_showcase;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use stills::{cropped_size, FinalPicture, Picture, StillRenderer};
use video::{total_replay_frames, ReplayEncoder, REPLAY_FPS};

/// Stage pictures that may wait for the encoder, besides the one it shows and
/// the one being rendered; each is a video frame of 6 MB.
const PICTURES_AHEAD: usize = 1;

/// The edit to replay, captured on the UI thread.
pub(crate) struct ReplayRequest {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) raw: Arc<LoadedRaw>,
    pub(crate) original_exposure: ExposureParams,
    pub(crate) final_exposure: ExposureParams,
    pub(crate) final_geometry: GeometryTransform,
    pub(crate) final_masks: MaskStack,
    pub(crate) final_remove: RemoveEditState,
    pub(crate) final_look: Option<crate::luts::ResolvedLook>,
    pub(crate) final_local_white_balance: Option<Arc<crate::pipeline::LocalWhiteBalanceMap>>,
    pub(crate) detail: ReplayDetail,
    pub(crate) gpu_export_prewarm: Option<Arc<GpuProgramPrewarm>>,
    pub(crate) platform: Arc<dyn Platform>,
}

/// Progress of a running replay.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReplayProgress {
    /// Share of the whole job that is done, from 0 to 1.
    pub(crate) fraction: f32,
    pub(crate) phase: String,
    /// Video frames encoded so far, and in all.
    pub(crate) completed_frames: usize,
    pub(crate) total_frames: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReplayError {
    /// The cancellation flag was set; no output was published.
    Cancelled,
    Failed(String),
}

impl fmt::Display for ReplayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str(tr("edit replay cancelled")),
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl From<String> for ReplayError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

fn ensure_not_cancelled(cancellation: &AtomicBool) -> Result<(), ReplayError> {
    if cancellation.load(Ordering::Acquire) {
        Err(ReplayError::Cancelled)
    } else {
        Ok(())
    }
}

/// The size of the video: the photo with `geometry` at replay resolution, as
/// the platform's encoder accepts it.
fn video_canvas(request: &ReplayRequest, geometry: GeometryTransform) -> [u32; 2] {
    let [width, height] = cropped_size(&request.raw, geometry);
    let (width, height) = replay_canvas_dimensions(width, height);
    request
        .platform
        .replay_encoder_size(width, height, REPLAY_FPS)
        .into()
}

/// Renders and encodes the replay of `request` and publishes it at
/// `destination`, replacing an existing file only once encoding succeeded.
/// Blocks; call it from a worker thread.
pub(crate) fn render_edit_replay(
    request: ReplayRequest,
    destination: PathBuf,
    cancellation: &AtomicBool,
    progress: &mut (dyn FnMut(ReplayProgress) + Send),
) -> Result<PathBuf, ReplayError> {
    if request.platform.caps().video_encoder == VideoEncoder::Ffmpeg {
        ensure_ffmpeg_available()?;
    }
    let directory = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let staging_dir = staging_directory(directory);
    let temporary = tempfile::Builder::new()
        .prefix(".calibraw-edit-replay-")
        .suffix(".mp4")
        .tempfile_in(&staging_dir)
        .map_err(|error| {
            tr_fmt(
                "Could not create temporary replay output: {error}",
                &[("error", &error)],
            )
        })?
        .into_temp_path();

    if request.detail == ReplayDetail::Showcase {
        encode_showcase(
            &request,
            temporary.as_ref(),
            staging_dir,
            cancellation,
            progress,
        )?;
    } else {
        encode_stages(
            &request,
            temporary.as_ref(),
            staging_dir,
            cancellation,
            progress,
        )?;
    }
    ensure_not_cancelled(cancellation)?;
    replace_file(temporary.as_ref(), &destination).map_err(|error| {
        tr_fmt(
            "Could not publish replay {destination}: {error}",
            &[("destination", &destination.display()), ("error", &error)],
        )
    })?;
    let _ = sync_parent_directory(directory);
    // The file is no longer at its temporary path.
    let _ = temporary.keep();
    Ok(destination)
}

/// Encodes the stages of `request` into the file at `path`.
///
/// The stages' pictures render while earlier frames are encoded, at most
/// [`PICTURES_AHEAD`] waiting, so only a few are held at once, however many
/// stages there are. A failure sets `cancellation` too, which stops the
/// picture still rendering.
fn encode_stages(
    request: &ReplayRequest,
    path: &Path,
    staging_dir: PathBuf,
    cancellation: &AtomicBool,
    progress: &mut (dyn FnMut(ReplayProgress) + Send),
) -> Result<(), ReplayError> {
    let original_state = ReplayRenderState::original(request.original_exposure);
    let final_state = ReplayRenderState::final_edit(request);
    let stages = replay_stage_plan(request);
    let canvas = video_canvas(request, final_state.geometry);
    // The original, the final edit and each stage that is not yet the latter.
    let stills = 2 + stages
        .iter()
        .filter(|stage| stage.state != final_state)
        .count();
    let progress = ProgressTracker::new(progress, stills, total_replay_frames(&stages) as usize);
    let mut renderer = StillRenderer::new(
        request,
        Canvas {
            size: canvas,
            framing: Framing::Whole,
        },
        staging_dir,
        cancellation,
        &progress,
        &final_state,
        [original_state.geometry, final_state.geometry]
            .into_iter()
            .chain(stages.iter().map(|stage| stage.state.geometry)),
    );
    // The opening compares the original with the final edit, so both render
    // first. The final edit is a render of the full request, not of the last
    // stage, so the last frame is right even if a setting of the edit is not
    // assigned to a stage.
    let last = FinalPicture {
        state: &final_state,
        picture: renderer.render(tr("final edit"), &final_state)?,
    };
    let original = renderer.render(tr("original"), &original_state)?;
    let mut encoder =
        ReplayEncoder::start(&*request.platform, path, canvas, cancellation, &progress)?;
    encode_while_rendering(
        &mut encoder,
        renderer,
        original,
        &last,
        &stages,
        cancellation,
    )?;
    ensure_not_cancelled(cancellation)?;
    encoder.finish()
}

/// Encodes the replay on this thread while `renderer` renders the pictures of
/// `stages` on another, which releases its GPU graph after the last.
fn encode_while_rendering<'a>(
    encoder: &mut ReplayEncoder<'_>,
    mut renderer: StillRenderer<'a>,
    original: Picture,
    last: &FinalPicture<'_>,
    stages: &'a [ReplayStage],
    cancellation: &AtomicBool,
) -> Result<(), ReplayError> {
    std::thread::scope(|scope| {
        let (sender, pictures) = mpsc::sync_channel(PICTURES_AHEAD);
        let rendering = std::thread::Builder::new()
            .name("calibraw-replay-stills".to_owned())
            .spawn_scoped(scope, move || {
                renderer.render_stages(stages, last, &sender);
            })
            .map_err(|error| {
                tr_fmt(
                    "Could not start edit replay export: {error}",
                    &[("error", &error)],
                )
            })?;
        let encoded = encoder.encode(original, &last.picture, stages, &pictures);
        if encoded.is_err() {
            cancellation.store(true, Ordering::Release);
        }
        // Wakes a renderer waiting to send the picture no one takes any more.
        drop(pictures);
        // A renderer that panicked sent no picture, which `encoded` reports.
        let _ = rendering.join();
        encoded
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_request() -> Option<ReplayRequest> {
        let calibraw_gpu::HeadlessDevice { device, queue, .. } =
            calibraw_gpu::request_headless_device(&calibraw_gpu::HeadlessDeviceRequest {
                label: "replay test",
                adapter: calibraw_gpu::HeadlessAdapter::Preferred(wgpu::PowerPreference::None),
                texture_dimension: wgpu::Limits::default().max_texture_dimension_2d,
            })
            .ok()?;
        let (width, height) = (96, 64);
        let rgb = (0..width * height)
            .flat_map(|index| {
                let (x, y) = (index % width, index / width);
                [x as f32 / width as f32, y as f32 / height as f32, 0.3]
            })
            .collect();
        let raw = LoadedRaw::from_scene_linear_rec2020(width as u32, height as u32, rgb).ok()?;
        let original_exposure = ExposureParams::scene_referred_default();
        let mut final_exposure = original_exposure;
        final_exposure.exposure = 0.8;
        Some(ReplayRequest {
            device,
            queue,
            raw: Arc::new(raw),
            original_exposure,
            final_exposure,
            final_geometry: GeometryTransform {
                crop: [0.1, 0.1, 0.9, 0.9],
                ..GeometryTransform::default()
            },
            final_masks: MaskStack::default(),
            final_remove: RemoveEditState::default(),
            final_look: None,
            final_local_white_balance: None,
            detail: ReplayDetail::Normal,
            gpu_export_prewarm: None,
            platform: crate::platform::fake::FakePlatform::new(
                crate::platform::PlatformCaps::DESKTOP,
            ),
        })
    }

    #[test]
    #[ignore = "renders on a wgpu adapter and encodes with FFmpeg (libx264)"]
    fn replay_renders_encodes_and_publishes_an_mp4() {
        let request = test_request().expect("a wgpu adapter");
        let expected_frames = total_replay_frames(&replay_stage_plan(&request)) as usize;
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("replay.mp4");
        let cancellation = Arc::new(AtomicBool::new(false));
        let mut events = Vec::new();

        let published = render_edit_replay(
            request,
            destination.clone(),
            &cancellation,
            &mut |progress| events.push(progress),
        )
        .unwrap();

        assert_eq!(published, destination);
        let bytes = std::fs::read(&destination).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp", "the output is an MP4 file");
        assert!(events
            .windows(2)
            .all(|pair| pair[1].fraction >= pair[0].fraction));
        // The last report covers every encoded frame.
        let last = events.last().unwrap();
        assert_eq!(last.total_frames, expected_frames);
        assert_eq!(last.completed_frames, last.total_frames);
        assert_eq!(
            std::fs::read_dir(directory.path()).unwrap().count(),
            1,
            "only the published MP4 remains"
        );
    }

    #[test]
    #[ignore = "renders on a wgpu adapter and encodes with FFmpeg (libx264)"]
    fn cancelled_replay_publishes_nothing_and_cleans_up() {
        let request = test_request().expect("a wgpu adapter");
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("replay.mp4");
        let cancellation = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancellation);

        let result = render_edit_replay(request, destination.clone(), &cancellation, &mut |_| {
            flag.store(true, Ordering::Release)
        });

        assert_eq!(result, Err(ReplayError::Cancelled));
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}
