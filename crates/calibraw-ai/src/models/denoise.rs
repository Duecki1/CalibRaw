//! Greycard denoising of Bayer and X-Trans RAWs, and the result saved next to
//! the RAW.

use crate::job_stop::ensure_running;
use crate::jobs::{spawn_job, AiDownloads, AiJobEvent, JobContext, JobKind, ModelFiles};
use crate::registry::artifact::install_artifact_from_reader;
use crate::registry::{
    AiModel, ModelSource, ModelSpec, GREYCARD_BEST_PACKAGE, GREYCARD_FAST_PACKAGE,
};
use crate::runtime::initialize_runtime;
use anyhow::{Context, Result};
use calibraw_core::file_ops::write_atomically;
use ring::digest::{Context as Sha256Context, SHA256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use crate::pipeline::{AiDenoisedImage, CfaKind, LoadedRaw};

mod inference;
mod result_cache;
mod tiling;
pub use result_cache::*;

/// The model pair for newly generated results. Restores keep their saved pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiDenoiseQuality {
    #[default]
    GreycardFast,
    GreycardBest,
}

impl AiDenoiseQuality {
    pub const ALL: [Self; 2] = [Self::GreycardFast, Self::GreycardBest];

    pub const fn label(self) -> &'static str {
        match self {
            Self::GreycardFast => "Greycard Fast",
            Self::GreycardBest => "Greycard Best",
        }
    }

    pub const fn download_bytes(self) -> u64 {
        self.package().artifact.bytes
    }

    const fn package(self) -> &'static crate::registry::install::ModelInstallSpec {
        match self {
            Self::GreycardFast => &GREYCARD_FAST_PACKAGE,
            Self::GreycardBest => &GREYCARD_BEST_PACKAGE,
        }
    }

    const fn models(self) -> [AiModel; 2] {
        match self {
            Self::GreycardFast => [AiModel::GreycardFastBayer, AiModel::GreycardFastXTrans],
            Self::GreycardBest => [AiModel::GreycardBestBayer, AiModel::GreycardBestXTrans],
        }
    }

    /// The name a saved result records for the model that made it. Persisted
    /// in result files; never change one.
    const fn result_id(self) -> &'static str {
        match self {
            Self::GreycardFast => "greycard_fast",
            Self::GreycardBest => "greycard_best",
        }
    }

    const fn cache_folder(self) -> &'static str {
        match self {
            Self::GreycardFast => "greycard-fast-1",
            Self::GreycardBest => "greycard-best-1",
        }
    }

    /// The UI checks metadata only. The worker verifies both hashes.
    pub fn models_are_present(self) -> bool {
        let dir = model_cache_dir().join(self.cache_folder());
        self.models()
            .into_iter()
            .all(|model| model.spec().is_present(&model_path(&dir, model)))
    }
}

const RESULT_FILE_MAGIC: [u8; 8] = *b"CALIBRAW";
/// Version 4 records the model that made the result (`RESULT_FILE_MODEL`);
/// version 3 does not. Version 3 keeps Bayer samples above the white level;
/// version 2 limited them to it.
const RESULT_FILE_VERSION: u32 = 4;
const RESULT_FILE_MANIFEST: &str = "manifest.bin";
const RESULT_FILE_PAYLOAD: &str = "denoised-pixels.bin";
/// UTF-8 [`AiDenoiseQuality::result_id`] of the model that made the result.
const RESULT_FILE_MODEL: &str = "model.txt";
const RESULT_FILE_HEADER_BYTES: usize = 96;
const RESULT_FILE_IO_CHUNK: usize = 1024 * 1024;

#[derive(Debug)]
pub enum AiDenoiseProgress {
    Phase {
        phase: &'static str,
        completed: usize,
        total: usize,
    },
    /// A [`AiDenoiseJob::Restore`] found no usable result; the model was not run.
    SavedResultUnusable,
    /// The new result could not be written next to the RAW, so it only lasts
    /// for this session.
    ResultNotSaved(String),
}

pub type AiDenoiseEvent = AiJobEvent<AiDenoisedImage, AiDenoiseProgress>;

const DENOISE_JOB: JobKind = JobKind {
    thread: "calibraw-ai-denoise",
    worker: "AI denoise worker",
    panicked: "ONNX Runtime terminated AI denoise",
    cancelled: "AI denoise cancelled",
};

/// What an AI denoise worker does.
#[derive(Clone, Debug)]
pub enum AiDenoiseJob {
    /// Loads the result saved at `path`. Never runs the model, so restoring
    /// needs no models, runtime or user consent.
    Restore { path: PathBuf },
    /// Runs the model and saves the result to `save_to` when given,
    /// downloading only what `downloads` allows.
    Infer {
        quality: AiDenoiseQuality,
        save_to: Option<PathBuf>,
        downloads: AiDownloads,
    },
}

/// The root containing one subfolder per denoise model pair.
pub fn model_cache_dir() -> PathBuf {
    crate::config::model_root()
}

pub fn spawn_ai_denoise(
    model_dir: PathBuf,
    raw: Arc<LoadedRaw>,
    job_kind: AiDenoiseJob,
    cancellation: Arc<AtomicBool>,
) -> mpsc::Receiver<AiDenoiseEvent> {
    spawn_job(&DENOISE_JOB, cancellation, move |job| {
        job.ensure_not_cancelled()?;
        // The models are trained on colour sensors; neither model takes the one
        // unfiltered channel of a monochrome sensor yet.
        anyhow::ensure!(
            !raw.is_monochrome_sensor(),
            "AI denoise is not available for monochrome sensors"
        );
        let (quality, save_to, downloads) = match job_kind {
            AiDenoiseJob::Restore { path } => {
                return restore_saved_result(&path, &raw, job);
            }
            AiDenoiseJob::Infer {
                quality,
                save_to,
                downloads,
            } => (quality, save_to, downloads),
        };
        job.progress(AiDenoiseProgress::Phase {
            phase: "Checking AI denoise models",
            completed: 0,
            total: 0,
        });
        let model_dir = model_dir.join(quality.cache_folder());
        ensure_models(quality, &model_dir, downloads.models, job)?;
        job.ensure_not_cancelled()?;
        job.progress(AiDenoiseProgress::Phase {
            phase: "Starting AI runtime",
            completed: 0,
            total: 0,
        });
        initialize_runtime(downloads.runtime)?;
        let progress = |progress| job.progress(progress);
        let [bayer, xtrans] = quality.models();
        let model = match raw.cfa_kind {
            CfaKind::Bayer => bayer,
            CfaKind::XTrans => xtrans,
            CfaKind::Monochrome => {
                anyhow::bail!("AI denoise is not available for monochrome sensors")
            }
        };
        let image = inference::infer(
            model,
            &model_path(&model_dir, model),
            &raw,
            &progress,
            job.cancellation(),
        )?;
        if let Some(path) = save_to.as_deref() {
            job.ensure_not_cancelled()?;
            job.progress(AiDenoiseProgress::Phase {
                phase: "Saving AI denoise result",
                completed: 0,
                total: 0,
            });
            if let Err(error) = save_result(path, &raw, &image, quality, job.cancellation()) {
                job.ensure_not_cancelled()?;
                log::warn!(
                    "could not persist AI-denoise result {}: {error:#}",
                    path.display()
                );
                job.progress(AiDenoiseProgress::ResultNotSaved(format!("{error:#}")));
                calibraw_core::diagnostics::record(format!(
                    "AI-denoise result write failed for {}: {error:#}",
                    path.display()
                ));
            }
        }
        job.ensure_not_cancelled()?;
        Ok(image)
    })
}

/// Where `model`'s file is extracted in `model_dir`.
fn model_path(model_dir: &Path, model: AiModel) -> PathBuf {
    model_dir.join(model.spec().artifact.cache_filename)
}

fn restore_saved_result(
    path: &Path,
    raw: &LoadedRaw,
    job: &JobContext<AiDenoisedImage, AiDenoiseProgress>,
) -> Result<AiDenoisedImage> {
    job.progress(AiDenoiseProgress::Phase {
        phase: "Restoring saved AI denoise",
        completed: 0,
        total: 0,
    });
    let error = match load_saved_result(path, raw) {
        Ok(Some(image)) => {
            calibraw_core::diagnostics::record(format!(
                "AI-denoise worker restored {} without model inference",
                path.display()
            ));
            return Ok(image);
        }
        Ok(None) => anyhow::anyhow!("no saved AI-denoise result at {}", path.display()),
        Err(error) => {
            log::warn!(
                "discarding invalid AI-denoise result {}: {error:#}",
                path.display()
            );
            if let Err(remove_error) = fs::remove_file(path) {
                if remove_error.kind() != std::io::ErrorKind::NotFound {
                    log::warn!(
                        "could not remove invalid AI-denoise result {}: {remove_error}",
                        path.display()
                    );
                }
            }
            error
        }
    };
    calibraw_core::diagnostics::record(format!(
        "AI-denoise worker could not restore a saved result: {error:#}"
    ));
    job.progress(AiDenoiseProgress::SavedResultUnusable);
    Err(error)
}

fn ensure_not_cancelled(cancellation: &AtomicBool) -> Result<()> {
    anyhow::ensure!(
        !cancellation.load(Ordering::Acquire),
        "AI denoise cancelled"
    );
    Ok(())
}

fn ensure_models(
    quality: AiDenoiseQuality,
    model_dir: &Path,
    files: ModelFiles,
    job: &JobContext<AiDenoisedImage, AiDenoiseProgress>,
) -> Result<()> {
    let models = quality.models().map(AiModel::spec);
    if models
        .iter()
        .all(|spec| spec.is_installed(&model_path(model_dir, spec.id)))
    {
        return Ok(());
    }
    // A cancelled check says nothing about the files.
    job.ensure_not_cancelled()?;
    fs::create_dir_all(model_dir)
        .with_context(|| format!("create AI denoise model cache {}", model_dir.display()))?;

    let package = model_dir.join(quality.package().artifact.cache_filename);
    job.install_package(quality.package(), &package, files)?;
    job.ensure_not_cancelled()?;
    job.progress(AiDenoiseProgress::Phase {
        phase: "Extracting AI denoise models",
        completed: 0,
        total: 0,
    });
    for spec in models {
        extract_model(&package, spec, &model_path(model_dir, spec.id))?;
    }
    if let Err(error) = fs::remove_file(&package) {
        log::warn!(
            "could not remove verified denoise package {} after extraction: {error}",
            package.display()
        );
    }
    Ok(())
}

fn extract_model(package: &Path, spec: &ModelSpec, destination: &Path) -> Result<()> {
    if spec.is_installed(destination) {
        return Ok(());
    }
    ensure_running()?;
    let ModelSource::Package { member } = spec.source else {
        anyhow::bail!("{} is not part of the denoise package", spec.artifact.name);
    };
    let file = File::open(package).with_context(|| format!("open {}", package.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("read denoise ZIP")?;
    let mut source = archive
        .by_name(member)
        .with_context(|| format!("find {member} in denoise package"))?;
    let expected_bytes = spec.artifact.bytes;
    anyhow::ensure!(
        source.size() == expected_bytes,
        "{member} declares {} bytes, expected {expected_bytes}",
        source.size()
    );
    install_artifact_from_reader(destination, spec.artifact, &mut source, ensure_running)
        .with_context(|| format!("extract {member} from denoise package"))
}
