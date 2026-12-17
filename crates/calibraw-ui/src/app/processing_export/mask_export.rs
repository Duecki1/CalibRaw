//! Exporting the open photo's masks: each mask as a 16-bit greyscale PNG the
//! size of a full-size export, which lies over it pixel for pixel
//! (`calibraw_gpu::pipeline::export_mask_pngs`).
//!
//! The export is an [`ExportTask`] of kind Masks in the export slot, worked
//! on a `calibraw-mask-export` thread from a snapshot of the edit. Files go
//! where the open photo's other exports go: a folder chosen in the folder
//! dialog, or where the Export folder setting says through the media store.

use super::*;

use super::carousel::PublishedFiles;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{export_mask_pngs, ExportFormat, MaskPngJob};

impl CalibRawApp {
    /// Exports the open photo's masks, or only mask `only`.
    pub(crate) fn export_masks(&mut self, only: Option<usize>) {
        if !self.can_export() {
            return;
        }
        if self.caps().has_folders() {
            self.start_mask_export(only, None);
            return;
        }
        match self.task_location() {
            Some(location) => self.start_mask_export(only, Some(location)),
            None => self.ask_export_folder(ExportFolderRequest::Masks {
                only,
                document_generation: self.persistence.document_generation,
            }),
        }
    }

    /// Starts the mask export into a folder the folder dialog chooses, or,
    /// with `location`, into the platform's shared media store.
    pub(super) fn start_mask_export(
        &mut self,
        only: Option<usize>,
        location: Option<TaskLocation>,
    ) {
        if !self.can_export() {
            return;
        }
        let mask_count = self.masks.stack.masks.len();
        let layers: Vec<usize> = match only {
            Some(index) if index < mask_count => vec![index],
            Some(_) => return,
            None => (0..mask_count).collect(),
        };
        if layers.is_empty() {
            return;
        }
        let Some(raw) = self.develop.loaded_raw.as_ref().map(Arc::clone) else {
            return;
        };
        let Some(stem) = self.templated_export_stem() else {
            return;
        };
        // The stack the export renders: a switched-off subject refinement
        // card clears the refinement, which changes AI masks.
        let masks = self.applied_masks();
        let stems: Vec<String> = layers
            .iter()
            .map(|&layer| {
                let name = crate::export_naming::sanitize_file_stem(&masks.masks[layer].name);
                format!("{stem}-mask-{:02}-{name}", layer + 1)
            })
            .collect();
        let destinations = match location {
            None => {
                let Some(directory) = self.pick_folder_for_export() else {
                    return;
                };
                stems
                    .into_iter()
                    .map(|stem| ExportDestination::NewFile {
                        directory: directory.clone(),
                        stem,
                        extension: ExportFormat::Png.extension().to_owned(),
                    })
                    .collect::<Vec<_>>()
            }
            Some(location) => {
                let (folder, elsewhere) =
                    self.resolve_publish_folder(&location, self.open_library_photo());
                match self.prepare_android_export_destinations(&stems, ExportFormat::Png, &folder) {
                    Ok(destinations) => {
                        self.export.saved_elsewhere = elsewhere;
                        destinations
                    }
                    Err(error) => {
                        self.report_error(ErrorKind::Export, error);
                        return;
                    }
                }
            }
        };
        let job = MaskPngJob {
            raw,
            geometry: self.develop.geometry,
            masks,
            layers,
        };
        let targets: Vec<_> = destinations.iter().map(ExportDestination::target).collect();
        let total = destinations.len();
        let cancellation = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let repaint = self.egui_ctx.clone();
        let worker_cancellation = Arc::clone(&cancellation);
        let spawned = std::thread::Builder::new()
            .name("calibraw-mask-export".to_owned())
            .spawn(move || {
                let progress_sender = sender.clone();
                let progress_repaint = repaint.clone();
                let result =
                    export_mask_pngs(&job, &targets, &worker_cancellation, &mut |done, total| {
                        let _ = progress_sender.send(MaskExportEvent::Progress { done, total });
                        progress_repaint.request_repaint();
                    })
                    .map_err(|error| format!("{error:#}"));
                let _ = sender.send(MaskExportEvent::Finished(result));
                repaint.request_repaint();
            });
        match spawned {
            Ok(_) => {
                self.export.task = Some(ExportTask::new(
                    ExportTaskKind::Masks,
                    cancellation,
                    Some(ExportTaskReceiver::Masks(receiver)),
                    None,
                    total,
                ));
                self.export.mask_destinations = Some(destinations);
                self.ui.notice = None;
                self.egui_ctx.request_repaint();
            }
            Err(error) => {
                self.export.saved_elsewhere = None;
                for destination in &destinations {
                    self.cancel_android_export_destination(destination);
                }
                self.report_error(
                    ErrorKind::Export,
                    tr_fmt("Mask export failed: {error}", &[("error", &error)]),
                );
            }
        }
    }

    pub(super) fn poll_mask_export_worker(&mut self) {
        let (events, disconnected) = match self
            .export
            .task
            .as_ref()
            .and_then(|task| task.receiver.as_ref())
        {
            Some(ExportTaskReceiver::Masks(receiver)) => {
                drain_worker_events(Some(receiver), |event| {
                    matches!(event, MaskExportEvent::Finished(_))
                })
            }
            _ => return,
        };
        let mut finished = None;
        for event in events {
            match event {
                MaskExportEvent::Progress { done, total } => {
                    if let Some(task) = self.export.task.as_mut().filter(|task| !task.cancelling) {
                        // Stay below 100 % until the files are where they go.
                        task.progress = (done as f32 / total.max(1) as f32)
                            .clamp(0.0, EXPORT_MAX_INCOMPLETE_FRACTION);
                        task.phase = tr("Writing masks…").to_owned();
                    }
                }
                MaskExportEvent::Finished(result) => finished = Some(result),
            }
        }
        let result = match finished {
            Some(result) => result,
            None if disconnected => Err(tr("the mask export stopped unexpectedly").to_owned()),
            None => return,
        };
        // The worker is done and has dropped its sender. A task that stays
        // while the platform publishes must not read that as a crash.
        if let Some(task) = self.export.task.as_mut() {
            task.receiver = None;
        }
        let cancelled = self
            .export
            .task
            .as_ref()
            .is_some_and(|task| task.cancelling);
        let destinations = self.export.mask_destinations.take().unwrap_or_default();
        match (result, cancelled) {
            (Ok(first), false) => self.finish_mask_export(&first, destinations),
            (_, true) => {
                self.discard_mask_destinations(&destinations);
                self.ui.notice = Some(tr("Mask export cancelled.").to_owned());
                self.export.task = None;
            }
            (Err(error), false) => {
                self.discard_mask_destinations(&destinations);
                self.export.task = None;
                self.report_error(
                    ErrorKind::Export,
                    tr_fmt("Mask export failed: {error}", &[("error", &error)]),
                );
            }
        }
    }

    /// Every mask was written; `first` is where the first one went.
    fn finish_mask_export(&mut self, first: &Path, destinations: Vec<ExportDestination>) {
        if self.caps().has_media_library() {
            self.export.slide_publish =
                Some(SlidePublish::new(PublishedFiles::Masks, destinations));
            self.publish_next_slides();
            return;
        }
        self.remember_export_folder(first);
        let folder = first.parent().unwrap_or(first);
        let exported = if destinations.len() == 1 {
            "Exported the mask to {location}"
        } else {
            "Exported {count} masks to {location}"
        };
        self.ui.notice = Some(tr_fmt(
            exported,
            &[
                ("count", &destinations.len()),
                ("location", &folder.display()),
            ],
        ));
        self.export.task = None;
    }

    /// Drops the media-store entries and cached files of a mask export that
    /// did not finish. Files in a chosen folder were never moved into place.
    fn discard_mask_destinations(&mut self, destinations: &[ExportDestination]) {
        self.export.saved_elsewhere = None;
        for destination in destinations {
            match destination {
                ExportDestination::AndroidGallery { path, .. } => {
                    let _ = std::fs::remove_file(path);
                }
                other => self.cancel_android_export_destination(other),
            }
        }
    }
}
