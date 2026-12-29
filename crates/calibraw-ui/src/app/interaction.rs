//! Whether the user is in the middle of a gesture, which background work waits
//! for or settles after: the editor saves and records history between
//! gestures, and renders the idle full-resolution preview after them.

use super::{egui, CalibRawApp};

impl CalibRawApp {
    /// The edit is still changing, so history and autosave wait: a gesture, an
    /// arrow key held on a focused control, or a text or number field being
    /// typed in. A control that only has the focus does not hold them, as
    /// text fields, sliders, and buttons used from the keyboard or a screen
    /// reader, keep the focus after the edit. Nor does a finger or key that
    /// was down as the window went away, whose release never arrives.
    pub(crate) fn edit_in_progress(&self, ctx: &egui::Context) -> bool {
        !self.window_away()
            && (pointer_engaged(ctx) || focused_control_stepped(ctx) || self.typing(ctx))
    }

    /// Whether a field has the focus and text was typed since the last press.
    pub(crate) fn typing(&self, ctx: &egui::Context) -> bool {
        self.persistence.typed && ctx.text_edit_focused()
    }

    /// Follows the typing in a text or number field, whose edits make one undo
    /// step. A press ends it, as it moves the caret or starts another edit,
    /// and so does leaving the window. Runs before anything in the frame edits.
    pub(super) fn follow_typing(&mut self, ctx: &egui::Context) {
        let (typed, ended) = ctx.input(|input| {
            (
                input.events.iter().any(types_text),
                input.pointer.any_pressed() || !input.focused,
            )
        });
        if ended && self.persistence.typed {
            self.commit_edit_history_now();
        }
        let typed = typed || self.persistence.typed && !ended;
        self.persistence.typed = typed && ctx.text_edit_focused();
    }
}

/// Whether `event` changes the text of the focused field. The undo keys do not
/// count, as they are not for the field unless something was typed before.
fn types_text(event: &egui::Event) -> bool {
    use egui::{Event, ImeEvent, Key};
    match event {
        Event::Text(_) | Event::Paste(_) | Event::Cut => true,
        // Input methods also send these empty, with nothing being composed.
        Event::Ime(ImeEvent::Preedit { text, .. } | ImeEvent::Commit(text)) => !text.is_empty(),
        Event::Ime(ImeEvent::DeleteSurrounding { .. }) => true,
        Event::Key { key, pressed, .. } => {
            *pressed && matches!(key, Key::Backspace | Key::Delete | Key::Enter)
        }
        _ => false,
    }
}

/// A pointer button or a touch is down: a drag, a press or a resting finger.
pub(crate) fn pointer_engaged(ctx: &egui::Context) -> bool {
    ctx.input(|input| input.pointer.any_down() || input.any_touches())
}

/// A widget is being dragged: a slider, a curve point, a wheel. A press that
/// has not moved yet is a click, not a drag.
pub(crate) fn control_dragged(ctx: &egui::Context) -> bool {
    ctx.dragged_id().is_some()
}

/// An arrow key is held while a control has the keyboard focus, stepping a
/// slider, a dial or a curve point: the keyboard's counterpart of a drag.
fn focused_control_stepped(ctx: &egui::Context) -> bool {
    ctx.memory(|memory| memory.focused().is_some())
        && ctx.input(|input| {
            [
                egui::Key::ArrowUp,
                egui::Key::ArrowDown,
                egui::Key::ArrowLeft,
                egui::Key::ArrowRight,
            ]
            .into_iter()
            .any(|key| input.key_down(key))
        })
}
