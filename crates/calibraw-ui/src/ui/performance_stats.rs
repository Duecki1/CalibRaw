//! The performance statistics strip: the frame rate and frame time along the
//! bottom edge of the window, in space of its own so it covers nothing.

use eframe::egui;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The span the readout counts and averages frames over.
const WINDOW: Duration = Duration::from_secs(1);
/// The strip repaints at least this often, so an idle window shows its real,
/// low frame rate instead of the last busy one.
const REFRESH: Duration = Duration::from_millis(500);
/// The strip's height, in points.
const HEIGHT: f32 = 16.0;
const FONT_SIZE: f32 = 11.0;

/// The frames painted in the last [`WINDOW`].
#[derive(Default)]
pub(crate) struct PerformanceStats {
    /// When each frame started, and the CPU seconds eframe measured for the
    /// frame before it: the app's UI and its rendering, without vsync waits.
    frames: VecDeque<(Instant, Option<f32>)>,
}

impl PerformanceStats {
    /// Records this frame and shows the strip as a bottom panel. `cpu_seconds`
    /// is eframe's `IntegrationInfo::cpu_usage`.
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, cpu_seconds: Option<f32>) {
        let now = Instant::now();
        self.frames.push_back((now, cpu_seconds));
        while self
            .frames
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > WINDOW)
        {
            self.frames.pop_front();
        }
        let fps = self.frames.len();
        let (cpu_total, cpu_frames) = self
            .frames
            .iter()
            .filter_map(|(_, cpu)| *cpu)
            .fold((0.0_f32, 0_u32), |(total, count), cpu| {
                (total + cpu, count + 1)
            });
        let text = if cpu_frames == 0 {
            format!("{fps} fps")
        } else {
            let ms = cpu_total / cpu_frames as f32 * 1000.0;
            format!("{fps} fps · {ms:.1} ms")
        };

        egui::Panel::bottom("performance_stats")
            .resizable(false)
            .show_separator_line(false)
            .exact_size(HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().window_fill)
                    .inner_margin(egui::Margin::symmetric(8, 0)),
            )
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(text)
                            .font(egui::FontId::monospace(FONT_SIZE))
                            .color(ui.visuals().weak_text_color()),
                    );
                });
            });
        ui.ctx().request_repaint_after(REFRESH);
    }
}
