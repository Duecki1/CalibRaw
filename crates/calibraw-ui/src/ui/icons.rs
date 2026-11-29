use eframe::egui::{self, Response, Sense, Ui, Vec2};
use egui_phosphor::regular;

use crate::i18n::tr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UiIcon {
    Sidebar,
    Filmstrip,
    PhotoOverlay,
}

impl UiIcon {
    pub(crate) fn glyph(self) -> &'static str {
        match self {
            Self::Sidebar => regular::SIDEBAR_SIMPLE,
            Self::Filmstrip => regular::IMAGE,
            Self::PhotoOverlay => regular::PICTURE_IN_PICTURE,
        }
    }
}

pub(crate) fn icon_toggle_button(
    ui: &mut Ui,
    icon: UiIcon,
    selected: bool,
    size: Vec2,
    tooltip: &str,
) -> Response {
    moduwu_design::ghost_icon_toggle_button(ui, icon.glyph(), selected, size, tooltip)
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
        regular::FOLDER_OPEN
    } else {
        regular::FOLDER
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
