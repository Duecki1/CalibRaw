//! Focus in the library: Focus crops, which show each photo of the grid at
//! 100% where the camera focused, Quick preview ([`view`]) and the comparison of the
//! frames of a burst ([`bursts`]).
//!
//! What is known of a photo's focus is read on workers of their own
//! ([`WantedWorkers`]): first for the tiles in view, then, once the folder's
//! previews have loaded, for the rest of the folder. None of it runs until
//! one of the three is used.

use super::*;
use crate::i18n::tr;
use calibraw_core::focus_cache::FocusCrop;
use calibraw_core::pipeline::focus::{FocusAnalysis, FocusArea, FocusPicture};

mod bursts;
mod view;
mod workers;

pub(super) use bursts::{paint_verdict_badge, FocusVerdict, SOFT_ICON};
pub(super) use view::show_quick_preview;
use workers::WantedWorkers;

/// Stands for the focus in menus, buttons and badges.
pub(super) const FOCUS_ICON: &str = egui_phosphor::bold::CROSSHAIR_SIMPLE;
/// Most photos read for their focus at once. Each holds its decoded picture.
const MAX_FOCUS_WORKERS: usize = 4;
/// How many photos out of view each worker has waiting. The rest is looked up
/// again when they are done.
const BACKGROUND_JOBS_PER_WORKER: usize = 4;
/// Finished crops taken over per frame; each is a texture of up to 1 MB.
const MAX_CROPS_PER_FRAME: usize = 6;

/// One version of a photo's file, whose focus is asked for. Its virtual copies
/// share the file, not the job: the second finds the crop in the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PhotoVersion {
    id: LibraryAssetId,
    photo: SidecarTarget,
    bytes: u64,
    modified_seconds: u64,
}

impl PhotoVersion {
    fn of(asset: &LibraryAsset) -> Self {
        Self {
            id: asset.id.clone(),
            photo: asset.locator.clone(),
            bytes: asset.metadata.bytes,
            modified_seconds: asset.metadata.modified_seconds,
        }
    }

    /// Whether `asset` is still the photo as it was when it was asked for.
    fn is_current(&self, asset: &LibraryAsset) -> bool {
        self.id == asset.id
            && self.bytes == asset.metadata.bytes
            && self.modified_seconds == asset.metadata.modified_seconds
    }

    /// Reads the photo's picture. For a worker.
    fn read_picture(&self, platform: &dyn Platform) -> Result<FocusPicture, String> {
        self.read(platform, |path| {
            FocusPicture::load(path).map_err(|error| format!("{error:#}"))
        })
    }

    /// Reads the photo with `load`, which gets a path to it. For a worker.
    fn read<T>(
        &self,
        platform: &dyn Platform,
        load: impl Fn(&Path) -> Result<T, String>,
    ) -> Result<T, String> {
        match &self.photo {
            SidecarTarget::Desktop(file) => load(file.path()),
            SidecarTarget::Android(photo) => {
                let mut read = None;
                platform.read_library_photo(&photo.raw_uri, &photo.display_name, &mut |path| {
                    read = Some(load(path)?);
                    Ok(())
                })?;
                read.ok_or_else(|| tr("the photo could not be read").to_owned())
            }
        }
    }

    /// The photo's focus crop from the cache, or else from the photo, which
    /// stores it. For a worker.
    fn read_crop(&self, platform: &dyn Platform) -> Result<FocusCrop, String> {
        let photo = match &self.photo {
            SidecarTarget::Desktop(file) => return FocusCrop::of_desktop_photo(file.path()),
            SidecarTarget::Android(photo) => photo,
        };
        match platform.load_focus_crop(&photo.raw_uri, self.bytes, self.modified_seconds) {
            Ok(Some(crop)) => return Ok(crop),
            Ok(None) => {}
            Err(error) => log::warn!("{error}"),
        }
        let crop = FocusCrop::of(&self.read_picture(platform)?);
        if let Err(error) =
            platform.save_focus_crop(&photo.raw_uri, self.bytes, self.modified_seconds, &crop)
        {
            log::warn!("{error}");
        }
        Ok(crop)
    }
}

/// A finished crop, ready to upload.
struct LoadedCrop {
    image: egui::ColorImage,
    spot: [f32; 2],
    analysis: FocusAnalysis,
}

/// The library's focus work.
#[derive(Default)]
pub(super) struct LibraryFocus {
    /// Started when a crop is first asked for.
    crops: Option<WantedWorkers<PhotoVersion, LoadedCrop>>,
    crop_workers: usize,
    /// The entries whose crop the grid shows this frame, then those just out
    /// of view.
    shown: Vec<usize>,
    preloaded: Vec<usize>,
    bursts: bursts::BurstComparison,
    view: Option<view::QuickPreview>,
    /// The first photo in the grid's view while the active one is out of it.
    first_in_grid: Option<LibraryAssetId>,
}

impl LibraryFocus {
    /// The photos, their dates or what is known of their focus changed, so
    /// their bursts are compared again.
    pub(super) fn photos_changed(&mut self) {
        self.bursts.photos_changed();
    }
}

/// What the library knows about one photo's focus.
#[derive(Default)]
pub(super) struct EntryFocus {
    state: FocusState,
    crop: Option<CropTexture>,
    /// The grid showed the photo's crop since the last one arrived.
    crop_wanted: bool,
    verdict: Option<FocusVerdict>,
    /// The burst `verdict` comes from ([`bursts`]).
    compared: Option<u64>,
}

#[derive(Default)]
enum FocusState {
    #[default]
    Unknown,
    Known {
        analysis: FocusAnalysis,
        /// [`FocusAnalysis::is_soft`], which sorts the whole map.
        soft: bool,
    },
    Failed(String),
}

struct CropTexture {
    texture: egui::TextureHandle,
    /// [`FocusCrop::spot`].
    spot: [f32; 2],
}

impl EntryFocus {
    pub(super) fn verdict(&self) -> Option<FocusVerdict> {
        self.verdict
    }

    /// Reads a photo that failed again, after a rescan.
    pub(super) fn forget_failure(&mut self) {
        if matches!(self.state, FocusState::Failed(_)) {
            self.state = FocusState::Unknown;
            self.compared = None;
        }
    }

    /// Whether nothing more is to be learned about the photo.
    fn is_settled(&self) -> bool {
        !matches!(self.state, FocusState::Unknown)
    }

    /// Whether the photo's crop is still to come.
    pub(super) fn crop_pending(&self) -> bool {
        self.crop.is_none() && !matches!(self.state, FocusState::Failed(_))
    }

    /// The photo's focus point, once it is known.
    fn area(&self) -> Option<FocusArea> {
        match &self.state {
            FocusState::Known { analysis, .. } => analysis.area,
            FocusState::Unknown | FocusState::Failed(_) => None,
        }
    }

    /// Why the crop does not show the photo's focus, if it does not.
    pub(super) fn crop_problem(&self) -> Option<String> {
        match &self.state {
            FocusState::Failed(error) => Some(error.clone()),
            FocusState::Known { analysis, .. } => focus_problem(analysis).map(str::to_owned),
            FocusState::Unknown => None,
        }
    }

    /// The crop and the part of it that a tile of `size` points shows around
    /// its spot: one pixel of the photo per pixel of the screen, or larger
    /// where the tile is larger than the crop.
    pub(super) fn crop_for_tile(
        &self,
        size: egui::Vec2,
        pixels_per_point: f32,
    ) -> Option<(egui::TextureId, egui::Rect)> {
        let crop = self.crop.as_ref()?;
        let pixels = crop.texture.size_vec2();
        let shown = size * pixels_per_point / pixels;
        let shown = shown / shown.max_elem().max(1.0);
        let place = |spot: f32, shown: f32| (spot - shown * 0.5).clamp(0.0, 1.0 - shown);
        let min = egui::pos2(place(crop.spot[0], shown.x), place(crop.spot[1], shown.y));
        Some((crop.texture.id(), egui::Rect::from_min_size(min, shown)))
    }
}

impl LibraryState {
    /// Whether something shows or filters by the photos' focus, so the folder
    /// is read for it.
    pub(super) fn uses_focus(&self) -> bool {
        self.view.focus_crops || self.focus.view.is_some() || self.photo_filter.possibly_soft()
    }

    /// Whether the entry at `index` is still to be read for its focus while
    /// that is used. A JPEG hidden under its RAW is not.
    fn needs_focus(&self, index: usize) -> bool {
        let entry = &self.entries[index];
        !entry.focus.is_settled() && !self.hides_raw_companion(&entry.asset.id)
    }

    /// Whether Quick preview still reads a photo it shows or is about to.
    pub(crate) fn quick_preview_reading(&self) -> bool {
        self.focus
            .view
            .as_ref()
            .is_some_and(view::QuickPreview::is_reading)
    }

    /// How far the folder has been read for the photos' focus; `None` while it
    /// is not used or once all is read.
    pub(super) fn focus_progress(&self, paused: bool) -> Option<ThumbnailProgress> {
        if !self.uses_focus() || !self.catalog_ready {
            return None;
        }
        let missing = (0..self.entries.len())
            .filter(|&index| self.needs_focus(index))
            .count();
        let completed = self
            .entries
            .iter()
            .filter(|entry| entry.focus.is_settled())
            .count();
        (missing > 0).then_some(ThumbnailProgress {
            stage: ThumbnailStage::Focus,
            completed,
            total: completed + missing,
            paused,
        })
    }

    /// The grid shows the crop of the entry at `index`, or with `in_view`
    /// false is about to.
    pub(super) fn want_focus_crop(&mut self, index: usize, in_view: bool) {
        let entry = &mut self.entries[index];
        if !entry.focus.crop_pending() {
            return;
        }
        entry.focus.crop_wanted = true;
        if in_view {
            self.focus.shown.push(index);
        } else {
            self.focus.preloaded.push(index);
        }
    }

    /// Takes over finished focus work and compares bursts. Before the library
    /// is drawn.
    pub(super) fn poll_focus(&mut self, context: &egui::Context) {
        if let Some(view) = &mut self.focus.view {
            view.poll(context);
        }
        for _ in 0..MAX_CROPS_PER_FRAME {
            let received = self.focus.crops.as_ref().and_then(WantedWorkers::receive);
            let Some((photo, result)) = received else {
                break;
            };
            self.settle_focus_crop(&photo, result, context);
        }
        self.compare_bursts(context);
    }

    fn settle_focus_crop(
        &mut self,
        photo: &PhotoVersion,
        result: Result<LoadedCrop, String>,
        context: &egui::Context,
    ) {
        // The next photos are asked for in the frame that follows.
        context.request_repaint();
        let Some(index) = self.entry_indices.get(&photo.id).copied() else {
            return;
        };
        let entry = &mut self.entries[index];
        if !photo.is_current(&entry.asset) {
            return;
        }
        let wanted = std::mem::take(&mut entry.focus.crop_wanted);
        entry.focus.state = match result {
            Ok(crop) => {
                if wanted && self.view.focus_crops {
                    entry.focus.crop = Some(CropTexture {
                        texture: context.load_texture(
                            format!("library-focus-crop-{index}"),
                            crop.image,
                            egui::TextureOptions::LINEAR,
                        ),
                        spot: crop.spot,
                    });
                }
                FocusState::Known {
                    soft: crop.analysis.is_soft(),
                    analysis: crop.analysis,
                }
            }
            Err(error) => {
                log::warn!(
                    "could not check the focus of {}: {error}",
                    entry.asset.display_name
                );
                FocusState::Failed(error)
            }
        };
        self.focus.photos_changed();
    }

    /// Tells the workers which photos to read, after the library was drawn:
    /// the tiles in view, then those around them, then the rest of the folder.
    pub(super) fn request_focus_work(&mut self, context: &egui::Context) {
        let shown = std::mem::take(&mut self.focus.shown);
        let preloaded = std::mem::take(&mut self.focus.preloaded);
        if !self.uses_focus() {
            if let Some(workers) = &self.focus.crops {
                workers.want(Vec::new());
            }
            return;
        }
        // The folder is read from the photos in view on, then from its start.
        let first = shown
            .first()
            .copied()
            .or_else(|| self.entry_indices.get(self.active_asset_id()?).copied())
            .unwrap_or_default();
        let mut wanted: Vec<usize> = shown.into_iter().chain(preloaded).collect();
        if self.focus.crops.is_none() {
            self.start_focus_workers(context);
        }
        // Quick preview's photos go before the folder, as do the previews.
        if !self.quick_preview_reading()
            && !self.scanning
            && self.catalog_ready
            && self.thumbnail_progress.is_complete()
        {
            let background: Vec<usize> = (first..self.entries.len())
                .chain(0..first)
                .filter(|&index| self.needs_focus(index) && !wanted.contains(&index))
                .take(self.focus.crop_workers * BACKGROUND_JOBS_PER_WORKER)
                .collect();
            wanted.extend(background);
        }
        let wanted = wanted
            .into_iter()
            .map(|index| PhotoVersion::of(&self.entries[index].asset))
            .collect();
        if let Some(workers) = &self.focus.crops {
            workers.want(wanted);
        }
    }

    /// Starts the workers that read focus crops: as many as thumbnails load
    /// on, within a bound; one where memory is constrained.
    fn start_focus_workers(&mut self, context: &egui::Context) {
        let count = if self.platform.caps().constrained_memory() {
            1
        } else {
            self.active_thumbnail_worker_count()
                .clamp(1, MAX_FOCUS_WORKERS)
        };
        let platform = Arc::clone(&self.platform);
        let decode_gate = Arc::clone(&self.decode_gate);
        self.focus.crop_workers = count;
        self.focus.crops = Some(WantedWorkers::start(
            "calibraw-focus-crop",
            count,
            context,
            move |photo: &PhotoVersion| {
                let _decoding = decode_gate
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let crop = photo.read_crop(&*platform)?;
                Ok(LoadedCrop {
                    image: color_image(&crop.pixels),
                    spot: crop.spot,
                    analysis: crop.analysis,
                })
            },
        ));
    }

    /// Gives the memory and the workers to Develop. The jobs that run end; the
    /// others are asked for again once the library is back.
    pub(super) fn pause_focus_work(&mut self) {
        if let Some(workers) = &self.focus.crops {
            workers.want(Vec::new());
        }
        if let Some(view) = &mut self.focus.view {
            view.release();
        }
    }

    /// Forgets what is known of every photo's focus, for clearing the cache it
    /// is kept in.
    pub(super) fn forget_focus(&mut self) {
        for entry in &mut self.entries {
            entry.focus = EntryFocus::default();
        }
        self.focus.photos_changed();
    }

    /// Drops the crops shown longest ago beyond what is kept for scrolling
    /// back, never one of the `protected` entries, and all of them while the
    /// grid shows none.
    pub(super) fn evict_focus_crops(&mut self, protected: &HashSet<usize>) {
        if !self.view.focus_crops {
            for entry in &mut self.entries {
                entry.focus.crop = None;
            }
            return;
        }
        let limit = if self.platform.caps().constrained_memory() {
            ANDROID_TEXTURE_CACHE_LIMIT
        } else {
            DESKTOP_TEXTURE_CACHE_LIMIT
        };
        let mut unprotected: Vec<(u64, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(index, entry)| entry.focus.crop.is_some() && !protected.contains(index))
            .map(|(index, entry)| (entry.last_used, index))
            .collect();
        let excess = (unprotected.len() + protected.len()).saturating_sub(limit);
        unprotected.sort_unstable();
        for (_, index) in unprotected.into_iter().take(excess) {
            self.entries[index].focus.crop = None;
        }
    }
}

/// Why a photo's focus cannot be shown or judged, if it cannot.
fn focus_problem(analysis: &FocusAnalysis) -> Option<&'static str> {
    if !analysis.judgeable {
        Some(tr("Embedded preview too small to judge focus"))
    } else if analysis.area.is_none() {
        Some(tr("No focus point recorded"))
    } else {
        None
    }
}

fn color_image(pixels: &RawThumbnail) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied(
        [pixels.width as usize, pixels.height as usize],
        &pixels.rgba,
    )
}
