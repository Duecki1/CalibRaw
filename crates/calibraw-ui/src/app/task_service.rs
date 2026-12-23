//! Long tasks where the platform runs them in a service (Android): the task's
//! notification with the time it still takes, the notification of how it
//! went, and what the app gives up while its window is away.
//!
//! The task is whatever blocking progress dialog the frame shows, so every
//! task with a dialog goes on in the background and has a notification. While
//! the window is away the platform keeps running the app's frames without
//! drawing them (`platform::android::background`), so results are applied,
//! saved and followed by the next photo exactly as in front.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::platform::{TaskNotification, TaskOutcome};
use crate::ui::progress_dialog::{ProgressCancel, ShownProgress};
use std::time::SystemTime;

/// How long a task may show no dialog before it counts as finished: one task
/// may run several jobs with a frame or two between them.
const SETTLE: Duration = Duration::from_secs(1);
/// The least progress a time estimate is measured on, as a time and a share
/// of the task; less would guess from start-up work.
const MEASURED_TIME: Duration = Duration::from_secs(5);
const MEASURED_SHARE: f32 = 0.02;

/// The long task the platform's service runs for.
#[derive(Default)]
pub(crate) struct TaskServiceState {
    running: Option<RunningTask>,
    /// The window was away in the last frame.
    away: bool,
    /// The previews were dropped to free memory while the window is away.
    pub(in crate::app) previews_dropped: bool,
    /// A finished export to share once the app is in front: Android opens no
    /// share sheet for an app that is not.
    pub(in crate::app) share_when_back: Option<FinishedShare>,
}

/// Published files the person asked to share.
pub(in crate::app) struct FinishedShare {
    pub(in crate::app) uris: Vec<String>,
    /// Where they were exported to, for messages.
    pub(in crate::app) location: String,
    pub(in crate::app) mime_type: &'static str,
}

struct RunningTask {
    title: String,
    started_at: SystemTime,
    last_shown: Instant,
    /// The dialog was gone in the last frame.
    interrupted: bool,
    cancelled: bool,
    time_left: TimeLeft,
    /// The status line and whether an error was open when the task started,
    /// to tell what the task itself reported.
    notice_before: Option<String>,
    error_before: bool,
}

/// Estimates how long a task still takes from how fast it got as far as it
/// is. Starts over when its progress does, as when the next model downloads.
#[derive(Default)]
struct TimeLeft {
    from: Option<(Instant, f32)>,
    last: f32,
}

impl TimeLeft {
    /// Notes the completed `fraction` at `now` and returns the time left,
    /// `None` while there is too little to go by.
    fn note(&mut self, now: Instant, fraction: Option<f32>) -> Option<Duration> {
        let Some(fraction) = fraction else {
            self.from = None;
            return None;
        };
        // A batch's share may step back a little between two photos.
        if self.from.is_none() || fraction + 0.005 < self.last {
            self.from = Some((now, fraction));
        }
        self.last = fraction;
        let (since, start) = self.from?;
        let elapsed = now.saturating_duration_since(since);
        let done = fraction - start;
        if elapsed < MEASURED_TIME || done < MEASURED_SHARE {
            return None;
        }
        Some(elapsed.mul_f32((1.0 - fraction).max(0.0) / done))
    }
}

/// The time left in whole minutes, rounded up, as it changes too much to
/// show seconds.
fn time_left_text(left: Duration) -> String {
    let minutes = left.as_secs().div_ceil(60);
    if minutes <= 1 {
        tr("Less than a minute left").to_owned()
    } else if minutes < 60 {
        tr_fmt("About {minutes} min left", &[("minutes", &minutes)])
    } else {
        tr_fmt(
            "About {hours} h {minutes} min left",
            &[("hours", &(minutes / 60)), ("minutes", &(minutes % 60))],
        )
    }
}

impl CalibRawApp {
    /// Whether the app runs without its window.
    pub(in crate::app) fn window_away(&self) -> bool {
        self.task_service.away
    }

    /// Notices that the window went away or came back, and passes on a Cancel
    /// from the notification. Runs before the frame's dialogs.
    pub(in crate::app) fn begin_task_service_frame(&mut self, ctx: &egui::Context) {
        let away = !self.platform.is_visible();
        if away != std::mem::replace(&mut self.task_service.away, away) {
            if away {
                self.free_memory_for_background_task();
            } else {
                self.return_to_front();
            }
        }
        if away {
            self.drop_unused_previews();
        }
        if self.platform.take_task_cancel_request() {
            ShownProgress::request_cancel(ctx);
        }
    }

    /// Follows the task whose dialog the frame shows, and announces the end
    /// of one that is done. Runs after the frame's dialogs and saves.
    pub(in crate::app) fn sync_task_service(
        &mut self,
        ctx: &egui::Context,
        shown: Option<ShownProgress>,
    ) {
        // A question to the person stops the task until they are back.
        let waiting = self.task_service.away
            && (self.ai.consent.is_some() || self.batch_edits_question().is_some());
        match shown.filter(|_| !waiting) {
            Some(shown) => self.follow_task(&shown),
            None => {
                let Some(task) = self.task_service.running.as_mut() else {
                    return;
                };
                task.interrupted = true;
                if task.last_shown.elapsed() < SETTLE || (!waiting && self.results_unsaved()) {
                    ctx.request_repaint_after(SETTLE);
                    return;
                }
                self.finish_task(waiting);
            }
        }
    }

    fn follow_task(&mut self, shown: &ShownProgress) {
        let now = Instant::now();
        // After a cancelled task the next dialog is another task's.
        let task = match self.task_service.running.take() {
            Some(task) if !(task.cancelled && task.interrupted) => task,
            _ => RunningTask {
                title: shown.title.clone(),
                started_at: SystemTime::now(),
                last_shown: now,
                interrupted: false,
                cancelled: false,
                time_left: TimeLeft::default(),
                notice_before: self.ui.notice.clone(),
                error_before: self.ui.error_dialogs.is_open(),
            },
        };
        let task = self.task_service.running.insert(task);
        task.title.clone_from(&shown.title);
        task.last_shown = now;
        task.interrupted = false;
        task.cancelled |= shown.cancel == ProgressCancel::Stopping;
        let time_left = task.time_left.note(now, shown.fraction);
        let text = match time_left.filter(|_| !task.cancelled) {
            Some(left) => format!("{} · {}", shown.phase, time_left_text(left)),
            None => shown.phase.clone(),
        };
        let notification = TaskNotification {
            title: &shown.title,
            text: &text,
            percent: shown
                .fraction
                .map(|fraction| (fraction.clamp(0.0, 1.0) * 100.0) as u8),
            can_cancel: shown.cancel == ProgressCancel::Offered && !task.cancelled,
            started_at: task.started_at,
            interrupted: &interruption(&shown.title),
            time_limit_text: tr("Open CalibRaw to continue."),
            data_sync: shown.data_sync,
        };
        if let Err(error) = self.platform.show_task(notification) {
            log::warn!("{error}");
        }
    }

    /// Whether what a finished task made still has to be saved. Only waited
    /// for while the window is away; in front, the person may be editing.
    fn results_unsaved(&self) -> bool {
        self.task_service.away
            && (matches!(self.save_status(), SaveStatus::Pending | SaveStatus::Saving)
                || !self.android.companion_publishes.is_empty())
    }

    /// Ends the running task, which only `waiting` for the person ends early.
    fn finish_task(&mut self, waiting: bool) {
        let Some(task) = self.task_service.running.take() else {
            return;
        };
        if self.task_service.away {
            // Android may end the process as soon as the service stops, when
            // the app was removed from the recent apps.
            self.persist_on_exit();
        }
        // In front, the app itself shows how the task went.
        let outcome = (self.task_service.away && !task.cancelled).then(|| {
            if waiting {
                return TaskOutcome {
                    title: task.title,
                    text: tr("Open CalibRaw to continue.").to_owned(),
                };
            }
            if let Some((title, message)) = self
                .ui
                .error_dialogs
                .current()
                .filter(|_| !task.error_before)
            {
                // The rest, such as a Java stack trace, is for the dialog.
                let cause = message.lines().next().unwrap_or_default();
                return TaskOutcome {
                    title: title.to_owned(),
                    text: cause.to_owned(),
                };
            }
            let said = self
                .ui
                .notice
                .clone()
                .filter(|notice| task.notice_before.as_ref() != Some(notice));
            TaskOutcome {
                title: tr("Finished").to_owned(),
                text: said.unwrap_or(task.title),
            }
        });
        if let Err(error) = self.platform.finish_task(outcome) {
            log::warn!("{error}");
        }
    }

    /// Ends the notification of a task that ends with the app.
    pub(in crate::app) fn end_task_service_on_exit(&mut self) {
        let interrupted = self
            .task_service
            .running
            .take()
            .filter(|task| !task.cancelled && !self.platform.is_visible());
        let outcome = interrupted.map(|task| interruption(&task.title));
        if let Err(error) = self.platform.finish_task(outcome) {
            log::warn!("{error}");
        }
    }

    /// Gives up what only a visible app needs, so that a task in the
    /// background leaves Android little reason to end the process.
    fn free_memory_for_background_task(&mut self) {
        self.release_optional_gpu_memory();
        self.sync_ai_runtime();
        calibraw_ai::release_idle_gpu_session();
        self.platform.release_free_memory();
    }

    /// Drops the previews of the open photo while an export or a merge runs
    /// without the window: neither reads them. AI jobs read the photo back
    /// from its preview, so they keep it, or release it themselves
    /// (`ai/preview_memory.rs`). A batch opens photo after photo, so this
    /// runs every frame.
    fn drop_unused_previews(&mut self) {
        let snapshot_task = self.export.task.is_some() || self.library.merge_running();
        let previews_read = self.foreground_operation_active()
            || self.ai.library_mask_refresh.is_some()
            || self.ai.update.is_some()
            || self.mask_source_pending()
            || self.inpaint_processing()
            || self.develop.running_load.is_some()
            || self.preview.fitted_rendering()
            || self.preview.fitted_rebuild.is_some();
        self.task_service.previews_dropped = snapshot_task && !previews_read;
        if self.task_service.previews_dropped && self.preview.gpu_pipeline.is_some() {
            drop(self.take_preview_pipeline_and_release_textures());
            self.preview.pending_stage = None;
            self.preview.quality_dirty = true;
            self.platform.release_free_memory();
        }
    }

    /// The window is back: the previews render again
    /// (`apply_pending_preview_quality`), and a finished export is shared.
    fn return_to_front(&mut self) {
        self.task_service.previews_dropped = false;
        self.sync_ai_runtime();
        if let Some(share) = self.task_service.share_when_back.take() {
            self.share_published(share);
        }
        self.egui_ctx.request_repaint();
    }
}

/// What to announce when the app ends during the task titled `task`.
fn interruption(task: &str) -> TaskOutcome {
    TaskOutcome {
        title: tr_fmt("Interrupted: {task}", &[("task", &task)]),
        text: tr("CalibRaw was closed before this was done. Open it to start again.").to_owned(),
    }
}
