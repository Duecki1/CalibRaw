//! Refreshing the library's developed thumbnail after edits are saved.

use super::*;
use crate::i18n::{tr, tr_fmt};

impl CalibRawApp {
    pub(in crate::app) fn install_developed_thumbnail_result(
        &mut self,
        target: &crate::sidecar::SidecarTarget,
        thumbnail: crate::pipeline::RawThumbnail,
        revision: u64,
    ) {
        match target {
            crate::sidecar::SidecarTarget::Desktop { raw_path } => {
                if self.caps().has_folders() {
                    self.library.install_developed_thumbnail(
                        raw_path,
                        thumbnail,
                        &self.egui_ctx,
                        revision,
                    );
                }
            }
            crate::sidecar::SidecarTarget::Android { raw_uri, .. } => {
                self.library.install_android_developed_thumbnail(
                    raw_uri,
                    thumbnail,
                    &self.egui_ctx,
                    revision,
                );
            }
        }
    }

    /// Shows the saved edits in the library thumbnail: the cached developed
    /// thumbnail when it still matches the sidecar, else one rendered from
    /// the preview once it is current. The cache is checked on a worker, as
    /// it reads the sidecar; a newer refresh replaces a check still running.
    pub(in crate::app) fn queue_developed_thumbnail_refresh(
        &mut self,
        generation: u64,
        revision: u64,
    ) {
        if generation != self.persistence.document_generation {
            return;
        }
        let Some(target) = self.persistence.sidecar_target.clone() else {
            return;
        };
        let job = DevelopedThumbnailJob {
            target,
            generation,
            revision,
        };
        if self
            .persistence
            .developed_thumbnail_check
            .as_ref()
            .is_some_and(|check| check.job == job)
        {
            return;
        }

        let worker_target = job.target.clone();
        let platform = Arc::clone(&self.platform);
        let folders = self.caps().has_folders();
        let repaint = self.egui_ctx.clone();
        let (sender, receiver) = mpsc::channel();
        let spawn = std::thread::Builder::new()
            .name("calibraw-developed-thumbnail-check".to_owned())
            .spawn(move || {
                let _ = sender.send(load_cached_developed_thumbnail(
                    &worker_target,
                    &*platform,
                    folders,
                ));
                repaint.request_repaint();
            });
        match spawn {
            Ok(_) => {
                self.persistence.developed_thumbnail_check =
                    Some(DevelopedThumbnailCheck { job, receiver });
            }
            Err(error) => {
                log::warn!("could not start developed-thumbnail cache check: {error}");
                self.persistence.developed_thumbnail_check = None;
                self.queue_developed_thumbnail_render(job);
            }
        }
    }

    /// Applies a finished cache check while its document is still open: a
    /// library action may have reset the sidecar since the check read it.
    fn poll_developed_thumbnail_check(&mut self) {
        let received = self
            .persistence
            .developed_thumbnail_check
            .as_ref()
            .map(|check| check.receiver.try_recv());
        let result = match received {
            Some(Ok(result)) => result,
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                Err("the cache check stopped unexpectedly".to_owned())
            }
            Some(Err(mpsc::TryRecvError::Empty)) | None => return,
        };
        let Some(DevelopedThumbnailCheck { job, .. }) =
            self.persistence.developed_thumbnail_check.take()
        else {
            return;
        };
        if job.generation != self.persistence.document_generation
            || self.persistence.sidecar_target.as_ref() != Some(&job.target)
        {
            return;
        }
        match result {
            Ok(Some(thumbnail)) => {
                self.install_developed_thumbnail_result(&job.target, thumbnail, job.revision);
                if self.persistence.developed_thumbnail_pending.as_ref() == Some(&job) {
                    self.persistence.developed_thumbnail_pending = None;
                }
            }
            Ok(None) => self.queue_developed_thumbnail_render(job),
            Err(error) => {
                log::warn!("could not validate developed thumbnail cache: {error}");
                self.queue_developed_thumbnail_render(job);
            }
        }
    }

    fn queue_developed_thumbnail_render(&mut self, job: DevelopedThumbnailJob) {
        if self.persistence.developed_thumbnail_in_flight.as_ref() == Some(&job)
            || self.persistence.developed_thumbnail_pending.as_ref() == Some(&job)
        {
            return;
        }
        self.persistence.developed_thumbnail_pending = Some(job);
        self.egui_ctx.request_repaint();
    }

    pub(in crate::app) fn poll_developed_thumbnail(&mut self, frame: &eframe::Frame) {
        self.poll_developed_thumbnail_check();
        let received = self
            .persistence
            .developed_thumbnail_receiver
            .as_ref()
            .map(mpsc::Receiver::try_recv);
        match received {
            Some(Ok(event)) => {
                self.persistence.developed_thumbnail_receiver = None;
                self.persistence.developed_thumbnail_in_flight = None;
                match event.result {
                    Ok(thumbnail) => self.install_developed_thumbnail_result(
                        &event.job.target,
                        thumbnail,
                        event.job.revision,
                    ),
                    Err(error) => {
                        if error.contains("sidecar changed") {
                            log::debug!("discarded stale developed thumbnail: {error}");
                        } else {
                            log::warn!("could not refresh developed thumbnail: {error}");
                        }
                    }
                }
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.persistence.developed_thumbnail_receiver = None;
                self.persistence.developed_thumbnail_in_flight = None;
                log::warn!("developed-thumbnail worker stopped unexpectedly");
            }
            Some(Err(mpsc::TryRecvError::Empty)) | None => {}
        }

        if self.persistence.developed_thumbnail_in_flight.is_some() {
            return;
        }
        let Some(job) = self.persistence.developed_thumbnail_pending.clone() else {
            return;
        };
        if job.generation != self.persistence.document_generation
            || self.persistence.sidecar_target.as_ref() != Some(&job.target)
        {
            self.persistence.developed_thumbnail_pending = None;
            return;
        }
        let current_revision = self.edit_commit_revision();
        if current_revision != job.revision
            || self.persistence.sidecar_saved_revision != Some(job.revision)
        {
            self.persistence.developed_thumbnail_pending = None;
            return;
        }
        // A fitted render wakes the UI when its output is ready to copy, also
        // the one that follows a release.
        if self.preview.fitted_rendering() || self.preview.fitted_released() {
            return;
        }
        if self.preview.quality_dirty
            || self.develop.lens_correction_dirty
            || self.lens_correction_busy()
        {
            self.egui_ctx.request_repaint();
            return;
        }

        if !edited_preview_is_current_for_thumbnail(
            self.preview.original_requested,
            self.preview.original_rendered_state,
            self.preview.revision,
        ) {
            self.egui_ctx.request_repaint();
            return;
        }

        let Some(render_state) = frame.wgpu_render_state() else {
            self.persistence.developed_thumbnail_pending = None;
            log::warn!("cannot cache developed thumbnail without the wgpu backend");
            return;
        };
        let snapshot = if self.preview.pending_stage.is_none() {
            self.preview
                .pipeline()
                .map(|pipeline| pipeline.output_snapshot(&render_state.device, &render_state.queue))
        } else if self.preview.navigation_pending_stage.is_none() {
            self.preview
                .navigation
                .as_ref()
                .and_then(PreviewNavigation::gpu)
                .map(|gpu| gpu.output_snapshot(&render_state.device, &render_state.queue))
        } else {
            None
        };
        let Some(snapshot) = snapshot else {
            self.egui_ctx.request_repaint();
            return;
        };
        let device = render_state.device.clone();
        let queue = render_state.queue.clone();
        let repaint = self.egui_ctx.clone();
        let geometry = self.develop.geometry;
        let worker_job = job.clone();
        let worker_target = job.target.clone();
        let platform = Arc::clone(&self.platform);
        let folders = self.caps().has_folders();
        let (sender, receiver) = mpsc::channel();
        let spawn = std::thread::Builder::new()
            .name("calibraw-developed-thumbnail".to_owned())
            .spawn(move || {
                let result = (|| {
                    let thumbnail = snapshot
                        .read_thumbnail_blocking(&device, &queue, 512)
                        .map_err(|error| {
                            tr_fmt(
                                "GPU thumbnail readback failed: {error}",
                                &[("error", &format!("{error:#}"))],
                            )
                        })?;
                    let thumbnail =
                        crate::pipeline::transform_thumbnail_geometry(&thumbnail, geometry);
                    match &worker_target {
                        crate::sidecar::SidecarTarget::Desktop { raw_path } if folders => {
                            let fingerprint = crate::sidecar::desktop_sidecar_fingerprint(
                                raw_path,
                            )?
                            .ok_or_else(|| {
                                tr("edit sidecar disappeared before thumbnail capture").to_owned()
                            })?;
                            crate::sidecar::save_developed_thumbnail_cache(
                                raw_path,
                                &thumbnail,
                                fingerprint,
                            )?;
                        }
                        crate::sidecar::SidecarTarget::Desktop { .. } => {}
                        crate::sidecar::SidecarTarget::Android {
                            raw_uri,
                            display_name,
                        } => platform.save_developed_thumbnail_cache(
                            raw_uri,
                            display_name,
                            &thumbnail,
                        )?,
                    }
                    Ok(thumbnail)
                })();
                let _ = sender.send(DevelopedThumbnailEvent {
                    job: worker_job,
                    result,
                });
                repaint.request_repaint();
            });
        match spawn {
            Ok(_) => {
                self.persistence.developed_thumbnail_pending = None;
                self.persistence.developed_thumbnail_in_flight = Some(job);
                self.persistence.developed_thumbnail_receiver = Some(receiver);
            }
            Err(error) => {
                self.persistence.developed_thumbnail_pending = None;
                log::warn!("could not start developed-thumbnail worker: {error}");
            }
        }
    }
}

/// The photo's cached developed thumbnail when it still matches its sidecar;
/// `folders`: whether this platform keeps folder photos' thumbnails.
fn load_cached_developed_thumbnail(
    target: &crate::sidecar::SidecarTarget,
    platform: &dyn Platform,
    folders: bool,
) -> Result<Option<crate::pipeline::RawThumbnail>, String> {
    match target {
        crate::sidecar::SidecarTarget::Desktop { raw_path } => {
            if folders {
                crate::sidecar::load_developed_thumbnail_cache(raw_path, 512)
            } else {
                Ok(None)
            }
        }
        crate::sidecar::SidecarTarget::Android {
            raw_uri,
            display_name,
        } => platform.load_developed_thumbnail_cache(raw_uri, display_name, 512),
    }
}
