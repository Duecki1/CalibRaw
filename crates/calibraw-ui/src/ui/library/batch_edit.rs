//! The Batch edit dialog, which chooses what to change on every selected
//! photo.
use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::effect_params::adjustment;
use crate::pipeline::{
    DenoiseQuality, LensfunCorrections, Treatment, WhiteBalance, MAX_TEMPERATURE_KELVIN,
    MAX_WHITE_BALANCE_TINT, MIN_TEMPERATURE_KELVIN, MIN_WHITE_BALANCE_TINT,
};
use crate::sidecar::{
    BatchAiDenoise, BatchEdit, BatchLens, BatchNoiseReduction, BatchRotation, ToneShift,
};
use crate::ui::components::adjustment_slider::{
    float_param_slider, fraction_percent_slider, AdjustmentSlider, SliderGradient,
};

/// The width of a dropdown that has room beside its label.
const CHOICE_WIDTH: f32 = 150.0;
/// Where the sliders of a setting start once it is chosen.
const NOISE_REDUCTION_START: BatchNoiseReduction = BatchNoiseReduction {
    luminance: 25.0,
    color: 0.25,
    detail: 50.0,
    quality: DenoiseQuality::Balanced,
};
const CHROMATIC_ABERRATION_START: f32 = 50.0;
const TEMPERATURE_START: f32 = 5500.0;

/// The changes chosen for `assets`; none when it opens.
pub(super) struct LibraryBatchEditDialog {
    pub(super) assets: Vec<LibraryAsset>,
    pub(super) edit: BatchEdit,
    pub(super) rename: Option<RenameTemplate>,
}

/// Lens correction, once turned on, starts with `lens_corrections`.
pub(super) fn show_batch_edit_dialog(
    ui: &mut Ui,
    dialog: &mut LibraryBatchEditDialog,
    lens_corrections: LensfunCorrections,
) -> moduwu_design::DialogAction {
    let title = tr_fmt(
        "Batch edit {count} photos",
        &[("count", &dialog.assets.len())],
    );
    // The body updates eligibility before the fixed footer is drawn.
    let can_apply = std::cell::Cell::new(false);
    let mut action = moduwu_design::DialogAction::None;
    moduwu_design::Dialog::new("library-batch-edit-dialog", title)
        .size(moduwu_design::DialogSize::Wide)
        .show_with_footer(
            ui.ctx(),
            |ui| {
                let LibraryBatchEditDialog {
                    assets,
                    edit,
                    rename,
                } = dialog;
                let mut can_rename = true;
                if ui.available_width() >= 440.0 {
                    ui.columns(2, |columns| {
                        show_settings(&mut columns[0], edit, lens_corrections);
                        can_rename = show_file_name(&mut columns[1], rename, assets);
                        moduwu_design::card_gap(&mut columns[1]);
                        show_changes(&mut columns[1], edit);
                    });
                } else {
                    can_rename = show_file_name(ui, rename, assets);
                    moduwu_design::card_gap(ui);
                    show_settings(ui, edit, lens_corrections);
                    moduwu_design::card_gap(ui);
                    show_changes(ui, edit);
                }
                can_apply.set(can_rename && (rename.is_some() || !edit.is_empty()));
            },
            |ui| {
                action = moduwu_design::dialog_confirmation_actions(
                    ui,
                    tr("Cancel"),
                    tr("Apply"),
                    can_apply.get(),
                    false,
                    moduwu_design::DialogKeyboard::CLOSE_ONLY,
                );
            },
        );
    action
}

/// The settings that become the same on every photo.
fn show_settings(ui: &mut Ui, edit: &mut BatchEdit, lens_corrections: LensfunCorrections) {
    settings_card(ui, |ui| show_detail(ui, edit));
    moduwu_design::card_gap(ui);
    settings_card(ui, |ui| show_lens(ui, edit, lens_corrections));
    moduwu_design::card_gap(ui);
    settings_card(ui, |ui| show_color(ui, edit));
}

/// The changes that start from each photo's own edit.
fn show_changes(ui: &mut Ui, edit: &mut BatchEdit) {
    settings_card(ui, |ui| show_tone(ui, &mut edit.tone));
    moduwu_design::card_gap(ui);
    settings_card(ui, |ui| {
        choice_row(
            ui,
            tr("Rotate"),
            None,
            &mut edit.rotation,
            &[
                (BatchRotation::Clockwise, tr("90° clockwise")),
                (BatchRotation::CounterClockwise, tr("90° counter-clockwise")),
                (BatchRotation::Half, "180°"),
            ],
            |a, b| a == b,
        );
    });
}

/// How to name the photos. Returns whether a chosen name works.
fn show_file_name(
    ui: &mut Ui,
    rename: &mut Option<RenameTemplate>,
    assets: &[LibraryAsset],
) -> bool {
    let mut valid = true;
    settings_card(ui, |ui| {
        let mut chosen = rename.is_some().then_some(());
        choice_row(
            ui,
            tr("File name"),
            Some(tr("A JPEG hidden behind its RAW is renamed with it.")),
            &mut chosen,
            &[((), tr("Custom"))],
            |(), ()| true,
        );
        if chosen.is_none() {
            *rename = None;
        } else {
            valid = show_rename_controls(ui, rename.get_or_insert_default(), assets);
        }
    });
    valid
}

fn settings_card(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    moduwu_design::content_card(ui, add_contents);
}

fn show_detail(ui: &mut Ui, edit: &mut BatchEdit) {
    ui.strong(tr("Detail"));
    choice_row(
        ui,
        tr("AI Denoise"),
        Some(tr("Runs Greycard locally on Bayer and X-Trans RAWs.")),
        &mut edit.ai_denoise,
        &[
            (BatchAiDenoise::On { amount: 1.0 }, tr("On")),
            (BatchAiDenoise::Off, tr("Off")),
        ],
        same_kind,
    );
    if let Some(BatchAiDenoise::On { amount }) = &mut edit.ai_denoise {
        ui.weak(tr("Experimental"));
        percent_slider(ui, tr("Strength"), amount, 1.0);
    }
    choice_row(
        ui,
        tr("Noise reduction"),
        Some(tr("Profiled noise reduction follows the a·signal+b noise model estimated from the photo: its sensor data for RAWs, its pixels for rendered photos.")),
        &mut edit.noise_reduction,
        &[(NOISE_REDUCTION_START, tr("Custom"))],
        |_, _| true,
    );
    if let Some(noise_reduction) = &mut edit.noise_reduction {
        show_noise_reduction(ui, noise_reduction);
    }
    choice_row(
        ui,
        tr("Remove hot pixels"),
        Some(tr("RAW photos only.")),
        &mut edit.hot_pixel_removal,
        &[(true, tr("On")), (false, tr("Off"))],
        |a, b| a == b,
    );
}

fn show_noise_reduction(ui: &mut Ui, noise_reduction: &mut BatchNoiseReduction) {
    let BatchNoiseReduction {
        luminance,
        color,
        detail,
        quality,
    } = noise_reduction;
    AdjustmentSlider::from_spec(luminance, adjustment::LUMINANCE_DENOISE)
        .reset_to(NOISE_REDUCTION_START.luminance)
        .show(ui);
    percent_slider(ui, tr("Color"), color, NOISE_REDUCTION_START.color);
    AdjustmentSlider::new(tr("Denoise Detail"), detail, 0.0..=100.0)
        .decimals(0)
        .step(1.0)
        .reset_to(NOISE_REDUCTION_START.detail)
        .show(ui);
    moduwu_design::form_combo(
        ui,
        tr("Denoise quality"),
        "library-batch-edit-denoise-quality",
        tr(quality.label()),
        CHOICE_WIDTH,
        |ui| {
            for option in [
                DenoiseQuality::Fast,
                DenoiseQuality::Balanced,
                DenoiseQuality::High,
            ] {
                moduwu_design::combo_value(ui, quality, option, tr(option.label()));
            }
        },
    );
}

fn show_lens(ui: &mut Ui, edit: &mut BatchEdit, start: LensfunCorrections) {
    let on = BatchLens::On {
        corrections: start,
        chromatic_aberration: None,
    };
    choice_row(
        ui,
        tr("Lens correction"),
        Some(tr(
            "A photo with a chosen profile or manual correction keeps it. Every other photo uses its built-in correction or the profile that matches its camera and lens.",
        )),
        &mut edit.lens,
        &[(on, tr("On")), (BatchLens::Off, tr("Off"))],
        same_kind,
    );
    let Some(BatchLens::On {
        corrections,
        chromatic_aberration,
    }) = &mut edit.lens
    else {
        return;
    };
    let previous = *corrections;
    moduwu_design::toggle_with_help(
        ui,
        &mut corrections.geometry,
        tr("Geometry"),
        tr("Correct lens distortion and colour fringing (lateral chromatic aberration)."),
    );
    moduwu_design::toggle_with_help(
        ui,
        &mut corrections.vignetting,
        tr("Vignetting"),
        tr("Brighten the corners the lens darkens."),
    );
    // At least one correction must stay selected.
    if !corrections.geometry && !corrections.vignetting {
        *corrections = previous;
    }
    choice_row(
        ui,
        tr("Chromatic aberration"),
        Some(tr("Removes colour fringes along high-contrast edges: moves red and blue back onto green, then desaturates the purple, blue and green fringes that remain.")),
        chromatic_aberration,
        &[(CHROMATIC_ABERRATION_START, tr("Custom"))],
        |_, _| true,
    );
    if let Some(amount) = chromatic_aberration {
        AdjustmentSlider::new(tr("Amount"), amount, 0.0..=100.0)
            .decimals(0)
            .step(1.0)
            .reset_to(CHROMATIC_ABERRATION_START)
            .show(ui);
    }
}

fn show_tone(ui: &mut Ui, tone: &mut ToneShift) {
    moduwu_design::strong_with_help(
        ui,
        tr("Relative adjustments"),
        tr("Added to each photo's own settings."),
    );
    for (value, spec) in [
        (&mut tone.exposure, adjustment::EXPOSURE),
        (&mut tone.contrast, adjustment::CONTRAST),
        (&mut tone.highlights, adjustment::HIGHLIGHTS),
        (&mut tone.shadows, adjustment::SHADOWS),
        (&mut tone.whites, adjustment::WHITES),
        (&mut tone.blacks, adjustment::BLACKS),
        (&mut tone.vibrance, adjustment::VIBRANCE),
        (&mut tone.saturation, adjustment::SATURATION),
    ] {
        float_param_slider(ui, value, spec);
    }
}

fn show_color(ui: &mut Ui, edit: &mut BatchEdit) {
    ui.strong(tr("Color"));
    choice_row(
        ui,
        tr("Treatment"),
        None,
        &mut edit.treatment,
        &[
            (Treatment::Color, tr("Color")),
            (Treatment::Monochrome, tr("B&W")),
        ],
        |a, b| a == b,
    );
    choice_row(
        ui,
        tr("White balance"),
        Some(tr("RAW photos only.")),
        &mut edit.white_balance,
        &[
            (WhiteBalance::AsShot, tr("As shot")),
            (
                WhiteBalance::Custom {
                    kelvin: TEMPERATURE_START,
                    tint: 0.0,
                    older_reader_offsets: [0.0, 0.0],
                },
                tr("Custom"),
            ),
        ],
        same_kind,
    );
    if let Some(WhiteBalance::Custom { kelvin, tint, .. }) = &mut edit.white_balance {
        AdjustmentSlider::new(
            tr("Temperature"),
            kelvin,
            MIN_TEMPERATURE_KELVIN..=MAX_TEMPERATURE_KELVIN,
        )
        .suffix(" K")
        .decimals(0)
        .step(10.0)
        .scale(moduwu_design::SliderScale::Reciprocal)
        .gradient(SliderGradient::Temperature)
        .reset_to(TEMPERATURE_START)
        .show(ui);
        AdjustmentSlider::new(
            tr("Tint"),
            tint,
            MIN_WHITE_BALANCE_TINT..=MAX_WHITE_BALANCE_TINT,
        )
        .decimals(0)
        .step(1.0)
        .gradient(SliderGradient::CameraTint {
            neutral_fraction: 0.5,
        })
        .reset_to(0.0)
        .show(ui);
    }
}

fn percent_slider(ui: &mut Ui, label: &str, fraction: &mut f32, start: f32) {
    fraction_percent_slider(ui, label, label, fraction, 0.0..=1.0, start);
}

/// Whether two choices differ only in the values their sliders set.
fn same_kind<T>(a: &T, b: &T) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

/// A dropdown that leaves `setting` to each photo until one of `choices` is
/// picked. `same` tells which choice a setting whose values were changed
/// since came from.
fn choice_row<T: Copy>(
    ui: &mut Ui,
    label: &str,
    help: Option<&str>,
    setting: &mut Option<T>,
    choices: &[(T, &str)],
    same: impl Fn(&T, &T) -> bool,
) {
    let chosen =
        setting.and_then(|value| choices.iter().position(|(choice, _)| same(choice, &value)));
    let mut picked = chosen;
    let id = ("library-batch-edit", label);
    let text = chosen.map_or(tr("No change"), |index| choices[index].1);
    let show_choices = |ui: &mut Ui| {
        moduwu_design::combo_value(ui, &mut picked, None, tr("No change"));
        for (index, (_, choice)) in choices.iter().enumerate() {
            moduwu_design::combo_value(ui, &mut picked, Some(index), *choice);
        }
    };
    match help {
        Some(help) => moduwu_design::form_combo_with_help(
            ui,
            label,
            id,
            text,
            CHOICE_WIDTH,
            help,
            show_choices,
        ),
        None => moduwu_design::form_combo(ui, label, id, text, CHOICE_WIDTH, show_choices),
    }
    if picked != chosen {
        *setting = picked.map(|index| choices[index].0);
    }
}
