//! Brush settings changed from the keyboard and by a drag on the photo, the
//! way Photoshop, Lightroom and Capture One change them: the size keys (`[`
//! and `]` by default) step the size, the feather keys (Shift with them) the
//! feather, and a digit sets the opacity or flow (1 is 10 %, 0 is 100 %, and
//! two digits typed in quick succession an exact value). The right button
//! held and dragged on the photo, or the left with Ctrl+Alt (Control+Option
//! on macOS), sets the size sideways and the feather up and down.
//!
//! All of it works only while a brush is in use ([`CalibRawApp::active_brush`])
//! and the keys then take the place of the rating keys. A change goes where
//! its slider puts it, so the panels show it too, and the photo shows the
//! brush with the new value for a moment ([`BrushHud`]).

use super::mask_properties::apply_component_action;
use super::{
    AppTab, AreaTool, CalibRawApp, KeyFocus, MaskPropertyAction, ShortcutAction, SidebarTab,
};
use crate::i18n::tr;
use crate::pipeline::{MaskComponent, MaskGeometry, MaskKind};
use eframe::egui;
use std::ops::RangeInclusive;
use std::time::Duration;

/// How long the photo shows a changed setting before it fades, and how long
/// the fade takes, in seconds. Key presses within the first also make one
/// undo step.
const SHOWN_FOR: f64 = 0.8;
const FADE_FOR: f64 = 0.15;
/// Seconds within which a second digit makes a two-digit value.
const DIGIT_PAIR_WINDOW: f64 = 0.6;
/// A size key multiplies or divides the size by this, so a press changes a
/// small brush as noticeably as a large one: the whole range, a hundredfold,
/// takes about 33 presses.
const SIZE_STEP: f32 = 1.15;
/// A feather key changes the feather by this many percent.
const FEATHER_STEP: f32 = 10.0;
/// Points the pointer moves up or down to change the feather by 100 %.
pub(crate) const FEATHER_DRAG_POINTS: f32 = 200.0;

/// The range of the Size sliders, in percent of the shorter source edge.
pub(crate) const SIZE_PERCENT: RangeInclusive<f32> = 0.25..=25.0;
/// The range of the Feather sliders, in percent.
pub(crate) const FEATHER_PERCENT: RangeInclusive<f32> = 0.0..=100.0;
/// The range of Retouch's Opacity slider, in percent. Refine's Flow slider
/// has the same range; a mask brush's Stroke opacity reaches 0 %.
pub(crate) const OPACITY_PERCENT: RangeInclusive<f32> = 1.0..=100.0;

/// A brush the user is painting with, whose settings the keys and the drag
/// change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActiveBrush {
    /// The selected Brush sub-mask: Size, Feather and Stroke opacity.
    Mask {
        mask_index: usize,
        component_index: usize,
    },
    /// The selected Object sub-mask's selection brush: Size.
    Object {
        mask_index: usize,
        component_index: usize,
    },
    /// Refine's brush (Size, Feather and Flow), or its object prompt (Size)
    /// when `brush` is false.
    Refine { brush: bool },
    /// Remove's brush or object prompt: Size.
    Remove,
    /// Clone or Heal: Size, Feather and Opacity.
    Retouch,
}

/// A setting of a brush.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrushSetting {
    Size,
    Feather,
    /// Opacity, or Flow for Refine's brush.
    Strength,
}

impl ActiveBrush {
    pub(crate) fn has(self, setting: BrushSetting) -> bool {
        match setting {
            BrushSetting::Size => true,
            BrushSetting::Feather | BrushSetting::Strength => matches!(
                self,
                Self::Mask { .. } | Self::Refine { brush: true } | Self::Retouch
            ),
        }
    }

    /// The setting's name, as its slider shows it.
    fn label(self, setting: BrushSetting) -> &'static str {
        match (self, setting) {
            (_, BrushSetting::Size) => tr("Size"),
            (_, BrushSetting::Feather) => tr("Feather"),
            (Self::Mask { .. }, BrushSetting::Strength) => tr("Stroke opacity"),
            (Self::Refine { .. }, BrushSetting::Strength) => tr("Flow / opacity"),
            (_, BrushSetting::Strength) => tr("Opacity"),
        }
    }

    /// The setting's slider range, in percent.
    fn percent_range(self, setting: BrushSetting) -> RangeInclusive<f32> {
        match (self, setting) {
            (_, BrushSetting::Size) => SIZE_PERCENT,
            (_, BrushSetting::Feather) => FEATHER_PERCENT,
            (Self::Mask { .. }, BrushSetting::Strength) => 0.0..=100.0,
            (_, BrushSetting::Strength) => OPACITY_PERCENT,
        }
    }

    /// The decimals the setting's slider shows.
    fn decimals(self, setting: BrushSetting) -> usize {
        match (self, setting) {
            (Self::Remove | Self::Retouch, BrushSetting::Size) => 1,
            (_, BrushSetting::Size) => 2,
            _ => 0,
        }
    }
}

/// The finest step a key or the drag sets a setting in, in percent: sizes
/// keep two decimals and the other settings whole percent.
fn resolution(setting: BrushSetting) -> f32 {
    match setting {
        BrushSetting::Size => 0.01,
        BrushSetting::Feather | BrushSetting::Strength => 1.0,
    }
}

fn round_to(value: f32, step: f32) -> f32 {
    (value / step).round() * step
}

/// A drag that sets the brush's size or feather, held by the button that
/// pressed it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BrushDrag {
    /// Where the press began, in points; the ring stays there.
    pub(crate) anchor: egui::Pos2,
    pub(crate) button: egui::PointerButton,
    /// The size and feather when the press began, in percent; no feather
    /// for a brush without one.
    pub(crate) size: f32,
    pub(crate) feather: Option<f32>,
    /// The ring's radius when the press began, in points. Moving the pointer
    /// sideways by some points widens the ring by as many.
    pub(crate) radius: f32,
    /// What the drag sets, once it has moved far enough to tell.
    pub(crate) axis: Option<BrushSetting>,
}

pub(crate) enum BrushDragAction {
    Begin(BrushDrag),
    /// The drag sets this setting until it ends.
    Lock(BrushSetting),
    /// Set a setting, in percent.
    Set(BrushSetting, f32),
    End,
}

/// What the keys and the drag left behind between frames.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BrushAdjustState {
    /// The setting a key or the drag changed last, and when, in egui's input
    /// time (seconds).
    shown: Option<(BrushSetting, f64)>,
    /// A digit typed for the opacity, which a second one can complete, and
    /// when it was typed.
    digit: Option<(u8, f64)>,
    pub(crate) drag: Option<BrushDrag>,
}

impl BrushAdjustState {
    /// Whether key presses are still coming, or the drag holds, so the edit
    /// history waits to make them one step.
    pub(crate) fn holds_history(&self, now: f64) -> bool {
        self.drag.is_some() || self.shown.is_some_and(|(_, at)| now - at < SHOWN_FOR)
    }
}

/// How the photo shows a setting being changed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BrushHud {
    /// The setting the readout beside the ring shows.
    pub(crate) setting: BrushSetting,
    /// 1 while it shows, falling to 0 as it fades.
    pub(crate) opacity: f32,
    /// Where a drag holds the ring, in points.
    pub(crate) anchor: Option<egui::Pos2>,
}

impl CalibRawApp {
    /// The brush being painted with, if any: a Brush or Object sub-mask,
    /// Refine's brush or object prompt, Remove's brush or object prompt, or
    /// Clone and Heal, in the Develop view with its tool on the photo.
    pub(crate) fn active_brush(&self) -> Option<ActiveBrush> {
        if self.ui.active_tab != AppTab::Develop
            || self.develop.loaded_raw.is_none()
            || self.full_screen()
            || self.preview.original_visible()
        {
            return None;
        }
        match self.ui.sidebar_tab {
            SidebarTab::Masks => self.active_mask_brush(),
            SidebarTab::Inpainting if self.inpaint_processing() || self.inpaint.picking_strokes => {
                None
            }
            SidebarTab::Inpainting if self.inpaint.tool.retouch().is_some() => {
                Some(ActiveBrush::Retouch)
            }
            SidebarTab::Inpainting => self
                .inpaint
                .area_tool
                .paints()
                .then_some(ActiveBrush::Remove),
            _ => None,
        }
    }

    /// The brush of the selected sub-mask, while its tool is on the photo.
    fn active_mask_brush(&self) -> Option<ActiveBrush> {
        if self.develop_ui.mask_point_color.picker_active {
            return None;
        }
        let stack = &self.masks.stack;
        let mask_index = stack.selected_mask?;
        let component_index = stack.selected_component?;
        let component = stack.selected_component()?;
        if !component.enabled || !component.kind.is_available() {
            return None;
        }
        let refining = self.masks.subject_refinement_active
            && matches!(component.kind, MaskKind::Subject | MaskKind::Background);
        if refining {
            if !stack.subject_refinement.enabled {
                return None;
            }
            return match self.masks.refine_tool {
                AreaTool::Brush => Some(ActiveBrush::Refine { brush: true }),
                AreaTool::Object => Some(ActiveBrush::Refine { brush: false }),
                _ => None,
            };
        }
        match component.geometry {
            MaskGeometry::Brush { .. } => Some(ActiveBrush::Mask {
                mask_index,
                component_index,
            }),
            MaskGeometry::Object { .. } => Some(ActiveBrush::Object {
                mask_index,
                component_index,
            }),
            _ => None,
        }
    }

    fn mask_component(&self, mask_index: usize, component_index: usize) -> Option<&MaskComponent> {
        self.masks
            .stack
            .masks
            .get(mask_index)?
            .components
            .get(component_index)
    }

    /// A setting of `brush`, in percent as its slider shows it.
    pub(crate) fn brush_percent(&self, brush: ActiveBrush, setting: BrushSetting) -> Option<f32> {
        if !brush.has(setting) {
            return None;
        }
        let refinement = &self.masks.stack.subject_refinement;
        let fraction = match brush {
            ActiveBrush::Mask {
                mask_index,
                component_index,
            } => match self.mask_component(mask_index, component_index)?.geometry {
                MaskGeometry::Brush {
                    size,
                    feather,
                    opacity_enabled,
                    opacity,
                    ..
                } => match setting {
                    BrushSetting::Size => size,
                    BrushSetting::Feather => feather,
                    // Strokes are opaque while Stroke opacity is off.
                    BrushSetting::Strength if opacity_enabled => opacity,
                    BrushSetting::Strength => 1.0,
                },
                _ => return None,
            },
            ActiveBrush::Object {
                mask_index,
                component_index,
            } => match self.mask_component(mask_index, component_index)?.geometry {
                MaskGeometry::Object { brush_size, .. } => brush_size,
                _ => return None,
            },
            ActiveBrush::Refine { .. } => match setting {
                BrushSetting::Size => refinement.size,
                BrushSetting::Feather => refinement.feather,
                BrushSetting::Strength => refinement.flow,
            },
            ActiveBrush::Remove | ActiveBrush::Retouch => match setting {
                BrushSetting::Size => self.inpaint.brush_size,
                BrushSetting::Feather => 1.0 - self.inpaint.brush_hardness,
                BrushSetting::Strength => self.inpaint.brush_opacity,
            },
        };
        Some(fraction * 100.0)
    }

    /// Sets a setting of `brush` to `percent`, kept within its slider's
    /// range, and shows it on the photo. Mask settings make an undo step as
    /// their sliders do; they apply to strokes painted afterwards, so the
    /// mask's coverage stays as it is.
    fn set_brush_percent(&mut self, brush: ActiveBrush, setting: BrushSetting, percent: f32) {
        if !brush.has(setting) {
            return;
        }
        let range = brush.percent_range(setting);
        let percent = round_to(percent, resolution(setting)).clamp(*range.start(), *range.end());
        self.preview.brush_adjust.shown = Some((setting, self.egui_ctx.input(|i| i.time)));
        if self.brush_percent(brush, setting) == Some(percent) {
            return;
        }
        let fraction = percent / 100.0;
        match brush {
            ActiveBrush::Mask {
                mask_index,
                component_index,
            }
            | ActiveBrush::Object {
                mask_index,
                component_index,
            } => {
                let Some(component) = self
                    .masks
                    .stack
                    .masks
                    .get_mut(mask_index)
                    .and_then(|mask| mask.components.get_mut(component_index))
                else {
                    return;
                };
                let action = match (brush, setting) {
                    (ActiveBrush::Object { .. }, _) => {
                        MaskPropertyAction::SetObjectBrushSize(fraction)
                    }
                    (_, BrushSetting::Size) => MaskPropertyAction::SetBrushSize(fraction),
                    (_, BrushSetting::Feather) => MaskPropertyAction::SetBrushFeather(fraction),
                    (_, BrushSetting::Strength) => {
                        // A set opacity applies only while Stroke opacity is on.
                        if matches!(
                            component.geometry,
                            MaskGeometry::Brush {
                                opacity_enabled: false,
                                ..
                            }
                        ) {
                            apply_component_action(
                                component,
                                MaskPropertyAction::ToggleBrushOpacity,
                            );
                        }
                        MaskPropertyAction::SetBrushStrokeOpacity(fraction)
                    }
                };
                apply_component_action(component, action);
                self.note_mask_edit_changed();
            }
            ActiveBrush::Refine { .. } => {
                let refinement = &mut self.masks.stack.subject_refinement;
                match setting {
                    BrushSetting::Size => refinement.size = fraction,
                    BrushSetting::Feather => refinement.feather = fraction,
                    BrushSetting::Strength => refinement.flow = fraction,
                }
                self.note_mask_edit_changed();
            }
            ActiveBrush::Remove | ActiveBrush::Retouch => match setting {
                BrushSetting::Size => self.inpaint.brush_size = fraction,
                BrushSetting::Feather => self.inpaint.brush_hardness = 1.0 - fraction,
                BrushSetting::Strength => self.inpaint.brush_opacity = fraction,
            },
        }
    }

    /// Steps a setting of `brush` up or down by one key press.
    fn step_brush(&mut self, brush: ActiveBrush, setting: BrushSetting, up: bool) {
        let Some(current) = self.brush_percent(brush, setting) else {
            return;
        };
        let target = match (setting, up) {
            (BrushSetting::Size, true) => current * SIZE_STEP,
            (BrushSetting::Size, false) => current / SIZE_STEP,
            (_, true) => current + FEATHER_STEP,
            (_, false) => current - FEATHER_STEP,
        };
        // A step that rounds back to the value it started from moves by the
        // finest step instead.
        let unit = resolution(setting);
        let rounded = round_to(target, unit);
        let target = if rounded == round_to(current, unit) {
            rounded + if up { unit } else { -unit }
        } else {
            rounded
        };
        self.set_brush_percent(brush, setting, target);
    }

    /// Takes the brush keys and digits pressed this frame while a brush is
    /// in use, before the rating keys see them. A key of a setting the brush
    /// lacks does nothing, so a feather key never rates the photo and opens
    /// the next one.
    pub(crate) fn handle_brush_keys(&mut self, ctx: &egui::Context, focus: KeyFocus) {
        let Some(brush) = self.active_brush() else {
            self.preview.brush_adjust.digit = None;
            return;
        };
        let shortcuts = &self.preferences.shortcuts;
        let (pressed, digit, now) = ctx.input_mut(|input| {
            (
                shortcuts.take(input, &ShortcutAction::BRUSH, focus),
                take_digit(input),
                input.time,
            )
        });
        match pressed {
            Some(ShortcutAction::BrushSmaller) => self.step_brush(brush, BrushSetting::Size, false),
            Some(ShortcutAction::BrushLarger) => self.step_brush(brush, BrushSetting::Size, true),
            Some(ShortcutAction::BrushLessFeather) => {
                self.step_brush(brush, BrushSetting::Feather, false);
            }
            Some(ShortcutAction::BrushMoreFeather) => {
                self.step_brush(brush, BrushSetting::Feather, true);
            }
            _ => {}
        }
        let Some(digit) = digit else {
            return;
        };
        let state = &mut self.preview.brush_adjust;
        let percent = match state.digit.take() {
            Some((first, at)) if now - at <= DIGIT_PAIR_WINDOW => f32::from(first * 10 + digit),
            _ => {
                state.digit = Some((digit, now));
                if digit == 0 {
                    100.0
                } else {
                    f32::from(digit) * 10.0
                }
            }
        };
        self.set_brush_percent(brush, BrushSetting::Strength, percent);
    }

    /// Runs once a frame, after the keys and before the views: a press
    /// ends a run of key presses, which becomes its own undo step before a
    /// stroke can join it, and the photo keeps showing a changed setting
    /// until it has faded.
    pub(crate) fn settle_brush_adjust(&mut self, ctx: &egui::Context) {
        let (now, pressed) = ctx.input(|input| (input.time, input.pointer.any_pressed()));
        let state = &mut self.preview.brush_adjust;
        if pressed && state.drag.is_none() && state.shown.is_some() {
            state.shown = None;
            state.digit = None;
            self.commit_edit_history_now();
            return;
        }
        let Some((_, at)) = state.shown.filter(|_| state.drag.is_none()) else {
            return;
        };
        let age = now - at;
        if age < SHOWN_FOR {
            ctx.request_repaint_after(Duration::from_secs_f64(SHOWN_FOR - age));
        } else if age < SHOWN_FOR + FADE_FOR {
            ctx.request_repaint();
        } else {
            // The run of presses has ended; the edit history records it.
            state.shown = None;
        }
    }

    /// How the photo shows a setting being changed now, if one is.
    pub(crate) fn brush_hud(&self, now: f64) -> Option<BrushHud> {
        let state = &self.preview.brush_adjust;
        if let Some(drag) = state.drag {
            return Some(BrushHud {
                setting: drag.axis.unwrap_or(BrushSetting::Size),
                opacity: 1.0,
                anchor: Some(drag.anchor),
            });
        }
        let (setting, at) = state.shown?;
        let fade = ((now - at - SHOWN_FOR) / FADE_FOR).clamp(0.0, 1.0) as f32;
        (fade < 1.0).then_some(BrushHud {
            setting,
            opacity: 1.0 - fade,
            anchor: None,
        })
    }

    /// The readout of a setting of the brush in use: its name and value as
    /// its slider shows them.
    pub(crate) fn brush_readout(&self, setting: BrushSetting) -> Option<String> {
        let brush = self.active_brush()?;
        let percent = self.brush_percent(brush, setting)?;
        Some(format!(
            "{} {:.*} %",
            brush.label(setting),
            brush.decimals(setting),
            percent
        ))
    }

    pub(crate) fn apply_brush_drag_actions(&mut self, actions: Vec<BrushDragAction>) {
        for action in actions {
            match action {
                BrushDragAction::Begin(drag) => {
                    self.preview.brush_adjust.drag = Some(drag);
                }
                BrushDragAction::Lock(axis) => {
                    if let Some(drag) = self.preview.brush_adjust.drag.as_mut() {
                        drag.axis = Some(axis);
                    }
                }
                BrushDragAction::Set(setting, percent) => {
                    if let Some(brush) = self.active_brush() {
                        self.set_brush_percent(brush, setting, percent);
                    }
                }
                BrushDragAction::End => {
                    let state = &mut self.preview.brush_adjust;
                    if let Some(drag) = state.drag.take() {
                        // The changed setting stays shown for a moment.
                        let now = self.egui_ctx.input(|i| i.time);
                        state.shown = Some((drag.axis.unwrap_or(BrushSetting::Size), now));
                    }
                }
            }
        }
    }
}

/// Takes this frame's digit presses: the first's digit is returned, and
/// repeats of a held digit are dropped. A digit is matched where it sits, so
/// the digit row works on layouts that need Shift for digits; a digit with
/// Shift, Ctrl, Cmd or Alt is left for the rating keys and other shortcuts.
fn take_digit(input: &mut egui::InputState) -> Option<u8> {
    let digit_of = |event: &egui::Event| match event {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat,
            modifiers,
        } if !modifiers.shift && !modifiers.ctrl && !modifiers.command && !modifiers.alt => {
            digit_key(*key)
                .or_else(|| physical_key.and_then(digit_key))
                .map(|digit| (digit, *repeat))
        }
        _ => None,
    };
    let first = input
        .events
        .iter()
        .filter_map(digit_of)
        .find(|(_, repeat)| !repeat)
        .map(|(digit, _)| digit);
    input.events.retain(|event| digit_of(event).is_none());
    first
}

fn digit_key(key: egui::Key) -> Option<u8> {
    use egui::Key;
    Some(match key {
        Key::Num0 => 0,
        Key::Num1 => 1,
        Key::Num2 => 2,
        Key::Num3 => 3,
        Key::Num4 => 4,
        Key::Num5 => 5,
        Key::Num6 => 6,
        Key::Num7 => 7,
        Key::Num8 => 8,
        Key::Num9 => 9,
        _ => return None,
    })
}
