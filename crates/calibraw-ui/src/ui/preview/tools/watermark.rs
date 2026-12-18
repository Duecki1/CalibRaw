//! The export watermark over the preview, shown only while the Export panel
//! is open. It is drawn on the photo, also inside an export frame, or on each
//! carousel slide, as the export places it, clipped to that frame, which is
//! where the export cuts it off. Text shows the open photo's capture details. The opacity
//! tints the image or text; egui blends in gamma space, the export in linear
//! light.
//!
//! Drag the watermark to move it, kept inside its frame, and a corner to size
//! it about the opposite corner. A moved watermark snaps to the frame's nine
//! anchor positions, [`WatermarkPlacement::DEFAULT_MARGIN`] from the edges,
//! and guides show the lines it met. Double-click it to return it to the
//! default corner at its size. A focused watermark moves one percent of the
//! frame's shorter edge per arrow key, a fifth of that with Shift. One found
//! wholly outside its frame is brought back inside.

use super::super::snapping::{SnapLines, Snapped, SNAP_REACH};
use super::super::*;
use crate::app::{WatermarkAction, WatermarkView};
use crate::i18n::tr;
use crate::pipeline::{WatermarkPlacement, WatermarkShape};

/// What the watermark's controls did this frame.
#[derive(Default)]
pub(in crate::ui::preview) struct WatermarkToolOutput {
    pub(in crate::ui::preview) action: Option<WatermarkAction>,
    /// The pointer is over a watermark or dragging one, so other tools leave
    /// the press alone.
    pub(in crate::ui::preview) engaged: bool,
    /// What the painted watermark shows: the frame whose watermark is
    /// hovered, dragged or focused, and what it does.
    active: Option<(usize, Activity)>,
}

#[derive(Clone, Copy)]
enum Activity {
    /// Focused, so arrow keys move it; the pointer is elsewhere.
    Focused,
    /// The pointer is over it or one of its corners.
    Hovered,
    Moved(Snapped),
    Resized,
}

/// The watermark's corners, as which side of each axis they lie on: 0 left
/// or top, 1 right or bottom.
const CORNERS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];

/// The watermark of the `content` shape on screen, in `frame`.
fn screen_rect(placement: WatermarkPlacement, content: WatermarkShape, frame: Rect) -> Rect {
    let [left, top, width, height] = placement.rect(content, [frame.width(), frame.height()]);
    Rect::from_min_size(frame.min + egui::vec2(left, top), egui::vec2(width, height))
}

/// A corner's pointer reach: smaller on a small watermark, so its middle
/// can still be grabbed to move it.
fn corner_reach(rect: Rect) -> f32 {
    handles::POINT_REACH.min((rect.size().min_elem() * 0.35).max(8.0))
}

fn corner_of(rect: Rect, corner: [f32; 2]) -> Pos2 {
    rect.lerp_inside(egui::vec2(corner[0], corner[1]))
}

/// The start of a span of `length` along `range`, kept inside it; a span
/// longer than the range keeps the range inside it instead.
fn kept_inside(start: f32, length: f32, range: egui::Rangef) -> f32 {
    let last = range.max - length;
    start.clamp(range.min.min(last), range.min.max(last))
}

impl Preview {
    /// Moving and sizing the watermark in each of `frames`: the output, or
    /// each carousel slide.
    pub(in crate::ui::preview) fn watermark_tool_action(
        ui: &Ui,
        view: WatermarkView<'_>,
        frames: &[Rect],
        layout: PreviewLayout,
    ) -> WatermarkToolOutput {
        let mut output = WatermarkToolOutput::default();
        let Some(mark) = view.shown_mark() else {
            return output;
        };
        let content = mark.shape;
        // A watermark wholly outside its frame draws nothing and cannot be
        // grabbed: earlier builds could size one off the frame and save it.
        // It returns to the nearest place inside, at its size. Every frame
        // has the same shape, so the first decides.
        if let Some(&frame) = frames.first() {
            let rect = screen_rect(view.placement, content, frame);
            if !rect.intersect(frame).is_positive() {
                let origin = [
                    kept_inside(rect.left(), rect.width(), frame.x_range()) - frame.left(),
                    kept_inside(rect.top(), rect.height(), frame.y_range()) - frame.top(),
                ];
                let kept =
                    view.placement
                        .moved_to(content, [frame.width(), frame.height()], origin);
                output.action = (kept != view.placement).then_some(WatermarkAction::Place(kept));
                return output;
            }
        }
        for (index, &frame) in frames.iter().enumerate() {
            if let Some((action, activity)) =
                Self::watermark_frame_action(ui, view.placement, content, index, frame, layout)
            {
                output.engaged |= !matches!(activity, Activity::Focused);
                output.active = Some((index, activity));
                if action.is_some() {
                    output.action = action;
                }
            }
        }
        if output.engaged && ui.input(|input| input.pointer.primary_down()) {
            crate::app::canvas_gesture::claim_photo(ui.ctx());
        }
        output
    }

    /// The watermark's controls in one `frame`, the `index`th; `None` while
    /// they are idle.
    fn watermark_frame_action(
        ui: &Ui,
        placement: WatermarkPlacement,
        content: WatermarkShape,
        index: usize,
        frame: Rect,
        layout: PreviewLayout,
    ) -> Option<(Option<WatermarkAction>, Activity)> {
        let rect = screen_rect(placement, content, frame);
        let reachable = frame.intersect(layout.viewport_rect);
        let body_rect = rect.intersect(reachable);
        if !body_rect.is_positive() {
            return None;
        }
        let frame_size = [frame.width(), frame.height()];
        let id = ui.id().with(("export-watermark", index));

        let body = ui.interact(body_rect, id, Sense::click_and_drag());
        if body.drag_started() || body.clicked() {
            body.request_focus();
        }
        body.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(
                egui::WidgetType::Other,
                ui.is_enabled(),
                tr("Watermark"),
            );
            info.current_text_value = Some(format!(
                "{}, {:.0} %",
                tr(placement.anchor().label()),
                placement.size()
            ));
            info
        });
        // Registered after the body, so a corner takes the pointer where they
        // overlap.
        let reach = corner_reach(rect);
        let corners = CORNERS.map(|corner| {
            let response = ui.interact(
                Rect::from_center_size(corner_of(rect, corner), egui::Vec2::splat(2.0 * reach))
                    .intersect(layout.viewport_rect),
                id.with(("corner", corner.map(|side| side as u8))),
                Sense::drag(),
            );
            response.widget_info(|| {
                let mut info = egui::WidgetInfo::labeled(
                    egui::WidgetType::Other,
                    ui.is_enabled(),
                    tr("Watermark size"),
                );
                info.current_text_value = Some(format!("{:.0} %", placement.size()));
                info
            });
            (corner, response)
        });

        if let Some((corner, response)) = corners.iter().find(|(_, response)| response.dragged()) {
            let cursor = if corner[0] == corner[1] {
                egui::CursorIcon::ResizeNwSe
            } else {
                egui::CursorIcon::ResizeNeSw
            };
            ui.ctx().set_cursor_icon(cursor);
            let resized = Self::resized_watermark(ui, response, placement, content, frame, *corner);
            return Some((resized.map(WatermarkAction::Place), Activity::Resized));
        }
        if let Some((corner, _)) = corners.iter().find(|(_, response)| response.hovered()) {
            ui.ctx().set_cursor_icon(if corner[0] == corner[1] {
                egui::CursorIcon::ResizeNwSe
            } else {
                egui::CursorIcon::ResizeNeSw
            });
            return Some((None, Activity::Hovered));
        }

        if moduwu_design::double_tapped(&body) {
            let reset = WatermarkPlacement::default().with_size(placement.size());
            return Some((
                (reset != placement).then_some(WatermarkAction::Place(reset)),
                Activity::Hovered,
            ));
        }
        if let Some(pointer) = body.interact_pointer_pos().filter(|_| body.dragged()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            let grab_id = id.with("grab");
            if body.drag_started() {
                // Measured from the press: the drag starts past a small
                // threshold.
                let pressed_at = ui
                    .input(|input| input.pointer.press_origin())
                    .unwrap_or(pointer);
                ui.data_mut(|data| data.insert_temp(grab_id, rect.min - pressed_at));
            }
            let grab = ui
                .data(|data| data.get_temp::<egui::Vec2>(grab_id))
                .unwrap_or_default();
            let mut snapped = SnapLines::frame_anchors(frame)
                .snap(Rect::from_min_size(pointer + grab, rect.size()), SNAP_REACH);
            let kept = Pos2::new(
                kept_inside(snapped.rect.left(), rect.width(), frame.x_range()),
                kept_inside(snapped.rect.top(), rect.height(), frame.y_range()),
            );
            // A watermark too large to stay on a line inside the frame did not
            // meet it.
            if kept.x != snapped.rect.left() {
                snapped.vertical_line = None;
            }
            if kept.y != snapped.rect.top() {
                snapped.horizontal_line = None;
            }
            snapped.rect = Rect::from_min_size(kept, rect.size());
            let origin = snapped.rect.min - frame.min;
            let moved = placement.moved_to(content, frame_size, [origin.x, origin.y]);
            return Some((
                (moved != placement).then_some(WatermarkAction::Place(moved)),
                Activity::Moved(snapped),
            ));
        }

        let steps = handles::arrow_steps(ui, &body);
        if steps != egui::Vec2::ZERO {
            let step = frame.size().min_elem() / 100.0;
            let origin = rect.min - frame.min + steps * step;
            let origin = [
                kept_inside(
                    origin.x,
                    rect.width(),
                    egui::Rangef::new(0.0, frame.width()),
                ),
                kept_inside(
                    origin.y,
                    rect.height(),
                    egui::Rangef::new(0.0, frame.height()),
                ),
            ];
            let moved = placement.moved_to(content, frame_size, origin);
            return Some((
                (moved != placement).then_some(WatermarkAction::Place(moved)),
                Activity::Focused,
            ));
        }
        if body.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            return Some((None, Activity::Hovered));
        }
        body.has_focus().then_some((None, Activity::Focused))
    }

    /// The placement with `corner` dragged by `response` and the opposite
    /// corner held, measured from the same anchor; `None` if it did not
    /// change. The size follows the pointer along the watermark's diagonal.
    fn resized_watermark(
        ui: &Ui,
        response: &egui::Response,
        placement: WatermarkPlacement,
        content: WatermarkShape,
        frame: Rect,
        corner: [f32; 2],
    ) -> Option<WatermarkPlacement> {
        let pointer = response.interact_pointer_pos()?;
        let rect = screen_rect(placement, content, frame);
        let grab_id = response.id.with("grab");
        if response.drag_started() {
            let pressed_at = ui
                .input(|input| input.pointer.press_origin())
                .unwrap_or(pointer);
            ui.data_mut(|data| data.insert_temp(grab_id, corner_of(rect, corner) - pressed_at));
        }
        let grab = ui
            .data(|data| data.get_temp::<egui::Vec2>(grab_id))
            .unwrap_or_default();
        let held = corner_of(rect, corner.map(|side| 1.0 - side));
        // From the held corner toward the dragged one.
        let outward = egui::vec2(corner[0] * 2.0 - 1.0, corner[1] * 2.0 - 1.0);
        let reach = (pointer + grab - held) * outward;
        let extent = rect.size();
        let scale = (reach.x * extent.x + reach.y * extent.y) / extent.length_sq().max(1e-6);
        let resized = placement.with_size(placement.size() * scale.max(0.0));
        let size = screen_rect(resized, content, frame).size();
        // The held corner lies at the opposite side of each axis.
        let origin = held - frame.min - size * egui::vec2(1.0 - corner[0], 1.0 - corner[1]);
        let resized = resized.with_origin(
            content,
            [frame.width(), frame.height()],
            [origin.x, origin.y],
        );
        (resized != placement).then_some(resized)
    }

    /// The watermark in `frame`, the `index`th, with what `tool` shows of
    /// its controls there.
    pub(in crate::ui::preview) fn paint_watermark(
        ui: &Ui,
        view: WatermarkView<'_>,
        frame: Rect,
        index: usize,
        tool: &WatermarkToolOutput,
        layout: PreviewLayout,
    ) {
        let Some(mark) = view.shown_mark() else {
            return;
        };
        let rect = screen_rect(view.placement, mark.shape, frame);
        ui.painter_at(frame.intersect(layout.viewport_rect)).image(
            mark.texture,
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            // Premultiplied, so every channel scales with the opacity.
            mark.tint.gamma_multiply(view.opacity.fraction()),
        );

        let Some((_, activity)) = tool.active.filter(|(active, _)| *active == index) else {
            return;
        };
        let painter = ui.painter_at(layout.viewport_rect);
        if let Activity::Moved(snapped) = activity {
            snapped.paint_guides(&ui.painter_at(frame.intersect(layout.viewport_rect)), frame);
        }
        handles::paint_guide(
            &painter,
            vec![
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
                rect.left_top(),
            ],
            Stroke::new(1.0, Color32::WHITE),
        );
        for corner in CORNERS {
            handles::paint_point(
                &painter,
                corner_of(rect, corner),
                handles::SECONDARY_POINT_RADIUS,
                Color32::WHITE,
            );
        }
        if matches!(activity, Activity::Resized) {
            handles::paint_value_label(
                &painter,
                rect.center_bottom(),
                14.0,
                format!("{:.0} %", view.placement.size()),
            );
        }
    }
}
