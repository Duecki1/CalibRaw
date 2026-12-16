//! Rendering photos with the edits saved in their sidecars, away from the
//! editor: the library's edited thumbnails and Develop's reference photo.
//! A photo renders as the editor's fitted preview shows it, on the editor's
//! GPU device with the programs the editor compiled, reduced to a small size.

use super::{
    fitted_pipeline_options, masks_have_missing_range_sources, reconstruct_canonical_mask_source,
    CalibRawApp, ErrorKind,
};
use crate::i18n::tr_fmt;
use crate::luts::{LookLut, LutStore, ResolvedLook};
use crate::pipeline::camera_look::CameraMatch;
use crate::pipeline::ExposureParams;
use crate::pipeline::{
    build_proxy, load_raw_file_with_profile_selection, transform_thumbnail_geometry_with_lens,
    CameraProfileMode, CardSwitch, GpuParams, GpuProgramPrewarm, LoadedRaw, MaskStack, ProxySpec,
    RawGpuPipeline, RawThumbnail, RemoveSceneContext, SourceCorrections,
};
use crate::platform::Platform;
use crate::sidecar::{EditState, SidecarError};
use eframe::wgpu;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

/// The editor's GPU device, which saved edits render on, and the programs
/// they reuse.
#[derive(Clone)]
pub(crate) struct SavedEditsGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    programs: Arc<GpuProgramPrewarm>,
}

impl SavedEditsGpu {
    pub(crate) fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        programs: Arc<GpuProgramPrewarm>,
    ) -> Self {
        Self {
            device,
            queue,
            programs,
        }
    }

    /// The fitted preview's pipeline for `raw`, built from programs compiled
    /// before where they fit.
    fn pipeline(
        &self,
        raw: &LoadedRaw,
        params: &GpuParams,
        mask_count: usize,
    ) -> Result<RawGpuPipeline, String> {
        let options = fitted_pipeline_options(mask_count);
        RawGpuPipeline::new_reusing(
            &self.device,
            &self.queue,
            raw,
            params,
            options,
            Some(&self.programs),
        )
        .map_err(|error| {
            tr_fmt(
                "could not prepare edited thumbnail rendering: {error}",
                &[("error", &format!("{error:#}"))],
            )
        })
    }
}

/// What rendering saved edits takes from the settings: the camera profiles a
/// sidecar may name and the LUTs it may apply.
#[derive(Clone)]
pub(crate) struct SavedEditsSettings {
    camera_profile_mode: CameraProfileMode,
    camera_profile_folder: Option<PathBuf>,
    luts: Option<LutStore>,
}

impl SavedEditsSettings {
    /// The camera look and LUT of an edit with `exposure` while their cards
    /// are on; without the LUT when the library does not hold it.
    fn look(
        &self,
        exposure: &ExposureParams,
        look_lut: Option<&LookLut>,
        camera_match: &CameraMatch,
    ) -> Option<ResolvedLook> {
        let creative = applied_lut(exposure, look_lut).and_then(|look| {
            let lut = self.luts.as_ref()?.load(look.id).ok()?;
            Some(ResolvedLook::creative(lut, look.amount))
        });
        let camera = camera_match
            .look()
            .filter(|_| exposure.card_on(CardSwitch::CameraMatch));
        ResolvedLook::of_edit(creative, camera)
    }
}

/// The LUT an edit with `exposure` renders: none while the LUT card is
/// switched off.
fn applied_lut<'a>(
    exposure: &ExposureParams,
    look_lut: Option<&'a LookLut>,
) -> Option<&'a LookLut> {
    look_lut.filter(|_| exposure.card_on(CardSwitch::Lut))
}

/// Where a photo, its sidecar and its developed thumbnail live.
#[derive(Clone, Debug)]
pub(crate) enum EditedPhoto {
    /// A file with its sidecar beside it and its developed thumbnail in the
    /// desktop cache.
    File(PathBuf),
    /// A media-library photo, reached through the platform.
    MediaLibrary { uri: String, display_name: String },
}

impl EditedPhoto {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::MediaLibrary { display_name, .. } => display_name.clone(),
        }
    }

    /// The saved edits and the sidecar's render fingerprint; `None` without a
    /// sidecar, or with one the editor would ignore as invalid.
    fn load_edits(&self, platform: &dyn Platform) -> Result<Option<(EditState, u64)>, String> {
        let loaded = match self {
            Self::File(path) => crate::sidecar::load_desktop_for_render(path),
            Self::MediaLibrary { uri, display_name } => {
                platform.load_sidecar_for_render(uri, display_name)
            }
        };
        match loaded {
            Ok(loaded) => Ok(loaded.map(|(sidecar, fingerprint)| (sidecar.edits, fingerprint))),
            Err(SidecarError::Invalid(error)) => {
                log::warn!(
                    "ignoring the invalid sidecar of {} while rendering its edits: {error}",
                    self.label()
                );
                Ok(None)
            }
            Err(error) => Err(tr_fmt(
                "could not load edits for {path}: {error}",
                &[("path", &self.label()), ("error", &error)],
            )),
        }
    }

    /// Decodes the photo with the camera profile `edits` name, with its
    /// embedded preview when `camera_preview` (a pending Camera match fits
    /// it); a media-library photo is readable only while it decodes.
    fn decode(
        &self,
        platform: &dyn Platform,
        settings: &SavedEditsSettings,
        edits: &EditState,
        camera_preview: bool,
    ) -> Result<(LoadedRaw, Option<Arc<RawThumbnail>>), String> {
        let profile_folder = settings.camera_profile_folder.as_deref();
        let requested_profile = edits
            .camera_profile
            .as_ref()
            .and_then(|relative| profile_folder.map(|root| root.join(relative)));
        let decode = |path: &Path| {
            let raw = load_raw_file_with_profile_selection(
                path,
                settings.camera_profile_mode,
                profile_folder,
                requested_profile.as_deref(),
            )
            .map_err(|error| {
                tr_fmt(
                    "could not decode edited RAW {path}: {error}",
                    &[("path", &self.label()), ("error", &format!("{error:#}"))],
                )
            })?;
            let preview = camera_preview
                .then(|| crate::app::camera_match::read_camera_preview(path))
                .flatten();
            Ok((raw, preview))
        };
        match self {
            Self::File(path) => decode(path),
            Self::MediaLibrary { uri, display_name } => {
                let mut decoded = None;
                platform.read_library_photo(uri, display_name, &mut |path| {
                    decoded = Some(decode(path)?);
                    Ok(())
                })?;
                decoded.ok_or_else(|| format!("the platform returned no read of {display_name}"))
            }
        }
    }

    /// Keeps `thumbnail` as the photo's developed thumbnail while the sidecar
    /// still has `fingerprint`; false, and nothing kept, once it changed.
    fn save_developed_thumbnail(
        &self,
        platform: &dyn Platform,
        thumbnail: &RawThumbnail,
        fingerprint: u64,
    ) -> Result<bool, String> {
        match self {
            Self::File(path) => {
                match crate::sidecar::save_developed_thumbnail_cache(path, thumbnail, fingerprint) {
                    Ok(_) => Ok(true),
                    // The cache refuses a thumbnail whose sidecar changed.
                    Err(_)
                        if crate::sidecar::desktop_sidecar_fingerprint(path)?
                            != Some(fingerprint) =>
                    {
                        Ok(false)
                    }
                    Err(error) => Err(error),
                }
            }
            Self::MediaLibrary { uri, display_name } => platform.save_rendered_developed_thumbnail(
                uri,
                display_name,
                thumbnail,
                fingerprint,
            ),
        }
    }
}

/// A finished render of a photo's saved edits.
pub(crate) enum EditedRender {
    /// The edits, rendered. `current` is false when the sidecar changed while
    /// they rendered: the thumbnail then shows older edits and is not kept.
    Rendered {
        thumbnail: RawThumbnail,
        current: bool,
    },
    /// The sidecar holds no edits that change the photo.
    Unedited,
    /// Stopped before the photo was decoded or rendered.
    Cancelled,
}

/// One photo to render with its saved edits.
pub(crate) struct EditedRenderJob<'a> {
    pub(crate) photo: &'a EditedPhoto,
    /// The long edge the result is fitted into.
    pub(crate) maximum_edge: u32,
    /// Whether the saved lens correction applies, which resamples the whole
    /// photo. Library thumbnails, too small to show it, leave it out. The
    /// saved hot pixel removal always applies: it repairs single photosites,
    /// which a thumbnail would show as coloured dots.
    pub(crate) lens_correction: bool,
    pub(crate) gpu: &'a SavedEditsGpu,
    pub(crate) settings: &'a SavedEditsSettings,
    pub(crate) platform: &'a dyn Platform,
    /// Read while the photo decodes, so an interactive decode goes first.
    pub(crate) decode_gate: &'a RwLock<()>,
    /// Checked before the photo is decoded and before it renders.
    pub(crate) cancel: &'a AtomicBool,
}

impl EditedRenderJob<'_> {
    /// Renders the photo as its sidecar saved it and keeps the result as its
    /// developed thumbnail. A render without the edit's LUT, which the
    /// library does not hold, is not kept, so the LUT shows once imported.
    pub(crate) fn run(&self) -> Result<EditedRender, String> {
        let Some((edits, fingerprint)) = self.photo.load_edits(self.platform)? else {
            return Ok(EditedRender::Unedited);
        };
        if !crate::sidecar::edit_state_has_adjustments(&edits) {
            return Ok(EditedRender::Unedited);
        }
        if self.cancelled() {
            return Ok(EditedRender::Cancelled);
        }
        let fits_camera_match =
            edits.camera_match.is_pending() && edits.exposure.card_on(CardSwitch::CameraMatch);
        let (raw, camera_preview) = {
            // The gate guards no data, so a poisoned one is usable.
            let _decoding = self
                .decode_gate
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            self.photo
                .decode(self.platform, self.settings, &edits, fits_camera_match)?
        };
        if self.cancelled() {
            return Ok(EditedRender::Cancelled);
        }
        let (thumbnail, complete) = render_saved_edits(SavedEditsRender {
            gpu: self.gpu,
            settings: self.settings,
            full_raw: raw,
            edits,
            camera_preview: camera_preview.as_deref(),
            label: &self.photo.label(),
            maximum_edge: self.maximum_edge,
            lens_correction: self.lens_correction,
        })?;
        let current = !complete
            || self
                .photo
                .save_developed_thumbnail(self.platform, &thumbnail, fingerprint)?;
        Ok(EditedRender::Rendered { thumbnail, current })
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

/// A photo to render with its saved edits ([`render_saved_edits`]).
struct SavedEditsRender<'a> {
    gpu: &'a SavedEditsGpu,
    settings: &'a SavedEditsSettings,
    full_raw: LoadedRaw,
    edits: EditState,
    /// The embedded preview a pending Camera match is fitted to.
    camera_preview: Option<&'a RawThumbnail>,
    /// The photo, for diagnostics.
    label: &'a str,
    /// The long edge the result is fitted into.
    maximum_edge: u32,
    /// Whether the saved lens correction applies.
    lens_correction: bool,
}

/// The photo rendered with its edits as the editor's fitted preview shows
/// them, fitted into `maximum_edge`, with the hot pixel removal the edit asks
/// for, and without its lens correction unless `lens_correction`. A pending
/// Camera match is fitted first, as opening the photo would fit it. Also
/// returns whether the render is complete: false without the edit's LUT,
/// which the library does not hold.
fn render_saved_edits(render: SavedEditsRender<'_>) -> Result<(RawThumbnail, bool), String> {
    let SavedEditsRender {
        gpu,
        settings,
        full_raw,
        edits,
        camera_preview,
        label,
        maximum_edge,
        lens_correction,
    } = render;
    let EditState {
        mut exposure,
        geometry,
        masks,
        remove,
        lens,
        look_lut,
        mut camera_match,
        ..
    } = edits;
    let mut look = settings.look(&exposure, look_lut.as_ref(), &camera_match);
    let complete = applied_lut(&exposure, look_lut.as_ref()).is_none() || look.is_some();
    // As the editor opens a photo: the source corrections change single
    // photosites or resample the whole mosaic, which a reduced proxy no
    // longer holds, so they come first.
    let corrections = SourceCorrections {
        hot_pixels: exposure.removes_hot_pixels(),
        lens: lens_correction
            .then(|| lens.requested_correction(&full_raw))
            .flatten(),
    };
    let full_raw = match corrections.apply(&full_raw) {
        Ok(corrected) => corrected.unwrap_or(full_raw),
        // The editor shows the photo without the lens correction too when it
        // fails, with its hot pixels still repaired.
        Err(error) => {
            log::warn!("could not apply the saved lens correction: {error:#}");
            SourceCorrections {
                lens: None,
                ..corrections
            }
            .apply(&full_raw)
            .ok()
            .flatten()
            .unwrap_or(full_raw)
        }
    };
    // A film negative the Library marked renders as its estimate; opening the
    // photo saves one.
    exposure.settle_film(&full_raw, geometry);
    // The edit as it renders, with its switched-off cards at rest. Mask
    // sources develop it as stored, as the editor's do.
    let rendered = exposure.applied(lens.enabled);
    if full_raw.uses_highlight_model(&rendered) {
        full_raw.prime_highlight_model(&rendered);
    }
    // The fit renders the edit's canonical development.
    let camera_preview = camera_preview
        .filter(|_| crate::app::camera_match::camera_match_applies(&full_raw, &exposure));
    let reference = exposure.source_reference();
    if camera_preview.is_some() && full_raw.uses_highlight_model(&reference) {
        full_raw.prime_highlight_model(&reference);
    }
    let full_raw = Arc::new(full_raw);
    // The photo renders at the size it is shown at; effects that reach
    // across it scale with its full size (`source_extent`), so they look as
    // they do in the editor.
    let preview_raw = if full_raw.width.max(full_raw.height) > maximum_edge {
        Arc::new(build_proxy(
            &full_raw,
            ProxySpec {
                max_edge: maximum_edge,
            },
        ))
    } else {
        Arc::clone(&full_raw)
    };

    let mut masks = Arc::unwrap_or_clone(masks);
    let params = |masks: &MaskStack, look: Option<&ResolvedLook>| {
        GpuParams::new(&rendered, masks, &preview_raw)
            .with_vignette_geometry(geometry)
            .with_look_lut(look)
    };
    let pipeline = gpu.pipeline(
        &preview_raw,
        &params(&masks, look.as_ref()),
        masks.masks.len(),
    )?;
    if camera_match.is_pending() && exposure.card_on(CardSwitch::CameraMatch) {
        let fit = camera_preview.map(|preview| {
            crate::app::camera_match::fit_outcome(crate::app::camera_match::fit_on_pipeline(
                &gpu.device,
                &gpu.queue,
                &pipeline,
                &preview_raw,
                &exposure,
                preview,
            ))
        });
        camera_match =
            crate::app::camera_match::settle_pending_camera_match(camera_match, fit, label)?;
        look = settings.look(&exposure, look_lut.as_ref(), &camera_match);
    }
    if masks_have_missing_range_sources(&masks) {
        reconstruct_canonical_mask_source(
            &pipeline,
            &gpu.device,
            &gpu.queue,
            &full_raw,
            &preview_raw,
            &exposure,
            &mut masks,
        )?;
    }
    masks.apply_card_switches();
    CalibRawApp::upload_preview_masks(&pipeline, &gpu.queue, &masks, &preview_raw)?;
    pipeline
        .recompute_with_remove(
            &gpu.queue,
            &gpu.device,
            &params(&masks, look.as_ref()),
            RemoveSceneContext::full_frame(&remove, &full_raw, &rendered),
        )
        .map_err(|error| {
            tr_fmt(
                "Remove could not be applied: {error}",
                &[("error", &format!("{error:#}"))],
            )
        })?;
    let thumbnail = pipeline
        .output_snapshot(&gpu.device, &gpu.queue)
        .read_thumbnail_blocking(&gpu.device, &gpu.queue, maximum_edge)
        .map_err(|error| {
            tr_fmt(
                "could not read edited thumbnail pixels: {error}",
                &[("error", &format!("{error:#}"))],
            )
        })?;
    let thumbnail = transform_thumbnail_geometry_with_lens(
        &thumbnail,
        geometry,
        preview_raw.lens_geometry.as_deref(),
    );
    Ok((thumbnail, complete))
}

/// `edits` rendered on `raw`, a reduced copy of a photo, as the editor's
/// fitted preview would show them, fitted into `maximum_edge`. Without the
/// lens correction, which a reduced copy no longer holds, and without
/// fitting a pending Camera match, which needs the embedded preview. The hot
/// pixel repair leaves a binned copy as it is: it holds no single
/// photosites (`remove_hot_pixels`).
pub(crate) fn render_edit_preview(
    gpu: &SavedEditsGpu,
    settings: &SavedEditsSettings,
    raw: LoadedRaw,
    edits: EditState,
    label: &str,
    maximum_edge: u32,
) -> Result<RawThumbnail, String> {
    render_saved_edits(SavedEditsRender {
        gpu,
        settings,
        full_raw: raw,
        edits,
        camera_preview: None,
        label,
        maximum_edge,
        lens_correction: false,
    })
    .map(|(thumbnail, _)| thumbnail)
}

impl CalibRawApp {
    pub(crate) fn saved_edits_settings(&self) -> SavedEditsSettings {
        SavedEditsSettings {
            camera_profile_mode: self.preferences.camera_profile_mode,
            camera_profile_folder: self.preferences.camera_profile_folder.clone(),
            luts: self.luts.store(),
        }
    }

    /// Starts the library's next edited-thumbnail renders, and reports the
    /// renders that failed once none is left. With the dialog turned off the
    /// failures are only logged; each tile's details still name its error.
    pub(crate) fn run_library_developed_renders(&mut self) {
        if self.library.developed_render_due() {
            let settings = self.saved_edits_settings();
            self.library
                .start_developed_renders(&settings, &self.egui_ctx);
        }
        if let Some(message) = self.library.take_developed_render_failures() {
            if self.preferences.edited_thumbnail_failure_dialog {
                self.report_error(ErrorKind::EditedThumbnails, message);
            } else {
                log::warn!("{}: {message}", ErrorKind::EditedThumbnails.title());
            }
        }
    }
}
