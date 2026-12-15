//! Image's card: the images, then the selected one's picture, shown small
//! beside the button that replaces it, size, opacity and rotation. Images are placed and sized with their frames on the canvas
//! too.

use super::instances::{instance_row, InstanceSelection, IMAGES};
use super::{effect_card, float_param_angle, float_param_slider};
use crate::app::{GraphicPick, GraphicPickKind};
use crate::i18n::tr;
use crate::pipeline::{effect_params::image, ImageEffectSettings, ImageItem, MaskEffect};
use crate::ui::components::graphic_thumbnail::{graphic_thumbnail, thumbnail_texture};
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
                        if choose_button(ui, item) {
                            *pick = Some(GraphicPick {
                                instance,
                                kind: GraphicPickKind::Image,
                            });
                        }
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

/// Choose image, or the picture, Replace image and the picture's size.
fn choose_button(ui: &mut Ui, item: &ImageItem) -> bool {
    let label = match item.image {
        Some(_) => tr("Replace image"),
        None => tr("Choose image"),
    };
    let clicked = ui
        .horizontal(|ui| {
            if let Some(picture) = &item.image {
                if let Some(texture) =
                    thumbnail_texture(ui.ctx(), ui.id().with("thumbnail"), picture)
                {
                    let size = [picture.width(), picture.height()];
                    graphic_thumbnail(ui, texture.id(), size, tr("Image"));
                }
            }
            ui.vertical(|ui| {
                let clicked = moduwu_design::labelled_icon_button(
                    ui,
                    moduwu_design::ButtonKind::Secondary,
                    Some(moduwu_design::Icon::Image),
                    label,
                    None,
                )
                .clicked();
                if let Some(picture) = &item.image {
                    ui.weak(format!("{} × {}", picture.width(), picture.height()));
                }
                clicked
            })
            .inner
        })
        .inner;
    ui.add_space(moduwu_design::SPACE_SM);
    clicked
}
