//! Creating masks and components from grouped kind tiles.

use super::*;
use crate::i18n::tr;
use egui_phosphor::bold;
use moduwu_design::Icon;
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
            .zip([Icon::Plus, Icon::Minus, Icon::Intersect])
        {
            let kind = if *selected == mode {
                moduwu_design::ButtonKind::Selected
            } else {
                moduwu_design::ButtonKind::Secondary
            };
            if moduwu_design::labelled_icon_button(
                ui,
                kind,
                Some(icon),
                tr(mode.label()),
                Some(width),
            )
            .clicked()
            {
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
    show_new_mask_picker(&response, title, None)
}

/// New mask as the mask list's last row, `height` points tall, opening the
/// kind picker left of `list_edge`, the list's left edge, over the canvas
/// rather than over the list.
pub(super) fn new_mask_row(
    ui: &mut Ui,
    enabled: bool,
    list_edge: f32,
    height: f32,
) -> Option<MaskKind> {
    let title = tr("New mask");
    let response = ui
        .add_enabled_ui(enabled, |ui| super::list::action_row(ui, title, height))
        .inner;
    show_new_mask_picker(&response, title, Some(list_edge))
}

/// New mask as a plus icon, for the collapsed mask list; the picker opens
/// left of `list_edge`.
pub(super) fn new_mask_icon(ui: &mut Ui, enabled: bool, list_edge: f32) -> Option<MaskKind> {
    let title = tr("New mask");
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            moduwu_design::ghost_icon_button(ui, Icon::Plus, egui::Vec2::splat(32.0), title)
        })
        .inner;
    show_new_mask_picker(&response, title, Some(list_edge))
}

/// New mask at the start of the Portrait strip: a rounded tile with a plus,
/// over "New".
fn new_tile(ui: &mut Ui, title: &str) -> egui::Response {
    strip_tile(ui, title, tr("New"), 52.0, egui::vec2(46.0, 40.0))
}

/// A Portrait strip tile named `title`: a rounded square `tile` points
/// large with a plus, centred on the strip's thumbnails, over `label` on
/// the line of their names, in a column `width` points wide.
fn strip_tile(
    ui: &mut Ui,
    title: &str,
    label: &str,
    width: f32,
    tile: egui::Vec2,
) -> egui::Response {
    /// Where the strip's thumbnails centre and its names start, from the
    /// card's top ([`Sidebar::mask_thumbnail_card`]).
    const THUMBNAIL_CENTER: f32 = 26.0;
    const LABEL_TOP: f32 = 51.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, ui.available_height().clamp(40.0, 66.0)),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
    });
    let visuals = ui.style().interact(&response);
    let tile = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + THUMBNAIL_CENTER),
        tile,
    );
    let painter = ui.painter();
    painter.rect(
        tile,
        moduwu_design::Metrics::of(ui.ctx()).control_radius(),
        visuals.weak_bg_fill,
        visuals.bg_stroke,
        egui::StrokeKind::Inside,
    );
    moduwu_design::paint_icon(
        painter,
        egui::Rect::from_center_size(
            tile.center(),
            egui::Vec2::splat((tile.height() * 0.45).min(18.0)),
        ),
        Icon::Plus,
        visuals.text_color(),
    );
    painter.text(
        egui::pos2(rect.center().x, rect.top() + LABEL_TOP),
        egui::Align2::CENTER_TOP,
        label,
        egui::FontId::proportional(11.0),
        visuals.text_color(),
    );
    response.on_hover_text(title)
}

/// The kind picker for New mask: below or above `response`, or left of
/// `list_edge` when the button sits in a list beside the canvas.
fn show_new_mask_picker(
    response: &egui::Response,
    title: &str,
    list_edge: Option<f32>,
) -> Option<MaskKind> {
    let picker = match list_edge {
        Some(edge) => {
            moduwu_design::Picker::new(KIND_PICKER_MIN_WIDTH, moduwu_design::PickerPlacement::Left)
                .left_of(edge)
        }
        None => moduwu_design::Picker::new(
            KIND_PICKER_MIN_WIDTH,
            moduwu_design::PickerPlacement::BelowOrAbove,
        ),
    };
    picker.title(title).show_menu(response, mask_kind_tiles)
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
            moduwu_design::dashed_button_with_height(ui, Icon::Plus, title, height)
        })
        .inner;
    add_component_picker(ui, &response, title)
}

/// Add component as a plain row of the mask list
/// ([`super::list::action_row`]), opening the same picker as
/// [`add_component`].
pub(super) fn add_component_row(
    ui: &mut Ui,
    enabled: bool,
    height: f32,
) -> Option<(MaskKind, MaskCombineMode)> {
    let title = tr("Add component");
    let response = ui
        .add_enabled_ui(enabled, |ui| super::list::action_row(ui, title, height))
        .inner;
    add_component_picker(ui, &response, title)
}

/// Add component as the tile that ends the open mask in the Portrait strip,
/// opening the same picker as [`add_component`].
pub(super) fn add_component_tile(
    ui: &mut Ui,
    enabled: bool,
) -> Option<(MaskKind, MaskCombineMode)> {
    let title = tr("Add component");
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            strip_tile(ui, title, tr("Add"), 44.0, egui::vec2(34.0, 30.0))
        })
        .inner;
    add_component_picker(ui, &response, title)
}

/// The kind picker `response`'s button opens, with the combine choices
/// first; a new click starts them at Add. Returns the picked kind and mode.
fn add_component_picker(
    ui: &Ui,
    response: &egui::Response,
    title: &str,
) -> Option<(MaskKind, MaskCombineMode)> {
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
    .show_menu(response, |ui| {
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
    moduwu_design::dashed_button_with_height(
        ui,
        Icon::Plus,
        label,
        crate::ui::layout::add_row_height(ui.ctx()),
    )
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

pub(super) fn mask_kind_icon(kind: MaskKind) -> Icon {
    match kind {
        MaskKind::Subject => Icon::Person,
        MaskKind::Background => Icon::Mountains,
        MaskKind::Linear => Icon::Gradient,
        MaskKind::Radial => Icon::Radial,
        MaskKind::Brush => Icon::Brush,
        MaskKind::Sky => Icon::Cloud,
        MaskKind::Person => Icon::People,
        MaskKind::Object => Icon::Cube,
        MaskKind::Path => Icon::Pen,
        MaskKind::LuminanceRange => Icon::HalfCircle,
        MaskKind::ColorRange => Icon::Droplet,
        MaskKind::DepthRange => Icon::Layers,
        MaskKind::Fullscreen => Icon::Frame,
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
