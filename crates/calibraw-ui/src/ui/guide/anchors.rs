//! Where the things a tutorial points at are on screen. Views mark what they
//! draw with one line; the tutorial overlay looks the marks up at the end of
//! the frame. Marking costs nothing unless the app asked for marks
//! ([`begin_frame`]).

use eframe::egui::{self, Rect, Ui};

/// Something a tutorial page can point at, named for what it is rather than
/// where a layout puts it: the tool rail and Portrait's bottom navigation
/// are both [`Anchor::ToolNavigation`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Anchor {
    /// The folder column, or the button that opens it.
    LibraryFolders,
    /// The thumbnail grid, marked only while it shows thumbnails.
    LibraryGrid,
    /// Search, Size and Sort & filter.
    LibraryFind,
    /// The button that opens Quick preview.
    LibraryQuickPreview,
    /// The menu that opens Quick preview where the header has no room for its
    /// button.
    LibraryQuickPreviewMenu,
    /// The top bar's Library and Develop switch.
    AppTabs,
    /// The photo on the Develop canvas.
    Photo,
    /// The tool rail, or Portrait's bottom navigation.
    ToolNavigation,
    /// Undo and Redo.
    History,
    Compare,
    /// The top bar's Export, which opens the Export panel.
    ExportButton,
    Histogram,
    /// Edit's sections: the panel's cards, or Portrait's section tabs.
    Adjustments,
    AddEffect,
    /// The presets and New preset.
    Presets,
    CropAspect,
    CropStraighten,
    CropTransform,
    /// The mask kinds offered when there is no mask yet.
    MaskKinds,
    /// The mask list, strip or selector.
    MaskList,
    /// The selected mask's Add, Subtract and Intersect.
    MaskCombine,
    /// The selected mask's row or card, which a right-click or a long press
    /// opens the menu of.
    MaskMenu,
    /// The selected mask's controls.
    MaskAdjustments,
    /// Remove, Clone and Heal.
    RetouchTools,
    RetouchBrush,
    ExportFile,
    /// Watermark, Frame and Carousel.
    ExportExtras,
    /// The Export panel's own Export button.
    ExportAction,
}

impl Anchor {
    const COUNT: usize = Self::ExportAction as usize + 1;

    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// A mark: the rect drawn, the clip it was drawn in and the pass it was
/// drawn in.
#[derive(Clone, Copy, Debug)]
struct Marked {
    rect: Rect,
    clip: Rect,
    pass: u64,
}

#[derive(Clone, Debug, Default)]
struct Registry {
    marking: bool,
    /// The anchors the shown tutorial page points at, as [`Anchor::bit`]s.
    wanted: u32,
    marks: [Option<Marked>; Anchor::COUNT],
}

fn registry_id() -> egui::Id {
    egui::Id::new("guide-anchors")
}

/// Turns marking on or off for this frame, and says which anchors the
/// tutorial page shown points at: their views scroll them into view when they
/// mark them. Call it before any view draws.
pub(crate) fn begin_frame(
    ctx: &egui::Context,
    marking: bool,
    wanted: impl IntoIterator<Item = Anchor>,
) {
    let wanted = wanted
        .into_iter()
        .fold(0, |bits, anchor| bits | anchor.bit());
    ctx.data_mut(|data| {
        let registry = data.get_temp_mut_or_default::<Registry>(registry_id());
        registry.marking = marking;
        registry.wanted = wanted;
    });
}

/// Marks `rect`, drawn in `ui`, as `anchor`. A wanted anchor that is not
/// wholly inside the clip rect asks the scroll area around it to show it:
/// whole where it fits, else its top, unless part of it shows already.
pub(crate) fn mark(ui: &Ui, anchor: Anchor, rect: Rect) {
    if ui.is_sizing_pass() {
        return;
    }
    let clip = ui.clip_rect();
    if !record(ui.ctx(), anchor, rect, clip) || clip.contains_rect(rect) {
        return;
    }
    if rect.width() <= clip.width() && rect.height() <= clip.height() {
        ui.scroll_to_rect(rect, None);
    } else if !clip.intersects(rect) {
        ui.scroll_to_rect(rect, Some(egui::Align::Min));
    }
}

/// Marks what `ui` drew since its cursor was at `top`, across its width.
pub(crate) fn mark_block(ui: &Ui, anchor: Anchor, top: f32) {
    let bottom = ui.min_rect().bottom().max(top);
    mark(
        ui,
        anchor,
        Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=bottom),
    );
}

/// Marks `rect` as `anchor`, already clipped to where it shows.
pub(crate) fn mark_rect(ctx: &egui::Context, anchor: Anchor, rect: Rect) {
    record(ctx, anchor, rect, rect);
}

/// Records a mark; returns whether the anchor is wanted.
fn record(ctx: &egui::Context, anchor: Anchor, rect: Rect, clip: Rect) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|data| {
        let registry = data.get_temp_mut_or_default::<Registry>(registry_id());
        if !registry.marking || !rect.is_positive() {
            return false;
        }
        let entry = &mut registry.marks[anchor as usize];
        *entry = Some(match *entry {
            // Marked twice in one pass: the parts of one anchor.
            Some(marked) if marked.pass == pass => Marked {
                rect: marked.rect.union(rect),
                clip: marked.clip.union(clip),
                pass,
            },
            _ => Marked { rect, clip, pass },
        });
        registry.wanted & anchor.bit() != 0
    })
}

/// The mark of `anchor` from this pass or the one before, if it has one.
fn lookup(ctx: &egui::Context, anchor: Anchor) -> Option<Marked> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|data| {
        data.get_temp::<Registry>(registry_id())
            .and_then(|registry| registry.marks[anchor as usize])
    })
    .filter(|marked| marked.pass + 1 >= pass)
}

/// Whether a view drew `anchor` this pass or the one before.
pub(crate) fn marked(ctx: &egui::Context, anchor: Anchor) -> bool {
    lookup(ctx, anchor).is_some()
}

/// The part of `anchor` that shows, if a view drew it this pass or the one
/// before and any of it is inside its clip.
pub(crate) fn shown(ctx: &egui::Context, anchor: Anchor) -> Option<Rect> {
    lookup(ctx, anchor)
        .map(|marked| marked.rect.intersect(marked.clip))
        .filter(|rect| rect.is_positive())
}
