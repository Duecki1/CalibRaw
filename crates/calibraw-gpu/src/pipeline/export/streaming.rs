//! Rendering tiles and streaming them to the encoder in row bands.

use super::*;
use crate::pipeline::ExportTile;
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
    let total_tiles = plan
        .tiles
        .iter()
        .filter(|tile| core_rect(**tile).intersect(region).is_some())
        .count();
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
    let pipeline_started = Instant::now();
    let export_mask_edge = export_tile_mask_atlas_edge(
        masks,
        [raw.width, raw.height],
        [first.padded_width, first.padded_height],
    );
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
    let mask_ahead = RefCell::new(MaskAhead::default());
    let probe = super::diagnostics::ExportProbe::requested()?;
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
    let raw_stage_store = if probe.is_some() || first_params.needs_export_tone_prepass() {
        if let Some(timing) = &gpu_timing {
            timing.phase("tone prepass");
        }
        let available = calibraw_core::system_memory::available_memory_bytes();
        let reuse_scene = crate::pipeline::gpu_working_set_is_limited()
            || (first_params.has_export_map_prepass()
                && available.is_some()
                && crate::memory::uses_system_memory(device));
        let store = reuse_scene
            .then(|| {
                RawStageStore::new(
                    &plan,
                    tile_pipeline.scene_texel_bytes(),
                    memory,
                    available,
                    staging_output,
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
                .upload(tile, index, next, &mut tile_scratch)?
                .with_global_tone_histogram_bounds(
                    tile.core_x,
                    tile.core_y,
                    tile.core_width,
                    tile.core_height,
                );
            tile_inputs.load_scene(tile, index, next, &params, raw_stage_store.as_ref())?;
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
    // the image's edges.
    if tile_pipeline
        .begin_export_styled_glow(queue, device, &first_params)
        .context("prepare the Glow's full-image map")?
    {
        if let Some(timing) = &gpu_timing {
            timing.phase("Glow map prepass");
        }
        let glow_started = Instant::now();
        report_export_step(events, ExportStep::GlowMap, 0, plan.tile_count());
        for (index, tile) in plan.tiles.iter().copied().enumerate() {
            ensure_export_not_cancelled(cancellation)?;
            trace_export_tile("Glow map", index, &plan, tile);
            let next = plan.tiles.get(index + 1).copied();
            let params = tile_inputs
                .upload(tile, index, next, &mut tile_scratch)?
                .with_global_tone_histogram_bounds(
                    tile.core_x,
                    tile.core_y,
                    tile.core_width,
                    tile.core_height,
                );
            tile_inputs.load_scene(tile, index, next, &params, raw_stage_store.as_ref())?;
            clock.time("Glow map passes", || {
                tile_pipeline.accumulate_export_styled_glow_tile(queue, device, &params);
            });
            report_export_step(events, ExportStep::GlowMap, index + 1, plan.tile_count());
        }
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
            let next = plan.tiles[global_index + 1..]
                .iter()
                .copied()
                .find(|next| core_rect(*next).intersect(region).is_some());
            let params = tile_inputs.upload(tile, global_index, next, &mut tile_scratch)?;
            let raw_needed = tile_pipeline.export_raw_needed_scene(&params, part);
            tile_inputs.load_scene_bounded(
                tile,
                global_index,
                next,
                &params,
                raw_stage_store.as_ref(),
                raw_needed,
            )?;
            clock.time("final passes", || {
                tile_pipeline.dispatch_export_region_from_scene(queue, device, &params, Some(part));
            });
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
        mut raw_stage_store: Option<RawStageStore<'m>>,
        events: &mpsc::Sender<ExportEvent>,
        cancellation: &AtomicBool,
        watch_gpu: &mut impl FnMut(Duration) -> bool,
    ) -> Result<Option<RawStageStore<'m>>> {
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
        let mut pending_scene = None;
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
            let needed_scene = Some(if let Some(store) = raw_stage_store.as_ref() {
                let region = store.owned_region(tile);
                [
                    region.origin[0],
                    region.origin[1],
                    region.extent[0],
                    region.extent[1],
                ]
            } else {
                [
                    tile.local_core_x,
                    tile.local_core_y,
                    tile.core_width,
                    tile.core_height,
                ]
            });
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
                        needed_scene,
                    )
                })
                .with_context(|| format!("apply Remove to tone-analysis tile {}", index + 1))?;
            if let Some(store) = &mut raw_stage_store {
                let region = store.owned_region(tile);
                let readback = tile_pipeline
                    .begin_scene_region_readback(device, queue, region.origin, region.extent)
                    .with_context(|| format!("queue RAW-stage readback of tile {}", index + 1))?;
                // The previous tile's texels are read while this tile renders.
                if let Some((previous, previous_index, readback)) =
                    pending_scene.replace((tile, index, readback))
                {
                    let stored = clock.time("kept scene readback", || {
                        store_raw_stage_tile(
                            store,
                            device,
                            watch_gpu,
                            previous,
                            previous_index,
                            readback,
                        )
                    })?;
                    if !stored {
                        raw_stage_store = None;
                        pending_scene = None;
                    }
                }
            }
            report_export_step(events, ExportStep::ToneAnalysis, index + 1, total_tiles);
        }
        if let (Some(store), Some((tile, index, readback))) =
            (&mut raw_stage_store, pending_scene.take())
        {
            let stored = clock.time("kept scene readback", || {
                store_raw_stage_tile(store, device, watch_gpu, tile, index, readback)
            })?;
            if !stored {
                raw_stage_store = None;
            }
        }
        if let Some(store) = &mut raw_stage_store {
            match clock.time("kept scene write wait", || store.finish_writes()) {
                Ok(Some(writing)) => calibraw_core::diagnostics::record(format!(
                    "Export RAW-stage scene written in {:.3}s on its own thread",
                    writing.as_secs_f64()
                )),
                Ok(None) => {}
                Err(error) => {
                    calibraw_core::diagnostics::record(format!(
                        "Export RAW-stage scene could not be staged ({error}); later tiles compute the RAW stage again"
                    ));
                    raw_stage_store = None;
                }
            }
        }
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
    /// `next` is the tile this pass uploads after it, whose masks start
    /// rasterizing now.
    pub(super) fn upload(
        &self,
        tile: ExportTile,
        index: usize,
        next: Option<ExportTile>,
        scratch: &mut LoadedRaw,
    ) -> Result<GpuParams> {
        let (raw, masks) = (self.raw, self.masks);
        // The tile is extracted either way: its parameters come from it.
        self.clock.time("tile extraction", || {
            extract_padded_tile_into(raw, tile, scratch);
        });
        if !self.raw_stage_kept {
            self.clock
                .time("RAW upload", || {
                    self.pipeline.upload_raw_tile(self.queue, scratch)
                })
                .with_context(|| format!("upload export tile {}", index + 1))?;
        }
        let (mask_region, mask_extent) = self.mask_region(tile);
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
            (mask_region, mask_extent),
            next.map(|next| self.mask_region(next)),
        )?;
        Ok(params)
    }

    /// The mask region `tile` reads and its extent in the mask atlas.
    fn mask_region(&self, tile: ExportTile) -> TileMaskRegion {
        let region = tile_mask_source_region(
            self.masks,
            tile.global_origin_x,
            tile.global_origin_y,
            tile.padded_width,
            tile.padded_height,
            self.raw.width,
            self.raw.height,
        );
        (
            region,
            mask_region_texture_extent(region, self.pipeline.mask_atlas_edge()),
        )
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
        store: Option<&RawStageStore<'_>>,
    ) -> Result<()> {
        self.load_scene_bounded(tile, index, next, params, store, None)
    }

    fn load_scene_bounded(
        &self,
        tile: ExportTile,
        index: usize,
        next: Option<ExportTile>,
        params: &GpuParams,
        store: Option<&RawStageStore<'_>>,
        needed_scene: Option<[u32; 4]>,
    ) -> Result<()> {
        match store {
            Some(store) => self
                .clock
                .time("kept scene upload", || {
                    store.write_tile(self.pipeline, self.queue, tile, next)
                })
                .with_context(|| format!("upload the RAW-stage scene of tile {}", index + 1)),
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

/// Stores the RAW-stage texels of tile `index`, which `readback` reads. Returns whether they
/// were stored: when the staging file cannot be written (its storage is full, say) the export
/// drops the store and computes the RAW stage again for every later tile.
fn store_raw_stage_tile(
    store: &mut RawStageStore<'_>,
    device: &wgpu::Device,
    watch_gpu: &mut impl FnMut(Duration) -> bool,
    tile: crate::pipeline::ExportTile,
    index: usize,
    readback: crate::pipeline::PendingSceneReadback,
) -> Result<bool> {
    // The first tile's scene is summarized for the diagnostics: an export that
    // comes out black shows there whether the RAW stage already left nothing.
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
        .with_context(|| format!("read the RAW-stage scene of tile {}", index + 1))?;
    if let Err(error) = stored {
        calibraw_core::diagnostics::record(format!(
            "Export RAW-stage scene of tile {} could not be staged ({error:#}); later tiles compute the RAW stage again",
            index + 1
        ));
        return Ok(false);
    }
    if index == 0 && rgba32 {
        calibraw_core::diagnostics::record(format!(
            "Export RAW-stage scene of tile 1: RGB {summary}"
        ));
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
