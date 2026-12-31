//! The export worker thread: spawning, diagnostics, tile planning and program reuse.

use super::*;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

pub fn spawn_tiled_export(
    format: ExportFormat,
    job: TiledExportJob,
) -> mpsc::Receiver<ExportEvent> {
    let (sender, receiver) = mpsc::channel();
    let worker_sender = sender.clone();
    let worker_name = format.worker_name();

    let spawn_result = std::thread::Builder::new()
        .name(worker_name.to_owned())
        .spawn(move || {
            let worker_started = Instant::now();
            record_export_worker_started(format, &job);
            // Unwind safety: a panic goes on below, so nothing uses the job again.
            let result = catch_unwind(AssertUnwindSafe(|| {
                run_export_worker(format, &job, &worker_sender)
            }))
            .unwrap_or_else(|panic| {
                // Without its end in the log, the next start takes the export
                // for one the app closed during.
                let panicked = Err(anyhow::anyhow!("the worker panicked"));
                record_export_worker_finished(format, worker_started, &panicked);
                resume_unwind(panic)
            });
            record_export_worker_finished(format, worker_started, &result);
            // Programs the export compiled reach the next launch too, whether
            // or not the app compiled them ahead.
            if let Some(prewarm) = &job.program_prewarm {
                if let Err(error) = prewarm.persist_pipeline_cache() {
                    log::warn!("could not save the GPU pipeline cache: {error:#}");
                }
            }
            // The job holds GPU objects (device, queue and the shared compiled
            // programs). Release them before reporting the end, so a receiver
            // that exits the process or drops the device after `Finished` never
            // races this thread's GPU teardown.
            drop(job);
            let _ = worker_sender.send(ExportEvent::Finished(
                result.map_err(|error| format!("{error:#}")),
            ));
        });

    if let Err(error) = spawn_result {
        let _ = sender.send(ExportEvent::Finished(Err(format!(
            "{}: {error}",
            format.worker_spawn_error()
        ))));
    }
    receiver
}

fn record_export_worker_started(format: ExportFormat, job: &TiledExportJob) {
    match format {
        ExportFormat::Png => calibraw_core::diagnostics::record(format!(
            "PNG export worker started: source={}x{} cfa={:?} requested_tile_core={} halo={} exposure={:.3} white_balance={:?} demosaic={:?} highlight={:?}",
            job.raw.width,
            job.raw.height,
            job.raw.cfa_kind,
            job.tile_spec.core_edge,
            job.tile_spec.halo,
            job.exposure.exposure,
            job.exposure.white_balance,
            job.exposure.demosaic_mode,
            job.exposure.highlight_method,
        )),
        ExportFormat::Jpeg => calibraw_core::diagnostics::record(format!(
            "JPEG export worker started: source={}x{} quality={} cfa={:?} requested_tile_core={} halo={}",
            job.raw.width,
            job.raw.height,
            job.settings.jpeg_quality,
            job.raw.cfa_kind,
            job.tile_spec.core_edge,
            job.tile_spec.halo,
        )),
        ExportFormat::Tiff | ExportFormat::JpegXl => {
            calibraw_core::diagnostics::record(format!(
                "{} export worker started: source={}x{} cfa={:?} requested_tile_core={} halo={}",
                format.label(),
                job.raw.width,
                job.raw.height,
                job.raw.cfa_kind,
                job.tile_spec.core_edge,
                job.tile_spec.halo,
            ));
        }
    }
}

fn record_export_worker_finished(format: ExportFormat, started: Instant, result: &Result<PathBuf>) {
    let format_name = match format {
        ExportFormat::Png => "PNG",
        ExportFormat::Jpeg => "JPEG",
        ExportFormat::Tiff | ExportFormat::JpegXl => format.label(),
    };
    match result {
        Ok(_) => calibraw_core::diagnostics::record(format!(
            "{format_name} export worker finished successfully in {:.3}s",
            started.elapsed().as_secs_f64()
        )),
        Err(error) => calibraw_core::diagnostics::record(format!(
            "{format_name} export worker failed after {:.3}s: {error:#}",
            started.elapsed().as_secs_f64()
        )),
    }
}

fn run_export_worker(
    format: ExportFormat,
    job: &TiledExportJob,
    events: &mpsc::Sender<ExportEvent>,
) -> Result<PathBuf> {
    let geometry = job.geometry.sanitized();
    let (targets, window, frame) = match &job.files {
        ExportFiles::Single(target) => {
            let (geometry_width, geometry_height) =
                geometry.crop_pixel_dimensions(job.raw.width, job.raw.height);
            let layout = job
                .settings
                .output_layout(geometry_width, geometry_height)?;
            let (width, height) = layout.photo_size();
            // A frame whose borders round to nothing writes the photo alone.
            let frame = job
                .settings
                .frame
                .filter(|_| layout.is_framed())
                .map(|frame| {
                    let (file_width, file_height) = layout.file_size();
                    let (left, top) = layout.photo_origin();
                    calibraw_core::diagnostics::record(format!(
                        "Export frame: file={file_width}x{file_height} photo={width}x{height} at ({left}, {top})"
                    ));
                    PlacedFrame {
                        layout,
                        color: frame.color(),
                    }
                });
            (
                std::slice::from_ref(target),
                OutputWindow::whole(width, height),
                frame,
            )
        }
        ExportFiles::Carousel { carousel, slides } => {
            anyhow::ensure!(
                slides.len() == usize::from(carousel.slides()),
                "a carousel needs one target per slide"
            );
            let layout = carousel.layout(geometry, job.raw.width, job.raw.height, &job.settings)?;
            (slides.as_slice(), layout.window(), None)
        }
    };
    let tile_spec = resolved_export_tile_spec(job.tile_spec, &job.exposure, &job.masks, &job.raw)?;

    let bit_depth = if format == ExportFormat::Jpeg {
        ExportBitDepth::Eight
    } else {
        job.settings.bit_depth
    };
    let color = resolve_export_color(
        bit_depth,
        format.output_color_space(&job.settings),
        job.raw.uses_display_tones(&job.exposure),
    )?;

    // The AI-edit mark does not follow Keep metadata: a switch that drops
    // it would leave the mark the AI Act asks for optional.
    let review =
        (job.settings.keep_metadata && job.settings.include_rating).then_some(job.metadata.review);
    let ai_edited = calibraw_core::pipeline::is_ai_edited(&job.remove, &job.raw, geometry);
    let xmp_packet = calibraw_core::sidecar::xmp_review::export_packet(review, ai_edited);
    let memory = IntermediateMemory::for_this_device();
    export_to_destinations(targets, &job.cancellation, |outputs| {
        let context = ExportContext {
            device: &job.device,
            queue: &job.queue,
            events,
            cancellation: &job.cancellation,
            program_prewarm: job.program_prewarm.as_deref(),
            memory: &memory,
        };
        let request = ExportRequest {
            raw: &job.raw,
            exposure: &job.exposure,
            masks: &job.masks,
            remove: &job.remove,
            look: job.look.as_ref(),
            local_white_balance: job.local_white_balance.as_ref(),
            outputs,
            tile_spec,
            window,
            keep_metadata: job.settings.keep_metadata,
            metadata: &job.metadata,
            xmp_packet: xmp_packet.as_deref(),
            geometry,
            bit_depth,
            color: &color,
            watermark: job.settings.watermark.as_ref(),
            frame,
        };
        match format {
            ExportFormat::Png => export_tiled_png(context, request),
            ExportFormat::Jpeg => export_tiled_jpeg(context, request, job.settings.jpeg_quality),
            ExportFormat::Tiff => export_tiled_tiff(context, request),
            ExportFormat::JpegXl => export_tiled_jxl(context, request),
        }
    })
}

pub(super) fn resolved_export_tile_spec(
    mut tile_spec: TileSpec,
    exposure: &ExposureParams,
    masks: &MaskStack,
    raw: &LoadedRaw,
) -> Result<TileSpec> {
    // The parameters decide these from the edit alone, so the whole photo's
    // stand for every tile's.
    let params = GpuParams::new(exposure, masks, raw);
    // The guide's support only where the export runs the guide.
    let required_halo = required_export_tile_halo(exposure, masks, params.export_tone_guide());
    tile_spec.halo = if tile_spec.halo == EXPORT_TILE_HALO {
        required_halo
    } else {
        tile_spec.halo.max(required_halo)
    };
    let default_core = TileSpec::default().core_edge;
    let device_sized = tile_spec.core_edge == default_core;
    if device_sized {
        tile_spec.core_edge = device_export_core_edge(tile_spec, exposure, masks, raw)?;
    }
    let mut tile_spec = bounded_tile_spec(tile_spec, raw.width)?;
    // A Lens Blur or Glow map sums each of its cells over the tile cores that
    // share it, so moving the cores' edges rounds those sums differently. Such
    // an edit keeps the default tiles, as it always has.
    if device_sized && (tile_spec.core_edge > default_core || !params.has_export_map_prepass()) {
        let largest = tile_spec.core_edge;
        tile_spec.core_edge = covering_core_edge(largest, raw.width, raw.height);
        calibraw_core::diagnostics::record(format!(
            "Export tile core {} px covers the photo in as many tiles as {largest} px (halo {})",
            tile_spec.core_edge, tile_spec.halo
        ));
    }
    Ok(tile_spec)
}

/// The smallest core, aligned to the tone-guide grid, that covers a `width` ×
/// `height` photo in as many square tiles as a `largest` px core does. The
/// last tiles of `largest` overhang the photo, and every pass runs over the
/// whole padded tile, so the smaller core dispatches less. `largest` is a
/// valid core (`bounded_tile_spec`), which the result never exceeds.
fn covering_core_edge(largest: u32, width: u32, height: u32) -> u32 {
    let columns = width.div_ceil(largest).max(1);
    let rows = height.div_ceil(largest).max(1);
    width
        .div_ceil(columns)
        .max(height.div_ceil(rows))
        .next_multiple_of(TONE_GUIDE_CELL_SIZE)
        .clamp(64, largest)
}

/// The largest core of an export tile of the default size, `spec.core_edge`.
/// A phone or tablet, whose GPU working set is limited, takes the largest core
/// whose graph fits the share of the limit previews leave for an export tile,
/// capped by the memory the system has available
/// (`mobile_export_padded_edge`), never less than the default. A computer
/// keeps the default.
fn device_export_core_edge(
    spec: TileSpec,
    exposure: &ExposureParams,
    masks: &MaskStack,
    raw: &LoadedRaw,
) -> Result<u32> {
    let default_core = spec.core_edge;
    let halo_edges = spec.halo.saturating_mul(2);
    // A larger tile must not shrink its mask region into the atlas, which
    // would rasterize the masks coarser than the default tile does.
    let mut maximum_padded = MAX_PADDED_TILE_EDGE;
    if !masks.masks.is_empty() {
        let margin = masks.raster_margin_pixels(raw.width, raw.height);
        maximum_padded = maximum_padded
            .min(export_mask_atlas_edge_limit().saturating_sub(margin.saturating_mul(2)));
    }
    let shape = ExportTileShape::of(
        raw,
        exposure.ai_denoise_enabled,
        masks.masks.len(),
        PREVIEWED_PROFILE_BYTES,
    );
    let Some(padded) = RawGpuPipeline::mobile_export_padded_edge(maximum_padded, shape, |edge| {
        export_tile_mask_atlas_edge(masks, [raw.width, raw.height], [edge, edge])
    }) else {
        return Ok(default_core);
    };
    let fitted = padded.saturating_sub(halo_edges);
    let fitted = (fitted - fitted % TONE_GUIDE_CELL_SIZE)
        .min(max_export_band_rows(raw.width)?)
        .min(MAX_PADDED_TILE_EDGE.saturating_sub(halo_edges));
    if fitted <= default_core {
        return Ok(default_core);
    }
    calibraw_core::diagnostics::record(format!(
        "Export tile core of up to {fitted} px fits the GPU working set (halo {})",
        spec.halo
    ));
    Ok(fitted)
}

pub(super) fn ensure_export_not_cancelled(cancellation: &AtomicBool) -> Result<()> {
    anyhow::ensure!(!cancellation.load(Ordering::Acquire), "export cancelled");
    Ok(())
}

/// The edits a render uses, for [`compile_programs_for_edits`].
pub struct ProgramEdits<'a> {
    pub exposure: &'a ExposureParams,
    pub masks: &'a MaskStack,
    pub geometry: GeometryTransform,
    pub look: Option<&'a ResolvedLook>,
    /// Full-frame processing dimensions when `raw` is already a small sample
    /// region of the target preview proxy. `None` uses `[raw.width, raw.height]`.
    pub full_dimensions: Option<[u32; 2]>,
}

/// The programs [`compile_programs_for_edits`] compiles into.
#[derive(Clone, Copy)]
pub enum EditPrograms<'a> {
    /// Those of a pipeline built from the template ([`PipelineOptions::programs`]).
    Template(&'a RawGpuProgramTemplate),
    /// Those the prewarm shares for the photo's sensor layout and the render
    /// quality ([`RawGpuPipeline::new_reusing`]).
    Shared(&'a GpuProgramPrewarm),
}

/// Compiles into `programs` those a pipeline of `quality` rendering `raw` with
/// `edits` uses (its effects, colour denoise and demosaic variant), so the
/// pipeline built later does not wait for them, and saves them to the
/// persistent pipeline cache. It renders nothing: it builds a 64 px tile's
/// graph, whose construction compiles what the edits select. Its halo is the
/// smallest an export tile has: the halo sizes the tile, not what it runs, and
/// an effect's whole halo (over a thousand pixels for some) would make the
/// graph as large as a preview's while one may be in use or being built.
/// Blocks for as long as compiling takes; call it off the UI thread.
pub fn compile_programs_for_edits(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    programs: EditPrograms<'_>,
    raw: &LoadedRaw,
    quality: ProcessingQuality,
    edits: ProgramEdits<'_>,
) -> Result<()> {
    let ProgramEdits {
        exposure,
        masks,
        geometry,
        look,
        full_dimensions,
    } = edits;
    let spec = TileSpec {
        core_edge: 64,
        halo: MIN_EXPORT_TILE_HALO,
    };
    let tile = *TilePlan::new(raw.width, raw.height, spec)
        .tiles
        .first()
        .context("cannot compile the programs of an empty RAW image")?;
    let tile_raw = extract_padded_tile(raw, tile);
    let [full_width, full_height] = full_dimensions.unwrap_or([raw.width, raw.height]);
    let params = GpuParams::new_for_tile(
        exposure,
        masks,
        &tile_raw,
        tile.global_origin_x,
        tile.global_origin_y,
        full_width,
        full_height,
    )
    .with_vignette_geometry(geometry)
    .with_look_lut(look);
    let options = PipelineOptions::new(quality).mask_atlas_edge(64);
    match programs {
        EditPrograms::Template(template) => {
            RawGpuPipeline::new(
                device,
                queue,
                &tile_raw,
                &params,
                options.programs(template),
            )
            .context("compile the programs of the edit")?;
            template.persist_pipeline_cache()?;
        }
        EditPrograms::Shared(prewarm) => {
            RawGpuPipeline::new_reusing(device, queue, &tile_raw, &params, options, Some(prewarm))
                .context("compile the programs of the edit")?;
            prewarm.persist_pipeline_cache()?;
        }
    }
    Ok(())
}

/// [`compile_programs_for_edits`] for exporting `raw` with the programs
/// `prewarm` shares with exports.
pub fn compile_export_programs(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    prewarm: &GpuProgramPrewarm,
    raw: &LoadedRaw,
    edits: ProgramEdits<'_>,
) -> Result<()> {
    compile_programs_for_edits(
        device,
        queue,
        EditPrograms::Shared(prewarm),
        raw,
        ProcessingQuality::High,
        edits,
    )
}
