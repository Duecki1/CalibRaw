//! CalibRaw's adjustment slider: [`moduwu_design::Slider`] configured from
//! parameter specifications, with photographic track gradients.

use crate::i18n::tr;
use crate::pipeline::effect_params::FloatParamSpec;
use eframe::egui::{self, Ui};
use moduwu_design::{Slider, SliderScale};
use std::ops::RangeInclusive;

/// Colours painted along a slider track.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SliderGradient {
    HueDegrees {
        start: f32,
        end: f32,
    },
    ChannelHue {
        left: egui::Color32,
        center: egui::Color32,
        right: egui::Color32,
    },
    Temperature,
    Tint,
    /// The white-balance tint: green to magenta like [`Self::Tint`], with
    /// neutral at `neutral_fraction` of an asymmetric range.
    CameraTint {
        neutral_fraction: f32,
    },
    Saturation(egui::Color32),
    Luminance(egui::Color32),
}

/// A labelled numeric slider with an editable value field. Sliders have no
/// tooltip: a hint must not cover a control while it is dragged.
///
/// Double-clicking the label or track resets to [`Self::reset_to`] (zero by
/// default), never to the value the widget was first shown with.
#[must_use = "call `show` to render the slider"]
pub(crate) struct AdjustmentSlider<'a, Num> {
    label: &'a str,
    value: &'a mut Num,
    range: RangeInclusive<Num>,
    id_salt: Option<&'a str>,
    decimals: usize,
    step: f64,
    reset_value: Option<Num>,
    gradient: Option<SliderGradient>,
    scale: Option<SliderScale>,
    accent: Option<egui::Color32>,
    suffix: Option<&'a str>,
}

impl<'a, Num> AdjustmentSlider<'a, Num>
where
    Num: egui::emath::Numeric + Copy,
{
    pub(crate) fn new(label: &'a str, value: &'a mut Num, range: RangeInclusive<Num>) -> Self {
        Self {
            label,
            value,
            range,
            id_salt: None,
            decimals: 0,
            step: 1.0,
            reset_value: None,
            gradient: None,
            scale: None,
            accent: None,
            suffix: None,
        }
    }

    /// Keeps a parameter's widget state when its displayed name changes.
    pub(crate) fn id_salt(mut self, salt: &'a str) -> Self {
        self.id_salt = Some(salt);
        self
    }

    /// Decimal places shown and stored.
    pub(crate) fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = decimals;
        self
    }

    /// Value change per arrow-key press or dragged point in the value field.
    pub(crate) fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    /// The value a double-click restores. The slider limits it to its range,
    /// so a default outside it, such as one that stands for automatic, needs
    /// the value the slider shows for it instead.
    pub(crate) fn reset_to(mut self, reset_value: Num) -> Self {
        self.reset_value = Some(reset_value);
        self
    }

    pub(crate) fn gradient(mut self, gradient: SliderGradient) -> Self {
        self.gradient = Some(gradient);
        self
    }

    /// Where values sit along the track; linear by default.
    pub(crate) fn scale(mut self, scale: SliderScale) -> Self {
        self.scale = Some(scale);
        self
    }

    pub(crate) fn accent(mut self, accent: egui::Color32) -> Self {
        self.accent = Some(accent);
        self
    }

    /// A unit after the value where the number alone is unclear: "°", " %"
    /// or " K". The stored value does not change.
    pub(crate) fn suffix(mut self, suffix: &'a str) -> Self {
        self.suffix = Some(suffix);
        self
    }

    fn slider<'b>(&'b mut self) -> Slider<'b, Num> {
        let mut slider = Slider::new(self.label, &mut *self.value, self.range.clone());
        if let Some(id_salt) = self.id_salt {
            slider = slider.id_salt(id_salt);
        }
        slider = slider.decimals(self.decimals).step(self.step);
        if let Some(reset_value) = self.reset_value {
            slider = slider.reset_to(reset_value);
        }
        if let Some(gradient) = self.gradient {
            slider = slider.gradient(move |fraction| gradient_color_at(gradient, fraction));
        }
        if let Some(scale) = self.scale {
            slider = slider.scale(scale);
        }
        if let Some(accent) = self.accent {
            slider = slider.accent(accent);
        }
        if let Some(suffix) = self.suffix {
            slider = slider.suffix(suffix);
        }
        slider
    }

    /// Steps the focused track with ↑ and ↓ even when the keyboard focused
    /// it. Moduwu only takes those keys after a pointer click or drag; a
    /// focused CalibRaw adjustment slider takes every arrow and keeps the
    /// focus, as the other keys of the slider do.
    ///
    /// `focused_was_shown` says the focused widget was already drawn earlier
    /// this pass, so it cannot be this slider's track: another slider or an
    /// overlay can overlap this row, and must keep its keys.
    fn take_vertical_arrows(
        &mut self,
        ui: &Ui,
        top_left: egui::Pos2,
        width: f32,
        full_row: bool,
        focused_was_shown: bool,
    ) -> bool {
        if focused_was_shown || !ui.is_enabled() {
            return false;
        }
        let Some(focused) = ui.ctx().memory(|memory| memory.focused()) else {
            return false;
        };
        let Some(widget) = ui
            .ctx()
            .viewport(|viewport| viewport.this_pass.widgets.get(focused).copied())
        else {
            return false;
        };
        if widget.layer_id != ui.layer_id()
            || !self.contains_track(ui, top_left, width, full_row, widget.rect)
        {
            return false;
        }
        let steps = ui.input_mut(|input| {
            let up = input.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) as i64;
            let down =
                input.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) as i64;
            up - down
        });
        if steps == 0 {
            return false;
        }
        ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        let start = self.range.start().to_f64();
        let end = self.range.end().to_f64();
        let (min, max) = (start.min(end), start.max(end));
        let raw = (self.value.to_f64() + steps as f64 * self.step).clamp(min, max);
        let scale = 10_f64.powi(self.decimals.min(12) as i32);
        let next = Num::from_f64((raw * scale).round() / scale);
        if next == *self.value {
            false
        } else {
            *self.value = next;
            true
        }
    }

    /// Whether the focused widget was already drawn this pass, before this
    /// slider renders. The focus is then some other control, even if its last
    /// rect lies inside this slider's row.
    fn focused_was_shown(ui: &Ui) -> bool {
        ui.ctx()
            .memory(|memory| memory.focused())
            .is_some_and(|id| {
                ui.ctx()
                    .viewport(|viewport| viewport.this_pass.widgets.contains(id))
            })
    }

    /// Whether `rect` is the track of this slider, at `top_left` with
    /// `width`, in the full row or only a track. The value field shares a
    /// full row but is not the track.
    fn contains_track(
        &self,
        ui: &Ui,
        top_left: egui::Pos2,
        width: f32,
        full_row: bool,
        rect: egui::Rect,
    ) -> bool {
        let metrics = moduwu_design::Metrics::of(ui.ctx());
        let compact = metrics.phone_layout || metrics.density.is_compact();
        let sizes = moduwu_design::SliderMetrics::of(ui.ctx());
        let right = top_left.x + width;
        if !full_row {
            let height = if compact {
                sizes.one_line_height
            } else {
                sizes.track_row_height
            };
            return rect.center().y >= top_left.y - 0.5
                && rect.center().y <= top_left.y + height + 0.5
                && rect.left() >= top_left.x - 0.5
                && rect.right() <= right + 0.5;
        }
        if compact {
            let row_bottom = top_left.y + sizes.one_line_height;
            rect.center().y >= top_left.y - 0.5
                && rect.center().y <= row_bottom + 0.5
                && rect.center().x >= top_left.x - 0.5
                && rect.right() <= right - sizes.value_field_width + 0.5
        } else {
            let track_top = top_left.y + sizes.header_height + sizes.control_gap;
            let track_bottom = track_top + sizes.track_row_height;
            rect.center().y >= track_top - 0.5
                && rect.center().y <= track_bottom + 0.5
                && rect.left() >= top_left.x - 0.5
                && rect.right() <= right + 0.5
        }
    }

    /// Renders the full labelled row and returns whether the value changed.
    pub(crate) fn show(mut self, ui: &mut Ui) -> bool {
        let top_left = ui.next_widget_position();
        let width = ui.available_width().max(1.0);
        let focused_was_shown = Self::focused_was_shown(ui);
        let changed = self.slider().show(ui);
        let arrow_changed = self.take_vertical_arrows(ui, top_left, width, true, focused_was_shown);
        if arrow_changed {
            // The track has already painted this pass's value; show the new
            // one next pass.
            ui.ctx().request_repaint();
        }
        crate::ui::sheet_reveal::slider_shown(ui, ui.min_rect().bottom());
        arrow_changed || changed
    }

    /// Renders only the track at `width`.
    pub(crate) fn show_inline(mut self, ui: &mut Ui, width: f32) -> moduwu_design::SliderResponse {
        let top_left = ui.next_widget_position();
        let focused_was_shown = Self::focused_was_shown(ui);
        let mut response = self.slider().show_track(ui, width);
        let arrow_changed =
            self.take_vertical_arrows(ui, top_left, width, false, focused_was_shown);
        if arrow_changed {
            ui.ctx().request_repaint();
        }
        response.changed |= arrow_changed;
        response
    }
}

impl<'a> AdjustmentSlider<'a, f32> {
    /// A resettable slider configured from a shared parameter specification.
    pub(crate) fn from_spec(value: &'a mut f32, spec: FloatParamSpec) -> Self {
        Self::new(tr(spec.label), value, spec.range())
            .id_salt(spec.label)
            .decimals(spec.decimals)
            .step(spec.step)
            .reset_to(spec.default)
    }
}

/// A slider for an amount stored as a fraction, such as an opacity or a
/// feather, shown in whole percent with a " %" suffix, as every such amount
/// is. `range` and `reset` are fractions; the stored value keeps its
/// hundredths. Returns whether the value changed.
pub(crate) fn fraction_percent_slider(
    ui: &mut Ui,
    label: &str,
    id_salt: &str,
    fraction: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    reset: f32,
) -> bool {
    let mut percent = *fraction * 100.0;
    let changed = AdjustmentSlider::new(
        label,
        &mut percent,
        *range.start() * 100.0..=*range.end() * 100.0,
    )
    .id_salt(id_salt)
    .decimals(0)
    .step(1.0)
    .reset_to(reset * 100.0)
    .suffix(" %")
    .show(ui);
    if changed {
        *fraction = percent / 100.0;
    }
    changed
}

pub(crate) fn hue_adjustment_slider(ui: &mut Ui, value: &mut f32) -> bool {
    let spec = crate::pipeline::effect_params::adjustment::HUE;
    AdjustmentSlider::from_spec(value, spec)
        .gradient(SliderGradient::HueDegrees {
            start: spec.min,
            end: spec.max,
        })
        .show(ui)
}

pub(crate) fn float_param_slider(ui: &mut Ui, value: &mut f32, spec: FloatParamSpec) -> bool {
    AdjustmentSlider::from_spec(value, spec).show(ui)
}

/// A direction parameter in degrees (0° right, clockwise positive, as the
/// effect shaders use): a slider like the effect's others, its value in
/// degrees.
pub(crate) fn float_param_angle(ui: &mut Ui, value: &mut f32, spec: FloatParamSpec) -> bool {
    AdjustmentSlider::from_spec(value, spec)
        .suffix("°")
        .show(ui)
}

pub(crate) fn gradient_float_param_slider(
    ui: &mut Ui,
    value: &mut f32,
    spec: FloatParamSpec,
    gradient: SliderGradient,
) -> bool {
    AdjustmentSlider::from_spec(value, spec)
        .gradient(gradient)
        .show(ui)
}

fn gradient_color_at(gradient: SliderGradient, fraction: f32) -> egui::Color32 {
    let t = fraction.clamp(0.0, 1.0);
    match gradient {
        SliderGradient::HueDegrees { start, end } => {
            hsv_color(egui::lerp(start..=end, t), 0.90, 0.92)
        }
        SliderGradient::ChannelHue {
            left,
            center,
            right,
        } => {
            if t <= 0.5 {
                lerp_hue_color(left, center, t * 2.0)
            } else {
                lerp_hue_color(center, right, (t - 0.5) * 2.0)
            }
        }
        SliderGradient::Temperature => {
            if t <= 0.5 {
                lerp_color(
                    crate::ui::theme::TEMPERATURE_COOL,
                    crate::ui::theme::TEMPERATURE_NEUTRAL,
                    t * 2.0,
                )
            } else {
                lerp_color(
                    crate::ui::theme::TEMPERATURE_NEUTRAL,
                    crate::ui::theme::TEMPERATURE_WARM,
                    (t - 0.5) * 2.0,
                )
            }
        }
        SliderGradient::Tint => {
            if t <= 0.5 {
                lerp_color(
                    crate::ui::theme::TINT_GREEN,
                    crate::ui::theme::TINT_NEUTRAL,
                    t * 2.0,
                )
            } else {
                lerp_color(
                    crate::ui::theme::TINT_NEUTRAL,
                    crate::ui::theme::TINT_MAGENTA,
                    (t - 0.5) * 2.0,
                )
            }
        }
        SliderGradient::CameraTint { neutral_fraction } => {
            let neutral = neutral_fraction.clamp(0.0, 1.0);
            if t <= neutral {
                let u = if neutral <= f32::EPSILON {
                    1.0
                } else {
                    t / neutral
                };
                lerp_color(
                    crate::ui::theme::TINT_GREEN,
                    crate::ui::theme::TINT_NEUTRAL,
                    u,
                )
            } else {
                let span = 1.0 - neutral;
                let u = if span <= f32::EPSILON {
                    1.0
                } else {
                    (t - neutral) / span
                };
                lerp_color(
                    crate::ui::theme::TINT_NEUTRAL,
                    crate::ui::theme::TINT_MAGENTA,
                    u,
                )
            }
        }
        SliderGradient::Saturation(color) => {
            let (hue, saturation, value) = rgb_to_hsv(color);
            let target_saturation = if t <= 0.5 {
                egui::lerp(0.02..=saturation.max(0.35), t * 2.0)
            } else {
                egui::lerp(saturation.max(0.35)..=1.0, (t - 0.5) * 2.0)
            };
            hsv_color(hue, target_saturation, value.max(0.78))
        }
        SliderGradient::Luminance(color) => {
            if t <= 0.5 {
                lerp_color(crate::ui::theme::LUMINANCE_BLACK, color, t * 2.0)
            } else {
                lerp_color(color, crate::ui::theme::LUMINANCE_WHITE, (t - 0.5) * 2.0)
            }
        }
    }
}

fn lerp_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    egui::Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn hsv_color(hue_degrees: f32, saturation: f32, value: f32) -> egui::Color32 {
    let hue = hue_degrees.rem_euclid(360.0) / 60.0;
    let sector = hue.floor() as u32;
    let blend = hue - sector as f32;
    let saturation = saturation.clamp(0.0, 1.0);
    let value = value.clamp(0.0, 1.0);
    let low = value * (1.0 - saturation);
    let rise = low + (value - low) * blend;
    let fall = value - (value - low) * blend;
    let (red, green, blue) = match sector % 6 {
        0 => (value, rise, low),
        1 => (fall, value, low),
        2 => (low, value, rise),
        3 => (low, fall, value),
        4 => (rise, low, value),
        _ => (value, low, fall),
    };
    egui::Color32::from_rgb(
        (red * 255.0).round() as u8,
        (green * 255.0).round() as u8,
        (blue * 255.0).round() as u8,
    )
}

fn lerp_hue_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let (hue_a, saturation_a, value_a) = rgb_to_hsv(a);
    let (hue_b, saturation_b, value_b) = rgb_to_hsv(b);
    let delta = (hue_b - hue_a + 180.0).rem_euclid(360.0) - 180.0;
    hsv_color(
        hue_a + delta * t.clamp(0.0, 1.0),
        egui::lerp(saturation_a..=saturation_b, t.clamp(0.0, 1.0)),
        egui::lerp(value_a..=value_b, t.clamp(0.0, 1.0)),
    )
}

fn rgb_to_hsv(color: egui::Color32) -> (f32, f32, f32) {
    let red = color.r() as f32 / 255.0;
    let green = color.g() as f32 / 255.0;
    let blue = color.b() as f32 / 255.0;
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let delta = max - min;
    let hue = if delta <= f32::EPSILON {
        0.0
    } else if max == red {
        60.0 * ((green - blue) / delta).rem_euclid(6.0)
    } else if max == green {
        60.0 * ((blue - red) / delta + 2.0)
    } else {
        60.0 * ((red - green) / delta + 4.0)
    };
    let saturation = if max <= f32::EPSILON {
        0.0
    } else {
        delta / max
    };
    (hue, saturation, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::keyboard_focus::{self, FocusRegion};
    use eframe::egui::{pos2, vec2, Event, Key, Modifiers, RawInput, Rect};

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn focused_adjustment_slider_steps_with_all_arrows_and_keeps_focus() {
        let ctx = egui::Context::default();
        let mut value = 0.0_f32;
        let mut time = 0.0;
        let mut frame = |events: Vec<Event>| {
            time += 0.05;
            ctx.run_ui(
                RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 400.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    keyboard_focus::begin_frame(ui.ctx());
                    let above = ui.interact(
                        Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 30.0)),
                        egui::Id::new("above-slider-test"),
                        egui::Sense::click(),
                    );
                    above.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Above")
                    });
                    keyboard_focus::region(
                        ui.ctx(),
                        FocusRegion::Panel,
                        Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 400.0)),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(Rect::from_min_size(pos2(0.0, 80.0), vec2(300.0, 160.0))),
                        |ui| {
                            AdjustmentSlider::new("Exposure", &mut value, -5.0..=5.0)
                                .step(0.05)
                                .decimals(2)
                                .show(ui);
                        },
                    );
                    let below = ui.interact(
                        Rect::from_min_size(pos2(0.0, 280.0), vec2(320.0, 30.0)),
                        egui::Id::new("below-slider-test"),
                        egui::Sense::click(),
                    );
                    below.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Below")
                    });
                    keyboard_focus::end_frame(ui.ctx());
                },
            )
            .drop_without_applying_deltas();
            (ctx.memory(|memory| memory.focused()), value)
        };

        frame(vec![]);
        // Keyboard navigation: the first ↓ focuses the button above the
        // slider, and the second moves the focus down onto the slider track.
        for _ in 0..2 {
            frame(vec![key(Key::ArrowDown, true)]);
            frame(vec![key(Key::ArrowDown, false)]);
        }
        let (focus, current) = frame(vec![]);
        let track = focus.expect("the slider track has the focus");
        assert!((current - 0.0).abs() < 0.001);

        let cases = [
            (Key::ArrowUp, 0.05_f32, 3),
            (Key::ArrowDown, -0.05, 2),
            (Key::ArrowRight, 0.05, 3),
            (Key::ArrowLeft, -0.05, 2),
        ];
        let mut expected = 0.0_f32;
        for (arrow, delta, repeat) in cases {
            for _ in 0..repeat {
                expected = ((expected + delta) * 100.0).round() / 100.0;
                let (focus, current) = frame(vec![key(arrow, true)]);
                assert_eq!(focus, Some(track), "{arrow:?} press keeps the slider focus");
                assert!(
                    (current - expected).abs() < 0.001,
                    "{arrow:?} press changed value to {current}, expected {expected}"
                );
                let (focus, current) = frame(vec![key(arrow, false)]);
                assert_eq!(
                    focus,
                    Some(track),
                    "{arrow:?} release keeps the slider focus"
                );
                assert!(
                    (current - expected).abs() < 0.001,
                    "{arrow:?} release changed value to {current}, expected {expected}"
                );
            }
        }
    }
}
