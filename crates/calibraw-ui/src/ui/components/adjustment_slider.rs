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
    slider: Slider<'a, Num>,
}

impl<'a, Num> AdjustmentSlider<'a, Num>
where
    Num: egui::emath::Numeric + Copy,
{
    pub(crate) fn new(label: &'a str, value: &'a mut Num, range: RangeInclusive<Num>) -> Self {
        Self {
            slider: Slider::new(label, value, range),
        }
    }

    /// Keeps a parameter's widget state when its displayed name changes.
    pub(crate) fn id_salt(self, salt: &'a str) -> Self {
        Self {
            slider: self.slider.id_salt(salt),
        }
    }

    /// Decimal places shown and stored.
    pub(crate) fn decimals(self, decimals: usize) -> Self {
        Self {
            slider: self.slider.decimals(decimals),
        }
    }

    /// Value change per arrow-key press or dragged point in the value field.
    pub(crate) fn step(self, step: f64) -> Self {
        Self {
            slider: self.slider.step(step),
        }
    }

    /// The value a double-click restores. The slider limits it to its range,
    /// so a default outside it, such as one that stands for automatic, needs
    /// the value the slider shows for it instead.
    pub(crate) fn reset_to(self, reset_value: Num) -> Self {
        Self {
            slider: self.slider.reset_to(reset_value),
        }
    }

    pub(crate) fn gradient(self, gradient: SliderGradient) -> Self {
        Self {
            slider: self
                .slider
                .gradient(move |fraction| gradient_color_at(gradient, fraction)),
        }
    }

    /// Where values sit along the track; linear by default.
    pub(crate) fn scale(self, scale: SliderScale) -> Self {
        Self {
            slider: self.slider.scale(scale),
        }
    }

    pub(crate) fn accent(self, accent: egui::Color32) -> Self {
        Self {
            slider: self.slider.accent(accent),
        }
    }

    /// A unit after the value where the number alone is unclear: "°", " %"
    /// or " K". The stored value does not change.
    pub(crate) fn suffix(self, suffix: &'a str) -> Self {
        Self {
            slider: self.slider.suffix(suffix),
        }
    }

    /// Renders the full labelled row and returns whether the value changed.
    pub(crate) fn show(self, ui: &mut Ui) -> bool {
        let changed = self.slider.show(ui);
        crate::ui::sheet_reveal::slider_shown(ui, ui.min_rect().bottom());
        changed
    }

    /// Renders only the track at `width`.
    pub(crate) fn show_inline(self, ui: &mut Ui, width: f32) -> moduwu_design::SliderResponse {
        self.slider.show_track(ui, width)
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
