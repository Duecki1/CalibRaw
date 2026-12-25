//! The area tools: picking where a tool acts with a brush, an object
//! selection, a freeform lasso, a path of points or a radial or linear
//! shape. Remove fills the
//! area it picks; Refine adds it to the subject or cuts it away. The preview
//! reads the pointer (`ui::preview::tools::area`) and returns
//! [`AreaToolAction`]s; [`CalibRawApp::apply_area_tool_actions`] applies them
//! to the owner's area.
//!
//! Area parts are mask components in native normalized coordinates, edited
//! with the mask tool's geometry editors (`geometry_edit`).

use super::ai::MaskSourceUse;
use super::geometry_edit::{
    drag_linear, drag_path, drag_radial, extend_object_strokes, paint_brush_dabs, MAX_STROKE_POINTS,
};
use super::*;
use crate::i18n::tr;
use crate::pipeline::{
    MaskCombineMode, MaskComponent, ObjectSource, PathPoint, RefineItem, MAX_PATH_POINTS,
};

/// A tool that picks an area on the photo.
///
/// Freeform and Path both make Path parts: Freeform from one drawn outline,
/// closed on release, and Path from points placed one at a time, which keep
/// their handles. An owner offers one of the two ([`AreaOwner::tools`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AreaTool {
    #[default]
    Brush,
    Object,
    Freeform,
    Path,
    Radial,
    Linear,
}

impl AreaTool {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Brush => tr("Brush"),
            Self::Object => tr("Object"),
            Self::Freeform => tr("Freeform"),
            Self::Path => tr("Path"),
            Self::Radial => tr("Radial"),
            Self::Linear => tr("Linear"),
        }
    }

    pub(crate) const fn icon(self) -> &'static str {
        match self {
            Self::Brush => egui_phosphor::bold::PAINT_BRUSH,
            Self::Object => egui_phosphor::bold::CURSOR_CLICK,
            Self::Freeform => egui_phosphor::bold::LASSO,
            Self::Path => egui_phosphor::bold::PEN_NIB,
            Self::Radial => egui_phosphor::bold::CIRCLE_DASHED,
            Self::Linear => egui_phosphor::bold::LINE_SEGMENT,
        }
    }

    pub(crate) const fn kind(self) -> MaskKind {
        match self {
            Self::Brush => MaskKind::Brush,
            Self::Object => MaskKind::Object,
            Self::Freeform | Self::Path => MaskKind::Path,
            Self::Radial => MaskKind::Radial,
            Self::Linear => MaskKind::Linear,
        }
    }

    /// Whether the tool paints dabs along the pointer path.
    pub(crate) const fn paints(self) -> bool {
        matches!(self, Self::Brush | Self::Object)
    }

    /// A new part of the tool, combining by `combine`, with prompt strokes
    /// of `brush_size`. Remove's parts have hard edges, since Remove fills
    /// what they cover at least half; Refine's shapes keep the defaults
    /// masks give them.
    fn new_part(
        self,
        owner: AreaOwner,
        combine: MaskCombineMode,
        brush_size: f32,
    ) -> MaskComponent {
        // The tool names its parts in the interface; their own name is not shown.
        let kind = self.kind();
        let mut part = MaskComponent::new(kind, combine, kind.label());
        let hard = owner == AreaOwner::Remove;
        match &mut part.geometry {
            MaskGeometry::Brush { size, feather, .. } => {
                *size = brush_size;
                *feather = 0.0;
            }
            MaskGeometry::Object {
                brush_size: size, ..
            } => *size = brush_size,
            MaskGeometry::Radial { feather, .. } if hard => *feather = 0.0,
            _ => {}
        }
        part
    }
}

/// Whose area an area tool edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AreaOwner {
    /// The Remove draft, filled once committed.
    Remove,
    /// The subject refinement shared by Subject and Background masks.
    Refine,
}

impl AreaOwner {
    /// The tools the owner offers, in its picker's order. Their kinds
    /// differ, so a part's kind names the tool that made it
    /// ([`Self::tool_of`]).
    pub(crate) const fn tools(self) -> &'static [AreaTool] {
        match self {
            // `crate::pipeline::REMOVE_AREA_KINDS`.
            Self::Remove => &[
                AreaTool::Brush,
                AreaTool::Object,
                AreaTool::Freeform,
                AreaTool::Radial,
            ],
            // Its brush and `crate::pipeline::RefineArea::KINDS`.
            Self::Refine => &[
                AreaTool::Brush,
                AreaTool::Object,
                AreaTool::Path,
                AreaTool::Radial,
                AreaTool::Linear,
            ],
        }
    }

    /// The tool of the owner's that makes parts of `kind`.
    pub(crate) fn tool_of(self, kind: MaskKind) -> Option<AreaTool> {
        self.tools()
            .iter()
            .copied()
            .find(|tool| tool.kind() == kind)
    }
}

/// How [`BrushMode`] reads as an area's combine mode: painting adds,
/// erasing subtracts.
pub(crate) const fn area_combine(mode: BrushMode) -> MaskCombineMode {
    match mode {
        BrushMode::Paint => MaskCombineMode::Add,
        BrushMode::Erase => MaskCombineMode::Subtract,
    }
}

/// The pointer's state in an area tool, between frames.
#[derive(Clone, Debug, Default)]
pub(crate) struct AreaPointer {
    /// A press is acting with the tool; its release ends the gesture.
    pub(crate) active: bool,
    /// The shape handle, or the new shape, the press holds.
    pub(crate) drag: Option<MaskDragState>,
    /// The part the gesture edits.
    pub(crate) part: Option<usize>,
    pub(crate) last_brush_point: Option<[f32; 2]>,
    /// The freeform outline drawn so far.
    pub(crate) lasso: Vec<[f32; 2]>,
    /// The Remove draft before a touch gesture, restored if a second finger
    /// turns the gesture into a pinch. Refine's touch gestures are backed
    /// up with the mask they refine (`MaskTouchGestureBackup`).
    touch_backup: Option<Area>,
}

/// What the pointer does with an area tool this frame. Positions are native
/// normalized source coordinates.
pub(crate) enum AreaToolAction {
    /// Brush or object prompt samples along the pointer path.
    Stroke(BrushStrokeSamples),
    /// The next sample starts a new stroke.
    RestartStroke,
    /// The press took hold of a handle of `part`, or, without a part, starts
    /// a new shape.
    BeginDrag {
        part: Option<usize>,
        drag: MaskDragState,
    },
    /// The held shape follows the pointer, in a source of `source` pixels.
    Drag { uv: [f32; 2], source: (u32, u32) },
    /// The Freeform outline reaches a point.
    Lasso([f32; 2]),
    /// A touch starts the gesture: keep what it may have to restore.
    BeginTouchGesture,
    /// The primary button is up: a shape or lasso ends, and an object
    /// stroke asks for its selection.
    EndGesture,
}

/// Closed freeform outlines keep points at least this far apart, in
/// normalized source coordinates, up to [`MAX_PATH_POINTS`].
const LASSO_POINT_SPACING: f32 = 0.0015;

impl CalibRawApp {
    /// The tool and mode `owner` picks its area with.
    pub(crate) fn area_tool_of(&self, owner: AreaOwner) -> (AreaTool, BrushMode) {
        match owner {
            AreaOwner::Remove => (self.inpaint.area_tool, self.inpaint.area_mode),
            AreaOwner::Refine => (self.masks.refine_tool, self.masks.brush_mode),
        }
    }

    /// Picks `owner`'s tool. A gesture in progress stops; the part whose
    /// handles show stays only while it is of the new tool.
    pub(crate) fn select_area_tool(&mut self, owner: AreaOwner, tool: AreaTool) {
        let (current, _) = self.area_tool_of(owner);
        if current == tool {
            return;
        }
        *self.area_pointer_mut(owner) = AreaPointer::default();
        if owner == AreaOwner::Refine {
            self.finish_mask_geometry_interaction();
        }
        match owner {
            AreaOwner::Remove => {
                self.inpaint.area_tool = tool;
                // Choosing a tool to pick an area with ends Select.
                self.inpaint.picking_strokes = false;
            }
            AreaOwner::Refine => {
                self.masks.refine_tool = tool;
                let keeps = self.area_handle_part(owner).is_some_and(|index| {
                    self.area_parts(owner)
                        .get(index)
                        .is_some_and(|part| part.kind == tool.kind())
                });
                if !keeps {
                    self.masks.selected_refine_area = None;
                }
            }
        }
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn area_pointer(&self, owner: AreaOwner) -> &AreaPointer {
        match owner {
            AreaOwner::Remove => &self.inpaint.area_pointer,
            AreaOwner::Refine => &self.masks.refine_pointer,
        }
    }

    fn area_pointer_mut(&mut self, owner: AreaOwner) -> &mut AreaPointer {
        match owner {
            AreaOwner::Remove => &mut self.inpaint.area_pointer,
            AreaOwner::Refine => &mut self.masks.refine_pointer,
        }
    }

    /// The parts of `owner`'s area, in order.
    pub(crate) fn area_parts(&self, owner: AreaOwner) -> Vec<&MaskComponent> {
        match owner {
            AreaOwner::Remove => self.inpaint.draft.parts().iter().collect(),
            AreaOwner::Refine => self
                .masks
                .stack
                .subject_refinement
                .areas
                .iter()
                .map(|area| &area.part)
                .collect(),
        }
    }

    /// The part whose handles the pointer can take hold of: Remove's latest
    /// part, or the refinement area selected in its card.
    pub(crate) fn area_handle_part(&self, owner: AreaOwner) -> Option<usize> {
        match owner {
            AreaOwner::Remove => self.inpaint.draft.parts().len().checked_sub(1),
            AreaOwner::Refine => self
                .masks
                .selected_refine_area
                .filter(|&index| index < self.masks.stack.subject_refinement.areas.len()),
        }
    }

    fn area_part_mut(&mut self, owner: AreaOwner, index: usize) -> Option<&mut MaskComponent> {
        match owner {
            AreaOwner::Remove => self.inpaint.draft.parts_mut().get_mut(index),
            AreaOwner::Refine => self
                .masks
                .stack
                .subject_refinement
                .areas
                .get_mut(index)
                .map(|area| &mut area.part),
        }
    }

    /// Adds `part` to `owner`'s area and returns its index.
    fn push_area_part(&mut self, owner: AreaOwner, part: MaskComponent) -> usize {
        match owner {
            AreaOwner::Remove => {
                self.inpaint.draft.push(part);
                self.inpaint.draft.parts().len() - 1
            }
            AreaOwner::Refine => {
                let refinement = &mut self.masks.stack.subject_refinement;
                refinement.push_area(part);
                let index = refinement.areas.len() - 1;
                self.masks.selected_refine_area = Some(index);
                index
            }
        }
    }

    /// Drops the part `index` of `owner`'s area.
    pub(crate) fn remove_area_part(&mut self, owner: AreaOwner, index: usize) {
        match owner {
            AreaOwner::Remove => {
                if index + 1 == self.inpaint.draft.parts().len() {
                    self.inpaint.draft.pop();
                    self.forget_object_target(ObjectTarget::RemoveDraft { part: index });
                    self.note_remove_draft_changed();
                }
            }
            AreaOwner::Refine => {
                let areas = &mut self.masks.stack.subject_refinement.areas;
                if index >= areas.len() {
                    return;
                }
                areas.remove(index);
                self.masks.selected_refine_area = None;
                self.forget_object_target(ObjectTarget::Edit(ObjectSource::Refinement {
                    area_index: index,
                }));
                self.mark_all_mask_layers_dirty();
            }
        }
    }

    /// Deletes row `row` of Refine's list (`SubjectRefinement::items`): a run
    /// of brush strokes or an area. Deleting strokes keeps the areas'
    /// indices, so their selection and object job stay valid.
    pub(crate) fn delete_refine_item(&mut self, row: usize) {
        let refinement = &mut self.masks.stack.subject_refinement;
        match refinement.items().get(row).cloned() {
            Some(RefineItem::Brush { dabs, .. }) => {
                refinement.remove_brush_strokes(dabs);
                self.masks.refine_pointer = AreaPointer::default();
                self.mark_all_mask_layers_dirty();
            }
            Some(RefineItem::Area(index)) => self.remove_area_part(AreaOwner::Refine, index),
            None => {}
        }
    }

    /// The object job's state for `target` no longer applies: its indices moved.
    pub(super) fn forget_object_target(&mut self, target: ObjectTarget) {
        if self.ai.object_cache.as_ref().is_some_and(|(cached, _)| {
            matches!(
                (cached, target),
                (
                    ObjectTarget::Edit(ObjectSource::Refinement { .. }),
                    ObjectTarget::Edit(ObjectSource::Refinement { .. })
                ) | (
                    ObjectTarget::RemoveDraft { .. },
                    ObjectTarget::RemoveDraft { .. }
                )
            )
        }) {
            self.ai.object_cache = None;
        }
    }

    /// Redraws what shows `owner`'s area while a gesture changes it.
    fn note_area_changed(&mut self, owner: AreaOwner) {
        match owner {
            AreaOwner::Remove => self.note_remove_draft_changed(),
            AreaOwner::Refine => {
                self.note_subject_refinement_interaction();
                self.egui_ctx.request_repaint();
            }
        }
    }

    pub(crate) fn note_remove_draft_changed(&mut self) {
        self.inpaint.draft_revision = self.inpaint.draft_revision.wrapping_add(1);
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn apply_area_tool_actions(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        owner: AreaOwner,
        actions: Vec<AreaToolAction>,
    ) {
        for action in actions {
            self.apply_area_tool_action(ctx, frame, owner, action);
        }
    }

    fn apply_area_tool_action(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        owner: AreaOwner,
        action: AreaToolAction,
    ) {
        let (tool, mode) = self.area_tool_of(owner);
        if !matches!(
            action,
            AreaToolAction::EndGesture | AreaToolAction::RestartStroke
        ) {
            self.area_pointer_mut(owner).active = true;
        }
        match action {
            AreaToolAction::Stroke(stroke) => {
                canvas_gesture::claim_photo(ctx);
                let changed = match tool {
                    AreaTool::Brush => self.paint_area_brush(owner, mode, &stroke),
                    AreaTool::Object => self.extend_area_object(owner, mode, &stroke),
                    _ => false,
                };
                if changed {
                    self.area_pointer_mut(owner).last_brush_point = Some(stroke.uv);
                    self.note_area_changed(owner);
                }
            }
            AreaToolAction::RestartStroke => self.area_pointer_mut(owner).last_brush_point = None,
            AreaToolAction::BeginDrag { part, drag } => {
                let part = part.unwrap_or_else(|| {
                    let brush_size = self.area_brush_size(owner);
                    self.push_area_part(owner, tool.new_part(owner, area_combine(mode), brush_size))
                });
                let pointer = self.area_pointer_mut(owner);
                pointer.part = Some(part);
                pointer.drag = Some(drag);
            }
            AreaToolAction::Drag { uv, source } => {
                canvas_gesture::claim_photo(ctx);
                let AreaPointer {
                    drag: Some(drag),
                    part: Some(part),
                    ..
                } = *self.area_pointer(owner)
                else {
                    return;
                };
                let changed = self.area_part_mut(owner, part).is_some_and(|component| {
                    match component.geometry {
                        MaskGeometry::Radial { .. } => {
                            drag_radial(&mut component.geometry, Some(drag), uv, source)
                        }
                        MaskGeometry::Linear { .. } => {
                            drag_linear(&mut component.geometry, Some(drag), uv, source)
                        }
                        MaskGeometry::Path { ref mut points, .. } => {
                            drag_path(points, Some(drag), uv, source)
                        }
                        _ => false,
                    }
                });
                if changed {
                    self.note_area_changed(owner);
                }
            }
            AreaToolAction::Lasso(uv) => {
                canvas_gesture::claim_photo(ctx);
                let lasso = &mut self.area_pointer_mut(owner).lasso;
                let far_enough = lasso.last().is_none_or(|last| {
                    let (dx, dy) = (uv[0] - last[0], uv[1] - last[1]);
                    dx * dx + dy * dy >= LASSO_POINT_SPACING * LASSO_POINT_SPACING
                });
                if far_enough && lasso.len() < MAX_STROKE_POINTS {
                    lasso.push(uv);
                    ctx.request_repaint();
                }
            }
            AreaToolAction::BeginTouchGesture => {
                if owner == AreaOwner::Remove && self.inpaint.area_pointer.touch_backup.is_none() {
                    self.inpaint.area_pointer.touch_backup = Some(self.inpaint.draft.clone());
                }
            }
            AreaToolAction::EndGesture => self.end_area_gesture(frame, owner, tool, mode),
        }
    }

    /// A second finger turned the Remove gesture into a pinch: the draft
    /// returns to how it was before the gesture.
    pub(crate) fn cancel_area_touch_gesture(&mut self) {
        let pointer = std::mem::take(&mut self.inpaint.area_pointer);
        if let Some(draft) = pointer.touch_backup {
            if draft != self.inpaint.draft {
                self.inpaint.draft = draft;
                self.forget_object_target(ObjectTarget::RemoveDraft { part: 0 });
                self.note_remove_draft_changed();
            }
        }
    }

    /// The brush size `owner`'s brush and object prompts paint with.
    fn area_brush_size(&self, owner: AreaOwner) -> f32 {
        match owner {
            AreaOwner::Remove => self.inpaint.brush_size,
            AreaOwner::Refine => self.masks.stack.subject_refinement.size,
        }
    }

    /// Remove paints into its latest brush part while that combines by
    /// `mode`, and starts another otherwise; Refine paints its own strokes.
    fn paint_area_brush(
        &mut self,
        owner: AreaOwner,
        mode: BrushMode,
        stroke: &BrushStrokeSamples,
    ) -> bool {
        if owner == AreaOwner::Refine {
            return self.paint_subject_refinement(stroke);
        }
        let combine = area_combine(mode);
        let reusable = self.inpaint.draft.parts().last().is_some_and(|part| {
            part.combine == combine
                && matches!(&part.geometry, MaskGeometry::Brush { dabs, .. } if dabs.len() < MAX_STROKE_POINTS)
        });
        if !reusable {
            if stroke.samples.is_empty() {
                return false;
            }
            let part = AreaTool::Brush.new_part(owner, combine, self.inpaint.brush_size);
            self.inpaint.draft.push(part);
        }
        let Some(part) = self.inpaint.draft.parts_mut().last_mut() else {
            return false;
        };
        // Subtraction is the part's combine mode, so its dabs all paint.
        // A full part takes no more dabs; the next frame starts another.
        paint_brush_dabs(&mut part.geometry, BrushMode::Paint, stroke).painted
    }

    /// A stroke's first samples start a new object part; later ones extend
    /// its prompt.
    fn extend_area_object(
        &mut self,
        owner: AreaOwner,
        mode: BrushMode,
        stroke: &BrushStrokeSamples,
    ) -> bool {
        if stroke.first {
            if stroke.samples.is_empty() {
                return false;
            }
            let part = AreaTool::Object.new_part(owner, area_combine(mode), stroke.dab_size);
            let index = self.push_area_part(owner, part);
            self.area_pointer_mut(owner).part = Some(index);
        }
        let Some(part) = self.area_pointer(owner).part else {
            return false;
        };
        self.area_part_mut(owner, part)
            .is_some_and(|component| match &mut component.geometry {
                MaskGeometry::Object { strokes, .. } => extend_object_strokes(strokes, stroke),
                _ => false,
            })
    }

    fn end_area_gesture(
        &mut self,
        frame: &eframe::Frame,
        owner: AreaOwner,
        tool: AreaTool,
        mode: BrushMode,
    ) {
        let pointer = std::mem::take(self.area_pointer_mut(owner));
        match tool {
            AreaTool::Freeform => {
                if let Some(points) = lasso_path(&pointer.lasso) {
                    let mut part = tool.new_part(owner, area_combine(mode), 0.0);
                    if let MaskGeometry::Path { points: path, .. } = &mut part.geometry {
                        *path = points;
                    }
                    self.push_area_part(owner, part);
                    self.note_area_changed(owner);
                } else if !pointer.lasso.is_empty() {
                    // A lasso too short to enclose anything leaves its outline.
                    self.egui_ctx.request_repaint();
                }
            }
            // A path stays held between presses, so each adds a point.
            AreaTool::Path => {}
            AreaTool::Radial | AreaTool::Linear => {
                // A tap creates no shape: drop the empty part it began.
                if let Some(part) = pointer.part.filter(|&part| {
                    self.area_parts(owner)
                        .get(part)
                        .is_some_and(|component| !component.geometry.is_initialized())
                }) {
                    self.remove_area_part(owner, part);
                }
            }
            AreaTool::Object => {
                let target = pointer.part.map(|part| match owner {
                    AreaOwner::Remove => ObjectTarget::RemoveDraft { part },
                    AreaOwner::Refine => {
                        ObjectTarget::Edit(ObjectSource::Refinement { area_index: part })
                    }
                });
                if let Some(target) = target {
                    // SAM reads the canonical rendering of the photo, which
                    // masks render when their first Object component is
                    // made; an area may be the first to need it.
                    if self.mask_source_ready(MaskSourceUse::Object(target), frame) {
                        self.request_object_mask(target);
                    }
                }
            }
            AreaTool::Brush => {}
        }
        if owner == AreaOwner::Refine {
            self.finish_mask_geometry_interaction();
        }
    }
}

/// The closed path a lasso outlines, with points at least
/// [`LASSO_POINT_SPACING`] apart and no more than [`MAX_PATH_POINTS`];
/// `None` for fewer than three points.
fn lasso_path(lasso: &[[f32; 2]]) -> Option<Vec<PathPoint>> {
    if lasso.len() < 3 {
        return None;
    }
    let step = lasso.len().div_ceil(MAX_PATH_POINTS).max(1);
    let points = lasso
        .iter()
        .step_by(step)
        .map(|&position| PathPoint::corner(position))
        .collect::<Vec<_>>();
    (points.len() >= 3).then_some(points)
}
