//! The labelled icons of the tool rails and rows, for labels of any length.

use eframe::egui::{Color32, FontId, Response, Ui};
use moduwu_design::Glyph;

/// The space [`moduwu_design::rail_item`] keeps beside a label, both sides
/// together, in points.
const LABEL_MARGIN: f32 = 4.0;
/// How far that item shrinks a label too long for it, at most. It cuts off
/// both ends of one that is still too long.
const SMALLEST_LABEL: f32 = 0.75;

/// A [`moduwu_design::rail_item`] whose `label` ends in an ellipsis where
/// even its smallest text is too long for the item.
pub(crate) fn tool_tab<'a>(
    ui: &mut Ui,
    glyph: impl Into<Glyph<'a>>,
    label: Option<&str>,
    name: &str,
    selected: bool,
) -> Response {
    let room = ui.available_width();
    let shortened = label
        .filter(|label| tool_tab_width(ui, label) > room)
        .map(|label| shorten(ui, label, room));
    moduwu_design::rail_item(ui, glyph, shortened.as_deref().or(label), name, selected)
}

/// The least width at which a [`tool_tab`] shows all of `label`.
pub(crate) fn tool_tab_width(ui: &Ui, label: &str) -> f32 {
    // The sizes of its labels in a phone layout and elsewhere.
    let size = if moduwu_design::Metrics::of(ui.ctx()).phone_layout {
        12.0
    } else {
        11.0
    };
    let text = ui.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(
                label.to_owned(),
                FontId::proportional(size * SMALLEST_LABEL),
                Color32::PLACEHOLDER,
            )
            .size()
            .x
    });
    (text + LABEL_MARGIN).ceil()
}

/// As much of `label` as a tab `room` wide shows, and an ellipsis.
fn shorten(ui: &Ui, label: &str, room: f32) -> String {
    let mut kept = label.to_owned();
    while kept.pop().is_some() {
        let short = format!("{}…", kept.trim_end());
        if tool_tab_width(ui, &short) <= room {
            return short;
        }
    }
    String::new()
}
