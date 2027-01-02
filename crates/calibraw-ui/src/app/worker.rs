use super::job_state::ForegroundProgress;
use crate::i18n::tr_fmt;
use crate::platform::Platform;
use calibraw_ai::{AiJobEvent, ModelDownloadProgress};
use eframe::egui;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc, Arc,
};

pub(crate) fn spawn_ui_worker<T, F>(context: &egui::Context, work: F) -> mpsc::Receiver<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (sender, receiver) = mpsc::channel();
    let context = context.clone();
    std::thread::spawn(move || {
        let result = work();
        let _ = sender.send(result);
        context.request_repaint();
    });
    receiver
}

/// Work that goes step by step, such as photo by photo: how far it is and
/// whether it shall stop, shared by its worker and the view that shows it.
#[derive(Clone, Debug)]
pub(crate) struct JobSteps(Arc<JobStepsState>);

#[derive(Debug)]
struct JobStepsState {
    total: usize,
    done: AtomicUsize,
    cancelled: AtomicBool,
}

impl JobSteps {
    pub(crate) fn new(total: usize) -> Self {
        Self(Arc::new(JobStepsState {
            total,
            done: AtomicUsize::new(0),
            cancelled: AtomicBool::new(false),
        }))
    }

    /// Has the work stop before its next step, or within the running one
    /// where that asks [`Self::cancelled`] itself.
    pub(crate) fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    /// `items`, one a step, until the work is cancelled.
    pub(crate) fn each<'a, T: 'a>(
        &'a self,
        items: impl IntoIterator<Item = T, IntoIter: 'a>,
    ) -> impl Iterator<Item = T> + 'a {
        let mut items = items.into_iter();
        let mut running = false;
        std::iter::from_fn(move || {
            if std::mem::replace(&mut running, true) {
                self.0.done.fetch_add(1, Ordering::AcqRel);
            }
            if self.cancelled() {
                return None;
            }
            items.next()
        })
    }

    /// The steps done, of how many.
    pub(crate) fn done(&self) -> (usize, usize) {
        let total = self.0.total;
        (self.0.done.load(Ordering::Acquire).min(total), total)
    }
}

/// A preview tool's device resources. First use may spend seconds inside
/// the driver compiler, during which Android still needs to deliver Pause.
#[derive(Default)]
pub(super) enum PreviewToolGpu<T> {
    #[default]
    Unused,
    Compiling(mpsc::Receiver<T>),
    Ready(T),
    Failed,
}

impl<T: Send + 'static> PreviewToolGpu<T> {
    pub(super) fn ready(&mut self) -> Option<&mut T> {
        if let Self::Ready(tool) = self {
            Some(tool)
        } else {
            None
        }
    }

    pub(super) fn prepare(
        &mut self,
        ctx: &egui::Context,
        device: &eframe::wgpu::Device,
        build: fn(&eframe::wgpu::Device) -> T,
    ) -> Option<&mut T> {
        match self {
            Self::Unused => {
                let device = device.clone();
                *self = Self::Compiling(spawn_ui_worker(ctx, move || build(&device)));
            }
            Self::Compiling(receiver) => match receiver.try_recv() {
                Ok(tool) => *self = Self::Ready(tool),
                Err(mpsc::TryRecvError::Disconnected) => {
                    log::error!("Preview tool GPU setup stopped unexpectedly");
                    *self = Self::Failed;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            },
            Self::Ready(_) | Self::Failed => {}
        }
        self.ready()
    }
}

pub(crate) fn drain_worker_events<T>(
    receiver: Option<&mpsc::Receiver<T>>,
    is_terminal: impl Fn(&T) -> bool,
) -> (Vec<T>, bool) {
    let mut events = Vec::new();
    let mut disconnected = false;
    let Some(receiver) = receiver else {
        return (events, disconnected);
    };
    loop {
        match receiver.try_recv() {
            Ok(event) => {
                let terminal = is_terminal(&event);
                events.push(event);
                if terminal {
                    break;
                }
            }
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                disconnected = true;
                break;
            }
        }
    }
    (events, disconnected)
}

/// An AI job's report other than its result.
pub(crate) enum AiJobUpdate<P> {
    Download(ModelDownloadProgress),
    Progress(P),
}

/// Passes the AI job's reports since the last frame to `update`, in order,
/// and returns its result once it finished. A job whose worker stopped
/// without a result finishes with the error `stopped` makes.
///
/// A finished job has dropped its session and buffers, so the memory they
/// held is returned to the system through `platform`.
pub(crate) fn poll_ai_job<T, P>(
    platform: &dyn Platform,
    receiver: &mpsc::Receiver<AiJobEvent<T, P>>,
    stopped: impl FnOnce() -> String,
    mut update: impl FnMut(AiJobUpdate<P>),
) -> Option<Result<T, String>> {
    let (events, disconnected) = drain_worker_events(Some(receiver), |event| {
        matches!(event, AiJobEvent::Finished(_))
    });
    let mut finished = None;
    for event in events {
        match event {
            AiJobEvent::DownloadProgress(progress) => update(AiJobUpdate::Download(progress)),
            AiJobEvent::Progress(progress) => update(AiJobUpdate::Progress(progress)),
            AiJobEvent::Finished(result) => finished = Some(result),
        }
    }
    if finished.is_none() && disconnected {
        finished = Some(Err(stopped()));
    }
    if finished.is_some() {
        platform.release_free_memory();
    }
    finished
}

/// Progress of a model download, in megabytes.
pub(crate) fn model_download_progress(progress: ModelDownloadProgress) -> ForegroundProgress {
    ForegroundProgress::units(
        progress.downloaded,
        progress.total,
        Some("bytes".to_owned()),
        tr_fmt("Downloading {model}", &[("model", &progress.label)]),
    )
    .with_detail(megabytes_detail(progress))
    .for_data_sync()
}

/// "downloaded / total MB".
pub(crate) fn megabytes_detail(progress: ModelDownloadProgress) -> String {
    format!(
        "{:.1} / {:.1} MB",
        progress.downloaded as f64 / 1_000_000.0,
        progress.total as f64 / 1_000_000.0
    )
}
