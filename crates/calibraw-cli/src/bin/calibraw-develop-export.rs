use anyhow::{anyhow, bail, Context, Result};
use calibraw_cli::pipeline::{
    crop_raw, effect_params, export_mask_atlas_edge, load_raw_file, load_raw_file_with_dcp,
    spawn_tiled_export, DemosaicMode, DenoiseQuality, EffectComponent, ExportEvent, ExportFiles,
    ExportFormat, ExportMetadata, ExportSettings, ExportTarget, ExposureParams, GeometryTransform,
    GpuProgramPrewarm, LoadedRaw, MaskEffect, MaskStack, OutputColorSpace,
    PersistentGpuPipelineCache, RemoveEditState, TileSpec, TiledExportJob,
    GLOBAL_TEMPERATURE_LIMIT, GLOBAL_TINT_OFFSET_LIMIT, HUE_ROTATION_LIMIT_DEGREES,
};
use calibraw_core::luts::ResolvedLook;
use calibraw_core::pipeline::{
    auto_contrast_threshold, SharpenMethod, SourceCorrections, MAX_CAPTURE_RADIUS,
    MIN_CAPTURE_RADIUS,
};
use calibraw_core::sidecar;
use calibraw_gpu::{
    request_headless_device, wgpu, HeadlessAdapter, HeadlessDevice, HeadlessDeviceError,
    HeadlessDeviceRequest,
};
use std::env;
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc};

#[derive(Debug)]
struct Args {
    input: PathBuf,
    output: Option<PathBuf>,
    suite_output: Option<PathBuf>,
    suite_only: Vec<String>,
    skip_existing: bool,
    dcp: Option<PathBuf>,
    sidecar: Option<PathBuf>,
    program_cache: Option<PathBuf>,
    crop: Option<[u32; 4]>,
    report_detail_defaults: bool,
    adjustments: Vec<(String, f32)>,
    color_space: OutputColorSpace,
    keep_metadata: bool,
}

fn main() {
    env_logger::init();
    if env::var_os("CALIBRAW_GPU_STAGE_TIMING").is_some_and(|value| value == "1") {
        calibraw_gpu::stage_timing::request();
    }
    if let Err(error) = run() {
        eprintln!("calibraw-develop-export: {error:#}");
        std::process::exit(2);
    }
}

fn run() -> Result<()> {
    let args = parse_args()?;
    let mut raw = match &args.dcp {
        Some(profile) => load_raw_file_with_dcp(&args.input, profile),
        None => load_raw_file(&args.input),
    }
    .with_context(|| format!("load source image {}", args.input.display()))?;
    let adaptive_exposure = default_exposure_for_raw(&raw);
    if args.report_detail_defaults {
        eprintln!(
            "ISO {:.0}; estimated shot={:?}, read={:?}, confidence={:.3}; adaptive Detail: luminance={:.1}, color={:.1}, detail={:.1}, quality={}, sharpen={:.0}/{:.2}/{:.0}/{:.0}; capture radius={:.3}, contrast threshold={:.2}",
            raw.iso_speed(),
            raw.noise_profile.shot,
            raw.noise_profile.read,
            raw.noise_profile.confidence,
            adaptive_exposure.luminance_denoise,
            adaptive_exposure.chroma_denoise * 100.0,
            adaptive_exposure.denoise_detail,
            adaptive_exposure.denoise_quality.label(),
            adaptive_exposure.sharpen_amount,
            adaptive_exposure.sharpen_radius,
            adaptive_exposure.sharpen_detail,
            adaptive_exposure.sharpen_masking,
            raw.capture_radius,
            auto_contrast_threshold(
                raw.iso_speed(),
                raw.white_levels[..3].iter().copied().fold(0.0, f32::max),
            ),
        );
    }
    if let Some([x, y, width, height]) = args.crop {
        raw = crop_raw(&raw, x, y, width, height);
    }
    let saved = match &args.sidecar {
        Some(path) => Some(saved_edits(path, &mut raw)?),
        None => {
            // The default edit develops the source it asks for, as the app
            // opens a photo without edits.
            let corrections = SourceCorrections {
                hot_pixels: adaptive_exposure.removes_hot_pixels(),
                lens: None,
            };
            if let Some(corrected) = corrections.apply(&raw).context("repair the hot pixels")? {
                raw = corrected;
            }
            None
        }
    };

    let HeadlessDevice {
        device,
        queue,
        adapter_info,
    } = request_headless_device(&HeadlessDeviceRequest {
        label: "calibraw headless Develop export",
        adapter: HeadlessAdapter::PreferredOrSoftware(wgpu::PowerPreference::HighPerformance),
        texture_dimension: export_mask_atlas_edge(raw.width, raw.height),
    })
    .map_err(|error| match error {
        HeadlessDeviceError::TextureTooLarge {
            required,
            supported,
            adapter,
        } => anyhow!(
            "export requires a {required}-pixel mask atlas, but adapter {adapter:?} supports {supported}"
        ),
        HeadlessDeviceError::NoAdapter(error) => {
            anyhow!("request a hardware or software wgpu adapter: {error}")
        }
        HeadlessDeviceError::Device(error) => anyhow!("request a wgpu device: {error}"),
    })?;

    calibraw_gpu::stage_timing::install(&device, &queue);
    // As the app compiles: with its persistent program cache.
    let program_prewarm = match &args.program_cache {
        Some(directory) => {
            let cache =
                PersistentGpuPipelineCache::load_or_create(&device, &adapter_info, directory)
                    .context("open the program cache")?
                    .map(|(cache, _)| cache);
            Some(Arc::new(GpuProgramPrewarm::without_startup_programs(cache)))
        }
        None => None,
    };

    let raw = Arc::new(raw);
    let metadata = ExportMetadata::from_raw(
        &raw,
        args.input
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned),
    );
    let settings = ExportSettings {
        keep_metadata: args.keep_metadata,
        color_space: args.color_space,
        ..ExportSettings::default()
    };

    let exporter = ExportHarness {
        device: &device,
        queue: &queue,
        settings: &settings,
        metadata: &metadata,
        backend: adapter_info.backend,
        program_prewarm,
    };

    if let Some(directory) = &args.suite_output {
        std::fs::create_dir_all(directory)
            .with_context(|| format!("create suite directory {}", directory.display()))?;
        for (label, adjustment) in ADJUSTMENT_SUITE {
            if !args.suite_only.is_empty() && !args.suite_only.iter().any(|value| value == label) {
                continue;
            }
            let output = directory.join(format!("{label}.png"));
            if args.skip_existing && output.is_file() {
                println!("skipped existing {}", output.display());
                continue;
            }
            let mut exposure = adaptive_exposure;
            let mut masks = MaskStack::default();
            if let Some((name, value)) = adjustment {
                set_adjustment(&raw, &mut exposure, &mut masks, name, *value)?;
            }
            exporter.export_one(
                Arc::clone(&raw),
                Edit {
                    exposure,
                    masks,
                    geometry: GeometryTransform::default(),
                    remove: RemoveEditState::default(),
                    look: None,
                },
                &output,
            )?;
        }
        return Ok(());
    }

    let mut edit = match saved {
        Some(edit) => edit,
        None => Edit {
            exposure: adaptive_exposure,
            masks: MaskStack::default(),
            geometry: GeometryTransform::default(),
            remove: RemoveEditState::default(),
            look: None,
        },
    };
    for (name, value) in &args.adjustments {
        set_adjustment(&raw, &mut edit.exposure, &mut edit.masks, name, *value)?;
    }
    exporter.export_one(
        raw,
        edit,
        args.output.as_deref().context("missing output path")?,
    )
}

/// What one export renders.
struct Edit {
    exposure: ExposureParams,
    masks: MaskStack,
    geometry: GeometryTransform,
    remove: RemoveEditState,
    look: Option<ResolvedLook>,
}

/// The edit a CalibRaw sidecar stores, as the app renders it: with the cards
/// that are switched off at rest, and `raw` replaced by the source the edit
/// develops (`SourceCorrections`). A creative LUT is not loaded.
fn saved_edits(path: &Path, raw: &mut LoadedRaw) -> Result<Edit> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let edits = sidecar::decode(&bytes)
        .map_err(|error| anyhow!("decode {}: {error}", path.display()))?
        .edits
        .into_applied();
    let corrections = SourceCorrections {
        hot_pixels: edits.exposure.removes_hot_pixels(),
        lens: edits.lens.requested_correction(raw),
    };
    if let Some(corrected) = corrections
        .apply(raw)
        .context("apply the lens correction")?
    {
        *raw = corrected;
    }
    Ok(Edit {
        exposure: edits.exposure,
        geometry: edits.geometry.sanitized(),
        look: ResolvedLook::of_edit(None, edits.camera_match.look()),
        masks: Arc::unwrap_or_clone(edits.masks),
        remove: Arc::unwrap_or_clone(edits.remove),
    })
}

struct ExportHarness<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    settings: &'a ExportSettings,
    metadata: &'a ExportMetadata,
    backend: wgpu::Backend,
    program_prewarm: Option<Arc<GpuProgramPrewarm>>,
}

impl ExportHarness<'_> {
    fn export_one(&self, raw: Arc<LoadedRaw>, edit: Edit, output: &Path) -> Result<()> {
        let source_dimensions = (self.metadata.source_width, self.metadata.source_height);
        let format = output_format(output)?;
        let receiver = spawn_tiled_export(
            format,
            TiledExportJob {
                device: self.device.clone(),
                queue: self.queue.clone(),
                raw,
                geometry: edit.geometry,
                exposure: edit.exposure,
                masks: edit.masks,
                remove: edit.remove,
                look: edit.look,
                files: ExportFiles::Single(ExportTarget::File(output.to_owned())),
                tile_spec: TileSpec::default(),
                settings: self.settings.clone(),
                metadata: self.metadata.clone(),
                cancellation: Arc::new(AtomicBool::new(false)),
                program_prewarm: self.program_prewarm.clone(),
            },
        );

        let mut finished = None;
        while let Ok(event) = receiver.recv() {
            match event {
                ExportEvent::Progress {
                    completed_tiles,
                    total_tiles,
                } => eprintln!("rendered {completed_tiles}/{total_tiles} tiles"),
                ExportEvent::Step(progress) => eprintln!(
                    "{:?}: {}/{}",
                    progress.step, progress.completed, progress.total
                ),
                ExportEvent::WaitingForGpu { waited } => {
                    eprintln!("waiting for the GPU ({} s)", waited.as_secs())
                }
                ExportEvent::Finished(result) => {
                    finished = Some(result.map_err(|error| anyhow!(error))?);
                    break;
                }
            }
        }
        // The worker saved the programs it compiled to the program cache.
        let output = finished.context("export worker exited without a completion event")?;
        println!(
            "wrote {} ({}x{}, {} {}, {:?})",
            output.display(),
            source_dimensions.0,
            source_dimensions.1,
            format.output_color_space(self.settings).label(),
            format.label(),
            self.backend,
        );
        Ok(())
    }
}

fn default_exposure_for_raw(raw: &calibraw_cli::pipeline::LoadedRaw) -> ExposureParams {
    let mut exposure = ExposureParams::default();
    raw.apply_adaptive_detail_defaults(&mut exposure);
    exposure
}

const ADJUSTMENT_SUITE: &[(&str, Option<(&str, f32)>)] = &[
    ("baseline", None),
    ("exposure_plus1_25", Some(("exposure", 1.25))),
    ("exposure_minus1_25", Some(("exposure", -1.25))),
    ("exposure_plus5", Some(("exposure", 5.0))),
    ("exposure_minus5", Some(("exposure", -5.0))),
    ("contrast_plus100", Some(("contrast", 100.0))),
    ("contrast_minus100", Some(("contrast", -100.0))),
    ("highlights_plus100", Some(("highlights", 100.0))),
    ("highlights_minus100", Some(("highlights", -100.0))),
    ("shadows_plus100", Some(("shadows", 100.0))),
    ("shadows_minus100", Some(("shadows", -100.0))),
    ("whites_plus100", Some(("whites", 100.0))),
    ("whites_minus100", Some(("whites", -100.0))),
    ("blacks_plus100", Some(("blacks", 100.0))),
    ("blacks_minus100", Some(("blacks", -100.0))),
    ("texture_plus100", Some(("texture", 100.0))),
    ("texture_minus100", Some(("texture", -100.0))),
    ("clarity_plus100", Some(("clarity", 100.0))),
    ("clarity_minus100", Some(("clarity", -100.0))),
    ("dehaze_plus100", Some(("dehaze", 100.0))),
    ("dehaze_minus100", Some(("dehaze", -100.0))),
    ("vibrance_plus100", Some(("vibrance", 100.0))),
    ("vibrance_minus100", Some(("vibrance", -100.0))),
    ("saturation_plus100", Some(("saturation", 100.0))),
    ("saturation_minus100", Some(("saturation", -100.0))),
];

fn set_adjustment(
    raw: &LoadedRaw,
    exposure: &mut ExposureParams,
    masks: &mut MaskStack,
    name: &str,
    value: f32,
) -> Result<()> {
    if !value.is_finite() {
        bail!("adjustment {name:?} must be finite");
    }
    match name {
        "exposure" => exposure.exposure = value.clamp(-5.0, 5.0),
        "contrast" => exposure.contrast = value.clamp(-100.0, 100.0),
        "highlights" => exposure.highlights = value.clamp(-100.0, 100.0),
        "shadows" => exposure.shadows = value.clamp(-100.0, 100.0),
        "whites" => exposure.whites = value.clamp(-100.0, 100.0),
        "blacks" => exposure.blacks = value.clamp(-100.0, 100.0),
        "texture" => exposure.texture = value.clamp(-100.0, 100.0),
        "clarity" => exposure.clarity = value.clamp(-100.0, 100.0),
        "dehaze" => exposure.dehaze = value.clamp(-100.0, 100.0),
        "vignette" | "vignette_amount" => set_vignette_amount(masks, value),
        "vibrance" => exposure.vibrance = value.clamp(-100.0, 100.0),
        "saturation" => exposure.saturation = value.clamp(-100.0, 100.0),
        "hue" => {
            exposure.hue = value.clamp(-HUE_ROTATION_LIMIT_DEGREES, HUE_ROTATION_LIMIT_DEGREES)
        }
        // Offsets from the as-shot white balance, as the sidecars of v1.3
        // stored them.
        "temperature" | "tint" => {
            let (mut temperature, mut tint) = raw.white_balance_offsets(exposure.white_balance);
            if name == "temperature" {
                temperature = value.clamp(-GLOBAL_TEMPERATURE_LIMIT, GLOBAL_TEMPERATURE_LIMIT);
            } else {
                tint = value.clamp(-GLOBAL_TINT_OFFSET_LIMIT, GLOBAL_TINT_OFFSET_LIMIT);
            }
            exposure.white_balance = raw
                .white_balance_from_offsets((temperature, tint))
                .unwrap_or_default();
        }
        "luminance_denoise" => exposure.luminance_denoise = value.clamp(0.0, 100.0),
        "color_denoise" => exposure.chroma_denoise = value.clamp(0.0, 100.0) / 100.0,
        "denoise_detail" => exposure.denoise_detail = value.clamp(0.0, 100.0),
        "denoise_quality" => {
            exposure.denoise_quality = if value < 0.5 {
                DenoiseQuality::Fast
            } else if value < 1.5 {
                DenoiseQuality::Balanced
            } else {
                DenoiseQuality::High
            }
        }
        "sharpen_amount" => exposure.sharpen_amount = value.clamp(0.0, 150.0),
        "sharpen_radius" => {
            exposure.sharpen_radius = match exposure.sharpen_method {
                // 0 takes the photo's own radius.
                SharpenMethod::Deconvolution if value <= 0.0 => 0.0,
                SharpenMethod::Deconvolution => value.clamp(MIN_CAPTURE_RADIUS, MAX_CAPTURE_RADIUS),
                // A sidecar saved before deconvolution keeps its method.
                SharpenMethod::Legacy => value.clamp(0.5, 3.0),
            }
        }
        "sharpen_detail" => exposure.sharpen_detail = value.clamp(0.0, 100.0),
        "sharpen_masking" => exposure.sharpen_masking = value.clamp(0.0, 100.0),
        "demosaic_mode" => {
            exposure.demosaic_mode = if value < 0.5 {
                DemosaicMode::Reference
            } else if value < 1.5 {
                DemosaicMode::FrequencyDomainChroma
            } else {
                DemosaicMode::Dual
            }
        }
        "dual_threshold" => exposure.dual_threshold = value.clamp(0.0, 100.0),
        "frequency_chroma" => exposure.frequency_chroma = value.clamp(0.0, 1.0),
        "chromatic_aberration" => exposure.chromatic_aberration = value.clamp(0.0, 100.0),
        other => bail!("unsupported adjustment {other:?}"),
    }
    Ok(())
}

/// Sets the amount of the global Vignette effect, adding one with default
/// settings if there is none.
fn set_vignette_amount(masks: &mut MaskStack, amount: f32) {
    let amount = effect_params::vignette::AMOUNT.clamp(amount);
    let existing = masks
        .global_effects
        .iter_mut()
        .find(|component| component.effect == MaskEffect::Vignette);
    match existing {
        Some(vignette) => vignette.settings.vignette.amount = amount,
        None => {
            let mut vignette = EffectComponent::new(MaskEffect::Vignette);
            vignette.settings.vignette.amount = amount;
            masks.global_effects.push(vignette);
        }
    }
}

fn parse_args() -> Result<Args> {
    let mut input = None;
    let mut output = None;
    let mut suite_output = None;
    let mut suite_only = Vec::new();
    let mut skip_existing = false;
    let mut dcp = None;
    let mut sidecar = None;
    let mut program_cache = None;
    let mut crop = None;
    let mut report_detail_defaults = false;
    let mut adjustments = Vec::new();
    let mut color_space = OutputColorSpace::Srgb;
    let mut keep_metadata = false;
    let mut values = env::args().skip(1);
    while let Some(argument) = values.next() {
        match argument.as_str() {
            "--input" => input = Some(PathBuf::from(next_value(&mut values, "--input")?)),
            "--output" => output = Some(PathBuf::from(next_value(&mut values, "--output")?)),
            "--suite-output" => {
                suite_output = Some(PathBuf::from(next_value(&mut values, "--suite-output")?))
            }
            "--only" => suite_only.push(next_value(&mut values, "--only")?),
            "--skip-existing" => skip_existing = true,
            "--dcp" => dcp = Some(PathBuf::from(next_value(&mut values, "--dcp")?)),
            "--sidecar" => sidecar = Some(PathBuf::from(next_value(&mut values, "--sidecar")?)),
            "--program-cache" => {
                program_cache = Some(PathBuf::from(next_value(&mut values, "--program-cache")?))
            }
            "--crop" => crop = Some(parse_crop(&next_value(&mut values, "--crop")?)?),
            "--report-detail-defaults" => report_detail_defaults = true,
            "--keep-metadata" => keep_metadata = true,
            "--color-space" => {
                let name = next_value(&mut values, "--color-space")?;
                color_space = OutputColorSpace::from_id(&name)
                    .ok_or_else(|| anyhow!("unknown colour space {name:?}; use --help"))?;
            }
            "--adjust" => {
                let assignment = next_value(&mut values, "--adjust")?;
                let (name, value) = assignment
                    .split_once('=')
                    .ok_or_else(|| anyhow!("--adjust expects NAME=VALUE, got {assignment:?}"))?;
                adjustments.push((
                    name.to_owned(),
                    value
                        .parse::<f32>()
                        .with_context(|| format!("parse adjustment value in {assignment:?}"))?,
                ));
            }
            "--help" | "-h" => {
                print_help();
                std::process::exit(0);
            }
            other => bail!("unknown argument {other:?}; use --help"),
        }
    }
    if output.is_some() == suite_output.is_some() {
        bail!("provide exactly one of --output or --suite-output");
    }
    if suite_output.is_some() && !adjustments.is_empty() {
        bail!("--adjust cannot be combined with --suite-output");
    }
    if suite_output.is_some() && sidecar.is_some() {
        bail!("--sidecar cannot be combined with --suite-output");
    }
    if suite_output.is_none() && !suite_only.is_empty() {
        bail!("--only requires --suite-output");
    }
    if suite_output.is_none() && skip_existing {
        bail!("--skip-existing requires --suite-output");
    }
    for label in &suite_only {
        if !ADJUSTMENT_SUITE
            .iter()
            .any(|(candidate, _)| candidate == label)
        {
            bail!("unknown suite endpoint {label:?}");
        }
    }
    if let Some(output) = &output {
        let format = output_format(output)?;
        if !format.supports_color_space(color_space) {
            bail!("{} export supports sRGB output only", format.label());
        }
    }
    Ok(Args {
        input: input.ok_or_else(|| anyhow!("--input is required"))?,
        output,
        suite_output,
        suite_only,
        skip_existing,
        dcp,
        sidecar,
        program_cache,
        crop,
        report_detail_defaults,
        adjustments,
        color_space,
        keep_metadata,
    })
}

fn output_format(path: &Path) -> Result<ExportFormat> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    for format in [
        ExportFormat::Png,
        ExportFormat::JpegXl,
        ExportFormat::Tiff,
        ExportFormat::Jpeg,
    ] {
        if format.matches_extension(extension) {
            return Ok(format);
        }
    }
    bail!("--output must use the .png, .jxl, .tif or .jpg extension")
}

fn parse_crop(value: &str) -> Result<[u32; 4]> {
    let values = value
        .split(',')
        .map(|part| {
            part.parse::<u32>()
                .with_context(|| format!("parse crop component in {value:?}"))
        })
        .collect::<Result<Vec<_>>>()?;
    let crop: [u32; 4] = values
        .try_into()
        .map_err(|_| anyhow!("--crop expects X,Y,WIDTH,HEIGHT"))?;
    if crop[2] == 0 || crop[3] == 0 {
        bail!("--crop width and height must be non-zero");
    }
    Ok(crop)
}

fn next_value(values: &mut impl Iterator<Item = String>, option: &str) -> Result<String> {
    values
        .next()
        .ok_or_else(|| anyhow!("{option} requires a value"))
}

fn print_help() {
    println!(concat!(
        "Headless CalibRaw Develop export\n\n",
        "Usage:\n",
        "  calibraw-develop-export --input FILE --output FILE.png|.jxl|.tif|.jpg\n",
        "    [--dcp PROFILE.dcp] [--sidecar FILE.calibraw] [--program-cache DIRECTORY]\n",
        "    [--color-space srgb|display-p3|adobe-rgb|prophoto-rgb|rec2020] [--keep-metadata]\n",
        "    [--crop X,Y,WIDTH,HEIGHT] [--report-detail-defaults]\n",
        "    [--adjust NAME=VALUE]...\n\n",
        "  calibraw-develop-export --input FILE --suite-output DIRECTORY [--dcp PROFILE.dcp]\n",
        "    [--only ENDPOINT]... [--skip-existing]\n\n",
        "Supported adjustment names: exposure, contrast, highlights, shadows, whites,\n",
        "blacks, texture, clarity, dehaze, vignette, hue, vibrance, saturation, temperature, tint,\n",
        "luminance_denoise, color_denoise, denoise_detail, denoise_quality (0/1/2),\n",
        "sharpen_amount, sharpen_radius (0 for the photo's own), sharpen_detail,\n",
        "sharpen_masking, demosaic_mode\n",
        "(0 Reference, 1 frequency-domain chroma, 2 dual), dual_threshold,\n",
        "frequency_chroma and chromatic_aberration (0 to 100). The suite\n",
        "exports each adjustment in isolation. --sidecar exports the edit a CalibRaw\n",
        "sidecar stores (without its creative LUT); adjustments apply on top of it.\n",
        "Without it, lens profile correction is not applied. --program-cache keeps\n",
        "compiled GPU programs in a directory, as the app does. CALIBRAW_GPU_STAGE_TIMING=1\n",
        "records the GPU time of every pass. --color-space sets the output colour space\n",
        "(JPEG XL is sRGB only). --keep-metadata embeds the source's metadata, as the app does."
    ));
}
