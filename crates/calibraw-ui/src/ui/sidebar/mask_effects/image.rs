//! Image's card: the images, then the selected one's picture, shown small
//! beside the button that replaces it, size, opacity and rotation. Images are placed and sized with their frames on the canvas
//! too.

use super::instances::{instance_row, InstanceSelection, IMAGES};
use super::{effect_card, float_param_angle, float_param_slider};
use crate::app::{GraphicPick, GraphicPickKind};
use crate::pipeline::{effect_params::image, ImageEffectSettings, ImageItem, MaskEffect};
use crate::ui::components::graphic_thumbnail::image_choice;
use eframe::egui::Ui;

/// The chips' dot: images have no colour of their own.
const CHIP_COLOR: [f32; 3] = [0.75, 0.75, 0.75];

/// The card. Choose image asks through `pick`.
pub(crate) fn show(
    ui: &mut Ui,
    settings: &mut ImageEffectSettings,
    enabled: &mut bool,
    remove: &mut bool,
    mut selection: InstanceSelection<'_>,
    pick: &mut Option<GraphicPick>,
) -> bool {
    effect_card(
        ui,
        MaskEffect::Image,
        settings,
        enabled,
        remove,
        |ui, settings| {
            let mut changed = instance_row(
                ui,
                &mut settings.items,
                &mut selection,
                &IMAGES,
                |_| CHIP_COLOR,
                ImageItem::next,
            );
            let instance = *selection.selected;
            if let Some(item) = settings.items.get_mut(instance) {
                changed |= ui
                    .push_id(instance, |ui| {
                        if image_choice(ui, item.image.as_ref(), true) {
                            *pick = Some(GraphicPick {
                                instance,
                                kind: GraphicPickKind::Image,
                            });
                        }
                        ui.add_space(moduwu_design::SPACE_SM);
                        let mut changed = float_param_slider(ui, &mut item.size, image::SIZE);
                        changed |= float_param_slider(ui, &mut item.opacity, image::OPACITY);
                        changed |= float_param_angle(ui, &mut item.rotation, image::ROTATION);
                        changed
                    })
                    .inner;
            }
            changed
        },
    )
}
