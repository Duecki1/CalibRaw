//! Thumbnails of the open photo in each preset's look, for the rows of the
//! Presets panel. They render away from the UI thread on the editor's GPU
//! device, one preset after another, from a small copy of the open photo
//! with its current edit and the preset applied, as applying it would leave
//! it. They are kept per photo and preset: opening another photo starts
//! over, and edits made since do not render them again.

use super::*;
use crate::pipeline::{build_proxy, ProxySpec};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;

/// Longest edge of a rendered thumbnail, in pixels: about twice the row's
/// thumbnail, for high-density screens.
const THUMBNAIL_EDGE: u32 = 160;

/// What a worker sends back: a preset's file and its thumbnail.
type ThumbnailResult = (PathBuf, Result<RawThumbnail, String>);

#[derive(Default)]
pub(crate) struct PresetThumbnails {
    /// The document the textures show ([`PersistenceState::document_generation`]).
    generation: u64,
    textures: HashMap<PathBuf, egui::TextureHandle>,
    /// The presets the panel shows with thumbnails this frame.
    wanted: Vec<PathBuf>,
    /// Presets of `generation` sent to the worker and not back yet, or that
    /// failed to render, which are not asked for again.
    requested: HashSet<PathBuf>,
    worker: Option<ThumbnailWorker>,
}

/// The thread rendering a batch of thumbnails. Dropping it cancels the
/// presets it has not started.
struct ThumbnailWorker {
    receiver: mpsc::Receiver<ThumbnailResult>,
    cancel: Arc<AtomicBool>,
}

impl Drop for ThumbnailWorker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl PresetThumbnails {
    /// The rendered thumbnail of the preset at `path`, once it has arrived.
    pub(crate) fn texture(&self, path: &Path) -> Option<&egui::TextureHandle> {
        self.textures.get(path)
    }

    /// Asks for the thumbnails of `paths`, the presets the panel shows;
    /// [`CalibRawApp::sync_preset_thumbnails`] renders the missing ones.
    pub(crate) fn request(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.wanted = paths.into_iter().collect();
    }

    /// Whether a batch is rendering.
    pub(crate) fn rendering(&self) -> bool {
        self.worker.is_some()
    }

    /// Drops everything kept for an earlier document.
    fn start_document(&mut self, generation: u64) {
        if self.generation != generation {
            self.generation = generation;
            self.textures.clear();
            self.requested.clear();
            self.worker = None;
        }
    }
}

impl CalibRawApp {
    /// Installs the thumbnails that arrived and, when no batch is
    /// rendering, starts one for the wanted presets still without one.
    /// The Presets panel runs it each frame it shows.
    pub(crate) fn sync_preset_thumbnails(&mut self) {
        let generation = self.persistence.document_generation;
        self.presets.thumbnails.start_document(generation);
        self.receive_preset_thumbnails();
        if self.presets.thumbnails.worker.is_some() {
            return;
        }
        let thumbnails = &self.presets.thumbnails;
        let missing: Vec<PathBuf> = thumbnails
            .wanted
            .iter()
            .filter(|path| {
                !thumbnails.textures.contains_key(*path) && !thumbnails.requested.contains(*path)
            })
            .cloned()
            .collect();
        if missing.is_empty() || self.develop.running_load.is_some() {
            return;
        }
        let (Some(gpu), Some(preview_raw), Some(open_raw)) = (
            self.library.saved_edits_gpu().cloned(),
            self.develop.preview_raw.clone(),
            self.develop.loaded_raw.clone(),
        ) else {
            return;
        };
        let base = self.capture_sidecar_edit_state();
        let jobs: Vec<(PathBuf, SidecarEditState)> = missing
            .into_iter()
            .filter_map(|path| {
                let preset = self.presets.get(&path)?;
                let mut edits = base.clone();
                // Thumbnails show a preset at full strength, whatever the amount.
                EditTransfer::Preset {
                    preset,
                    amount: PresetAmount::FULL,
                }
                .preview_on_open(&mut edits, &open_raw);
                Some((path, edits))
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        let settings = self.saved_edits_settings();
        let label = self
            .develop
            .current_label
            .clone()
            .unwrap_or_else(|| tr("the open photo").to_owned());
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (sender, receiver) = mpsc::channel::<ThumbnailResult>();
        let repaint = self.egui_ctx.clone();
        let paths: Vec<PathBuf> = jobs.iter().map(|(path, _)| path.clone()).collect();
        let spawned = std::thread::Builder::new()
            .name("calibraw-preset-thumbnails".to_owned())
            .spawn(move || {
                // One small copy of the photo, which every preset renders on.
                let proxy = build_proxy(
                    &preview_raw,
                    ProxySpec {
                        max_edge: THUMBNAIL_EDGE * 2,
                    },
                );
                for (path, edits) in jobs {
                    if worker_cancel.load(Ordering::Acquire) {
                        return;
                    }
                    let result = crate::app::saved_edits::render_edit_preview(
                        &gpu,
                        &settings,
                        proxy.clone(),
                        edits,
                        &label,
                        THUMBNAIL_EDGE,
                    );
                    if sender.send((path, result)).is_err() {
                        return;
                    }
                    repaint.request_repaint();
                }
            });
        match spawned {
            Ok(_) => {
                let thumbnails = &mut self.presets.thumbnails;
                thumbnails.requested.extend(paths);
                thumbnails.worker = Some(ThumbnailWorker { receiver, cancel });
            }
            Err(error) => log::warn!("could not start rendering preset thumbnails: {error}"),
        }
    }

    fn receive_preset_thumbnails(&mut self) {
        let thumbnails = &mut self.presets.thumbnails;
        let Some(worker) = &thumbnails.worker else {
            return;
        };
        let mut finished = false;
        loop {
            match worker.receiver.try_recv() {
                Ok((path, Ok(thumbnail))) => {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [thumbnail.width as usize, thumbnail.height as usize],
                        &thumbnail.rgba,
                    );
                    let texture = self.egui_ctx.load_texture(
                        format!("preset-thumbnail-{}", path.display()),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    thumbnails.textures.insert(path, texture);
                }
                // A failed preset keeps its place without a thumbnail.
                Ok((path, Err(error))) => {
                    log::warn!(
                        "could not render the thumbnail of preset {}: {error}",
                        path.display()
                    );
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    finished = true;
                    break;
                }
            }
        }
        if finished {
            thumbnails.worker = None;
        }
    }
}
