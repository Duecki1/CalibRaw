//! Short messages over every tab: what an action did, or why it did nothing.
//! Errors have dialogs (`app/error_dialogs.rs`).

use std::time::Duration;

use eframe::egui;

/// How many messages show at once; a new one replaces the oldest.
const MAX_SHOWN: usize = 3;
/// Lines of one message. The rest of a long list of failures is cut.
const MAX_ROWS: usize = 6;
const MAX_WIDTH: f32 = 440.0;

/// The messages on screen, oldest first.
#[derive(Default)]
pub(crate) struct Announcements {
    shown: Vec<Announcement>,
}

struct Announcement {
    message: String,
    /// When it goes, in egui's time. `None` until it was drawn while the
    /// window had the focus, so that nobody misses what ended meanwhile.
    until: Option<f64>,
}

impl Announcements {
    /// Shows `message`, or shows it for longer if it is on screen already.
    pub(crate) fn push(&mut self, message: String) {
        self.remove(&message);
        if self.shown.len() == MAX_SHOWN {
            self.shown.remove(0);
        }
        self.shown.push(Announcement {
            message,
            until: None,
        });
    }

    pub(crate) fn remove(&mut self, message: &str) {
        self.shown.retain(|shown| shown.message != message);
    }

    /// Shows the messages under the top bar of `area`, the part of the window
    /// clear of system bars.
    pub(crate) fn show(&mut self, ctx: &egui::Context, area: egui::Rect) {
        if self.shown.is_empty() {
            return;
        }
        let (now, focused) = ctx.input(|input| (input.time, input.focused));
        if focused {
            for shown in &mut self.shown {
                shown
                    .until
                    .get_or_insert_with(|| now + seconds_to_read(&shown.message));
            }
        }
        self.shown
            .retain(|shown| shown.until.is_none_or(|until| until > now));
        let next = self
            .shown
            .iter()
            .filter_map(|shown| shown.until)
            .min_by(f64::total_cmp);
        if let Some(next) = next {
            ctx.request_repaint_after(Duration::from_secs_f64(next - now));
        }
        if self.shown.is_empty() {
            return;
        }

        let top = area.top() + moduwu_design::Metrics::of(ctx).toolbar_height + 20.0;
        let width = (area.width() - 48.0).clamp(1.0, MAX_WIDTH);
        egui::Area::new(egui::Id::new("announcements"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(egui::pos2(area.center().x, top))
            .show(ctx, |ui| {
                ui.set_max_width(width);
                ui.vertical_centered(|ui| {
                    for shown in &self.shown {
                        show_message(ui, &shown.message);
                    }
                });
            });
    }
}

/// How long a message stays: time to notice it and to read it.
fn seconds_to_read(message: &str) -> f64 {
    const CHARS_PER_SECOND: f64 = 15.0;
    (message.chars().count() as f64 / CHARS_PER_SECOND).clamp(3.5, 10.0)
}

/// Draws `message` in a box as wide as its text: a frame in a centered column
/// would take the column's width.
fn show_message(ui: &mut egui::Ui, message: &str) {
    let frame = egui::Frame::popup(ui.style());
    let margin = frame.total_margin();
    let mut job = egui::text::LayoutJob::simple(
        message.to_owned(),
        egui::TextStyle::Body.resolve(ui.style()),
        ui.visuals().text_color(),
        ui.available_width() - margin.sum().x,
    );
    job.wrap.max_rows = MAX_ROWS;
    let galley = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(galley.size() + margin.sum(), egui::Sense::hover());
    let content = rect - margin;
    ui.painter().add(frame.paint(content));
    ui.put(content, egui::Label::new(galley));
}
