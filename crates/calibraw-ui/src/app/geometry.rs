//! Geometry edits that refit the crop: the straighten rotation, from a drag on the photo or the
//! angle wheel, the straighten line or an automatic estimate, and the perspective correction,
//! from guides or an automatic estimate, and running the automatic estimates as foreground
//! operations.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{
    estimate_perspective, estimate_straighten_rotation, solve_guided_perspective,
    LineAnalysisImage, PerspectiveCorrection,
};
use std::sync::atomic::Ordering;

/// What an automatic geometry job estimates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutoGeometry {
    /// The straighten rotation that levels the photo.
    Straighten,
    /// The perspective correction and straighten rotation that make its lines upright.
    Perspective,
}

impl AutoGeometry {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Straighten => tr("Straightening"),
            Self::Perspective => tr("Correcting perspective"),
        }
    }

    const fn error_kind(self) -> ErrorKind {
        match self {
            Self::Straighten => ErrorKind::Straighten,
            Self::Perspective => ErrorKind::Perspective,
        }
    }

    /// Whether the estimate depends on `geometry` only through what `started` also has: the
    /// flips and skews, and for straightening the perspective correction it keeps.
    fn still_applies(self, started: GeometryTransform, current: GeometryTransform) -> bool {
        current.flip_horizontal == started.flip_horizontal
            && current.flip_vertical == started.flip_vertical
            && current.horizontal_skew_degrees == started.horizontal_skew_degrees
            && current.vertical_skew_degrees == started.vertical_skew_degrees
            && (self == Self::Perspective || current.perspective == started.perspective)
    }
}

/// The geometry an automatic job suggests, replacing the current rotation and perspective
/// correction; straightening keeps the correction it started with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AutoGeometryEstimate {
    rotation_degrees: f32,
    perspective: PerspectiveCorrection,
}

/// The worker's outcome: an estimate, `None` when the photo has no clear straight edges, or a
/// message describing why the image could not be analysed.
pub(crate) type AutoGeometryResult = Result<Option<AutoGeometryEstimate>, String>;

impl CalibRawApp {
    /// Sets the fine rotation and refits the crop. Returns whether the rotation changed.
    pub(crate) fn set_straighten_rotation(&mut self, degrees: f32) -> bool {
        self.set_rotation_and_perspective(degrees, self.develop.geometry.perspective)
    }

    /// Sets the fine rotation to `degrees` in the steps of the Angle slider, which a drag or
    /// the angle wheel sets by hand, and refits the crop.
    pub(crate) fn turn_photo_to(&mut self, degrees: f32) {
        /// Steps in a degree.
        const STEPS: f32 = 10.0;
        self.set_straighten_rotation((degrees * STEPS).round() / STEPS);
    }

    pub(crate) fn apply_crop_wheel_action(&mut self, action: CropWheelAction) {
        match action {
            CropWheelAction::Grab => {
                self.develop_ui.crop_turn = Some(CropTurn::Wheel {
                    rotation: self.develop.geometry.rotation_degrees,
                });
            }
            CropWheelAction::Turn(degrees) => {
                // A second finger ends the drag while the first still moves the wheel.
                let Some(CropTurn::Wheel { rotation }) = &mut self.develop_ui.crop_turn else {
                    return;
                };
                let max = GeometryTransform::MAX_ROTATION_DEGREES;
                *rotation = (*rotation + degrees).clamp(-max, max);
                let rotation = *rotation;
                self.turn_photo_to(rotation);
            }
            CropWheelAction::Set(degrees) => self.turn_photo_to(degrees),
        }
    }

    /// Width and height of the open photo's source, in pixels.
    pub(crate) fn source_dimensions(&self) -> Option<(u32, u32)> {
        self.develop
            .loaded_raw
            .as_ref()
            .map(|raw| (raw.width, raw.height))
    }

    /// Restores the last crop the user set, in the chosen aspect ratio, and fits it inside the
    /// transformed source, so repeated rotation, skew or perspective changes do not keep
    /// shrinking it. The ratio is applied again because the crop is stored relative to the
    /// corrected frame, whose shape the perspective correction changes.
    pub(crate) fn refit_crop(&mut self, source_width: u32, source_height: u32) {
        let reference = *self
            .develop_ui
            .crop_constraint_reference
            .get_or_insert(self.develop.geometry.crop);
        let geometry = &mut self.develop.geometry;
        geometry.crop = reference;
        geometry.conform_crop_to_aspect(source_width, source_height);
        geometry.fit_crop_inside_transformed_source(source_width, source_height);
    }

    /// The 35 mm-equivalent focal length a new perspective correction of the open photo is
    /// made with.
    pub(crate) fn perspective_focal_length(&self) -> f32 {
        PerspectiveCorrection::focal_length_35mm_for(
            self.develop
                .original_raw
                .as_ref()
                .map_or(0.0, |raw| raw.focal_length),
            self.develop.lens_correction.catalog.camera_crop_factor,
        )
    }

    /// The open photo's 35 mm-equivalent focal length, when its metadata and the lens database
    /// state it.
    pub(crate) fn known_focal_length(&self) -> Option<f32> {
        PerspectiveCorrection::known_focal_length_35mm(
            self.develop.original_raw.as_ref()?.focal_length,
            self.develop.lens_correction.catalog.camera_crop_factor,
        )
    }

    /// Whether an automatic geometry job can start: a photo is open, no other foreground job
    /// runs and no lens correction is about to replace the source pixels.
    pub(crate) fn auto_geometry_available(&self) -> bool {
        self.develop.loaded_raw.is_some()
            && !self.foreground_operation_active()
            && !self.lens_correction_busy()
    }

    pub(crate) fn start_auto_geometry(&mut self, kind: AutoGeometry) {
        if !self.auto_geometry_available() {
            return;
        }
        let Some(raw) = self.develop.loaded_raw.as_ref().map(Arc::clone) else {
            return;
        };
        let geometry = self.develop.geometry;
        let focal_length = self.perspective_focal_length();
        let cancellation = Arc::new(AtomicBool::new(false));
        let worker_cancellation = Arc::clone(&cancellation);
        let repaint = self.egui_ctx.clone();
        let (sender, receiver) = mpsc::channel();
        let spawn_result = std::thread::Builder::new()
            .name("calibraw-auto-geometry".to_owned())
            .spawn(move || {
                let result = LineAnalysisImage::from_raw(&raw)
                    .map_err(|error| {
                        tr_fmt(
                            "Could not analyse the photo: {error}",
                            &[("error", &format!("{error:#}"))],
                        )
                    })
                    .map(|image| {
                        // A cancelled job's result is discarded when polled, so any value works.
                        if worker_cancellation.load(Ordering::Acquire) {
                            None
                        } else {
                            estimate(kind, &image, geometry, focal_length)
                        }
                    });
                let _ = sender.send(result);
                repaint.request_repaint();
            });
        match spawn_result {
            Ok(_) => {
                self.begin_foreground_operation(ForegroundOperation {
                    kind: ForegroundOperationKind::AutoGeometry(kind),
                    document_id: self.persistence.document_generation,
                    cancellation,
                    progress: ForegroundProgress::indeterminate(tr("Looking for straight lines…")),
                    cancelling: false,
                    receiver: ForegroundOperationReceiver::AutoGeometry(receiver),
                    context: ForegroundOperationContext::AutoGeometry { geometry },
                });
            }
            Err(error) => {
                self.report_error(
                    kind.error_kind(),
                    tr_fmt(
                        "Could not start {action}: {error}",
                        &[("action", &kind.title().to_lowercase()), ("error", &error)],
                    ),
                );
            }
        }
    }

    pub(in crate::app) fn poll_auto_geometry_worker(&mut self, kind: AutoGeometry) {
        if !self.foreground_operation_is(ForegroundOperationKind::AutoGeometry(kind)) {
            return;
        }
        let Some(operation) = self.foreground_operation.take() else {
            return;
        };
        let ForegroundOperationReceiver::AutoGeometry(receiver) = &operation.receiver else {
            self.foreground_operation = Some(operation);
            return;
        };
        let (events, disconnected) = drain_worker_events(Some(receiver), |_| true);
        let result = match events.into_iter().next() {
            Some(result) => result,
            None if disconnected => Err(tr_fmt(
                "The {action} worker stopped unexpectedly.",
                &[("action", &kind.title().to_lowercase())],
            )),
            None => {
                self.foreground_operation = Some(operation);
                return;
            }
        };
        if !operation.accepts_result(self.persistence.document_generation) {
            return;
        }
        let ForegroundOperationContext::AutoGeometry { geometry } = operation.context else {
            return;
        };
        if !kind.still_applies(geometry, self.develop.geometry) {
            self.ui.notice = Some(
                tr("The transform changed while the photo was analysed; try again.").to_owned(),
            );
            return;
        }
        match result {
            Ok(Some(estimate)) => self.apply_auto_geometry(kind, estimate),
            Ok(None) => {
                self.ui.notice = Some(
                    match kind {
                        AutoGeometry::Straighten => {
                            tr("No clear horizon or vertical edges to straighten by.")
                        }
                        AutoGeometry::Perspective => tr("No clear straight edges to correct by."),
                    }
                    .to_owned(),
                );
            }
            Err(error) => self.report_error(kind.error_kind(), error),
        }
        self.egui_ctx.request_repaint();
    }

    fn apply_auto_geometry(&mut self, kind: AutoGeometry, estimate: AutoGeometryEstimate) {
        if self.develop.loaded_raw.is_none()
            || self.set_rotation_and_perspective(estimate.rotation_degrees, estimate.perspective)
        {
            return;
        }
        self.ui.notice = Some(
            match kind {
                AutoGeometry::Straighten => tr("The photo is already level."),
                AutoGeometry::Perspective => tr("The photo is already upright."),
            }
            .to_owned(),
        );
    }

    /// Fits the perspective correction and straighten rotation to the perspective guides and
    /// refits the crop.
    pub(crate) fn apply_perspective_guides(&mut self) {
        let Some((width, height)) = self.source_dimensions() else {
            return;
        };
        if let Some(solved) = solve_guided_perspective(
            &self.develop_ui.perspective_guides,
            self.develop.geometry,
            width,
            height,
            self.perspective_focal_length(),
        ) {
            self.set_rotation_and_perspective(solved.rotation_degrees, solved.perspective);
        }
    }

    /// Replaces the straighten rotation and perspective correction and refits the crop. Returns
    /// whether either changed.
    fn set_rotation_and_perspective(
        &mut self,
        rotation_degrees: f32,
        perspective: PerspectiveCorrection,
    ) -> bool {
        let Some((width, height)) = self.source_dimensions() else {
            return false;
        };
        let max = GeometryTransform::MAX_ROTATION_DEGREES;
        let rotation_degrees = rotation_degrees.clamp(-max, max);
        let perspective = perspective.sanitized();
        let geometry = &mut self.develop.geometry;
        if (rotation_degrees - geometry.rotation_degrees).abs() <= 1e-4
            && perspective == geometry.perspective.sanitized()
        {
            return false;
        }
        geometry.rotation_degrees = rotation_degrees;
        geometry.perspective = perspective;
        self.refit_crop(width, height);
        self.note_geometry_changed();
        true
    }
}

fn estimate(
    kind: AutoGeometry,
    image: &LineAnalysisImage,
    geometry: GeometryTransform,
    focal_length_35mm: f32,
) -> Option<AutoGeometryEstimate> {
    match kind {
        AutoGeometry::Straighten => {
            estimate_straighten_rotation(image, geometry).map(|estimate| AutoGeometryEstimate {
                rotation_degrees: estimate.rotation_degrees,
                perspective: geometry.perspective,
            })
        }
        AutoGeometry::Perspective => {
            estimate_perspective(image, geometry, focal_length_35mm).map(|estimate| {
                AutoGeometryEstimate {
                    rotation_degrees: estimate.rotation_degrees,
                    perspective: estimate.perspective,
                }
            })
        }
    }
}
