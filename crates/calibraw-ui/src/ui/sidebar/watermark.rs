//! The Export panel's watermark card: the switch, text or an image, and how
//! opaque it is. Text is typed with its font and colour, and Add metadata
//! inserts capture details that every export fills in from its own photo.
//! The watermark is dragged into place and sized on the preview, which shows
//! it while the panel is open (`ui::preview::tools::watermark`).

use super::mask_effects::text::{font_choice, text_field};
use crate::app::{WatermarkAction, WatermarkKind, WatermarkText, WatermarkView};
use crate::i18n::tr;
use crate::pipeline::effect_params::text::COLOR as TEXT_COLOR;
use crate::pipeline::WatermarkOpacity;
use crate::ui::capture_format::{CaptureDetail, FIELD_SEPARATOR};
use crate::ui::components::adjustment_slider::AdjustmentSlider;
use crate::ui::components::graphic_thumbnail::graphic_thumbnail;
use eframe::egui::Ui;

pub(super) fn watermark_card(ui: &mut Ui, view: WatermarkView<'_>) -> Option<WatermarkAction> {
    let mut action = None;
    let mut enabled = view.enabled;
    let switch = super::export::GroupSwitch::new(&mut enabled).busy(view.loading);
    super::export::export_group(
        ui,
        tr("Watermark"),
        Some(tr("Drag the watermark on the photo to place it, and a corner to size it. It snaps to the edges and the center.")),
        Some(switch),
        |ui| {
        if !view.enabled {
            return;
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = moduwu_design::SPACE_SM;
            let mut kind = view.kind;
            let options = WatermarkKind::ALL.map(|kind| (kind, tr(kind.label())));
            let width = ui.available_width().max(1.0);
            moduwu_design::segmented_control(ui, &mut kind, &options, width);
            if kind != view.kind {
                action = Some(WatermarkAction::SetKind(kind));
            }
            match view.kind {
                WatermarkKind::Text => {
                    if let Some(text) = text_controls(ui, view.text) {
                        action = Some(WatermarkAction::EditText(text));
                    }
                }
                WatermarkKind::Image => {
                    if image_controls(ui, view) {
                        action = Some(WatermarkAction::ChooseImage);
                    }
                }
            }

            let mut opacity = view.opacity.percent();
            AdjustmentSlider::new(tr("Opacity"), &mut opacity, WatermarkOpacity::RANGE)
                .id_salt("Opacity (%)")
                .suffix(" %")
                .decimals(0)
                .step(1.0)
                .reset_to(WatermarkOpacity::DEFAULT)
                .show(ui);
            let edited = WatermarkOpacity::new(opacity);
            if edited != view.opacity {
                action = Some(WatermarkAction::SetOpacity(edited));
            }
        });
    },
    );
    if enabled != view.enabled {
        action = Some(WatermarkAction::SetEnabled(enabled));
    }
    action
}

/// The text, its capture details, font and colour; the edited text if it
/// changed.
fn text_controls(ui: &mut Ui, text: &WatermarkText) -> Option<WatermarkText> {
    let mut edited = text.clone();
    text_field(ui, &mut edited.text);
    capture_detail_menu(ui, &mut edited.text);
    font_choice(ui, "watermark-font", &mut edited.font, false);
    crate::ui::components::color_picker::sidebar_color_picker(
        ui,
        "watermark-text-color",
        &mut edited.color,
        tr(TEXT_COLOR.label),
        tr(TEXT_COLOR.tooltip),
    );
    (edited != *text).then_some(edited)
}

/// Add metadata: a menu of capture details whose token it appends to `text`,
/// after a separator when the text does not end in a space or line break.
fn capture_detail_menu(ui: &mut Ui, text: &mut String) {
    let button = moduwu_design::labelled_icon_button(
        ui,
        moduwu_design::ButtonKind::Secondary,
        Some(moduwu_design::Icon::Plus),
        tr("Add metadata"),
        None,
    )
    .on_hover_text(tr("Each export shows its own photo's details."));
    moduwu_design::dropdown_menu(&button, |ui| {
        for detail in CaptureDetail::ALL {
            if ui
                .add(moduwu_design::MenuItem::new(tr(detail.label())))
                .clicked()
            {
                if !text.is_empty() && !text.ends_with(char::is_whitespace) {
                    text.push_str(FIELD_SEPARATOR);
                }
                text.push_str(&detail.token());
                ui.close();
            }
        }
    });
}

/// The image and Change image…, or Choose image… before one is chosen;
/// whether either was pressed.
fn image_controls(ui: &mut Ui, view: WatermarkView<'_>) -> bool {
    let enabled = !view.loading;
    let Some((texture, size)) = view.image else {
        return moduwu_design::secondary_button_enabled(ui, enabled, tr("Choose image…")).clicked();
    };
    ui.horizontal(|ui| {
        graphic_thumbnail(ui, Some(texture), size, tr("Watermark image"));
        moduwu_design::secondary_button_enabled(ui, enabled, tr("Change image…")).clicked()
    })
    .inner
}
