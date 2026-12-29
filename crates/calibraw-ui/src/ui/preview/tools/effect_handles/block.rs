//! Block handles: the frames of Text's blocks and Image's images. Drag a
//! block to move it, its corner handle to size it, the handle on a text's
//! left edge to set where its lines wrap (a double-click ends the wrapping)
//! and the knob above it to rotate it (Shift snaps to 15°; a double-click
//! returns it upright); a focused block moves one percent per arrow key,
//! finer with Shift, and a focused knob turns a degree with Right or Up. A
//! dragged block snaps by its bounds to the output's nine anchor positions,
//! as the export watermark does, and guides show the lines it met. Every
//! block shows its frame; the one the card shows is drawn on top with its
//! handles, and pressing another makes the card show it.

use super::*;
use crate::app::EffectHandleEdit;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::effect_params::{self, FloatParamSpec};
use crate::pipeline::graphics::GraphicContent;
use crate::ui::preview::snapping::{SnapLines, Snapped, SNAP_REACH};

/// Opacity of the frames of the blocks the card does not show.
const UNSELECTED_OPACITY: f32 = 0.5;
/// A side, relative to its size, of the frame of a block that has none: an
/// image not chosen yet, or a text still empty.
const EMPTY_SIDE: f32 = 1.0;
/// Screen distance from the middle of a block's top edge to its rotation
/// knob, along the block's upward direction.
const KNOB_DISTANCE: f32 = 28.0;
/// How far to the block's center a handle of its frame reaches at most: the
/// middle has to stay free to move the block.
const INWARD_REACH: f32 = 0.7;
/// Where the handles lie on the frame ([`BlockShape::at`]).
const SIZE_CORNER: egui::Vec2 = egui::vec2(1.0, 1.0);
const WRAP_EDGE: egui::Vec2 = egui::vec2(-1.0, 0.0);

/// Where a block lies.
#[derive(Clone, Copy)]
struct BlockShape {
    position: [f32; 2],
    size: f32,
    /// The block's width and height per unit of size.
    unit: [f32; 2],
    /// Degrees, clockwise on screen.
    rotation: f32,
}

impl BlockShape {
    /// Screen points per unit of the block's extent.
    fn scale(&self, frames: Frames<'_>) -> f32 {
        self.size / 100.0 * frames.output.width().min(frames.output.height())
    }

    fn extent(&self, frames: Frames<'_>) -> egui::Vec2 {
        egui::Vec2::from(self.unit) * self.scale(frames)
    }

    /// `vector`, given along the block's width and height, on screen.
    fn turned(&self, vector: egui::Vec2) -> egui::Vec2 {
        egui::emath::Rot2::from_angle(self.rotation.to_radians()) * vector
    }

    /// The screen point at `side` of the block: zero is its center, and one
    /// its right or bottom edge.
    fn at(&self, frames: Frames<'_>, side: egui::Vec2) -> Pos2 {
        let center = frames.screen_of(Frame::Output, self.position);
        center + self.turned(self.extent(frames) * 0.5 * side)
    }

    /// The block's corners on screen, clockwise from the top left.
    fn corners(&self, frames: Frames<'_>) -> [Pos2; 4] {
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .map(|(x, y)| self.at(frames, egui::vec2(x, y)))
    }

    /// The middle of the block's top edge, and its rotation knob above it.
    fn knob(&self, frames: Frames<'_>) -> (Pos2, Pos2) {
        let top = self.at(frames, egui::vec2(0.0, -1.0));
        (top, top + self.turned(egui::vec2(0.0, -KNOB_DISTANCE)))
    }
}

fn clamp_position([x, y]: [f32; 2]) -> [f32; 2] {
    use effect_params::graphic::{POSITION_X, POSITION_Y};
    [POSITION_X.clamp(x), POSITION_Y.clamp(y)]
}

/// The width and height per unit of size of a block that draws `content`.
fn unit_of(content: Option<GraphicContent>) -> [f32; 2] {
    content
        .map_or([0.0; 2], |content| {
            [content.unit_width(), content.unit_extent()[1]]
        })
        .map(|side| if side > 0.0 { side } else { EMPTY_SIDE })
}

/// What a block handle edits.
struct BlockSpec {
    shape: BlockShape,
    size_spec: FloatParamSpec,
    /// A text's [`crate::pipeline::TextBlock::width`]; images have none.
    wrap: Option<f32>,
    name: String,
}

impl BlockSpec {
    fn of(handle: &EffectHandle, instance: usize, count: usize) -> Option<Self> {
        use effect_params::{image, text};
        let numbered = |single: &'static str, several: &'static str| {
            if count > 1 {
                tr_fmt(several, &[("number", &(instance + 1))])
            } else {
                tr(single).to_owned()
            }
        };
        Some(match handle.effect {
            MaskEffect::Text => {
                let block = handle.settings.text.blocks.get(instance)?;
                Self {
                    shape: BlockShape {
                        position: clamp_position(block.position),
                        size: block.size,
                        unit: unit_of(Some(block.content())),
                        rotation: block.rotation,
                    },
                    size_spec: text::SIZE,
                    wrap: Some(block.width),
                    name: numbered("Text block", "Text {number}"),
                }
            }
            MaskEffect::Image => {
                let item = handle.settings.image.items.get(instance)?;
                Self {
                    shape: BlockShape {
                        position: clamp_position(item.position),
                        size: item.size,
                        unit: unit_of(item.view().map(GraphicContent::Image)),
                        rotation: item.rotation,
                    },
                    size_spec: image::SIZE,
                    wrap: None,
                    name: numbered("Image", "Image {number}"),
                }
            }
            _ => return None,
        })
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
        let tool = BlockTool {
            ui,
            frames,
            handle,
            instance,
            spec: &spec,
            shape: spec.shape,
            edits: Vec::new(),
        };
        let block_edits = tool.show(painter, instance == selected);
        edits.extend(block_edits.into_iter().map(|edit| (instance, edit)));
    }
    edits
}

/// One block's frame and handles in a frame of the app.
struct BlockTool<'a> {
    ui: &'a Ui,
    frames: Frames<'a>,
    handle: &'a EffectHandle,
    instance: usize,
    /// The block as the frame found it.
    spec: &'a BlockSpec,
    /// Its shape as this frame's edits leave it.
    shape: BlockShape,
    edits: Vec<EffectHandleEdit>,
}

impl BlockTool<'_> {
    fn show(mut self, painter: &egui::Painter, selected: bool) -> Vec<EffectHandleEdit> {
        let (body_active, snapped) = self.move_block(selected);
        // Registered after the block, so a handle takes the pointer where
        // they overlap.
        let sizing = selected && self.resize();
        let wrap = self.spec.wrap.filter(|_| selected);
        let wrapping = wrap.is_some_and(|wrap| self.wrap(wrap));
        let turning = selected && self.rotate();

        if let Some(snapped) = snapped {
            snapped.paint_guides(
                &painter.with_clip_rect(self.frames.output.intersect(self.frames.viewport)),
                self.frames.output,
            );
        }
        let active = body_active || sizing || wrapping || turning;
        self.paint_frame(painter, selected, active);
        let label = handles::POINT_REACH + 6.0;
        if wrap.is_some() {
            let edge = self.shape.at(self.frames, WRAP_EDGE);
            handles::paint_point(
                painter,
                edge,
                handles::SECONDARY_POINT_RADIUS,
                Color32::WHITE,
            );
            if wrapping {
                handles::paint_value_label(
                    painter,
                    edge,
                    label,
                    format!("{:.1}", self.shape.unit[0]),
                );
            }
        }
        if sizing {
            let corner = self.shape.at(self.frames, SIZE_CORNER);
            handles::paint_value_label(painter, corner, label, format!("{:.1}", self.shape.size));
        }
        if turning {
            let (_, knob) = self.shape.knob(self.frames);
            let degrees = format!("{}°", format_signed(self.shape.rotation));
            handles::paint_value_label(painter, knob, 18.0, degrees);
        }
        self.edits
    }

    fn id(&self, part: &'static str) -> egui::Id {
        handle_id(self.ui, self.handle.target, self.instance, part)
    }

    /// The block itself moves it. Returns whether the pointer is on it, and
    /// the lines it met.
    fn move_block(&mut self, selected: bool) -> (bool, Option<Snapped>) {
        let (ui, frames) = (self.ui, self.frames);
        let bounds = Rect::from_points(&self.shape.corners(frames));
        let center = self.shape.at(frames, egui::Vec2::ZERO);
        let body = ui.interact(
            bounds.intersect(frames.viewport),
            self.id("block"),
            Sense::click_and_drag(),
        );
        if body.drag_started() || body.clicked() {
            body.request_focus();
        }
        let [x, y] = self.shape.position;
        body.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(
                egui::WidgetType::Other,
                ui.is_enabled(),
                &self.spec.name,
            );
            info.current_text_value = Some(format!("{x:.0}%, {y:.0}%"));
            info
        });
        if !selected && body.is_pointer_button_down_on() {
            self.edits.push(EffectHandleEdit::Select);
        }
        let mut snapped = None;
        let position = if let Some(moved) = drag_to(ui, &body, Placement::at(center)) {
            // The block's bounds, rotation included, moved with its center.
            let dragged = bounds.translate(moved - center);
            let block = SnapLines::frame_anchors(frames.output).snap(dragged, SNAP_REACH);
            let moved = moved + (block.rect.min - dragged.min);
            snapped = Some(block);
            frames.position_at(Frame::Output, moved)
        } else {
            let steps = arrow_steps(ui, &body);
            [x + steps.x, y + steps.y]
        };
        self.shape.position = clamp_position(position);
        if self.shape.position != self.spec.shape.position {
            self.edits
                .push(EffectHandleEdit::Position(self.shape.position));
        }
        set_grab_cursor(ui, &body);
        (is_active(&body), snapped)
    }

    /// The handle at `side` of the frame, and where it is dragged to. It
    /// reaches less far into a small block ([`INWARD_REACH`]) and further out
    /// instead.
    fn frame_handle(
        &self,
        part: &'static str,
        side: egui::Vec2,
        name: &'static str,
        value: f32,
    ) -> (egui::Response, Option<Pos2>) {
        let (frames, shape) = (self.frames, &self.spec.shape);
        let point = shape.at(frames, side);
        let outward = point - shape.at(frames, egui::Vec2::ZERO);
        // The reach is a square, so along the longer of the two axes.
        let distance = outward.abs().max_elem().max(f32::EPSILON);
        let beyond = (handles::POINT_REACH - distance * INWARD_REACH).max(0.0);
        let reach = point + outward / distance * beyond;
        let name = tr_fmt(name, &[("name", &self.spec.name)]);
        let response = grab(self.ui, self.id(part), reach, &name, format!("{value:.1}"));
        let moved = drag_to(self.ui, &response, Placement::at(point));
        (response, moved)
    }

    /// The corner handle sizes the block, keeping its center. Returns whether
    /// the pointer is on it, as the other handles do.
    fn resize(&mut self) -> bool {
        let shape = self.spec.shape;
        let (response, moved) =
            self.frame_handle("block-size", SIZE_CORNER, "{name} size", shape.size);
        let spec = self.spec.size_spec;
        let size = if let Some(moved) = moved {
            let center = shape.at(self.frames, egui::Vec2::ZERO);
            let diagonal = shape.at(self.frames, SIZE_CORNER) - center;
            shape.size * (moved - center).dot(diagonal) / diagonal.length_sq().max(1.0)
        } else {
            shape.size + page_steps(self.ui, &response) * spec.step as f32
        };
        self.shape.size = spec.clamp(size);
        if self.shape.size != shape.size {
            self.edits.push(EffectHandleEdit::Size(self.shape.size));
        }
        if is_active(&response) {
            self.ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
        is_active(&response)
    }

    /// The handle on a text's left edge, away from the corner's, sets the
    /// width its lines wrap at, now `wrap`.
    fn wrap(&mut self, wrap: f32) -> bool {
        let shape = self.spec.shape;
        let (response, moved) = self.frame_handle("block-width", WRAP_EDGE, "{name} width", wrap);
        let spec = effect_params::text::WIDTH;
        // 0 ends the wrapping, which only a double-click does here.
        let wrapped = |width: f32| spec.clamp(width).max(spec.step as f32);
        let width = if moduwu_design::double_tapped(&response) {
            spec.default
        } else if let Some(moved) = moved {
            let center = shape.at(self.frames, egui::Vec2::ZERO);
            let half = (moved - center).dot(shape.turned(WRAP_EDGE));
            wrapped(2.0 * half / shape.scale(self.frames).max(1.0))
        } else {
            let steps = arrow_steps(self.ui, &response);
            let steps = (steps.x - steps.y) * spec.step as f32;
            // A text that does not wrap yet starts at the width it has.
            let from = if wrap > 0.0 { wrap } else { shape.unit[0] };
            if steps == 0.0 {
                wrap
            } else {
                wrapped(from + steps)
            }
        };
        if width != wrap {
            if width > 0.0 {
                self.shape.unit[0] = width;
            }
            self.edits.push(EffectHandleEdit::Width(width));
        }
        if is_active(&response) {
            self.ui
                .ctx()
                .set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        is_active(&response)
    }

    /// The knob above the block turns it about its center.
    fn rotate(&mut self) -> bool {
        let (ui, shape) = (self.ui, self.spec.shape);
        let (_, knob) = shape.knob(self.frames);
        let response = grab(
            ui,
            self.id("block-rotation"),
            knob,
            &tr_fmt("{name} rotation", &[("name", &self.spec.name)]),
            format!("{}°", format_signed(shape.rotation)),
        );
        let spec = effect_params::graphic::ROTATION;
        let rotation = if moduwu_design::double_tapped(&response) {
            spec.default
        } else if let Some(moved) = drag_to(ui, &response, Placement::at(knob)) {
            // The knob rests straight above the center at 0°.
            let delta = moved - shape.at(self.frames, egui::Vec2::ZERO);
            if delta.length_sq() > 1.0 {
                let snap = ui.input(|input| input.modifiers.shift);
                knob_angle(delta.y.atan2(delta.x).to_degrees() + 90.0, snap)
            } else {
                shape.rotation
            }
        } else {
            let steps = arrow_steps(ui, &response);
            wrap_degrees(shape.rotation + steps.x - steps.y)
        };
        self.shape.rotation = spec.clamp(rotation);
        if self.shape.rotation != shape.rotation {
            self.edits
                .push(EffectHandleEdit::Angle(self.shape.rotation));
        }
        set_grab_cursor(ui, &response);
        is_active(&response)
    }

    /// The block's frame; the selected one's carries the corner handle and the
    /// rotation knob.
    fn paint_frame(&self, painter: &egui::Painter, selected: bool, active: bool) {
        let mut painter = painter.clone();
        if !selected {
            painter.multiply_opacity(UNSELECTED_OPACITY);
        }
        let width = if active { 2.0 } else { 1.25 };
        let corners = self.shape.corners(self.frames);
        // A dark line under the white one keeps the frame visible on any photo.
        let outline = |stroke: Stroke| {
            painter.add(Shape::closed_line(corners.to_vec(), stroke));
        };
        outline(Stroke::new(width + 2.0, Color32::from_black_alpha(110)));
        outline(Stroke::new(width, Color32::WHITE));
        if !selected {
            return;
        }
        let corner = self.shape.at(self.frames, SIZE_CORNER);
        handles::paint_ring(
            &painter,
            corner,
            handles::POINT_RADIUS + 2.0,
            Stroke::new(width, Color32::WHITE),
        );
        handles::paint_point(&painter, corner, handles::POINT_RADIUS, Color32::WHITE);
        let (top, knob) = self.shape.knob(self.frames);
        handles::paint_stem(&painter, top, knob, Color32::WHITE);
        handles::paint_ring(
            &painter,
            knob,
            handles::ROTATION_RADIUS,
            Stroke::new(2.0, Color32::WHITE),
        );
    }
}
