//! The library's file actions, which copy, move or delete photos and folders
//! on a worker: pastes, duplicates, imports and folder operations. They show,
//! and can be cancelled, in the toolbar indicator while the app stays usable,
//! or in a dialog that holds it where the platform runs long tasks in a service
//! (`app::background_tasks`).

use super::*;
use crate::ui::background_tasks::{BackgroundTaskId, BackgroundTaskView};

/// How long an action runs before it shows: most end sooner, and the toolbar
/// button or the dialog would only flash up.
const SHOWN_AFTER: Duration = Duration::from_millis(400);

/// A running file action, which ends with a `T`.
pub(super) struct FileAction<T> {
    receiver: mpsc::Receiver<T>,
    steps: JobSteps,
    /// Short, for the toolbar or the dialog.
    title: &'static str,
    /// What it does, as the library's status says it.
    detail: String,
    started: Instant,
}

impl<T: Send + 'static> FileAction<T> {
    /// Runs `work` on a worker called `thread`, in `steps` steps.
    pub(super) fn start(
        context: &egui::Context,
        thread: &str,
        title: &'static str,
        detail: String,
        steps: usize,
        work: impl FnOnce(&JobSteps) -> T + Send + 'static,
    ) -> io::Result<Self> {
        let steps = JobSteps::new(steps);
        let worker_steps = steps.clone();
        let (sender, receiver) = mpsc::channel();
        let repaint = context.clone();
        std::thread::Builder::new()
            .name(thread.to_owned())
            .spawn(move || {
                let _ = sender.send(work(&worker_steps));
                repaint.request_repaint();
            })?;
        Ok(Self {
            receiver,
            steps,
            title,
            detail,
            started: Instant::now(),
        })
    }

    /// The result of the action in `running` once it ended, which leaves
    /// `None` there; an error when its worker stopped without one.
    pub(super) fn take_finished(running: &mut Option<Self>) -> Option<Result<T, mpsc::RecvError>> {
        let result = match running.as_ref()?.receiver.try_recv() {
            Ok(result) => Ok(result),
            Err(mpsc::TryRecvError::Disconnected) => Err(mpsc::RecvError),
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        *running = None;
        Some(result)
    }
}

impl<T> FileAction<T> {
    fn view(&self) -> BackgroundTaskView {
        let (done, total) = self.steps.done();
        BackgroundTaskView {
            id: BackgroundTaskId::LibraryFiles,
            title: self.title.to_owned(),
            detail: self.detail.clone(),
            progress: (total > 1).then(|| done as f32 / total as f32),
            steps: (total > 1).then(|| format!("{done} / {total}")),
            tiles: None,
            cancelling: self.steps.cancelled(),
        }
    }
}

impl LibraryState {
    /// The steps of the running file action, and how long it has run.
    fn running_file_action(&self) -> Option<(&JobSteps, Duration)> {
        fn running<T>(action: &FileAction<T>) -> (&JobSteps, Duration) {
            (&action.steps, action.started.elapsed())
        }
        self.asset_transfer
            .as_ref()
            .map(running)
            .or_else(|| self.raw_import.as_ref().map(running))
            .or_else(|| self.folder_operation.as_ref().map(running))
    }

    pub(crate) fn file_action_running(&self) -> bool {
        self.running_file_action().is_some()
    }

    /// The running file action as the toolbar or the dialog shows it.
    pub(crate) fn file_action_task(&self) -> Option<BackgroundTaskView> {
        self.asset_transfer
            .as_ref()
            .map(FileAction::view)
            .or_else(|| self.raw_import.as_ref().map(FileAction::view))
            .or_else(|| self.folder_operation.as_ref().map(FileAction::view))
    }

    /// How long until the running file action shows; `None` once it does, or
    /// while none runs.
    pub(crate) fn file_action_shows_in(&self) -> Option<Duration> {
        let (_, running_for) = self.running_file_action()?;
        SHOWN_AFTER
            .checked_sub(running_for)
            .filter(|remaining| !remaining.is_zero())
    }

    pub(crate) fn cancel_file_action(&self) {
        if let Some((steps, _)) = self.running_file_action() {
            steps.cancel();
        }
    }
}
