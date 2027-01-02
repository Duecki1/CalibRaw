//! Work that runs in the background: exports, Edit Replays and the Library's
//! merges and file actions. Views follow it through the toolbar indicator
//! or, where the platform runs long tasks in a service, through a blocking
//! progress dialog; results arrive as a status notice or, for failures, the
//! shared error dialog.

use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::ui::background_tasks::{BackgroundTaskId, BackgroundTaskView};
use crate::ui::progress_dialog::{ProgressCancel, ProgressDialog, TaskDone};
impl CalibRawApp {
    /// The running background tasks to show, export first.
    fn background_tasks(&self, ctx: &egui::Context) -> Vec<BackgroundTaskView> {
        let mut tasks = Vec::new();
        if let Some(task) = self.export.task.as_ref() {
            tasks.push(export_task_view(task));
        }
        if let Some(task) = self.library.merge_task() {
            tasks.push(task);
        }
        match self.library.file_action_shows_in() {
            Some(remaining) => ctx.request_repaint_after(remaining),
            None => tasks.extend(self.library.file_action_task()),
        }
        tasks
    }

    /// The toolbar indicator. Shows nothing while no task runs, and nothing
    /// at all where tasks run in a service: there they show in
    /// [`Self::show_background_task_dialog`] instead.
    pub(crate) fn show_background_tasks(&mut self, ui: &mut egui::Ui) {
        if self.caps().tasks_run_in_service {
            return;
        }
        let tasks = self.background_tasks(ui.ctx());
        if tasks.is_empty() {
            return;
        }
        let tip = self.progress_tip(ui.ctx());
        if let Some(id) = crate::ui::background_tasks::show_indicator(ui, &tasks, tip) {
            self.cancel_background_task(id);
        }
    }

    /// Where the platform runs long tasks in a service, exports, merges and
    /// file actions show their progress as a blocking dialog; the input blocker of
    /// `android_foreground_task_active` covers the rest of the app. Returns
    /// without a task, and while a batch export asks about its photos.
    pub(crate) fn show_background_task_dialog(&mut self, ctx: &egui::Context) {
        if !self.caps().tasks_run_in_service || self.batch_edits_question().is_some() {
            return;
        }
        let Some(task) = self.background_tasks(ctx).into_iter().next() else {
            return;
        };
        let tip = self.progress_tip(ctx);
        let (dialog_id, done) = match task.id {
            BackgroundTaskId::Export => (
                "background-task-progress-export",
                TaskDone::Notice(tr("Export finished")),
            ),
            BackgroundTaskId::Merge => (
                "background-task-progress-merge",
                TaskDone::Notice(tr("Merge finished")),
            ),
            BackgroundTaskId::LibraryFiles => (
                "background-task-progress-library-files",
                TaskDone::LibraryStatus(tr("Library")),
            ),
        };
        let progress = background_task_progress(&task);
        let cancel = if task.cancelling {
            ProgressCancel::Stopping
        } else {
            ProgressCancel::Offered
        };
        if (ProgressDialog {
            id: dialog_id,
            title: &task.title,
            tiles: task.tiles.as_ref(),
            progress: &progress,
            cancel,
            warning: None,
            tip,
            done,
        })
        .show(ctx)
        {
            self.cancel_background_task(task.id);
        }
    }

    fn cancel_background_task(&mut self, id: BackgroundTaskId) {
        match id {
            BackgroundTaskId::Export => {
                self.cancel_export_task();
            }
            BackgroundTaskId::Merge => {
                self.library.cancel_merge();
                self.egui_ctx.request_repaint();
            }
            BackgroundTaskId::LibraryFiles => {
                self.library.cancel_file_action();
                self.egui_ctx.request_repaint();
            }
        }
    }

    /// Reports a finished merge, and opens it in Develop
    /// when the user asked to.
    pub(super) fn poll_merge(&mut self, frame: &eframe::Frame) {
        use crate::ui::library::MergeOutcome;
        let Some((kind, outcome)) = self.library.poll_merge(&self.egui_ctx) else {
            return;
        };
        match outcome {
            MergeOutcome::Saved(saved) => {
                let arguments = [
                    ("kind", &kind.title() as &dyn std::fmt::Display),
                    ("name", &saved.name),
                ];
                let mut message = match (saved.lens_uncorrected, saved.reduced) {
                    (true, true) => tr_fmt(
                        "{kind} saved at reduced size and without lens correction, as no lens profile matches: {name}",
                        &arguments,
                    ),
                    (true, false) => tr_fmt(
                        "{kind} saved without lens correction, as no lens profile matches: {name}",
                        &arguments,
                    ),
                    (false, true) => tr_fmt(
                        "{kind} saved at reduced size, the largest CalibRaw opens: {name}",
                        &arguments,
                    ),
                    (false, false) => tr_fmt("{kind} saved: {name}", &arguments),
                };
                if saved.left_out > 0 {
                    message.push_str(" · ");
                    message.push_str(&tr_fmt(
                        "Photos left out because they could not be aligned: {count}",
                        &[("count", &saved.left_out)],
                    ));
                }
                self.library.set_status(message.clone());
                self.announce(message);
                if saved.open {
                    if self.caps().has_media_library() {
                        self.library.clear_selection();
                    }
                    self.open_photo(saved.photo, frame);
                }
            }
            MergeOutcome::Cancelled => {
                self.ui.notice = Some(tr_fmt("{kind} cancelled.", &[("kind", &kind.title())]));
            }
            MergeOutcome::Failed(error) => self.report_error(kind.error_kind(), error),
        }
        self.egui_ctx.request_repaint();
    }
}

fn export_task_view(task: &ExportTask) -> BackgroundTaskView {
    let title = match task.kind {
        ExportTaskKind::Replay => tr("Edit Replay").to_owned(),
        ExportTaskKind::Masks => tr("Mask export").to_owned(),
        _ if task.total > 1 => tr_fmt(
            "Exporting {completed} / {total}",
            &[
                ("completed", &task.completed.min(task.total)),
                ("total", &task.total),
            ],
        ),
        _ => tr("Exporting").to_owned(),
    };
    // Before the first tile there is nothing to measure.
    let measurable = task.total_tiles > 0 || task.progress > 0.0;
    BackgroundTaskView {
        id: BackgroundTaskId::Export,
        title,
        detail: task.phase.clone(),
        progress: measurable.then_some(task.progress.clamp(0.0, 1.0)),
        steps: task.steps_text(),
        tiles: task.tiles.clone(),
        cancelling: task.cancelling,
    }
}

/// The task's progress as the blocking foreground dialog draws it: a share of
/// the whole task with the running phase beside it, since images and tiles
/// mix while it advances.
fn background_task_progress(task: &BackgroundTaskView) -> ForegroundProgress {
    let progress = match task.progress {
        Some(fraction) => ForegroundProgress::fraction(fraction, task.detail.as_str()),
        None => ForegroundProgress::indeterminate(task.detail.as_str()),
    };
    match &task.steps {
        Some(steps) => progress.with_detail(steps.as_str()),
        None => progress,
    }
}
