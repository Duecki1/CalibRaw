//! The on-screen keyboard of phones and tablets, where the app shows it
//! itself ([`crate::platform::Platform::set_soft_keyboard`]).
//!
//! It follows the focus. egui asks for a keyboard only while the focused field
//! is visible, but the keyboard makes the panels shorter: a field it pushed
//! out of view closed it, came back into view and opened it again, without
//! end. [`SoftKeyboardFocus`] keeps the keyboard until the field loses the
//! focus, and scrolls the field into what the keyboard leaves of its panel.

use crate::platform::SoftKeyboard;
use eframe::egui;

/// How long the edited field is kept in view after the keyboard moved, in
/// seconds: longer than Portrait's sheet takes to settle above it.
const REVEAL_SECONDS: f64 = 0.6;
/// Passes from one request to scroll to the next. egui 0.36 draws the content
/// at its new place two passes after a request (`ScrollArea` places it before
/// it moves to the target), and one made in between moves it twice as far:
/// where a field barely fits, back and forth without coming to rest.
const SCROLL_PASSES: u64 = 3;
/// The height a panel keeps for its scrolling controls above an on-screen
/// keyboard: a row with a field, clear of the fades it is scrolled in between.
pub(crate) const FIELD_ROOM: f32 = 48.0 + 2.0 * moduwu_design::SCROLL_FADE_REACH;

/// The text field being edited, and what was last asked of the keyboard.
#[derive(Default)]
pub(crate) struct SoftKeyboardFocus {
    field: Option<egui::Id>,
    keyboard: SoftKeyboard,
    /// The field lost the focus in the last pass.
    leaving: bool,
    /// Height the keyboard covered in the last pass, in points.
    covered: f32,
    /// When the field stops being scrolled into view, in egui's time.
    reveal_until: f64,
    /// The first pass to ask for the next scroll in.
    next_scroll: u64,
}

impl SoftKeyboardFocus {
    /// Runs after the views, with the height the keyboard covers now. Returns
    /// what to ask of the keyboard, if anything.
    pub(crate) fn end_frame(&mut self, ctx: &egui::Context, covered: f32) -> Option<SoftKeyboard> {
        let focused = ctx.memory(|memory| memory.focused());
        // A text field sets `ime` while it has the focus, unless it is
        // read-only or out of view. A slider dragged in the same pass has
        // taken the focus from it since.
        let editing = ctx.text_edit_focused() && ctx.output(|output| output.ime.is_some());
        let field = focused.filter(|id| editing || self.field == Some(*id));

        // A tapped number field has the focus a pass before it is a text
        // field: wait for it, or the keyboard closes and opens again.
        if field.is_none() && self.field.is_some() && !self.leaving {
            self.leaving = true;
            ctx.request_repaint();
            return None;
        }
        self.leaving = false;

        let moved = field != self.field;
        self.field = field;
        self.reveal(ctx, moved, covered);

        let keyboard = match field {
            None => SoftKeyboard::Hidden,
            Some(id) if is_number_field(ctx, id) => SoftKeyboard::Number,
            Some(_) => SoftKeyboard::Text,
        };
        let changed = keyboard != self.keyboard;
        self.keyboard = keyboard;
        // A click that leaves the field its focus was on it, which brings back
        // a keyboard the user closed.
        let asked = field.is_some() && (moved || ctx.input(|input| input.pointer.any_click()));
        (changed || asked).then_some(keyboard)
    }

    /// Scrolls the field into view while the keyboard and the panels above it
    /// find their place, until the user scrolls.
    fn reveal(&mut self, ctx: &egui::Context, field_moved: bool, covered: f32) {
        let keyboard_moved = covered != self.covered;
        self.covered = covered;
        let Some(field) = self.field.filter(|_| covered > 0.0) else {
            self.reveal_until = 0.0;
            return;
        };
        let (now, touched) = ctx.input(|input| {
            let scrolled = input.smooth_scroll_delta() != egui::Vec2::ZERO;
            (input.time, input.pointer.any_down() || scrolled)
        });
        if keyboard_moved || field_moved {
            self.reveal_until = now + REVEAL_SECONDS;
        } else if touched {
            self.reveal_until = 0.0;
        }
        if now < self.reveal_until {
            let pass = ctx.cumulative_pass_nr();
            if pass >= self.next_scroll {
                self.next_scroll = pass + SCROLL_PASSES;
                moduwu_design::request_scroll_into_view(ctx, field, None);
            }
            ctx.request_repaint();
        }
    }
}

fn number_field_id() -> egui::Id {
    egui::Id::new("soft-keyboard-number-field")
}

/// Whether the edited `field` takes a number: one of [`add_number_field`], or
/// the field of Moduwu's value dialog.
fn is_number_field(ctx: &egui::Context, field: egui::Id) -> bool {
    moduwu_design::numeric_keyboard_requested(ctx)
        || ctx.data(|data| data.get_temp::<egui::Id>(number_field_id())) == Some(field)
}

/// Adds a [`moduwu_design::NumberField`] that opens the keyboard's number
/// layout.
pub(crate) fn add_number_field<Num: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    field: moduwu_design::NumberField<'_, Num>,
) -> egui::Response {
    let response = ui.add(field);
    if response.has_focus() {
        ui.data_mut(|data| data.insert_temp(number_field_id(), response.id));
    }
    response
}

/// The part of a panel at `rect` the on-screen keyboard leaves free.
pub(crate) fn above_keyboard(ctx: &egui::Context, rect: egui::Rect) -> egui::Rect {
    let bottom = moduwu_design::unobscured_content_rect(ctx).bottom();
    // The navigation bar below a panel is measured without egui's rounding.
    if rect.bottom() - bottom < 1.0 {
        return rect;
    }
    rect.with_max_y(bottom.max(rect.top()))
}
