//! Export settings, limits, metadata, targets and progress events.

use super::*;
use calibraw_core::pipeline::PreservedExifField;
use calibraw_core::sidecar::PhotoReview;

impl ExportFormat {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Tiff => "TIFF",
            Self::JpegXl => "JPEG XL",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Tiff => "tif",
            Self::JpegXl => "jxl",
        }
    }

    pub const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Png => &["png"],
            Self::Jpeg => &["jpg", "jpeg"],
            Self::Tiff => &["tif", "tiff"],
            Self::JpegXl => &["jxl"],
        }
    }

    pub fn matches_extension(self, extension: &str) -> bool {
        self.extensions()
            .iter()
            .any(|candidate| extension.eq_ignore_ascii_case(candidate))
    }

    /// Whether an integer export in this format can be written in `space`.
    /// JPEG XL is written as sRGB only: its encoder cannot signal another
    /// colour encoding or embed an ICC profile.
    pub const fn supports_color_space(self, space: OutputColorSpace) -> bool {
        match self {
            Self::Png | Self::Jpeg | Self::Tiff => true,
            Self::JpegXl => matches!(space, OutputColorSpace::Srgb),
        }
    }

    /// The colour space an integer export with `settings` is written in:
    /// `settings.color_space` where this format supports it, else sRGB.
    pub const fn output_color_space(self, settings: &ExportSettings) -> OutputColorSpace {
        if self.supports_color_space(settings.color_space) {
            settings.color_space
        } else {
            OutputColorSpace::Srgb
        }
    }

    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Tiff => "image/tiff",
            Self::JpegXl => "image/jxl",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExportBitDepth {
    Eight,
    #[default]
    Sixteen,
    Float32Linear,
}

impl ExportBitDepth {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Eight => "8-bit integer",
            Self::Sixteen => "16-bit integer",
            Self::Float32Linear => "32-bit float / linear master",
        }
    }

    pub const fn is_float(self) -> bool {
        matches!(self, Self::Float32Linear)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExportResizeMode {
    #[default]
    Original,
    LongEdge,
    ShortEdge,
    Width,
    Height,
    Percentage,
}

impl ExportResizeMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::LongEdge => "Long Edge",
            Self::ShortEdge => "Short Edge",
            Self::Width => "Width",
            Self::Height => "Height",
            Self::Percentage => "Percentage",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExportSettings {
    pub resize_mode: ExportResizeMode,
    pub edge_or_dimension: u32,
    pub percentage: f32,
    pub allow_upscale: bool,
    pub keep_metadata: bool,
    /// Embed the photo's rating and flag ([`ExportMetadata::review`]) as XMP;
    /// only with `keep_metadata`.
    pub include_rating: bool,
    pub jpeg_quality: u8,
    pub bit_depth: ExportBitDepth,
    /// The colour space of 8- and 16-bit output; a 32-bit float master is
    /// always display-linear Rec.2020.
    pub color_space: OutputColorSpace,
    /// Drawn over the output; `None` exports the photo alone.
    pub watermark: Option<ExportWatermark>,
    /// Drawn around the photo, which the file grows to hold; `None` exports the photo alone.
    /// A carousel's slides have none.
    pub frame: Option<ExportFrame>,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            resize_mode: ExportResizeMode::Original,
            edge_or_dimension: 3000,
            percentage: 100.0,
            allow_upscale: false,
            keep_metadata: true,
            include_rating: false,
            jpeg_quality: 90,
            bit_depth: ExportBitDepth::Sixteen,
            color_space: OutputColorSpace::Srgb,
            watermark: None,
            frame: None,
        }
    }
}

pub const MAX_EXPORT_EDGE: u32 = 32_768;
/// Every image that opens can be exported at its original size. Output is
/// streamed in bands, so the limit bounds file size, not memory.
pub const MAX_EXPORT_PIXELS: u64 = crate::pipeline::raw_loader::MAX_RAW_PIXELS;
#[cfg(target_os = "android")]
pub(super) const MAX_EXPORT_BAND_BYTES: u64 = 64 * 1024 * 1024;
#[cfg(not(target_os = "android"))]
pub(super) const MAX_EXPORT_BAND_BYTES: u64 = 192 * 1024 * 1024;
impl ExportSettings {
    pub fn output_dimensions(&self, source_width: u32, source_height: u32) -> (u32, u32) {
        let source_width = source_width.max(1);
        let source_height = source_height.max(1);
        if self.resize_mode == ExportResizeMode::Original {
            return (source_width, source_height);
        }

        let width = source_width as f64;
        let height = source_height as f64;
        let requested = self.edge_or_dimension.max(1) as f64;
        let mut scale = match self.resize_mode {
            ExportResizeMode::Original => 1.0,
            ExportResizeMode::LongEdge => requested / width.max(height),
            ExportResizeMode::ShortEdge => requested / width.min(height),
            ExportResizeMode::Width => requested / width,
            ExportResizeMode::Height => requested / height,
            ExportResizeMode::Percentage => f64::from(self.percentage.clamp(1.0, 400.0)) / 100.0,
        };
        if !self.allow_upscale {
            scale = scale.min(1.0);
        }
        scale = scale.max(1.0 / width.max(height));

        let output_width = (width * scale).round().clamp(1.0, u32::MAX as f64) as u32;
        let output_height = (height * scale).round().clamp(1.0, u32::MAX as f64) as u32;
        (output_width, output_height)
    }
}

pub(super) fn validate_export_dimensions(width: u32, height: u32) -> Result<()> {
    anyhow::ensure!(
        width > 0 && height > 0,
        "export dimensions must be non-zero"
    );
    anyhow::ensure!(
        width <= MAX_EXPORT_EDGE && height <= MAX_EXPORT_EDGE,
        "export dimensions {width}x{height} exceed the {MAX_EXPORT_EDGE}-pixel edge limit"
    );
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .context("export pixel count overflow")?;
    anyhow::ensure!(
        pixels <= MAX_EXPORT_PIXELS,
        "export dimensions {width}x{height} contain {pixels} pixels; the limit is {MAX_EXPORT_PIXELS}"
    );
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub struct ExportMetadata {
    pub exif_dates: Vec<(u16, String)>,
    pub source_file_name: Option<String>,
    pub camera_make: String,
    pub camera_model: String,
    pub lens_make: String,
    pub lens_model: String,
    pub focal_length: f32,
    pub aperture: f32,
    pub focus_distance: f32,
    pub iso_speed: f32,
    pub shutter_seconds: f32,
    /// The EXIF flash state, which a decoder may know when the source's EXIF
    /// cannot be read.
    pub flash: Option<u16>,
    pub description: String,
    pub artist: String,
    pub source_width: u32,
    pub source_height: u32,
    /// Source EXIF fields CalibRaw does not interpret, written back unchanged.
    pub preserved_exif: Vec<PreservedExifField>,
    /// The photo's rating and flag, embedded with
    /// [`ExportSettings::include_rating`].
    pub review: PhotoReview,
}

impl ExportMetadata {
    pub fn from_raw(raw: &LoadedRaw, source_file_name: Option<String>) -> Self {
        Self {
            exif_dates: raw.capture_metadata.exif_dates.clone(),
            source_file_name,
            camera_make: raw.camera_make.clone(),
            camera_model: raw.camera_model.clone(),
            lens_make: raw.lens_make.clone(),
            lens_model: raw.lens_model.clone(),
            focal_length: raw.focal_length,
            aperture: raw.aperture,
            focus_distance: raw.focus_distance,
            iso_speed: raw.capture_metadata.iso_speed,
            shutter_seconds: raw.capture_metadata.shutter_seconds,
            flash: raw.capture_metadata.flash,
            description: raw.capture_metadata.description.clone(),
            artist: raw.capture_metadata.artist.clone(),
            source_width: raw.width,
            source_height: raw.height,
            preserved_exif: raw.capture_metadata.preserved_exif.clone(),
            review: PhotoReview::default(),
        }
    }
}

#[derive(Debug)]
pub enum ExportEvent {
    /// Where the photo's tiles lie. Sent once, before the first step or tile.
    TileLayout(ExportTileLayout),
    /// `completed_tiles` of the final tiles are done: the first ones of
    /// [`ExportTileLayout::final_tiles`].
    Progress {
        completed_tiles: usize,
        total_tiles: usize,
    },
    /// A step before or after the final tiles began or advanced. Each step is
    /// sent first with nothing completed, before its first unit.
    Step(ExportStepProgress),
    /// The next tile has been waiting for the GPU for `waited`, at least
    /// `SLOW_GPU_WAIT`. Sent once a second until the tile arrives.
    WaitingForGpu { waited: Duration },
    /// The finished file, or a carousel's first slide.
    Finished(Result<PathBuf, String>),
}

/// The tiles of an export. Every pass renders them in this order, so a count
/// of completed tiles also tells which ones they are: the prepasses count
/// `tiles`, the final pass [`Self::final_tiles`].
#[derive(Clone, Debug)]
pub struct ExportTileLayout {
    /// Width and height of the source, in pixels.
    pub source_size: [u32; 2],
    /// How the source is placed in the exported photo.
    pub geometry: GeometryTransform,
    /// The core of every tile, in source pixels.
    pub tiles: Vec<NativeRect>,
    /// The part of the source the export reads, in source pixels.
    pub region: NativeRect,
}

impl ExportTileLayout {
    /// The tiles the final pass renders: those that meet the region.
    pub fn final_tiles(&self) -> impl Iterator<Item = NativeRect> + '_ {
        self.tiles
            .iter()
            .copied()
            .filter(|tile| self.is_final(*tile))
    }

    /// Whether the final pass renders `tile`.
    pub fn is_final(&self, tile: NativeRect) -> bool {
        tile.intersect(self.region).is_some()
    }
}

/// A step of a tiled export other than rendering its final tiles
/// ([`ExportEvent::Progress`]). The prepasses run in this order, each only when
/// the edit reads it, and cover the whole photo even when the export is cropped;
/// finalizing follows the last final tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportStep {
    /// The whole photo's tone statistics, which develops the RAW of every tile.
    ToneAnalysis,
    /// Lens Blur's full-image map.
    LensBlurMap,
    /// The Glow's full-image map.
    GlowMap,
    /// Geometry, final sharpening and encoding, after the last final tile.
    Finalizing,
}

/// How far an [`ExportStep`] is: `completed` of `total` units, which are tiles
/// for the prepasses and output rows for [`ExportStep::Finalizing`]. A `total`
/// of 0 means the step cannot be measured, as when finalizing only encodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportStepProgress {
    pub step: ExportStep,
    pub completed: usize,
    pub total: usize,
}

/// The steps a tiled export runs, in order: the prepasses its edit reads
/// ([`ExportStep`]), rendering the final tiles ([`ExportEvent::Progress`]),
/// then [`ExportStep::Finalizing`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportPlan {
    tone_analysis: bool,
    lens_blur_map: bool,
    glow_map: bool,
}

impl ExportPlan {
    /// The steps of exporting `raw` with `exposure` and `masks`. The export
    /// decides its prepasses from the parameters of its first tile, which
    /// depend on the edit and the photo's size, not on the tile, so they
    /// match these. An export probe (`export-probe` in the diagnostics
    /// directory) also runs the tone analysis, which this does not count.
    pub fn for_edit(raw: &LoadedRaw, exposure: &ExposureParams, masks: &MaskStack) -> Self {
        let params = GpuParams::new(exposure, masks, raw);
        let (lens_blur_map, glow_map) = params.export_map_prepasses();
        Self {
            tone_analysis: params.needs_export_tone_prepass(),
            lens_blur_map,
            glow_map,
        }
    }

    /// Every step: the prepasses, rendering the tiles and finalizing.
    pub fn step_count(self) -> usize {
        self.steps_before_tiles() + 2
    }

    /// The steps that finish before the final tiles render: the prepasses.
    pub fn steps_before_tiles(self) -> usize {
        usize::from(self.tone_analysis)
            + usize::from(self.lens_blur_map)
            + usize::from(self.glow_map)
    }

    /// The steps that finish before `step` begins.
    pub fn steps_before(self, step: ExportStep) -> usize {
        match step {
            ExportStep::ToneAnalysis => 0,
            ExportStep::LensBlurMap => usize::from(self.tone_analysis),
            ExportStep::GlowMap => {
                usize::from(self.tone_analysis) + usize::from(self.lens_blur_map)
            }
            ExportStep::Finalizing => self.steps_before_tiles() + 1,
        }
    }
}

/// What an export writes.
#[derive(Clone, Debug)]
pub enum ExportFiles {
    /// The whole output, in one file.
    Single(ExportTarget),
    /// The stencil of `carousel`, one file per slide, left to right. All of them are moved into
    /// place only once every slide is complete.
    Carousel {
        carousel: Carousel,
        slides: Vec<ExportTarget>,
    },
}

/// Where an export is written.
#[derive(Clone, Debug)]
pub enum ExportTarget {
    /// A file path. The export is written to a temporary file in the same
    /// directory and renamed into place on success, so a failed or cancelled
    /// export never leaves a partial file at the path.
    File(PathBuf),
    /// A new file in `directory` named `{stem}.{extension}`, or the first free
    /// `{stem}-2.{extension}`, `{stem}-3.{extension}`, … at the moment the
    /// finished export is moved into place. Unlike [`Self::File`] an existing
    /// file is never replaced, so it suits names nobody confirmed, such as
    /// those of a batch export.
    NewFile {
        directory: PathBuf,
        stem: String,
        extension: String,
    },
    /// An open writable file granted by the platform. `path` only identifies
    /// the pending export; reopening it can lose the descriptor's permission.
    /// The UI shares the file with the worker until publication or cancellation.
    /// Only the worker writes/seeks it; duplicates share its cursor.
    Descriptor {
        path: PathBuf,
        file: Arc<fs::File>,
        staging_dir: PathBuf,
    },
}

impl ExportFormat {
    pub(super) fn worker_name(self) -> &'static str {
        match self {
            Self::Png => "calibraw-tiled-export",
            Self::Jpeg => "calibraw-tiled-jpeg-export",
            Self::Tiff => "calibraw-tiled-tiff-export",
            Self::JpegXl => "calibraw-tiled-jxl-export",
        }
    }

    pub(super) fn worker_spawn_error(self) -> &'static str {
        match self {
            Self::Png => "could not start export worker",
            Self::Jpeg => "could not start JPEG export worker",
            Self::Tiff => "could not start TIFF export worker",
            Self::JpegXl => "could not start JPEG XL export worker",
        }
    }
}
