//! Panorama merge of RAW frames into a floating-point master, or of rendered photos into a
//! 16-bit one ([`MergeSourceKind::master_samples`]).
//!
//! Each frame is developed like every merge source ([`SourceDeveloper`]), handed to the
//! stitcher ([`PanoramaBuilder`]) and staged for compositing: in memory while the
//! frames fit half of the device's intermediate allowance, otherwise in a file beside the
//! output, mapped back. The panorama is then composited strip by strip straight into the
//! TIFF, so it never has to fit in memory whole.

use super::export::{intermediate_allowance, write_master_tiff_header};
use super::merge_progress::{MergeStep, PhotoWork};
use super::raw_merge::{
    ensure_distinct_sources, MergeCamera, MergeJob, MergeSourceKind, OpenPhotos, RasterSources,
    SourceDeveloper,
};
use anyhow::{ensure, Context, Result};
use calibraw_core::pipeline::hdr::exposure_scale;
use calibraw_core::pipeline::panorama::{
    FrameStore, PanoramaBuilder, PanoramaFrame, PanoramaLayout, PixelRect, ProjectionChoice,
};
use calibraw_core::pipeline::{
    load_focal_length_35mm, load_raw_display_metadata, PerspectiveCorrection,
};
use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// What a panorama merge chooses beyond the develop options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanoramaOptions {
    pub projection: ProjectionChoice,
}

/// Working memory compositing keeps at least, where the device's allowance is smaller
/// or unknown.
const MIN_COMPOSITE_MEMORY: u64 = 256 * 1024 * 1024;

/// A solved panorama with its staged frames, written by [`Self::write_tiff`].
pub struct PanoramaMaster {
    layout: PanoramaLayout,
    frames: StagedFrames,
    camera: MergeCamera,
    composite_memory: u64,
}

impl PanoramaMaster {
    pub fn width(&self) -> u32 {
        self.layout.width()
    }

    pub fn height(&self) -> u32 {
        self.layout.height()
    }

    /// Whether a lens profile corrected the frames: false when lens correction was off
    /// or no profile matched the reference frame.
    pub fn lens_corrected(&self) -> bool {
        self.camera.lens_corrected()
    }

    /// Whether the panorama was reduced below the frames' resolution to stay within the
    /// size CalibRaw opens.
    pub fn reduced(&self) -> bool {
        self.layout.reduced()
    }

    /// Composites the panorama into a linear Rec.2020 TIFF, tagged and sampled like the
    /// other merges' masters ([`MergeSourceKind::master_samples`]), with the reference
    /// frame's capture metadata. The callback reports progress and returns false to
    /// cancel between parts.
    pub fn write_tiff(
        &self,
        writer: impl Write,
        mut progress: impl FnMut(MergeStep) -> bool,
    ) -> Result<()> {
        let mut writer = BufWriter::new(writer);
        let samples = self.camera.sources().master_samples();
        let size = (self.width(), self.height());
        write_master_tiff_header(&mut writer, size, samples, self.camera.metadata())?;
        let mut converted: Vec<f32> = Vec::new();
        self.layout.composite(
            &self.frames,
            self.composite_memory,
            |rows| {
                converted.clear();
                converted.extend_from_slice(rows);
                self.camera.to_working_rec2020(&mut converted);
                writer.write_all(&samples.encode(&converted))?;
                Ok(())
            },
            |part, parts| progress(MergeStep::Blending { part, parts }),
        )?;
        writer.flush()?;
        Ok(())
    }
}

/// Develops, registers and lays out the photos of `job`. Frames are taken in the order
/// given; the middle one is the reference whose white balance and colour every frame
/// shares. `staging_dir`, or the folder of the reference's file, takes the frames that do
/// not fit in memory. The callback reports progress and returns false to cancel between
/// frames and tiles.
pub fn merge_panorama(
    job: MergeJob,
    panorama: PanoramaOptions,
    staging_dir: Option<&Path>,
    mut progress: impl FnMut(MergeStep) -> bool,
) -> Result<PanoramaMaster> {
    ensure_distinct_sources(job.photos)?;
    let photos = OpenPhotos::open(job.photos, &mut progress)?;
    let mut ordered: Vec<&Path> = photos.paths().collect();
    // The reference is developed first; the rest keep their order.
    let reference = ordered.remove(ordered.len() / 2);
    ordered.insert(0, reference);
    let staging_dir = match staging_dir {
        Some(folder) => folder,
        None => reference.parent().context("Photo has no folder")?,
    };
    let allowance = intermediate_allowance();
    let mut frames = StagedFrames::new(staging_dir, allowance / 2);
    let mut builder = PanoramaBuilder::new();
    let mut developer = SourceDeveloper::new(job, RasterSources::Accept);
    let count = ordered.len();
    let mut exposures: Option<Vec<f32>> = None;
    for (index, path) in ordered.iter().enumerate() {
        let mut report = |work| {
            progress(MergeStep::Photo {
                number: index + 1,
                count,
                work,
            })
        };
        ensure!(report(PhotoWork::Reading), "Merge cancelled");
        let developed = developer.develop(path, &mut report)?;
        let camera = developer.camera().context("Nothing to merge")?;
        // A raster's brightness is what its camera or editor made of the exposure, so
        // only RAW frames are balanced by their metadata.
        let exposure = exposures.get_or_insert_with(|| match camera.sources() {
            MergeSourceKind::Raw => relative_exposures(&ordered),
            MergeSourceKind::SceneRaster | MergeSourceKind::Rendered => vec![1.0; count],
        })[index];
        ensure!(report(PhotoWork::FindingFeatures), "Merge cancelled");
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        builder.add(PanoramaFrame {
            label: &label,
            width: camera.width,
            height: camera.height,
            rgb: &developed.rgb,
            peak: &developed.peak,
            lens: developed.lens_geometry.clone(),
            exposure,
            // The camera's own 35 mm equivalent where it reports one (phones do),
            // otherwise the focal length scaled by the crop factor Lensfun knows.
            focal_length_35mm: load_focal_length_35mm(path).or_else(|| {
                PerspectiveCorrection::known_focal_length_35mm(
                    developed.focal_length_mm,
                    camera.crop_factor(),
                )
            }),
        })?;
        frames.push(developed.rgb, camera.width as usize)?;
    }
    ensure!(progress(MergeStep::AligningPhotos), "Merge cancelled");
    let layout = builder.solve(panorama.projection, || progress(MergeStep::AligningPhotos))?;
    let camera = developer.into_camera().context("Nothing to merge")?;
    Ok(PanoramaMaster {
        layout,
        frames,
        camera,
        composite_memory: (allowance / 2).max(MIN_COMPOSITE_MEMORY),
    })
}

/// Each frame's exposure relative to the first, from its shutter speed, aperture and
/// ISO; every frame counts as equally exposed when any of them lacks that metadata.
fn relative_exposures(paths: &[&Path]) -> Vec<f32> {
    let scales: Option<Vec<f32>> = paths
        .iter()
        .map(|path| {
            let metadata = load_raw_display_metadata(path).ok()?;
            exposure_scale(
                metadata.shutter_seconds,
                metadata.iso_speed,
                metadata.aperture,
            )
            .ok()
        })
        .collect();
    match scales {
        Some(scales) => scales.iter().map(|s| s / scales[0]).collect(),
        None => {
            calibraw_core::diagnostics::record(
                "Panorama: exposure metadata missing; frames are balanced from their overlaps alone",
            );
            vec![1.0; paths.len()]
        }
    }
}

/// The developed frames, held until compositing reads them back.
struct StagedFrames {
    directory: PathBuf,
    /// Bytes of frames that may still be held in memory.
    memory_left: u64,
    frames: Vec<StagedFrame>,
}

struct StagedFrame {
    width: usize,
    pixels: Pixels,
}

enum Pixels {
    Memory(Vec<f32>),
    // Fields drop in order: the mapping before the file is removed.
    Mapped {
        map: memmap2::Mmap,
        _file: StagingFile,
    },
}

impl StagedFrames {
    fn new(directory: &Path, memory: u64) -> Self {
        Self {
            directory: calibraw_core::file_ops::staging_directory(directory),
            memory_left: memory,
            frames: Vec::new(),
        }
    }

    /// Keeps a frame of camera RGB, `width` pixels per row.
    fn push(&mut self, rgb: Vec<f32>, width: usize) -> Result<()> {
        let bytes = (rgb.len() * std::mem::size_of::<f32>()) as u64;
        let pixels = if bytes <= self.memory_left {
            self.memory_left -= bytes;
            Pixels::Memory(rgb)
        } else {
            let file = StagingFile::new(&self.directory)?;
            let mut writer = BufWriter::new(
                OpenOptions::new()
                    .write(true)
                    .read(true)
                    .create_new(true)
                    .open(&file.path)
                    .with_context(|| format!("create staged frame {}", file.path.display()))?,
            );
            writer.write_all(bytemuck::cast_slice(&rgb))?;
            let staged = writer
                .into_inner()
                .map_err(|error| error.into_error())
                .context("write staged frame")?;
            drop(rgb);
            // SAFETY: the staged file has a unique name, is completely written above and
            // is never written again; `Pixels::Mapped` drops the mapping before the
            // file is removed.
            let map = unsafe { memmap2::MmapOptions::new().map(&staged) }
                .with_context(|| format!("map staged frame {}", file.path.display()))?;
            Pixels::Mapped { map, _file: file }
        };
        self.frames.push(StagedFrame { width, pixels });
        Ok(())
    }
}

impl FrameStore for StagedFrames {
    fn read(&self, frame: usize, rect: PixelRect, out: &mut Vec<f32>) -> Result<()> {
        let staged = self.frames.get(frame).context("No such panorama frame")?;
        out.clear();
        out.reserve(rect.width as usize * rect.height as usize * 3);
        let row_values = rect.width as usize * 3;
        for y in rect.y as usize..(rect.y + rect.height) as usize {
            let start = (y * staged.width + rect.x as usize) * 3;
            match &staged.pixels {
                Pixels::Memory(rgb) => {
                    out.extend_from_slice(
                        rgb.get(start..start + row_values)
                            .context("Panorama frame read out of bounds")?,
                    );
                }
                Pixels::Mapped { map, .. } => {
                    let bytes = map
                        .get(start * 4..(start + row_values) * 4)
                        .context("Panorama frame read out of bounds")?;
                    // The mapping is page aligned, so rows of `f32` are aligned too.
                    out.extend(
                        bytes
                            .chunks_exact(4)
                            .map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]])),
                    );
                }
            }
        }
        Ok(())
    }
}

/// A uniquely named file in the staging directory, removed on drop.
struct StagingFile {
    path: PathBuf,
}

impl StagingFile {
    fn new(directory: &Path) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(directory)
            .with_context(|| format!("create staging directory {}", directory.display()))?;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Ok(Self {
            path: directory.join(format!(
                ".calibraw-panorama.{}.{nonce}.{}.part",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            )),
        })
    }
}

impl Drop for StagingFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
