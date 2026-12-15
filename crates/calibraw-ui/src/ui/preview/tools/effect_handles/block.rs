//! Block handles: the frames of Text's blocks and Image's images. Drag a
//! block to move it, its corner handle to size it and the knob above it to
//! rotate it (Shift snaps to 15°; a double-click returns it upright); a
//! focused block moves one percent per arrow key, finer with Shift, and a
//! focused knob turns a degree with Right or Up. A dragged block snaps by its
//! bounds to the output's nine anchor positions, as the export watermark
//! does, and guides show the lines it met. Every block shows its frame;
//! the one the card shows is drawn on top with its corner handle and knob, and pressing
//! another makes the card show it.

use super::*;
use crate::app::EffectHandleEdit;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::effect_params::{self, FloatParamSpec};
use crate::pipeline::graphics::GraphicContent;
use crate::ui::preview::snapping::{SnapLines, SNAP_REACH};

/// Opacity of the frames of the blocks the card does not show.
const UNSELECTED_OPACITY: f32 = 0.5;
/// The side, relative to its size, of an image not chosen yet.
const EMPTY_IMAGE_EXTENT: [f32; 2] = [1.0, 1.0];
/// Screen distance from the middle of a block's top edge to its rotation
/// knob, along the block's upward direction.
const KNOB_DISTANCE: f32 = 28.0;

/// What a block handle edits and where the block lies.
struct BlockSpec {
    position: [f32; 2],
    size: f32,
    size_spec: FloatParamSpec,
    /// The block's width and height per unit of size.
    unit: [f32; 2],
    /// Degrees, clockwise on screen.
    rotation: f32,
    name: String,
}

impl BlockSpec {
    fn of(handle: &EffectHandle, instance: usize, count: usize) -> Option<Self> {
        use effect_params::{graphic, image, text};
        let numbered = |single: &'static str, several: &'static str| {
            if count > 1 {
                tr_fmt(several, &[("number", &(instance + 1))])
            } else {
                tr(single).to_owned()
            }
        };
        let specs = [graphic::POSITION_X, graphic::POSITION_Y];
        let clamp = |position: [f32; 2]| [specs[0].clamp(position[0]), specs[1].clamp(position[1])];
        Some(match handle.effect {
            MaskEffect::Text => {
                let block = handle.settings.text.blocks.get(instance)?;
                Self {
                    position: clamp(block.position),
                    size: block.size,
                    size_spec: text::SIZE,
                    unit: block.content().unit_extent(),
                    rotation: block.rotation,
                    name: numbered("Text block", "Text {number}"),
                }
            }
            MaskEffect::Image => {
                let item = handle.settings.image.items.get(instance)?;
                let unit = item.image.as_ref().map_or(EMPTY_IMAGE_EXTENT, |image| {
                    GraphicContent::Image(image.clone()).unit_extent()
                });
                Self {
                    position: clamp(item.position),
                    size: item.size,
                    size_spec: image::SIZE,
                    unit,
                    rotation: item.rotation,
                    name: numbered("Image", "Image {number}"),
                }
            }
            _ => return None,
        })
    }

    /// The block's corners on screen, clockwise from the top left, centered
    /// on `position`, `size` large and turned `rotation` degrees.
    fn corners(
        &self,
        frames: Frames<'_>,
        position: [f32; 2],
        size: f32,
        rotation: f32,
    ) -> [Pos2; 4] {
        let center = frames.screen_of(Frame::Output, position);
        let short_edge = frames.output.width().min(frames.output.height());
        let half = egui::vec2(self.unit[0], self.unit[1]) * (size / 100.0 * short_edge * 0.5);
        let rotation = egui::emath::Rot2::from_angle(rotation.to_radians());
        [
            egui::vec2(-half.x, -half.y),
            egui::vec2(half.x, -half.y),
            egui::vec2(half.x, half.y),
            egui::vec2(-half.x, half.y),
        ]
        .map(|corner| center + rotation * corner)
    }
}

/// The frames of every block of the effect, with the edits each made as
/// (instance, edit).
pub(super) fn show(
    ui: &Ui,
    painter: &egui::Painter,
    frames: Frames<'_>,
    handle: &EffectHandle,
) -> Vec<(usize, EffectHandleEdit)> {
    let count = handle.settings.instance_count(handle.effect).max(1);
    let selected = handle.selected.min(count - 1);
    // The selected block comes last, so it is drawn on top and takes the
    // pointer where blocks overlap.
    let order = (0..count)
        .filter(|&instance| instance != selected)
        .chain([selected]);
    let mut edits = Vec::new();
    for instance in order {
        let Some(spec) = BlockSpec::of(handle, instance, count) else {
            continue;
        };
        let instance_edits = show_block(
            ui,
            painter,
            frames,
            handle,
            instance,
            &spec,
            instance == selected,
        );
        edits.extend(instance_edits.into_iter().map(|edit| (instance, edit)));
    }
    edits
}

fn show_block(
    ui: &Ui,
    painter: &egui::Painter,
    frames: Frames<'_>,
    handle: &EffectHandle,
    instance: usize,
    spec: &BlockSpec,
    selected: bool,
) -> Vec<EffectHandleEdit> {
    let mut edits = Vec::new();
    let corners = spec.corners(frames, spec.position, spec.size, spec.rotation);
    let center = frames.screen_of(Frame::Output, spec.position);
    let bounds = Rect::from_points(&corners).intersect(frames.viewport);

    // The block itself moves it.
    let body_id = handle_id(ui, handle.target, instance, "block");
    let body = ui.interact(bounds, body_id, Sense::click_and_drag());
    if body.drag_started() || body.clicked() {
        body.request_focus();
    }
    body.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), &spec.name);
        info.current_text_value = Some(format!(
            "{:.0}%, {:.0}%",
            spec.position[0], spec.position[1]
        ));
        info
    });
    if !selected && body.is_pointer_button_down_on() {
        edits.push(EffectHandleEdit::Select);
    }
    let placement = Placement::of(center, frames.viewport);
    let mut position = spec.position;
    let mut snapped = None;
    if let Some(moved) = drag_to(ui, &body, body_id, placement) {
        // The block's bounds, rotation included, moved with its center.
        let dragged = Rect::from_points(&corners).translate(moved - center);
        let block = SnapLines::frame_anchors(frames.output).snap(dragged, SNAP_REACH);
        position = frames.position_at(Frame::Output, moved + (block.rect.min - dragged.min));
        snapped = Some(block);
    } else {
        let steps = arrow_steps(ui, &body);
        position = [position[0] + steps.x, position[1] + steps.y];
    }
    let [x, y] = [
        effect_params::graphic::POSITION_X,
        effect_params::graphic::POSITION_Y,
    ];
    let position = [x.clamp(position[0]), y.clamp(position[1])];
    if position != spec.position {
        edits.push(EffectHandleEdit::Position(position));
    }
    set_grab_cursor(ui, &body);

    // The corner handle of the selected block sizes it, keeping its center.
    let mut size = spec.size;
    let mut corner_active = false;
    if selected {
        let corner = corners[2];
        let corner_id = handle_id(ui, handle.target, instance, "block-size");
        let response = grab(
            ui,
            corner_id,
            corner,
            &tr_fmt("{name} size", &[("name", &spec.name)]),
            format!("{:.1}", spec.size),
        );
        let placement = Placement::of(corner, frames.viewport);
        let diagonal = corner - center;
        if let Some(moved) = drag_to(ui, &response, corner_id, placement) {
            let projection = (moved - center).dot(diagonal) / diagonal.length_sq().max(1.0);
            size *= projection;
        } else {
            size += page_steps(ui, &response) * spec.size_spec.step as f32;
        }
        size = spec.size_spec.clamp(size);
        if size != spec.size {
            edits.push(EffectHandleEdit::Size(size));
        }
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
        corner_active = is_active(&response);
    }

    // The knob above the selected block turns it about its center.
    let mut rotation = spec.rotation;
    let mut knob_active = false;
    if selected {
        let (_, knob) = knob_of(&corners, spec.rotation);
        let knob_id = handle_id(ui, handle.target, instance, "block-rotation");
        let response = grab(
            ui,
            knob_id,
            knob,
            &tr_fmt("{name} rotation", &[("name", &spec.name)]),
            format!("{}°", format_signed(spec.rotation)),
        );
        if moduwu_design::double_tapped(&response) {
            rotation = effect_params::graphic::ROTATION.default;
        } else if let Some(moved) =
            drag_to(ui, &response, knob_id, Placement::of(knob, frames.viewport))
        {
            // The knob rests straight above the center at 0°.
            let delta = moved - center;
            if delta.length_sq() > 1.0 {
                let snap = ui.input(|input| input.modifiers.shift);
                rotation = knob_angle(delta.y.atan2(delta.x).to_degrees() + 90.0, snap);
            }
        } else {
            let steps = arrow_steps(ui, &response);
            rotation = wrap_degrees(rotation + steps.x - steps.y);
        }
        rotation = effect_params::graphic::ROTATION.clamp(rotation);
        if rotation != spec.rotation {
            edits.push(EffectHandleEdit::Angle(rotation));
        }
        set_grab_cursor(ui, &response);
        knob_active = is_active(&response);
    }

    let drawn = spec.corners(frames, position, size, rotation);
    if let Some(snapped) = snapped {
        snapped.paint_guides(
            &painter.with_clip_rect(frames.output.intersect(frames.viewport)),
            frames.output,
        );
    }
    let knob = selected.then(|| knob_of(&drawn, rotation));
    paint(
        painter,
        &drawn,
        knob,
        is_active(&body) || corner_active || knob_active,
    );
    if corner_active {
        handles::paint_value_label(
            painter,
            drawn[2],
            handles::POINT_REACH + 6.0,
            format!("{size:.1}"),
        );
    }
    if let Some((_, knob)) = knob.filter(|_| knob_active) {
        handles::paint_value_label(painter, knob, 18.0, format!("{}°", format_signed(rotation)));
    }
    edits
}

/// The middle of the top edge of the block with `corners`, turned
/// `rotation` degrees, and its rotation knob above it.
fn knob_of(corners: &[Pos2; 4], rotation: f32) -> (Pos2, Pos2) {
    let top = corners[0].lerp(corners[1], 0.5);
    let up = egui::emath::Rot2::from_angle(rotation.to_radians()) * egui::vec2(0.0, -1.0);
    (top, top + up * KNOB_DISTANCE)
}

/// The block's frame; the selected one's, with its `knob` (the top edge's
/// middle and the knob), carries the corner handle and the knob too.
fn paint(painter: &egui::Painter, corners: &[Pos2; 4], knob: Option<(Pos2, Pos2)>, active: bool) {
    let selected = knob.is_some();
    let mut painter = painter.clone();
    if !selected {
        painter.multiply_opacity(UNSELECTED_OPACITY);
    }
    let width = if active { 2.0 } else { 1.25 };
    // A dark line under the white one keeps the frame visible on any photo.
    let outline = |stroke: Stroke| {
        painter.add(Shape::closed_line(corners.to_vec(), stroke));
    };
    outline(Stroke::new(width + 2.0, Color32::from_black_alpha(110)));
    outline(Stroke::new(width, Color32::WHITE));
    if selected {
        handles::paint_ring(
            &painter,
            corners[2],
            handles::POINT_RADIUS + 2.0,
            Stroke::new(width, Color32::WHITE),
        );
        handles::paint_point(&painter, corners[2], handles::POINT_RADIUS, Color32::WHITE);
    }
    if let Some((top, knob)) = knob {
        handles::paint_stem(&painter, top, knob, Color32::WHITE);
        handles::paint_ring(
            &painter,
            knob,
            handles::ROTATION_RADIUS,
            Stroke::new(2.0, Color32::WHITE),
        );
    }
}
