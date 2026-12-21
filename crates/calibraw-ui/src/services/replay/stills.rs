//! The pictures a replay shows: the photo at each edit state, fitted to the
//! video frame, with the highlight of the mask a stage applies.
//!
//! Every state renders from one copy of the photo ([`ReducedPhoto`]), reduced
//! as far as the video allows. Where the GPU has no room for a copy with a
//! pixel for each the video shows, as when a phone replays a tight crop, or
//! that render fails, the states render through the tiled export instead,
//! which needs less GPU memory and far more time.

use super::frames::{fit_to_canvas, fitted_rect};
use super::highlight::mask_highlight;
use super::plan::{ReplayRenderState, ReplayStage};
use super::progress::{ProgressTracker, StillCost};
use super::reduced::ReducedPhoto;
use super::{ensure_not_cancelled, ReplayError, ReplayRequest};
use crate::pipeline::{
    proxy_detail_edge, render_export_still, GeometryTransform, LoadedRaw, RawGpuPipeline,
    RawThumbnail, StillExportJob,
};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::SyncSender;
use std::sync::Arc;

/// Pixels of the reduced photo across each pixel of the video, so that the
/// resampling of a crop, a rotation and the fit to the frame stays sharp. An
/// uncropped 24-megapixel Bayer photo can still be reduced this far without
/// losing them ([`proxy_detail_edge`]).
const REDUCED_OVERSAMPLING: f64 = 1.5;

/// Tightly packed RGB pixels of a whole video frame, held by the renderer and
/// the encoder at once.
pub(super) type Picture = Arc<Vec<u8>>;

/// What the encoder needs to show one stage.
pub(super) struct StagePicture {
    pub(super) photo: Picture,
    /// The area of the stage's mask, one byte per frame pixel
    /// ([`mask_highlight`]).
    pub(super) highlight: Option<Vec<u8>>,
}

/// The last picture of the replay, rendered before its stages.
pub(super) struct FinalPicture<'a> {
    pub(super) state: &'a ReplayRenderState,
    pub(super) picture: Picture,
}

/// Renders the pictures of `request` for a video frame of `canvas` pixels.
pub(super) struct StillRenderer<'a> {
    request: &'a ReplayRequest,
    canvas: [u32; 2],
    /// Where an export stages what does not fit in memory.
    staging_dir: PathBuf,
    cancellation: &'a AtomicBool,
    progress: &'a ProgressTracker<'a>,
    /// `None` once the states render through the export.
    reduced: Option<ReducedPhoto<'a>>,
}

impl<'a> StillRenderer<'a> {
    /// `final_state` is the state to render first; `geometries` are those of
    /// every state.
    pub(super) fn new(
        request: &'a ReplayRequest,
        canvas: [u32; 2],
        staging_dir: PathBuf,
        cancellation: &'a AtomicBool,
        progress: &'a ProgressTracker<'a>,
        final_state: &ReplayRenderState,
        geometries: impl Iterator<Item = GeometryTransform>,
    ) -> Self {
        let mut renderer = Self {
            request,
            canvas,
            staging_dir,
            cancellation,
            progress,
            reduced: None,
        };
        let edges = ReducedEdges::for_geometries(&request.raw, canvas, geometries);
        let edge = edges.fitting(|requested| {
            RawGpuPipeline::worker_graph_edge(
                &request.device,
                &request.raw,
                requested,
                final_state.masks.masks.len(),
            )
        });
        let reduced = if edge >= edges.least {
            ReducedPhoto::new(request, edge, final_state)
        } else {
            Err(anyhow::anyhow!(
                "the GPU has room for {edge} px and the video shows {} px",
                edges.least
            ))
        };
        match reduced {
            Ok(reduced) => {
                calibraw_core::diagnostics::record(format!(
                    "Edit replay renders the photo at {edge} px"
                ));
                renderer.reduced = Some(reduced);
            }
            Err(error) => renderer.use_exports(&error),
        }
        renderer
    }

    /// Renders this and every later state through the export.
    fn use_exports(&mut self, reason: &anyhow::Error) {
        let message = format!("Edit replay renders its stills through the export: {reason:#}");
        log::warn!("{message}");
        calibraw_core::diagnostics::record(message);
        self.reduced = None;
        self.progress.set_still_cost(StillCost::Export);
    }

    /// The photo at `state`, which `label` names in the progress.
    pub(super) fn render(
        &mut self,
        label: &str,
        state: &'a ReplayRenderState,
    ) -> Result<Picture, ReplayError> {
        ensure_not_cancelled(self.cancellation)?;
        self.progress.still_rendering(label, 0.0);
        let reduced = self.reduced.as_mut().map(|reduced| reduced.render(state));
        let still = match reduced {
            Some(Ok(still)) => still,
            Some(Err(error)) => {
                self.use_exports(&error);
                self.export(label, state)?
            }
            None => self.export(label, state)?,
        };
        let picture = fit_to_canvas(&still, self.photo_rect(state.geometry), self.canvas);
        self.progress.still_rendered();
        Ok(Arc::new(picture))
    }

    /// The photo at `state` exported at the size the video shows it.
    fn export(&self, label: &str, state: &ReplayRenderState) -> Result<RawThumbnail, ReplayError> {
        let [_, _, width, height] = self.photo_rect(state.geometry);
        let still = render_export_still(
            &StillExportJob {
                device: &self.request.device,
                queue: &self.request.queue,
                raw: &self.request.raw,
                geometry: state.geometry,
                exposure: &state.exposure,
                masks: &state.masks,
                remove: &state.remove,
                look: state.look.as_ref(),
                long_edge: width.max(height),
                staging_dir: &self.staging_dir,
                cancellation: self.cancellation,
                program_prewarm: self.request.gpu_export_prewarm.as_deref(),
            },
            |completed, total| {
                self.progress
                    .still_rendering(label, completed as f32 / total.max(1) as f32);
            },
        );
        // A cancelled export reports an error; the flag decides which it was.
        ensure_not_cancelled(self.cancellation)?;
        still.map_err(|error| ReplayError::Failed(format!("{error:#}")))
    }

    /// Renders the picture of each of `stages` in order into `pictures`. Ends
    /// after the first failure, which it sends too, or once the receiver is
    /// gone. A stage that completes the edit shows `last` itself.
    pub(super) fn render_stages(
        &mut self,
        stages: &'a [ReplayStage],
        last: &FinalPicture<'_>,
        pictures: &SyncSender<Result<StagePicture, ReplayError>>,
    ) {
        for stage in stages {
            let photo = if stage.state == *last.state {
                Ok(Arc::clone(&last.picture))
            } else {
                self.render(&stage.title, &stage.state)
            };
            let picture = photo.map(|photo| StagePicture {
                photo,
                highlight: self.highlight(stage),
            });
            let failed = picture.is_err();
            if pictures.send(picture).is_err() || failed {
                return;
            }
        }
    }

    /// The area of the mask `stage` applies. Mask stages follow every geometry
    /// stage, so the previous picture frames the photo as this one does and
    /// the highlight fits both.
    fn highlight(&self, stage: &ReplayStage) -> Option<Vec<u8>> {
        let index = stage.highlight?;
        let [canvas_width, canvas_height] = self.canvas;
        Some(mask_highlight(
            &stage.state.masks,
            index,
            &self.request.raw,
            stage.state.geometry,
            self.photo_rect(stage.state.geometry),
            canvas_width,
            canvas_height,
        ))
    }

    /// Where the frame shows the photo with `geometry`.
    fn photo_rect(&self, geometry: GeometryTransform) -> [u32; 4] {
        fitted_rect(cropped_size(&self.request.raw, geometry), self.canvas)
    }
}

/// Pixels of the photo `geometry` keeps, at the photo's own size.
pub(super) fn cropped_size(raw: &LoadedRaw, geometry: GeometryTransform) -> [u32; 2] {
    geometry
        .sanitized()
        .crop_pixel_dimensions(raw.width, raw.height)
        .into()
}

/// Long edges to render the photo at, in pixels and at most its own.
struct ReducedEdges {
    /// The photo's own, where a reduced copy cannot hold the detail that
    /// [`Self::wanted`] is for ([`proxy_detail_edge`]): after a tight crop and
    /// on most X-Trans photos.
    whole: Option<u32>,
    /// [`REDUCED_OVERSAMPLING`] pixels for each the video shows, capped at
    /// [`proxy_detail_edge`] so a fallback proxy never allocates pixels without
    /// extra detail.
    wanted: u32,
    /// One pixel for each the video shows; with fewer the stills would look
    /// softer than exported ones.
    least: u32,
}

impl ReducedEdges {
    /// For a photo shown on `canvas` with each of `geometries`, of which the
    /// tightest crop decides.
    fn for_geometries(
        raw: &LoadedRaw,
        canvas: [u32; 2],
        geometries: impl Iterator<Item = GeometryTransform>,
    ) -> Self {
        let scale = geometries
            .map(|geometry| {
                let size = cropped_size(raw, geometry);
                let [_, _, shown_width, _] = fitted_rect(size, canvas);
                f64::from(shown_width) / f64::from(size[0].max(1))
            })
            .fold(0.0, f64::max);
        let whole = raw.width.max(raw.height);
        let detail = proxy_detail_edge(raw);
        let edge = |scale: f64| (f64::from(whole) * scale.min(1.0)).ceil().max(1.0) as u32;
        let wanted = edge(scale * REDUCED_OVERSAMPLING);
        Self {
            whole: (wanted > detail).then_some(whole),
            wanted: wanted.min(detail),
            least: edge(scale),
        }
    }

    /// The edge to render at when the GPU has room for `room(edge)` of a
    /// requested `edge`.
    fn fitting(&self, room: impl Fn(u32) -> u32) -> u32 {
        self.whole
            .filter(|&whole| room(whole) == whole)
            .unwrap_or_else(|| room(self.wanted))
    }
}
