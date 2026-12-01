//! The Portrait sheet's pinned section header. The sheet keeps the open
//! section's header (reset, menu, switch) in a row right below its handle,
//! which shares the row's top, so the header stays in place while the
//! section's controls scroll and the sheet needs no separate handle strip.
//!
//! The sheet offers the row each frame ([`Sidebar::offer_sheet_header`])
//! before it draws the controls; the first section header drawn with
//! [`Sidebar::section_header`] takes it, on the sheet's own layer, and any
//! later one stays in place. The sheet withdraws the offer once its controls
//! are drawn ([`Sidebar::withdraw_sheet_header`]).

use super::*;
use eframe::egui::Rect;

/// The row the sheet offers this frame.
#[derive(Clone, Copy, Debug)]
struct Slot {
    /// The row's vertical extent on screen; a header spans the width of the
    /// controls below it, so it lines up with their values.
    rows: egui::Rangef,
    /// What of the row the sheet shows: it may be folded over it.
    clip: Rect,
    /// Whether the header shows the section's title: not while the selected
    /// tab's label already names it.
    titled: bool,
    taken: bool,
    /// The row was tapped outside its controls.
    tapped: bool,
}

fn slot_id() -> egui::Id {
    egui::Id::new("portrait-sheet-section-header")
}

impl Sidebar {
    /// Whether the open tool's sheet shows a section header, which the sheet
    /// pins below its handle: every section of Edit, and every section of a
    /// selected mask, its components led by the mask's menu and eye.
    pub(crate) fn sheet_has_section_header(app: &CalibRawApp) -> bool {
        match app.ui.sidebar_tab {
            SidebarTab::Adjustments => true,
            SidebarTab::Masks => app.masks.stack.selected_mask.is_some(),
            SidebarTab::Presets
            | SidebarTab::Crop
            | SidebarTab::Inpainting
            | SidebarTab::Export
            | SidebarTab::Info => false,
        }
    }

    /// Offers the sheet's header row, `rows` tall on screen and shown within
    /// `clip`, to the first section header drawn this frame. `titled` keeps
    /// the section's title in it.
    pub(crate) fn offer_sheet_header(
        ctx: &egui::Context,
        rows: egui::Rangef,
        clip: Rect,
        titled: bool,
    ) {
        let slot = Slot {
            rows,
            clip,
            titled,
            taken: false,
            tapped: false,
        };
        ctx.data_mut(|data| data.insert_temp(slot_id(), slot));
    }

    /// Ends this frame's offer. Returns whether a header took the row and
    /// whether the row was tapped outside the header's controls, which the
    /// sheet treats as a tap on its handle.
    pub(crate) fn withdraw_sheet_header(ctx: &egui::Context) -> (bool, bool) {
        ctx.data_mut(|data| {
            let slot = data.get_temp::<Slot>(slot_id());
            data.remove::<Slot>(slot_id());
            slot
        })
        .map_or((false, false), |slot| (slot.taken, slot.tapped))
    }

    /// Whether the sheet offers its pinned header row to a section header
    /// still to be drawn this frame. A tool panel that draws its own title,
    /// such as a side sheet, offers none.
    pub(super) fn sheet_header_offered(ctx: &egui::Context) -> bool {
        ctx.data(|data| data.get_temp::<Slot>(slot_id()))
            .is_some_and(|slot| !slot.taken)
    }

    /// A section's header row, drawn by `add` given whether to show the
    /// title; `add` returns its result and whether the row was clicked
    /// outside its controls. Drawn in the sheet's pinned row while one is
    /// offered and free, otherwise in place.
    pub(super) fn section_header<R>(
        ui: &mut Ui,
        add: impl FnOnce(&mut Ui, bool) -> (R, bool),
    ) -> R {
        let offered = ui
            .ctx()
            .data(|data| data.get_temp::<Slot>(slot_id()))
            .filter(|slot| !slot.taken);
        let Some(mut slot) = offered else {
            return ui.horizontal(|ui| add(ui, true).0).inner;
        };
        let rect = Rect::from_x_y_ranges(ui.max_rect().x_range(), slot.rows);
        let mut header = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        header.set_clip_rect(slot.clip.intersect(rect));
        let (result, tapped) = add(&mut header, slot.titled);
        slot.taken = true;
        slot.tapped = tapped;
        ui.ctx().data_mut(|data| data.insert_temp(slot_id(), slot));
        result
    }
}
