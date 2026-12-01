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
/// as tall as the strip's thumbnails.
fn new_tile(ui: &mut Ui, title: &str) -> egui::Response {
    strip_tile(ui, title, egui::vec2(44.0, 40.0))
}

/// A Portrait strip tile named `title`: a rounded square `tile` points
/// large with a plus, centred on the strip's cards and no wider than
/// itself. Like the cards it shows no caption; `title` is its tooltip and
/// accessible label.
fn strip_tile(ui: &mut Ui, title: &str, tile: egui::Vec2) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(tile.x, Sidebar::STRIP_CARD_HEIGHT),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
    });
    let visuals = ui.style().interact(&response);
    let tile = egui::Rect::from_center_size(rect.center(), tile);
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

/// The modes a new component combines by, in the order their buttons show.
const COMBINE_MODES: [MaskCombineMode; 3] = [
    MaskCombineMode::Add,
    MaskCombineMode::Subtract,
    MaskCombineMode::Intersect,
];

/// How the buttons that add a component draw.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum AddComponentStyle {
    /// One row `height` points tall of three frameless buttons, labelled
    /// where every label fits: the mask list and the Portrait Mask tab.
    Row(f32),
    /// Three framed tiles as tall as the strip's thumbnails, with glyphs
    /// only: the open mask in the Portrait strip.
    Tiles,
}

/// Add, Subtract and Intersect, one button each, as main had them: each
/// opens the kind picker for a component combined that way. Returns the
/// picked kind and mode.
pub(super) fn add_component_buttons(
    ui: &mut Ui,
    enabled: bool,
    style: AddComponentStyle,
) -> Option<(MaskKind, MaskCombineMode)> {
    /// A strip tile's size and the space between the buttons.
    const TILE: egui::Vec2 = egui::vec2(34.0, 40.0);
    const GAP: f32 = 2.0;
    let (size, labelled, height) = match style {
        AddComponentStyle::Row(height) => {
            let width = ((ui.available_width() - 2.0 * GAP) / 3.0).max(1.0);
            let labelled = COMBINE_MODES
                .iter()
                .all(|&combine| combine_button_width(ui, combine) <= width);
            (egui::vec2(width, height), labelled, height)
        }
        AddComponentStyle::Tiles => (TILE, false, Sidebar::STRIP_CARD_HEIGHT),
    };
    let framed = style == AddComponentStyle::Tiles;
    ui.allocate_ui_with_layout(
        egui::vec2(3.0 * size.x + 2.0 * GAP, height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            let mut picked = None;
            for combine in COMBINE_MODES {
                let response = ui
                    .add_enabled_ui(enabled, |ui| {
                        combine_button(ui, combine, size, labelled, framed)
                    })
                    .inner;
                if let Some(kind) = moduwu_design::Picker::new(
                    KIND_PICKER_MIN_WIDTH,
                    moduwu_design::PickerPlacement::BelowOrAbove,
                )
                .title(add_component_title(combine))
                .show_menu(&response, mask_kind_tiles)
                {
                    picked = Some((kind, combine));
                }
            }
            picked
        },
    )
    .inner
}

/// The name of the button, and title of the picker, that adds a component
/// combined by `combine`.
fn add_component_title(combine: MaskCombineMode) -> &'static str {
    match combine {
        MaskCombineMode::Add => tr("Add component"),
        MaskCombineMode::Subtract => tr("Subtract component"),
        MaskCombineMode::Intersect => tr("Intersect component"),
    }
}

/// Size of a combine button's glyph, the gap after it and the padding
/// around a labelled button's contents, in points.
const COMBINE_GLYPH: f32 = 16.0;
const COMBINE_GLYPH_GAP: f32 = 6.0;
const COMBINE_PADDING: f32 = 6.0;

/// The width a labelled button for `combine` needs.
fn combine_button_width(ui: &Ui, combine: MaskCombineMode) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = ui.painter().layout_no_wrap(
        tr(combine.label()).to_owned(),
        font,
        egui::Color32::PLACEHOLDER,
    );
    COMBINE_GLYPH + COMBINE_GLYPH_GAP + text.size().x + 2.0 * COMBINE_PADDING
}

/// A button `size` points large that adds a component combined by
/// `combine`: the mode's glyph in its colour, as the cards' combine badges
/// show it, then the mode's name where `labelled`. `framed` buttons have
/// the strip tiles' surface; the others fill on hover like the rows
/// around them.
fn combine_button(
    ui: &mut Ui,
    combine: MaskCombineMode,
    size: egui::Vec2,
    labelled: bool,
    framed: bool,
) -> egui::Response {
    let title = add_component_title(combine);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
    });
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let style = ui.style().interact(&response);
        let visuals = ui.visuals();
        let painter = ui.painter();
        let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
        let active = enabled && (response.hovered() || response.has_focus());
        if framed {
            painter.rect(
                rect,
                radius,
                style.weak_bg_fill,
                style.bg_stroke,
                egui::StrokeKind::Inside,
            );
        } else if active {
            painter.rect_filled(rect, radius, visuals.widgets.hovered.weak_bg_fill);
        }
        if response.has_focus() {
            painter.rect_stroke(
                rect,
                radius,
                visuals.selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        let glyph_color = crate::ui::theme::mask_combine_color(combine, visuals.dark_mode);
        let (glyph_color, text_color) = if !enabled {
            (glyph_color.gamma_multiply(0.4), visuals.weak_text_color())
        } else if active {
            (glyph_color, visuals.text_color())
        } else {
            (glyph_color, visuals.weak_text_color())
        };
        let glyph = moduwu_design::Glyph::from(combine_glyph(combine));
        if labelled {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let text = painter.layout_no_wrap(tr(combine.label()).to_owned(), font, text_color);
            let content = COMBINE_GLYPH + COMBINE_GLYPH_GAP + text.size().x;
            let left = rect.center().x - content * 0.5;
            glyph.paint(
                painter,
                egui::pos2(left + COMBINE_GLYPH * 0.5, rect.center().y),
                COMBINE_GLYPH,
                glyph_color,
            );
            painter.galley(
                egui::pos2(
                    left + COMBINE_GLYPH + COMBINE_GLYPH_GAP,
                    rect.center().y - text.size().y * 0.5,
                ),
                text,
                text_color,
            );
        } else {
            glyph.paint(painter, rect.center(), COMBINE_GLYPH, glyph_color);
        }
    }
    response.on_hover_text(title)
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
