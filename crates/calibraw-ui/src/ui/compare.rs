//! Compare's menu and its filmstrip entry. The canvas paints Compare in
//! `ui::preview::compare`; the app owns its state (`app/compare.rs`).

use crate::app::{CalibRawApp, CompareLayout, CompareOrientation, ShortcutAction};
use crate::i18n::tr;
use crate::ui::library::FilmstripItem;
use eframe::egui::Ui;
use egui_phosphor::bold;
use moduwu_design::MenuItem;

/// The icon of the reference photo, in menus and on its filmstrip thumbnail.
pub(crate) const REFERENCE_ICON: &str = bold::IMAGES;

/// What the filmstrip's photo menu asks of Compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilmstripCompare {
    /// Compare the edit with this photo.
    Reference,
    /// Compare with the original again.
    ClearReference,
}

fn layout_icon(layout: CompareLayout) -> &'static str {
    match layout {
        CompareLayout::Full => bold::IMAGE_SQUARE,
        CompareLayout::Split => bold::SQUARE_SPLIT_HORIZONTAL,
        CompareLayout::SideBySide => bold::COLUMNS,
    }
}

/// Compare's choices as menu rows: the layouts, which also switch Compare
/// on, the orientation, and the reference photo while there is one. Shared
/// by the top bar's menu, the ⋯ menu and the Compare button over the photo.
pub(crate) fn compare_menu_rows(ui: &mut Ui, app: &mut CalibRawApp) {
    let current = app.preferences.compare_layout;
    let on = app.compare.is_on();
    for layout in CompareLayout::ALL {
        let mut item = MenuItem::new(layout.label())
            .icon(layout_icon(layout))
            .selected(on && layout == current);
        let shortcut = match layout {
            CompareLayout::Full => None,
            CompareLayout::Split => Some(ShortcutAction::CompareSplit),
            CompareLayout::SideBySide => Some(ShortcutAction::CompareSideBySide),
        };
        if let Some(keys) = shortcut.and_then(|action| app.preferences.shortcuts.label(action)) {
            item = item.value(keys);
        }
        if ui.add(item).clicked() {
            if on && layout == current {
                app.set_compare(false);
            } else {
                app.set_compare_layout(layout);
            }
            ui.close();
        }
    }
    ui.separator();
    let orientation = app.preferences.compare_orientation;
    let picked = moduwu_design::submenu(
        ui,
        MenuItem::new(tr("Orientation"))
            .icon(bold::LAYOUT)
            .value(orientation.label()),
        |ui| {
            let mut picked = None;
            for choice in CompareOrientation::ALL {
                if ui
                    .add(MenuItem::new(choice.label()).selected(choice == orientation))
                    .clicked()
                {
                    picked = Some(choice);
                    ui.close();
                }
            }
            picked
        },
    )
    .inner
    .flatten();
    if let Some(orientation) = picked {
        app.set_compare_orientation(orientation);
    }
    if let Some(reference) = app.compare.reference() {
        let item = MenuItem::new(tr("Clear reference"))
            .icon(REFERENCE_ICON)
            .value(reference.label().to_owned());
        if ui.add(item).clicked() {
            app.clear_compare_reference();
            ui.close();
        }
    }
}

/// The filmstrip photo menu's Compare row: compare with this photo, or stop
/// while it is the `reference`. Needs an open photo to compare with.
pub(crate) fn filmstrip_compare_item(
    ui: &mut Ui,
    reference: bool,
    photo_open: bool,
) -> Option<FilmstripCompare> {
    let (label, action) = if reference {
        (tr("Clear reference"), FilmstripCompare::ClearReference)
    } else {
        (tr("Compare with this photo"), FilmstripCompare::Reference)
    };
    let clicked = ui
        .add_enabled(
            photo_open || reference,
            MenuItem::new(label).icon(REFERENCE_ICON),
        )
        .clicked();
    if clicked {
        ui.close();
    }
    clicked.then_some(action)
}

pub(crate) fn apply_filmstrip_compare(
    app: &mut CalibRawApp,
    action: FilmstripCompare,
    item: &FilmstripItem,
) {
    match action {
        FilmstripCompare::Reference => app.compare_with_photo(item),
        FilmstripCompare::ClearReference => app.clear_compare_reference(),
    }
}
