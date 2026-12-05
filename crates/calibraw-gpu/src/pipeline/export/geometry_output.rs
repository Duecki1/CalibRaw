//! Output through a geometry transform: the rendered photo is resampled on the GPU through the
//! crop, turns, flips, rotation, perspective and lens map (`resample_geometry`).
//!
//! What the output window reads of the photo is found first (`GeometryFootprint`), and only
//! that region is developed and held as the linear raster: a crop develops its tiles and
//! stages its pixels, not the whole frame's. The prepasses still cover the whole photo, so
//! the region's pixels are those a whole development would give.

use super::*;

/// Rows resampled ahead of the encoder: two of the resampler's bands, about 7 MB for a
/// 4,688 px wide output.
const ENCODE_QUEUE_ROWS: usize = 128;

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
    let mut watch_gpu = export_gpu_watcher(context.events, context.cancellation);
    let footprint = GeometryFootprint::find(
        context.device,
        context.queue,
        map,
        [window.left, window.top, window.width, window.height],
        GpuWait::Watched(&mut watch_gpu),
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
            stream_tiled_linear_rows(context, request, region, |_source_y, row| {
                linear
                    .write_all(bytemuck::cast_slice(row))
                    .context("write geometry linear source row")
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
    let mut output_sharpen = FinalSizeOutputSharpen::new(
        geometry_width,
        geometry_height,
        window.raster_width,
        window.raster_height,
    )
    .with_row_width(window.width)
    .with_passthrough(row_format == ExportRowFormat::RgbF32Le)
    .with_watermark(PreparedWatermark::for_request(&request)?);
    let output_transform = request.color.transform.as_ref();
    let finalize_started = Instant::now();
    let total_rows = window.height as usize;
    report_export_step(context.events, ExportStep::Finalizing, 0, total_rows);
    // The GPU resamples a band while the rows before it are sharpened and encoded on their own
    // thread: on one thread a Pixel 7 Pro spent about 3 s on each, one after the other.
    let (rows, received) = mpsc::sync_channel::<Vec<f32>>(ENCODE_QUEUE_ROWS);
    let (resampled, encoded, encoder_stopped) = std::thread::scope(|scope| {
        let encoder = std::thread::Builder::new()
            .name("calibraw-export-encode".to_owned())
            .spawn_scoped(scope, move || -> Result<Duration> {
                // Rows are reported once per whole percent: encoding the finished file adds
                // nothing to measure.
                let mut encoding = Duration::ZERO;
                let mut finished_rows = 0;
                let mut reported_percent = 0;
                for row in received {
                    let started = Instant::now();
                    output_sharpen.push_row(row, output_transform, row_format, output)?;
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
                let started = Instant::now();
                output_sharpen.finish(output_transform, row_format, output)?;
                Ok(encoding + started.elapsed())
            })
            .context("start the export's row encoder")?;
        let mut encoder_stopped = false;
        let resampled = resample_geometry(
            context.device,
            context.queue,
            &footprint,
            source,
            GpuWait::Watched(&mut watch_gpu),
            |row| {
                ensure_export_not_cancelled(context.cancellation)?;
                rows.send(row).map_err(|_| {
                    encoder_stopped = true;
                    anyhow::anyhow!("the export's row encoder stopped")
                })
            },
        );
        // Ends the encoder's rows; after a failed resample it encodes only those it was sent.
        drop(rows);
        let encoded = encoder
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the export's row encoder panicked")));
        anyhow::Ok((resampled, encoded, encoder_stopped))
    })?;
    let encoding = match (resampled, encoded) {
        // The encoder stops only on its own failure, which the resampler then reports in its
        // place.
        (Err(_), Err(error)) if encoder_stopped => return Err(error),
        (Err(error), _) => return Err(error),
        (Ok(()), encoded) => encoded?,
    };
    calibraw_core::diagnostics::record(format!(
        "Export geometry, final sharpening and output encoding finished in {:.3}s ({:.3}s sharpening and encoding rows on their own thread): {}x{}",
        finalize_started.elapsed().as_secs_f64(),
        encoding.as_secs_f64(),
        window.width,
        window.height,
    ));
    Ok(())
}
