use super::{
    effect_programs::EffectSet, layout_contract_tests::composed_production_modules,
    processing_work_format, shader_manager::ShaderManager, shaders, work_shader_source, GpuParams,
    GpuProgramPrewarm, PipelineOptions, ProcessingQuality, RawGpuPipeline,
    COLOR_DENOISE_ENTRY_POINTS, DETAIL_PYRAMID_LEVELS,
};
use crate::pipeline::{
    build_proxy, AiDenoisedImage, CameraColorModel, CameraProfile, CameraProfileChoice,
    CameraWhiteBalanceModel, CfaKind, CompactPixelMap, ExposureParams, LinearSampleFormat,
    LoadedRaw, MaskEffect, MaskStack, ProfileColor, ProxySpec, RasterClipping, SensorSaturation,
};
use rayon::prelude::*;

/// Validates a composed WGSL module with Naga and, when `CALIBRAW_SPIRV_VAL`
/// is set, emits and validates Vulkan SPIR-V for every entry point.
fn validate_module(
    label: &str,
    file_name: &str,
    quality: ProcessingQuality,
    effects: EffectSet,
    module: &naga::Module,
) {
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(module)
    .unwrap_or_else(|error| {
        panic!(
            "{label} did not validate with effects {:#x}: {error}",
            effects.bits()
        )
    });
    if let Some(validator) = std::env::var_os("CALIBRAW_SPIRV_VAL") {
        for entry in &module.entry_points {
            validate_vulkan_entry(&validator, module, &info, entry).unwrap_or_else(|error| {
                panic!(
                    "{file_name} / {} ({quality:?}, effects {:#x}): {error:#}",
                    entry.name,
                    effects.bits()
                )
            });
        }
    }
}

fn validate_vulkan_entry(
    validator: &std::ffi::OsStr,
    module: &naga::Module,
    info: &naga::valid::ModuleInfo,
    entry: &naga::EntryPoint,
) -> anyhow::Result<()> {
    use anyhow::Context;
    use naga::back::{pipeline_constants, spv};
    use naga::proc::BoundsCheckPolicy;

    let pipeline = spv::PipelineOptions {
        shader_stage: entry.stage,
        entry_point: entry.name.clone(),
    };
    let (module, info) = pipeline_constants::process_overrides(
        module,
        info,
        Some((entry.stage, &entry.name)),
        &Default::default(),
    )?;

    // Match the language versions selected by wgpu-hal's Vulkan adapter.
    for (target, lang_version) in [
        ("vulkan1.0", (1, 0)),
        ("vulkan1.1", (1, 3)),
        ("vulkan1.2", (1, 5)),
        ("vulkan1.3", (1, 6)),
    ] {
        // wgpu inserts resource checks on adapters without hardware robustness.
        for resource_bounds in [BoundsCheckPolicy::Restrict, BoundsCheckPolicy::Unchecked] {
            let options = spv::Options {
                lang_version,
                bounds_check_policies: naga::proc::BoundsCheckPolicies {
                    index: BoundsCheckPolicy::Restrict,
                    buffer: resource_bounds,
                    image_load: resource_bounds,
                    ..Default::default()
                },
                ..Default::default()
            };
            let words = spv::write_vec(&module, &info, &options, Some(&pipeline))
                .with_context(|| format!("emit SPIR-V for {target}"))?;
            run_spirv_val(validator, target, &words)
                .with_context(|| format!("{target}, resource bounds {resource_bounds:?}"))?;
        }
    }
    Ok(())
}

fn run_spirv_val(validator: &std::ffi::OsStr, target: &str, words: &[u32]) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new(validator)
        .args(["--target-env", target, "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("start {validator:?} for {target}"))?;
    let write_result = child
        .stdin
        .as_mut()
        .expect("piped stdin")
        .write_all(bytemuck::cast_slice(words));
    let output = child.wait_with_output()?;
    anyhow::ensure!(
        output.status.success(),
        "spirv-val ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    write_result?;
    Ok(())
}

fn validate_production_quality(quality: ProcessingQuality) {
    let composed = composed_production_modules();
    let matching: Vec<_> = composed
        .entries
        .iter()
        .zip(composed.meta.iter())
        .filter(|(_, (entry_quality, _))| *entry_quality == quality)
        .collect();
    assert_eq!(
        matching.len(),
        shaders::ALL_ENTRY_SHADERS.len(),
        "composed_production_modules must cover every entry shader for {quality:?}"
    );
    matching
        .into_par_iter()
        .for_each(|((label, module), (_, file_name))| {
            validate_module(label, file_name, quality, EffectSet::all(), module);
        });
}

#[test]
fn compute_shaders_validate() {
    validate_production_quality(ProcessingQuality::Preview);
    // The programs compiled per effect set (`effect_programs`): no effect,
    // and each effect alone.
    let shader = shaders::CREATIVE_EFFECTS_ENTRY;
    let format = processing_work_format(ProcessingQuality::Preview);
    let cfa_kind = shader.sensor.unwrap_or(CfaKind::Bayer);
    let module_text = shader.source.module_text();
    let text = if shader.work_format {
        work_shader_source(&module_text, format).unwrap()
    } else {
        std::borrow::Cow::Borrowed(module_text.as_ref())
    };
    let mut effect_sets = Vec::with_capacity(1 + MaskEffect::ALL.len());
    effect_sets.push(EffectSet::from_effects([]));
    effect_sets.extend(
        MaskEffect::ALL
            .into_iter()
            .map(|effect| EffectSet::from_effects([effect])),
    );
    effect_sets.into_par_iter().for_each_init(
        || ShaderManager::new(format, cfa_kind).unwrap(),
        |manager, effects| {
            let module = manager
                .compose_naga_module(
                    text.as_ref(),
                    shader.source.file_name,
                    effects.shader_defs(),
                )
                .unwrap_or_else(|error| {
                    panic!(
                        "{} did not compose with effects {:#x}: {error:#}",
                        shader.label,
                        effects.bits()
                    )
                });
            validate_module(
                shader.label,
                shader.source.file_name,
                ProcessingQuality::Preview,
                effects,
                &module,
            );
        },
    );
}

#[test]
fn high_quality_shaders_validate() {
    validate_production_quality(ProcessingQuality::High);
}

fn tone_consistency_scene(width: u32, height: u32) -> LoadedRaw {
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let u = (x as f32 + 0.5) / width as f32;
            let v = (y as f32 + 0.5) / height as f32;
            let wave = (u * std::f32::consts::TAU * 5.0).sin() * 0.65
                + (v * std::f32::consts::TAU * 3.0).cos() * 0.45;
            let checker = if ((x / 37) + (y / 29)).is_multiple_of(2) {
                -0.85
            } else {
                0.85
            };
            let ev = -6.5 + 10.5 * u + wave + checker;
            let luma = 0.18 * ev.exp2();
            rgb.extend_from_slice(&[
                luma * (0.82 + 0.28 * v),
                luma * (0.90 + 0.18 * u),
                luma * (0.76 + 0.24 * (1.0 - v)),
            ]);
        }
    }
    LoadedRaw::from_scene_linear_rec2020(width, height, rgb).unwrap()
}

fn highlight_consistency_raw(width: u32, height: u32) -> LoadedRaw {
    let mut colors = Vec::with_capacity((width * height) as usize);
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let physical = match (x % 2, y % 2) {
                (0, 0) => 0,
                (1, 0) => 1,
                (0, 1) => 3,
                _ => 2,
            };
            colors.push(physical);
            let logical = usize::from(if physical == 3 { 1 } else { physical });
            let mut value = [0.82_f32, 0.57, 0.34][logical];
            if (width / 3..2 * width / 3).contains(&x)
                && (height / 3..2 * height / 3).contains(&y)
                && (logical == 0 || logical == 2)
            {
                value = 1.0;
            }
            pixels.push((value * 10_000.0).round() as u16);
        }
    }
    LoadedRaw {
        width,
        height,
        source_extent: [width, height],
        camera_make: "Test".to_owned(),
        camera_model: "Highlight consistency".to_owned(),
        lens_make: String::new(),
        lens_model: String::new(),
        makernote_lens_model: String::new(),
        focal_length: 0.0,
        aperture: 0.0,
        focus_distance: 0.0,
        capture_metadata: Default::default(),
        cfa_kind: CfaKind::Bayer,
        raw_pixels: pixels.into(),
        binned_sensor: None,
        scene_linear_raster: None,
        raster_clipping: crate::pipeline::RasterClipping::None,
        scene_referred_raster: false,
        color_indices: CompactPixelMap::dense(width, height, colors),
        wb_coeffs: [1.45, 1.0, 0.72, 1.0],
        profile_color: std::sync::Arc::new(crate::pipeline::ProfileColor {
            cam_to_srgb: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            camera_profile: CameraProfile::default(),
            profile_choice: CameraProfileChoice::EmbeddedMatrix,
            white_balance_model: None,
        }),
        color_source: None,
        black_levels: [0.0; 4],
        black_levels_per_pixel: CompactPixelMap::repeating(width, height, 1, 1, vec![0.0]),
        white_levels: [10_000.0; 4],
        sensor_saturation: SensorSaturation::AT_WHITE,
        noise_profile: crate::pipeline::NoiseProfile::default(),
        available_camera_profiles: Vec::new(),
        lens_geometry: None,
        embedded_lens_warp: None,
        lens_shading: None,
        lateral_chromatic_aberration: crate::pipeline::LateralChromaticAberration::NONE,
        capture_radius: crate::pipeline::FALLBACK_CAPTURE_RADIUS,
        ai_denoised: std::sync::Arc::new(std::sync::RwLock::new(None)),
        highlight_model_cache: Default::default(),
        highlight_source_identity: Default::default(),
        highlight_reference_source: true,
    }
}

/// Every named pass position holds the program it is named after; layouts
/// reused from program templates are taken from these positions.
fn assert_planned_programs(pipeline: &RawGpuPipeline) {
    let indices = &pipeline.indices;
    let entry = |index: usize| pipeline.passes[index].pipeline.entry.as_str();
    if pipeline.cfa_kind == CfaKind::Monochrome {
        assert_eq!(
            entry(indices.demosaic_start_index),
            "monochrome_passthrough"
        );
        assert_eq!(
            indices.demosaic_dual_end_index,
            indices.color_denoise_start_index
        );
    } else {
        assert_eq!(
            entry(indices.demosaic_dual_start_index + 1),
            "dual_smooth_detail"
        );
    }
    for (index, expected) in [
        (indices.highlight_pass_index, "highlight_reconstruct"),
        (
            indices.color_denoise_start_index,
            COLOR_DENOISE_ENTRY_POINTS[0],
        ),
        (indices.tone_prepare_pass_index, "tone_guide_prepare"),
        (indices.tone_blur_pass_index, "tone_guide_horizontal"),
        (indices.tone_reduce_pass_index, "tone_reduce_histogram"),
        (indices.adjustment_prepare_pass_index, "prepare_scene_node"),
        (indices.adjustment_tone_pass_index, "apply_scene_tone_node"),
        (
            indices.adjustment_local_tone_pass_index,
            "apply_local_scene_tone_node",
        ),
        (indices.detail_pyramid_start_index, "build_detail_level_0"),
        (
            indices.detail_pyramid_start_index + DETAIL_PYRAMID_LEVELS - 1,
            "build_detail_level_6",
        ),
        (
            indices.adjustment_effects_pass_index,
            "apply_scene_effects_node",
        ),
        (
            indices.adjustment_effects_copy_pass_index,
            "copy_scene_effects_node",
        ),
        (indices.mask_blur_start_index, "diffuse_mask_blur_0"),
        (indices.glow_prepare_pass_index, "prepare_glow_source"),
        (indices.glow_blur_start_index, "diffuse_glow_0"),
        (
            indices.pixelate_blocks_pass_index,
            "prepare_pixelate_blocks",
        ),
        (
            indices.adjustment_creative_pass_index,
            "apply_creative_effects",
        ),
        (indices.adjustment_render_pass_index, "apply_view_node"),
        (
            indices.image_light_accumulate_pass_index,
            "accumulate_image_lights",
        ),
        (
            indices.image_light_resolve_pass_index,
            "resolve_image_lights",
        ),
        (
            indices.image_light_blur_pass_index,
            "blur_image_lights_horizontal",
        ),
        (indices.raster_finish_pass_index, "raster_finish"),
        (indices.haze_accumulate_pass_index, "accumulate_haze"),
        (indices.haze_resolve_pass_index, "resolve_haze_airlight"),
        (indices.haze_end_index - 1, "smooth_haze_coefficients"),
        (
            indices.binned_highlight_pass_index,
            "binned_highlight_reconstruct",
        ),
        (
            indices.raster_highlight_pass_index,
            "raster_highlight_reconstruct",
        ),
        (indices.mask_denoise_start_index, "mask_denoise_step_1"),
        (indices.surface_start_index, "build_surface_level_0"),
        (
            indices.surface_start_index + DETAIL_PYRAMID_LEVELS,
            "apply_surface_node",
        ),
        (indices.surroundings_pass_index, "accumulate_surroundings"),
    ] {
        assert_eq!(entry(index), expected, "pass {index}");
    }
    assert_eq!(pipeline.passes.len(), indices.pass_count);
}

/// A drag starts on the reduced graph, then the fitted graph takes over
/// with a newer edit while the first edit's program is still outstanding.
#[test]
fn preview_scene_compilation_follows_the_latest_edit() -> anyhow::Result<()> {
    let Some((device, queue)) = request_test_device() else {
        eprintln!("Scene compilation check skipped: no headless wgpu adapter");
        return Ok(());
    };
    let raw = tone_consistency_scene(96, 96);
    let masks = MaskStack::default();
    let params = |exposure: ExposureParams| GpuParams::new(&exposure, &masks, &raw);
    let initial = params(ExposureParams::default());
    let options = PipelineOptions::new(ProcessingQuality::Preview);
    let fitted = RawGpuPipeline::new(&device, &queue, &raw, &initial, options)?;
    let template = fitted.program_template();
    let reduced =
        RawGpuPipeline::new(&device, &queue, &raw, &initial, options.programs(&template))?;
    let drag = params(ExposureParams {
        saturation: 20.0,
        ..Default::default()
    });
    let latest = params(ExposureParams {
        clarity: 30.0,
        ..Default::default()
    });
    let compile = reduced
        .program_template()
        .pending_edit_programs(&drag, &raw)
        .expect("the neutral preview did not need scene effects");
    drop(reduced);
    assert!(template.pending_edit_programs(&initial, &raw).is_none());
    let worker = std::thread::spawn(compile);
    let next = template
        .pending_edit_programs(&latest, &raw)
        .expect("saturation never compiles the clarity pyramid");
    worker.join().unwrap();
    assert!(template.pending_edit_programs(&drag, &raw).is_none());
    assert!(template.pending_edit_programs(&latest, &raw).is_some());
    std::thread::spawn(next).join().unwrap();
    assert!(template.pending_edit_programs(&latest, &raw).is_none());
    fitted.recompute(&queue, &device, &latest);
    let actual = fitted.read_output_region_blocking(&device, &queue, 0, 0, 96, 96)?;
    let direct = RawGpuPipeline::new(&device, &queue, &raw, &latest, options)?;
    direct.recompute(&queue, &device, &latest);
    let expected = direct.read_output_region_blocking(&device, &queue, 0, 0, 96, 96)?;
    assert!(actual == expected, "the preview must render the last edit");
    Ok(())
}

/// Builds and runs the whole graph for each sensor and pixel layout and
/// quality, so wgpu checks every entry shader against the Rust bind group
/// layouts it is given. Naga validation alone checks each shader in
/// isolation.
#[test]
fn pipelines_build_and_render_for_every_sensor_layout_and_quality() -> anyhow::Result<()> {
    const EDGE: u32 = 96;
    // Fujifilm X-Trans: R = 0, G = 1, B = 2.
    const XTRANS: [[u8; 6]; 6] = [
        [1, 1, 0, 1, 1, 2],
        [1, 1, 2, 1, 1, 0],
        [2, 0, 1, 0, 2, 1],
        [1, 1, 2, 1, 1, 0],
        [1, 1, 0, 1, 1, 2],
        [0, 2, 1, 2, 0, 1],
    ];
    let Some((device, queue, _)) = request_test_device_with_info() else {
        eprintln!("Pipeline construction check skipped: no headless wgpu adapter");
        return Ok(());
    };
    let bayer = highlight_consistency_raw(EDGE, EDGE);
    let mut xtrans = highlight_consistency_raw(EDGE, EDGE);
    xtrans.cfa_kind = CfaKind::XTrans;
    xtrans.color_indices = CompactPixelMap::dense(
        EDGE,
        EDGE,
        (0..EDGE * EDGE)
            .map(|index| XTRANS[((index / EDGE) % 6) as usize][((index % EDGE) % 6) as usize])
            .collect(),
    );
    let mut monochrome = highlight_consistency_raw(EDGE, EDGE);
    monochrome.cfa_kind = CfaKind::Monochrome;
    monochrome.color_indices = CompactPixelMap::repeating(EDGE, EDGE, 1, 1, vec![1]);
    monochrome.wb_coeffs = [1.0; 4];
    let raster = tone_consistency_scene(EDGE, EDGE);
    // A LinearRaw DNG's camera RGB, clipped at its white level.
    let mut camera_raster = raster.clone();
    let clipped: Vec<f32> = raster
        .scene_linear_raster()
        .unwrap()
        .iter()
        .map(|value| value.min(1.0))
        .collect();
    camera_raster.raster_clipping =
        RasterClipping::of_linear_raw(&clipped, LinearSampleFormat::Integer);
    camera_raster.scene_linear_raster = Some(clipped.into());
    camera_raster.wb_coeffs = [2.0, 1.0, 1.5, 1.0];
    camera_raster.profile_color = std::sync::Arc::new(ProfileColor {
        white_balance_model: Some(CameraWhiteBalanceModel {
            base_wb: camera_raster.wb_coeffs,
            cdesc: *b"RGBG",
            base_cct: 5000.0,
            color: CameraColorModel::Matrix {
                xyz_to_camera: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]],
            },
        }),
        ..ProfileColor::default()
    });
    assert!(camera_raster.is_camera_linear_raster() && camera_raster.raster_clipping.is_recorded());
    let binned = ProxySpec { max_edge: EDGE / 2 };
    let binned_bayer = build_proxy(&bayer, binned);
    let binned_xtrans = build_proxy(&xtrans, binned);
    let binned_monochrome = build_proxy(&monochrome, binned);
    let camera_raster_proxy = build_proxy(&camera_raster, binned);
    assert!(camera_raster_proxy.averaged_clipping().is_some());
    let prewarm = GpuProgramPrewarm::default();
    for raw in [
        &bayer,
        &xtrans,
        &monochrome,
        &raster,
        &camera_raster,
        &binned_bayer,
        &binned_xtrans,
        &binned_monochrome,
        &camera_raster_proxy,
    ] {
        let source = (raw.cfa_kind, raw.pixel_layout());
        let params = GpuParams::new(&ExposureParams::default(), &MaskStack::default(), raw);
        for quality in [ProcessingQuality::Preview, ProcessingQuality::High] {
            let pipeline = RawGpuPipeline::new_reusing(
                &device,
                &queue,
                raw,
                &params,
                PipelineOptions::new(quality),
                Some(&prewarm),
            )?;
            assert_planned_programs(&pipeline);
            pipeline.recompute(&queue, &device, &params);
            let rgba = pipeline
                .read_output_region_blocking(&device, &queue, 0, 0, raw.width, raw.height)?;
            assert_eq!(
                rgba.len(),
                (raw.width * raw.height * 4) as usize,
                "{source:?} {quality:?}"
            );
            assert!(
                rgba.chunks_exact(4).any(|pixel| pixel[..3] != [0, 0, 0]),
                "{source:?} {quality:?} rendered black"
            );
        }
    }
    // A later RAW dispatch must still find the cached X-Trans denoise
    // source after the output stage has written the detail pyramid.
    let bits = camera_raster
        .scene_linear_raster()
        .unwrap()
        .iter()
        .map(|&v| half::f16::from_f32(v).to_bits())
        .collect();
    xtrans.set_ai_denoised_image(AiDenoisedImage::new(EDGE, EDGE, bits)?)?;
    let exposure = ExposureParams {
        ai_denoise_enabled: true,
        texture: 35.0,
        ..ExposureParams::default()
    };
    let params = GpuParams::new(&exposure, &MaskStack::default(), &xtrans);
    let pipeline = RawGpuPipeline::new_reusing(
        &device,
        &queue,
        &xtrans,
        &params,
        PipelineOptions::new(ProcessingQuality::Preview),
        Some(&prewarm),
    )?;
    pipeline.recompute(&queue, &device, &params);
    let first = pipeline.read_output_region_blocking(&device, &queue, 0, 0, EDGE, EDGE)?;
    pipeline.recompute(&queue, &device, &params);
    let second = pipeline.read_output_region_blocking(&device, &queue, 0, 0, EDGE, EDGE)?;
    assert!(
        first == second,
        "rendering again changed the AI-denoised scene"
    );
    Ok(())
}

pub(super) fn request_test_device_with_info(
) -> Option<(wgpu::Device, wgpu::Queue, wgpu::AdapterInfo)> {
    let gpu = crate::request_headless_device(&crate::HeadlessDeviceRequest {
        label: "calibraw gpu test",
        adapter: crate::HeadlessAdapter::PreferredOrSoftware(
            wgpu::PowerPreference::HighPerformance,
        ),
        texture_dimension: wgpu::Limits::default().max_texture_dimension_2d,
    })
    .ok()?;
    eprintln!("TEST ADAPTER {:?}", gpu.adapter_info);
    Some((gpu.device, gpu.queue, gpu.adapter_info))
}

pub(super) fn request_test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    request_test_device_with_info().map(|(device, queue, _)| (device, queue))
}

/// X-Trans demosaicing matches darktable 5.6.1's Markesteijn 3-pass followed
/// by one colour-smoothing pass. The expected values come from a float64
/// transcription of `xtrans_markesteijn_interpolate` and `color_smoothing` on
/// the same mosaic, at two pixels of every photosite class whose interpolation
/// and median decisions are far from ties (float32 and float64 agree to 1e-6
/// over each pixel's 3x3 window). Dual demosaicing with a zero threshold keeps
/// the smoothed Markesteijn result unchanged.
#[test]
fn xtrans_demosaic_matches_darktable_markesteijn() -> anyhow::Result<()> {
    use crate::pipeline::DemosaicMode;
    const EDGE: u32 = 64;
    const XTRANS: [[u8; 6]; 6] = [
        [1, 1, 0, 1, 1, 2],
        [1, 1, 2, 1, 1, 0],
        [2, 0, 1, 0, 2, 1],
        [1, 1, 2, 1, 1, 0],
        [1, 1, 0, 1, 1, 2],
        [0, 2, 1, 2, 0, 1],
    ];
    // Camera RGB at [x, y] for a pattern shifted by one row and two columns.
    const EXPECTED: [([u32; 2], [f32; 3]); 12] = [
        // Greens in 2x2 blocks.
        ([25, 24], [0.422616, 0.503000, 0.558852]),
        ([26, 24], [0.485211, 0.568800, 0.606648]),
        // Blue in horizontal and vertical pairs.
        ([26, 25], [0.630919, 0.720059, 0.747638]),
        ([28, 25], [0.371757, 0.438279, 0.458000]),
        ([24, 24], [0.362937, 0.423748, 0.479600]),
        ([30, 24], [0.478411, 0.543242, 0.540026]),
        // Red in horizontal and vertical pairs.
        ([25, 25], [0.572883, 0.665245, 0.688345]),
        ([29, 25], [0.499989, 0.564743, 0.570395]),
        ([27, 24], [0.602551, 0.686140, 0.722831]),
        ([33, 24], [0.690196, 0.707821, 0.727531]),
        // Solitary greens.
        ([24, 25], [0.456051, 0.547200, 0.573974]),
        ([27, 25], [0.280478, 0.347000, 0.370100]),
    ];
    let Some((device, queue)) = request_test_device() else {
        eprintln!("X-Trans Markesteijn check skipped: no headless wgpu adapter");
        return Ok(());
    };
    let color = |x: u32, y: u32| XTRANS[(y as usize + 1) % 6][(x as usize + 2) % 6];
    let mut raw = highlight_consistency_raw(EDGE, EDGE);
    raw.cfa_kind = CfaKind::XTrans;
    raw.wb_coeffs = [1.0; 4];
    raw.color_indices = CompactPixelMap::dense(
        EDGE,
        EDGE,
        (0..EDGE * EDGE)
            .map(|index| color(index % EDGE, index / EDGE))
            .collect(),
    );
    // Integer texture that the reference reproduces exactly; white is 10000.
    for y in 0..EDGE {
        for x in 0..EDGE {
            let value = 3000
                + ((x * x * 3 + y * y * 5 + x * y) % 997) * 4
                + (x * 13 % 7) * 50
                + 400 * u32::from(color(x, y));
            raw.raw_pixels.make_mut()[(y * EDGE + x) as usize] = value as u16;
        }
    }
    let exposure = ExposureParams {
        demosaic_mode: DemosaicMode::Dual,
        dual_threshold: 0.0,
        luminance_denoise: 0.0,
        chroma_denoise: 0.0,
        sharpen_amount: 0.0,
        ..Default::default()
    };
    let params = GpuParams::new(&exposure, &MaskStack::default(), &raw);
    let pipeline = RawGpuPipeline::new(
        &device,
        &queue,
        &raw,
        &params,
        PipelineOptions::new(ProcessingQuality::High),
    )?;
    let scene = pipeline.render_camera_scene_blocking(&device, &queue, &params)?;
    for ([x, y], expected) in EXPECTED {
        let index = ((y * EDGE + x) * 3) as usize;
        let actual = &scene[index..index + 3];
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(actual, expected)| (actual - expected).abs() < 1e-5),
            "pixel ({x}, {y}) of colour {}: {actual:?}, darktable {expected:?}",
            color(x, y)
        );
    }
    Ok(())
}

/// Effects shade no geometry once the depth result is gone, as after an undo of
/// the step that brought it, and shade the photo as it is by then once it is
/// back: in the fitted preview and in a view of part of it, which shares its
/// scene bake. The view knows when the whole image has built that bake, or
/// Lens Blur's map, since it rendered.
#[test]
fn a_removed_depth_result_leaves_no_geometry_in_the_preview() -> anyhow::Result<()> {
    use crate::pipeline::{
        crop_raw, DisparityMap, EffectComponent, MaskImage, ProcessingStage, SceneCamera,
        SceneDepth, SceneNormals,
    };
    const EDGE: u32 = 96;
    const VIEW: [u32; 4] = [24, 16, 48, 56];
    let Some((device, queue)) = request_test_device() else {
        eprintln!("Removed depth check skipped: no headless wgpu adapter");
        return Ok(());
    };
    // A box in front of ground that recedes toward the top.
    let disparity = (0..EDGE * EDGE).map(|index| {
        let (x, y) = (index % EDGE, index / EDGE);
        let on_box = (30..60).contains(&x) && y > 30;
        DisparityMap::encode(if on_box {
            0.95
        } else {
            0.3 * y as f32 / EDGE as f32
        })
    });
    let flat = |value| MaskImage::new(EDGE, EDGE, vec![value; (EDGE * EDGE) as usize]).unwrap();
    let depth = SceneDepth::new(
        DisparityMap::new(EDGE, EDGE, disparity.collect()).unwrap(),
        flat(0),
        SceneNormals::new_octahedral(flat(128), flat(128)).unwrap(),
        SceneCamera {
            focal_tan: 0.4,
            fit: [1.0, 0.1],
            anchors: [0.95, 0.0],
            frame_relief: 2.0,
        },
    )
    .unwrap();
    let mut masks = MaskStack {
        global_effects: [
            MaskEffect::Relight,
            MaskEffect::Fog,
            MaskEffect::Smoke,
            MaskEffect::LightShafts,
        ]
        .map(EffectComponent::new)
        .into(),
        ..Default::default()
    };
    for light in masks.global_effects[0]
        .settings
        .relight
        .lights
        .as_mut_slice()
    {
        light.shadows_enabled = true;
    }
    let with_depth = MaskStack {
        scene_depth: Some(depth),
        ..masks.clone()
    };

    let first = tone_consistency_scene(EDGE, EDGE);
    let turned = first.scene_linear_raster().unwrap().rchunks(3).flatten();
    let second = LoadedRaw::from_scene_linear_rec2020(EDGE, EDGE, turned.copied().collect())?;
    let [x, y, width, height] = VIEW;
    let crop = |raw: &LoadedRaw| crop_raw(raw, x, y, width, height);
    let exposure = ExposureParams::default();
    let whole_params = |raw: &LoadedRaw, masks: &MaskStack| GpuParams::new(&exposure, masks, raw);
    let view_params = |raw: &LoadedRaw, masks: &MaskStack| {
        GpuParams::new_for_tile(&exposure, masks, raw, x as i32, y as i32, EDGE, EDGE)
    };
    let build = |raw: &LoadedRaw, params: &GpuParams| {
        let options = PipelineOptions::new(ProcessingQuality::Preview);
        RawGpuPipeline::new(&device, &queue, raw, params, options)
    };
    let read = |pipeline: &RawGpuPipeline| {
        let [width, height] = [pipeline.width, pipeline.height];
        pipeline.read_output_region_blocking(&device, &queue, 0, 0, width, height)
    };
    // The stages from `stage` on, as the app renders the two previews.
    let render_whole = |whole: &RawGpuPipeline, params: &GpuParams, stage: ProcessingStage| {
        if stage == ProcessingStage::Raw {
            whole.dispatch_stage(&queue, &device, params, ProcessingStage::Raw);
            whole.dispatch_stage(&queue, &device, params, ProcessingStage::Tone);
        }
        whole.dispatch_stage(&queue, &device, params, ProcessingStage::Output);
        read(whole)
    };
    let render_view = |view: &RawGpuPipeline,
                       params: &GpuParams,
                       stage: ProcessingStage,
                       whole: &RawGpuPipeline| {
        if stage == ProcessingStage::Raw {
            view.dispatch_stage(&queue, &device, params, ProcessingStage::Raw);
            view.dispatch_tone_guide_with_inherited_statistics(&queue, &device, params, whole);
        }
        view.inherit_tone_statistics(&queue, &device, params, whole);
        view.dispatch_stage(&queue, &device, params, ProcessingStage::Output);
        read(view)
    };
    let fresh = |raw: &LoadedRaw, masks: &MaskStack| -> anyhow::Result<_> {
        let params = whole_params(raw, masks);
        let whole = build(raw, &params)?;
        let whole_output = render_whole(&whole, &params, ProcessingStage::Raw)?;
        let raw = crop(raw);
        let params = view_params(&raw, masks);
        let view = build(&raw, &params)?;
        let view_output = render_view(&view, &params, ProcessingStage::Raw, &whole)?;
        Ok((whole, view, whole_output, view_output))
    };

    let (whole, view, whole_with_depth, view_with_depth) = fresh(&first, &with_depth)?;
    let (_, _, expected_whole, expected_view) = fresh(&first, &masks)?;
    assert!(whole_with_depth != expected_whole && view_with_depth != expected_view);
    let output = render_whole(
        &whole,
        &whole_params(&first, &masks),
        ProcessingStage::Output,
    )?;
    assert!(output == expected_whole, "the depth was removed");
    let params = view_params(&crop(&first), &masks);
    let output = render_view(&view, &params, ProcessingStage::Output, &whole)?;
    assert!(output == expected_view, "the depth was removed: view");

    // Depth arrives for the first time, and the view renders it before the
    // whole image has a bake to share: it takes the bake up when it renders
    // again.
    let (late_whole, late_view, ..) = fresh(&first, &masks)?;
    let params = view_params(&crop(&first), &with_depth);
    render_view(&late_view, &params, ProcessingStage::Output, &late_whole)?;
    render_whole(
        &late_whole,
        &whole_params(&first, &with_depth),
        ProcessingStage::Output,
    )?;
    assert!(late_view.shows_outdated_inputs_of(&late_whole));
    let output = render_view(&late_view, &params, ProcessingStage::Output, &late_whole)?;
    assert!(output == view_with_depth, "the bake was shared late: view");
    assert!(!late_view.shows_outdated_inputs_of(&late_whole));

    // A view that covers the whole image at another size bakes its own scene in
    // place of the one it was given, and does not count as outdated for that.
    let small = tone_consistency_scene(EDGE / 2, EDGE / 2);
    let params = whole_params(&small, &with_depth);
    let covering = build(&small, &params)?;
    render_view(&covering, &params, ProcessingStage::Raw, &late_whole)?;
    assert!(!covering.shows_outdated_inputs_of(&late_whole));

    // The view renders a stronger Lens Blur before the whole image has built
    // its map for it.
    let blurred = |amount| {
        let mut blur = EffectComponent::new(MaskEffect::Defocus);
        blur.settings.defocus.blur_amount = amount;
        MaskStack {
            global_effects: vec![blur],
            ..Default::default()
        }
    };
    let (blur_whole, blur_view, ..) = fresh(&first, &blurred(60.0))?;
    let (_, _, _, expected_view) = fresh(&first, &blurred(100.0))?;
    let params = view_params(&crop(&first), &blurred(100.0));
    let output = render_view(&blur_view, &params, ProcessingStage::Output, &blur_whole)?;
    assert!(output != expected_view && !blur_view.shows_outdated_inputs_of(&blur_whole));
    render_whole(
        &blur_whole,
        &whole_params(&first, &blurred(100.0)),
        ProcessingStage::Output,
    )?;
    assert!(blur_view.shows_outdated_inputs_of(&blur_whole));
    let output = render_view(&blur_view, &params, ProcessingStage::Output, &blur_whole)?;
    assert!(output == expected_view, "Lens Blur's map was rebuilt: view");
    assert!(!blur_view.shows_outdated_inputs_of(&blur_whole));

    // The photo changes in the same graphs, as a lens correction changes it,
    // while there is no depth.
    whole.upload_raw_tile(&queue, &second)?;
    view.upload_raw_tile(&queue, &crop(&second))?;
    let (_, _, expected_whole, expected_view) = fresh(&second, &masks)?;
    let output = render_whole(&whole, &whole_params(&second, &masks), ProcessingStage::Raw)?;
    assert!(output == expected_whole, "a new photo without depth");
    let params = view_params(&crop(&second), &masks);
    let output = render_view(&view, &params, ProcessingStage::Raw, &whole)?;
    assert!(output == expected_view, "a new photo without depth: view");

    // The view renders the returned depth first, so the whole image fills the
    // bake for it before it has seen that depth itself.
    let (_, _, expected_whole, expected_view) = fresh(&second, &with_depth)?;
    let params = view_params(&crop(&second), &with_depth);
    let output = render_view(&view, &params, ProcessingStage::Output, &whole)?;
    assert!(output == expected_view, "the depth returned: view");
    let output = render_whole(
        &whole,
        &whole_params(&second, &with_depth),
        ProcessingStage::Output,
    )?;
    assert!(output == expected_whole, "the depth returned");
    Ok(())
}
