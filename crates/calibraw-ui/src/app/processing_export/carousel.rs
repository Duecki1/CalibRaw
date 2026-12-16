//! Exporting a carousel: one render, one file per slide.
//!
//! The render worker moves desktop files into place itself. Where exports go through the media
//! store, the finished slides are published in order and one at a time, as a gallery publish
//! reports back asynchronously and a second one would replace its permission request.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::Carousel;
use crate::platform::{ExportPublishResult, PublishFolder, PublishedExport};

/// The publishing of a finished carousel or mask export, file by file.
pub(crate) struct SlidePublish {
    files: PublishedFiles,
    pending: VecDeque<ExportDestination>,
    published: Vec<PublishedExport>,
    total: usize,
    /// Where the files go; every file goes to the same folder.
    folder: PublishFolder,
}

/// What a [`SlidePublish`] publishes, which its messages name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PublishedFiles {
    Slides,
    Masks,
}

impl SlidePublish {
    /// The publishing of `destinations`, rendered into the app's cache or
    /// straight into the media store.
    pub(super) fn new(files: PublishedFiles, destinations: Vec<ExportDestination>) -> Self {
        let folder = destinations
            .iter()
            .find_map(|destination| match destination {
                ExportDestination::AndroidGallery { folder, .. } => Some(folder.clone()),
                _ => None,
            })
            .unwrap_or(PublishFolder::MediaStore);
        Self {
            files,
            total: destinations.len(),
            pending: destinations.into(),
            published: Vec::new(),
            folder,
        }
    }
}

impl CalibRawApp {
    /// Exports `carousel` of the open photo: into a chosen folder, or into the platform's shared
    /// media store, opening the share sheet afterwards when `share` is set.
    pub(super) fn export_carousel(
        &mut self,
        frame: &eframe::Frame,
        carousel: Carousel,
        format: ExportFormat,
        share: bool,
    ) {
        if !self.can_export() {
            return;
        }
        if !self.caps().has_folders() {
            let Some(location) = self.task_location() else {
                self.ask_export_folder(ExportFolderRequest::Carousel {
                    carousel,
                    format,
                    share,
                    document_generation: self.persistence.document_generation,
                });
                return;
            };
            self.export_carousel_to(frame, carousel, format, share, location);
            return;
        }
        let Some(stem) = self.templated_export_stem() else {
            return;
        };
        let slide_count = usize::from(carousel.slides());
        let Some(slides) = self.choose_carousel_destinations(&stem, format, slide_count) else {
            return;
        };
        self.start_carousel(frame, carousel, format, slides, share);
    }

    /// Exports `carousel` of the open photo into the platform's shared media
    /// store or the folder `location` names.
    pub(super) fn export_carousel_to(
        &mut self,
        frame: &eframe::Frame,
        carousel: Carousel,
        format: ExportFormat,
        share: bool,
        location: TaskLocation,
    ) {
        if !self.can_export() {
            return;
        }
        let Some(stem) = self.templated_export_stem() else {
            return;
        };
        let (folder, elsewhere) = self.resolve_publish_folder(&location, self.open_library_photo());
        let slide_count = usize::from(carousel.slides());
        let slides =
            match self.prepare_android_carousel_destinations(&stem, format, slide_count, &folder) {
                Ok(slides) => slides,
                Err(error) => {
                    self.report_error(ErrorKind::Export, error);
                    return;
                }
            };
        if self.start_carousel(frame, carousel, format, slides, share) {
            self.export.saved_elsewhere = elsewhere;
        }
    }

    /// Starts rendering `carousel` into `slides`, to be shared once
    /// published when `share` is set; returns whether it started.
    fn start_carousel(
        &mut self,
        frame: &eframe::Frame,
        carousel: Carousel,
        format: ExportFormat,
        slides: Vec<ExportDestination>,
        share: bool,
    ) -> bool {
        let output = ExportItemOutput::Carousel {
            carousel,
            slides: slides.clone(),
        };
        if self.start_export_output(output, frame, format).is_none() {
            for slide in &slides {
                self.cancel_android_export_destination(slide);
            }
            return false;
        }
        self.export.share_mime_type = share.then_some(format.mime_type());
        true
    }

    /// New files `{stem}-1.{extension}` onwards in a chosen folder. The stem is chosen so that
    /// none of them is taken, which keeps a carousel's numbering together.
    fn choose_carousel_destinations(
        &self,
        stem: &str,
        format: ExportFormat,
        slide_count: usize,
    ) -> Option<Vec<ExportDestination>> {
        let folder = self.pick_folder_for_export()?;
        let extension = format.extension();
        let stem = crate::export_naming::free_carousel_stem(&folder, stem, extension, slide_count);
        Some(
            (1..=slide_count)
                .map(|slide| ExportDestination::NewFile {
                    directory: folder.clone(),
                    stem: format!("{stem}-{slide}"),
                    extension: extension.to_owned(),
                })
                .collect(),
        )
    }

    /// A folder chosen in the folder dialog, which opens where the Export
    /// folder setting says; synchronous, on the UI thread.
    pub(super) fn pick_folder_for_export(&self) -> Option<PathBuf> {
        let mut dialog = crate::platform::FileDialog::new();
        if let Some(directory) = self
            .preferences
            .export_folder
            .start_directory(self.develop.current_path.as_deref())
        {
            dialog = dialog.set_directory(directory);
        }
        dialog.pick_folder()
    }

    fn prepare_android_carousel_destinations(
        &self,
        stem: &str,
        format: ExportFormat,
        slide_count: usize,
        folder: &PublishFolder,
    ) -> Result<Vec<ExportDestination>, String> {
        let stems = (1..=slide_count)
            .map(|slide| format!("{stem}-{slide}"))
            .collect::<Vec<_>>();
        self.prepare_android_export_destinations(&stems, format, folder)
    }

    /// One prepared destination per stem, `{stem}.{extension}` in `folder`;
    /// on a failure those already prepared are cancelled.
    pub(super) fn prepare_android_export_destinations(
        &self,
        stems: &[String],
        format: ExportFormat,
        folder: &PublishFolder,
    ) -> Result<Vec<ExportDestination>, String> {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let extension = format.extension();
        let mut destinations = Vec::with_capacity(stems.len());
        for stem in stems {
            let prepared = self.prepare_android_export_destination(
                format!("{stem}.{extension}"),
                format!("{stem}-{timestamp}.{extension}"),
                format,
                folder,
            );
            match prepared {
                Ok(destination) => destinations.push(destination),
                Err(error) => {
                    for destination in &destinations {
                        self.cancel_android_export_destination(destination);
                    }
                    return Err(error);
                }
            }
        }
        Ok(destinations)
    }

    /// The worker finished every slide; `first_slide` is where the first one went.
    pub(super) fn finish_carousel_render(
        &mut self,
        first_slide: &Path,
        slides: Vec<ExportDestination>,
    ) {
        if self.caps().has_media_library() {
            self.export.slide_publish = Some(SlidePublish::new(PublishedFiles::Slides, slides));
            self.publish_next_slides();
        } else {
            self.remember_export_folder(first_slide);
            let folder = first_slide.parent().unwrap_or(first_slide);
            self.ui.notice = Some(tr_fmt(
                "Exported {count} slides to {location}",
                &[("count", &slides.len()), ("location", &folder.display())],
            ));
            self.export.task = None;
        }
    }

    /// Publishes files until one has to wait for the platform or none is left.
    pub(super) fn publish_next_slides(&mut self) {
        while let Some(slide) = self
            .export
            .slide_publish
            .as_mut()
            .and_then(|publish| publish.pending.pop_front())
        {
            match slide {
                ExportDestination::AndroidDirect { path, .. } => {
                    match self.platform.finalize_direct_export(&path) {
                        Ok(published) => self.note_slide_published(published),
                        Err(error) => return self.fail_slide_publish(error),
                    }
                }
                ExportDestination::AndroidGallery {
                    path,
                    display_name,
                    format,
                    folder,
                } => {
                    match self.platform.publish_image_to(
                        &path,
                        &display_name,
                        format.mime_type(),
                        &folder,
                    ) {
                        Ok(()) => {
                            let status = self.publish_folder_text(
                                &folder,
                                "Publishing to {location}…",
                                "Publishing beside the photo…",
                            );
                            if let Some(task) = self.export.task.as_mut() {
                                task.progress = task.progress.max(EXPORT_MAX_INCOMPLETE_FRACTION);
                                task.phase = status.clone();
                            }
                            self.export.publishing = Some(PendingPublish {
                                status,
                                into_folder: folder != PublishFolder::MediaStore,
                            });
                            return;
                        }
                        Err(error) => {
                            let _ = std::fs::remove_file(&path);
                            return self.fail_slide_publish(error);
                        }
                    }
                }
                ExportDestination::File(_) | ExportDestination::NewFile { .. } => {
                    return self
                        .fail_slide_publish(tr("export destination state was lost").to_owned());
                }
            }
        }
        self.finish_slide_publish();
    }

    /// Takes the platform's report on a gallery publish while a carousel is being published;
    /// otherwise hands `result` back.
    pub(in crate::app) fn take_slide_publish_result(
        &mut self,
        result: ExportPublishResult,
    ) -> Option<ExportPublishResult> {
        if self.export.slide_publish.is_none() {
            return Some(result);
        }
        match result {
            ExportPublishResult::Published(published) => {
                self.note_slide_published(published);
                self.publish_next_slides();
            }
            ExportPublishResult::PublishedInstead { published, reason } => {
                self.export.saved_elsewhere.get_or_insert(reason);
                self.note_slide_published(published);
                self.publish_next_slides();
            }
            ExportPublishResult::Failed(error) => self.fail_slide_publish(error),
        }
        None
    }

    fn note_slide_published(&mut self, published: PublishedExport) {
        if let Some(publish) = self.export.slide_publish.as_mut() {
            publish.published.push(published);
        }
    }

    fn finish_slide_publish(&mut self) {
        let Some(publish) = self.export.slide_publish.take() else {
            return;
        };
        let into_folder = publish.folder != PublishFolder::MediaStore;
        // A folder's slides say where they went; the media store's location
        // is the platform's.
        let location = match publish.published.first() {
            Some(first) if into_folder => first
                .location
                .rsplit_once('/')
                .map_or(first.location.as_str(), |(folder, _)| folder)
                .to_owned(),
            _ => self.platform.export_location_label().to_owned(),
        };
        let exported = match publish.files {
            PublishedFiles::Slides => "Exported {count} slides to {location}",
            PublishedFiles::Masks if publish.total == 1 => "Exported the mask to {location}",
            PublishedFiles::Masks => "Exported {count} masks to {location}",
        };
        self.ui.notice = Some(tr_fmt(
            exported,
            &[("count", &publish.total), ("location", &location)],
        ));
        let media_store = self.platform.export_location_label();
        self.report_saved_elsewhere(media_store);
        self.share_finished_slides(&publish.published, &location);
        self.export.task = None;
        if into_folder {
            self.show_folder_export_in_library();
        }
    }

    /// Opens the share sheet for every slide when the export asked for it.
    fn share_finished_slides(&mut self, published: &[PublishedExport], location: &str) {
        let Some(mime_type) = self.export.share_mime_type.take() else {
            return;
        };
        if published.iter().any(|slide| slide.uri.is_empty()) {
            self.report_error(
                ErrorKind::Share,
                tr_fmt(
                    "Exported to {location}, but Android did not provide a link to share it.",
                    &[("location", &location)],
                ),
            );
            return;
        }
        let uris = published
            .iter()
            .map(|slide| slide.uri.clone())
            .collect::<Vec<_>>();
        if let Err(error) = self.platform.share_exports(&uris, mime_type) {
            self.report_error(
                ErrorKind::Share,
                tr_fmt(
                    "Exported to {location}, but sharing failed: {error}",
                    &[("location", &location), ("error", &error)],
                ),
            );
        }
    }

    /// Drops the slides not published yet. Those already published stay in the gallery, and the
    /// message says how many.
    fn fail_slide_publish(&mut self, error: String) {
        let Some(publish) = self.export.slide_publish.take() else {
            return;
        };
        for slide in &publish.pending {
            match slide {
                ExportDestination::AndroidGallery { path, .. } => {
                    let _ = std::fs::remove_file(path);
                }
                other => self.cancel_android_export_destination(other),
            }
        }
        self.export.share_mime_type = None;
        self.export.saved_elsewhere = None;
        self.export.task = None;
        let failed = match publish.files {
            PublishedFiles::Slides => "Export failed after {done} of {total} slides: {error}",
            PublishedFiles::Masks => "Mask export failed after {done} of {total} masks: {error}",
        };
        self.report_error(
            ErrorKind::Export,
            tr_fmt(
                failed,
                &[
                    ("done", &publish.published.len()),
                    ("total", &publish.total),
                    ("error", &error),
                ],
            ),
        );
    }
}
