use super::geometry::GeometryInverseMap;
use super::{
    build_region_proxy, export_mask_atlas_edge, extract_padded_tile, extract_padded_tile_into,
    mask_atlas_edge, mask_region_texture_extent, mask_source_region_uv, move_padded_tile,
    required_export_tile_halo, ExposureParams, GeometryTransform, GpuParams, GpuProgramPrewarm,
    GpuWait, LensGeometryMap, LoadedRaw, MaskStack, NativeRect, OutputColorSpace, OutputTransfer,
    OutputTransform, PipelineOptions, ProcessingQuality, ProcessingStage, ProxySpec,
    RawGpuPipeline, RawGpuProgramTemplate, RemoveEditState, RemoveSceneContext, TilePlan, TileSpec,
    ToneGuide, EXPORT_TILE_HALO, MAX_LOCAL_MASKS, MIN_EXPORT_TILE_HALO, SLOW_GPU_WAIT,
    TONE_GUIDE_CELL_SIZE,
};
use super::{
    export_mask_atlas_edge_limit, resample_geometry, ExportTileShape, FinishOverlay,
    FinishProtection, FinishedSamples, GeometryFootprint, GeometrySource, LinearRows,
    NonFiniteOutput, OutputFinish, OutputFinishSpec, ResampledBands, PREVIEWED_PROFILE_BYTES,
};
use anyhow::{Context, Result};
use calibraw_core::file_ops::{move_file_to_free_name, replace_file, sync_parent_directory};
use calibraw_core::luts::ResolvedLook;
use rayon::prelude::*;
use std::borrow::Cow;
use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod carousel;
mod crop;
mod destination;
mod diagnostics;
mod encoders;
mod frame;
mod geometry_output;
mod graphics_protection;
mod handoff;
mod intermediate;
mod mask_ahead;
mod masks;
mod ratio;
mod raw_stage_store;
mod resize;
mod tiff;
pub use carousel::*;
pub use crop::*;
use destination::*;
use encoders::*;
pub use frame::{ExportFrame, FrameColor, FramePlacement, FrameShape, FrameSides, OutputLayout};
use frame::{FrameWriter, PlacedFrame};
use geometry_output::*;
use graphics_protection::GraphicsProtection;
use handoff::*;
pub(super) use intermediate::intermediate_allowance;
use intermediate::*;
use mask_ahead::*;
pub use masks::{export_mask_pngs, MaskPngJob};
pub use ratio::OutputRatio;
use raw_stage_store::*;
use resize::*;
pub(super) use tiff::write_master_tiff_header;
use tiff::*;

mod rows;
mod settings;
mod still;
mod streaming;
mod watermark;
mod worker;
use rows::*;
pub use settings::*;
pub use still::*;
use streaming::*;
use watermark::PreparedWatermark;
pub use watermark::{
    ExportWatermark, WatermarkAnchor, WatermarkContent, WatermarkOpacity, WatermarkPlacement,
    WatermarkShape,
};
pub use worker::*;

const EXPORT_CPU_ROW_BATCH: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExportFormat {
    Png,
    #[default]
    Jpeg,
    Tiff,
    JpegXl,
}

/// `width` and `height` describe `pixels`; the pixels still cover the complete
/// native crop supplied to [`render_remove_scene_crop_resized`].
pub struct ResizedRemoveSceneCrop {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<f32>,
}

const STALE_EXPORT_PART_AGE: Duration = Duration::from_secs(24 * 60 * 60);
static NEXT_EXPORT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

pub struct TiledExportJob {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub raw: Arc<LoadedRaw>,
    pub geometry: GeometryTransform,
    pub exposure: ExposureParams,
    pub masks: MaskStack,
    pub remove: RemoveEditState,
    /// The edit's LUT, applied after tone mapping.
    pub look: Option<ResolvedLook>,
    pub files: ExportFiles,
    pub tile_spec: TileSpec,
    pub settings: ExportSettings,
    pub metadata: ExportMetadata,
    pub cancellation: Arc<AtomicBool>,
    pub program_prewarm: Option<Arc<GpuProgramPrewarm>>,
}

fn tone_grid_aligned_crop_tile(crop: NativeRect, halo: u32) -> Result<crate::pipeline::ExportTile> {
    let alignment = i64::from(TONE_GUIDE_CELL_SIZE.max(1));
    let align_down = |value: i64| value.div_euclid(alignment) * alignment;
    let align_up = |value: i64| -(-value).div_euclid(alignment) * alignment;

    let core_x = i64::from(crop.x);
    let core_y = i64::from(crop.y);
    let core_right = core_x
        .checked_add(i64::from(crop.width))
        .context("crop right edge overflow")?;
    let core_bottom = core_y
        .checked_add(i64::from(crop.height))
        .context("crop bottom edge overflow")?;
    let halo = i64::from(halo);
    let origin_x = align_down(core_x - halo);
    let origin_y = align_down(core_y - halo);
    let padded_right = align_up(core_right + halo);
    let padded_bottom = align_up(core_bottom + halo);

    Ok(crate::pipeline::ExportTile {
        core_x: crop.x,
        core_y: crop.y,
        core_width: crop.width,
        core_height: crop.height,
        local_core_x: u32::try_from(core_x - origin_x).context("crop x offset overflow")?,
        local_core_y: u32::try_from(core_y - origin_y).context("crop y offset overflow")?,
        padded_width: u32::try_from(padded_right - origin_x)
            .context("aligned crop width overflow")?,
        padded_height: u32::try_from(padded_bottom - origin_y)
            .context("aligned crop height overflow")?,
        global_origin_x: i32::try_from(origin_x).context("aligned crop x origin overflow")?,
        global_origin_y: i32::try_from(origin_y).context("aligned crop y origin overflow")?,
    })
}

#[derive(Clone, Copy)]
struct ExportContext<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    events: &'a mpsc::Sender<ExportEvent>,
    cancellation: &'a AtomicBool,
    program_prewarm: Option<&'a GpuProgramPrewarm>,
    /// The RAM the export may hold its intermediates in.
    memory: &'a IntermediateMemory,
}

#[derive(Clone, Copy)]
struct ExportRequest<'a> {
    raw: &'a LoadedRaw,
    exposure: &'a ExposureParams,
    masks: &'a MaskStack,
    remove: &'a RemoveEditState,
    look: Option<&'a ResolvedLook>,
    /// One file per slide, left to right; a normal export is one slide.
    outputs: &'a [ExportOutput<'a>],
    tile_spec: TileSpec,
    window: OutputWindow,
    keep_metadata: bool,
    metadata: &'a ExportMetadata,
    /// The XMP packet holding the rating, where the export embeds one.
    xmp_packet: Option<&'a str>,
    geometry: GeometryTransform,
    bit_depth: ExportBitDepth,
    color: &'a ResolvedExportColor,
    watermark: Option<&'a ExportWatermark>,
    /// The border around the photo; `window` is the photo alone. Never on a carousel.
    frame: Option<PlacedFrame>,
}

impl ExportRequest<'_> {
    /// Width of each output file, in pixels; every file is the window's height.
    fn slide_width(&self) -> u32 {
        self.window.width / u32::try_from(self.outputs.len().max(1)).unwrap_or(u32::MAX)
    }

    /// Width and height of each output file: a slide, or the frame around the photo.
    fn file_size(&self) -> (u32, u32) {
        match self.frame {
            Some(frame) => frame.layout.file_size(),
            None => (self.slide_width(), self.window.height),
        }
    }

    /// The output whose directory holds intermediates of the whole render.
    fn staging_output(&self) -> Result<ExportOutput<'_>> {
        self.outputs
            .first()
            .copied()
            .context("an export needs an output")
    }
}

mod color;
use color::{built_in_srgb_icc, linear_rec2020_icc, resolve_export_color, ResolvedExportColor};

mod metadata;
use metadata::{add_png_text_metadata, build_exif_payload};

#[cfg(test)]
mod tests;
