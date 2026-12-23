//! How long each model of a quality took on this device: the sum of one
//! job's runs of the model, on the GPU or on the CPU, over the last few jobs.
//! The quality ratings (`suitability`) use them in place of their estimate
//! once a quality's model has run here. A model's time depends on the
//! quality using it (Subject High runs BiRefNet twice per mask, People High
//! once per person), so times are kept per quality; a job declares its
//! quality (`declare_quality`), and the runs of a job that declares none are
//! only logged.
//!
//! Runs and the sessions loaded for them are noted on the job's thread
//! (`FallbackSession::run_with_fallback`, `slot`) and kept when the job
//! succeeds (`spawn_job`). Loading counts because a job of several models
//! loads them again each time (`slot` keeps one load unit, such as SAM's
//! encoder and decoder), which often takes longer than the runs; downloads and the work before and after a run do not.
//! The times are saved in the model folder for one device; a file measured
//! on other hardware, such as a synced model folder, is ignored and replaced.

use crate::registry::AiModel;
use crate::suitability::QualityChoice;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

const FILE_NAME: &str = "run-times.json";
/// Layout of the file; a file of another version is ignored.
const VERSION: u32 = 1;
/// Jobs kept per model and device; their median is the model's time.
const KEPT_JOBS: usize = 5;

/// Where a model ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunDevice {
    Gpu,
    Cpu,
}

impl RunDevice {
    const fn label(self) -> &'static str {
        match self {
            Self::Gpu => "GPU",
            Self::Cpu => "CPU",
        }
    }
}

/// One model's time in the job on this thread.
struct JobRun {
    model: AiModel,
    device: RunDevice,
    elapsed: Duration,
}

/// The job on this thread so far.
#[derive(Default)]
struct Job {
    quality: Option<QualityChoice>,
    runs: Vec<JobRun>,
}

thread_local! {
    /// `None` outside a job.
    static JOB: RefCell<Option<Job>> = const { RefCell::new(None) };
}

/// Keeps the runs of the job on this thread as `quality`'s.
pub(crate) fn declare_quality(quality: QualityChoice) {
    JOB.with_borrow_mut(|job| {
        if let Some(job) = job {
            job.quality = Some(quality);
        }
    });
}

/// Adds `elapsed` to `model`'s time on `device` in the job on this thread.
/// Outside a job it is not kept.
pub(crate) fn note_run(model: AiModel, device: RunDevice, elapsed: Duration) {
    JOB.with_borrow_mut(|job| {
        let Some(Job { runs, .. }) = job else {
            return;
        };
        match runs
            .iter_mut()
            .find(|run| run.model == model && run.device == device)
        {
            Some(run) => run.elapsed += elapsed,
            None => runs.push(JobRun {
                model,
                device,
                elapsed,
            }),
        }
    });
}

/// Runs `run` without adding its runs to the job on this thread, for work that
/// only some jobs need and that is not part of its quality's time.
pub(crate) fn unrated<T>(run: impl FnOnce() -> T) -> T {
    let job = JOB.take();
    let result = run();
    JOB.set(job);
    result
}

/// Collects the runs of the job on this thread while it lives.
pub(crate) struct JobRuns(());

impl JobRuns {
    pub(crate) fn begin() -> Self {
        JOB.set(Some(Job::default()));
        Self(())
    }

    /// Keeps the job's run times if it succeeded. A failed or cancelled job
    /// may have stopped part way, so its times are dropped.
    pub(crate) fn end(self, succeeded: bool) {
        let job = JOB.take().unwrap_or_default();
        if succeeded && !job.runs.is_empty() {
            record(job.quality, &job.runs);
        }
    }
}

impl Drop for JobRuns {
    fn drop(&mut self) {
        JOB.set(None);
    }
}

/// The saved times. Serialized; keep the names stable.
#[derive(Debug, Default, Serialize, Deserialize)]
struct RunTimesFile {
    version: u32,
    /// The hardware the times were measured on (`device_key`).
    device: String,
    /// By the quality's key (`QualityChoice::key`), then the model's cache
    /// file name, which changes with the model.
    qualities: BTreeMap<String, BTreeMap<String, ModelTimes>>,
}

/// Seconds of a model's last `KEPT_JOBS` jobs on each device, oldest first.
#[derive(Debug, Default, Serialize, Deserialize)]
struct ModelTimes {
    #[serde(default)]
    gpu: Vec<f32>,
    #[serde(default)]
    cpu: Vec<f32>,
}

impl ModelTimes {
    fn on(&self, device: RunDevice) -> &Vec<f32> {
        match device {
            RunDevice::Gpu => &self.gpu,
            RunDevice::Cpu => &self.cpu,
        }
    }

    fn on_mut(&mut self, device: RunDevice) -> &mut Vec<f32> {
        match device {
            RunDevice::Gpu => &mut self.gpu,
            RunDevice::Cpu => &mut self.cpu,
        }
    }
}

/// The times of this device, read from the file the first time they are
/// needed.
static STORE: Mutex<Option<RunTimesFile>> = Mutex::new(None);

fn store() -> MutexGuard<'static, Option<RunTimesFile>> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn path() -> PathBuf {
    crate::config::model_root().join(FILE_NAME)
}

/// The editor's GPU and the CPU's thread count: run times measured with
/// other hardware do not apply.
fn device_key() -> String {
    let gpu = crate::placement::editor_gpu().map_or_else(
        || "no GPU".to_owned(),
        |gpu| {
            format!(
                "{} {:04x}:{:04x} {:?}",
                gpu.name(),
                gpu.vendor_id(),
                gpu.device_id(),
                gpu.backend()
            )
        },
    );
    let threads = std::thread::available_parallelism().map_or(0, usize::from);
    format!("{gpu}; {threads} CPU threads")
}

/// This device's times, loading them on first use.
fn loaded(store: &mut Option<RunTimesFile>) -> &mut RunTimesFile {
    store.get_or_insert_with(|| {
        let device = device_key();
        let saved = std::fs::read(path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<RunTimesFile>(&bytes).ok())
            .filter(|file| file.version == VERSION && file.device == device);
        saved.unwrap_or(RunTimesFile {
            version: VERSION,
            device,
            qualities: BTreeMap::new(),
        })
    })
}

fn record(quality: Option<QualityChoice>, runs: &[JobRun]) {
    for run in runs {
        calibraw_core::diagnostics::record(format!(
            "AI run time: {} {:.3} s on the {}{}",
            run.model.spec().artifact.name,
            run.elapsed.as_secs_f32(),
            run.device.label(),
            quality.map_or_else(String::new, |quality| format!(" ({})", quality.key())),
        ));
    }
    let Some(quality) = quality else {
        return;
    };
    let mut store = store();
    let file = loaded(&mut store);
    let models = file.qualities.entry(quality.key().to_owned()).or_default();
    for run in runs {
        let times = models
            .entry(run.model.spec().artifact.cache_filename.to_owned())
            .or_default()
            .on_mut(run.device);
        times.push(run.elapsed.as_secs_f32());
        if times.len() > KEPT_JOBS {
            times.remove(0);
        }
    }
    let saved = serde_json::to_vec_pretty(&*file)
        .map_err(std::io::Error::other)
        .and_then(|bytes| {
            let path = path();
            let temporary = path.with_extension("json.tmp");
            std::fs::write(&temporary, bytes)?;
            std::fs::rename(&temporary, &path)
        });
    if let Err(error) = saved {
        log::warn!("could not save AI run times: {error}");
    }
}

/// The median of `model`'s last jobs for `quality` on `device` here, in
/// seconds; `None` until it has run there.
pub(crate) fn measured_seconds(
    quality: QualityChoice,
    model: AiModel,
    device: RunDevice,
) -> Option<f32> {
    let mut store = store();
    let times = loaded(&mut store)
        .qualities
        .get(quality.key())?
        .get(model.spec().artifact.cache_filename)?
        .on(device);
    let mut sorted = times.clone();
    sorted.sort_by(f32::total_cmp);
    sorted.get(sorted.len() / 2).copied()
}
