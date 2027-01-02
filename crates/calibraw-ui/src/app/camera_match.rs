//! Camera match: the look fitted so the photo renders as its camera's own
//! JPEG preview does, or as an image of it the user chose
//! (`calibraw_core::pipeline::camera_look`).
//!
//! A look is fitted to one photo's own embedded preview or chosen image, and
//! no copy, paste or preset moves either to another photo ([`CameraMatch`]);
//! an exported edit file holds the whole edit and does. The setting is on
//! unless the user turned it off. A photo that opens without a sidecar while
//! it is on is fitted on the document-load worker, before the new-photo preset
//! applies and before the photo's start settles, so the look is part of how
//! the photo starts.
//!
//! A reset, and a paste with the Camera match category, set only whether
//! Camera match is on and its amount: a photo they turn on without a look of
//! its own waits for a fit ([`CameraMatch::Pending`]), which runs as a
//! foreground job while the photo is open and as it opens otherwise. The fit
//! fills in the pending match everywhere it is recorded, the open photo and
//! its edit history, as the photo's own fact rather than a new step.
//! Changing the camera profile fits the look again. The Camera match tile
//! fits it by hand, to the current scene rendering, which an edit that kept
//! the rendering of an earlier version takes with the look.
//!
//! The card's tabs choose what the photo is matched to. An image is picked and
//! read like an Image effect's (`effect_graphics.rs`), and the edit takes it
//! only once a look was fitted to it ([`CustomMatch`]). A fit that runs again
//! uses the image the edit keeps; a reset goes back to the embedded preview.
//! The tab offers the last image the edit let go of again.
//!
//! A fit the guard rejects, or a photo without a usable embedded preview,
//! leaves a pending match off with a diagnostics line; a fit started by hand
//! reports it in the error dialog, as does one to a chosen image. A fit that
//! cannot run is reported either way, and a pending match then stays pending;
//! as a photo opens, only one to a chosen image does ([`settle_opened_match`]).

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::camera_look::{
    fit_camera_look, CameraLook, CameraLookFit, CameraLookFitError, CameraMatch, FitStage,
    FitVerdict, MatchReference, ReferenceImage,
};
use crate::pipeline::{load_raw_embedded_thumbnail, CardSwitch, RawThumbnail, SceneRendering};
use std::sync::atomic::Ordering;

/// The title of the Camera match card, which its preview eye is keyed by.
pub(crate) const CAMERA_MATCH_CARD_TITLE: &str = "Camera match";
/// The long edge of the embedded preview a fit compares with.
const PREVIEW_EDGE: u32 = 512;
/// The long edge of the graph a fit started by hand renders on.
const MANUAL_FIT_EDGE: u32 = 512;

/// The embedded preview of the RAW at `path` for a fit; `None`, with a
/// diagnostics line, when it has none that can be read.
pub(in crate::app) fn read_camera_preview(path: &Path) -> Option<Arc<RawThumbnail>> {
    match load_raw_embedded_thumbnail(path, PREVIEW_EDGE) {
        Ok(preview) => Some(Arc::new(preview)),
        Err(error) => {
            calibraw_core::diagnostics::record(format!(
                "Camera match: the embedded preview could not be read: {error:#}"
            ));
            None
        }
    }
}

/// The picture a fit to `reference` compares the photo with: the image the
/// user chose, or the embedded preview `embedded` reads. The message a fit by
/// hand shows, with a diagnostics line, when it cannot be read.
pub(in crate::app) fn match_preview(
    reference: Option<&MatchReference>,
    embedded: impl FnOnce() -> Option<Arc<RawThumbnail>>,
) -> Result<Arc<RawThumbnail>, String> {
    let Some(image) = reference.and_then(MatchReference::image) else {
        return embedded().ok_or_else(|| no_preview_message(MatchSource::EmbeddedJpeg));
    };
    image.preview().map(Arc::new).map_err(|error| {
        calibraw_core::diagnostics::record(format!(
            "Camera match: the chosen image could not be read: {error}"
        ));
        tr_fmt("Could not load the image: {error}", &[("error", &error)])
    })
}

/// What a photo is matched to, which the Camera match card's tabs choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MatchSource {
    EmbeddedJpeg,
    CustomImage,
}

impl MatchSource {
    pub(in crate::app) fn of(reference: Option<&MatchReference>) -> Self {
        match reference {
            Some(MatchReference::Image(_)) => Self::CustomImage,
            Some(MatchReference::EmbeddedPreview) | None => Self::EmbeddedJpeg,
        }
    }

    /// The key of its tab's name in the language catalogs, for the edit
    /// history.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::EmbeddedJpeg => "Embedded JPEG",
            Self::CustomImage => "Custom image",
        }
    }
}

/// The Custom image tab of the open photo's Camera match card, beside what
/// the edit holds.
#[derive(Clone, Default)]
pub(crate) struct CustomMatch {
    /// The tab is open while the edit is not matched to an image, to choose
    /// one. It also shows the card of a photo that could not be matched.
    choosing: bool,
    /// The image the edit last let go of, so going back to the tab matches
    /// the photo to it again.
    last: Option<ReferenceImage>,
}

/// What the Camera match card shows.
pub(crate) struct CameraMatchCard {
    pub(crate) source: MatchSource,
    /// The chosen image: the edit's, or the one it last let go of.
    pub(crate) image: Option<ReferenceImage>,
    /// The edit is not matched to `image`, which the card offers to do.
    pub(crate) image_offered: bool,
    /// 0–1; `None` while Camera match is off.
    pub(crate) amount: Option<f32>,
}

/// Whether `raw`, read as `exposure` says, can be matched to its camera: a
/// camera RAW, not a rendered file, developed as it is rather than as a film
/// negative.
pub(in crate::app) fn camera_match_applies(raw: &LoadedRaw, exposure: &ExposureParams) -> bool {
    !raw.is_display_referred_raster() && exposure.film.is_positive()
}

/// Fits the camera look of `preview`, rendering the canonical edit of `raw`
/// (`ExposureParams::source_reference` of `exposure`) on `pipeline`, a graph
/// built for `raw`. Leaves the pipeline holding a canonical render, which the
/// caller replaces. The fit renders many times and fails before the next render
/// once `cancelled`.
pub(in crate::app) fn fit_on_pipeline(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &RawGpuPipeline,
    raw: &LoadedRaw,
    exposure: &ExposureParams,
    preview: &RawThumbnail,
    cancelled: &dyn Fn() -> bool,
) -> Result<CameraLookFit, CameraLookFitError> {
    let reference = exposure.source_reference();
    let masks = MaskStack::default();
    fit_camera_look(preview, raw.lens_vignetting(), |scene| {
        anyhow::ensure!(!cancelled(), "Camera match cancelled");
        let params = GpuParams::new(&reference, &masks, raw).with_scene_offsets(scene);
        pipeline.recompute(queue, device, &params);
        let rgba = pipeline.read_output_region_blocking(
            device,
            queue,
            0,
            0,
            pipeline.width,
            pipeline.height,
        )?;
        Ok(RawThumbnail {
            width: pipeline.width,
            height: pipeline.height,
            rgba,
        })
    })
}

/// The verdict and held-out CIEDE2000 of a fit, for diagnostics.
fn fit_summary(fit: &CameraLookFit) -> String {
    let mean = |stage| fit.score(stage).map_or(f32::NAN, |score| score.mean);
    let scene = fit.full_look.scene();
    let [red, blue] = scene.balance.red_blue_ev();
    format!(
        "{:?} by {}, held-out CIEDE2000 {:.2} canonical, {:.2} curve and matrix, {:.2} with residual, \
         {:.2}/{:.2} selected mean/p90, exposure {:+.2} EV, corners {:+.2} EV, \
         R/B {red:+.3}/{blue:+.3} EV, colour contrast {:.2}",
        fit.verdict,
        fit.approach.label(),
        mean(FitStage::Canonical),
        mean(FitStage::BakedMatrix),
        mean(FitStage::BakedResidual),
        fit.selected.mean,
        fit.selected.p90,
        scene.exposure_ev,
        scene.corner_ev,
        fit.worst_contrast
            .map_or(f32::NAN, |contrast| contrast.ratio()),
    )
}

/// Why a fit runs on the open photo.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CameraMatchRequest {
    /// The Camera match tile and card, which match the photo to this: every
    /// reason it leaves no look is reported.
    ByHand(MatchReference),
    /// A match a reset or a paste turned on ([`CameraMatch::Pending`]): a
    /// photo without a look to match turns it off, as a first open would
    /// leave it, without a report unless the user chose the image.
    Pending,
}

/// How a fit on the open photo ended.
pub(in crate::app) enum OpenPhotoFit {
    Fitted(CameraLook),
    /// The photo has no look to match (no usable embedded preview, a preview
    /// or image of another picture, or a fit the guard rejects), with the
    /// message a fit by hand shows.
    NotMatched(String),
    /// The fit could not run.
    Failed(String),
}

/// The image a fit matches a photo to, and what it is.
pub(in crate::app) struct FitTarget<'a> {
    pub(in crate::app) image: &'a RawThumbnail,
    pub(in crate::app) source: MatchSource,
}

/// Renders on a graph of its own and fits: for a fit on the open photo, and
/// for a batch export, which has no graph of its own until it exports.
pub(in crate::app) fn run_open_photo_fit(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    full_raw: &LoadedRaw,
    exposure: &ExposureParams,
    target: FitTarget<'_>,
    template: Option<&RawGpuProgramTemplate>,
    cancelled: &dyn Fn() -> bool,
) -> OpenPhotoFit {
    let reference = exposure.source_reference();
    if full_raw.uses_highlight_model(&reference) {
        full_raw.prime_highlight_model(&reference);
    }
    let proxy;
    let raw = if full_raw.width.max(full_raw.height) > MANUAL_FIT_EDGE {
        proxy = build_proxy(
            full_raw,
            ProxySpec {
                max_edge: MANUAL_FIT_EDGE,
            },
        );
        &proxy
    } else {
        full_raw
    };
    let quality = ProcessingQuality::Preview;
    let mut options = PipelineOptions::new(quality).mask_atlas_edge(64);
    if let Some(template) = template.filter(|template| template.fits(raw, quality)) {
        options = options.programs(template);
    }
    let params = GpuParams::new(&reference, &MaskStack::default(), raw);
    let pipeline = match RawGpuPipeline::new(device, queue, raw, &params, options) {
        Ok(pipeline) => pipeline,
        Err(error) => return OpenPhotoFit::Failed(prepare_failed_message(&format!("{error:#}"))),
    };
    let FitTarget { image, source } = target;
    fit_outcome(
        fit_on_pipeline(device, queue, &pipeline, raw, exposure, image, cancelled),
        source,
    )
}

/// How a fit to `source` ended, as a fit started by hand reports it, with a
/// diagnostics line.
pub(in crate::app) fn fit_outcome(
    result: Result<CameraLookFit, CameraLookFitError>,
    source: MatchSource,
) -> OpenPhotoFit {
    let fit = match result {
        Ok(fit) => fit,
        Err(error) => {
            calibraw_core::diagnostics::record(format!("Camera match not fitted: {error}"));
            return fit_error_outcome(&error, source);
        }
    };
    calibraw_core::diagnostics::record(format!("Camera match: {}", fit_summary(&fit)));
    match (fit.verdict, fit.look) {
        (FitVerdict::Rejected, _) | (_, None) => {
            OpenPhotoFit::NotMatched(not_matched_message(source))
        }
        (_, Some(look)) => OpenPhotoFit::Fitted(look),
    }
}

/// The Camera match a pending `state` renders with outside the editor (a
/// batch export, an edited thumbnail), from `fit`, the outcome of fitting the
/// photo there; `fit` is `None` for a photo that cannot be fitted (no
/// embedded preview, not a camera RAW developed as a positive). As opening
/// the photo would, a photo without a look to match renders without one; a
/// fit that could not run is an error, so nothing renders without the look.
/// The result is not saved: the photo keeps its pending match, which its next
/// open fits and saves. Other states are returned as they are.
pub(in crate::app) fn settle_pending_camera_match(
    state: CameraMatch,
    fit: Option<OpenPhotoFit>,
    label: &str,
) -> Result<CameraMatch, String> {
    match fit {
        Some(OpenPhotoFit::Fitted(look)) => Ok(state.resolved(Some(&look))),
        Some(OpenPhotoFit::Failed(error)) => Err(error),
        Some(OpenPhotoFit::NotMatched(reason)) => {
            calibraw_core::diagnostics::record(format!(
                "Camera match for {label} left no look: {reason}"
            ));
            Ok(state.resolved(None))
        }
        None => Ok(state.resolved(None)),
    }
}

/// The Camera match a photo opens with, from its pending `state` and `fit`,
/// the outcome of fitting it as it opens, and what to tell the user about it;
/// `fit` is `None` for a photo that cannot be matched (not a camera RAW
/// developed as a positive). A photo without a look to match is left without
/// one. An image the user chose is not dropped with it: `custom` offers it
/// again, and a fit to it that could not run is left to the next open. Other
/// states are returned as they are.
pub(in crate::app) fn settle_opened_match(
    state: CameraMatch,
    fit: Option<OpenPhotoFit>,
    custom: &mut CustomMatch,
) -> (CameraMatch, Option<String>) {
    if !state.is_pending() {
        return (state, None);
    }
    let image = state.reference_image().cloned();
    let report = match fit {
        Some(OpenPhotoFit::Fitted(look)) => return (state.resolved(Some(&look)), None),
        Some(OpenPhotoFit::Failed(error)) if image.is_some() => return (state, Some(error)),
        Some(OpenPhotoFit::NotMatched(reason)) if image.is_some() => Some(reason),
        Some(OpenPhotoFit::Failed(_) | OpenPhotoFit::NotMatched(_)) | None => None,
    };
    if image.is_some() {
        *custom = CustomMatch {
            choosing: true,
            last: image,
        };
    }
    (state.resolved(None), report)
}

fn fit_error_outcome(error: &CameraLookFitError, source: MatchSource) -> OpenPhotoFit {
    let message = match error {
        CameraLookFitError::PreviewTooSmall { .. } => no_preview_message(source),
        CameraLookFitError::AchromaticPreview => match source {
            MatchSource::EmbeddedJpeg => tr(
                "The photo's embedded preview is black and white, so it has no colors to match.",
            )
            .to_owned(),
            MatchSource::CustomImage => {
                tr("The image is black and white, so it has no colors to match.").to_owned()
            }
        },
        CameraLookFitError::Alignment { .. } | CameraLookFitError::TooFewSamples { .. } => {
            match source {
                MatchSource::EmbeddedJpeg => {
                    tr("The photo's embedded preview does not show the same picture as the RAW.")
                        .to_owned()
                }
                MatchSource::CustomImage => tr(
                    "The image does not show the same picture as the RAW. Choose a version of this photo that is not cropped or rotated differently.",
                )
                .to_owned(),
            }
        }
        CameraLookFitError::Render(error) => {
            return OpenPhotoFit::Failed(prepare_failed_message(error))
        }
        CameraLookFitError::Solve => not_matched_message(source),
    };
    OpenPhotoFit::NotMatched(message)
}

fn no_preview_message(source: MatchSource) -> String {
    match source {
        MatchSource::EmbeddedJpeg => {
            tr("The photo has no embedded preview that can be compared with it.").to_owned()
        }
        MatchSource::CustomImage => {
            tr("The image is too small to be compared with the photo.").to_owned()
        }
    }
}

fn not_matched_message(source: MatchSource) -> String {
    match source {
        MatchSource::EmbeddedJpeg => {
            tr("The camera's look could not be matched closely enough for this photo.").to_owned()
        }
        MatchSource::CustomImage => {
            tr("The image's look could not be matched closely enough for this photo.").to_owned()
        }
    }
}

fn prepare_failed_message(error: &dyn std::fmt::Display) -> String {
    tr_fmt(
        "Could not prepare the photo for Camera match: {error}",
        &[("error", &format!("{error:#}"))],
    )
}

impl CalibRawApp {
    /// Whether photos are matched to their camera's look: on unless the user
    /// turned it off, also before the setup question is answered.
    pub(crate) fn camera_match_enabled(&self) -> bool {
        self.preferences.camera_match_new_photos != Some(false)
    }

    /// Gives the open photo the Camera match a first open gives it, for a
    /// reset of its adjustments: with Camera match on, at the default
    /// amount, its own look or a fit when it has none; with it off, or for a
    /// photo it does not apply to, none. Part of the reset's edit.
    pub(in crate::app) fn reset_camera_match(&mut self) {
        let next = if self.camera_match_enabled() && self.camera_match_offered() {
            self.develop.camera_match.clone().reset()
        } else {
            CameraMatch::Off
        };
        self.withdraw_image_choice();
        self.install_camera_match(next);
    }

    /// Closes the Custom image tab, and forgets a fit by hand that waits.
    fn withdraw_image_choice(&mut self) {
        self.develop.custom_match.choosing = false;
        self.develop.camera_match_requested = None;
    }

    /// Renders the open photo's scene as `rendering` does; whether that
    /// changed it. The canonical rendering keeps the choice
    /// (`ExposureParams::source_reference`), so the masks drawn from it are
    /// out of date and a fitted look waits for a new fit. Part of the edit the
    /// caller makes, which it renders.
    pub(in crate::app) fn replace_scene_rendering(&mut self, rendering: SceneRendering) -> bool {
        if self.develop.exposure.scene_rendering == rendering {
            return false;
        }
        self.develop.exposure.scene_rendering = rendering;
        self.note_mask_source_changed();
        self.develop.camera_match = std::mem::take(&mut self.develop.camera_match).awaiting_refit();
        true
    }

    /// Whether the open photo can be matched to its camera, so the Camera
    /// match tile is offered.
    pub(crate) fn camera_match_offered(&self) -> bool {
        self.develop
            .original_raw
            .as_deref()
            .is_some_and(|raw| camera_match_applies(raw, &self.develop.exposure))
    }

    /// What the Camera match card shows; `None` without a card: while Camera
    /// match is off, unless its Custom image tab is open.
    pub(crate) fn camera_match_card(&self) -> Option<CameraMatchCard> {
        let state = &self.develop.camera_match;
        let choosing = self.develop.custom_match.choosing && self.camera_match_offered();
        if state.is_off() && !choosing {
            return None;
        }
        Some(CameraMatchCard {
            source: if choosing {
                MatchSource::CustomImage
            } else {
                MatchSource::of(state.reference())
            },
            image: if choosing {
                self.develop.custom_match.last.clone()
            } else {
                state.reference_image().cloned()
            },
            image_offered: choosing,
            amount: state.component(),
        })
    }

    /// Whether the open photo's Camera match renders and waits for a fit
    /// that is running or about to start: an export of the photo waits for
    /// it, as it renders with the look the fit gives.
    pub(in crate::app) fn camera_match_fit_awaited(&self) -> bool {
        self.develop.camera_match.is_pending()
            && self.develop.exposure.card_on(CardSwitch::CameraMatch)
            && (self.develop.camera_match_requested.is_some()
                || self.foreground_operation_is(ForegroundOperationKind::CameraMatch))
    }

    /// Makes `state` the open photo's Camera match and renders it. The Custom
    /// image tab offers an image it no longer holds.
    fn replace_camera_match(&mut self, state: CameraMatch) {
        let previous = std::mem::replace(&mut self.develop.camera_match, state);
        if let Some(image) = previous.reference_image() {
            if self.develop.camera_match.reference_image() != Some(image) {
                self.develop.custom_match.last = Some(image.clone());
            }
        }
        self.sync_preview_look();
    }

    /// Makes `state` the open photo's Camera match and renders it; a pending
    /// one is fitted next. The card shows what a `state` matched to something
    /// else is matched to.
    pub(in crate::app) fn install_camera_match(&mut self, state: CameraMatch) {
        let pending = state.is_pending();
        if state.reference() != self.develop.camera_match.reference() {
            self.develop.custom_match.choosing = false;
        }
        self.replace_camera_match(state);
        if pending && !self.foreground_operation_is(ForegroundOperationKind::CameraMatch) {
            self.request_camera_match_for(CameraMatchRequest::Pending);
        }
    }

    fn set_camera_match(&mut self, state: CameraMatch) {
        if self.develop.camera_match == state {
            return;
        }
        self.install_camera_match(state);
        self.note_edit_changed();
    }

    /// Sets the amount of Camera match, 0–1, while it is on.
    pub(crate) fn set_camera_match_amount(&mut self, amount: f32) {
        if !self.develop.camera_match.is_off() {
            let state = self.develop.camera_match.clone().with_amount(amount);
            self.set_camera_match(state);
        }
    }

    /// Turns Camera match off as a change of the edit, and closes its card.
    pub(crate) fn remove_camera_match(&mut self) {
        self.withdraw_image_choice();
        self.set_camera_match(CameraMatch::Off);
    }

    /// Opens a tab of the Camera match card. The photo is matched to what the
    /// tab stands for, once there is an image for the Custom image tab.
    pub(crate) fn select_match_source(&mut self, source: MatchSource) {
        let matched = !self.develop.camera_match.is_off()
            && MatchSource::of(self.develop.camera_match.reference()) == source;
        if matched {
            self.develop.custom_match.choosing = false;
            return;
        }
        match (source, self.develop.custom_match.last.clone()) {
            (MatchSource::EmbeddedJpeg, _) => self.request_camera_match(),
            (MatchSource::CustomImage, Some(image)) => self.match_reference_image(image),
            (MatchSource::CustomImage, None) => self.develop.custom_match.choosing = true,
        }
    }

    /// Asks for a fit to `image`, which the edit takes once a look is fitted.
    pub(in crate::app) fn match_reference_image(&mut self, image: ReferenceImage) {
        self.request_camera_match_for(CameraMatchRequest::ByHand(MatchReference::Image(image)));
    }

    /// Fills in the pending match of the open photo and of its edit history
    /// with the outcome of its fit (`CameraMatch::resolved`) and saves it.
    /// Not a step of its own: the fit is a fact of the photo.
    fn resolve_pending_camera_match(&mut self, fitted: Option<&CameraLook>) {
        self.persistence
            .history
            .resolve_pending_camera_match(self.develop.camera_match.reference(), fitted);
        let resolved = self.develop.camera_match.clone().resolved(fitted);
        self.replace_camera_match(resolved);
        self.queue_explicit_sidecar_save();
    }

    /// Asks for a fit to the embedded preview by hand, which the next frame
    /// starts.
    pub(crate) fn request_camera_match(&mut self) {
        self.request_camera_match_for(CameraMatchRequest::ByHand(MatchReference::EmbeddedPreview));
    }

    /// A fit by hand goes before a pending match, which is asked for again
    /// once it has ended.
    fn request_camera_match_for(&mut self, request: CameraMatchRequest) {
        let requested = &mut self.develop.camera_match_requested;
        if request != CameraMatchRequest::Pending || requested.is_none() {
            *requested = Some(request);
        }
        self.egui_ctx.request_repaint();
    }

    /// Asks for the fit of a match still pending after a fit by hand.
    fn request_pending_camera_match(&mut self) {
        if self.develop.camera_match.is_pending() {
            self.request_camera_match_for(CameraMatchRequest::Pending);
        }
    }

    /// Starts the fit [`Self::request_camera_match`] or a pending match asked
    /// for.
    pub(in crate::app) fn start_requested_camera_match(&mut self, frame: &eframe::Frame) {
        let Some(request) = self.develop.camera_match_requested.take() else {
            return;
        };
        if self.foreground_operation_active() || self.lens_correction_busy() {
            match request {
                CameraMatchRequest::ByHand(MatchReference::EmbeddedPreview) => {
                    self.announce(
                        tr("Finish or cancel the current editing operation first.").to_owned(),
                    );
                    self.request_pending_camera_match();
                }
                // Started once the other operation has ended: it may have
                // begun while the image was being picked.
                CameraMatchRequest::ByHand(MatchReference::Image(_))
                | CameraMatchRequest::Pending => {
                    self.develop.camera_match_requested = Some(request);
                }
            }
            return;
        }
        if request == CameraMatchRequest::Pending && !self.develop.camera_match.is_pending() {
            return;
        }
        let Some(full_raw) = self.develop.loaded_raw.as_ref().map(Arc::clone) else {
            return;
        };
        if !self.camera_match_offered() {
            // A rendered photo or a negative has no look to match.
            if request == CameraMatchRequest::Pending {
                self.resolve_pending_camera_match(None);
            }
            return;
        }
        let Some(render_state) = frame.wgpu_render_state() else {
            self.report_error(
                ErrorKind::CameraMatch,
                tr("eframe is not running with the wgpu backend.").to_owned(),
            );
            return;
        };
        let device = render_state.device.clone();
        let queue = render_state.queue.clone();
        let mut exposure = self.develop.exposure;
        let reference = match &request {
            CameraMatchRequest::ByHand(reference) => {
                exposure.scene_rendering = SceneRendering::default();
                reference.clone()
            }
            CameraMatchRequest::Pending => self
                .develop
                .camera_match
                .reference()
                .cloned()
                .unwrap_or_default(),
        };
        let source = MatchSource::of(Some(&reference));
        let kept_preview = self.develop.camera_preview.clone();
        let path = self.develop.current_path.clone();
        let template = self
            .preview
            .pipeline()
            .map(RawGpuPipeline::program_template)
            .or_else(|| self.preview.program_template.clone());
        let cancellation = Arc::new(AtomicBool::new(false));
        let worker_cancellation = Arc::clone(&cancellation);
        let repaint = self.egui_ctx.clone();
        let (sender, receiver) = mpsc::channel();
        let spawn_result = std::thread::Builder::new()
            .name("calibraw-camera-match".to_owned())
            .spawn(move || {
                let preview = match_preview(Some(&reference), || {
                    kept_preview.or_else(|| path.as_deref().and_then(read_camera_preview))
                });
                let result = match preview {
                    Ok(preview) => run_open_photo_fit(
                        &device,
                        &queue,
                        &full_raw,
                        &exposure,
                        FitTarget {
                            image: &preview,
                            source,
                        },
                        template.as_ref(),
                        &|| worker_cancellation.load(Ordering::Acquire),
                    ),
                    Err(message) => OpenPhotoFit::NotMatched(message),
                };
                let _ = sender.send(result);
                repaint.request_repaint();
            });
        match spawn_result {
            Ok(_) => {
                self.begin_foreground_operation(ForegroundOperation {
                    kind: ForegroundOperationKind::CameraMatch,
                    document_id: self.persistence.document_generation,
                    cancellation,
                    progress: ForegroundProgress::indeterminate(match source {
                        MatchSource::EmbeddedJpeg => {
                            tr("Comparing the photo with its embedded preview…")
                        }
                        MatchSource::CustomImage => tr("Comparing the photo with the image…"),
                    }),
                    cancelling: false,
                    receiver: ForegroundOperationReceiver::CameraMatch(receiver),
                    context: ForegroundOperationContext::CameraMatch(request),
                });
            }
            Err(error) => self.report_error(
                ErrorKind::CameraMatch,
                tr_fmt(
                    "Could not start {action}: {error}",
                    &[("action", &tr(CAMERA_MATCH_CARD_TITLE)), ("error", &error)],
                ),
            ),
        }
    }

    pub(in crate::app) fn poll_camera_match_worker(&mut self) {
        if !self.foreground_operation_is(ForegroundOperationKind::CameraMatch) {
            return;
        }
        let Some(operation) = self.foreground_operation.take() else {
            return;
        };
        let ForegroundOperationReceiver::CameraMatch(receiver) = &operation.receiver else {
            self.foreground_operation = Some(operation);
            return;
        };
        let ForegroundOperationContext::CameraMatch(request) = &operation.context else {
            self.foreground_operation = Some(operation);
            return;
        };
        let request = request.clone();
        let (events, disconnected) = drain_worker_events(Some(receiver), |_| true);
        let result = match events.into_iter().next() {
            Some(result) => result,
            None if disconnected => OpenPhotoFit::Failed(tr_fmt(
                "The {action} worker stopped unexpectedly.",
                &[("action", &tr(CAMERA_MATCH_CARD_TITLE))],
            )),
            None => {
                self.foreground_operation = Some(operation);
                return;
            }
        };
        if !operation.accepts_result(self.persistence.document_generation) {
            return;
        }
        let by_hand = request != CameraMatchRequest::Pending;
        let card_shown = self.camera_match_card().is_some();
        match (result, request) {
            (OpenPhotoFit::Fitted(mut look), CameraMatchRequest::ByHand(reference)) => {
                // A look fitted to another reference keeps the amount.
                if let Some(amount) = self.develop.camera_match.component() {
                    look.set_amount(amount);
                }
                self.develop.custom_match.choosing = false;
                // The rendering the look was fitted to.
                let rendering_changed = self.replace_scene_rendering(SceneRendering::default());
                self.set_camera_match(CameraMatch::Fitted { look, reference });
                if rendering_changed {
                    self.mark_pipeline_dirty();
                }
            }
            (OpenPhotoFit::Fitted(look), CameraMatchRequest::Pending) => {
                self.resolve_pending_camera_match(Some(&look));
            }
            // As a first open leaves such a photo.
            (OpenPhotoFit::NotMatched(reason), CameraMatchRequest::Pending) => {
                calibraw_core::diagnostics::record(format!(
                    "Camera match turned on without a look to match: {reason}"
                ));
                let image_chosen = self.develop.camera_match.reference_image().is_some();
                self.resolve_pending_camera_match(None);
                if image_chosen {
                    self.develop.custom_match.choosing = true;
                    self.report_error(ErrorKind::CameraMatch, reason);
                }
            }
            (OpenPhotoFit::NotMatched(reason), CameraMatchRequest::ByHand(_)) => {
                // The card offers an image in place of the embedded preview.
                self.develop.custom_match.choosing |= self.develop.camera_match.is_off();
                self.report_error(ErrorKind::CameraMatch, reason);
            }
            // A pending match stays pending, so the photo is fitted when it
            // next opens.
            (OpenPhotoFit::Failed(error), _) => {
                self.report_error(ErrorKind::CameraMatch, error);
            }
        }
        if by_hand {
            self.request_pending_camera_match();
            if !card_shown && self.camera_match_card().is_some() {
                self.develop_ui.reveal_camera_match_card = true;
            }
        }
        self.egui_ctx.request_repaint();
    }
}
