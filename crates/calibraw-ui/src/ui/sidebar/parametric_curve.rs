//! The photo's parametric curve in the Tone Curve card.

use super::mask_effects::effect_details;
use super::{AdjustmentSlider, Ui};
use crate::i18n::tr;
use crate::pipeline::ParametricCurve;

/// The curve's sliders in a group that starts folded. Returns whether
/// `curve` changed.
pub(super) fn parametric_curve_sliders(ui: &mut Ui, curve: &mut ParametricCurve) -> bool {
    effect_details(ui, tr("Parametric curve"), |ui| {
        let mut changed = false;
        for (region, label) in [
            (3, tr("Highlights")),
            (2, tr("Lights")),
            (1, tr("Darks")),
            (0, tr("Shadows")),
        ] {
            changed |= AdjustmentSlider::new(label, &mut curve.amounts[region], -100.0..=100.0)
                .decimals(0)
                .step(1.0)
                .show(ui);
        }
        for (split, label) in [
            (2, tr("Highlights split")),
            (1, tr("Midtones split")),
            (0, tr("Shadows split")),
        ] {
            let mut place = curve.splits[split];
            if AdjustmentSlider::new(label, &mut place, 0.0..=100.0)
                .decimals(0)
                .step(1.0)
                .reset_to(ParametricCurve::DEFAULT_SPLITS[split])
                .show(ui)
            {
                curve.move_split(split, place);
                changed = true;
            }
        }
        changed
    })
}
