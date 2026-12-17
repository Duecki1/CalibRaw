//! Creating masks and components from grouped kind tiles.

use super::*;
use crate::i18n::tr;
use crate::ui::guide::{explain, Explainer};
use egui_phosphor::bold;
use moduwu_design::{GlyphPlace, Icon};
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

/// The sizes in a mask strip, which runs `orientation`: the sheet's mask
/// selector across it, the side strip down the edge of its corner. Its
/// cards are `card_depth` points across the strip and at least `min_along`
/// along it, around a mask's thumbnail `thumbnail` points across and a
/// component's `component_thumbnail`. With them are New mask's tile and the
/// buttons that add a component, after the open mask's components: in the
/// selector a full-height Add with Subtract over Intersect at its right, each
/// `combine_extent` points wide; in the side strip a column of rows
/// `combine_extent` tall each. The side strip's pickers open left of it
/// where `pickers_left`, at a right corner.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct StripTiles {
    pub(super) orientation: MaskStripOrientation,
    pub(super) thumbnail: f32,
    pub(super) component_thumbnail: f32,
    pub(super) new_mask: egui::Vec2,
    pub(super) combine_extent: f32,
    pub(super) card_depth: f32,
    pub(super) min_along: f32,
    pub(super) pickers_left: bool,
}

impl StripTiles {
    /// The size of a card `along` points long in the strip's direction and
    /// as deep across it as every card.
    pub(super) fn card(self, along: f32) -> egui::Vec2 {
        match self.orientation {
            MaskStripOrientation::Horizontal => egui::vec2(along, self.card_depth),
            MaskStripOrientation::Vertical => egui::vec2(self.card_depth, along),
        }
    }

    /// The extent of `size` along the strip.
    pub(super) fn along(self, size: egui::Vec2) -> f32 {
        match self.orientation {
            MaskStripOrientation::Horizontal => size.x,
            MaskStripOrientation::Vertical => size.y,
        }
    }

    /// Where the kind pickers open: below or above a tile in the mask
    /// selector and in a side strip at a left corner, and left of `ui`'s
    /// visible area, over the canvas, in a side strip at a right corner.
    fn picker_edge(self, ui: &Ui) -> Option<f32> {
        (self.orientation == MaskStripOrientation::Vertical && self.pickers_left)
            .then(|| ui.clip_rect().left())
    }
}

/// New mask as a tile starting a mask strip (`strip`), or else as a dashed
/// row.
pub(super) fn new_mask(ui: &mut Ui, strip: Option<StripTiles>, enabled: bool) -> Option<MaskKind> {
    let title = tr("New mask");
    let response = ui
        .add_enabled_ui(enabled, |ui| match strip {
            Some(strip) => new_tile(ui, title, strip),
            None => add_row(ui, title),
        })
        .inner;
    let edge = strip.and_then(|strip| strip.picker_edge(ui));
    show_new_mask_picker(&response, title, edge)
}

/// New mask as the mask list's last row, `height` points tall, opening the
/// kind picker left of `list_edge`, the list's left edge, over the canvas
/// rather than over the list, or below or above the row without one.
pub(super) fn new_mask_row(
    ui: &mut Ui,
    enabled: bool,
    list_edge: Option<f32>,
    height: f32,
) -> Option<MaskKind> {
    let title = tr("New mask");
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            super::list::action_row(ui, title, tr("New"), height)
        })
        .inner;
    show_new_mask_picker(&response, title, list_edge)
}

/// New mask at the start of a mask strip: a rounded tile with a plus
/// (`StripTiles::new_mask`), centred on the strip's cards. Like the
/// cards it shows no caption; `title` is its tooltip and accessible label.
fn new_tile(ui: &mut Ui, title: &str, strip: StripTiles) -> egui::Response {
    let tile = strip.new_mask;
    let (rect, response) =
        ui.allocate_exact_size(strip.card(strip.along(tile)), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
    });
    let visuals = ui.style().interact(&response);
    let tile = moduwu_design::pixel_box(
        egui::Rect::from_center_size(rect.center(), tile),
        ui.pixels_per_point(),
    );
    let painter = ui.painter();
    painter.rect(
        tile,
        moduwu_design::Metrics::of(ui.ctx()).control_radius(),
        visuals.weak_bg_fill,
        visuals.bg_stroke,
        egui::StrokeKind::Inside,
    );
    moduwu_design::Glyph::from(Icon::Plus).paint_in(
        painter,
        tile,
        (tile.size().min_elem() * 0.45).min(18.0),
        visuals.text_color(),
    );
    response.on_hover_text(title)
}

/// The kind picker for New mask: below or above `response`, or left of
/// `list_edge` when the button sits in a list at the canvas's right or
/// beside it.
fn show_new_mask_picker(
    response: &egui::Response,
    title: &str,
    list_edge: Option<f32>,
) -> Option<MaskKind> {
    kind_picker(list_edge)
        .title(title)
        .show_menu(response, mask_kind_tiles)
}

/// A kind picker below or above its button, or left of `list_edge` when the
/// button sits in a list or strip at the canvas's right edge or beside it.
fn kind_picker<'a>(list_edge: Option<f32>) -> moduwu_design::Picker<'a> {
    match list_edge {
        Some(edge) => {
            moduwu_design::Picker::new(KIND_PICKER_MIN_WIDTH, moduwu_design::PickerPlacement::Left)
                .left_of(edge)
        }
        None => moduwu_design::Picker::new(
            KIND_PICKER_MIN_WIDTH,
            moduwu_design::PickerPlacement::BelowOrAbove,
        ),
    }
}

/// The modes a new component combines by, in the order their buttons show.
const COMBINE_MODES: [MaskCombineMode; 3] = [
    MaskCombineMode::Add,
    MaskCombineMode::Subtract,
    MaskCombineMode::Intersect,
];

/// How the buttons that add a component draw. Each always shows its
/// mode's name, so what Add, Subtract and Intersect do reads without a
/// tooltip.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum AddComponentStyle {
    /// Buttons at least `height` points tall, a little apart from the
    /// component rows above: one row of three with each name beside its
    /// glyph or, where that does not fit, under it, and a row each where
    /// neither fits. The mask list.
    Row(f32),
    /// Three buttons of a mask strip (`StripTiles`): in the mask selector
    /// as tall as its cards ([`selector_combine_buttons`]), in the side strip
    /// stacked and as wide as its cards. Each name shows beside its glyph
    /// where all three fit, and glyphs alone otherwise.
    Tiles(StripTiles),
}

/// How a combine button places its name.
#[derive(Clone, Copy, PartialEq)]
enum CombineLabel {
    Beside,
    Under,
    /// The glyph alone, where no name fits; the name stays the tooltip
    /// and accessible label.
    Hidden,
}

/// The space between Add, Subtract and Intersect.
const COMBINE_GAP: f32 = 2.0;

/// Add, Subtract and Intersect, one button each, as main had them: each
/// opens the kind picker for a component combined that way. Returns the
/// picked kind and mode.
pub(super) fn add_component_buttons(
    ui: &mut Ui,
    enabled: bool,
    style: AddComponentStyle,
) -> Option<(MaskKind, MaskCombineMode)> {
    if let AddComponentStyle::Tiles(strip) = style {
        if strip.orientation == MaskStripOrientation::Horizontal {
            return selector_combine_buttons(ui, enabled, strip);
        }
    }
    let mut picker_edge = None;
    let (size, label, height, stacked_rows) = match style {
        AddComponentStyle::Row(height) => {
            ui.add_space(moduwu_design::SPACE_XS);
            let full = ui.available_width();
            let width = ((full - 2.0 * COMBINE_GAP) / 3.0).max(1.0);
            let fits = |label| {
                COMBINE_MODES
                    .iter()
                    .all(|&combine| combine_button_width(ui, combine, label) <= width)
            };
            if fits(CombineLabel::Beside) {
                (
                    egui::vec2(width, height),
                    CombineLabel::Beside,
                    height,
                    false,
                )
            } else if fits(CombineLabel::Under) {
                let height = height.max(stacked_height(ui));
                (
                    egui::vec2(width, height),
                    CombineLabel::Under,
                    height,
                    false,
                )
            } else {
                let size = egui::vec2(full, height);
                (
                    size,
                    CombineLabel::Beside,
                    3.0 * height + 2.0 * COMBINE_GAP,
                    true,
                )
            }
        }
        // The side strip's.
        AddComponentStyle::Tiles(strip) => {
            picker_edge = strip.picker_edge(ui);
            let size = egui::vec2(strip.card_depth, strip.combine_extent);
            let fits = COMBINE_MODES
                .iter()
                .all(|&combine| combine_button_width(ui, combine, CombineLabel::Beside) <= size.x);
            let label = if fits {
                CombineLabel::Beside
            } else {
                CombineLabel::Hidden
            };
            (size, label, 3.0 * size.y + 2.0 * COMBINE_GAP, true)
        }
    };
    let (extent, layout) = if stacked_rows {
        (
            egui::vec2(size.x, height),
            egui::Layout::top_down(egui::Align::Min),
        )
    } else {
        (
            egui::vec2(3.0 * size.x + 2.0 * COMBINE_GAP, height),
            egui::Layout::left_to_right(egui::Align::Center),
        )
    };
    let buttons = ui.allocate_ui_with_layout(extent, layout, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(COMBINE_GAP, COMBINE_GAP);
        let mut picked = None;
        for combine in COMBINE_MODES {
            let button = (combine, size, label);
            picked = add_component_button(ui, enabled, button, picker_edge).or(picked);
        }
        picked
    });
    anchors::mark(ui, Anchor::MaskCombine, buttons.response.rect);
    buttons.inner
}

/// The mask selector's three, as tall as its cards (`strip`): a full-height
/// Add, named under its glyph where the name fits, and at its right Subtract
/// over Intersect as glyphs, as wide as Add.
fn selector_combine_buttons(
    ui: &mut Ui,
    enabled: bool,
    strip: StripTiles,
) -> Option<(MaskKind, MaskCombineMode)> {
    let add = egui::vec2(strip.combine_extent, strip.card_depth);
    let half = egui::vec2(strip.combine_extent, (strip.card_depth - COMBINE_GAP) * 0.5);
    let named = combine_button_width(ui, MaskCombineMode::Add, CombineLabel::Under) <= add.x
        && stacked_height(ui) <= add.y;
    let add_label = if named {
        CombineLabel::Under
    } else {
        CombineLabel::Hidden
    };
    let extent = egui::vec2(add.x + COMBINE_GAP + half.x, strip.card_depth);
    let buttons = ui.allocate_ui_with_layout(
        extent,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(COMBINE_GAP, COMBINE_GAP);
            let button = (MaskCombineMode::Add, add, add_label);
            let mut picked = add_component_button(ui, enabled, button, None);
            ui.allocate_ui_with_layout(
                egui::vec2(half.x, strip.card_depth),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    for combine in [MaskCombineMode::Subtract, MaskCombineMode::Intersect] {
                        let button = (combine, half, CombineLabel::Hidden);
                        picked = add_component_button(ui, enabled, button, None).or(picked);
                    }
                },
            );
            picked
        },
    );
    anchors::mark(ui, Anchor::MaskCombine, buttons.response.rect);
    buttons.inner
}

/// How far the picker's fill leans towards its mode's colour.
const PICKER_TINT: f32 = 0.1;

/// One combine button and the kind picker it opens, left of `picker_edge`
/// where that is given, tinted in the mode's colour. Returns the picked kind
/// and the button's mode.
fn add_component_button(
    ui: &mut Ui,
    enabled: bool,
    (combine, size, label): (MaskCombineMode, egui::Vec2, CombineLabel),
    picker_edge: Option<f32>,
) -> Option<(MaskKind, MaskCombineMode)> {
    let response = ui
        .add_enabled_ui(enabled, |ui| combine_button(ui, combine, size, label))
        .inner;
    let visuals = ui.visuals();
    let color = crate::ui::theme::mask_combine_color(combine, visuals.dark_mode);
    let fill = visuals
        .window_fill
        .lerp_to_gamma(color, PICKER_TINT)
        .to_opaque();
    kind_picker(picker_edge)
        .title(add_component_title(combine))
        .fill(fill)
        .show_menu(&response, mask_kind_tiles)
        .map(|kind| (kind, combine))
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

/// Size of a combine button's glyph, the gap between it and the name and
/// the padding around a button's contents, in points: around a name beside
/// the glyph, and beside and above and below one under it.
const COMBINE_GLYPH: f32 = 16.0;
const COMBINE_GLYPH_GAP: f32 = 6.0;
const COMBINE_STACK_GAP: f32 = 2.0;
const COMBINE_PADDING: f32 = 6.0;
const COMBINE_STACK_SIDE_PADDING: f32 = 2.0;
const COMBINE_STACK_PADDING: f32 = 3.0;

/// The font of a combine button's name: the body's beside the glyph, a
/// smaller one under it.
fn combine_label_font(ui: &Ui, label: CombineLabel) -> egui::FontId {
    match label {
        CombineLabel::Beside => egui::TextStyle::Body.resolve(ui.style()),
        CombineLabel::Under | CombineLabel::Hidden => {
            egui::FontId::proportional(if moduwu_design::Metrics::of(ui.ctx()).phone_layout {
                12.0
            } else {
                11.0
            })
        }
    }
}

fn combine_label_galley(
    ui: &Ui,
    combine: MaskCombineMode,
    label: CombineLabel,
    color: egui::Color32,
) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout_no_wrap(
        tr(combine.label()).to_owned(),
        combine_label_font(ui, label),
        color,
    )
}

/// The width a button for `combine` needs with its name placed by `label`.
fn combine_button_width(ui: &Ui, combine: MaskCombineMode, label: CombineLabel) -> f32 {
    let text = combine_label_galley(ui, combine, label, egui::Color32::PLACEHOLDER).size();
    match label {
        CombineLabel::Beside => COMBINE_GLYPH + COMBINE_GLYPH_GAP + text.x + 2.0 * COMBINE_PADDING,
        CombineLabel::Under => COMBINE_GLYPH.max(text.x) + 2.0 * COMBINE_STACK_SIDE_PADDING,
        CombineLabel::Hidden => COMBINE_GLYPH + 2.0 * COMBINE_STACK_SIDE_PADDING,
    }
}

/// The height a button needs with its name under its glyph.
fn stacked_height(ui: &Ui) -> f32 {
    let text = combine_label_galley(
        ui,
        MaskCombineMode::Add,
        CombineLabel::Under,
        egui::Color32::PLACEHOLDER,
    )
    .size();
    COMBINE_GLYPH + COMBINE_STACK_GAP + text.y + 2.0 * COMBINE_STACK_PADDING
}

/// A button `size` points large that adds a component combined by
/// `combine`: the mode's glyph in its colour, as component rows and strip
/// cards show it, and the mode's name beside or under it, on the secondary
/// buttons' surface.
fn combine_button(
    ui: &mut Ui,
    combine: MaskCombineMode,
    size: egui::Vec2,
    label: CombineLabel,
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
        // On whole pixels and the same size in every button, so their glyphs
        // are centred alike.
        let rect = moduwu_design::pixel_box(rect, ui.pixels_per_point());
        // Filled without an outline, like Moduwu's secondary buttons.
        painter.rect_filled(rect, radius, style.weak_bg_fill);
        if response.has_focus() {
            painter.rect_stroke(
                rect,
                radius,
                visuals.selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        let text_color = if enabled {
            style.text_color()
        } else {
            visuals.weak_text_color()
        };
        let text = combine_label_galley(ui, combine, label, text_color);
        let text_pos = match label {
            CombineLabel::Beside => {
                let content = COMBINE_GLYPH + COMBINE_GLYPH_GAP + text.size().x;
                let left = rect.center().x - content * 0.5;
                Some((
                    egui::pos2(left + COMBINE_GLYPH * 0.5, rect.center().y),
                    egui::pos2(
                        left + COMBINE_GLYPH + COMBINE_GLYPH_GAP,
                        rect.center().y - text.size().y * 0.5,
                    ),
                ))
            }
            CombineLabel::Under => {
                let content = COMBINE_GLYPH + COMBINE_STACK_GAP + text.size().y;
                let top = rect.center().y - content * 0.5;
                Some((
                    egui::pos2(rect.center().x, top + COMBINE_GLYPH * 0.5),
                    egui::pos2(
                        rect.center().x - text.size().x * 0.5,
                        top + COMBINE_GLYPH + COMBINE_STACK_GAP,
                    ),
                ))
            }
            CombineLabel::Hidden => None,
        };
        // Alone, the glyph sits exactly in the middle of the button; over its
        // name, in the middle of its width.
        let place = match (label, text_pos) {
            (CombineLabel::Beside, Some((glyph, _))) => GlyphPlace::At(glyph),
            (_, Some((glyph, _))) => GlyphPlace::In(moduwu_design::pixel_box(
                egui::Rect::from_center_size(glyph, egui::vec2(rect.width(), COMBINE_GLYPH)),
                ui.pixels_per_point(),
            )),
            (_, None) => GlyphPlace::In(rect),
        };
        super::paint_combine_glyph(painter, visuals, place, COMBINE_GLYPH, combine, enabled);
        if let Some((_, text_pos)) = text_pos {
            painter.galley(text_pos, text, text_color);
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

/// The kinds the empty Masks panel shows large ([`mask_start_tiles`]): the
/// ones most local edits start from.
const FEATURED: [MaskKind; 2] = [MaskKind::Subject, MaskKind::Background];

/// Every available kind as a tile, filling the available width: New mask's
/// picker. Returns the clicked kind.
pub(super) fn mask_kind_tiles(ui: &mut Ui) -> Option<MaskKind> {
    kind_tile_groups(ui, false)
}

/// Every available kind as a tile, with [`FEATURED`] leading two to a row
/// and larger: the Masks panel of a photo without masks. Their group shows
/// whole at the Portrait sheet's automatic height. Returns the clicked kind.
pub(super) fn mask_start_tiles(ui: &mut Ui) -> Option<MaskKind> {
    kind_tile_groups(ui, true)
}

/// The kinds by group, each under its heading, as tiles filling the
/// available width; `featured` draws [`FEATURED`] larger, two to a row,
/// before the rest of their group. An experimental kind carries a flask
/// badge. Returns the clicked kind.
fn kind_tile_groups(ui: &mut Ui, featured: bool) -> Option<MaskKind> {
    let gap = moduwu_design::SPACE_SM;
    ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
    let touch = moduwu_design::Metrics::of(ui.ctx()).touch_layout;
    let mut picked = None;
    let size = TileSize {
        height: if touch { 64.0 } else { 62.0 },
        icon: 20.0,
        label: 11.0,
    };
    let large = TileSize {
        height: if touch { 96.0 } else { 88.0 },
        icon: 30.0,
        label: 13.0,
    };
    // Under the large tiles, rows of three fill the width as most groups
    // do: three kinds remain beside Subject and Background.
    let columns = picker_columns(ui.available_width());
    let per_row = if featured { columns.min(3) } else { columns };
    let width = moduwu_design::tile_width(ui, per_row);
    for (label, kinds) in GROUPS {
        let (large_kinds, kinds): (Vec<_>, Vec<_>) = kinds
            .iter()
            .copied()
            .filter(|kind| kind.is_available())
            .partition(|kind| featured && FEATURED.contains(kind));
        if large_kinds.is_empty() && kinds.is_empty() {
            continue;
        }
        moduwu_design::picker_heading(ui, tr(label));
        if !large_kinds.is_empty() {
            let large_width = moduwu_design::tile_width(ui, FEATURED.len());
            ui.horizontal(|ui| {
                for &kind in &large_kinds {
                    if ui.add(kind_tile(kind, large, large_width)).clicked() {
                        picked = Some(kind);
                    }
                }
            });
        }
        for row in kinds.chunks(per_row) {
            ui.horizontal(|ui| {
                for &kind in row {
                    if ui.add(kind_tile(kind, size, width)).clicked() {
                        picked = Some(kind);
                    }
                }
            });
        }
        if !large_kinds.is_empty() {
            crate::ui::sheet_reveal::reveal_to(ui, ui.min_rect().bottom());
        }
    }
    picked
}

/// A kind's tile, `size` large and `width` points wide, with the flask badge
/// of an experimental kind and the feature popup of a kind that has one.
fn kind_tile(kind: MaskKind, size: TileSize, width: f32) -> impl egui::Widget {
    move |ui: &mut Ui| {
        let mut tile = IconTile::new(mask_kind_icon(kind), tr(mask_kind_tile_label(kind)))
            .size(size)
            .wrap()
            .width(width);
        if kind.is_experimental() {
            tile = tile.badge(bold::FLASK);
        }
        let response = ui.add(tile);
        match mask_kind_explainer(kind) {
            Some(explainer) => explain(ui, response, || explainer),
            None if kind.is_experimental() => response.on_hover_text(tr("Experimental")),
            None => response,
        }
    }
}

/// The feature popup of the kinds whose use the photo does not show: what
/// to do on the photo, with a clip of it.
fn mask_kind_explainer(kind: MaskKind) -> Option<Explainer> {
    let (title, body, clip): (_, _, &'static [u8]) = match kind {
        MaskKind::Object => (
            tr("Object mask"),
            tr("Paint roughly over the object you want to select. \
                 CalibRaw finds its outline; paint again to include more of it."),
            include_bytes!("../../../../assets/guide/object-mask.webp"),
        ),
        MaskKind::DepthRange => (
            tr("Depth range"),
            tr("Drag the solid handles to set Near and Far, the ends of the depth range. \
                 Drag the hollow handles to feather each end."),
            include_bytes!("../../../../assets/guide/depth-range.webp"),
        ),
        MaskKind::Path => (
            tr("Freeform mask"),
            tr("Click to add points around the subject; the outline closes itself. \
                 Drag while adding a point to curve its edge, then drag its handles to reshape it."),
            include_bytes!("../../../../assets/guide/path-mask.webp"),
        ),
        MaskKind::ColorRange => (
            tr("Color range mask"),
            tr("Click or drag on the photo to sample a color. \
                 Then use Tolerance to widen or narrow the selection, and Grow to expand or shrink it."),
            include_bytes!("../../../../assets/guide/color-range-mask.webp"),
        ),
        MaskKind::LuminanceRange => (
            tr("Luminance range mask"),
            tr("Drag the solid handles to set the luminance range, the darkest and brightest tones selected. \
                 Drag the hollow handles to feather each end."),
            include_bytes!("../../../../assets/guide/luminance-range-mask.webp"),
        ),
        _ => return None,
    };
    Some(
        Explainer::new(title, mask_kind_icon(kind))
            .body(Some(body))
            .note(kind.is_experimental().then(|| tr("Experimental")))
            .clip(clip),
    )
}
