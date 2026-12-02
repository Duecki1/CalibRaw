use super::{float_param_slider, styled_effect_card, StyleChoice};
use crate::pipeline::{effect_params::radial_blur, MaskEffect, RadialBlurEffectSettings};
use eframe::egui::Ui;

/// Its mode is the Blur family's Zoom and Spin styles (`style`). Its center
/// is set with its handle on the canvas.
pub(crate) fn show(
    ui: &mut Ui,
    settings: &mut RadialBlurEffectSettings,
    enabled: &mut bool,
    remove: &mut bool,
    style: Option<&mut StyleChoice>,
) -> bool {
    styled_effect_card(
        ui,
        MaskEffect::RadialBlur,
        settings,
        enabled,
        remove,
        style,
        |ui, settings| {
            let mut changed = float_param_slider(ui, &mut settings.amount, radial_blur::AMOUNT);
            changed |= float_param_slider(ui, &mut settings.strength, radial_blur::STRENGTH);
            changed
        },
    )
}
