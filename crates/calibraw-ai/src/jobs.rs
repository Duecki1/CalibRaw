//! The worker thread every AI job runs on: it reports downloads and progress,
//! turns a panic inside ONNX Runtime into an error, always ends with
//! `AiJobEvent::Finished` and records how long the job took in
//! `diagnostics` ("AI job calibraw-onnx-mask finished in 18.81 s"). A job
//! that succeeds keeps its models' run times (`run_times`).

use crate::job_stop::JobStop;
use crate::registry::install::{ModelDownloadProgress, ModelInstallSpec};
use crate::registry::ModelSpec;
use crate::run_times::JobRuns;
use anyhow::Result;
use calibraw_core::system_memory::PromptHeapRelease;
use std::{
    panic::AssertUnwindSafe,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::Instant,
};

/// What an AI job may download: only what the user accepted in the consent
/// dialog, which shows the model and the ONNX Runtime downloads it asks
/// about. A job downloads nothing else; something missing fails it, asking
/// the user to consent again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AiDownloads {
    /// The job's own models.
    pub models: ModelFiles,
    /// The automatic ONNX Runtime.
    pub runtime: bool,
}

impl AiDownloads {
    /// For a job that runs without asking: nothing downloads.
    pub const NONE: Self = Self {
        models: ModelFiles::Installed,
        runtime: false,
    };
}

/// Which files an AI job may run its models from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelFiles {
    /// The current files, which must be installed.
    #[default]
    Installed,
    /// The current files, downloading those that are missing.
    Download,
    /// Installed files only, also those that current files replaced, which
    /// the user chose to keep using.
    /// migration: remove in v1.9.0, with `registry::previous`.
    Previous,
}

impl ModelFiles {
    pub fn may_download(self) -> bool {
        self == Self::Download
    }
}

/// What a running AI job reports: `T` is its result, `P` its own progress.
#[derive(Debug)]
pub enum AiJobEvent<T, P> {
    DownloadProgress(ModelDownloadProgress),
    Progress(P),
    /// The last event. An error carries its whole chain of causes.
    Finished(Result<T, String>),
}

/// How a kind of job names itself in its thread and its errors.
pub(crate) struct JobKind {
    pub(crate) thread: &'static str,
    /// Completes "could not start {worker}".
    pub(crate) worker: &'static str,
    /// The error a panic becomes, followed by the panic's message.
    pub(crate) panicked: &'static str,
    /// The error a cancelled job ends with.
    pub(crate) cancelled: &'static str,
}

/// A running job's side of its event channel.
pub(crate) struct JobContext<T, P> {
    kind: &'static JobKind,
    events: mpsc::Sender<AiJobEvent<T, P>>,
    cancellation: Arc<AtomicBool>,
}

impl<T, P> JobContext<T, P> {
    pub(crate) fn ensure_not_cancelled(&self) -> Result<()> {
        anyhow::ensure!(
            !self.cancellation.load(Ordering::Acquire),
            "{}",
            self.kind.cancelled
        );
        Ok(())
    }

    pub(crate) fn cancellation(&self) -> &AtomicBool {
        &self.cancellation
    }

    pub(crate) fn progress(&self, progress: P) {
        let _ = self.events.send(AiJobEvent::Progress(progress));
    }

    /// Makes sure a verified copy of `spec`'s model that `files` allows is at
    /// `path`, stopping when the job is cancelled.
    pub(crate) fn install(&self, spec: &ModelSpec, path: &Path, files: ModelFiles) -> Result<()> {
        spec.ensure_installed(
            path,
            files,
            |progress| self.download_progress(progress),
            || self.ensure_not_cancelled(),
        )
    }

    /// `install` for a package rather than a single model.
    pub(crate) fn install_package(
        &self,
        package: &ModelInstallSpec,
        path: &Path,
        files: ModelFiles,
    ) -> Result<()> {
        package.ensure_installed(
            path,
            files.may_download(),
            |progress| self.download_progress(progress),
            || self.ensure_not_cancelled(),
        )
    }

    fn download_progress(&self, progress: ModelDownloadProgress) {
        let _ = self.events.send(AiJobEvent::DownloadProgress(progress));
    }
}

/// Runs `run` on a new thread and returns its events. The receiver always
/// gets `Finished`, also when the thread cannot start or `run` panics.
pub(crate) fn spawn_job<T, P>(
    kind: &'static JobKind,
    cancellation: Arc<AtomicBool>,
    run: impl FnOnce(&JobContext<T, P>) -> Result<T> + Send + 'static,
) -> mpsc::Receiver<AiJobEvent<T, P>>
where
    T: Send + 'static,
    P: Send + 'static,
{
    let (sender, receiver) = mpsc::channel();
    let context = JobContext {
        kind,
        events: sender.clone(),
        cancellation,
    };
    let spawn = std::thread::Builder::new()
        .name(kind.thread.to_owned())
        .spawn(move || {
            let started = Instant::now();
            // Memory a model frees between its nodes must not stay with the
            // process, where the system may end the app for it.
            let heap_release = PromptHeapRelease::begin();
            let runs = JobRuns::begin();
            let stop = JobStop::begin(Arc::clone(&context.cancellation), kind.cancelled);
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| run(&context)))
                .unwrap_or_else(|panic| {
                    let message = panic
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("unknown ONNX Runtime failure");
                    Err(anyhow::anyhow!("{}: {message}", kind.panicked))
                });
            let seconds = started.elapsed().as_secs_f64();
            drop(stop);
            runs.end(result.is_ok());
            drop(heap_release);
            // Return freed activation/weight pages to the OS on a background
            // thread so low-RAM Linux and Android devices do not hold dead
            // heap pages beside the RAW preview.
            calibraw_core::system_memory::release_free_heap();
            calibraw_core::diagnostics::record(match &result {
                Ok(_) => format!("AI job {} finished in {seconds:.2} s", kind.thread),
                Err(error) => format!(
                    "AI job {} failed after {seconds:.2} s: {error:#}",
                    kind.thread
                ),
            });
            let _ = context.events.send(AiJobEvent::Finished(
                result.map_err(|error| format!("{error:#}")),
            ));
        });
    if let Err(error) = spawn {
        let _ = sender.send(AiJobEvent::Finished(Err(format!(
            "could not start {}: {error}",
            kind.worker
        ))));
    }
    receiver
}

#[cfg(test)]
mod tests {
    use super::{spawn_job, AiJobEvent, JobKind};
    use std::sync::{atomic::AtomicBool, Arc};

    const TEST_JOB: JobKind = JobKind {
        thread: "calibraw-test-job",
        worker: "test worker",
        panicked: "ONNX Runtime terminated the test job",
        cancelled: "test job cancelled",
    };

    fn finish(receiver: std::sync::mpsc::Receiver<AiJobEvent<u32, u32>>) -> Vec<String> {
        receiver
            .into_iter()
            .map(|event| match event {
                AiJobEvent::DownloadProgress(progress) => format!("download {}", progress.label),
                AiJobEvent::Progress(step) => format!("progress {step}"),
                AiJobEvent::Finished(Ok(value)) => format!("ok {value}"),
                AiJobEvent::Finished(Err(error)) => format!("err {error}"),
            })
            .collect()
    }

    #[test]
    fn a_cancelled_job_ends_with_its_cancellation_error() {
        let receiver = spawn_job::<u32, u32>(&TEST_JOB, Arc::new(AtomicBool::new(true)), |job| {
            job.ensure_not_cancelled()?;
            Ok(1)
        });
        assert_eq!(finish(receiver), ["err test job cancelled"]);
    }
}
