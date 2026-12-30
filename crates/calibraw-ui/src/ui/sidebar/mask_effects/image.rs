//! Image's card: the images, then the selected one's picture, shown small
//! beside the buttons that replace and crop it, size, rotation, opacity and
//! blend mode. Images are placed and sized with their frames on the canvas too.

use super::instances::{instance_row, InstanceSelection, IMAGES};
use super::{blend_choice, effect_card, float_param_angle, float_param_slider};
use crate::app::{GraphicPickKind, GraphicRequest};
use crate::i18n::tr;
use crate::pipeline::graphics::ImageView;
use crate::pipeline::{effect_params::image, ImageEffectSettings, ImageItem, MaskEffect};
use crate::ui::components::graphic_thumbnail::{image_choice, image_size_label};
use eframe::egui::Ui;

/// The chips' dot: images have no colour of their own.
const CHIP_COLOR: [f32; 3] = [0.75, 0.75, 0.75];

/// The card. Choose image and Crop ask through `request`.
pub(crate) fn show(
    ui: &mut Ui,
    settings: &mut ImageEffectSettings,
    enabled: &mut bool,
    remove: &mut bool,
    mut selection: InstanceSelection<'_>,
    request: &mut Option<(usize, GraphicRequest)>,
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
                        ui.add_space(moduwu_design::SPACE_SM);
                        let picture = item.view();
                        let choose = image_choice(ui, picture.as_ref(), |ui, picture| {
                            if crop_row(ui, picture) {
                                *request = Some((instance, GraphicRequest::Crop));
                            }
                        });
                        if choose {
                            let pick = GraphicRequest::Pick(GraphicPickKind::Image);
                            *request = Some((instance, pick));
                        }
                        ui.add_space(moduwu_design::SPACE_SM);
                        // Nothing is drawn, so nothing is set, until an image
                        // is chosen.
                        picture.is_some() && item_controls(ui, item)
                    })
                    .inner;
            }
            changed
        },
    )
}

/// Crop, and the size of the part of `picture` that is kept, below it where
/// the row is too narrow; whether Crop was clicked.
fn crop_row(ui: &mut Ui, picture: &ImageView) -> bool {
    ui.horizontal_wrapped(|ui| {
        let crop = moduwu_design::labelled_icon_button(
            ui,
            moduwu_design::ButtonKind::Secondary,
            Some(moduwu_design::Icon::Crop),
            tr("Crop"),
            None,
        );
        image_size_label(ui, picture);
        crop.clicked()
    })
    .inner
}

fn item_controls(ui: &mut Ui, item: &mut ImageItem) -> bool {
    let mut changed = float_param_slider(ui, &mut item.size, image::SIZE);
    changed |= float_param_angle(ui, &mut item.rotation, image::ROTATION);
    changed |= float_param_slider(ui, &mut item.opacity, image::OPACITY);
    changed |= blend_choice(ui, "image-blend", &mut item.blend);
    changed
}
