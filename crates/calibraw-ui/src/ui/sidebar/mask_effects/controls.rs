use super::Ui;
use crate::i18n::tr;
use crate::pipeline::effect_params::FloatParamSpec;
use crate::pipeline::graphics::BlendMode;
use crate::ui::soft_keyboard::add_number_field;

/// Keep the detail sliders full-width even in narrow portrait cards.
pub(in crate::ui::sidebar) fn effect_details(
    ui: &mut Ui,
    label: &str,
    body: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    effect_details_with_help(ui, label, None, body)
}

/// [`effect_details`] with `help` as its heading's tooltip, for sections
/// whose sliders need explaining: dragged controls take no tooltip.
pub(super) fn effect_details_with_help(
    ui: &mut Ui,
    label: &str,
    help: Option<&str>,
    body: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    ui.add_space(moduwu_design::SPACE_XS);
    let section = moduwu_design::disclosure(ui, label, label, false, body);
    if let Some(help) = help {
        section.header.on_hover_text(help);
    }
    section.body.unwrap_or(false)
}

/// The Blend mode dropdown of a Text block or an image.
pub(super) fn blend_choice(ui: &mut Ui, id_salt: &'static str, value: &mut BlendMode) -> bool {
    let mut blend = *value;
    moduwu_design::form_combo(
        ui,
        tr("Blend mode"),
        id_salt,
        tr(blend.label()),
        160.0,
        |ui| {
            for (index, group) in BlendMode::GROUPS.iter().enumerate() {
                if index > 0 {
                    ui.separator();
                }
                for mode in *group {
                    moduwu_design::combo_value(ui, &mut blend, *mode, tr(mode.label()));
                }
            }
        },
    );
    ui.add_space(moduwu_design::SPACE_SM);
    let changed = blend != *value;
    *value = blend;
    changed
}

/// A random-pattern seed: a Shuffle button and the exact number, so a look
/// can be reproduced. Neighbouring seeds give unrelated patterns, so a slider
/// position would mean nothing.
pub(super) fn pattern_seed(ui: &mut Ui, value: &mut f32, spec: FloatParamSpec) -> bool {
    let mut changed = false;
    moduwu_design::property_row(ui, tr(spec.label), |ui| {
        let field = moduwu_design::NumberField::new(value, spec.range())
            .speed(spec.step)
            .decimals(spec.decimals);
        changed |= add_number_field(ui, field).changed();
        let shuffle = moduwu_design::labelled_icon_button(
            ui,
            moduwu_design::ButtonKind::Secondary,
            Some(moduwu_design::Icon::Shuffle),
            tr("Shuffle"),
            None,
        );
        if shuffle
            .on_hover_text(
                spec.tooltip
                    .map(tr)
                    .unwrap_or(tr("Choose a different random pattern.")),
            )
            .clicked()
        {
            *value = shuffled_pattern(*value, spec, shuffle_entropy());
            changed = true;
        }
    });
    changed
}

fn shuffle_entropy() -> u64 {
    use std::hash::BuildHasher;
    // Each RandomState is seeded randomly; hashing the time adds variation.
    std::collections::hash_map::RandomState::new().hash_one(std::time::SystemTime::now())
}

/// A whole-number seed in the spec's range chosen from `entropy`, never the
/// current one, so every Shuffle visibly changes the pattern.
fn shuffled_pattern(current: f32, spec: FloatParamSpec, entropy: u64) -> f32 {
    let count = ((spec.max - spec.min).round().max(0.0) as u64) + 1;
    let first = entropy % count;
    let candidate = |index: u64| spec.min + index as f32;
    if count > 1 && candidate(first) == current.round() {
        candidate((first + 1) % count)
    } else {
        candidate(first)
    }
}
