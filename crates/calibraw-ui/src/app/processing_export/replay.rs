//! Edit replay commands: starting the export, polling its worker and
//! publishing the result. Rendering and encoding live in
//! `crate::services::replay`.

use super::*;

use crate::i18n::{tr, tr_fmt};
use crate::platform::PublishFolder;
use crate::services::replay::{render_edit_replay, ReplayError, ReplayRequest};

impl CalibRawApp {
    pub(crate) fn edit_replay_progress_state(&self) -> Option<(f32, String)> {
        self.export.task.as_ref().and_then(|task| {
            (task.kind == ExportTaskKind::Replay)
                .then(|| (task.progress.clamp(0.0, 1.0), task.phase.clone()))
        })
    }

    /// Renders the edit replay MP4 at the detail set in Settings. On Android
    /// it is saved where the Export folder setting says and then opened in
    /// the share sheet.
    pub(crate) fn create_edit_replay(&mut self, frame: &eframe::Frame) {
        if !self.can_export() || self.inpaint_processing() {
            return;
        }
        if !self.caps().has_media_library() {
            self.start_edit_replay(frame, None);
            return;
        }
        match self.task_location() {
            Some(location) => self.start_edit_replay(frame, Some(location)),
            None => self.ask_export_folder(ExportFolderRequest::Replay {
                document_generation: self.persistence.document_generation,
            }),
        }
    }

    /// Renders the edit replay: into a file a save dialog chooses, or, with
    /// `location`, into the app's cache, published there once rendered.
    pub(super) fn start_edit_replay(
        &mut self,
        frame: &eframe::Frame,
        location: Option<TaskLocation>,
    ) {
        if !self.can_export() || self.inpaint_processing() {
            return;
        }
        let Some(stem) = self.templated_export_stem() else {
            return;
        };
        let stem = format!("{stem}-edit-replay");
        let publish = location
            .map(|location| self.resolve_publish_folder(&location, self.open_library_photo()));
        let destination = if publish.is_none() {
            let initial_directory = self
                .preferences
                .export_folder
                .start_directory(self.develop.current_path.as_deref());
            let default_name =
                crate::export_naming::free_export_file_name(initial_directory, &stem, "mp4");
            let Some(destination) =
                crate::ui::choose_edit_replay_file_path(&default_name, initial_directory)
            else {
                return;
            };
            destination
        } else {
            let default_name = format!("{stem}.mp4");
            let Some(data_dir) = self.platform.internal_data_dir() else {
                self.report_error(
                    ErrorKind::EditReplay,
                    tr("Android did not provide an app data directory."),
                );
                return;
            };
            let export_dir = data_dir.join("cache").join("exports");
            if let Err(error) = std::fs::create_dir_all(&export_dir) {
                self.report_error(
                    ErrorKind::EditReplay,
                    tr_fmt(
                        "Could not prepare replay cache: {error}",
                        &[("error", &error)],
                    ),
                );
                return;
            }
            export_dir.join(default_name)
        };
        let Some(render_state) = frame.wgpu_render_state() else {
            self.report_error(
                ErrorKind::EditReplay,
                tr("eframe is not running with the wgpu backend."),
            );
            return;
        };
        let Some(raw) = self.develop.loaded_raw.as_ref().map(Arc::clone) else {
            return;
        };
        let final_look = match self.look_for_export() {
            Ok(look) => look,
            Err(error) => {
                self.report_error(ErrorKind::EditReplay, error);
                return;
            }
        };
        let request = ReplayRequest {
            device: render_state.device.clone(),
            queue: render_state.queue.clone(),
            raw,
            original_exposure: self.preview.original_exposure,
            // The edit as it renders, with its switched-off cards at rest.
            final_exposure: self
                .develop
                .exposure
                .applied(self.develop.lens_correction.enabled),
            final_geometry: self.develop.geometry,
            final_masks: self.applied_masks(),
            final_remove: self.inpaint.edits.as_ref().clone(),
            final_look,
            final_local_white_balance: self.develop.local_white_balance.clone().filter(|_| {
                self.develop
                    .exposure
                    .card_on(crate::pipeline::CardSwitch::Color)
            }),
            detail: self.preferences.edit_replay_detail,
            gpu_export_prewarm: self.export.gpu_prewarm.as_ref().map(Arc::clone),
            platform: Arc::clone(&self.platform),
        };
        let cancellation = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let repaint = self.egui_ctx.clone();
        let worker_cancellation = Arc::clone(&cancellation);
        match std::thread::Builder::new()
            .name("calibraw-edit-replay".to_owned())
            .spawn(move || {
                let progress_sender = sender.clone();
                let progress_repaint = repaint.clone();
                let result = render_edit_replay(
                    request,
                    destination,
                    &worker_cancellation,
                    &mut |progress| {
                        let _ = progress_sender.send(ReplayExportEvent::Progress(progress));
                        progress_repaint.request_repaint();
                    },
                );
                let _ = sender.send(ReplayExportEvent::Finished(result));
                repaint.request_repaint();
            }) {
            Ok(_) => {
                let mut task = ExportTask::new(
                    ExportTaskKind::Replay,
                    cancellation,
                    Some(ExportTaskReceiver::Replay(receiver)),
                    None,
                    1,
                );
                task.phase = tr("Preparing edit replay…").to_owned();
                if let Some((folder, elsewhere)) = publish {
                    task.publish_folder = Some(folder);
                    self.export.share_mime_type = Some("video/mp4");
                    self.export.saved_elsewhere = elsewhere;
                }
                self.export.task = Some(task);
                self.ui.notice = None;
                self.egui_ctx.request_repaint();
            }
            Err(error) => {
                self.report_error(
                    ErrorKind::EditReplay,
                    tr_fmt(
                        "Could not start edit replay export: {error}",
                        &[("error", &error)],
                    ),
                );
            }
        }
    }

    pub(super) fn poll_edit_replay_worker(&mut self) {
        let (events, disconnected) = match self
            .export
            .task
            .as_ref()
            .and_then(|task| task.receiver.as_ref())
        {
            Some(ExportTaskReceiver::Replay(receiver)) => {
                drain_worker_events(Some(receiver), |event| {
                    matches!(event, ReplayExportEvent::Finished(_))
                })
            }
            _ => return,
        };

        let mut finished = false;
        for event in events {
            match event {
                ReplayExportEvent::Progress(progress) => {
                    if let Some(task) = self.export.task.as_mut() {
                        // Stay below 100 % until the result has been handled.
                        task.progress =
                            progress.fraction.clamp(0.0, EXPORT_MAX_INCOMPLETE_FRACTION);
                        task.phase = progress.phase;
                        task.completed_tiles = progress.completed_frames;
                        task.total_tiles = progress.total_frames;
                    }
                }
                ReplayExportEvent::Finished(result) => {
                    finished = true;
                    let was_cancelled = self
                        .export
                        .task
                        .as_ref()
                        .is_some_and(|task| task.cancelling);
                    let publish_folder = self
                        .export
                        .task
                        .as_mut()
                        .and_then(|task| task.publish_folder.take());
                    match result {
                        Ok(path) => {
                            if let Some(folder) = publish_folder {
                                let name = path.file_name().unwrap_or_default().to_string_lossy();
                                match self.platform.publish_image_to(
                                    &path,
                                    &name,
                                    "video/mp4",
                                    &folder,
                                ) {
                                    Ok(()) => {
                                        // The media store keeps videos apart from
                                        // the images its label names.
                                        let status = if folder == PublishFolder::MediaStore {
                                            tr("Saving edit replay to gallery…").to_owned()
                                        } else {
                                            self.publish_folder_text(
                                                &folder,
                                                "Saving edit replay to {location}…",
                                                "Saving edit replay beside the photo…",
                                            )
                                        };
                                        self.ui.notice = Some(status.clone());
                                        self.export.publishing = Some(PendingPublish {
                                            status,
                                            into_folder: folder != PublishFolder::MediaStore,
                                        });
                                    }
                                    Err(error) => {
                                        let _ = std::fs::remove_file(&path);
                                        self.report_error(
                                            ErrorKind::EditReplay,
                                            tr_fmt(
                                                "Could not save edit replay: {error}",
                                                &[("error", &error)],
                                            ),
                                        );
                                    }
                                }
                            } else {
                                self.announce(tr_fmt(
                                    "Created edit replay {path}",
                                    &[("path", &path.display())],
                                ));
                            }
                        }
                        Err(ReplayError::Cancelled) => {
                            self.ui.notice = Some(tr("Edit replay cancelled.").to_owned());
                        }
                        Err(ReplayError::Failed(_)) if was_cancelled => {
                            self.ui.notice = Some(tr("Edit replay cancelled.").to_owned());
                        }
                        Err(ReplayError::Failed(error)) => {
                            self.report_error(
                                ErrorKind::EditReplay,
                                tr_fmt("Edit replay failed: {error}", &[("error", &error)]),
                            );
                        }
                    }
                    self.export.task = None;
                }
            }
        }
        if disconnected && !finished {
            self.report_error(
                ErrorKind::EditReplay,
                tr("Edit replay worker stopped unexpectedly."),
            );
            self.export.task = None;
        }
    }
}
