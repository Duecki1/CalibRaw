use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::camera_look::CameraMatch;
use crate::pipeline::CardSwitch;
use crate::pipeline::FilmSettlement;

use super::batch_edits::unreadable_edits_failure;
use super::export::{ai_denoise_phase, run_export_item};
use crate::platform::ExportPublishResult;
use crate::sidecar::{LensSource, SidecarTarget};
use crate::ui::library::LibraryLocator;

pub(in crate::app) fn batch_export_overall_fraction(
    completed: usize,
    total: usize,
    has_current: bool,
    tile_progress: Option<(usize, usize)>,
) -> f32 {
    if total == 0 {
        return 0.0;
    }

    let completed = completed.min(total);
    if completed == total {
        return 1.0;
    }

    let current_fraction = if has_current {
        tile_progress
            .and_then(|(tiles_done, tiles_total)| {
                (tiles_total > 0).then(|| (tiles_done as f32 / tiles_total as f32).clamp(0.0, 1.0))
            })
            .unwrap_or(0.0)
            * EXPORT_TILE_PHASE_WEIGHT
    } else {
        0.0
    };

    ((completed as f32 + current_fraction) / total as f32)
        .clamp(0.0, EXPORT_MAX_INCOMPLETE_FRACTION)
}

/// What the worker of a folder batch export renders.
pub(in crate::app) struct DesktopLibraryBatchExportRequest {
    jobs: VecDeque<FileBatchExportJob>,
    context: DesktopLibraryExportContext,
    repaint: egui::Context,
}

struct DesktopLibraryExportContext {
    ai_denoise_quality: calibraw_ai::models::denoise::AiDenoiseQuality,
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: ExportFormat,
    settings: ExportSettings,
    camera_profile_mode: CameraProfileMode,
    camera_profile_folder: Option<PathBuf>,
    last_camera_profile: Option<PathBuf>,
    default_exposure: ExposureParams,
    /// The lens correction of photos without edits, as their first open
    /// would give it.
    automatic_lens: AutomaticLensCorrection,
    /// Whether photos without a sidecar get Camera match, as their first
    /// open would give it.
    camera_match: bool,
    export_override: ExportOverride,
    luts: Option<crate::luts::LutSources>,
    decode_gate: Arc<std::sync::RwLock<()>>,
    cancellation: Arc<std::sync::atomic::AtomicBool>,
}

impl DesktopLibraryExportContext {
    /// The edits a photo without any would first open with.
    fn first_open_edits(&self) -> SidecarEditState {
        SidecarEditState {
            exposure: ExposureParams {
                detail_pending: true,
                ..self.default_exposure
            },
            lens: self.automatic_lens.unopened_edit(),
            ..crate::sidecar::default_edit_state()
        }
    }
}

/// Exports the photos of `request`, those in `without_edits` without their
/// saved edits, which cannot be read.
pub(super) fn spawn_desktop_library_batch_export(
    request: DesktopLibraryBatchExportRequest,
    without_edits: Vec<SidecarTarget>,
) -> mpsc::Receiver<LibraryBatchExportEvent> {
    let DesktopLibraryBatchExportRequest {
        jobs,
        context,
        repaint,
    } = request;
    use std::sync::atomic::Ordering;

    let (sender, receiver) = mpsc::channel();
    let worker_sender = sender.clone();
    let spawn_result = std::thread::Builder::new()
        .name("calibraw-library-batch-export".to_owned())
        .spawn(move || {
            for job in jobs {
                if context.cancellation.load(Ordering::Acquire) {
                    break;
                }
                let _ = worker_sender.send(LibraryBatchExportEvent::Started { job: job.clone() });
                repaint.request_repaint();

                let request = prepare_desktop_library_export_item(&job, &context, &without_edits);

                if context.cancellation.load(Ordering::Acquire) {
                    break;
                }

                let request = match request {
                    Ok(request) => request,
                    Err(error) => {
                        let _ = worker_sender.send(LibraryBatchExportEvent::ItemFinished {
                            path: None,
                            error: Some(error),
                        });
                        repaint.request_repaint();
                        continue;
                    }
                };

                let item_result =
                    run_export_item(request, Arc::clone(&context.cancellation), |event| {
                        let event = match event {
                            ExportItemEvent::Planned(steps) => {
                                LibraryBatchExportEvent::Planned(steps)
                            }
                            ExportItemEvent::Denoising { completed, total } => {
                                LibraryBatchExportEvent::Denoising { completed, total }
                            }
                            ExportItemEvent::Render(ExportEvent::Progress {
                                completed_tiles,
                                total_tiles,
                            }) => LibraryBatchExportEvent::Progress {
                                completed_tiles,
                                total_tiles,
                            },
                            // The layout and steps change only the phase and the
                            // tile map, which the export's own repaint tick shows,
                            // so they request no repaint.
                            ExportItemEvent::Render(ExportEvent::TileLayout(layout)) => {
                                let _ =
                                    worker_sender.send(LibraryBatchExportEvent::TileLayout(layout));
                                return;
                            }
                            ExportItemEvent::Render(ExportEvent::Step(progress)) => {
                                let _ = worker_sender.send(LibraryBatchExportEvent::Step(progress));
                                return;
                            }
                            ExportItemEvent::Render(_) => return,
                        };
                        let _ = worker_sender.send(event);
                        repaint.request_repaint();
                    });

                let cancelled = context.cancellation.load(Ordering::Acquire);
                if !cancelled || item_result.is_ok() {
                    let (path, error) = match item_result {
                        Ok(path) => (Some(path), None),
                        Err(_) if cancelled => (None, None),
                        Err(error) => (
                            None,
                            Some(tr_fmt(
                                "{source}: {error}",
                                &[("source", &job.source.display()), ("error", &error)],
                            )),
                        ),
                    };
                    let _ =
                        worker_sender.send(LibraryBatchExportEvent::ItemFinished { path, error });
                    repaint.request_repaint();
                }
                if cancelled {
                    break;
                }
            }

            let _ = worker_sender.send(LibraryBatchExportEvent::Finished {
                cancelled: context.cancellation.load(Ordering::Acquire),
                error: None,
            });
            repaint.request_repaint();
        });

    if let Err(error) = spawn_result {
        let _ = sender.send(LibraryBatchExportEvent::Finished {
            cancelled: false,
            error: Some(tr_fmt(
                "could not start batch export worker: {error}",
                &[("error", &error)],
            )),
        });
    }
    receiver
}

fn prepare_desktop_library_export_item(
    job: &FileBatchExportJob,
    context: &DesktopLibraryExportContext,
    without_edits: &[SidecarTarget],
) -> Result<ExportItemRequest, String> {
    let device = &context.device;
    let queue = &context.queue;
    let format = context.format;
    let settings = &context.settings;
    let camera_profile_mode = context.camera_profile_mode;
    let camera_profile_folder = context.camera_profile_folder.as_deref();
    let last_camera_profile = context.last_camera_profile.as_deref();
    let decode_gate = &context.decode_gate;
    let cancellation = &context.cancellation;
    use std::sync::atomic::Ordering;

    if cancellation.load(Ordering::Acquire) {
        return Err("batch export cancelled".to_owned());
    }

    let (mut edits, requested_camera_profile) = match crate::sidecar::load_desktop(&job.source) {
        Ok(Some(loaded)) if crate::sidecar::edit_state_has_adjustments(&loaded.edits) => {
            let requested = CameraProfileChoice::from_saved(
                loaded.edits.camera_profile.as_deref(),
                camera_profile_folder,
            );
            (loaded.edits, requested)
        }
        // No sidecar, or one without adjustments: export like a first import,
        // with the Camera match such a sidecar may keep, or the one a
        // first open fits.
        Ok(loaded) => {
            let mut edits = context.first_open_edits();
            edits.camera_match = match loaded {
                Some(loaded) => loaded.edits.camera_match,
                None if context.camera_match => CameraMatch::PENDING_DEFAULT,
                None => CameraMatch::Off,
            };
            let requested =
                CameraProfileChoice::from_saved(last_camera_profile, camera_profile_folder);
            (edits, requested)
        }
        Err(error) => {
            // The check before the batch could still read a sidecar the
            // person was not asked about.
            if !without_edits.contains(&job.sidecar_target()) {
                return Err(unreadable_edits_failure(
                    &job.source.display().to_string(),
                    &error.to_string(),
                ));
            }
            let requested =
                CameraProfileChoice::from_saved(last_camera_profile, camera_profile_folder);
            (context.first_open_edits(), requested)
        }
    };

    let original_raw = {
        let _decode_guard = decode_gate
            .write()
            .map_err(|_| tr("RAW decode gate was poisoned").to_owned())?;
        load_raw_file_with_profile_selection(
            &job.source,
            camera_profile_mode,
            camera_profile_folder,
            &requested_camera_profile,
        )
        .map(Arc::new)
        .map_err(|error| {
            tr_fmt(
                "{source}: RAW decode failed: {error}",
                &[
                    ("source", &job.source.display()),
                    ("error", &format!("{error:#}")),
                ],
            )
        })?
    };
    original_raw.settle_detail(&mut edits.exposure);
    context.export_override.apply(&mut edits);

    if cancellation.load(Ordering::Acquire) {
        return Err("batch export cancelled".to_owned());
    }

    let corrections = SourceCorrections {
        hot_pixels: edits.exposure.removes_hot_pixels(),
        lens: edits.lens.requested_correction(&original_raw),
    };
    // Only the lens correction fails. One nobody chose is left out then, as
    // the photo's first open leaves it out.
    let raw = corrections
        .apply_shared(&original_raw)
        .or_else(|error| {
            if edits.lens.source != LensSource::Automatic {
                return Err(error);
            }
            log::warn!(
                "exporting {} without its automatic lens correction, which failed: {error:#}",
                job.source.display()
            );
            edits.lens.enabled = false;
            SourceCorrections {
                lens: None,
                ..corrections
            }
            .apply_shared(&original_raw)
        })
        .map_err(|error| {
            tr_fmt(
                "{source}: lens correction failed: {error}",
                &[
                    ("source", &job.source.display()),
                    ("error", &format!("{error:#}")),
                ],
            )
        })?;
    // A film negative the Library marked exports as its estimate, as opening
    // the photo would settle it, unless its card is switched off.
    if edits.exposure.settle_film(&raw, edits.geometry) == FilmSettlement::NotFound
        && edits.exposure.card_on(CardSwitch::FilmNegative)
    {
        return Err(tr_fmt(
            "{source}: no film negative was found to invert",
            &[("source", &job.source.display())],
        ));
    }
    // A pending Camera match is fitted as opening the photo would fit it.
    if edits.camera_match.is_pending() && edits.exposure.card_on(CardSwitch::CameraMatch) {
        let fit = crate::app::camera_match::camera_match_applies(&raw, &edits.exposure)
            .then(|| crate::app::camera_match::read_camera_preview(&job.source))
            .flatten()
            .map(|preview| {
                crate::app::camera_match::run_open_photo_fit(
                    device,
                    queue,
                    &raw,
                    &edits.exposure,
                    &preview,
                    None,
                )
            });
        let label = job.source.display().to_string();
        edits.camera_match = crate::app::camera_match::settle_pending_camera_match(
            std::mem::take(&mut edits.camera_match),
            fit,
            &label,
        )
        .map_err(|error| {
            tr_fmt(
                "{source}: {error}",
                &[("source", &label), ("error", &error)],
            )
        })?;
    }
    let lut_on = edits.exposure.card_on(CardSwitch::Lut);
    let creative = edits
        .look_lut
        .as_ref()
        .filter(|_| lut_on)
        .map(|look| crate::app::luts::resolve_look_for_export(context.luts.as_ref(), look))
        .transpose()
        .map_err(|error| {
            tr_fmt(
                "{source}: {error}",
                &[("source", &job.source.display()), ("error", &error)],
            )
        })?;
    let look = crate::luts::ResolvedLook::of_edit(
        creative,
        edits
            .camera_match
            .look()
            .filter(|_| edits.exposure.card_on(CardSwitch::CameraMatch)),
    );

    let remove = Arc::unwrap_or_clone(edits.remove);
    let mut masks = Arc::unwrap_or_clone(edits.masks);
    if needs_canonical_mask_source(&masks) {
        let source_raw = if raw.width.max(raw.height) <= 2048 {
            Arc::clone(&raw)
        } else {
            Arc::new(build_proxy(&raw, ProxySpec { max_edge: 2048 }))
        };
        let neutral_exposure = edits.exposure.source_reference();
        let neutral_masks = MaskStack::default();
        let neutral_params = GpuParams::new(&neutral_exposure, &neutral_masks, &source_raw);
        let pipeline = RawGpuPipeline::new(
            device,
            queue,
            &source_raw,
            &neutral_params,
            PipelineOptions::new(ProcessingQuality::Preview),
        )
        .map_err(|error| {
            tr_fmt(
                "{source}: range-mask source setup failed: {error}",
                &[
                    ("source", &job.source.display()),
                    ("error", &format!("{error:#}")),
                ],
            )
        })?;
        reconstruct_canonical_mask_source(
            &pipeline,
            device,
            queue,
            &raw,
            &source_raw,
            &edits.exposure,
            &mut masks,
        )
        .map_err(|error| {
            tr_fmt(
                "{source}: {error}",
                &[("source", &job.source.display()), ("error", &error)],
            )
        })?;
    }

    // The edit as it renders, with its switched-off cards at rest. Mask
    // sources above develop it as stored, as the editor's do.
    let exposure = edits.exposure.applied(edits.lens.enabled);
    masks.apply_card_switches();

    if cancellation.load(Ordering::Acquire) {
        return Err("batch export cancelled".to_owned());
    }

    let source_file_name = job
        .source
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned);
    // Read only where it is embedded; one that cannot be read leaves the
    // export without it.
    let review = if settings.keep_metadata && settings.include_rating {
        crate::sidecar::load_photo_review(&job.source).unwrap_or_else(|error| {
            log::warn!(
                "could not read the rating of {} for its export: {error}",
                job.source.display()
            );
            crate::sidecar::PhotoReview::default()
        })
    } else {
        crate::sidecar::PhotoReview::default()
    };
    Ok(ExportItemRequest {
        ai_denoise_quality: context.ai_denoise_quality,
        device: device.clone(),
        queue: queue.clone(),
        source: PreparedExportSource {
            raw,
            geometry: edits.geometry.sanitized(),
            exposure,
            masks,
            remove,
            look,
            source_file_name,
            review,
            gpu_export_prewarm: None,
            ai_denoise_result: Some(crate::sidecar::ai_denoise_path_for_raw(&job.source)),
        },
        output: ExportItemOutput::Single(match &job.destination {
            LibraryExportDestination::Chosen(path) => ExportDestination::File(path.clone()),
            LibraryExportDestination::InFolder { folder, stem } => ExportDestination::NewFile {
                directory: folder.clone(),
                stem: stem.clone(),
                extension: format.extension().to_owned(),
            },
        }),
        format,
        settings: settings.clone(),
    })
}

impl CalibRawApp {
    pub(crate) fn export_progress_state(&self) -> Option<(usize, usize)> {
        self.export.task.as_ref().and_then(|task| {
            if matches!(task.kind, ExportTaskKind::Replay | ExportTaskKind::Masks) {
                return None;
            }
            (task.total_tiles > 0).then_some((task.completed_tiles, task.total_tiles))
        })
    }

    pub(crate) fn library_batch_export_progress(&self) -> Option<(usize, usize)> {
        self.export.task.as_ref().and_then(|task| {
            (task.kind == ExportTaskKind::LibraryBatch).then_some((task.completed, task.total))
        })
    }

    fn update_library_batch_export_progress(&mut self) {
        let Some(batch) = self.export.batch.as_ref() else {
            return;
        };
        let Some(task) = self.export.task.as_mut() else {
            return;
        };
        if task.kind != ExportTaskKind::LibraryBatch {
            return;
        }
        task.completed = batch.completed.min(batch.total);
        task.total = batch.total;
        task.progress = batch_export_overall_fraction(
            task.completed,
            task.total,
            batch.current.is_some(),
            (task.total_tiles > 0).then_some((task.completed_tiles, task.total_tiles)),
        );
    }

    pub(crate) fn start_android_library_exports(
        &mut self,
        targets: Vec<AndroidLibraryExportTarget>,
        settings: ExportSettings,
        format: ExportFormat,
        export_override: ExportOverride,
    ) {
        if !self.android_library_exports_can_start(&targets) {
            return;
        }
        let Some(location) = self.task_location() else {
            self.ask_export_folder(ExportFolderRequest::Batch {
                targets,
                settings,
                format,
                export_override: Box::new(export_override),
            });
            return;
        };
        self.start_android_library_exports_to(targets, settings, format, export_override, location);
    }

    /// Whether a media-library batch of `targets` can start now; tells why
    /// not when an export is running or waits for its folder.
    fn android_library_exports_can_start(
        &mut self,
        targets: &[AndroidLibraryExportTarget],
    ) -> bool {
        let busy = self.export.task.is_some() || self.export.folder_request.is_some();
        if busy {
            self.report_error(
                ErrorKind::ExportUnavailable,
                tr("An export is already running.").to_owned(),
            );
        }
        !targets.is_empty() && !busy
    }

    /// Starts the media-library batch of `targets`, publishing where
    /// `location` says.
    pub(super) fn start_android_library_exports_to(
        &mut self,
        targets: Vec<AndroidLibraryExportTarget>,
        settings: ExportSettings,
        format: ExportFormat,
        export_override: ExportOverride,
        location: TaskLocation,
    ) {
        if !self.android_library_exports_can_start(&targets) {
            return;
        }
        let photos = targets
            .iter()
            .map(AndroidLibraryExportTarget::sidecar_target)
            .collect();
        let pending = targets
            .into_iter()
            .map(LibraryBatchExportJob::MediaLibrary)
            .collect::<VecDeque<_>>();
        let total = pending.len();
        let cancellation = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.export.settings = settings.clone();
        self.export.batch = Some(LibraryBatchExportState {
            edits_check: BatchEditsCheck::Passed {
                without_edits: Vec::new(),
            },
            folder_request: None,
            pending,
            current: None,
            total,
            completed: 0,
            failures: Vec::new(),
            cancel_requested: false,
            format,
            settings,
            export_override,
            edit_in: None,
            edit_in_file: None,
            location,
            current_elsewhere: None,
            saved_elsewhere: Vec::new(),
            current_beside_photo: false,
            beside_photo: 0,
        });
        self.export.task = Some(ExportTask::new(
            ExportTaskKind::LibraryBatch,
            cancellation,
            None,
            None,
            total,
        ));
        self.ui.notice = None;
        self.start_batch_edits_check(photos);
        self.egui_ctx.request_repaint();
    }

    /// Opens the next photo of a media-library batch; its export starts when
    /// the photo has loaded (`on_library_batch_load_finished`).
    pub(in crate::app) fn start_next_library_export(&mut self, _frame: &eframe::Frame) {
        if self.ui.active_tab == AppTab::Develop {
            if let Some(task) = self.export.task.as_mut() {
                if task.kind == ExportTaskKind::LibraryBatch {
                    task.phase = tr("Paused while Develop is in use").to_owned();
                }
            }
            return;
        }

        loop {
            let next = {
                let Some(batch) = self.export.batch.as_mut() else {
                    return;
                };
                if batch.current.is_some() {
                    return;
                }
                if batch.cancel_requested {
                    None
                } else {
                    batch.pending.pop_front().inspect(|job| {
                        batch.current = Some(job.clone());
                    })
                }
            };

            let Some(job) = next else {
                self.finish_library_batch_export();
                return;
            };
            let LibraryBatchExportJob::MediaLibrary(target) = job else {
                return;
            };

            let picture = self.library.photo_thumbnail(
                &LibraryLocator::Android {
                    uri: target.uri.clone(),
                },
                &self.egui_ctx,
            );
            if let Some(task) = self.export.task.as_mut() {
                task.phase = tr_fmt(
                    "Opening {display_name}…",
                    &[("display_name", &target.display_name())],
                );
                task.begin_photo(picture);
            }
            let display_name = target.display_name().to_owned();
            match self
                .platform
                .open_library_document(&target.uri, &display_name)
            {
                Ok(()) => {
                    self.export.android_batch_load_pending = true;
                    self.android.picker_pending = true;
                    self.ui.notice = None;
                    self.ui.status = tr_fmt(
                        "Opening {display_name}…",
                        &[("display_name", &display_name)],
                    );
                    // Batch export owns this background transition; activating
                    // interactively could cancel unrelated AI work.
                    self.ui.active_tab = AppTab::Library;
                    return;
                }
                Err(error) => {
                    self.export.android_batch_load_pending = false;
                    if let Some(batch) = self.export.batch.as_mut() {
                        batch.failures.push(tr_fmt(
                            "{display_name}: {error}",
                            &[("display_name", &display_name), ("error", &error)],
                        ));
                        batch.completed += 1;
                        batch.current = None;
                    }
                    self.update_library_batch_export_progress();
                }
            }
        }
    }

    /// Exports the media-library photo the batch opened. Folder batches
    /// render in their own worker and ignore loads.
    pub(in crate::app) fn on_library_batch_load_finished(
        &mut self,
        success: bool,
        frame: &eframe::Frame,
    ) {
        let Some(batch) = self.export.batch.as_ref() else {
            return;
        };
        let Some(LibraryBatchExportJob::MediaLibrary(current)) = batch.current.as_ref() else {
            return;
        };

        if batch.cancel_requested {
            self.complete_android_library_batch_export_item(Err(
                "batch export cancelled".to_owned()
            ));
            return;
        }

        if !success {
            let name = current.display_name().to_owned();
            if let Some(batch) = self.export.batch.as_mut() {
                if !batch.cancel_requested {
                    batch
                        .failures
                        .push(tr_fmt("{name}: photo load failed", &[("name", &name)]));
                    batch.completed += 1;
                }
                batch.current = None;
            }
            self.update_library_batch_export_progress();
            return;
        }

        let format = batch.format;
        let settings = batch.settings.clone();
        let export_override = batch.export_override.clone();
        let display_name = current.display_name().to_owned();
        let (folder, elsewhere) = self.resolve_publish_folder(
            &batch.location,
            Some((current.uri.as_str(), current.display_name())),
        );
        if let Some(batch) = self.export.batch.as_mut() {
            batch.current_elsewhere = elsewhere;
            batch.current_beside_photo =
                matches!(folder, crate::platform::PublishFolder::BesidePhoto { .. });
        }
        self.export.settings = settings;
        let original_name = super::export::export_source_stem(None, Some(&display_name));
        let Some(raw) = self.develop.loaded_raw.as_deref() else {
            self.complete_android_library_batch_export_item(Err(tr_fmt(
                "{display_name}: loaded photo data is unavailable",
                &[("display_name", &display_name)],
            )));
            return;
        };
        let name_context =
            crate::export_naming::ExportNameContext::from_raw(original_name, raw, None);
        let stem = crate::export_naming::render_export_stem_or_default(
            &self.preferences.export_name_template,
            &name_context,
        );
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        // MediaStore and the folders number a name that is already taken, so
        // the batch asks for the plain name every time.
        let gallery_name = format!("{stem}.{}", format.extension());
        let cache_file_name = format!("{stem}-{timestamp}.{}", format.extension());
        let destination = match self.prepare_android_export_destination(
            gallery_name,
            cache_file_name,
            format,
            &folder,
        ) {
            Ok(destination) => destination,
            Err(error) => {
                self.complete_android_library_batch_export_item(Err(tr_fmt(
                    "{display_name}: {error}",
                    &[("display_name", &display_name), ("error", &error)],
                )));
                return;
            }
        };
        let cleanup = destination.clone();
        let mut start_error = None;
        let started = match self.capture_export_task_request(
            ExportItemOutput::Single(destination),
            frame,
            format,
            Some(&export_override),
        ) {
            Ok(Some(request)) => {
                match self.start_export_task(request, ExportTaskKind::LibraryBatch) {
                    Ok(()) => true,
                    Err(error) => {
                        start_error = Some(error);
                        false
                    }
                }
            }
            Ok(None) => false,
            Err(error) => {
                start_error = Some(error);
                false
            }
        };
        // Keep batch export in the library without invoking interactive tab
        // transition side effects while its worker is active.
        self.ui.active_tab = AppTab::Library;
        if !started {
            self.cancel_android_export_destination(&cleanup);
            let error = start_error.unwrap_or_else(|| tr("could not start export").to_owned());
            self.complete_android_library_batch_export_item(Err(tr_fmt(
                "{display_name}: {error}",
                &[("display_name", &display_name), ("error", &error)],
            )));
        }
    }

    pub(in crate::app) fn complete_android_library_batch_export_item(
        &mut self,
        result: Result<(), String>,
    ) {
        if let Some(batch) = self.export.batch.as_mut() {
            let name = batch
                .current
                .as_ref()
                .map(LibraryBatchExportJob::display_name)
                .unwrap_or_else(|| tr("image").to_owned());
            let elsewhere = batch.current_elsewhere.take();
            let beside_photo = std::mem::take(&mut batch.current_beside_photo);
            match result {
                Ok(()) => {
                    batch.completed += 1;
                    if let Some(reason) = elsewhere {
                        batch.saved_elsewhere.push(tr_fmt(
                            "{name}: {error}",
                            &[("name", &name), ("error", &reason)],
                        ));
                    } else if beside_photo {
                        batch.beside_photo += 1;
                    }
                }
                Err(error) if !batch.cancel_requested => {
                    batch.failures.push(if error.starts_with(&name) {
                        error
                    } else {
                        tr_fmt("{name}: {error}", &[("name", &name), ("error", &error)])
                    });
                    batch.completed += 1;
                }
                Err(_) => {}
            }
            batch.current = None;
        }
        if let Some(task) = self.export.task.as_mut() {
            if task.kind == ExportTaskKind::LibraryBatch {
                task.receiver = None;
                task.output = None;
                task.completed_tiles = 0;
                task.total_tiles = 0;
                task.phase = tr("Preparing next image…").to_owned();
            }
        }
        self.update_library_batch_export_progress();
        let finished_or_cancelled = self
            .export
            .batch
            .as_ref()
            .is_some_and(|batch| batch.cancel_requested || batch.pending.is_empty());
        if finished_or_cancelled {
            self.finish_library_batch_export();
        }
    }

    pub(in crate::app) fn resume_android_library_batch_export_if_possible(
        &mut self,
        frame: &eframe::Frame,
    ) {
        let export_worker_active = self.export.task.as_ref().is_some_and(|task| {
            task.kind == ExportTaskKind::LibraryBatch
                && matches!(task.receiver.as_ref(), Some(ExportTaskReceiver::Tiled(_)))
        });
        if self.ui.active_tab == AppTab::Develop
            || self.android.picker_pending
            || self.develop.running_load.is_some()
            || export_worker_active
            || self.export.publishing.is_some()
        {
            return;
        }
        let should_resume = self.export.batch.as_ref().is_some_and(|batch| {
            matches!(batch.edits_check, BatchEditsCheck::Passed { .. })
                && !batch.cancel_requested
                && batch.current.is_none()
                && !batch.pending.is_empty()
        });
        if should_resume {
            self.start_next_library_export(frame);
        }
    }

    pub(in crate::app) fn finish_library_batch_export(&mut self) {
        let Some(batch) = self.export.batch.take() else {
            return;
        };
        // A library Edit In: its photo opens in the editor instead of a
        // notice that it was exported.
        if let (Some(target), Some(file)) = (&batch.edit_in, &batch.edit_in_file) {
            if batch.failures.is_empty() && !batch.cancel_requested {
                self.export.task = None;
                self.open_in_editor(target, file);
                self.egui_ctx.request_repaint();
                return;
            }
        }
        let succeeded = batch.completed.saturating_sub(batch.failures.len());
        let failure_count = batch.failures.len();
        let failures = batch.failures.join(" · ");
        let message = if batch.cancel_requested && !batch.failures.is_empty() {
            tr_fmt(
                "Batch export cancelled after {succeeded} of {total} images exported. {failure_count} failed. {failures}",
                &[
                    ("succeeded", &succeeded),
                    ("total", &batch.total),
                    ("failure_count", &failure_count),
                    ("failures", &failures),
                ],
            )
        } else if batch.cancel_requested {
            tr_fmt(
                "Batch export cancelled after {succeeded} of {total} images exported.",
                &[("succeeded", &succeeded), ("total", &batch.total)],
            )
        } else if batch.failures.is_empty() {
            let location = match &batch.location {
                TaskLocation::CalibRawFolder => Some(self.platform.export_location_label()),
                TaskLocation::PhotoFolder => None,
                TaskLocation::Picked(folder) => Some(folder.label.as_str()),
            };
            let exported_to = |succeeded: usize, location: &str| {
                if succeeded == 1 {
                    tr_fmt(
                        "Exported {succeeded} image to {location}.",
                        &[("succeeded", &succeeded), ("location", &location)],
                    )
                } else {
                    tr_fmt(
                        "Exported {succeeded} images to {location}.",
                        &[("succeeded", &succeeded), ("location", &location)],
                    )
                }
            };
            let exported_beside_photos = |succeeded: usize| {
                if succeeded == 1 {
                    tr_fmt(
                        "Exported {succeeded} image next to its photo.",
                        &[("succeeded", &succeeded)],
                    )
                } else {
                    tr_fmt(
                        "Exported {succeeded} images next to their photos.",
                        &[("succeeded", &succeeded)],
                    )
                }
            };
            match (self.caps().has_media_library(), location) {
                (true, Some(location)) => exported_to(succeeded, location),
                // Photo's folder: a photo in CalibRaw's own library, or one
                // saved elsewhere, went to the CalibRaw folder instead.
                (true, None) => {
                    let in_calibraw_folder = succeeded.saturating_sub(batch.beside_photo);
                    let calibraw_folder = self.platform.export_location_label();
                    match (batch.beside_photo, in_calibraw_folder) {
                        (beside, 0) => exported_beside_photos(beside),
                        (0, other) => exported_to(other, calibraw_folder),
                        (beside, other) => format!(
                            "{} {}",
                            exported_beside_photos(beside),
                            exported_to(other, calibraw_folder)
                        ),
                    }
                }
                (false, _) if succeeded == 1 => {
                    tr_fmt("Exported {succeeded} image.", &[("succeeded", &succeeded)])
                }
                (false, _) => tr_fmt("Exported {succeeded} images.", &[("succeeded", &succeeded)]),
            }
        } else {
            tr_fmt(
                "Exported {succeeded} of {total} images. {failures}",
                &[
                    ("succeeded", &succeeded),
                    ("total", &batch.total),
                    ("failures", &failures),
                ],
            )
        };
        let message = if batch.saved_elsewhere.is_empty() {
            message
        } else {
            let saved_elsewhere = tr_fmt(
                "{count} saved to {location} instead: {fallbacks}",
                &[
                    ("count", &batch.saved_elsewhere.len()),
                    ("location", &self.platform.export_location_label()),
                    ("fallbacks", &batch.saved_elsewhere.join(" · ")),
                ],
            );
            format!("{message} {saved_elsewhere}")
        };
        if !batch.failures.is_empty() {
            self.report_error(ErrorKind::BatchExport, message);
        } else if !batch.saved_elsewhere.is_empty() {
            self.report_error(ErrorKind::ExportElsewhere, message);
        } else {
            self.ui.notice = Some(message);
        }
        self.export.task = None;
        if batch.location != TaskLocation::CalibRawFolder && succeeded > batch.saved_elsewhere.len()
        {
            self.show_folder_export_in_library();
        }
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn start_library_exports(
        &mut self,
        jobs: Vec<(PathBuf, LibraryExportDestination)>,
        settings: ExportSettings,
        format: ExportFormat,
        export_override: ExportOverride,
        frame: &eframe::Frame,
    ) {
        let rendered = self.export.rendered_settings(&settings);
        self.start_library_export_jobs(
            jobs,
            LibraryExportSettings {
                chosen: settings,
                rendered,
            },
            format,
            export_override,
            None,
            frame,
        );
    }

    /// Starts the desktop batch export of `jobs`, rendered with
    /// `settings.rendered`; `edit_in` opens its photo in that editor once
    /// it is saved.
    pub(in crate::app) fn start_library_export_jobs(
        &mut self,
        jobs: Vec<(PathBuf, LibraryExportDestination)>,
        settings: LibraryExportSettings,
        format: ExportFormat,
        export_override: ExportOverride,
        edit_in: Option<crate::edit_in::EditInTarget>,
        frame: &eframe::Frame,
    ) {
        let LibraryExportSettings {
            chosen: settings,
            rendered,
        } = settings;
        if jobs.is_empty() || self.export.task.is_some() {
            if self.export.task.is_some() {
                self.report_error(
                    ErrorKind::ExportUnavailable,
                    tr("An export is already running.").to_owned(),
                );
            }
            return;
        }
        let Some(render_state) = frame.wgpu_render_state() else {
            self.report_error(
                ErrorKind::BatchExport,
                tr("Export requires the wgpu renderer."),
            );
            return;
        };
        let pending = jobs
            .into_iter()
            .map(|(source, destination)| FileBatchExportJob {
                source,
                destination,
            })
            .collect::<VecDeque<_>>();
        let total = pending.len();
        let photos = pending
            .iter()
            .map(FileBatchExportJob::sidecar_target)
            .collect();
        let cancellation = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let request = DesktopLibraryBatchExportRequest {
            jobs: pending,
            context: DesktopLibraryExportContext {
                ai_denoise_quality: self.ai.ai_denoise_quality,
                device: render_state.device.clone(),
                queue: render_state.queue.clone(),
                format,
                settings: rendered,
                camera_profile_mode: self.preferences.camera_profile_mode,
                camera_profile_folder: self.preferences.camera_profile_folder.clone(),
                last_camera_profile: self.preferences.last_camera_profile.clone(),
                default_exposure: self.new_image_exposure(),
                automatic_lens: self.preferences.automatic_lens_correction,
                camera_match: self.camera_match_enabled(),
                export_override: export_override.clone(),
                luts: self.luts.sources(),
                decode_gate: self.library.decode_gate(),
                cancellation: Arc::clone(&cancellation),
            },
            repaint: self.egui_ctx.clone(),
        };
        self.export.batch = Some(LibraryBatchExportState {
            edits_check: BatchEditsCheck::Passed {
                without_edits: Vec::new(),
            },
            folder_request: Some(request),
            pending: VecDeque::new(),
            current: None,
            total,
            completed: 0,
            failures: Vec::new(),
            cancel_requested: false,
            format,
            settings,
            export_override,
            edit_in,
            edit_in_file: None,
            location: TaskLocation::CalibRawFolder,
            current_elsewhere: None,
            saved_elsewhere: Vec::new(),
            current_beside_photo: false,
            beside_photo: 0,
        });
        self.export.task = Some(ExportTask::new(
            ExportTaskKind::LibraryBatch,
            cancellation,
            None,
            None,
            total,
        ));
        self.ui.notice = None;
        self.start_batch_edits_check(photos);
        self.egui_ctx.request_repaint();
    }

    pub(in crate::app) fn poll_android_export_publish(&mut self) {
        while let Some(result) = self.platform.take_export_publish_result() {
            let into_folder = self
                .export
                .publishing
                .take()
                .is_some_and(|publish| publish.into_folder);
            let Some(result) = self.take_slide_publish_result(result) else {
                continue;
            };
            if let Some(batch) = self.export.batch.as_mut() {
                match result {
                    ExportPublishResult::Published(_) => {
                        self.complete_android_library_batch_export_item(Ok(()));
                    }
                    ExportPublishResult::PublishedInstead { reason, .. } => {
                        batch.current_elsewhere = Some(reason);
                        self.complete_android_library_batch_export_item(Ok(()));
                    }
                    ExportPublishResult::Failed(error) => {
                        log::error!("Android batch export publish failed: {error}");
                        self.complete_android_library_batch_export_item(Err(error));
                    }
                }
                continue;
            }
            match result {
                ExportPublishResult::Published(published) => {
                    self.ui.notice = Some(tr_fmt(
                        "Exported to {location}",
                        &[("location", &published.location)],
                    ));
                    self.report_saved_elsewhere(&published.location);
                    self.share_finished_export(&published);
                    if into_folder {
                        self.show_folder_export_in_library();
                    }
                }
                ExportPublishResult::PublishedInstead { published, reason } => {
                    self.ui.notice = Some(tr_fmt(
                        "Exported to {location}",
                        &[("location", &published.location)],
                    ));
                    self.export.saved_elsewhere.get_or_insert(reason);
                    self.report_saved_elsewhere(&published.location);
                    self.share_finished_export(&published);
                }
                ExportPublishResult::Failed(error) => {
                    self.export.share_mime_type = None;
                    self.export.saved_elsewhere = None;
                    self.report_error(
                        ErrorKind::Export,
                        tr_fmt("Export failed: {error}", &[("error", &error)]),
                    );
                }
            }
            self.export.task = None;
        }
    }

    pub(in crate::app) fn poll_library_batch_export_worker(&mut self) {
        let (events, disconnected) = {
            let receiver = self.export.task.as_ref().and_then(|task| {
                if task.kind != ExportTaskKind::LibraryBatch {
                    return None;
                }
                match task.receiver.as_ref() {
                    Some(ExportTaskReceiver::LibraryBatch(receiver)) => Some(receiver),
                    _ => None,
                }
            });
            drain_worker_events(receiver, |_| false)
        };

        let mut finished = false;
        for event in events {
            match event {
                LibraryBatchExportEvent::Started { job } => {
                    let picture = self.library.photo_thumbnail(
                        &LibraryLocator::Desktop(job.source.clone()),
                        &self.egui_ctx,
                    );
                    if let Some(batch) = self.export.batch.as_mut() {
                        batch.current = Some(LibraryBatchExportJob::File(job));
                    }
                    if let Some(task) = self.export.task.as_mut() {
                        task.begin_photo(picture);
                        task.phase = tr("Rendering image…").to_owned();
                    }
                    self.update_library_batch_export_progress();
                }
                LibraryBatchExportEvent::Planned(steps) => {
                    if let Some(task) = self.export.task.as_mut() {
                        task.steps = Some(steps);
                    }
                }
                LibraryBatchExportEvent::Progress {
                    completed_tiles,
                    total_tiles,
                } => {
                    if let Some(task) = self.export.task.as_mut() {
                        task.show_final_tiles(completed_tiles, total_tiles);
                        task.phase = tr("Rendering image…").to_owned();
                    }
                    self.update_library_batch_export_progress();
                }
                LibraryBatchExportEvent::TileLayout(layout) => {
                    if let Some(task) = self.export.task.as_mut() {
                        task.place_tiles(&layout);
                    }
                }
                LibraryBatchExportEvent::Step(progress) => {
                    if let Some(task) = self.export.task.as_mut() {
                        task.show_step(progress);
                    }
                }
                LibraryBatchExportEvent::Denoising { completed, total } => {
                    if let Some(task) = self.export.task.as_mut() {
                        task.begin_stage(ExportStage::Denoise);
                        task.phase = ai_denoise_phase(completed, total);
                    }
                }
                LibraryBatchExportEvent::ItemFinished { path, error } => {
                    let mut exported = None;
                    if let Some(batch) = self.export.batch.as_mut() {
                        batch.completed += 1;
                        batch.current = None;
                        if let Some(error) = error {
                            batch.failures.push(error);
                        }
                        if batch.edit_in.is_some() {
                            batch.edit_in_file = path;
                        } else {
                            exported = path;
                        }
                    }
                    if let Some(task) = self.export.task.as_mut() {
                        task.completed_tiles = 0;
                        task.total_tiles = 0;
                        task.steps = None;
                        task.phase = tr("Preparing next image…").to_owned();
                    }
                    self.update_library_batch_export_progress();
                    if let Some(exported) = exported {
                        self.remember_export_folder(&exported);
                    }
                }
                LibraryBatchExportEvent::Finished { cancelled, error } => {
                    if let Some(batch) = self.export.batch.as_mut() {
                        batch.cancel_requested |= cancelled;
                        if let Some(error) = error {
                            batch.failures.push(error);
                        }
                    }
                    finished = true;
                }
            }
        }

        if disconnected && !finished {
            if let Some(batch) = self.export.batch.as_mut() {
                batch
                    .failures
                    .push(tr("Batch export worker stopped unexpectedly.").to_owned());
            }
            finished = true;
        }

        if finished {
            if let Some(task) = self.export.task.as_mut() {
                task.receiver = None;
            }
            self.finish_library_batch_export();
        }
    }
}
