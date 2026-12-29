//! Text's card: the blocks, then the selected block's text, font, alignment,
//! size, width, rotation, colour, opacity and blend mode. Blocks are placed
//! and sized with their frames on the canvas too.

use super::instances::{instance_row, InstanceSelection, TEXT_BLOCKS};
use super::{blend_choice, effect_card, effect_color, float_param_angle, float_param_slider};
use crate::app::{GraphicPickKind, GraphicRequest};
use crate::i18n::tr;
use crate::pipeline::graphics::{fonts, FontId, TextAlign, MAX_TEXT_CHARS, MAX_TEXT_LINES};
use crate::pipeline::{effect_params::text, MaskEffect, TextBlock, TextEffectSettings};
use eframe::egui::{self, Ui};

/// The card. Import font asks through `request`.
pub(crate) fn show(
    ui: &mut Ui,
    settings: &mut TextEffectSettings,
    enabled: &mut bool,
    remove: &mut bool,
    mut selection: InstanceSelection<'_>,
    request: &mut Option<(usize, GraphicRequest)>,
) -> bool {
    effect_card(
        ui,
        MaskEffect::Text,
        settings,
        enabled,
        remove,
        |ui, settings| {
            let mut changed = instance_row(
                ui,
                &mut settings.blocks,
                &mut selection,
                &TEXT_BLOCKS,
                |block| block.color,
                TextBlock::next,
            );
            let instance = *selection.selected;
            if let Some(block) = settings.blocks.get_mut(instance) {
                changed |= ui
                    .push_id(instance, |ui| {
                        let (changed, import) = block_controls(ui, block);
                        if import {
                            *request =
                                Some((instance, GraphicRequest::Pick(GraphicPickKind::Font)));
                        }
                        changed
                    })
                    .inner;
            }
            changed
        },
    )
}

/// The block's controls, and whether Import font was chosen.
fn block_controls(ui: &mut Ui, block: &mut TextBlock) -> (bool, bool) {
    ui.add_space(moduwu_design::SPACE_SM);
    let mut changed = text_field(ui, &mut block.text);
    let (font_changed, import) = font_choice(ui, "text-font", &mut block.font, true);
    changed |= font_changed;
    let mut align = block.align;
    let options: Vec<_> = TextAlign::ALL
        .iter()
        .map(|align| (*align, tr(align.label())))
        .collect();
    let width = ui.available_width().max(1.0);
    moduwu_design::segmented_control(ui, &mut align, &options, width);
    if align != block.align {
        block.align = align;
        changed = true;
    }
    ui.add_space(moduwu_design::SPACE_SM);
    changed |= float_param_slider(ui, &mut block.size, text::SIZE);
    changed |= float_param_slider(ui, &mut block.width, text::WIDTH);
    changed |= float_param_angle(ui, &mut block.rotation, text::ROTATION);
    changed |= effect_color(ui, "text-color-picker", &mut block.color, text::COLOR);
    changed |= float_param_slider(ui, &mut block.opacity, text::OPACITY);
    changed |= blend_choice(ui, "text-blend", &mut block.blend);
    (changed, import)
}

/// The block's text, at most [`MAX_TEXT_CHARS`] characters on
/// [`MAX_TEXT_LINES`] lines, as an edit may hold; the export watermark's text
/// too.
pub(in crate::ui::sidebar) fn text_field(ui: &mut Ui, value: &mut String) -> bool {
    let response = ui.add(
        egui::TextEdit::multiline(value)
            .char_limit(MAX_TEXT_CHARS)
            .desired_rows(2)
            .margin(egui::Margin::symmetric(
                moduwu_design::SPACE_SM as i8,
                moduwu_design::SPACE_XS as i8,
            ))
            .desired_width(f32::INFINITY)
            .hint_text(tr("Text")),
    );
    if response.changed() {
        if let Some((cut, _)) = value.match_indices('\n').nth(MAX_TEXT_LINES - 1) {
            value.truncate(cut);
        }
    }
    ui.add_space(moduwu_design::SPACE_SM);
    response.changed()
}

/// The Font dropdown: the bundled and imported fonts, then Import font when
/// `importable`. A font this device lacks keeps its name until another is
/// chosen. Returns whether the font changed and whether Import font was
/// chosen. Text blocks and the export watermark's text use it.
pub(in crate::ui::sidebar) fn font_choice(
    ui: &mut Ui,
    id_salt: &'static str,
    value: &mut FontId,
    importable: bool,
) -> (bool, bool) {
    let choices = fonts::font_choices();
    let current = choices.iter().find(|font| font.id == *value).map_or_else(
        || crate::i18n::tr_fmt("{font} (missing)", &[("font", &value.as_str())]),
        |font| font.name.clone(),
    );
    let mut font = value.clone();
    let mut import = false;
    moduwu_design::form_combo(ui, tr("Font"), id_salt, current, 160.0, |ui| {
        for choice in &choices {
            moduwu_design::combo_value(ui, &mut font, choice.id.clone(), &choice.name);
        }
        if importable {
            ui.separator();
            if ui
                .add(moduwu_design::MenuItem::new(tr("Import font…")))
                .clicked()
            {
                import = true;
                ui.close();
            }
        }
    });
    ui.add_space(moduwu_design::SPACE_SM);
    let changed = font != *value;
    *value = font;
    (changed, import)
}
