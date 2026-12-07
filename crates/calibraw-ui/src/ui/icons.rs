use eframe::egui::{self, Sense, Ui};
use egui_phosphor::bold;

use crate::i18n::tr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UiIcon {
    Sidebar,
    /// The edit history, in the docked Develop layout's left panel.
    History,
    Filmstrip,
    /// Turns Full screen on.
    FullScreen,
    /// Ends Full screen, on its exit button.
    ExitFullScreen,
}

impl UiIcon {
    pub(crate) fn glyph(self) -> moduwu_design::Glyph<'static> {
        match self {
            Self::Sidebar => moduwu_design::Icon::Panel.into(),
            Self::History => bold::CLOCK_COUNTER_CLOCKWISE.into(),
            Self::Filmstrip => moduwu_design::Icon::Film.into(),
            Self::FullScreen => bold::CORNERS_OUT.into(),
            Self::ExitFullScreen => bold::CORNERS_IN.into(),
        }
    }
}

/// One folder of a folder tree, `depth` levels below its top folder.
/// `expanded` is `None` for a folder without subfolders.
pub(crate) fn folder_tree_row(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    name: &str,
    depth: usize,
    expanded: Option<bool>,
    selected: bool,
    sense: Sense,
) -> moduwu_design::TreeRowResponse {
    let icon = if expanded == Some(true) {
        bold::FOLDER_OPEN
    } else {
        bold::FOLDER
    };
    folder_tree_row_with_icon(ui, id_salt, name, depth, expanded, selected, sense, icon)
}

/// A folder tree row that says more with its icon than that it is a folder.
#[allow(clippy::too_many_arguments)]
pub(crate) fn folder_tree_row_with_icon(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    name: &str,
    depth: usize,
    expanded: Option<bool>,
    selected: bool,
    sense: Sense,
    icon: &str,
) -> moduwu_design::TreeRowResponse {
    let open = expanded == Some(true);
    let mut response = moduwu_design::TreeRow::new(id_salt, name)
        .depth(depth)
        .expanded(expanded)
        .icon(icon)
        .selected(selected)
        .sense(sense)
        .show(ui);
    response.disclosure = response.disclosure.map(|disclosure| {
        disclosure.on_hover_text(if open {
            tr("Collapse folder")
        } else {
            tr("Expand folder")
        })
    });
    response
}
