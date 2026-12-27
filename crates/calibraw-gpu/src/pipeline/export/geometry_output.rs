//! Output through a geometry transform: the rendered photo is resampled on the GPU through the
//! crop, turns, flips, rotation, perspective and lens map (`resample_geometry`).
//!
//! What the output window reads of the photo is found first (`GeometryFootprint`), and only
//! that region is developed and held as the linear raster: a crop develops its tiles and
//! stages its pixels, not the whole frame's. The prepasses still cover the whole photo, so
//! the region's pixels are those a whole development would give.

use super::*;
use crate::pipeline::PersistentGpuPipelineCache;

/// Rows resampled ahead of the encoder: two of the resampler's bands, about 7 MB of linear rows
/// or 2.4 MB of finished 8-bit rows for a 4,688 px wide output.
const ENCODE_QUEUE_ROWS: usize = 128;

/// Set once the GPU finished finite rows into ones that are not, so that the next exports do
/// not try it again. An Adreno 610 (HONOR ELN-W09, driver of 2022-02-18, compiler
/// EV031.32.02.17) reports such rows in sRGB exports with geometry (issue #245).
static GPU_FINISH_FAULTY: AtomicBool = AtomicBool::new(false);

pub(super) fn render_geometry_output<W: Write + Send>(
    context: ExportContext<'_>,
    request: ExportRequest<'_>,
    output: &mut W,
    row_format: ExportRowFormat,
) -> Result<()> {
    let (source_width, source_height) = (request.raw.width, request.raw.height);
    let window = request.window;
    let map = GeometryInverseMap::new_with_lens(
        request.geometry,
        request.raw.lens_geometry.as_deref(),
        source_width,
        source_height,
        window.raster_width,
        window.raster_height,
    );
    let pipeline_cache = context
        .program_prewarm
        .and_then(|prewarm| prewarm.load_pipeline_cache(context.device));
    let mut watch_gpu = export_gpu_watcher(context.events, context.cancellation);
    let footprint = GeometryFootprint::find(
        context.device,
        context.queue,
        map,
        [window.left, window.top, window.width, window.height],
        GpuWait::Watched(&mut watch_gpu),
        pipeline_cache.as_deref(),
    )?;
    let region = footprint.source_region();
    let linear = match region {
        Some(region) => {
            let mut linear = IntermediateWriter::new(
                request.staging_output()?,
                checked_rgb_len(region.width, region.height)? as u64 * 4,
                context.memory,
                "linear raster",
            )?;
            stream_tiled_linear_bands(context, request, region, |band| {
                linear
                    .write_all(bytemuck::cast_slice(band.pixels()))
                    .context("write geometry linear source rows")
            })?;
            Some((region, linear.finish()?))
        }
        // The window shows none of the photo, so nothing is developed and it renders black.
        None => {
            calibraw_core::diagnostics::record(
                "Export geometry window reads no source pixel; nothing to develop",
            );
            None
        }
    };
    let source = match &linear {
        Some((region, linear)) => GeometrySource {
            region: *region,
            pixels: validate_linear_rgb_raster(linear, region.width, region.height)?,
        },
        None => GeometrySource::EMPTY,
    };

    let (geometry_width, geometry_height) = request
        .geometry
        .crop_pixel_dimensions(source_width, source_height);
    let sharpen_strength = output_sharpen_strength(
        [geometry_width, geometry_height],
        [window.raster_width, window.raster_height],
        request.raw.uses_display_tones(request.exposure),
    );
    let watermark = PreparedWatermark::for_request(&request)?;
    let protection = GraphicsProtection::for_request(&request);
    let finalize_started = Instant::now();
    report_export_step(
        context.events,
        ExportStep::Finalizing,
        0,
        window.height as usize,
    );
    let gpu_finish = gpu_output_finish(
        context.device,
        &request,
        &footprint,
        row_format,
        sharpen_strength,
        watermark.as_ref(),
        protection.as_ref(),
        pipeline_cache.as_deref(),
    );
    let mut written_rows = 0;
    let mut gpu_failed = false;
    let on_gpu = match gpu_finish {
        Some(mut finish) => {
            let writing = resample_and_encode(
                context,
                &footprint,
                source,
                &mut finish,
                GpuWait::Watched(&mut watch_gpu),
                pipeline_cache.as_deref(),
                |row| {
                    output
                        .write_all(&row_format.unpack_finished(row))
                        .context("write output row")?;
                    written_rows += 1;
                    Ok(())
                },
            );
            match writing {
                Err(error) if error.is::<NonFiniteOutput>() => {
                    calibraw_core::diagnostics::record(format!(
                        "The GPU found NaN or infinity finishing the export after {written_rows} of {} rows; the CPU finishes the rest",
                        window.height,
                    ));
                    gpu_failed = true;
                    None
                }
                writing => Some(writing?),
            }
        }
        None => None,
    };
    let (encoding, finishing) = match on_gpu {
        Some(writing) => (writing, "finished on the GPU, written"),
        None => {
            let mut output_sharpen =
                FinalSizeOutputSharpen::new(window.width, sharpen_strength, row_format)
                    .with_watermark(watermark)
                    .with_protection(protection);
            let output_transform = request.color.transform.as_ref();
            // What the GPU finished before it failed is in the file already.
            let row_bytes = window.width as usize * row_format.bytes_per_pixel();
            let output = &mut SkipStart {
                output,
                skip: written_rows * row_bytes,
            };
            let mut checked_rows = 0;
            let mut non_finite = 0;
            let mut rows = LinearRows::new(context.device, &footprint)?;
            let encoding = resample_and_encode(
                context,
                &footprint,
                source,
                &mut rows,
                GpuWait::Watched(&mut watch_gpu),
                pipeline_cache.as_deref(),
                |row| {
                    if gpu_failed {
                        checked_rows += 1;
                        non_finite += row.iter().filter(|value| !value.is_finite()).count();
                    }
                    output_sharpen.push_row(row, output_transform, row_format, output)
                },
            );
            if gpu_failed {
                GPU_FINISH_FAULTY.fetch_or(non_finite == 0 && encoding.is_ok(), Ordering::Relaxed);
                calibraw_core::diagnostics::record(format!(
                    "Values that are not finite in the rows the GPU was given to finish: {non_finite} in {checked_rows} of {} rows",
                    window.height,
                ));
            }
            let encoding = encoding?;
            let started = Instant::now();
            output_sharpen.finish(output_transform, row_format, output)?;
            (encoding + started.elapsed(), "sharpened and encoded")
        }
    };
    if let Some(cache) = &pipeline_cache {
        if let Err(error) = cache.persist_if_changed() {
            log::warn!("could not save the GPU pipeline cache: {error:#}");
        }
    }
    calibraw_core::diagnostics::record(format!(
        "Export geometry and output finishing finished in {:.3}s ({:.3}s with rows {finishing} on their own thread): {}x{}",
        finalize_started.elapsed().as_secs_f64(),
        encoding.as_secs_f64(),
        window.width,
        window.height,
    ));
    Ok(())
}

/// Passes on all but the first `skip` bytes it is given.
struct SkipStart<'a, W> {
    output: &'a mut W,
    skip: usize,
}

impl<W: Write> Write for SkipStart<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.skip > 0 {
            let skipped = self.skip.min(bytes.len());
            self.skip -= skipped;
            return Ok(skipped);
        }
        self.output.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}

/// The finishing of the rows of `request`'s window on the GPU: an sRGB 8- or 16-bit export's.
/// `None`, with the reason recorded, when the CPU finishes them: other output spaces have no
/// GPU encoding, a float master is neither sharpened nor encoded, a device without room for
/// the pass still exports, and one whose pass failed does not run it again.
#[allow(clippy::too_many_arguments)]
fn gpu_output_finish<'a>(
    device: &wgpu::Device,
    request: &ExportRequest<'_>,
    footprint: &GeometryFootprint<'_>,
    row_format: ExportRowFormat,
    sharpen_strength: f32,
    watermark: Option<&'a PreparedWatermark>,
    protection: Option<&'a GraphicsProtection>,
    pipeline_cache: Option<&PersistentGpuPipelineCache>,
) -> Option<OutputFinish<'a>> {
    let samples = row_format.finished_samples()?;
    if !request.color.is_srgb() {
        calibraw_core::diagnostics::record(
            "Export rows are finished on the CPU: the GPU encodes sRGB only",
        );
        return None;
    }
    if GPU_FINISH_FAULTY.load(Ordering::Relaxed) {
        calibraw_core::diagnostics::record(
            "Export rows are finished on the CPU: the GPU pass failed in an earlier export",
        );
        return None;
    }
    let spec = OutputFinishSpec {
        height: request.window.height,
        sharpen_strength,
        samples,
        developed: request.raw.uses_display_tones(request.exposure),
        watermark: watermark.map(|watermark| watermark as &dyn FinishOverlay),
        protection: protection.map(|protection| protection as &dyn FinishProtection),
    };
    OutputFinish::new(device, footprint, spec, pipeline_cache)
        .inspect_err(|error| {
            calibraw_core::diagnostics::record(format!(
                "Export rows are finished on the CPU: the GPU pass could not be set up: {error:#}"
            ));
        })
        .ok()
}

/// Resamples the window of `footprint` from `source` into `bands` and hands each row to
/// `encode` on a thread of its own, while the GPU resamples the next band: on one thread a
/// Pixel 7 Pro spent about 3 s on each, one after the other. Returns the time `encode` took.
fn resample_and_encode<B: ResampledBands>(
    context: ExportContext<'_>,
    footprint: &GeometryFootprint<'_>,
    source: GeometrySource<'_>,
    bands: &mut B,
    wait: GpuWait<'_>,
    pipeline_cache: Option<&PersistentGpuPipelineCache>,
    mut encode: impl FnMut(B::Row) -> Result<()> + Send,
) -> Result<Duration>
where
    B::Row: Send,
{
    let total_rows = footprint.window_height() as usize;
    hand_off(
        "encode",
        ENCODE_QUEUE_ROWS,
        |rows| {
            resample_geometry(
                context.device,
                context.queue,
                footprint,
                source,
                bands,
                wait,
                pipeline_cache,
                |row| {
                    ensure_export_not_cancelled(context.cancellation)?;
                    rows.send(row)
                },
            )
        },
        |rows| {
            // Rows are reported once per whole percent: encoding the finished file adds
            // nothing to measure.
            let mut encoding = Duration::ZERO;
            let mut finished_rows = 0;
            let mut reported_percent = 0;
            for row in rows {
                let started = Instant::now();
                encode(row)?;
                encoding += started.elapsed();
                finished_rows = (finished_rows + 1).min(total_rows);
                let percent = finished_rows * 100 / total_rows.max(1);
                if percent > reported_percent {
                    reported_percent = percent;
                    report_export_step(
                        context.events,
                        ExportStep::Finalizing,
                        finished_rows,
                        total_rows,
                    );
                }
            }
            Ok(encoding)
        },
    )
}
