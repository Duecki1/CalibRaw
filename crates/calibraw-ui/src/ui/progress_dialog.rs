//! Progress as every dialog, panel and dropdown shows it: the running phase
//! beside the completed percent, then the bar ([`progress_rows`]). The
//! blocking [`ProgressDialog`] adds a line of detail and a tip to read while
//! waiting (`ui::progress_tips`).

use std::time::Duration;

use eframe::egui::{self, Ui};

use crate::app::{ForegroundProgress, ForegroundProgressValue};
use crate::i18n::tr;
use crate::ui::progress_tips::ProgressTipView;
use crate::ui::tile_map::TileMap;

/// Whether a [`ProgressDialog`] offers Cancel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProgressCancel {
    /// Cancel and Escape stop the task.
    Offered,
    /// Cancel was chosen and the task is stopping: the button is disabled,
    /// the bar dims and stops, and the detail line says so.
    Stopping,
    /// The task cannot be stopped; the dialog has no buttons.
    Unavailable,
}

/// What the notification of a finished task says (`app::task_service`): a
/// title that names the result, above a text from where the variant says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskDone {
    /// The name of the open photo, which the task changed.
    OpenPhoto(&'static str),
    /// The notice the task leaves, such as where an export was saved.
    Notice(&'static str),
    /// The status the task leaves in the Library.
    LibraryStatus(&'static str),
}

impl TaskDone {
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::OpenPhoto(title) | Self::Notice(title) | Self::LibraryStatus(title) => title,
        }
    }
}

/// What the first [`ProgressDialog`] of a frame shows. The notification of a
/// running task repeats it (`app::task_service`), so every task with a dialog
/// has one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShownProgress {
    pub(crate) title: String,
    pub(crate) phase: String,
    pub(crate) fraction: Option<f32>,
    pub(crate) cancel: ProgressCancel,
    pub(crate) data_sync: bool,
    pub(crate) done: TaskDone,
}

impl ShownProgress {
    fn id() -> egui::Id {
        egui::Id::new("shown-progress-dialog")
    }

    fn cancel_id() -> egui::Id {
        egui::Id::new("progress-dialog-cancel-request")
    }

    /// The dialog this frame showed, once all of its dialogs were drawn.
    pub(crate) fn take(ctx: &egui::Context) -> Option<Self> {
        ctx.data_mut(|data| {
            // Meant for a dialog of this frame alone.
            data.remove::<bool>(Self::cancel_id());
            let shown = data.get_temp(Self::id());
            data.remove::<Self>(Self::id());
            shown
        })
    }

    /// Has the next dialog that offers Cancel answer as if it was chosen.
    pub(crate) fn request_cancel(ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(Self::cancel_id(), true));
    }

    fn take_cancel_request(ctx: &egui::Context) -> bool {
        ctx.data_mut(|data| data.remove_temp(Self::cancel_id()))
            .unwrap_or(false)
    }

    fn note(self, ctx: &egui::Context) {
        ctx.data_mut(|data| {
            if data.get_temp::<Self>(Self::id()).is_none() {
                data.insert_temp(Self::id(), self);
            }
        });
    }
}

/// A blocking progress dialog. It becomes a bottom sheet on phones, as every
/// [`moduwu_design::Dialog`] does.
pub(crate) struct ProgressDialog<'a> {
    pub(crate) id: &'a str,
    pub(crate) title: &'a str,
    /// The photo filling in as its tiles are done, above the progress.
    pub(crate) tiles: Option<&'a TileMap>,
    pub(crate) progress: &'a ForegroundProgress,
    pub(crate) cancel: ProgressCancel,
    /// A problem the task met and carries on past, such as photos that
    /// failed; shown in the warning colour below the detail.
    pub(crate) warning: Option<&'a str>,
    pub(crate) tip: ProgressTipView,
    pub(crate) done: TaskDone,
}

impl ProgressDialog<'_> {
    /// Shows the dialog this frame. Returns whether Cancel was chosen.
    pub(crate) fn show(self, ctx: &egui::Context) -> bool {
        let Self {
            id,
            title,
            tiles,
            progress,
            cancel,
            warning,
            tip,
            done,
        } = self;
        let stopping = cancel == ProgressCancel::Stopping;
        let body = |ui: &mut Ui| {
            let (fraction, units) = measure(&progress.value);
            if let Some(tiles) = tiles {
                tiles.show(ui, stopping);
                ui.add_space(moduwu_design::SPACE_MD);
            }
            progress_rows(ui, &progress.phase, fraction, title, stopping);
            let detail = if stopping {
                Some(tr("Stopping at the next safe point…"))
            } else {
                progress.detail.as_deref().or(units.as_deref())
            };
            if let Some(detail) = detail {
                ui.add_space(moduwu_design::SPACE_XS);
                ui.label(
                    egui::RichText::new(detail)
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
            }
            if let Some(warning) = warning {
                ui.add_space(moduwu_design::SPACE_XS);
                ui.label(
                    egui::RichText::new(warning)
                        .small()
                        .color(ui.visuals().warn_fg_color),
                );
            }
            ui.add_space(moduwu_design::SPACE_LG);
            crate::ui::progress_tips::show(ui, tip);
        };
        let dialog = moduwu_design::Dialog::new(id, title);
        let mut chosen =
            cancel == ProgressCancel::Offered && ShownProgress::take_cancel_request(ctx);
        if cancel == ProgressCancel::Unavailable {
            dialog.show(ctx, body);
        } else {
            dialog.show_with_footer(ctx, body, |ui| {
                chosen |= ui
                    .add_enabled_ui(!stopping, |ui| {
                        moduwu_design::secondary_button(ui, tr("Cancel"))
                    })
                    .inner
                    .clicked();
                if !chosen
                    && !stopping
                    && moduwu_design::dialog_keyboard_action(
                        ui,
                        moduwu_design::DialogKeyboard::CLOSE_ONLY,
                        false,
                    ) == moduwu_design::DialogAction::Cancel
                {
                    chosen = true;
                }
            });
        }
        ShownProgress {
            title: title.to_owned(),
            phase: progress.phase.clone(),
            fraction: measure(&progress.value).0,
            cancel: if chosen {
                ProgressCancel::Stopping
            } else {
                cancel
            },
            data_sync: progress.data_sync,
            done,
        }
        .note(ctx);
        // The bar eases and the tips take turns between progress events.
        ctx.request_repaint_after(Duration::from_millis(50));
        chosen
    }
}

/// The completed share of `value` in `0..=1`, `None` while it cannot be
/// measured, and its count as text where it counts units.
fn measure(value: &ForegroundProgressValue) -> (Option<f32>, Option<String>) {
    match value {
        ForegroundProgressValue::Units {
            completed,
            total,
            unit,
        } if *total > 0 => {
            let units = unit.as_deref().map_or_else(
                || format!("{completed} / {total}"),
                |unit| format!("{completed} / {total} {unit}"),
            );
            (
                Some((*completed as f32 / *total as f32).clamp(0.0, 1.0)),
                Some(units),
            )
        }
        // The task's units mix as it runs, so only a share of the whole
        // accompanies the bar.
        ForegroundProgressValue::Fraction { fraction } => (Some(fraction.clamp(0.0, 1.0)), None),
        ForegroundProgressValue::Units { .. } | ForegroundProgressValue::Indeterminate => {
            (None, None)
        }
    }
}

/// `phase` beside the whole percent of `fraction` (none while it cannot be
/// measured), then the bar, which `label` names for assistive technology.
/// A `still` bar is dimmed and does not animate, as while a task stops.
pub(crate) fn progress_rows(
    ui: &mut Ui,
    phase: &str,
    fraction: Option<f32>,
    label: &str,
    still: bool,
) {
    let fraction = fraction.map(|fraction| fraction.clamp(0.0, 1.0));
    ui.horizontal_top(|ui| {
        let percent = fraction.map(|fraction| {
            egui::WidgetText::from(
                egui::RichText::new(format!("{:.0}%", fraction * 100.0)).strong(),
            )
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            )
        });
        let percent_width = percent
            .as_ref()
            .map_or(0.0, |galley| galley.size().x + moduwu_design::SPACE_SM);
        ui.allocate_ui_with_layout(
            egui::vec2((ui.available_width() - percent_width).max(1.0), 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| ui.add(egui::Label::new(phase).wrap()),
        );
        if let Some(percent) = percent {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.add(egui::Label::new(percent));
            });
        }
    });
    ui.add_space(moduwu_design::SPACE_SM);
    ui.add_enabled_ui(!still, |ui| {
        moduwu_design::progress_bar(ui, fraction, label);
    });
}
