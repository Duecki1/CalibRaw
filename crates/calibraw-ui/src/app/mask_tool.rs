//! Pointer edits of the selected mask component. The preview's mask tool
//! (`ui::preview::tools::masks`) reads the pointer and returns these actions;
//! `apply_mask_tool_actions` applies them in order within the same frame.

use super::geometry_edit::{
    drag_linear, drag_path, drag_radial, extend_object_strokes, paint_brush_dabs, BrushPaint,
};
use super::*;
use crate::i18n::tr;
use crate::pipeline::{BrushDab, ObjectSource};
use calibraw_core::color_math::{srgb_decode, srgb_encode};

/// Upper bound on subject-refinement dabs shared by Subject and Background.
const MAX_REFINEMENT_DABS: usize = 65_536;
/// Brush dabs sampled along the pointer path since the previous frame.
/// Positions are normalized source coordinates.
pub(crate) struct BrushStrokeSamples {
    /// The pointer position this frame.
    pub(crate) uv: [f32; 2],
    /// Dab size after zoom compensation, in the units of the brush size.
    pub(crate) dab_size: f32,
    /// True when this sample starts a new stroke.
    pub(crate) first: bool,
    pub(crate) samples: Vec<[f32; 2]>,
}

pub(crate) enum MaskToolAction {
    /// Nothing editable is selected: end the interaction and drop the tool.
    Deactivate,
    Activate(MaskKind),
    /// The next brush sample starts a new stroke.
    RestartStroke,
    /// The primary button is up: end the drag and keep the touch edit. An
    /// object component whose strokes are not yet selected requests its mask.
    EndGesture {
        request_object: Option<(usize, usize)>,
    },
    /// Back up the component so a second finger can cancel the edit.
    BeginTouchGesture {
        mask_index: usize,
        component_index: usize,
    },
    BeginDrag(Option<MaskDragState>),
    /// Refine's area tool acts on the subject refinement.
    Refine(Vec<AreaToolAction>),
    EditComponent(MaskPointerEdit),
    /// A click on a people component: the person under `point`, in
    /// normalized source coordinates, is added to its people or removed.
    PickPerson {
        mask_index: usize,
        component_index: usize,
        point: [f32; 2],
    },
}

/// The pointer acting on one component, in normalized source coordinates.
pub(crate) struct MaskPointerEdit {
    pub(crate) mask_index: usize,
    pub(crate) component_index: usize,
    pub(crate) kind: MaskKind,
    pub(crate) uv: [f32; 2],
    /// Present for brush and object components.
    pub(crate) stroke: Option<BrushStrokeSamples>,
    /// Source pixel dimensions; handle rotation and resizing work in pixels.
    pub(crate) source_width: u32,
    pub(crate) source_height: u32,
}

impl CalibRawApp {
    pub(crate) fn apply_mask_tool_actions(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        actions: Vec<MaskToolAction>,
    ) {
        for action in actions {
            self.apply_mask_tool_action(ctx, frame, action);
        }
    }

    fn apply_mask_tool_action(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        action: MaskToolAction,
    ) {
        match action {
            MaskToolAction::Deactivate => {
                self.finish_mask_geometry_interaction();
                self.masks.active_tool = None;
            }
            MaskToolAction::Activate(kind) => self.masks.active_tool = Some(kind),
            MaskToolAction::RestartStroke => self.masks.last_brush_point = None,
            MaskToolAction::EndGesture { request_object } => {
                self.finish_mask_geometry_interaction();
                self.masks.last_brush_point = None;
                self.masks.drag = None;
                self.commit_mask_touch_gesture();
                if let Some((mask_index, component_index)) = request_object {
                    self.request_object_mask(ObjectTarget::Edit(ObjectSource::Mask {
                        mask_index,
                        component_index,
                    }));
                }
            }
            MaskToolAction::BeginTouchGesture {
                mask_index,
                component_index,
            } => self.begin_mask_touch_gesture(mask_index, component_index),
            MaskToolAction::BeginDrag(drag) => self.masks.drag = drag,
            MaskToolAction::Refine(actions) => {
                self.apply_area_tool_actions(ctx, frame, AreaOwner::Refine, actions);
            }
            MaskToolAction::EditComponent(edit) => {
                // A shape is in a gesture only once the press took hold of
                // it; the other tools act wherever they are pressed.
                let paints = matches!(
                    edit.kind,
                    MaskKind::Brush | MaskKind::Object | MaskKind::ColorRange
                );
                if paints || self.masks.drag.is_some() {
                    canvas_gesture::claim_photo(ctx);
                }
                self.edit_mask_component(ctx, edit);
            }
            MaskToolAction::PickPerson {
                mask_index,
                component_index,
                point,
            } => self.pick_person(mask_index, component_index, point, frame),
        }
    }

    /// Paints `stroke` into the subject refinement; whether it changed.
    pub(super) fn paint_subject_refinement(&mut self, stroke: &BrushStrokeSamples) -> bool {
        let refinement = &mut self.masks.stack.subject_refinement;
        let opacity = self.masks.brush_mode.dab_opacity(true, refinement.flow);
        let mut changed = false;
        if stroke.first && !stroke.samples.is_empty() && refinement.dabs.len() < MAX_REFINEMENT_DABS
        {
            refinement.stroke_starts.push(refinement.dabs.len());
        }
        for &center in &stroke.samples {
            if refinement.dabs.len() >= MAX_REFINEMENT_DABS {
                break;
            }
            refinement.dabs.push(BrushDab {
                center,
                opacity,
                size: stroke.dab_size,
                feather: refinement.feather,
            });
            changed = true;
        }
        changed
    }

    fn edit_mask_component(&mut self, ctx: &egui::Context, edit: MaskPointerEdit) {
        let MaskPointerEdit {
            mask_index,
            mut component_index,
            kind,
            uv,
            stroke,
            source_width,
            source_height,
        } = edit;
        let color_was_sampled = self
            .masks
            .stack
            .masks
            .get(mask_index)
            .and_then(|mask| mask.components.get(component_index))
            .is_some_and(|component| {
                matches!(
                    &component.geometry,
                    MaskGeometry::ColorRange { sampled: true, .. }
                )
            });

        let mut changed = false;
        if kind == MaskKind::Object && self.masks.last_brush_point.is_none() {
            let Some(target) = self.prepare_object_mask_for_stroke(mask_index, component_index)
            else {
                return;
            };
            changed |= target != component_index;
            component_index = target;
        }

        let brush_mode = self.masks.brush_mode;
        let drag = self.masks.drag;
        let source = (source_width, source_height);
        if let Some(component) = self
            .masks
            .stack
            .masks
            .get_mut(mask_index)
            .and_then(|mask| mask.components.get_mut(component_index))
        {
            let edited = match (&mut component.geometry, kind) {
                (geometry @ MaskGeometry::Brush { .. }, MaskKind::Brush) => {
                    let Some(stroke) = stroke.as_ref() else {
                        return;
                    };
                    let BrushPaint { painted, full } =
                        paint_brush_dabs(geometry, brush_mode, stroke);
                    if full {
                        self.ui.notice = Some(
                            tr("This brush component is full. Add another brush component to keep painting.")
                                .to_owned(),
                        );
                    }
                    if painted {
                        self.masks.last_brush_point = Some(stroke.uv);
                    }
                    painted
                }
                (geometry @ MaskGeometry::Radial { .. }, MaskKind::Radial) => {
                    drag_radial(geometry, drag, uv, source)
                }
                (geometry @ MaskGeometry::Linear { .. }, MaskKind::Linear) => {
                    drag_linear(geometry, drag, uv, source)
                }
                (MaskGeometry::Path { points, .. }, MaskKind::Path) => {
                    drag_path(points, drag, uv, source)
                }
                (MaskGeometry::Object { strokes, .. }, MaskKind::Object) => {
                    let Some(stroke) = stroke.as_ref() else {
                        return;
                    };
                    changed |= extend_object_strokes(strokes, stroke);
                    if changed {
                        self.masks.last_brush_point = Some(stroke.uv);
                    }
                    false
                }
                (
                    geometry @ MaskGeometry::ColorRange {
                        source: Some(_), ..
                    },
                    MaskKind::ColorRange,
                ) => sample_color_range(geometry, uv),
                _ => false,
            };
            changed |= edited;
        }

        if changed {
            self.note_mask_geometry_interaction(mask_index);
            if kind == MaskKind::ColorRange && !color_was_sampled {
                self.blink_selected_component();
            }
            ctx.request_repaint();
        }
    }
}

/// Source pixels on each side of the sampled one that its colour is averaged
/// over, so sensor noise does not decide the sampled colour.
const COLOR_SAMPLE_RADIUS: usize = 2;

/// Sample the source colour around `uv`; `uv` lies inside the editable image.
/// Averages in linear light and stores display-encoded sRGB.
fn sample_color_range(geometry: &mut MaskGeometry, uv: [f32; 2]) -> bool {
    let MaskGeometry::ColorRange {
        source: Some(source),
        sample,
        sampled,
        ..
    } = geometry
    else {
        return false;
    };
    let width = source.width as usize;
    let height = source.height as usize;
    if width == 0 || height == 0 {
        return false;
    }
    let x = (uv[0] * width.saturating_sub(1) as f32).round() as usize;
    let y = (uv[1] * height.saturating_sub(1) as f32).round() as usize;
    let columns = x.saturating_sub(COLOR_SAMPLE_RADIUS)..=(x + COLOR_SAMPLE_RADIUS).min(width - 1);
    let rows = y.saturating_sub(COLOR_SAMPLE_RADIUS)..=(y + COLOR_SAMPLE_RADIUS).min(height - 1);
    let mut sum = [0.0f32; 3];
    let mut count = 0.0f32;
    for row in rows {
        for column in columns.clone() {
            let index = (row * width + column) * 4;
            for (channel, total) in sum.iter_mut().enumerate() {
                *total += srgb_decode(source.rgba[index + channel] as f32 / 255.0);
            }
            count += 1.0;
        }
    }
    *sample = sum.map(|total| srgb_encode(total / count));
    *sampled = true;
    true
}
