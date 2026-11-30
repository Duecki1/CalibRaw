//! Creating masks and components from grouped kind tiles.

use super::*;
use crate::i18n::tr;
use egui_phosphor::regular;
use moduwu_design::{IconTile, TileSize};

/// The picker's width when its button is narrower, as the strip's are.
pub(super) const KIND_PICKER_MIN_WIDTH: f32 = 300.0;

const GROUPS: [(&str, &[MaskKind]); 3] = [
    (
        "Select",
        &[
            MaskKind::Subject,
            MaskKind::Background,
            MaskKind::Sky,
            MaskKind::Person,
            MaskKind::Object,
        ],
    ),
    (
        "Draw",
        &[
            MaskKind::Brush,
            MaskKind::Linear,
            MaskKind::Radial,
            MaskKind::Path,
            MaskKind::Fullscreen,
        ],
    ),
    (
        "Range",
        &[
            MaskKind::ColorRange,
            MaskKind::LuminanceRange,
            MaskKind::DepthRange,
        ],
    ),
];

pub(super) fn combine_choices(ui: &mut Ui, selected: &mut MaskCombineMode) {
    let modes = [
        MaskCombineMode::Add,
        MaskCombineMode::Subtract,
        MaskCombineMode::Intersect,
    ];
    ui.horizontal(|ui| {
        let width = moduwu_design::tile_width(ui, modes.len());
        for (mode, icon) in
            modes
                .into_iter()
                .zip([regular::PLUS, regular::MINUS, regular::INTERSECT])
        {
            let label = format!("{icon} {}", tr(mode.label()));
            if moduwu_design::segmented_button(ui, &label, *selected == mode, width).clicked() {
                *selected = mode;
            }
        }
    });
}

pub(super) fn new_mask(ui: &mut Ui, compact: bool, enabled: bool) -> Option<MaskKind> {
    let title = tr("New mask");
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            if compact {
                moduwu_design::rail_item(ui, regular::PLUS, Some(tr("New")), title, false)
            } else {
                add_row(ui, title)
            }
        })
        .inner;
    moduwu_design::Picker::new(
        KIND_PICKER_MIN_WIDTH,
        moduwu_design::PickerPlacement::BelowOrAbove,
    )
    .title(title)
    .show_menu(&response, mask_kind_tiles)
}

pub(super) fn add_component(ui: &mut Ui, enabled: bool) -> Option<(MaskKind, MaskCombineMode)> {
    let title = tr("Add component");
    let response = ui.add_enabled_ui(enabled, |ui| add_row(ui, title)).inner;
    let mode_id = response.id.with("combine");
    if response.clicked() {
        ui.ctx()
            .data_mut(|data| data.remove::<MaskCombineMode>(mode_id));
    }
    moduwu_design::Picker::new(
        KIND_PICKER_MIN_WIDTH,
        moduwu_design::PickerPlacement::BelowOrAbove,
    )
    .title(title)
    .show_menu(&response, |ui| {
        let mut mode = ui
            .ctx()
            .data(|data| data.get_temp(mode_id))
            .unwrap_or(MaskCombineMode::Add);
        combine_choices(ui, &mut mode);
        ui.ctx().data_mut(|data| data.insert_temp(mode_id, mode));
        mask_kind_tiles(ui).map(|kind| (kind, mode))
    })
}

fn add_row(ui: &mut Ui, label: &str) -> egui::Response {
    moduwu_design::dashed_button(ui, regular::PLUS, label)
}

pub(super) fn mask_kind_icon(kind: MaskKind) -> &'static str {
    match kind {
        MaskKind::Subject => regular::USER_FOCUS,
        MaskKind::Background => regular::MOUNTAINS,
        MaskKind::Linear => regular::GRADIENT,
        MaskKind::Radial => regular::CIRCLE_DASHED,
        MaskKind::Brush => regular::PAINT_BRUSH,
        MaskKind::Sky => regular::CLOUD,
        MaskKind::Person => regular::USERS_THREE,
        MaskKind::Object => regular::CUBE,
        MaskKind::Path => regular::PEN_NIB,
        MaskKind::LuminanceRange => regular::CIRCLE_HALF,
        MaskKind::ColorRange => regular::EYEDROPPER,
        MaskKind::DepthRange => regular::STACK,
        MaskKind::Fullscreen => regular::FRAME_CORNERS,
    }
}

/// The short name a tile shows; [`MaskKind::label`] names new masks.
fn mask_kind_tile_label(kind: MaskKind) -> &'static str {
    match kind {
        MaskKind::Subject => "Subject",
        MaskKind::Background => "Background",
        MaskKind::Linear => "Linear",
        MaskKind::Radial => "Radial",
        MaskKind::Brush => "Brush",
        MaskKind::Sky => "Sky",
        MaskKind::Person => "People",
        MaskKind::Object => "Object",
        MaskKind::Path => "Path",
        MaskKind::LuminanceRange => "Luminance",
        MaskKind::ColorRange => "Color",
        MaskKind::DepthRange => "Depth",
        MaskKind::Fullscreen => "Fullscreen",
    }
}

/// Every available kind as a tile, filling the available width. An
/// experimental kind carries a flask badge. Returns the clicked kind.
pub(super) fn mask_kind_tiles(ui: &mut Ui) -> Option<MaskKind> {
    let gap = moduwu_design::SPACE_XS;
    ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
    let mut picked = None;
    let size = TileSize {
        height: 64.0,
        icon: 20.0,
        label: 11.5,
    };
    let per_row = if ui.available_width() >= 290.0 { 3 } else { 2 };
    let width = moduwu_design::tile_width(ui, per_row);
    for (index, (label, kinds)) in GROUPS.into_iter().enumerate() {
        let kinds: Vec<_> = kinds
            .iter()
            .copied()
            .filter(|kind| kind.is_available())
            .collect();
        if kinds.is_empty() {
            continue;
        }
        if index > 0 {
            ui.add_space(moduwu_design::SPACE_XS);
        }
        ui.strong(tr(label));
        for row in kinds.chunks(per_row) {
            ui.horizontal(|ui| {
                for &kind in row {
                    let mut tile =
                        IconTile::new(mask_kind_icon(kind), tr(mask_kind_tile_label(kind)))
                            .size(size)
                            .wrap()
                            .width(width);
                    if kind.is_experimental() {
                        tile = tile.badge(regular::FLASK);
                    }
                    let mut response = ui.add(tile);
                    if kind.is_experimental() {
                        response = response.on_hover_text(tr("Experimental"));
                    }
                    if response.clicked() {
                        picked = Some(kind);
                    }
                }
            });
        }
    }
    picked
}
