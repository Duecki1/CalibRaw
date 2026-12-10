//! The portrait layout's quick controls: the selected sub-mask's drawing
//! tool settings in a rail on the photo's right edge, so drawing needs
//! neither the sheet nor its scrolling. A value button opens a vertical
//! slider beside the rail. While the rail shows, the sheet leaves its
//! controls out ([`QuickControl`] in `PropertyEdits`).
//!
//! The rail and slider float over the photo, so they are painted dark and
//! translucent with white marks in every theme, like the other on-photo
//! controls; the selection uses the theme's accent. On touch layouts each
//! button carries a short label below its icon; with a pointer the tooltip
//! names it.

use super::*;
use crate::app::AreaTool;
use crate::app::{MaskPropertiesControls, MaskPropertyAction, FEATHER_PERCENT, SIZE_PERCENT};
use crate::pipeline::DEFAULT_COLOR_TOLERANCE;
use eframe::egui::Color32;

/// Space between the rail and the edges of the free photo area.
const MARGIN: f32 = 12.0;
/// Padding between the rail's or the slider's edge and its contents.
const PADDING: f32 = 4.0;
/// Edge of a rail button.
const BUTTON: f32 = 40.0;
/// Height of the label below a button on touch layouts, and the width the
/// labelled rail gives it.
const LABEL_HEIGHT: f32 = 14.0;
const LABEL_WIDTH: f32 = 56.0;
/// Space between rail buttons, and the larger one between groups.
const BUTTON_GAP: f32 = 2.0;
const GROUP_GAP: f32 = 10.0;
/// The vertical slider's size, before it shrinks to the free photo area.
const SLIDER_SIZE: egui::Vec2 = egui::vec2(48.0, 232.0);
/// Space between the slider and the rail.
const SLIDER_GAP: f32 = 8.0;
/// Height of the value readout at the top of the slider.
const READOUT: f32 = 28.0;

const SURFACE: Color32 = Color32::from_black_alpha(150);
const MARK: Color32 = Color32::WHITE;

/// A value of a drawing tool, edited with a slider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum QuickValue {
    BrushSize,
    BrushFeather,
    ObjectBrushSize,
    RefinementSize,
    RefinementFeather,
    ColorTolerance,
}

/// A control of the selected sub-mask's drawing tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum QuickControl {
    /// The brush paints or erases.
    BrushMode,
    /// The subject refinement brush adds or subtracts.
    RefinementMode,
    Value(QuickValue),
}

/// A value's slider settings, shared by the sheet's slider and the rail's.
struct ValueSpec {
    /// Display units per unit of the stored parameter.
    scale: f32,
    id_salt: &'static str,
    label: &'static str,
    range: std::ops::RangeInclusive<f32>,
    decimals: usize,
    step: f64,
    reset: f32,
}

impl QuickControl {
    /// The controls the sub-mask's tool offers, top to bottom; `tool` is the
    /// properties' tool state.
    pub(super) fn of(component: &MaskComponent, tool: &MaskPropertiesControls) -> &'static [Self] {
        use QuickValue::*;
        match component.geometry {
            MaskGeometry::Brush { .. } => &[
                Self::BrushMode,
                Self::Value(BrushSize),
                Self::Value(BrushFeather),
            ],
            MaskGeometry::Object { .. } => &[Self::Value(ObjectBrushSize)],
            MaskGeometry::ColorRange { .. } => &[Self::Value(ColorTolerance)],
            // Refinement is only active on a Subject or Background sub-mask.
            MaskGeometry::Ai { .. } if tool.refinement_active => match tool.refine_tool {
                AreaTool::Brush => &[
                    Self::RefinementMode,
                    Self::Value(RefinementSize),
                    Self::Value(RefinementFeather),
                ],
                AreaTool::Object => &[Self::RefinementMode, Self::Value(RefinementSize)],
                _ => &[Self::RefinementMode],
            },
            _ => &[],
        }
    }

    /// Whether the control can be used: the sub-mask is on and, for the
    /// refinement brush, so is its card.
    fn enabled(self, component: &MaskComponent, tool: &MaskPropertiesControls) -> bool {
        let refinement = matches!(
            self,
            Self::RefinementMode
                | Self::Value(QuickValue::RefinementSize | QuickValue::RefinementFeather)
        );
        component.enabled && (!refinement || tool.refinement_enabled)
    }

    /// The control's rail buttons: a mode has one per mode.
    fn buttons(self) -> &'static [RailButton] {
        use QuickValue::*;
        match self {
            Self::BrushMode => &[
                RailButton::Mode(BrushMode::Paint, false),
                RailButton::Mode(BrushMode::Erase, false),
            ],
            Self::RefinementMode => &[
                RailButton::Mode(BrushMode::Paint, true),
                RailButton::Mode(BrushMode::Erase, true),
            ],
            Self::Value(BrushSize) => &[RailButton::Value(BrushSize)],
            Self::Value(BrushFeather) => &[RailButton::Value(BrushFeather)],
            Self::Value(ObjectBrushSize) => &[RailButton::Value(ObjectBrushSize)],
            Self::Value(RefinementSize) => &[RailButton::Value(RefinementSize)],
            Self::Value(RefinementFeather) => &[RailButton::Value(RefinementFeather)],
            Self::Value(ColorTolerance) => &[RailButton::Value(ColorTolerance)],
        }
    }
}

impl QuickValue {
    fn spec(self) -> ValueSpec {
        match self {
            Self::BrushSize | Self::ObjectBrushSize | Self::RefinementSize => ValueSpec {
                scale: 100.0,
                id_salt: "Size",
                label: "Size",
                range: SIZE_PERCENT,
                decimals: 2,
                step: 0.25,
                reset: if self == Self::RefinementSize {
                    3.5
                } else {
                    5.5
                },
            },
            Self::BrushFeather | Self::RefinementFeather => ValueSpec {
                scale: 100.0,
                id_salt: "Feather",
                label: "Feather",
                range: FEATHER_PERCENT,
                decimals: 0,
                step: 1.0,
                reset: 55.0,
            },
            Self::ColorTolerance => ValueSpec {
                scale: 1.0,
                id_salt: "Tolerance",
                label: "Tolerance",
                range: 0.005..=1.0,
                decimals: 3,
                step: 0.005,
                reset: DEFAULT_COLOR_TOLERANCE,
            },
        }
    }

    /// The value's slider in the sheet.
    pub(super) fn slider(self, ui: &mut Ui, current: f32) -> Option<f32> {
        let spec = self.spec();
        let mut displayed = current * spec.scale;
        let changed = AdjustmentSlider::new(tr(spec.label), &mut displayed, spec.range)
            .id_salt(spec.id_salt)
            .decimals(spec.decimals)
            .step(spec.step)
            .reset_to(spec.reset)
            .suffix(if spec.scale == 100.0 { " %" } else { "" })
            .show(ui);
        if changed {
            self.preview_ring(ui.ctx());
        }
        changed.then_some(displayed / spec.scale)
    }

    /// While a brush's size or feather is dragged, the photo shows its ring.
    fn preview_ring(self, ctx: &egui::Context) {
        if self != Self::ColorTolerance {
            crate::app::canvas_gesture::claim_brush_ring(ctx);
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::BrushSize | Self::ObjectBrushSize | Self::RefinementSize => {
                egui_phosphor::bold::CIRCLE
            }
            Self::BrushFeather | Self::RefinementFeather => egui_phosphor::bold::CIRCLE_DASHED,
            Self::ColorTolerance => egui_phosphor::bold::DROP_HALF,
        }
    }

    /// The current value, from the sub-mask's `geometry` or the `tool` state.
    fn read(self, geometry: &MaskGeometry, tool: &MaskPropertiesControls) -> Option<f32> {
        match (self, geometry) {
            (Self::BrushSize, MaskGeometry::Brush { size, .. }) => Some(*size),
            (Self::BrushFeather, MaskGeometry::Brush { feather, .. }) => Some(*feather),
            (Self::ObjectBrushSize, MaskGeometry::Object { brush_size, .. }) => Some(*brush_size),
            (Self::ColorTolerance, MaskGeometry::ColorRange { tolerance, .. }) => Some(*tolerance),
            (Self::RefinementSize, _) => Some(tool.refinement_size),
            (Self::RefinementFeather, _) => Some(tool.refinement_feather),
            _ => None,
        }
    }

    /// The edit that sets the value.
    pub(super) fn action(self, value: f32) -> MaskPropertyAction {
        match self {
            Self::BrushSize => MaskPropertyAction::SetBrushSize(value),
            Self::BrushFeather => MaskPropertyAction::SetBrushFeather(value),
            Self::ObjectBrushSize => MaskPropertyAction::SetObjectBrushSize(value),
            Self::RefinementSize => MaskPropertyAction::SetRefinementSize(value),
            Self::RefinementFeather => MaskPropertyAction::SetRefinementFeather(value),
            Self::ColorTolerance => MaskPropertyAction::SetColorTolerance(value),
        }
    }
}

/// One button of the rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RailButton {
    /// Selects a brush mode; `true` for the subject refinement brush.
    Mode(BrushMode, bool),
    /// Opens or closes the value's slider.
    Value(QuickValue),
}

impl RailButton {
    fn icon(self) -> moduwu_design::Glyph<'static> {
        match self {
            Self::Mode(BrushMode::Paint, false) => moduwu_design::Icon::Brush.into(),
            Self::Mode(BrushMode::Erase, false) => egui_phosphor::bold::ERASER.into(),
            Self::Mode(BrushMode::Paint, true) => moduwu_design::Icon::Retouch.into(),
            Self::Mode(BrushMode::Erase, true) => egui_phosphor::bold::MINUS_CIRCLE.into(),
            Self::Value(value) => value.icon().into(),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Mode(BrushMode::Paint, false) => tr("Brush"),
            Self::Mode(BrushMode::Erase, false) => tr("Eraser"),
            Self::Mode(BrushMode::Paint, true) => tr("Add subject"),
            Self::Mode(BrushMode::Erase, true) => tr("Subtract subject"),
            Self::Value(value) => tr(value.spec().label),
        }
    }

    /// The one-word label below the button on touch layouts.
    fn short_label(self) -> &'static str {
        match self {
            Self::Mode(BrushMode::Paint, true) => tr("Add"),
            Self::Mode(BrushMode::Erase, true) => tr("Subtract"),
            _ => self.label(),
        }
    }
}

/// The rail's buttons and labels: labelled on touch layouts.
#[derive(Clone, Copy)]
struct RailLayout {
    labelled: bool,
}

impl RailLayout {
    fn of(ctx: &egui::Context) -> Self {
        Self {
            labelled: moduwu_design::Metrics::of(ctx).touch_layout,
        }
    }

    /// Height of one button and its label.
    fn slot_height(self) -> f32 {
        if self.labelled {
            BUTTON + LABEL_HEIGHT
        } else {
            BUTTON
        }
    }

    /// Width of the rail's contents.
    fn content_width(self) -> f32 {
        if self.labelled {
            LABEL_WIDTH
        } else {
            BUTTON
        }
    }
}

/// The unsnapped value a slider drag has reached, so steps finer than one
/// frame's movement add up.
fn drag_value_id(slider: egui::Id) -> egui::Id {
    slider.with("unsnapped")
}

impl Sidebar {
    /// The controls the rail shows for `component`: its tool's, when the
    /// free photo area has room for them, else none. The choice is kept
    /// between frames ([`RailPlacement`]).
    pub(super) fn quick_controls_on_photo(
        ctx: &egui::Context,
        component: &MaskComponent,
        tool: &MaskPropertiesControls,
    ) -> &'static [QuickControl] {
        let controls = QuickControl::of(component, tool);
        let region = Self::photo_overlay_region(ctx);
        let fits = region
            .and_then(|region| rail_rect(region, controls, RailLayout::of(ctx)))
            .is_some();
        let id = egui::Id::new("mask-quick-controls-placement");
        let last = ctx
            .data(|data| data.get_temp::<RailPlacement>(id))
            .filter(|last| last.controls == controls);
        let now = ctx.input(|input| input.time);
        let placement = RailPlacement::next(last, controls, region, fits, now);
        if let Some(wait) = placement.wait(now) {
            // Nothing else may draw a frame once the sheet rests.
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.max(0.0)));
        }
        let shown = placement.shown;
        ctx.data_mut(|data| data.insert_temp(id, placement));
        if shown {
            controls
        } else {
            &[]
        }
    }

    /// Shows `controls` in the rail at the photo's right edge, and the open
    /// value's slider beside it, and returns the edits made, in order.
    pub(super) fn show_quick_controls(
        ctx: &egui::Context,
        controls: &[QuickControl],
        selection: (usize, usize),
        component: &MaskComponent,
        tool: &MaskPropertiesControls,
    ) -> Vec<MaskPropertyAction> {
        let mut actions = Vec::new();
        let layout = RailLayout::of(ctx);
        let Some((region, rail)) = Self::photo_overlay_region(ctx)
            .and_then(|region| rail_rect(region, controls, layout).map(|rail| (region, rail)))
        else {
            return actions;
        };
        let owner = egui::Id::new(("mask-quick-controls", selection));
        let open_value_id = owner.with("open");
        let mut open = ctx
            .data(|data| data.get_temp::<QuickValue>(open_value_id))
            .filter(|value| controls.contains(&QuickControl::Value(*value)));
        // A press anywhere but the rail or the open slider closes the slider,
        // so painting or using the sheet puts it away.
        let pressed_elsewhere = ctx.input(|input| {
            input.pointer.any_pressed()
                && input.pointer.press_origin().is_some_and(|origin| {
                    !rail.contains(origin) && !slider_rect(region, rail).contains(origin)
                })
        });
        if pressed_elsewhere {
            open = None;
        }

        egui::Area::new(egui::Id::new("mask-quick-controls"))
            .order(egui::Order::Middle)
            .fixed_pos(rail.min)
            .movable(false)
            .constrain(false)
            .show(ctx, |ui| {
                crate::app::canvas_gesture::fade_surface(ui);
                ui.allocate_exact_size(rail.size(), egui::Sense::hover());
                let radius = if layout.labelled {
                    BUTTON * 0.5 + PADDING
                } else {
                    rail.width() * 0.5
                };
                ui.painter().rect_filled(rail, radius, SURFACE);
                let mut top = rail.top() + PADDING;
                for (group, &control) in controls.iter().enumerate() {
                    if group > 0 {
                        top += GROUP_GAP - BUTTON_GAP;
                    }
                    let enabled = control.enabled(component, tool);
                    for (index, &button) in control.buttons().iter().enumerate() {
                        let slot = egui::Rect::from_min_size(
                            egui::pos2(rail.left() + PADDING, top),
                            egui::vec2(layout.content_width(), layout.slot_height()),
                        );
                        top += layout.slot_height() + BUTTON_GAP;
                        let rect = egui::Rect::from_center_size(
                            egui::pos2(slot.center().x, slot.top() + BUTTON * 0.5),
                            egui::Vec2::splat(BUTTON),
                        );
                        if layout.labelled {
                            paint_rail_label(ui, slot, button, enabled);
                        }
                        let selected = match button {
                            RailButton::Mode(mode, _) => tool.brush_mode == mode,
                            RailButton::Value(value) => open == Some(value),
                        };
                        let id = owner.with((control, index));
                        if !rail_button(ui, rect, id, button, selected, enabled).clicked() {
                            continue;
                        }
                        match button {
                            RailButton::Mode(mode, _) => {
                                if tool.brush_mode != mode {
                                    actions.push(MaskPropertyAction::SetBrushMode(mode));
                                }
                            }
                            RailButton::Value(value) => {
                                open = (open != Some(value)).then_some(value);
                            }
                        }
                    }
                }
            });

        if let Some(value) = open {
            let enabled = QuickControl::Value(value).enabled(component, tool);
            if let Some(current) = value.read(&component.geometry, tool) {
                let slider = slider_rect(region, rail);
                egui::Area::new(egui::Id::new("mask-quick-controls-slider"))
                    .order(egui::Order::Middle)
                    .fixed_pos(slider.min)
                    .movable(false)
                    .constrain(false)
                    .show(ctx, |ui| {
                        crate::app::canvas_gesture::fade_surface(ui);
                        let spec = value.spec();
                        let mut edited = current * spec.scale;
                        if vertical_slider(
                            ui,
                            slider,
                            owner.with(value),
                            &spec,
                            &mut edited,
                            enabled,
                        ) {
                            value.preview_ring(ui.ctx());
                            actions.push(value.action(edited / spec.scale));
                        }
                    });
            }
        }
        ctx.data_mut(|data| match open {
            Some(value) => {
                data.insert_temp(open_value_id, value);
            }
            None => data.remove::<QuickValue>(open_value_id),
        });
        actions
    }
}

/// A button's short label below it in `slot`, dimmed with a disabled button.
fn paint_rail_label(ui: &Ui, slot: egui::Rect, button: RailButton, enabled: bool) {
    let color = if enabled {
        MARK
    } else {
        MARK.gamma_multiply(0.35)
    };
    ui.painter().with_clip_rect(slot).text(
        egui::pos2(slot.center().x, slot.bottom() - LABEL_HEIGHT * 0.5),
        egui::Align2::CENTER_CENTER,
        button.short_label(),
        egui::FontId::proportional(10.0),
        color,
    );
}

/// The rail for `controls` at the right edge of `region`, centred in its
/// height, or `None` when it and an open slider do not fit.
/// How long the free photo area must stay as it is before the rail is
/// chosen again, in seconds of input time: longer than the sheet takes to
/// settle at a new height.
const SETTLE_SECONDS: f64 = crate::ui::develop_viewport::SETTLE_ANIMATION as f64 + 0.1;

/// Whether the rail shows, kept between frames.
///
/// The choice moves what it is made from: the sheet leaves out the controls
/// the rail shows, which changes the sheet's automatic height a frame later,
/// and the sheet animates there, moving the free photo area the choice reads.
/// Made afresh each frame, the choice and the sheet chase each other, and the
/// rail and the sheet's rows trade places. So a choice holds until the free
/// area has stayed as it is for [`SETTLE_SECONDS`]: time, not frames, as a
/// frame egui runs again does not move the animation. A rail a settled area
/// has no room for is not offered again until the area grows beyond the one
/// the sheet settles at without it, as showing the rail can make the sheet
/// taller.
#[derive(Clone, Copy)]
struct RailPlacement {
    /// The tool's controls the choice is for; other controls choose afresh.
    controls: &'static [QuickControl],
    /// The free photo area as last seen.
    region: Option<egui::Rect>,
    /// The input time the free area last moved or the choice last changed.
    since: f64,
    shown: bool,
    retreat: RailRetreat,
}

/// Where a rail with no room stands, which keeps it from returning at once.
#[derive(Clone, Copy, PartialEq)]
enum RailRetreat {
    /// The rail has not lost its room since it was last chosen.
    None,
    /// The rail lost its room; the area the sheet settles at without it is
    /// still to come.
    Pending,
    /// The rail lost its room, and without it the free area settled this
    /// tall.
    At(f32),
}

impl RailPlacement {
    /// The choice at input time `now`: the `controls` `fits` the free photo
    /// area `region` or not, after `last`, the choice so far for them.
    fn next(
        last: Option<Self>,
        controls: &'static [QuickControl],
        region: Option<egui::Rect>,
        fits: bool,
        now: f64,
    ) -> Self {
        let Some(last) = last else {
            return Self {
                controls,
                region,
                since: now,
                shown: fits,
                retreat: RailRetreat::None,
            };
        };
        if region != last.region {
            // The area is moving, such as while the sheet animates.
            return Self {
                region,
                since: now,
                ..last
            };
        }
        if !last.settled(now) {
            return last;
        }
        let height = region.map_or(0.0, |region| region.height());
        let (shown, retreat) = match (last.shown, last.retreat) {
            (true, _) if fits => (true, RailRetreat::None),
            (true, _) => (false, RailRetreat::Pending),
            (false, RailRetreat::None) => (fits, RailRetreat::None),
            (false, RailRetreat::Pending) => (false, RailRetreat::At(height)),
            // Only an area that grew for another reason brings the rail back.
            (false, RailRetreat::At(settled)) if fits && height > settled + 0.5 => {
                (true, RailRetreat::None)
            }
            (false, retreat) => (false, retreat),
        };
        // A change moves the sheet, whose new area the next choice waits for.
        let changed = shown != last.shown || retreat != last.retreat;
        Self {
            since: if changed { now } else { last.since },
            shown,
            retreat,
            ..last
        }
    }

    fn settled(&self, now: f64) -> bool {
        now - self.since >= SETTLE_SECONDS
    }

    /// How long, in seconds, until the choice can be made again; `None` once
    /// it can.
    fn wait(&self, now: f64) -> Option<f64> {
        (!self.settled(now)).then_some(SETTLE_SECONDS - (now - self.since))
    }
}

fn rail_rect(
    region: egui::Rect,
    controls: &[QuickControl],
    layout: RailLayout,
) -> Option<egui::Rect> {
    if controls.is_empty() {
        return None;
    }
    let buttons: usize = controls.iter().map(|control| control.buttons().len()).sum();
    let height = PADDING * 2.0
        + layout.slot_height() * buttons as f32
        + BUTTON_GAP * (buttons - 1) as f32
        + (GROUP_GAP - BUTTON_GAP) * (controls.len() - 1) as f32;
    let size = egui::vec2(layout.content_width() + PADDING * 2.0, height);
    let room = region.shrink(MARGIN);
    let fits = room.height() >= size.y.max(SLIDER_SIZE.y * 0.5)
        && room.width() >= size.x + SLIDER_GAP + SLIDER_SIZE.x;
    fits.then(|| {
        egui::Rect::from_min_size(
            egui::pos2(room.right() - size.x, room.center().y - size.y * 0.5),
            size,
        )
    })
}

/// The open slider beside `rail`, centred on it and kept inside `region`.
fn slider_rect(region: egui::Rect, rail: egui::Rect) -> egui::Rect {
    let room = region.shrink(MARGIN);
    let height = SLIDER_SIZE.y.min(room.height());
    let top = (rail.center().y - height * 0.5).clamp(room.top(), room.bottom() - height);
    egui::Rect::from_min_size(
        egui::pos2(rail.left() - SLIDER_GAP - SLIDER_SIZE.x, top),
        egui::vec2(SLIDER_SIZE.x, height),
    )
}

/// A round rail button at `rect`. A value whose slider is open has the
/// accent behind it; the active brush mode a light disc, the other mode a
/// dimmed mark, so the mode and the open slider read apart.
fn rail_button(
    ui: &mut Ui,
    rect: egui::Rect,
    id: egui::Id,
    button: RailButton,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let label = button.label();
    let response = ui.interact(rect, id, sense).on_hover_text(label);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, selected, label)
    });
    let painter = ui.painter();
    // On whole pixels, so the icon sits exactly in the middle of the disc.
    let disc = moduwu_design::pixel_box(
        egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(BUTTON)),
        ui.pixels_per_point(),
    );
    let is_mode = matches!(button, RailButton::Mode(..));
    let fill = match (selected, is_mode) {
        (true, false) => Some(ui.visuals().selection.bg_fill),
        (true, true) => Some(Color32::from_white_alpha(48)),
        (false, _) if response.hovered() || response.has_focus() => {
            Some(Color32::from_white_alpha(24))
        }
        (false, _) => None,
    };
    if let Some(fill) = fill {
        painter.circle_filled(disc.center(), disc.width() * 0.5, fill);
    }
    let mark = if !enabled {
        MARK.gamma_multiply(0.35)
    } else if is_mode && !selected {
        MARK.gamma_multiply(0.6)
    } else {
        MARK
    };
    let size = match button.icon() {
        moduwu_design::Glyph::Icon(_) => 18.0,
        moduwu_design::Glyph::Text(_) => 20.0,
    };
    button.icon().paint_in(painter, disc, size, mark);
    response
}

/// A vertical slider filling `rect`, its value above the track. A drag moves
/// the value by the distance dragged, so a finger need not cover the thumb;
/// a tap sets it where tapped, a double tap resets it, and the arrow keys
/// step it while focused. Returns whether `value` changed.
fn vertical_slider(
    ui: &mut Ui,
    rect: egui::Rect,
    id: egui::Id,
    spec: &ValueSpec,
    value: &mut f32,
    enabled: bool,
) -> bool {
    let sense = if enabled {
        egui::Sense::click_and_drag()
    } else {
        egui::Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    response.widget_info(|| egui::WidgetInfo::slider(enabled, f64::from(*value), tr(spec.label)));
    let (min, max) = (*spec.range.start(), *spec.range.end());
    let track = egui::Rect::from_min_max(
        egui::pos2(rect.center().x, rect.top() + READOUT + PADDING * 2.0),
        egui::pos2(rect.center().x, rect.bottom() - PADDING * 4.0),
    );
    let fraction_at = |y: f32| ((track.bottom() - y) / track.height().max(1.0)).clamp(0.0, 1.0);
    let snap = |raw: f32| {
        let step = spec.step as f32;
        (min + ((raw - min) / step).round() * step).clamp(min, max)
    };

    let before = *value;
    if moduwu_design::double_tapped(&response) {
        *value = spec.reset;
    } else if response.drag_started() {
        ui.data_mut(|data| data.insert_temp(drag_value_id(id), *value));
    } else if response.dragged() {
        let raw = ui
            .data(|data| data.get_temp::<f32>(drag_value_id(id)))
            .unwrap_or(*value)
            - response.drag_delta().y / track.height().max(1.0) * (max - min);
        let raw = raw.clamp(min, max);
        ui.data_mut(|data| data.insert_temp(drag_value_id(id), raw));
        *value = snap(raw);
    } else if response.clicked() {
        if let Some(pointer) = response.interact_pointer_pos() {
            *value = snap(egui::lerp(min..=max, fraction_at(pointer.y)));
        }
    }
    if response.drag_stopped() {
        ui.data_mut(|data| data.remove::<f32>(drag_value_id(id)));
    }
    if response.has_focus() {
        let steps = ui.input(|input| {
            i32::from(input.key_pressed(egui::Key::ArrowUp))
                - i32::from(input.key_pressed(egui::Key::ArrowDown))
        });
        if steps != 0 {
            *value = snap(*value + steps as f32 * spec.step as f32);
        }
    }

    let painter = ui.painter();
    painter.rect_filled(rect, rect.width() * 0.5, SURFACE);
    let mark = if enabled {
        MARK
    } else {
        MARK.gamma_multiply(0.35)
    };
    painter.text(
        egui::pos2(rect.center().x, rect.top() + PADDING + READOUT * 0.5),
        egui::Align2::CENTER_CENTER,
        if spec.scale == 100.0 {
            format!("{:.*}%", spec.decimals, value)
        } else {
            format!("{:.*}", spec.decimals, value)
        },
        egui::FontId::proportional(12.0),
        mark,
    );
    let fraction = (*value - min) / (max - min).max(f32::EPSILON);
    let thumb = egui::pos2(
        track.center().x,
        egui::lerp(track.bottom()..=track.top(), fraction),
    );
    painter.line_segment(
        [track.center_top(), track.center_bottom()],
        egui::Stroke::new(4.0, Color32::from_white_alpha(60)),
    );
    painter.line_segment(
        [thumb, track.center_bottom()],
        egui::Stroke::new(4.0, ui.visuals().selection.bg_fill),
    );
    painter.circle_filled(thumb, 10.0, Color32::from_black_alpha(70));
    painter.circle_filled(thumb, 9.0, mark);
    if response.has_focus() {
        painter.rect_stroke(
            rect,
            rect.width() * 0.5,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Inside,
        );
    }
    *value != before
}
