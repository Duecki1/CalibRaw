//! Creating masks and components from grouped kind tiles.

use super::*;
use crate::i18n::tr;
use egui_phosphor::bold;
use moduwu_design::{IconTile, TileSize};

/// The picker's width when its button is narrower, as the strip's are.
pub(super) const KIND_PICKER_MIN_WIDTH: f32 = 360.0;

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
        for (mode, icon) in modes
            .into_iter()
            .zip([bold::PLUS, bold::MINUS, bold::INTERSECT])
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
                new_tile(ui, title)
            } else {
                add_row(ui, title)
            }
        })
        .inner;
    show_new_mask_picker(&response, title)
}

/// New mask as the mask list's header button: a plus and "New", opening
/// the kind picker.
pub(super) fn new_mask_button(ui: &mut Ui, enabled: bool) -> Option<MaskKind> {
    let title = tr("New mask");
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            moduwu_design::secondary_button(ui, moduwu_design::icon_text(bold::PLUS, tr("New")))
                .on_hover_text(title)
        })
        .inner;
    show_new_mask_picker(&response, title)
}

/// New mask as a plus icon, for the collapsed mask list.
pub(super) fn new_mask_icon(ui: &mut Ui, enabled: bool) -> Option<MaskKind> {
    let title = tr("New mask");
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            moduwu_design::ghost_icon_button(ui, bold::PLUS, egui::Vec2::splat(32.0), title)
        })
        .inner;
    show_new_mask_picker(&response, title)
}

/// New mask at the start of the Portrait strip: a rounded tile with a plus,
/// over "New".
fn new_tile(ui: &mut Ui, title: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(52.0, ui.available_height().clamp(40.0, 66.0)),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
    });
    let visuals = ui.style().interact(&response);
    let tile = egui::Rect::from_min_size(
        egui::pos2(rect.center().x - 23.0, rect.top() + 6.0),
        egui::vec2(46.0, 40.0),
    );
    let painter = ui.painter();
    painter.rect(
        tile,
        moduwu_design::Metrics::of(ui.ctx()).control_radius(),
        visuals.weak_bg_fill,
        visuals.bg_stroke,
        egui::StrokeKind::Inside,
    );
    painter.text(
        tile.center(),
        egui::Align2::CENTER_CENTER,
        bold::PLUS,
        egui::FontId::proportional(20.0),
        visuals.text_color(),
    );
    painter.text(
        egui::pos2(rect.center().x, tile.bottom() + 5.0),
        egui::Align2::CENTER_TOP,
        tr("New"),
        egui::FontId::proportional(11.0),
        visuals.text_color(),
    );
    response.on_hover_text(title)
}

fn show_new_mask_picker(response: &egui::Response, title: &str) -> Option<MaskKind> {
    moduwu_design::Picker::new(
        KIND_PICKER_MIN_WIDTH,
        moduwu_design::PickerPlacement::BelowOrAbove,
    )
    .title(title)
    .show_menu(response, mask_kind_tiles)
}

/// Add component as a dashed row `height` points tall, opening the kind
/// picker with the combine choices. Returns the picked kind and mode.
pub(super) fn add_component(
    ui: &mut Ui,
    enabled: bool,
    height: f32,
) -> Option<(MaskKind, MaskCombineMode)> {
    let title = tr("Add component");
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            moduwu_design::dashed_button_with_height(ui, bold::PLUS, title, height)
        })
        .inner;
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
    moduwu_design::dashed_button(ui, bold::PLUS, label)
}

/// Tiles per row in a picker `width` points wide: four where they keep
/// about 70 points each, fewer in narrow pickers.
pub(in crate::ui::sidebar) fn picker_columns(width: f32) -> usize {
    if width >= 300.0 {
        4
    } else if width >= 220.0 {
        3
    } else {
        2
    }
}

pub(super) fn mask_kind_icon(kind: MaskKind) -> &'static str {
    match kind {
        MaskKind::Subject => bold::USER,
        MaskKind::Background => bold::MOUNTAINS,
        MaskKind::Linear => bold::ARTICLE,
        MaskKind::Radial => bold::CIRCLE_DASHED,
        MaskKind::Brush => bold::PAINT_BRUSH,
        MaskKind::Sky => bold::CLOUD,
        MaskKind::Person => bold::USERS,
        MaskKind::Object => bold::CUBE,
        MaskKind::Path => bold::PEN_NIB,
        MaskKind::LuminanceRange => bold::CIRCLE_HALF,
        MaskKind::ColorRange => bold::DROP,
        MaskKind::DepthRange => bold::STACK,
        MaskKind::Fullscreen => bold::CORNERS_OUT,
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
    let gap = moduwu_design::SPACE_SM;
    ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
    let mut picked = None;
    let size = TileSize {
        height: if moduwu_design::Metrics::of(ui.ctx()).touch_layout {
            64.0
        } else {
            62.0
        },
        icon: 20.0,
        label: 11.0,
    };
    let per_row = picker_columns(ui.available_width());
    let width = moduwu_design::tile_width(ui, per_row);
    for (label, kinds) in GROUPS {
        let kinds: Vec<_> = kinds
            .iter()
            .copied()
            .filter(|kind| kind.is_available())
            .collect();
        if kinds.is_empty() {
            continue;
        }
        moduwu_design::picker_heading(ui, tr(label));
        for row in kinds.chunks(per_row) {
            ui.horizontal(|ui| {
                for &kind in row {
                    let mut tile =
                        IconTile::new(mask_kind_icon(kind), tr(mask_kind_tile_label(kind)))
                            .size(size)
                            .wrap()
                            .width(width);
                    if kind.is_experimental() {
                        tile = tile.badge(bold::FLASK);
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
