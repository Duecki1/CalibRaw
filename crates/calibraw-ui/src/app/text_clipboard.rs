//! Copy and paste in text fields where the window backend keeps egui's
//! clipboard inside the app ([`Platform::bridges_text_clipboard`], Android).
//!
//! egui-winit 0.36 has no Android clipboard (`clipboard.rs` falls back to a
//! string of its own), and sends a paste only while that string is not empty
//! (`State::on_keyboard_input`). So copies are taken out of egui's output and
//! put on the system clipboard instead, egui-winit's string holds a
//! placeholder that keeps pastes coming, and each paste gets the system
//! clipboard's text in place of it.
//!
//! [`Platform::bridges_text_clipboard`]: crate::platform::Platform::bridges_text_clipboard

use super::CalibRawApp;
use eframe::egui;

/// What egui-winit's own clipboard holds; never pasted, as every paste's text
/// is replaced or the paste dropped.
const PASTE_PLACEHOLDER: &str = " ";

fn placeholder_set_id() -> egui::Id {
    egui::Id::new("text-clipboard-placeholder-set")
}

impl CalibRawApp {
    /// Gives this frame's pastes the system clipboard's text, and drops them
    /// while it holds none. Runs on the raw input, before egui sees it.
    pub(super) fn paste_from_system_clipboard(&self, events: &mut Vec<egui::Event>) {
        if !self.platform.bridges_text_clipboard()
            || !events
                .iter()
                .any(|event| matches!(event, egui::Event::Paste(_)))
        {
            return;
        }
        let text = self.platform.clipboard_text().unwrap_or_else(|error| {
            log::warn!("{error}");
            None
        });
        events.retain_mut(|event| match event {
            egui::Event::Paste(pasted) => text.as_ref().is_some_and(|text| {
                pasted.clone_from(text);
                true
            }),
            _ => true,
        });
    }

    /// Puts the text this frame copied on the system clipboard instead of
    /// egui-winit's own, which keeps the paste placeholder. Runs after every
    /// view.
    pub(super) fn copy_to_system_clipboard(&self, ctx: &egui::Context) {
        if !self.platform.bridges_text_clipboard() {
            return;
        }
        let placeholder_set = ctx.data(|data| data.get_temp(placeholder_set_id()).unwrap_or(false));
        let copied = ctx.output_mut(|output| {
            let mut copied = None;
            output.commands.retain_mut(|command| match command {
                egui::OutputCommand::CopyText(text) => {
                    copied = Some(std::mem::take(text));
                    false
                }
                _ => true,
            });
            if !placeholder_set {
                output
                    .commands
                    .push(egui::OutputCommand::CopyText(PASTE_PLACEHOLDER.to_owned()));
            }
            copied
        });
        if !placeholder_set {
            ctx.data_mut(|data| data.insert_temp(placeholder_set_id(), true));
        }
        if let Some(text) = copied {
            if let Err(error) = self.platform.set_clipboard_text(&text) {
                log::warn!("{error}");
            }
        }
    }
}
