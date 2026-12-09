//! The Export panel's watermark card: the switch, the image and how opaque
//! it is. The watermark is dragged into place and sized on the preview,
//! which shows it while the panel is open (`ui::preview::tools::watermark`).

use crate::app::{WatermarkAction, WatermarkView};
use crate::i18n::tr;
use crate::pipeline::WatermarkOpacity;
use crate::ui::components::adjustment_slider::AdjustmentSlider;
use eframe::egui::{self, Ui};

pub(super) fn watermark_card(ui: &mut Ui, view: WatermarkView) -> Option<WatermarkAction> {
    let mut action = None;
    let mut enabled = view.enabled;
    let switch = super::export::GroupSwitch::new(&mut enabled).busy(view.loading);
    super::export::export_group(
        ui,
        tr("Watermark"),
        Some(tr("Drag the watermark on the photo to place it, and a corner to size it. It snaps to the edges and the center.")),
        Some(switch),
        |ui| {
        let Some((texture, size)) = view.shown_image() else {
            return;
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = moduwu_design::SPACE_SM;
            ui.horizontal(|ui| {
                // Fitted into a 2:1 box twice the control height.
                let bounds =
                    egui::vec2(4.0, 2.0) * moduwu_design::Metrics::of(ui.ctx()).control_height;
                let image = egui::vec2(size[0].max(1) as f32, size[1].max(1) as f32);
                let fitted = image * (bounds.x / image.x).min(bounds.y / image.y);
                ui.add(egui::Image::new((texture, fitted)).alt_text(tr("Watermark image")));
                if moduwu_design::secondary_button_enabled(ui, !view.loading, tr("Change image…"))
                    .clicked()
                {
                    action = Some(WatermarkAction::ChooseImage);
                }
            });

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
