//! What the Portrait tool sheet's automatic height shows of the open tab's
//! controls.
//!
//! Each tab and section sets its own automatic height: the controls a section
//! draws as usual, and where a block of them must show whole, such as
//! Grading's wheel, it marks the block's end with [`reveal_to`]. An added
//! effect's card shows its first [`CARD_SLIDERS`] sliders and every other
//! control above them ([`count_sliders`]). A section that marks nothing, such
//! as a mask's properties, keeps the sheet's default height. The sheet measures
//! its controls between [`begin`] and [`finish`] and sizes the automatic
//! height from the frame before ([`measured`]), so a switched tab takes its
//! height a frame late and the sheet animates there. A sheet the user sized
//! ([`crate::ui::develop_viewport::SheetSize::Custom`]) keeps its height.

use eframe::egui;

/// Space kept below a revealed block, so it does not end on the sheet's edge.
const REVEAL_GAP: f32 = moduwu_design::SPACE_SM;
/// The sliders of a counted card the automatic height shows, as many as
/// Edit's.
const CARD_SLIDERS: u8 = 3;

/// The measurement of the frame being drawn.
#[derive(Clone, Copy, Debug)]
struct Measuring {
    /// The sheet's layer. Controls the sheet draws over the photo, such as a
    /// brush's quick controls, are on layers of their own and do not count.
    layer: egui::LayerId,
    /// Where the sheet's controls start on screen, scroll offset included.
    origin: f32,
    /// Height the sheet keeps below its scrolling controls, such as Export's
    /// pinned actions.
    below: f32,
    /// How far below `origin` the automatic height reaches, if a block was
    /// marked.
    end: Option<f32>,
    /// The sliders a counted card still shows before the automatic height
    /// ends; `None` while no card is counted.
    sliders_left: Option<u8>,
}

/// What the last finished frame measured: the height of the sheet's controls
/// the automatic height shows, what it keeps below them included, or `None`
/// for the default.
#[derive(Clone, Copy, Debug)]
struct Measured(Option<f32>);

fn measuring_id() -> egui::Id {
    egui::Id::new("portrait-sheet-reveal")
}

fn measured_id() -> egui::Id {
    measuring_id().with("measured")
}

/// Starts measuring the sheet's controls, which start at the top of `ui`,
/// the sheet's scrolling content, and scroll above a part `below` points
/// tall. The content calls it before drawing the open tab.
pub(crate) fn begin(ui: &egui::Ui, below: f32) {
    let measuring = Measuring {
        layer: ui.layer_id(),
        origin: ui.max_rect().top(),
        below,
        end: None,
        sliders_left: None,
    };
    ui.ctx()
        .data_mut(|data| data.insert_temp(measuring_id(), measuring));
}

/// Asks the automatic height to show the sheet's controls down to `bottom`
/// on screen, and the gap below. The lowest mark of a frame counts. Outside the
/// Portrait sheet, such as in the docked panel, it does nothing.
pub(crate) fn reveal_to(ui: &egui::Ui, bottom: f32) {
    update(ui, |measuring| {
        let end = bottom - measuring.origin + REVEAL_GAP + measuring.below;
        measuring.end = Some(measuring.end.map_or(end, |marked| marked.max(end)));
    });
}

/// Starts counting the sliders of a card, such as an added effect's: the
/// automatic height shows the card down to its [`CARD_SLIDERS`]th slider,
/// with the dropdowns, choices and other controls between them.
/// [`end_count`] ends the card.
pub(crate) fn count_sliders(ui: &egui::Ui) {
    update(ui, |measuring| measuring.sliders_left = Some(CARD_SLIDERS));
}

/// A slider row of a counted card ([`count_sliders`]) ends at `bottom` on
/// screen. The slider widgets call it, so a card needs no marks of its own.
pub(crate) fn slider_shown(ui: &egui::Ui, bottom: f32) {
    let reached = ui.ctx().data_mut(|data| {
        let mut measuring = data
            .get_temp::<Measuring>(measuring_id())
            .filter(|measuring| measuring.layer == ui.layer_id())?;
        let left = measuring.sliders_left?.saturating_sub(1);
        measuring.sliders_left = (left > 0).then_some(left);
        data.insert_temp(measuring_id(), measuring);
        (left == 0).then_some(())
    });
    if reached.is_some() {
        reveal_to(ui, bottom);
    }
}

/// Ends the counted card, which ends at `bottom` on screen: a card with
/// fewer sliders than [`CARD_SLIDERS`] shows whole.
pub(crate) fn end_count(ui: &egui::Ui, bottom: f32) {
    let short = ui.ctx().data_mut(|data| {
        let mut measuring = data
            .get_temp::<Measuring>(measuring_id())
            .filter(|measuring| measuring.layer == ui.layer_id())?;
        let counting = measuring.sliders_left.take();
        data.insert_temp(measuring_id(), measuring);
        counting
    });
    if short.is_some() {
        reveal_to(ui, bottom);
    }
}

/// Changes this frame's measurement, if the sheet is measuring and `ui` is
/// on its layer.
fn update(ui: &egui::Ui, change: impl FnOnce(&mut Measuring)) {
    ui.ctx().data_mut(|data| {
        let measuring = data
            .get_temp::<Measuring>(measuring_id())
            .filter(|measuring| measuring.layer == ui.layer_id());
        if let Some(mut measuring) = measuring {
            change(&mut measuring);
            data.insert_temp(measuring_id(), measuring);
        }
    });
}

/// Ends this frame's measurement, which the sheet reads in the next one.
pub(crate) fn finish(ctx: &egui::Context) {
    let changed = ctx.data_mut(|data| {
        let end = data
            .get_temp::<Measuring>(measuring_id())
            .and_then(|measuring| measuring.end);
        data.remove::<Measuring>(measuring_id());
        let last = data.get_temp::<Measured>(measured_id());
        data.insert_temp(measured_id(), Measured(end));
        // Scrolling moves the controls and their marks alike, but rounding
        // can still differ by a fraction of a point.
        last.is_none_or(|Measured(last)| match (last, end) {
            (Some(last), Some(end)) => (last - end).abs() > 0.5,
            (last, end) => last.is_some() != end.is_some(),
        })
    });
    if changed {
        // The sheet follows in the next frame.
        ctx.request_repaint();
    }
}

/// The height of the controls the automatic height shows, as the last frame
/// measured them; `None` where the open tab keeps the default.
pub(crate) fn measured(ctx: &egui::Context) -> Option<f32> {
    ctx.data(|data| data.get_temp::<Measured>(measured_id()))
        .and_then(|Measured(end)| end)
}
