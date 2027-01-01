//! The toolbar indicator for work that runs while the app stays usable, such
//! as exports and merges: a chip with the first task's progress, and a
//! dropdown that lists every task with its progress and a cancel button, and
//! ends with a tip.
//!
//! Where the platform runs long tasks in a service, the app shows a blocking
//! progress dialog instead (`app::background_tasks`), so this indicator stays
//! hidden there.

use eframe::egui::{self, Ui};

use crate::i18n::{tr, tr_fmt};
use crate::ui::tile_map::TileMap;

/// A task the indicator can show and cancel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BackgroundTaskId {
    /// An export, a library batch export or an Edit Replay.
    Export,
    /// A merge of several Library photos.
    Merge,
    /// A paste, duplicate, import or folder operation of the Library.
    LibraryFiles,
}

/// What the indicator shows for one task.
pub(crate) struct BackgroundTaskView {
    pub(crate) id: BackgroundTaskId,
    /// Short, for the chip: "Exporting 3 / 12".
    pub(crate) title: String,
    /// The current step: "Encoding DSC01234.ARW".
    pub(crate) detail: String,
    /// Completed fraction in `0..=1`; `None` while it cannot be measured.
    pub(crate) progress: Option<f32>,
    /// How many of the task's steps are done, below the bar: "Steps 1/4".
    pub(crate) steps: Option<String>,
    /// The photo filling in as its tiles are done, for an export of tiles.
    pub(crate) tiles: Option<TileMap>,
    pub(crate) cancelling: bool,
}

/// Shows the chip for `tasks`, nothing when there are none, and returns the
/// task whose cancel button was clicked. The dropdown ends with `tip`.
pub(crate) fn show_indicator(
    ui: &mut Ui,
    tasks: &[BackgroundTaskView],
    tip: crate::ui::progress_tips::ProgressTipView,
) -> Option<BackgroundTaskId> {
    let first = tasks.first()?;
    let mut label = first.title.clone();
    if let Some(progress) = first.progress {
        label.push_str(&format!(" · {:.0}%", progress.clamp(0.0, 1.0) * 100.0));
    }
    if tasks.len() > 1 {
        label.push_str(&format!(" · +{}", tasks.len() - 1));
    }
    // Right-to-left toolbars place the spinner before the chip.
    let chip = moduwu_design::secondary_button(ui, label);
    crate::ui::components::spinner::spinner(ui);
    let mut cancel = None;
    moduwu_design::dropdown_menu(&chip, |ui| {
        // The tip wraps at this width rather than widening the menu.
        ui.set_width(300.0);
        for (index, task) in tasks.iter().enumerate() {
            if index > 0 {
                ui.separator();
            }
            if task_row(ui, task) {
                cancel = Some(task.id);
            }
        }
        ui.separator();
        crate::ui::progress_tips::show(ui, tip);
    });
    cancel
}

/// One task in the dropdown. Returns whether its cancel button was clicked.
fn task_row(ui: &mut Ui, task: &BackgroundTaskView) -> bool {
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.strong(&task.title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            cancel = ui
                .add_enabled_ui(!task.cancelling, |ui| {
                    moduwu_design::ghost_icon_button(
                        ui,
                        egui_phosphor::bold::X,
                        moduwu_design::toolbar_icon_size(),
                        &tr_fmt("Cancel {title}", &[("title", &task.title)]),
                    )
                })
                .inner
                .clicked();
        });
    });
    let detail = if task.cancelling {
        tr("Stopping…")
    } else {
        task.detail.as_str()
    };
    if let Some(tiles) = &task.tiles {
        tiles.show(ui, task.cancelling);
        ui.add_space(moduwu_design::SPACE_SM);
    }
    crate::ui::progress_dialog::progress_rows(
        ui,
        detail,
        task.progress,
        &task.title,
        task.cancelling,
    );
    if let Some(steps) = task.steps.as_deref().filter(|_| !task.cancelling) {
        ui.add_space(moduwu_design::SPACE_XS);
        ui.label(
            egui::RichText::new(steps)
                .small()
                .color(ui.visuals().weak_text_color()),
        );
    }
    cancel
}
