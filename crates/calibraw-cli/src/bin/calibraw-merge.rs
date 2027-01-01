//! Headless merges: merges photos into a linear TIFF as the library's merges do, and prints
//! the merge's diagnostics (a panorama's keypoints, verified pairs, alignment residual,
//! exposure gains, projection and size).

use anyhow::{anyhow, bail, ensure, Context, Result};
use calibraw_core::pipeline::panorama::ProjectionChoice;
use calibraw_core::pipeline::stack::StackBlend;
use calibraw_gpu::pipeline::{
    denoise_burst, merge_hdr_bracket, merge_panorama, stack_exposures, stack_focus, MergeJob,
    MergeOptions, MergeStep, PanoramaOptions,
};
use calibraw_gpu::{
    request_headless_device, wgpu, HeadlessAdapter, HeadlessDevice, HeadlessDeviceError,
    HeadlessDeviceRequest,
};
use std::env;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Merges render their sources in tiles of 1024 pixels; this leaves room for their
/// mask atlases.
const TEXTURE_DIMENSION: u32 = 4096;

const USAGE: &str = "\
Usage: calibraw-merge --kind KIND --output OUT.tif [OPTION]... PHOTO...

Photos are taken in the order of their paths.

Kinds:
  hdr            exposure bracket
  burst-denoise  equal exposures, for less noise
  average        long exposure
  brightest      light trails; star trails with --no-align --remove-hot-pixels
  focus-stack    focus bracket
  panorama       overlapping frames

Options:
  --projection auto|spherical|cylindrical|perspective   panorama only
  --no-align             merge pixel for pixel, as shot from a tripod
  --no-deghost           hdr and burst-denoise: keep what moved
  --no-lens-correction
  --remove-hot-pixels
  --denoise              profiled noise reduction of every photo";

#[derive(Clone, Copy)]
enum Kind {
    Hdr,
    BurstDenoise,
    Stack(StackBlend),
    FocusStack,
    Panorama,
}

struct Args {
    kind: Kind,
    output: PathBuf,
    photos: Vec<PathBuf>,
    options: MergeOptions,
    projection: ProjectionChoice,
}

fn main() {
    env_logger::init();
    if let Err(error) = run() {
        eprintln!("{}", calibraw_core::diagnostics::snapshot());
        eprintln!("calibraw-merge: {error:#}");
        std::process::exit(2);
    }
}

fn run() -> Result<()> {
    let Some(args) = parse_args()? else {
        println!("{USAGE}");
        return Ok(());
    };
    let HeadlessDevice { device, queue, .. } = request_headless_device(&HeadlessDeviceRequest {
        label: "calibraw headless merge",
        adapter: HeadlessAdapter::PreferredOrSoftware(wgpu::PowerPreference::HighPerformance),
        texture_dimension: TEXTURE_DIMENSION,
    })
    .map_err(|error| match error {
        HeadlessDeviceError::TextureTooLarge { .. } => {
            anyhow!("the adapter's textures are too small")
        }
        HeadlessDeviceError::NoAdapter(error) => anyhow!("request a wgpu adapter: {error}"),
        HeadlessDeviceError::Device(error) => anyhow!("request a wgpu device: {error}"),
    })?;
    let started = Instant::now();
    let report = |step: MergeStep| {
        eprintln!("[{:7.1} s] {step:?}", started.elapsed().as_secs_f32());
        true
    };
    let job = MergeJob {
        device: &device,
        queue: &queue,
        photos: &args.photos,
        options: args.options,
        denoise: None,
        program_prewarm: None,
    };
    let output = || {
        File::create(&args.output)
            .map(BufWriter::new)
            .with_context(|| format!("create {}", args.output.display()))
    };
    let merged = match args.kind {
        Kind::Hdr => merge_hdr_bracket(job, report)?,
        Kind::BurstDenoise => denoise_burst(job, report)?,
        Kind::Stack(blend) => stack_exposures(job, blend, report)?,
        Kind::FocusStack => stack_focus(job, report)?,
        Kind::Panorama => {
            let staging = args.output.parent().unwrap_or(Path::new("."));
            let panorama = PanoramaOptions {
                projection: args.projection,
            };
            let master = merge_panorama(job, panorama, Some(staging), report)?;
            master.write_tiff(output()?, report)?;
            let size = (master.width(), master.height());
            let reduced = master.reduced().then_some("reduced");
            let corrected = master.lens_corrected().then_some("lens corrected");
            return finish(&args.output, size, [reduced, corrected], started);
        }
    };
    merged.write_tiff(output()?)?;
    let left_out = (merged.left_out > 0).then(|| format!("{} photos left out", merged.left_out));
    finish(
        &args.output,
        (merged.width, merged.height),
        [
            left_out.as_deref(),
            merged.lens_corrected.then_some("lens corrected"),
        ],
        started,
    )
}

fn finish(
    output: &Path,
    (width, height): (u32, u32),
    notes: [Option<&str>; 2],
    started: Instant,
) -> Result<()> {
    let notes: String = notes
        .into_iter()
        .flatten()
        .map(|note| format!(", {note}"))
        .collect();
    eprintln!(
        "Wrote {} ({width} × {height}{notes}) in {:.1} s",
        output.display(),
        started.elapsed().as_secs_f32()
    );
    println!("{}", calibraw_core::diagnostics::snapshot());
    Ok(())
}

/// `None` when only the usage was asked for.
fn parse_args() -> Result<Option<Args>> {
    let mut kind = None;
    let mut output = None;
    let mut photos = Vec::new();
    let mut options = MergeOptions::default();
    let mut projection = ProjectionChoice::Auto;
    let mut values = env::args().skip(1);
    while let Some(value) = values.next() {
        match value.as_str() {
            "--kind" => {
                kind = Some(match values.next().as_deref() {
                    Some("hdr") => Kind::Hdr,
                    Some("burst-denoise") => Kind::BurstDenoise,
                    Some("average") => Kind::Stack(StackBlend::Average),
                    Some("brightest") => Kind::Stack(StackBlend::Brightest),
                    Some("focus-stack") => Kind::FocusStack,
                    Some("panorama") => Kind::Panorama,
                    other => bail!("unknown kind {other:?}"),
                })
            }
            "--output" | "-o" => {
                output = Some(PathBuf::from(
                    values.next().context("--output needs a path")?,
                ))
            }
            "--projection" => {
                projection = match values.next().as_deref() {
                    Some("auto") => ProjectionChoice::Auto,
                    Some("spherical") => ProjectionChoice::Spherical,
                    Some("cylindrical") => ProjectionChoice::Cylindrical,
                    Some("perspective") => ProjectionChoice::Perspective,
                    other => bail!("unknown projection {other:?}"),
                }
            }
            "--no-align" => options.align = false,
            "--no-deghost" => options.reject_motion = false,
            "--no-lens-correction" => options.lens_correction = false,
            "--remove-hot-pixels" => options.remove_hot_pixels = true,
            "--denoise" => options.denoise = true,
            "--help" | "-h" => return Ok(None),
            _ => {
                ensure!(!value.starts_with("--"), "unknown option {value}");
                photos.push(PathBuf::from(value));
            }
        }
    }
    photos.sort();
    Ok(Some(Args {
        kind: kind.context("--kind is required")?,
        output: output.context("--output is required")?,
        photos,
        options,
        projection,
    }))
}
