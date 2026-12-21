//! A small turning arc beside work that runs in the background. egui's own
//! spinner repaints the whole window at the display's full rate for as long as
//! the work runs, which takes CPU and GPU time from that work; this one turns
//! at [`FRAME_INTERVAL`].

use std::f32::consts::TAU;
use std::time::Duration;

use eframe::egui::{self, Sense, Shape, Stroke, Ui};

/// Time between the spinner's frames: 30 a second, as Moduwu's progress bar.
const FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// Seconds one turn takes.
const TURN_SECONDS: f64 = 1.0;
/// The arc's share of the circle.
const ARC_SHARE: f32 = 0.7;
const SEGMENTS: usize = 24;
const STROKE_WIDTH: f32 = 2.5;

pub(crate) fn spinner(ui: &mut Ui) {
    let size = ui.spacing().interact_size.y;
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::new(egui::WidgetType::ProgressIndicator));
    if !ui.is_rect_visible(rect) {
        return;
    }
    let (time, frame_time) = ui.input(|input| (input.time, input.predicted_dt));
    let start = (time / TURN_SECONDS).fract() as f32 * TAU;
    let radius = size * 0.5 - STROKE_WIDTH;
    let arc = (0..=SEGMENTS)
        .map(|segment| {
            let angle = start + TAU * ARC_SHARE * segment as f32 / SEGMENTS as f32;
            rect.center() + radius * egui::Vec2::angled(angle)
        })
        .collect();
    let stroke = Stroke::new(STROKE_WIDTH, ui.visuals().strong_text_color());
    ui.painter().add(Shape::line(arc, stroke));
    // egui starts a delayed repaint one predicted frame early.
    let early = Duration::try_from_secs_f32(frame_time).unwrap_or_default();
    ui.ctx().request_repaint_after(FRAME_INTERVAL + early);
}
