//! The row of an effect card that lists its instances (Relight's lights, Light
//! Rays' sources, Text's blocks, Image's images): one chip per instance in its colour, then Add and Remove.
//! The card shows the controls of the selected instance below the row.

use super::{egui, Ui};
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::EffectInstances;

/// What the row calls the effect's instances.
pub(super) struct InstanceNames {
    /// One instance, with its `{number}`.
    pub(super) item: &'static str,
    pub(super) add: &'static str,
    pub(super) remove: &'static str,
    /// The Add button's help while the card or its effect list is full.
    pub(super) no_room: &'static str,
}

pub(super) const LIGHTS: InstanceNames = InstanceNames {
    item: "Light {number}",
    add: "Add light",
    remove: "Remove light",
    no_room: "No room for another light",
};

pub(super) const SOURCES: InstanceNames = InstanceNames {
    item: "Source {number}",
    add: "Add source",
    remove: "Remove source",
    no_room: "No room for another source",
};

pub(super) const TEXT_BLOCKS: InstanceNames = InstanceNames {
    item: "Text {number}",
    add: "Add text",
    remove: "Remove text",
    no_room: "No room for more text",
};

pub(super) const IMAGES: InstanceNames = InstanceNames {
    item: "Image {number}",
    add: "Add image",
    remove: "Remove image",
    no_room: "No room for another image",
};

/// Which instance the card shows, and whether its effect list has a place
/// for one more ([`crate::pipeline::effect_places`]).
pub(crate) struct InstanceSelection<'a> {
    pub(crate) selected: &'a mut usize,
    pub(crate) room: bool,
}

/// The instance row. A chip selects its instance; Add inserts `added` of the
/// selected instance after it and selects the copy; Remove deletes the
/// selected instance, unless it is the last. Returns whether the instances
/// changed.
pub(super) fn instance_row<T: Clone + Default>(
    ui: &mut Ui,
    instances: &mut EffectInstances<T>,
    selection: &mut InstanceSelection<'_>,
    names: &InstanceNames,
    color: impl Fn(&T) -> [f32; 3],
    added: impl Fn(&T) -> T,
) -> bool {
    let selected = &mut *selection.selected;
    *selected = (*selected).min(instances.count() - 1);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (index, instance) in instances.as_slice().iter().enumerate() {
            let number = index + 1;
            let name = tr_fmt(names.item, &[("number", &number)]);
            let response = moduwu_design::chip(
                ui,
                chip_label(ui, color(instance), &name),
                index == *selected,
            );
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    ui.is_enabled(),
                    index == *selected,
                    &name,
                )
            });
            if response.on_hover_text(&name).clicked() {
                *selected = index;
            }
        }
        // Add and Remove wrap as one unit, so Remove never starts a row of
        // its own. The unit is allocated at its full width first: a child
        // Ui sized to the row's remainder would never wrap and run past the
        // panel's edge.
        let can_remove = instances.count() > 1;
        let add_label = tr(names.add);
        let edge = moduwu_design::labelled_icon_button_height(ui.ctx());
        let mut width = moduwu_design::labelled_icon_button_width(ui, add_label);
        if can_remove {
            width += ui.spacing().item_spacing.x + edge;
        }
        let can_add = selection.room && !instances.is_full();
        let (add, remove) = ui
            .allocate_ui_with_layout(
                egui::vec2(width, edge),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    let add = ui
                        .add_enabled_ui(can_add, |ui| {
                            moduwu_design::labelled_icon_button(
                                ui,
                                moduwu_design::ButtonKind::Secondary,
                                Some(moduwu_design::Icon::Plus),
                                add_label,
                                None,
                            )
                        })
                        .inner
                        .on_disabled_hover_text(tr(names.no_room));
                    let remove = can_remove && remove_button(ui, tr(names.remove)).clicked();
                    (add, remove)
                },
            )
            .inner;
        if add.clicked() {
            if let Some(copy) = instances.get(*selected).map(&added) {
                if instances.insert(*selected + 1, copy) {
                    *selected += 1;
                    changed = true;
                }
            }
        }
        if remove && instances.remove(*selected) {
            *selected = (*selected).min(instances.count() - 1);
            changed = true;
        }
    });
    ui.add_space(moduwu_design::SPACE_XS);
    moduwu_design::section_divider(ui);
    changed
}

/// Remove: an icon-only secondary button, filled like Add beside it and as
/// tall, named `label` for assistive technology and its tooltip.
fn remove_button(ui: &mut Ui, label: &str) -> egui::Response {
    let response = moduwu_design::labelled_icon_button(
        ui,
        moduwu_design::ButtonKind::Secondary,
        Some(moduwu_design::Icon::Minus),
        "",
        None,
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response.on_hover_text(label)
}

/// A dot in the instance's colour, then its name.
fn chip_label(ui: &Ui, color: [f32; 3], label: &str) -> egui::text::LayoutJob {
    let [r, g, b] = color.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    job.append(
        "●",
        0.0,
        egui::TextFormat::simple(font.clone(), egui::Color32::from_rgb(r, g, b)),
    );
    job.append(
        label,
        4.0,
        egui::TextFormat::simple(font, ui.visuals().text_color()),
    );
    job
}
