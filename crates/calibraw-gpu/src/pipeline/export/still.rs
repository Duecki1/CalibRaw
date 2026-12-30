//! Rendering a photo at export quality into memory, for a caller that uses the
//! pixels itself, such as the frames of an edit replay.

use super::*;
use calibraw_core::pipeline::RawThumbnail;

/// Name prefix of a still's staged intermediates.
const STILL_STAGING_NAME: &str = "calibraw-still";

/// The photo and edit of a still, and what renders it.
pub struct StillExportJob<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub raw: &'a LoadedRaw,
    pub geometry: GeometryTransform,
    pub exposure: &'a ExposureParams,
    pub masks: &'a MaskStack,
    pub remove: &'a RemoveEditState,
    /// The edit's LUT, applied after tone mapping.
    pub look: Option<&'a ResolvedLook>,
    /// Optional spatial mixed-light white-balance map.
    pub local_white_balance: Option<&'a Arc<calibraw_core::pipeline::LocalWhiteBalanceMap>>,
    /// The still's long edge in pixels, which a smaller photo is enlarged to.
    pub long_edge: u32,
    /// Where intermediates larger than the memory allowance are staged.
    pub staging_dir: &'a Path,
    pub cancellation: &'a AtomicBool,
    pub program_prewarm: Option<&'a GpuProgramPrewarm>,
}

/// Renders `job` as an 8-bit sRGB file export of that size does, without the
/// file. Blocks; `progress` is called on this thread with the final tiles
/// finished and their count. Fails once the job's cancellation is set.
pub fn render_export_still(
    job: &StillExportJob<'_>,
    mut progress: impl FnMut(usize, usize),
) -> Result<RawThumbnail> {
    let (events, received) = mpsc::channel();
    let still = std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("calibraw-still-export".to_owned())
            // The sender drops with the worker, which ends the loop below.
            .spawn_scoped(scope, move || render_still(job, &events))
            .context("start the still export worker")?;
        for event in received {
            if let ExportEvent::Progress {
                completed_tiles,
                total_tiles,
            } = event
            {
                progress(completed_tiles, total_tiles);
            }
        }
        worker
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the still export worker panicked")))
    })?;
    // Programs the render compiled reach the next launch too.
    if let Some(prewarm) = job.program_prewarm {
        if let Err(error) = prewarm.persist_pipeline_cache() {
            log::warn!("could not save the GPU pipeline cache: {error:#}");
        }
    }
    Ok(still)
}

fn render_still(
    job: &StillExportJob<'_>,
    events: &mpsc::Sender<ExportEvent>,
) -> Result<RawThumbnail> {
    ensure_export_not_cancelled(job.cancellation)?;
    let settings = ExportSettings {
        resize_mode: ExportResizeMode::LongEdge,
        edge_or_dimension: job.long_edge,
        allow_upscale: true,
        ..ExportSettings::default()
    };
    let geometry = job.geometry.sanitized();
    let (width, height) = {
        let (width, height) = geometry.crop_pixel_dimensions(job.raw.width, job.raw.height);
        settings.output_dimensions(width, height)
    };
    let color = resolve_export_color(
        ExportBitDepth::Eight,
        OutputColorSpace::Srgb,
        job.raw.uses_display_tones(job.exposure),
    )?;
    let row_format = ExportRowFormat::Rgba8;
    let still_bytes = width as usize * height as usize * row_format.bytes_per_pixel();
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(still_bytes)
        .context("reserve the still")?;
    let memory = IntermediateMemory::for_this_device();
    render_export_output(
        ExportContext {
            device: job.device,
            queue: job.queue,
            events,
            cancellation: job.cancellation,
            program_prewarm: job.program_prewarm,
            memory: &memory,
        },
        ExportRequest {
            raw: job.raw,
            exposure: job.exposure,
            masks: job.masks,
            remove: job.remove,
            look: job.look,
            local_white_balance: job.local_white_balance,
            outputs: &[ExportOutput {
                // No file is written; only the staging fields are read.
                path: job.staging_dir,
                descriptor: None,
                staging_dir: job.staging_dir,
                staging_name: STILL_STAGING_NAME,
            }],
            tile_spec: resolved_export_tile_spec(
                TileSpec::default(),
                job.exposure,
                job.masks,
                job.raw,
            )?,
            window: OutputWindow::whole(width, height),
            keep_metadata: false,
            metadata: &ExportMetadata::default(),
            xmp_packet: None,
            geometry,
            bit_depth: ExportBitDepth::Eight,
            color: &color,
            watermark: None,
            frame: None,
        },
        &mut rgba,
        row_format,
    )?;
    ensure_export_not_cancelled(job.cancellation)?;
    anyhow::ensure!(
        rgba.len() == still_bytes,
        "the still's length does not match its dimensions"
    );
    Ok(RawThumbnail {
        width,
        height,
        rgba,
    })
}
