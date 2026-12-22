//! Rendering tiles and streaming them to the encoder in row bands.

use super::*;
use crate::pipeline::{ExportTile, PendingSceneReadback, TileImage};
use std::cell::RefCell;

/// Renders the output of `request` and writes its encoded rows to `output`: each file's rows, or
/// with a frame the file rows around the photo's.
pub(super) fn render_export_output<W: Write + Send>(
    context: ExportContext<'_>,
    request: ExportRequest<'_>,
    output: &mut W,
    row_format: ExportRowFormat,
) -> Result<()> {
    match request.frame {
        None => render_photo_rows(context, request, output, row_format),
        Some(frame) => {
            let mut framed = FrameWriter::new(output, frame, &request, row_format)?;
            render_photo_rows(context, request, &mut framed, row_format)?;
            framed.finish()
        }
    }
}

/// Renders the photo of `request`, its window, and writes its encoded rows to `output`.
fn render_photo_rows<W: Write + Send>(
    context: ExportContext<'_>,
    request: ExportRequest<'_>,
    output: &mut W,
    row_format: ExportRowFormat,
) -> Result<()> {
    validate_export_dimensions(request.window.width, request.window.height)?;
    if !request.window.is_whole()
        || !request.geometry.is_identity()
        || request.raw.lens_geometry.is_some()
    {
        return render_geometry_output(context, request, output, row_format);
    }

    let output_transform = request.color.transform.as_ref();
    let mut resizer = LinearLightResizer::new_with_format(
        request.raw.width,
        request.raw.height,
        request.window.width,
        request.window.height,
        row_format,
        request.raw.uses_display_tones(request.exposure),
    )?
    .with_watermark(PreparedWatermark::for_request(&request)?)
    .with_graphics_protection(GraphicsProtection::for_request(&request));
    let whole = NativeRect {
        x: 0,
        y: 0,
        width: request.raw.width,
        height: request.raw.height,
    };
    let mut encoding = Duration::ZERO;
    let mut encode_band = |band: SourceBand| -> Result<()> {
        let started = Instant::now();
        for (source_y, source) in band.rows() {
            ensure_export_not_cancelled(context.cancellation)?;
            resizer.push_source_row(source_y, source, output_transform, output)?;
        }
        encoding += started.elapsed();
        Ok(())
    };
    // The rows are resized, sharpened and encoded on their own thread while the GPU renders the
    // next band, which takes the memory of a second band. Without it, they are encoded here.
    let band_bytes = checked_rgb_len(whole.width, request.tile_spec.core_edge)? as u64 * 4;
    match context.memory.reserve(band_bytes) {
        Some(_second_band) => hand_off(
            "encode",
            0,
            |bands| stream_tiled_linear_bands(context, request, whole, |band| bands.send(band)),
            |bands| bands.into_iter().try_for_each(&mut encode_band),
        )?,
        None => {
            calibraw_core::diagnostics::record(
                "Export rows are encoded between bands: the memory of a second band is not available",
            );
            stream_tiled_linear_bands(context, request, whole, &mut encode_band)?;
        }
    }
    calibraw_core::diagnostics::record(format!(
        "Export rows resized, sharpened and encoded in {:.3}s",
        encoding.as_secs_f64()
    ));
    // The rows were resized and written as the tiles arrived; what remains is
    // the encoder's, which reports nothing to measure.
    report_export_step(context.events, ExportStep::Finalizing, 0, 0);
    resizer.finish(output_transform, output)?;
    Ok(())
}

/// Developed rows of a source region, top to bottom: display-linear RGB, `rect.width` pixels
/// a row.
pub(super) struct SourceBand {
    rect: NativeRect,
    pixels: Vec<f32>,
}

impl SourceBand {
    /// Each row with its source row number.
    pub(super) fn rows(&self) -> impl Iterator<Item = (u32, &[f32])> {
        (self.rect.y..).zip(self.pixels.chunks_exact(self.rect.width as usize * 3))
    }

    /// The rows, one after another.
    pub(super) fn pixels(&self) -> &[f32] {
        &self.pixels
    }
}

/// The core of `tile`, in source pixels.
fn core_rect(tile: ExportTile) -> NativeRect {
    NativeRect {
        x: tile.core_x,
        y: tile.core_y,
        width: tile.core_width,
        height: tile.core_height,
    }
}

/// `rect` with `reach` pixels more on every side, from the photo's first pixel on.
fn widened(rect: NativeRect, reach: u32) -> NativeRect {
    let axis = |start: u32, extent: u32| {
        let first = start.saturating_sub(reach);
        let end = start.saturating_add(extent).saturating_add(reach);
        (first, end - first)
    };
    let (x, width) = axis(rect.x, rect.width);
    let (y, height) = axis(rect.y, rect.height);
    NativeRect {
        x,
        y,
        width,
        height,
    }
}

/// Develops the photo of `request` and hands `band_sink` the rows of `region` (source
/// pixels), top to bottom, one band of tiles at a time. The prepasses cover the whole photo,
/// as its tone statistics and effect maps do; only the final tiles whose core meets `region`
/// render, and only that part of them is read back.
pub(super) fn stream_tiled_linear_bands<F>(
    context: ExportContext<'_>,
    request: ExportRequest<'_>,
    region: NativeRect,
    mut band_sink: F,
) -> Result<()>
where
    F: FnMut(SourceBand) -> Result<()>,
{
    let ExportContext {
        device,
        queue,
        events,
        cancellation,
        program_prewarm,
        memory,
    } = context;
    let staging_output = request.staging_output()?;
    let ExportRequest {
        raw,
        exposure,
        masks,
        remove,
        look,
        outputs: _,
        tile_spec,
        window,
        keep_metadata: _,
        metadata: _,
        xmp_packet: _,
        geometry,
        bit_depth: _,
        color: _,
        watermark: _,
        frame: _,
    } = request;
    let export_started = Instant::now();
    ensure_export_not_cancelled(cancellation)?;
    anyhow::ensure!(
        !exposure.ai_denoise_enabled || raw.ai_denoised_image().is_some(),
        "AI denoise is enabled but its full-resolution Greycard result is not ready"
    );
    validate_export_dimensions(window.width, window.height)?;
    anyhow::ensure!(
        region.width > 0
            && region.height > 0
            && region.right() <= raw.width
            && region.bottom() <= raw.height,
        "export source region {region:?} lies outside the {}x{} photo",
        raw.width,
        raw.height
    );
    if raw.uses_highlight_model(exposure) {
        raw.prime_highlight_model(exposure);
    }
    let plan = TilePlan::new(raw.width, raw.height, tile_spec);
    let layout = ExportTileLayout {
        source_size: [raw.width, raw.height],
        geometry,
        tiles: plan.tiles.iter().copied().map(core_rect).collect(),
        region,
    };
    let total_tiles = layout.final_tiles().count();
    calibraw_core::diagnostics::record(format!(
        "Tiled export plan: source={}x{} region={}x{}+{}+{} requested_output={}x{} tiles={} final_tiles={} core={} halo={} linear_row_stream=f32",
        raw.width,
        raw.height,
        region.width,
        region.height,
        region.x,
        region.y,
        window.width,
        window.height,
        plan.tile_count(),
        total_tiles,
        tile_spec.core_edge,
        tile_spec.halo,
    ));
    let _ = events.send(ExportEvent::TileLayout(layout));
    let first = *plan
        .tiles
        .first()
        .context("cannot export an empty RAW image")?;
    let first_raw = extract_padded_tile(raw, first);
    let first_mask_region = tile_mask_source_region(
        masks,
        first.global_origin_x,
        first.global_origin_y,
        first.padded_width,
        first.padded_height,
        raw.width,
        raw.height,
    );
    let first_params = GpuParams::new_for_tile(
        exposure,
        masks,
        &first_raw,
        first.global_origin_x,
        first.global_origin_y,
        raw.width,
        raw.height,
    )
    .with_vignette_geometry(geometry)
    .with_mask_uv_rect(mask_source_region_uv(
        first_mask_region,
        raw.width,
        raw.height,
    ))
    .with_look_lut(look);
    let export_mask_edge = export_tile_mask_atlas_edge(
        masks,
        [raw.width, raw.height],
        [first.padded_width, first.padded_height],
    );
    let probe = super::diagnostics::ExportProbe::requested()?;
    let tone_prepass = probe.is_some() || first_params.needs_export_tone_prepass();
    let available = calibraw_core::system_memory::available_memory_bytes();
    // Reading a tile's image back and uploading it again is cheaper than the passes behind it,
    // most of all for an edit with a full-image map, whose tiles are rendered up to four times.
    // A GPU with its own memory keeps the images only for such an edit and only in RAM: running
    // its RAW stage again can be faster than a disk.
    let limited = crate::pipeline::gpu_working_set_is_limited();
    let keep_images =
        tone_prepass && (limited || (first_params.has_export_map_prepass() && available.is_some()));
    let image_staging =
        (limited || crate::memory::uses_system_memory(device)).then_some(staging_output);
    // The masks start while the pipeline is created, with the memory the RAW-stage scene does
    // not need.
    let mask_plan = tile_mask_plan(&plan, masks, &first_params, region, export_mask_edge);
    let scene_bytes = keep_images
        .then(|| TileStore::bytes(&plan, LARGEST_SCENE_TEXEL_BYTES))
        .flatten()
        .unwrap_or(0);
    let mask_budget = MaskBudget::new(memory, scene_bytes, available, &mask_plan);
    let mask_ahead = RefCell::new(MaskAhead::start(
        masks,
        raw.lens_geometry.as_ref(),
        [raw.width, raw.height],
        mask_plan,
        mask_budget.bytes(),
    ));
    let pipeline_started = Instant::now();
    let tile_pipeline = RawGpuPipeline::new_reusing(
        device,
        queue,
        &first_raw,
        &first_params,
        PipelineOptions::new(ProcessingQuality::High).mask_atlas_edge(export_mask_edge),
        program_prewarm,
    )
    .context("create reusable full-quality export pipeline")?;
    // The export runs on its own thread: it waits between chunks of GPU work,
    // so the UI's frames are not queued behind whole tiles.
    tile_pipeline.pace_submissions(true);
    let setup = tile_pipeline.setup_times();
    calibraw_core::diagnostics::record(format!(
        "Full-quality export pipeline prepared in {:.3}s (resources {:.3}s, shader modules {:.3}s, program compilation {:.3}s); padded_tile={}x{} viewport-local mask_atlas={}x{} R16F",
        pipeline_started.elapsed().as_secs_f64(),
        setup.resources.as_secs_f64(),
        setup.shader_modules.as_secs_f64(),
        setup.programs.as_secs_f64(),
        first_raw.width,
        first_raw.height,
        export_mask_edge,
        export_mask_edge
    ));
    let gpu_timing = crate::stage_timing::begin_export(device);
    tile_pipeline
        .prepare_look_lut(queue, first_params.look_lut())
        .context("upload the LUT")?;
    tile_pipeline
        .prepare_export_graphics(queue, &first_params)
        .context("prepare Text and Image overlays")?;
    tile_pipeline
        .update_full_image_mask_layers(
            queue,
            masks,
            raw.width,
            raw.height,
            raw.lens_geometry.as_deref(),
        )
        .context("upload full-image masks")?;

    let clock = ExportClock::default();
    let tile_inputs = ExportTileInputs {
        pipeline: &tile_pipeline,
        device,
        queue,
        raw,
        exposure,
        masks,
        remove,
        look,
        geometry,
        raw_stage_kept: false,
        clock: &clock,
        mask_ahead: &mask_ahead,
    };
    let mut tile_scratch = first_raw;
    if let Some(probe) = probe.as_ref().filter(|probe| probe.raw_only()) {
        return probe.run(&tile_inputs, &plan, &mut tile_scratch, None);
    }
    let mut watch_gpu = export_gpu_watcher(events, cancellation);
    let raw_stage_store = if tone_prepass {
        if let Some(timing) = &gpu_timing {
            timing.phase("tone prepass");
        }
        let store = keep_images
            .then(|| {
                TileStore::new(
                    &plan,
                    &tile_pipeline,
                    (StoredImage::RawStage, TileImage::Scene),
                    memory,
                    available,
                    image_staging,
                )
            })
            .flatten();
        tile_inputs.analyze_tone(
            &plan,
            &mut tile_scratch,
            store,
            events,
            cancellation,
            &mut watch_gpu,
        )?
    } else {
        calibraw_core::diagnostics::record(
            "Export skipped whole-photo tone analysis: the edit does not read it",
        );
        None
    };

    let tile_inputs = ExportTileInputs {
        raw_stage_kept: raw_stage_store.is_some(),
        ..tile_inputs
    };
    // A Lens Blur whose discs reach past the export halo reads the whole
    // image (defocus.rs): every tile adds its core to Lens Blur's full-image
    // map before any tile renders. It comes before the Glow's, whose tiles
    // render Lens Blur from it.
    if tile_pipeline
        .begin_export_defocus(queue, device, &first_params)
        .context("prepare Lens Blur's full-image map")?
    {
        if let Some(timing) = &gpu_timing {
            timing.phase("Lens Blur map prepass");
        }
        let defocus_started = Instant::now();
        report_export_step(events, ExportStep::LensBlurMap, 0, plan.tile_count());
        for (index, tile) in plan.tiles.iter().copied().enumerate() {
            ensure_export_not_cancelled(cancellation)?;
            trace_export_tile("Lens Blur map", index, &plan, tile);
            let next = plan.tiles.get(index + 1).copied();
            let params = tile_inputs
                .upload(tile, index, next.map(|_| index + 1), &mut tile_scratch)?
                .with_global_tone_histogram_bounds(
                    tile.core_x,
                    tile.core_y,
                    tile.core_width,
                    tile.core_height,
                );
            tile_inputs.load_scene(tile, index, next, &params, raw_stage_store.as_ref(), None)?;
            clock.time("Lens Blur map passes", || {
                tile_pipeline.accumulate_export_defocus_tile(queue, device, &params);
            });
            report_export_step(
                events,
                ExportStep::LensBlurMap,
                index + 1,
                plan.tile_count(),
            );
        }
        tile_pipeline.finish_export_defocus(queue, device, &first_params);
        calibraw_core::diagnostics::record(format!(
            "Lens Blur full-image map prepass queued in {:.3}s across {} tiles",
            defocus_started.elapsed().as_secs_f64(),
            plan.tile_count()
        ));
    }
    // A Glow whose spread reaches past the export halo reads the whole image
    // (styled_glow.rs): every tile adds its core to the Glow's full-image map
    // before any tile renders. A single tile too, as its padding takes it past
    // the image's edges. Each tile's creative input is rendered for it, which
    // the final tiles then start from where the RAW-stage scene is kept too:
    // the depth effects after it read that one.
    let creative_reads = RawGpuPipeline::creative_input_reads(&first_params);
    let mut creative_input_store = None;
    if tile_pipeline
        .begin_export_styled_glow(queue, device, &first_params)
        .context("prepare the Glow's full-image map")?
    {
        if let Some(timing) = &gpu_timing {
            timing.phase("Glow map prepass");
        }
        let glow_started = Instant::now();
        report_export_step(events, ExportStep::GlowMap, 0, plan.tile_count());
        let mut kept = StoreFill::new(
            raw_stage_store
                .as_ref()
                .filter(|_| probe.is_none())
                .and_then(|_| {
                    TileStore::new(
                        &plan,
                        &tile_pipeline,
                        (
                            StoredImage::CreativeInput,
                            tile_pipeline.creative_input_image(&first_params),
                        ),
                        memory,
                        calibraw_core::system_memory::available_memory_bytes(),
                        image_staging,
                    )
                }),
        );
        // The pixels the final tiles read of it.
        let read_later = widened(region, creative_reads.image);
        for (index, tile) in plan.tiles.iter().copied().enumerate() {
            ensure_export_not_cancelled(cancellation)?;
            trace_export_tile("Glow map", index, &plan, tile);
            let next = plan.tiles.get(index + 1).copied();
            let params = tile_inputs
                .upload(tile, index, next.map(|_| index + 1), &mut tile_scratch)?
                .with_global_tone_histogram_bounds(
                    tile.core_x,
                    tile.core_y,
                    tile.core_width,
                    tile.core_height,
                );
            tile_inputs.load_scene(tile, index, next, &params, raw_stage_store.as_ref(), None)?;
            let keep = core_rect(tile).intersect(read_later).is_some();
            let kept_region = kept.region(tile).filter(|_| keep);
            clock.time("Glow map passes", || {
                tile_pipeline.accumulate_export_styled_glow_tile(
                    queue,
                    device,
                    &params,
                    kept_region.map(TileRegion::rect),
                );
            });
            if keep {
                kept.keep_tile(&tile_inputs, tile, index, &mut watch_gpu)?;
            }
            report_export_step(events, ExportStep::GlowMap, index + 1, plan.tile_count());
        }
        creative_input_store = kept.finish(&tile_inputs, &mut watch_gpu)?;
        tile_pipeline.finish_export_styled_glow(queue, device, &first_params);
        calibraw_core::diagnostics::record(format!(
            "Glow full-image map prepass queued in {:.3}s across {} tiles",
            glow_started.elapsed().as_secs_f64(),
            plan.tile_count()
        ));
    }

    if let Some(probe) = probe.as_ref().filter(|probe| probe.captures_stages()) {
        return probe.run(
            &tile_inputs,
            &plan,
            &mut tile_scratch,
            raw_stage_store.as_ref(),
        );
    }
    if let Some(timing) = &gpu_timing {
        timing.phase("final tiles");
    }
    let synchronous_readback = probe.as_ref().is_some_and(|probe| probe.synchronous());
    if synchronous_readback {
        calibraw_core::diagnostics::record("Export probe: synchronous tile readback enabled");
    }
    let mut completed_tiles = 0usize;
    let mut first_progress_logged = false;
    let mut tile_index = 0usize;

    while tile_index < plan.tiles.len() {
        ensure_export_not_cancelled(cancellation)?;
        let band_y = plan.tiles[tile_index].core_y;
        let band_height = plan.tiles[tile_index].core_height;
        let band_start = tile_index;
        while tile_index < plan.tiles.len() && plan.tiles[tile_index].core_y == band_y {
            tile_index += 1;
        }
        // The band's rows of the region, as wide as the region.
        let band_rows = NativeRect {
            x: 0,
            y: band_y,
            width: raw.width,
            height: band_height,
        };
        let Some(band_rect) = band_rows.intersect(region) else {
            continue;
        };

        let band_values = checked_rgb_len(band_rect.width, band_rect.height)?;
        let mut band = Vec::new();
        band.try_reserve_exact(band_values)
            .context("reserve bounded export source band")?;
        clock.time("band allocation", || band.resize(band_values, 0.0f32));
        let mut pending_readback = None;
        for (absolute_index, tile) in plan.tiles[band_start..tile_index]
            .iter()
            .copied()
            .enumerate()
        {
            ensure_export_not_cancelled(cancellation)?;
            let global_index = band_start + absolute_index;
            let Some(part) = core_rect(tile).intersect(region) else {
                continue;
            };
            trace_export_tile("final", global_index, &plan, tile);
            let next = (global_index + 1..plan.tiles.len()).find_map(|next| {
                let part = core_rect(plan.tiles[next]).intersect(region)?;
                Some((next, plan.tiles[next], part))
            });
            let params = tile_inputs.upload(
                tile,
                global_index,
                next.map(|(index, ..)| index),
                &mut tile_scratch,
            )?;
            if let (Some(scene), Some(creative_input)) = (&raw_stage_store, &creative_input_store) {
                let next = next.map(|(_, tile, part)| (tile, part));
                for (store, reach) in [
                    (scene, creative_reads.scene),
                    (creative_input, creative_reads.image),
                ] {
                    let around = |(tile, part)| (tile, TileRegion::around(tile, part, reach));
                    tile_inputs.load_kept(
                        store,
                        global_index,
                        around((tile, part)),
                        next.map(around),
                    )?;
                }
                clock.time("final passes", || {
                    tile_pipeline
                        .dispatch_export_region_from_creative_input(queue, device, &params, part);
                });
            } else {
                let raw_needed = tile_pipeline.export_raw_needed_scene(&params, part);
                tile_inputs.load_scene(
                    tile,
                    global_index,
                    next.map(|(_, tile, _)| tile),
                    &params,
                    raw_stage_store.as_ref(),
                    raw_needed,
                )?;
                clock.time("final passes", || {
                    tile_pipeline.dispatch_export_region_from_scene(
                        queue,
                        device,
                        &params,
                        Some(part),
                    );
                });
            }
            // An export must not lack an effect whose resources did not fit.
            tile_pipeline
                .ensure_effects_rendered()
                .with_context(|| format!("render export tile {}", global_index + 1))?;
            let readback = tile_pipeline
                .begin_display_linear_region_readback(
                    device,
                    queue,
                    tile.local_core_x + (part.x - tile.core_x),
                    tile.local_core_y + (part.y - tile.core_y),
                    part.width,
                    part.height,
                )
                .with_context(|| format!("queue export tile readback {}", global_index + 1))?;

            let previous = if synchronous_readback {
                Some((part, global_index, readback))
            } else {
                pending_readback.replace((part, global_index, readback))
            };
            if let Some((previous_part, previous_index, previous_readback)) = previous {
                let rgb = clock
                    .time("tile readback", || {
                        previous_readback.finish(device, GpuWait::Watched(&mut watch_gpu))
                    })
                    .inspect_err(|error| {
                        if probe.is_some() && error
                            .downcast_ref::<super::super::gpu::NonFiniteReadback>()
                            .is_some()
                        {
                            calibraw_core::diagnostics::record(format!("Export failure capture: invalid readback tile {}, current GPU tile {}", previous_index + 1, global_index + 1));
                            tile_pipeline.capture_failed_export(
                                device,
                                queue,
                                [
                                    tile.local_core_x,
                                    tile.local_core_y,
                                    tile.core_width,
                                    tile.core_height,
                                ],
                            );
                        }
                    })
                    .with_context(|| format!("read export tile {}", previous_index + 1))?;
                clock.time("tile stitching", || {
                    stitch_linear_tile_into_band(&mut band, band_rect, previous_part, &rgb)
                })?;
                report_completed_export_tile(
                    events,
                    &mut completed_tiles,
                    total_tiles,
                    &mut first_progress_logged,
                    export_started,
                    &rgb,
                );
            }
        }

        if let Some((last_part, last_index, last_readback)) = pending_readback.take() {
            let last_tile = plan.tiles[last_index];
            let rgb = clock
                .time("tile readback", || {
                    last_readback.finish(device, GpuWait::Watched(&mut watch_gpu))
                })
                .inspect_err(|error| {
                    if probe.is_some()
                        && error
                            .downcast_ref::<super::super::gpu::NonFiniteReadback>()
                            .is_some()
                    {
                        calibraw_core::diagnostics::record(format!(
                            "Export failure capture: invalid readback and current GPU tile {}",
                            last_index + 1
                        ));
                        tile_pipeline.capture_failed_export(
                            device,
                            queue,
                            [
                                last_tile.local_core_x,
                                last_tile.local_core_y,
                                last_tile.core_width,
                                last_tile.core_height,
                            ],
                        );
                    }
                })
                .with_context(|| format!("read export tile {}", last_index + 1))?;
            clock.time("tile stitching", || {
                stitch_linear_tile_into_band(&mut band, band_rect, last_part, &rgb)
            })?;
            report_completed_export_tile(
                events,
                &mut completed_tiles,
                total_tiles,
                &mut first_progress_logged,
                export_started,
                &rgb,
            );
        }

        let band = SourceBand {
            rect: band_rect,
            pixels: band,
        };
        clock.time("output rows", || band_sink(band))?;
    }
    clock.record();
    if let Some(timing) = gpu_timing {
        timing.finish();
    }
    Ok(())
}

/// The wall time the export thread spent per kind of work, for the
/// diagnostics: what an export costs besides its GPU passes.
#[derive(Default)]
pub(super) struct ExportClock {
    spent: std::cell::RefCell<Vec<(&'static str, Duration)>>,
}

impl ExportClock {
    pub(super) fn time<T>(&self, work: &'static str, run: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let result = run();
        let elapsed = started.elapsed();
        let mut spent = self.spent.borrow_mut();
        match spent.iter_mut().find(|(name, _)| *name == work) {
            Some((_, total)) => *total += elapsed,
            None => spent.push((work, elapsed)),
        }
        result
    }

    fn record(&self) {
        let mut spent = self.spent.borrow().clone();
        spent.sort_by_key(|(_, total)| std::cmp::Reverse(*total));
        let listed = spent
            .iter()
            .map(|(name, total)| format!("{name} {:.3}", total.as_secs_f64()))
            .collect::<Vec<_>>()
            .join(", ");
        calibraw_core::diagnostics::record(format!("Export thread time in seconds: {listed}"));
    }
}

/// What every export tile is rendered from, for the Glow map prepass and the
/// final tiles alike.
pub(super) struct ExportTileInputs<'a> {
    pub(super) pipeline: &'a RawGpuPipeline,
    pub(super) device: &'a wgpu::Device,
    pub(super) queue: &'a wgpu::Queue,
    raw: &'a LoadedRaw,
    exposure: &'a ExposureParams,
    masks: &'a MaskStack,
    remove: &'a RemoveEditState,
    look: Option<&'a ResolvedLook>,
    geometry: GeometryTransform,
    /// Whether the tone prepass kept every tile's RAW-stage scene: the RAW
    /// stage, the only reader of the RAW tile's textures, then does not run
    /// again, so the tile is not uploaded.
    raw_stage_kept: bool,
    clock: &'a ExportClock,
    mask_ahead: &'a RefCell<MaskAhead>,
}

impl ExportTileInputs<'_> {
    /// Builds the full-image statistics and maps required before final tiles
    /// can render, retaining the RAW scene where the device budget allows.
    fn analyze_tone<'m>(
        &self,
        plan: &TilePlan,
        tile_scratch: &mut LoadedRaw,
        raw_stage_store: Option<TileStore<'m>>,
        events: &mpsc::Sender<ExportEvent>,
        cancellation: &AtomicBool,
        watch_gpu: &mut impl FnMut(Duration) -> bool,
    ) -> Result<Option<TileStore<'m>>> {
        let Self {
            pipeline: tile_pipeline,
            device,
            queue,
            raw,
            exposure,
            masks,
            remove,
            look,
            geometry,
            clock,
            ..
        } = *self;
        let tone_analysis_started = Instant::now();
        if raw_stage_store.is_none() {
            calibraw_core::diagnostics::record(
                "Export recomputes the RAW stage after the tone prepass",
            );
        }
        let mut kept = StoreFill::new(raw_stage_store);
        tile_pipeline.begin_export_tone_analysis(queue, device);
        let total_tiles = plan.tile_count();
        report_export_step(events, ExportStep::ToneAnalysis, 0, total_tiles);
        for (index, tile) in plan.tiles.iter().copied().enumerate() {
            ensure_export_not_cancelled(cancellation)?;
            trace_export_tile("tone prepass", index, plan, tile);
            if index != 0 {
                clock.time("tile extraction", || {
                    extract_padded_tile_into(raw, tile, tile_scratch);
                });
            }
            clock
                .time("RAW upload", || {
                    tile_pipeline.upload_raw_tile(queue, tile_scratch)
                })
                .with_context(|| format!("upload tone-analysis tile {}", index + 1))?;
            let tone_params = GpuParams::new_for_tile(
                exposure,
                masks,
                tile_scratch,
                tile.global_origin_x,
                tile.global_origin_y,
                raw.width,
                raw.height,
            )
            .with_vignette_geometry(geometry)
            .with_look_lut(look)
            .with_global_tone_histogram_bounds(
                tile.core_x,
                tile.core_y,
                tile.core_width,
                tile.core_height,
            );
            let core = [
                tile.local_core_x,
                tile.local_core_y,
                tile.core_width,
                tile.core_height,
            ];
            let needed_scene = kept.region(tile).map_or(core, TileRegion::rect);
            clock
                .time("tone prepass passes", || {
                    tile_pipeline.accumulate_export_tone_tile_for_region_with_remove(
                        queue,
                        device,
                        &tone_params,
                        RemoveSceneContext::new(
                            remove,
                            raw,
                            exposure,
                            [tile.global_origin_x as f32, tile.global_origin_y as f32],
                            [tile.padded_width as f32, tile.padded_height as f32],
                        ),
                        Some(needed_scene),
                    )
                })
                .with_context(|| format!("apply Remove to tone-analysis tile {}", index + 1))?;
            kept.keep_tile(self, tile, index, watch_gpu)?;
            report_export_step(events, ExportStep::ToneAnalysis, index + 1, total_tiles);
        }
        let raw_stage_store = kept.finish(self, watch_gpu)?;
        tile_pipeline.finish_export_tone_analysis(queue, device);
        calibraw_core::diagnostics::record(format!(
            "Exact full-resolution tone-analysis prepass queued in {:.3}s across {} tiles",
            tone_analysis_started.elapsed().as_secs_f64(),
            plan.tile_count()
        ));
        record_tone_statistics(tile_pipeline, device, queue);

        Ok(raw_stage_store)
    }

    /// Uploads the RAW pixels (unless the RAW-stage scene is kept) and masks
    /// of `tile`, the `index`th, through `scratch` and returns its parameters.
    /// `next` is the number of the tile this pass uploads after it, whose
    /// masks are made ready now.
    pub(super) fn upload(
        &self,
        tile: ExportTile,
        index: usize,
        next: Option<usize>,
        scratch: &mut LoadedRaw,
    ) -> Result<GpuParams> {
        let (raw, masks) = (self.raw, self.masks);
        // Its parameters come from the tile either way, its pixels only feed the RAW stage.
        self.clock.time("tile extraction", || {
            if self.raw_stage_kept {
                move_padded_tile(raw, tile, scratch);
            } else {
                extract_padded_tile_into(raw, tile, scratch);
            }
        });
        if !self.raw_stage_kept {
            self.clock
                .time("RAW upload", || {
                    self.pipeline.upload_raw_tile(self.queue, scratch)
                })
                .with_context(|| format!("upload export tile {}", index + 1))?;
        }
        let (mask_region, mask_extent) = tile_mask_region(
            masks,
            tile,
            [raw.width, raw.height],
            self.pipeline.mask_atlas_edge(),
        );
        let params = GpuParams::new_for_tile(
            self.exposure,
            masks,
            scratch,
            tile.global_origin_x,
            tile.global_origin_y,
            raw.width,
            raw.height,
        )
        .with_vignette_geometry(self.geometry)
        .with_mask_uv_rect_and_extent(
            mask_source_region_uv(mask_region, raw.width, raw.height),
            mask_extent,
        )
        .with_look_lut(self.look);
        self.mask_ahead.borrow_mut().upload(
            MaskUpload {
                pipeline: self.pipeline,
                queue: self.queue,
                masks,
                lens: raw.lens_geometry.as_ref(),
                full: [raw.width, raw.height],
                clock: self.clock,
            },
            &params,
            index,
            (mask_region, mask_extent),
            next,
        )?;
        Ok(params)
    }

    /// Puts the RAW-stage scene of `tile`, the `index`th, in the pipeline:
    /// the one the tone prepass kept in `store`, or the RAW stage run again
    /// with Remove. `next` is the tile this pass loads after it, whose kept
    /// scene a staged store starts reading.
    pub(super) fn load_scene(
        &self,
        tile: ExportTile,
        index: usize,
        next: Option<ExportTile>,
        params: &GpuParams,
        store: Option<&TileStore<'_>>,
        needed_scene: Option<[u32; 4]>,
    ) -> Result<()> {
        match store {
            Some(store) => {
                let whole = |tile| (tile, TileRegion::whole(tile));
                self.load_kept(store, index, whole(tile), next.map(whole))
            }
            None => self
                .clock
                .time("RAW stage", || {
                    self.pipeline.dispatch_raw_stage_for_region_with_remove(
                        self.queue,
                        self.device,
                        params,
                        RemoveSceneContext::new(
                            self.remove,
                            self.raw,
                            self.exposure,
                            [tile.global_origin_x as f32, tile.global_origin_y as f32],
                            [tile.padded_width as f32, tile.padded_height as f32],
                        ),
                        needed_scene,
                    )
                })
                .with_context(|| format!("apply Remove to export tile {}", index + 1)),
        }
    }

    /// Puts what `store` kept of a region of a tile, the `index`th, in the
    /// pipeline. `next` is the region this pass loads after it, which a
    /// staged store starts reading.
    fn load_kept(
        &self,
        store: &TileStore<'_>,
        index: usize,
        region: (ExportTile, TileRegion),
        next: Option<(ExportTile, TileRegion)>,
    ) -> Result<()> {
        let [.., upload] = store.stored().clock_names();
        self.clock
            .time(upload, || {
                store.write_tile(self.pipeline, self.queue, region, next)
            })
            .with_context(|| {
                format!(
                    "upload the {} of tile {}",
                    store.stored().label(),
                    index + 1
                )
            })
    }
}

/// Fills a store with the tiles one pass renders. A tile's texels are read back while the next
/// one renders. Where they cannot be stored (the staging file's storage is full, say) the store
/// is dropped, and the export goes on without it ([`StoredImage::without`]).
struct StoreFill<'a> {
    store: Option<TileStore<'a>>,
    pending: Option<(ExportTile, usize, PendingSceneReadback)>,
}

impl<'a> StoreFill<'a> {
    fn new(store: Option<TileStore<'a>>) -> Self {
        Self {
            store,
            pending: None,
        }
    }

    /// The part of `tile` [`Self::keep_tile`] reads back.
    fn region(&self, tile: ExportTile) -> Option<TileRegion> {
        self.store.as_ref().map(|store| store.owned_region(tile))
    }

    /// Starts reading back `tile`, the `index`th, whose passes were just submitted, and stores
    /// the one before it.
    fn keep_tile(
        &mut self,
        inputs: &ExportTileInputs<'_>,
        tile: ExportTile,
        index: usize,
        watch_gpu: &mut impl FnMut(Duration) -> bool,
    ) -> Result<()> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        let region = store.owned_region(tile);
        let readback = inputs
            .pipeline
            .begin_tile_image_readback(
                inputs.device,
                inputs.queue,
                store.image(),
                region.origin,
                region.extent,
            )
            .with_context(|| {
                format!(
                    "queue {} readback of tile {}",
                    store.stored().label(),
                    index + 1
                )
            })?;
        let previous = self.pending.replace((tile, index, readback));
        self.store_tile(inputs, previous, watch_gpu)
    }

    /// Stores the last tile and waits until every one is written.
    fn finish(
        mut self,
        inputs: &ExportTileInputs<'_>,
        watch_gpu: &mut impl FnMut(Duration) -> bool,
    ) -> Result<Option<TileStore<'a>>> {
        let last = self.pending.take();
        self.store_tile(inputs, last, watch_gpu)?;
        let Some(mut store) = self.store else {
            return Ok(None);
        };
        let label = store.stored().label();
        let [_, wait, _] = store.stored().clock_names();
        match inputs.clock.time(wait, || store.finish_writes()) {
            Ok(Some(writing)) => calibraw_core::diagnostics::record(format!(
                "Export {label} written in {:.3}s on its own thread",
                writing.as_secs_f64()
            )),
            Ok(None) => {}
            Err(error) => {
                calibraw_core::diagnostics::record(format!(
                    "Export {label} could not be staged ({error}); {}",
                    store.stored().without()
                ));
                return Ok(None);
            }
        }
        Ok(Some(store))
    }

    /// Stores the texels `readback` reads of a tile.
    fn store_tile(
        &mut self,
        inputs: &ExportTileInputs<'_>,
        readback: Option<(ExportTile, usize, PendingSceneReadback)>,
        watch_gpu: &mut impl FnMut(Duration) -> bool,
    ) -> Result<()> {
        let (Some(store), Some((tile, index, readback))) = (&mut self.store, readback) else {
            return Ok(());
        };
        let [clock_name, ..] = store.stored().clock_names();
        let stored = inputs.clock.time(clock_name, || {
            store_tile_image(store, inputs.device, watch_gpu, tile, index, readback)
        })?;
        if !stored {
            self.store = None;
            self.pending = None;
        }
        Ok(())
    }
}

/// Notes in the diagnostics file that `stage` starts tile `index`, with the
/// padded size the GPU renders it at. Written for every tile (`trace`, not
/// `record`), so after a crash the last one shows what was running.
fn trace_export_tile(
    stage: &str,
    index: usize,
    plan: &TilePlan,
    tile: crate::pipeline::ExportTile,
) {
    calibraw_core::diagnostics::trace(format!(
        "Export step: {stage} tile {}/{} (padded {}x{} px)",
        index + 1,
        plan.tile_count(),
        tile.padded_width,
        tile.padded_height
    ));
}

/// Stores the texels of tile `index`, which `readback` reads. Returns whether they were stored,
/// which they are not when the staging file cannot be written.
fn store_tile_image(
    store: &mut TileStore<'_>,
    device: &wgpu::Device,
    watch_gpu: &mut impl FnMut(Duration) -> bool,
    tile: crate::pipeline::ExportTile,
    index: usize,
    readback: PendingSceneReadback,
) -> Result<bool> {
    // The first tile's scene is summarized for the diagnostics: an export that
    // comes out black shows there whether the RAW stage already left nothing.
    let label = store.stored().label();
    let rgba32 = store.texel_bytes() == 16;
    let mut summary = ValueSummary::default();
    let stored = readback
        .finish(device, GpuWait::Watched(watch_gpu), |rows| {
            if index == 0 && rgba32 {
                for row in 0..rows.height() {
                    for texel in rows.row(row).chunks_exact(16) {
                        summary.extend(texel[..12].chunks_exact(4).map(|channel| {
                            f32::from_le_bytes([channel[0], channel[1], channel[2], channel[3]])
                        }));
                    }
                }
            }
            store.store_tile(tile, &rows)
        })
        .with_context(|| format!("read the {label} of tile {}", index + 1))?;
    if let Err(error) = stored {
        calibraw_core::diagnostics::record(format!(
            "Export {label} of tile {} could not be staged ({error:#}); {}",
            index + 1,
            store.stored().without()
        ));
        return Ok(false);
    }
    if index == 0 && rgba32 {
        calibraw_core::diagnostics::record(format!("Export {label} of tile 1: RGB {summary}"));
    }
    Ok(true)
}

/// Records the whole-image tone statistics of the tone prepass, which every
/// tile's tone response reads: degenerate ones render the whole export black.
fn record_tone_statistics(pipeline: &RawGpuPipeline, device: &wgpu::Device, queue: &wgpu::Queue) {
    match pipeline.read_tone_statistics(device, queue) {
        Ok([p005, p05, p50, p95, p995, spread, count, _]) => {
            calibraw_core::diagnostics::record(format!(
                "Export tone statistics: EV percentiles 0.5/5/50/95/99.5 = {p005:?}/{p05:?}/{p50:?}/{p95:?}/{p995:?} spread={spread:?} pixels={count:?}"
            ))
        }
        Err(error) => calibraw_core::diagnostics::record(format!(
            "Export tone statistics could not be read: {error:#}"
        )),
    }
}

/// The range, mean and non-finite count of some channel values, for the
/// diagnostics.
#[derive(Default)]
struct ValueSummary {
    finite: u64,
    nonfinite: u64,
    minimum: f32,
    maximum: f32,
    sum: f64,
}

impl ValueSummary {
    fn of(values: impl Iterator<Item = f32>) -> Self {
        let mut summary = Self::default();
        summary.extend(values);
        summary
    }

    fn extend(&mut self, values: impl Iterator<Item = f32>) {
        for value in values {
            if !value.is_finite() {
                self.nonfinite += 1;
                continue;
            }
            if self.finite == 0 {
                (self.minimum, self.maximum) = (value, value);
            } else {
                self.minimum = self.minimum.min(value);
                self.maximum = self.maximum.max(value);
            }
            self.finite += 1;
            self.sum += f64::from(value);
        }
    }
}

impl std::fmt::Display for ValueSummary {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mean = if self.finite == 0 {
            f64::NAN
        } else {
            self.sum / self.finite as f64
        };
        write!(
            formatter,
            "min={:?} max={:?} mean={mean:.6} values={} nonfinite={}",
            self.minimum, self.maximum, self.finite, self.nonfinite
        )
    }
}

/// Watches an export's GPU readbacks: they wait as long as the export is not cancelled, and
/// each further second past [`SLOW_GPU_WAIT`] is reported.
pub(super) fn export_gpu_watcher<'a>(
    events: &'a mpsc::Sender<ExportEvent>,
    cancellation: &'a AtomicBool,
) -> impl FnMut(Duration) -> bool + 'a {
    let mut reported_wait_seconds = 0;
    move |waited| {
        if waited >= SLOW_GPU_WAIT && waited.as_secs() != reported_wait_seconds {
            reported_wait_seconds = waited.as_secs();
            let _ = events.send(ExportEvent::WaitingForGpu { waited });
        }
        !cancellation.load(Ordering::Acquire)
    }
}

/// Tells the export's owner that `step` has `completed` of `total` units done.
pub(super) fn report_export_step(
    events: &mpsc::Sender<ExportEvent>,
    step: ExportStep,
    completed: usize,
    total: usize,
) {
    let _ = events.send(ExportEvent::Step(ExportStepProgress {
        step,
        completed,
        total,
    }));
}

fn report_completed_export_tile(
    events: &mpsc::Sender<ExportEvent>,
    completed_tiles: &mut usize,
    total_tiles: usize,
    first_progress_logged: &mut bool,
    export_started: Instant,
    rgb: &[f32],
) {
    *completed_tiles += 1;
    if !*first_progress_logged {
        *first_progress_logged = true;
        calibraw_core::diagnostics::record(format!(
            "First export tile completed after {:.3}s; pipelined GPU readback is active; display-linear RGB {}",
            export_started.elapsed().as_secs_f64(),
            ValueSummary::of(rgb.iter().copied()),
        ));
    }
    let _ = events.send(ExportEvent::Progress {
        completed_tiles: *completed_tiles,
        total_tiles,
    });
}

/// The mask atlas edge of an export tile `padded` pixels across in a photo of
/// `image` pixels: the tile and the masks' raster margin around it, or the
/// default edge without masks.
pub(super) fn export_tile_mask_atlas_edge(
    masks: &MaskStack,
    image: [u32; 2],
    padded: [u32; 2],
) -> u32 {
    if masks.masks.is_empty() {
        return mask_atlas_edge();
    }
    let margin = masks.raster_margin_pixels(image[0], image[1]);
    export_mask_atlas_edge(
        padded[0].saturating_add(margin.saturating_mul(2)),
        padded[1].saturating_add(margin.saturating_mul(2)),
    )
}

/// Bytes of a texel of the largest scene texture format, RGBA32F.
const LARGEST_SCENE_TEXEL_BYTES: u32 = 16;

/// Largest edge of an export tile with its halo, which bounds the GPU memory
/// of one tile: a 1024 px core with a 768 px halo, or a larger core with a
/// smaller halo.
pub(super) const MAX_PADDED_TILE_EDGE: u32 = 1024 + 2 * 768;

/// Largest export tile core: the one the narrowest halo leaves.
const MAX_TILE_CORE: u32 = MAX_PADDED_TILE_EDGE - 2 * MIN_EXPORT_TILE_HALO;

/// Bytes of the source band an export holds: a fixed amount on a computer, and
/// on a phone or tablet the 64 MiB the 384 MiB GPU floor allows, scaled like
/// the export tile whose rows it holds.
fn max_export_band_bytes() -> u64 {
    crate::pipeline::scale_with_mobile_export_tile(MAX_EXPORT_BAND_BYTES)
}

/// Most source rows, aligned to the tone-guide grid, a band of a
/// `source_width` px wide photo may hold.
pub(super) fn max_export_band_rows(source_width: u32) -> Result<u32> {
    let bytes_per_source_row = u64::from(source_width)
        .checked_mul(3)
        .and_then(|value| value.checked_mul(std::mem::size_of::<f32>() as u64))
        .context("export source-band row size overflow")?;
    anyhow::ensure!(bytes_per_source_row > 0, "export source width is zero");
    let maximum_rows =
        (max_export_band_bytes() / bytes_per_source_row).min(u64::from(u32::MAX)) as u32;
    Ok(maximum_rows - maximum_rows % TONE_GUIDE_CELL_SIZE)
}

fn validate_tile_spec(spec: TileSpec) -> Result<()> {
    let maximum_core = MAX_TILE_CORE;
    let scale = TONE_GUIDE_CELL_SIZE;
    anyhow::ensure!(
        (64..=maximum_core).contains(&spec.core_edge),
        "export tile core must be between 64 and {maximum_core} pixels"
    );
    anyhow::ensure!(
        (MIN_EXPORT_TILE_HALO..=EXPORT_TILE_HALO).contains(&spec.halo),
        "export halo must be between {MIN_EXPORT_TILE_HALO} and {EXPORT_TILE_HALO} pixels"
    );
    anyhow::ensure!(
        spec.core_edge.is_multiple_of(scale) && spec.halo.is_multiple_of(scale),
        "export tile core and halo must align to the global tone-guide grid"
    );
    let padded_edge = spec
        .core_edge
        .checked_add(spec.halo.checked_mul(2).context("export halo overflow")?)
        .context("padded export tile overflow")?;
    anyhow::ensure!(
        padded_edge <= MAX_PADDED_TILE_EDGE,
        "export tile must be at most {MAX_PADDED_TILE_EDGE} pixels across with its halo"
    );
    Ok(())
}

pub(super) fn bounded_tile_spec(mut spec: TileSpec, source_width: u32) -> Result<TileSpec> {
    // A wide halo takes its room from the core, so one tile never needs more
    // GPU memory than MAX_PADDED_TILE_EDGE allows.
    let core_room = MAX_PADDED_TILE_EDGE.saturating_sub(spec.halo.saturating_mul(2));
    spec.core_edge = spec
        .core_edge
        .min(core_room - core_room % TONE_GUIDE_CELL_SIZE);
    validate_tile_spec(spec)?;
    let aligned_rows = max_export_band_rows(source_width)?.min(spec.core_edge);
    anyhow::ensure!(
        aligned_rows >= 64,
        "the source image is too wide for the bounded export memory budget"
    );
    spec.core_edge = spec.core_edge.min(aligned_rows);
    validate_tile_spec(spec)?;
    Ok(spec)
}

pub(super) fn tile_mask_source_region(
    masks: &MaskStack,
    tile_origin_x: i32,
    tile_origin_y: i32,
    tile_width: u32,
    tile_height: u32,
    full_width: u32,
    full_height: u32,
) -> [u32; 4] {
    let full_width = full_width.max(1);
    let full_height = full_height.max(1);
    let margin = i64::from(masks.raster_margin_pixels(full_width, full_height));
    let x0 = (i64::from(tile_origin_x) - margin).clamp(0, i64::from(full_width - 1));
    let y0 = (i64::from(tile_origin_y) - margin).clamp(0, i64::from(full_height - 1));
    let x1 = (i64::from(tile_origin_x) + i64::from(tile_width) + margin)
        .clamp(x0 + 1, i64::from(full_width));
    let y1 = (i64::from(tile_origin_y) + i64::from(tile_height) + margin)
        .clamp(y0 + 1, i64::from(full_height));
    [x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32]
}

/// The mask region `tile` of a `full`-sized photo reads and its extent in a mask atlas of `edge`
/// pixels.
fn tile_mask_region(
    masks: &MaskStack,
    tile: ExportTile,
    full: [u32; 2],
    edge: u32,
) -> TileMaskRegion {
    let region = tile_mask_source_region(
        masks,
        tile.global_origin_x,
        tile.global_origin_y,
        tile.padded_width,
        tile.padded_height,
        full[0],
        full[1],
    );
    (region, mask_region_texture_extent(region, edge))
}

/// The masks an export of `region` of the photo reads: every tile's in each map prepass
/// `params` runs, and those of the final tiles again.
fn tile_mask_plan(
    plan: &TilePlan,
    masks: &MaskStack,
    params: &GpuParams,
    region: NativeRect,
    atlas_edge: u32,
) -> TileMaskPlan {
    let (defocus_map, glow_map) = params.export_map_prepasses();
    let prepasses = u32::from(defocus_map) + u32::from(glow_map);
    TileMaskPlan {
        layers: (0..masks.masks.len().min(MAX_LOCAL_MASKS))
            .filter(|layer| params.reads_mask_layer(*layer))
            .collect(),
        regions: plan
            .tiles
            .iter()
            .map(|tile| {
                let full = [plan.full_width, plan.full_height];
                tile_mask_region(masks, *tile, full, atlas_edge)
            })
            .collect(),
        reads: plan
            .tiles
            .iter()
            .map(|tile| prepasses + u32::from(core_rect(*tile).intersect(region).is_some()))
            .collect(),
    }
}

/// Rasterizes `region` of the masks a render of `params` reads
/// ([`GpuParams::reads_mask_layer`]) and uploads them to the mask atlas.
/// Each layer is rasterized into `bits`, which the caller keeps for its next
/// tile: a new buffer of this size costs a phone its page faults, more than
/// a radial shape takes to draw.
#[allow(clippy::too_many_arguments)]
pub(super) fn upload_mask_atlas(
    pipeline: &RawGpuPipeline,
    queue: &wgpu::Queue,
    masks: &MaskStack,
    params: &GpuParams,
    image_width: u32,
    image_height: u32,
    region: [u32; 4],
    lens_geometry: Option<&LensGeometryMap>,
    bits: &mut Vec<u16>,
) -> Result<()> {
    let edge = pipeline.mask_atlas_edge();
    let extent = mask_region_texture_extent(region, edge);
    let layers = masks.masks.len().min(MAX_LOCAL_MASKS);
    if !(0..layers).any(|layer| params.reads_mask_layer(layer)) {
        return Ok(());
    }
    // Cropped once for every layer.
    let cropped = masks.region(region, [image_width, image_height]);
    for layer in (0..layers).filter(|layer| params.reads_mask_layer(*layer)) {
        cropped.rasterize_layer_f16_into(layer, extent, lens_geometry, bits);
        pipeline
            .update_mask_layer_region(queue, layer, extent[0], extent[1], bits)
            .with_context(|| format!("upload local-mask layer {}", layer + 1))?;
    }
    Ok(())
}
