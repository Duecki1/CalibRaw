use super::{
    effect_details, float_param_angle, float_param_slider, styled_effect_card, StyleChoice,
};
use crate::i18n::tr;
use crate::pipeline::{effect_params::tilt_shift, MaskEffect, TiltShiftEffectSettings};
use eframe::egui::Ui;

/// Its focus band is placed with its handles on the canvas.
pub(crate) fn show(
    ui: &mut Ui,
    settings: &mut TiltShiftEffectSettings,
    enabled: &mut bool,
    remove: &mut bool,
    style: Option<&mut StyleChoice>,
) -> bool {
    styled_effect_card(
        ui,
        MaskEffect::TiltShift,
        settings,
        enabled,
        remove,
        style,
        |ui, settings| {
            let mut changed = float_param_slider(ui, &mut settings.amount, tilt_shift::AMOUNT);
            changed |= float_param_slider(ui, &mut settings.radius, tilt_shift::RADIUS);
            changed |= float_param_slider(ui, &mut settings.focus_width, tilt_shift::FOCUS_WIDTH);
            changed |= effect_details(ui, tr("Focus band details"), |ui| {
                let mut changed = float_param_angle(ui, &mut settings.angle, tilt_shift::ANGLE);
                changed |= float_param_slider(ui, &mut settings.feather, tilt_shift::FEATHER);
                changed
            });
            changed
        },
    )
}
