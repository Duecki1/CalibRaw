use super::*;
use crate::app::MaskStripEdit;
use crate::i18n::tr;

/// What the badge on the card a drag carries shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardBadge {
    /// A group card: how many sub-masks the group has.
    Count(usize),
    /// The first sub-mask, which the others combine with.
    Base,
    /// A later sub-mask: how it combines with the ones before it.
    Combine(MaskCombineMode),
}

impl CardBadge {
    fn of_component(component_index: usize, combine: MaskCombineMode) -> Self {
        if component_index == 0 {
            Self::Base
        } else {
            Self::Combine(combine)
        }
    }
}

/// The Phosphor glyph for how a component combines: two overlapping
/// squares, united, cut or intersected, as image editors draw selection
/// modes and main drew them.
fn combine_glyph(combine: MaskCombineMode) -> &'static str {
    use egui_phosphor::bold;
    match combine {
        MaskCombineMode::Add => bold::UNITE_SQUARE,
        MaskCombineMode::Subtract => bold::SUBTRACT_SQUARE,
        MaskCombineMode::Intersect => bold::INTERSECT_SQUARE,
    }
}

/// How a component `combine`s, as its glyph `size` points large at `center`
/// in the mode's colour, the way every mask control shows it: component
/// rows, strip cards and the buttons that add a component. Weaker while
/// the component is not `enabled`.
fn paint_combine_glyph(
    painter: &egui::Painter,
    visuals: &egui::Visuals,
    place: moduwu_design::GlyphPlace,
    size: f32,
    combine: MaskCombineMode,
    enabled: bool,
) {
    let color = crate::ui::theme::mask_combine_color(combine, visuals.dark_mode);
    let color = if enabled {
        color
    } else {
        color.gamma_multiply(0.4)
    };
    place.paint(
        painter,
        combine_glyph(combine),
        egui::FontId::proportional(size),
        color,
    );
}

/// Paint a badge at the bottom-right corner of the dragged card's
/// thumbnail. A combine badge is a white Venn glyph on the mode's colour,
/// matching the glyphs on the rows and strip cards.
fn paint_card_badge(
    painter: &egui::Painter,
    visuals: &egui::Visuals,
    image_rect: egui::Rect,
    badge: CardBadge,
    card_size: MaskCardSize,
) {
    let (font_size, badge_height, horizontal_padding) = card_size.badge_metrics();
    let text = match badge {
        CardBadge::Count(count) => count.to_string(),
        CardBadge::Base => tr("BASE").to_owned(),
        CardBadge::Combine(combine) => {
            let size = egui::vec2(badge_height + 6.0, badge_height);
            // On whole pixels, so the glyph sits exactly in the middle of it.
            let rect = moduwu_design::pixel_box(
                egui::Rect::from_min_size(image_rect.right_bottom() - size, size),
                painter.pixels_per_point(),
            );
            let fill = crate::ui::theme::mask_combine_color(combine, visuals.dark_mode);
            painter.rect_filled(rect, 4.0, fill);
            moduwu_design::Glyph::from(combine_glyph(combine)).paint_in(
                painter,
                rect,
                badge_height - 4.0,
                egui::Color32::WHITE,
            );
            return;
        }
    };
    let size = egui::vec2(
        (text.chars().count() as f32 * font_size * 0.62 + horizontal_padding)
            .max(badge_height + 2.0),
        badge_height,
    );
    let rect = egui::Rect::from_min_size(image_rect.right_bottom() - size, size);
    painter.rect_filled(
        rect,
        4.0,
        visuals.widgets.active.bg_fill.gamma_multiply(0.92),
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(font_size),
        visuals.widgets.active.fg_stroke.color,
    );
}

/// Touch drags scroll the strip in a `touch` layout, except while they carry
/// a card: then the drag moves the card and the strip scrolls at its ends.
fn mask_strip_scroll_source(touch: bool, dragging_card: bool) -> egui::scroll_area::ScrollSource {
    let source = if touch {
        egui::scroll_area::ScrollSource::ALL
    } else {
        egui::scroll_area::ScrollSource::default()
    };
    if dragging_card {
        egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..source
        }
    } else {
        source
    }
}

#[derive(Clone, Debug)]
enum MaskRenameTarget {
    Group(usize),
    Component {
        mask_index: usize,
        component_index: usize,
    },
}

#[derive(Clone, Debug)]
struct MaskRenameDialog {
    target: MaskRenameTarget,
    name: String,
    focus_requested: bool,
}

#[derive(Clone, Debug)]
enum MaskDeleteTarget {
    Group(usize),
    Component {
        mask_index: usize,
        component_index: usize,
    },
}

#[derive(Clone, Debug)]
struct MaskDeleteDialog {
    target: MaskDeleteTarget,
    name: String,
}

/// The card a strip drag carries. A drag moves either a group or a sub-mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StripDragSource {
    Group(usize),
    Component {
        mask_index: usize,
        component_index: usize,
    },
}

/// Where a released drag lands, as insertion indices before the move. A
/// group drag only targets groups and a sub-mask drag only sub-masks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StripDropTarget {
    /// Insertion index in the stack.
    Group(usize),
    Component {
        mask_index: usize,
        insert: usize,
    },
}

#[derive(Clone)]
struct StripDragState {
    source: StripDragSource,
    source_texture: Option<egui::TextureHandle>,
    source_name: String,
    source_badge: CardBadge,
    source_enabled: bool,
    /// The group a dragged sub-mask rests on, to open it after a delay.
    hover_group: Option<(usize, std::time::Instant)>,
    drop_target: Option<StripDropTarget>,
    target_loss_started: Option<std::time::Instant>,
}

impl StripDragState {
    fn card_size(&self) -> MaskCardSize {
        match self.source {
            StripDragSource::Group(_) => MaskCardSize::Group,
            StripDragSource::Component { .. } => MaskCardSize::Submask,
        }
    }
}

/// Requests collected while drawing the mask strip; the strip turns them
/// into `MaskStripActions` after the cards.
#[derive(Default)]
struct MaskStripRequests {
    edits: Vec<MaskStripEdit>,
    select_mask: Option<usize>,
    select_component: Option<usize>,
    new_mask: Option<MaskKind>,
    add_component: Option<(MaskKind, MaskCombineMode)>,
    duplicate_mask: Option<(usize, bool)>,
    paste_mask: Option<usize>,
    /// Export this mask as an image.
    export_mask: Option<usize>,
    duplicate_component: Option<(usize, usize, bool)>,
    paste_component: Option<(usize, usize)>,
    /// The selected component was tapped again in the mask selector: show
    /// its settings in the Mask tab.
    open_component_settings: bool,
}

/// The sub-mask a context menu acts on and what it allows.
#[derive(Clone, Copy)]
struct SubmaskMenu {
    mask_index: usize,
    component_index: usize,
    can_delete: bool,
    can_add_component: bool,
}

mod adjustments;
mod details;
mod kind_picker;
pub(in crate::ui::sidebar) use kind_picker::picker_columns;
mod list;
pub(in crate::ui::sidebar) use list::{PhotoSurface, CONTROL_GAP, LIST_INSET};
mod menus;
mod properties;
mod quick_controls;
mod strip;
mod thumbnails;
