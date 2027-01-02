//! Shared by every merge: develops RAW sources to linear camera RGB with the tiled
//! demosaicer, or takes a rendered photo's linear pixels as decoded, registers them to a
//! reference frame and writes the master. Source sidecar edits are deliberately excluded:
//! merging needs linear measurements.
use super::export::write_master_tiff_header;
use super::merge_progress::{MergeStep, PhotoWork};
use super::*;
use anyhow::{ensure, Context, Result};
use calibraw_core::pipeline::alignment::{
    correct_lens_distortion, Alignment, AlignmentReference, Registration,
};
use calibraw_core::pipeline::hdr::{ExposureSettings, FrameNoise, PhotoExposure};
use rayon::prelude::*;
use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::OsString;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The photos of a merge, in the order it takes them: that of their file names. A library
/// may have to copy a photo out of its store before it can be read as a file, so a merge
/// that reads each photo once opens one at a time.
pub trait MergePhotos {
    fn count(&self) -> usize;
    /// What tells the file of photo `index` from every other, without reading it.
    fn identity(&self, index: usize) -> Result<OsString>;
    /// The file of photo `index`, which must outlive its use: a copy made for the merge may
    /// be deleted when it drops.
    fn open(&self, index: usize) -> Result<Box<dyn AsRef<Path> + '_>>;
}

/// Files on disk.
impl MergePhotos for Vec<PathBuf> {
    fn count(&self) -> usize {
        self.len()
    }

    fn identity(&self, index: usize) -> Result<OsString> {
        Ok(std::fs::canonicalize(&self[index])?.into_os_string())
    }

    fn open(&self, index: usize) -> Result<Box<dyn AsRef<Path> + '_>> {
        Ok(Box::new(&self[index]))
    }
}

/// Photos that stay open together, for a merge that reads each more than once.
pub(super) struct OpenPhotos<'a>(Vec<Box<dyn AsRef<Path> + 'a>>);

impl<'a> OpenPhotos<'a> {
    pub(super) fn open(
        photos: &'a dyn MergePhotos,
        progress: &mut impl FnMut(MergeStep) -> bool,
    ) -> Result<Self> {
        let count = photos.count();
        (0..count)
            .map(|index| {
                let step = MergeStep::Photo {
                    number: index + 1,
                    count,
                    work: PhotoWork::Reading,
                };
                ensure!(progress(step), "Merge cancelled");
                photos.open(index)
            })
            .collect::<Result<_>>()
            .map(Self)
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.0.iter().map(|file| (**file).as_ref())
    }
}

impl MergePhotos for OpenPhotos<'_> {
    fn count(&self) -> usize {
        self.0.len()
    }

    fn identity(&self, index: usize) -> Result<OsString> {
        Ok(std::fs::canonicalize((*self.0[index]).as_ref())?.into_os_string())
    }

    fn open(&self, index: usize) -> Result<Box<dyn AsRef<Path> + '_>> {
        Ok(Box::new((*self.0[index]).as_ref()))
    }
}

/// What every merge works from: its photos, how to develop them and the GPU to do it on.
pub struct MergeJob<'a, 'd> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub photos: &'a dyn MergePhotos,
    pub options: MergeOptions,
    /// AI-denoises every source, when given.
    pub denoise: Option<&'a mut SourceDenoiser<'d>>,
    pub program_prewarm: Option<Arc<GpuProgramPrewarm>>,
}

/// A merged master: linear working Rec.2020, row-major RGB.
pub struct MergedImage {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<f32>,
    /// Whether a lens profile corrected it: false when lens correction was off or no
    /// profile matched the reference source.
    pub lens_corrected: bool,
    /// Photos that could not be aligned and are not in the merge.
    pub left_out: usize,
    sources: MergeSourceKind,
    metadata: ExportMetadata,
}

impl MergedImage {
    /// Linear Rec.2020, explicitly tagged, in the samples [`MergeSourceKind::master_samples`]
    /// chooses: floating point without range compression, or 16-bit integers. Carries the
    /// reference photo's capture metadata.
    pub fn write_tiff(&self, writer: impl Write) -> Result<()> {
        let mut writer = BufWriter::new(writer);
        let samples = self.sources.master_samples();
        let size = (self.width, self.height);
        write_master_tiff_header(&mut writer, size, samples, &self.metadata)?;
        for rows in self.rgb.chunks((self.width as usize * 3).max(1) * 64) {
            writer.write_all(&samples.encode(rows))?;
        }
        writer.flush()?;
        Ok(())
    }
}

/// What a merge's sources are. Every source must be the same kind as the reference:
/// the kinds are developed differently and their pixels mean different things.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MergeSourceKind {
    /// Sensor RAWs, linear DNGs included: developed here, merged as scene radiance.
    Raw,
    /// Scene-referred floating-point TIFFs, including RAW merge masters.
    SceneRaster,
    /// Developed photos, including float TIFFs from Develop, with display white at 1.
    Rendered,
}

impl MergeSourceKind {
    fn of(raw: &LoadedRaw) -> Self {
        if !raw.is_display_referred_raster() {
            Self::Raw
        } else if raw.scene_referred_raster {
            Self::SceneRaster
        } else {
            Self::Rendered
        }
    }

    /// How a master of these sources is stored. A floating-point merge opens as scene
    /// radiance and is tone mapped, so rendered photos, whose tones are developed
    /// already, merge into an integer TIFF, which opens as a developed photo does.
    pub(super) fn master_samples(self) -> MasterSamples {
        match self {
            Self::Raw | Self::SceneRaster => MasterSamples::Float,
            Self::Rendered => MasterSamples::Integer,
        }
    }
}

/// The samples a merged master's TIFF stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MasterSamples {
    /// 32-bit floating point.
    Float,
    /// 16-bit integers, linear, with white at 1.
    Integer,
}

impl MasterSamples {
    /// `rgb` as the bytes the master's TIFF stores, little-endian like every
    /// platform CalibRaw runs on.
    pub(super) fn encode(self, rgb: &[f32]) -> Cow<'_, [u8]> {
        const { assert!(cfg!(target_endian = "little")) };
        match self {
            Self::Float => Cow::Borrowed(bytemuck::cast_slice(rgb)),
            Self::Integer => {
                Cow::Owned(bytemuck::cast_slice::<u16, u8>(&integer_samples(rgb)).to_vec())
            }
        }
    }
}

/// `rgb` in [`MasterSamples::Integer`] samples: clamped to `[0, 1]`, which a rendered
/// source's pixels fill, and rounded. A step is 1/65535, finer than an 8-bit photo's
/// darkest sRGB step (about 20 steps).
fn integer_samples(rgb: &[f32]) -> Vec<u16> {
    rgb.par_iter()
        .map(|value| (value.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16)
        .collect()
}

/// Whether a merge takes rendered photos and floating-point TIFFs as sources besides
/// RAW files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RasterSources {
    /// Only RAW files, for a merge that measures sensor values (HDR merge).
    Refuse,
    Accept,
}

/// How a merge develops and combines its sources. [`Default`] is what a merge does
/// unless the user turns something off: correct the lens, align, and reject motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MergeOptions {
    /// Repair each source's hot pixels ([`remove_hot_pixels`]) in its mosaic, as
    /// the Detail card does for a single RAW. A source without a mosaic (a linear
    /// DNG) has no photosites to repair and merges as decoded.
    pub remove_hot_pixels: bool,
    /// Reduce each source's noise with the Detail card's profiled luminance and
    /// colour noise reduction, at the amounts the source's ISO and measured noise
    /// give a photo opening in Develop ([`LoadedRaw::apply_adaptive_detail_defaults`]).
    pub denoise: bool,
    /// Correct distortion, lateral chromatic aberration and vignetting with the
    /// Lensfun profile that matches the reference source automatically. Every
    /// source takes that profile at its own focal length and aperture. Without a
    /// match, the merge is not lens corrected ([`MergedImage::lens_corrected`]).
    /// RAW sources only: rasters merge as their camera or editor corrected them.
    pub lens_correction: bool,
    /// Register every source to the reference. Without it the sources are merged
    /// pixel for pixel, as shot from a tripod.
    pub align: bool,
    /// HDR merge only: fade out a frame where it disagrees with the reference, so
    /// moving subjects do not ghost.
    pub reject_motion: bool,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            remove_hot_pixels: false,
            denoise: false,
            lens_correction: true,
            align: true,
            reject_motion: true,
        }
    }
}

/// Installs an AI-denoised image on a decoded source
/// ([`LoadedRaw::set_ai_denoised_image`]), which the merge then develops from.
/// calibraw-gpu cannot run AI models, so the caller supplies this. It gets each
/// source with a sensor mosaic, after the merge's corrections and white balance.
pub type SourceDenoiser<'a> = dyn FnMut(&Arc<LoadedRaw>) -> Result<()> + 'a;

/// Requires at least two distinct files.
pub(super) fn ensure_distinct_sources(photos: &dyn MergePhotos) -> Result<()> {
    ensure!(photos.count() >= 2, "Select at least two photos");
    let mut unique = HashSet::new();
    for index in 0..photos.count() {
        ensure!(
            unique.insert(photos.identity(index)?),
            "Merge sources must be distinct files"
        );
    }
    Ok(())
}

/// The reference source's camera: every source must match it.
pub(super) struct MergeCamera {
    pub(super) width: u32,
    pub(super) height: u32,
    identity: (String, String),
    wb_coeffs: [f32; 4],
    /// Reference white balance, camera matrix and profile exposure: camera RGB →
    /// working Rec.2020 at the scene exposure the reference opens with in Develop.
    color_transform: [[f32; 3]; 3],
    /// The reference's distortion correction, which develops leave to a later
    /// geometry pass: applied to the merged master.
    lens_geometry: Option<Arc<LensGeometryMap>>,
    /// The Lensfun profile every source is corrected with; `None` leaves them as
    /// decoded.
    lens: Option<LensfunLens>,
    /// The reference camera's sensor diagonal relative to 35 mm film, when Lensfun
    /// knows the camera.
    crop_factor: Option<f32>,
    sources: MergeSourceKind,
    /// The reference's capture metadata, which the master carries.
    metadata: ExportMetadata,
}

impl MergeCamera {
    /// `raw` is the reference, corrected with `lens`.
    fn new(raw: &LoadedRaw, lens: Option<LensfunLens>, crop_factor: Option<f32>) -> Self {
        let sources = MergeSourceKind::of(raw);
        let color_transform = match sources {
            MergeSourceKind::Raw => {
                let (wb, matrix, _) = raw.adjusted_white_balance_and_camera_transform(0.0, 0.0);
                let wb = [wb[0], 0.5 * (wb[1] + wb[3]), wb[2]];
                // The develop reads the scene before the profile's default exposure (the
                // DNG BaselineExposure, or the fallback for RAWs without one), which
                // `profiled_from_camera` in scene_source.wgsl applies with the exposure
                // the camera withheld. A master opens without either, so it carries the
                // reference's.
                let default_exposure_ev = raw.profile_color.camera_profile.default_exposure_ev
                    + raw.capture_metadata.withheld_exposure_ev;
                let profile_gain = default_exposure_ev.exp2();
                let mut color_transform = [[0.0; 3]; 3];
                for (row, matrix) in color_transform.iter_mut().zip(matrix) {
                    for c in 0..3 {
                        row[c] = matrix[c] * wb[c] * profile_gain;
                    }
                }
                color_transform
            }
            // Rasters decode to working Rec.2020 already.
            MergeSourceKind::SceneRaster | MergeSourceKind::Rendered => {
                [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
            }
        };
        Self {
            width: raw.width,
            height: raw.height,
            identity: (raw.camera_make.clone(), raw.camera_model.clone()),
            wb_coeffs: raw.wb_coeffs,
            color_transform,
            lens_geometry: raw.lens_geometry.clone(),
            lens,
            crop_factor,
            sources,
            metadata: ExportMetadata::from_raw(raw, None),
        }
    }

    /// What the merge's sources are: the reference's kind, which every source shares.
    pub(super) fn sources(&self) -> MergeSourceKind {
        self.sources
    }

    /// The reference's capture metadata.
    pub(super) fn metadata(&self) -> &ExportMetadata {
        &self.metadata
    }

    /// Converts camera RGB in reference units to working Rec.2020 with the reference's
    /// white balance, camera matrix and profile exposure ([`camera_to_working_rec2020`]).
    pub(super) fn to_working_rec2020(&self, rgb: &mut [f32]) {
        if self.sources == MergeSourceKind::Raw {
            camera_to_working_rec2020(rgb, self.color_transform);
        }
    }

    /// Whether a Lensfun profile corrected the sources.
    pub(super) fn lens_corrected(&self) -> bool {
        self.lens.is_some()
    }

    pub(super) fn crop_factor(&self) -> Option<f32> {
        self.crop_factor
    }
}

/// How [`merge_sources`] goes through the photos of one kind of merge.
pub(super) struct MergePlan {
    /// The photos in processing order; the first is the reference.
    pub(super) order: Vec<usize>,
    pub(super) exposures: Exposures,
    pub(super) rasters: RasterSources,
    pub(super) hot_pixels: HotPixelSearch,
    pub(super) unaligned: Unaligned,
}

/// Where a merge takes its photos' exposures from.
pub(super) enum Exposures {
    /// Measured already, by photo.
    Known(Vec<PhotoExposure>),
    /// The settings each RAW records, compared to the reference's as it is developed. A
    /// raster's brightness is what its camera or editor made of the exposure, so rasters
    /// count as equal.
    Recorded,
    /// The merge does not compare brightness.
    Equal,
}

/// Where [`MergeOptions::remove_hot_pixels`] looks for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HotPixelSearch {
    /// In each photo by itself.
    EachPhoto,
    /// In several photos of the sequence ([`HotPixelSurvey`]), which tells them from stars.
    Sequence,
}

/// What becomes of a photo that cannot be aligned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unaligned {
    /// It ends the merge, which needs every photo.
    Fail,
    /// The merge does without it ([`MergedImage::left_out`]).
    LeaveOut,
}

/// One developed source, registered to the reference.
pub(super) struct MergeFrame<'a> {
    /// As [`DevelopedSource::rgb`].
    pub(super) rgb: &'a [f32],
    /// As [`DevelopedSource::peak`].
    pub(super) peak: &'a [f32],
    /// Relative to the reference.
    pub(super) exposure: PhotoExposure,
    pub(super) registration: Registration,
    pub(super) noise: FrameNoise,
}

/// What [`merge_sources`] went through.
pub(super) struct MergedSources {
    camera: MergeCamera,
    left_out: usize,
}

impl MergedSources {
    /// The master of merged camera RGB `rgb` (reference units, sensor coordinates):
    /// distortion corrected when the sources were lens corrected, then converted to
    /// working Rec.2020 ([`MergeCamera::to_working_rec2020`]).
    pub(super) fn finish(self, mut rgb: Vec<f32>) -> MergedImage {
        let Self { camera, left_out } = self;
        if let Some(map) = &camera.lens_geometry {
            rgb = correct_lens_distortion(camera.width, camera.height, &rgb, map);
        }
        camera.to_working_rec2020(&mut rgb);
        MergedImage {
            width: camera.width,
            height: camera.height,
            rgb,
            lens_corrected: camera.lens_corrected(),
            left_out,
            sources: camera.sources,
            metadata: camera.metadata,
        }
    }
}

/// Develops and registers the photos of `job` one at a time, as `plan` says, and hands each
/// to `merge`, so only one photo is open and one developed frame resident. The progress
/// callback returns false to cancel between frames and tiles.
///
/// A source's frame stays in sensor coordinates, as its saturation peak is
/// measured: the distortion correction is applied to the merged master
/// ([`MergedSources::finish`]), so alignment registers frames that share the lens's
/// distortion and only one resampling corrects it.
pub(super) fn merge_sources(
    job: MergeJob,
    plan: MergePlan,
    progress: &mut impl FnMut(MergeStep) -> bool,
    mut merge: impl FnMut(&MergeCamera, MergeFrame) -> Result<()>,
) -> Result<MergedSources> {
    let (photos, options) = (job.photos, job.options);
    let order = &plan.order;
    let count = order.len();
    let mut developer = SourceDeveloper::new(job, plan.rasters);
    if options.remove_hot_pixels && plan.hot_pixels == HotPixelSearch::Sequence {
        developer.hot_pixels = HotPixels::Recurring(survey_hot_pixels(photos, progress)?);
    }
    let mut reference_settings = None;
    let mut reference: Option<AlignmentReference> = None;
    let mut left_out = Vec::new();
    for (position, &index) in order.iter().enumerate() {
        let mut report = |work| {
            progress(MergeStep::Photo {
                number: position + 1,
                count,
                work,
            })
        };
        ensure!(report(PhotoWork::Reading), "Merge cancelled");
        let file = photos.open(index)?;
        let path = (*file).as_ref();
        let developed = developer.develop(path, &mut report)?;
        let camera = developer.camera().context("Nothing to merge")?;
        let reference_settings = *reference_settings.get_or_insert(developed.settings);
        let exposure = match &plan.exposures {
            Exposures::Known(exposures) => exposures[index].relative_to(exposures[order[0]]),
            Exposures::Recorded if camera.sources == MergeSourceKind::Raw => {
                developed.settings.relative_to(reference_settings)
            }
            Exposures::Recorded | Exposures::Equal => PhotoExposure::EQUAL,
        };
        let unregistered = Registration {
            alignment: Alignment::default(),
            gain: 1.0,
        };
        let registration = match &reference {
            _ if !options.align => unregistered,
            Some(reference) => {
                ensure!(report(PhotoWork::Aligning), "Merge cancelled");
                let aligned = reference
                    .align(&developed.rgb, exposure.exposure)
                    .with_context(|| format!("align {}", path.display()));
                match aligned {
                    Err(error) if plan.unaligned == Unaligned::LeaveOut => {
                        calibraw_core::diagnostics::record(format!("Merge: left out, {error:#}"));
                        left_out.push(error);
                        continue;
                    }
                    aligned => aligned?,
                }
            }
            None => {
                ensure!(report(PhotoWork::Aligning), "Merge cancelled");
                reference = Some(AlignmentReference::new(
                    camera.width,
                    camera.height,
                    &developed.rgb,
                    exposure.exposure,
                )?);
                unregistered
            }
        };
        ensure!(report(PhotoWork::Merging), "Merge cancelled");
        merge(
            camera,
            MergeFrame {
                rgb: &developed.rgb,
                peak: &developed.peak,
                exposure,
                registration,
                noise: developed.noise,
            },
        )?;
    }
    if left_out.len() + 1 == count {
        // Only the reference is left, which is no merge.
        return Err(left_out.swap_remove(0));
    }
    Ok(MergedSources {
        camera: developer.into_camera().context("Nothing to merge")?,
        left_out: left_out.len(),
    })
}

/// Photos of a sequence, spread over it, in which its hot pixels are looked for. They have
/// to lie far enough apart for a star to have moved on.
const SURVEYED_PHOTOS: usize = 5;

fn survey_hot_pixels(
    photos: &dyn MergePhotos,
    progress: &mut impl FnMut(MergeStep) -> bool,
) -> Result<RecurringHotPixels> {
    let last = photos.count() - 1;
    let surveyed = photos.count().min(SURVEYED_PHOTOS);
    let mut survey = HotPixelSurvey::default();
    for position in 0..surveyed {
        ensure!(
            progress(MergeStep::Photo {
                number: position + 1,
                count: surveyed,
                work: PhotoWork::FindingHotPixels,
            }),
            "Merge cancelled"
        );
        let file = photos.open(position * last / (surveyed - 1).max(1))?;
        let raw = load_source((*file).as_ref())?;
        if raw.pixel_layout() != PixelLayout::Mosaic {
            // Neither do the other photos have photosites.
            break;
        }
        survey.add(&raw);
    }
    Ok(survey.finish())
}

/// Decodes a source as every merge reads it: with the camera's matrix, no DCP profile.
fn load_source(path: &Path) -> Result<LoadedRaw> {
    load_raw_file_with_profile_config(path, CameraProfileMode::MatrixOnly, None)
}

/// One source developed by [`SourceDeveloper::develop`], in sensor coordinates.
pub(super) struct DevelopedSource {
    /// Row-major RGB. From a RAW, black-subtracted, white-normalized camera RGB without
    /// white balance, clipped highlights reconstructed the way a single RAW develops
    /// them; from a raster, its working Rec.2020 as decoded.
    pub(super) rgb: Vec<f32>,
    /// Per pixel, how close it came to clipping: 1 is sensor saturation
    /// ([`sensor_footprint_peak`]).
    pub(super) peak: Vec<f32>,
    /// This source's distortion correction, which the develop leaves to a later
    /// geometry pass. Sources shot at other focal lengths than the reference have
    /// their own.
    pub(super) lens_geometry: Option<Arc<LensGeometryMap>>,
    /// Focal length in millimetres from the source's metadata; 0 when unknown.
    pub(super) focal_length_mm: f32,
    /// The exposure the source's metadata records.
    settings: ExposureSettings,
    noise: FrameNoise,
}

/// How [`SourceDeveloper`] repairs hot pixels.
enum HotPixels {
    Keep,
    /// Those found in each source ([`remove_hot_pixels`]).
    OfEachSource,
    /// Those the sources share.
    Recurring(RecurringHotPixels),
}

/// Develops merge sources one at a time the way every merge needs them: from the
/// original RAW, with hot pixels repaired, the reference's Lensfun profile and white
/// balance, and optionally noise reduction and AI denoise. A raster, when `rasters`
/// accepts it, is merged as decoded: its tones, noise and lens were developed already.
/// The first source developed is the reference.
pub(super) struct SourceDeveloper<'a, 'd> {
    job: MergeJob<'a, 'd>,
    rasters: RasterSources,
    hot_pixels: HotPixels,
    camera: Option<MergeCamera>,
}

impl<'a, 'd> SourceDeveloper<'a, 'd> {
    pub(super) fn new(job: MergeJob<'a, 'd>, rasters: RasterSources) -> Self {
        let hot_pixels = if job.options.remove_hot_pixels {
            HotPixels::OfEachSource
        } else {
            HotPixels::Keep
        };
        Self {
            job,
            rasters,
            hot_pixels,
            camera: None,
        }
    }

    /// The reference's camera, once a source has been developed.
    pub(super) fn camera(&self) -> Option<&MergeCamera> {
        self.camera.as_ref()
    }

    pub(super) fn into_camera(self) -> Option<MergeCamera> {
        self.camera
    }

    /// Develops the photo at `path`. The callback returns false to cancel between steps and
    /// tiles.
    pub(super) fn develop(
        &mut self,
        path: &Path,
        report: &mut impl FnMut(PhotoWork) -> bool,
    ) -> Result<DevelopedSource> {
        let mut raw = load_source(path)?;
        // Linear DNGs merge like sensor RAWs: their pixels are camera RGB
        // before white balance, as `render_camera_rgb` develops a mosaic.
        let kind = MergeSourceKind::of(&raw);
        ensure!(
            kind == MergeSourceKind::Raw || self.rasters == RasterSources::Accept,
            "This merge requires original RAW files, not rendered photos or TIFFs"
        );
        if let Some(camera) = &self.camera {
            ensure!(
                camera.sources == kind,
                "Merge sources must all be RAW files, all scene-referred TIFFs or all rendered photos"
            );
            ensure!(
                camera.identity == (raw.camera_make.clone(), raw.camera_model.clone())
                    && (camera.width, camera.height) == (raw.width, raw.height),
                "Merge sources must have the same camera and image dimensions"
            );
        }
        // The reference picks the profile, so every source gets the same one.
        let (lens, crop_factor) = match &self.camera {
            Some(camera) => (camera.lens.clone(), camera.crop_factor),
            None => {
                let catalog = lensfun_catalog(&raw);
                // Rasters were developed with their own lens corrections, if any, which
                // a profile cannot tell; their crop factor still sizes a panorama.
                let lens = if self.job.options.lens_correction && kind == MergeSourceKind::Raw {
                    if catalog.auto_match.is_none() {
                        calibraw_core::diagnostics::record(format!(
                            "Merge: no Lensfun profile matches {}; not lens corrected",
                            path.display()
                        ));
                    }
                    catalog.auto_match
                } else {
                    None
                };
                (lens, catalog.camera_crop_factor)
            }
        };
        if lens.is_some() || !matches!(self.hot_pixels, HotPixels::Keep) {
            ensure!(report(PhotoWork::Correcting), "Merge cancelled");
        }
        // Before anything reads the mosaic, so neither the developed frame nor
        // its saturation peak sees a hot photosite.
        let repaired = match &self.hot_pixels {
            HotPixels::Keep => None,
            HotPixels::OfEachSource => remove_hot_pixels(&raw),
            HotPixels::Recurring(hot_pixels) => hot_pixels.repair(&raw),
        };
        if let Some(repaired) = repaired {
            raw = repaired;
        }
        // A sample clips at the sensor, so the peak is measured before the
        // vignetting correction brightens the corners past white. The lens
        // correction moves no sample further than lateral chromatic
        // aberration, well inside the peak's demosaic footprint.
        let peak = sensor_footprint_peak(&raw);
        if let Some(lens) = &lens {
            raw = apply_lens_correction(&raw, &LensCorrection::Profile(lens.clone()))
                .with_context(|| format!("correct the lens of {}", path.display()))?;
        }
        let camera = &*self
            .camera
            .get_or_insert_with(|| MergeCamera::new(&raw, lens, crop_factor));
        let lens_geometry = raw.lens_geometry.clone();
        let focal_length_mm = raw.focal_length;
        let settings = ExposureSettings {
            shutter_seconds: raw.capture_metadata.shutter_seconds,
            iso: raw.capture_metadata.iso_speed,
            aperture: raw.aperture,
        };
        let noise = FrameNoise::of_photo(&raw.noise_profile);
        if kind != MergeSourceKind::Raw {
            // The merge owns its frame, which the raster shares with nothing else.
            let rgb = raw
                .scene_linear_raster()
                .with_context(|| format!("{} has no decoded pixels", path.display()))?
                .to_vec();
            return Ok(DevelopedSource {
                rgb,
                peak,
                lens_geometry,
                focal_length_mm,
                settings,
                noise,
            });
        }
        // One white balance for every source, so per-shot auto WB cannot create seams.
        raw.wb_coeffs = camera.wb_coeffs;
        let raw = Arc::new(raw);
        let denoised = match self.job.denoise.as_deref_mut() {
            Some(denoise) if !raw.is_pre_demosaiced_raster() => {
                ensure!(report(PhotoWork::AiDenoising), "Merge cancelled");
                denoise(&raw).with_context(|| format!("AI denoise {}", path.display()))?;
                true
            }
            _ => false,
        };
        let rgb = render_camera_rgb(
            self.job.device,
            self.job.queue,
            &raw,
            SourceNoise {
                ai_denoised: denoised,
                denoise: self.job.options.denoise,
            },
            self.job.program_prewarm.clone(),
            |development| report(PhotoWork::Developing(development)),
        )?;
        Ok(DevelopedSource {
            rgb,
            peak,
            lens_geometry,
            focal_length_mm,
            settings,
            noise,
        })
    }
}

/// Applies `color_transform` (camera RGB → working Rec.2020) and preserves negative
/// out-of-gamut values and values above 1.
fn camera_to_working_rec2020(rgb: &mut [f32], color_transform: [[f32; 3]; 3]) {
    rgb.par_chunks_exact_mut(3).for_each(|p| {
        let source = [p[0], p[1], p[2]];
        for row in 0..3 {
            p[row] = (0..3).map(|c| color_transform[row][c] * source[c]).sum();
        }
    });
}

/// How far developing a photo has got.
#[derive(Clone, Copy, Debug)]
pub enum Development {
    /// Percent of the image developed.
    Developed(f32),
    /// A tile has been waiting this long for the GPU, long enough to say so.
    WaitingForGpu(Duration),
}

/// How [`render_camera_rgb`] reduces a source's noise.
#[derive(Clone, Copy, Debug)]
pub(super) struct SourceNoise {
    /// Develop the AI-denoised image installed on the source instead of its mosaic.
    pub(super) ai_denoised: bool,
    /// Apply the profiled noise reduction ([`MergeOptions::denoise`]).
    pub(super) denoise: bool,
}

/// Develops `raw` to camera RGB without white balance. Clipped highlights get the
/// default reconstruction, which only replaces saturated photosites: a merge weighs
/// those pixels out wherever another frame measured them, and keeps the reconstruction
/// where none did, as a single RAW would show it. Noise is reduced as `noise` asks.
pub(super) fn render_camera_rgb(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    raw: &Arc<LoadedRaw>,
    noise: SourceNoise,
    program_prewarm: Option<Arc<GpuProgramPrewarm>>,
    mut progress: impl FnMut(Development) -> bool,
) -> Result<Vec<f32>> {
    let mut exposure = ExposureParams {
        frequency_chroma: 0.0,
        sharpen_amount: 0.0,
        ai_denoise_enabled: noise.ai_denoised,
        ..ExposureParams::default()
    };
    // `raw` carries the merge's shared white balance by now, which the amounts
    // weigh its noise with, as the develop does.
    if noise.denoise {
        raw.apply_adaptive_detail_defaults(&mut exposure);
    }
    let mut rgb = vec![0.0f32; raw.width as usize * raw.height as usize * 3];
    let wb = remove_scene_white_balance(raw, &exposure);
    // Small GPU tiles keep merge independent of the device's full-image texture limit.
    const TILE: u32 = 1024;
    for y in (0..raw.height).step_by(TILE as usize) {
        for x in (0..raw.width).step_by(TILE as usize) {
            let percent = 100.0
                * (y as f32 * raw.width as f32 + x as f32 * TILE.min(raw.height - y) as f32)
                / (raw.width as f32 * raw.height as f32);
            ensure!(progress(Development::Developed(percent)), "Merge cancelled");
            // The tile waits for the GPU until the merge is cancelled; the
            // callback answers that whenever it is called.
            let mut watch_gpu = |waited: Duration| {
                progress(if waited >= SLOW_GPU_WAIT {
                    Development::WaitingForGpu(waited)
                } else {
                    Development::Developed(percent)
                })
            };
            let crop = NativeRect {
                x,
                y,
                width: TILE.min(raw.width - x),
                height: TILE.min(raw.height - y),
            };
            let tile = render_remove_scene_crop(
                DevelopedCropJob {
                    device: device.clone(),
                    queue: queue.clone(),
                    raw: Arc::clone(raw),
                    exposure,
                    remove: RemoveEditState::default(),
                    crop,
                    program_prewarm: program_prewarm.clone(),
                },
                GpuWait::Watched(&mut watch_gpu),
            )?;
            for row in 0..crop.height as usize {
                let dest = ((y as usize + row) * raw.width as usize + x as usize) * 3;
                let start = row * crop.width as usize * 3;
                for (out, pixel) in rgb[dest..dest + crop.width as usize * 3]
                    .chunks_exact_mut(3)
                    .zip(tile[start..start + crop.width as usize * 3].chunks_exact(3))
                {
                    for c in 0..3 {
                        out[c] = pixel[c] / wb[c];
                    }
                }
            }
        }
    }
    Ok(rgb)
}

/// Per pixel, the brightest normalized sensor sample (saturation = 1) within the demosaic
/// footprint, so a pixel interpolated from a saturated photosite reads as saturated even
/// where demosaicing smoothed its value below the white level.
///
/// A linear DNG was demosaiced by the camera, so its photosites are gone: each pixel's
/// brightest channel stands in for them (its channels are normalized to the file's white
/// level), and the footprint covers the smoothing a camera's demosaic leaves. A rendered
/// photo is read the same way against its display white. A scene-referred TIFF holds
/// radiance without a clipping level, so none of its pixels counts as clipped.
pub(super) fn sensor_footprint_peak(raw: &LoadedRaw) -> Vec<f32> {
    /// Pixels of a linear DNG within which the camera's demosaic spread a clipped
    /// photosite, as for a Bayer mosaic.
    const LINEAR_DNG_RADIUS: usize = 3;
    /// Pixels of a rendered photo within which its encoder smeared a clipped pixel:
    /// chroma subsampling's 2×2 blocks.
    const RENDERED_RADIUS: usize = 1;
    let width = raw.width as usize;
    let height = raw.height as usize;
    let brightest_channel = |rgb: &[f32]| -> Vec<f32> {
        rgb.par_chunks_exact(3)
            .map(|pixel| pixel[0].max(pixel[1]).max(pixel[2]))
            .collect()
    };
    let (sensor, radius): (Vec<f32>, usize) =
        match (MergeSourceKind::of(raw), raw.scene_linear_raster()) {
            (MergeSourceKind::SceneRaster, _) => return vec![0.0; width * height],
            (MergeSourceKind::Rendered, Some(rgb)) => (brightest_channel(rgb), RENDERED_RADIUS),
            (MergeSourceKind::Raw, Some(rgb)) if raw.is_camera_linear_raster() => {
                (brightest_channel(rgb), LINEAR_DNG_RADIUS)
            }
            _ => (
                raw.raw_pixels
                    .par_iter()
                    .enumerate()
                    .map(|(i, value)| {
                        let c = usize::from(raw.color_indices[i].min(3));
                        let black = raw.black_levels_per_pixel[i];
                        let range = (raw.white_levels[c] - black).max(1.0);
                        // A conservative metadata white can be below sensor saturation.
                        (f32::from(*value) - black) / (range * raw.sensor_saturation.level())
                    })
                    .collect(),
                match raw.cfa_kind {
                    CfaKind::Bayer => 3,
                    CfaKind::XTrans => 6,
                    // Every pixel is its own photosite.
                    CfaKind::Monochrome => 0,
                },
            ),
        };
    let horizontal: Vec<f32> = (0..sensor.len())
        .into_par_iter()
        .map(|i| {
            let x = i % width;
            let row = i - x;
            sensor[row + x.saturating_sub(radius)..=row + (x + radius).min(width - 1)]
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max)
        })
        .collect();
    (0..sensor.len())
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % width, i / width);
            (y.saturating_sub(radius)..=(y + radius).min(height - 1))
                .map(|sy| horizontal[sy * width + x])
                .fold(f32::NEG_INFINITY, f32::max)
        })
        .collect()
}
