//! Library grid keys: moving the active photo, selecting, opening, rating
//! and the photo actions. While browsing they work on the active photo,
//! while selecting on the selection.

use super::review::{take_review_key, ReviewKey};
use super::*;
use crate::app::{KeyFocus, ShortcutAction, Shortcuts};

#[derive(Clone, Copy, Debug)]
pub(super) enum GridKey {
    /// Moves the active photo; `extend` selects the photos on the way.
    Move {
        step: GridStep,
        extend: bool,
    },
    ToggleActive,
    Open,
    StopSelecting,
    SelectAll,
    /// Shows or hides Focus crops.
    FocusCrops,
    /// Opens the active photo in Quick preview.
    QuickPreview,
    Review(ReviewKey),
    Photo(PhotoKey),
}

/// A key that starts a photo action, as the bar and menus do.
#[derive(Clone, Copy, Debug)]
pub(super) enum PhotoKey {
    Delete,
    CopyAdjustments,
    ChooseAdjustmentsToCopy,
    PasteAdjustments,
    Export,
}

const MOVES: [(egui::Key, GridStep); 8] = [
    (egui::Key::ArrowLeft, GridStep::Previous),
    (egui::Key::ArrowRight, GridStep::Next),
    (egui::Key::ArrowUp, GridStep::Up),
    (egui::Key::ArrowDown, GridStep::Down),
    (egui::Key::PageUp, GridStep::PageUp),
    (egui::Key::PageDown, GridStep::PageDown),
    (egui::Key::Home, GridStep::First),
    (egui::Key::End, GridStep::Last),
];

/// The library actions a changeable shortcut starts.
const PHOTO_SHORTCUTS: [(ShortcutAction, GridKey); 8] = [
    (ShortcutAction::SelectAll, GridKey::SelectAll),
    (ShortcutAction::FocusCrops, GridKey::FocusCrops),
    (ShortcutAction::QuickPreview, GridKey::QuickPreview),
    (
        ShortcutAction::CopyAdjustments,
        GridKey::Photo(PhotoKey::CopyAdjustments),
    ),
    (
        ShortcutAction::ChooseAdjustmentsToCopy,
        GridKey::Photo(PhotoKey::ChooseAdjustmentsToCopy),
    ),
    (
        ShortcutAction::PasteAdjustments,
        GridKey::Photo(PhotoKey::PasteAdjustments),
    ),
    (ShortcutAction::Export, GridKey::Photo(PhotoKey::Export)),
    (ShortcutAction::Delete, GridKey::Photo(PhotoKey::Delete)),
];

/// Takes this frame's first grid key press: a changeable shortcut first,
/// then the fixed movement keys, then a rating or flag key. The movement
/// keys wait while another control has the keyboard (`KeyFocus::Control`).
/// An arrow that would not move the active photo (`moves`), at the grid's
/// edge, is left to move the keyboard focus out of the grid.
pub(super) fn take_grid_key(
    ctx: &egui::Context,
    shortcuts: &Shortcuts,
    focus: KeyFocus,
    moves: impl Fn(GridStep) -> bool,
) -> Option<GridKey> {
    use egui::{Key, Modifiers};
    let actions = PHOTO_SHORTCUTS.map(|(action, _)| action);
    let pressed = ctx.input_mut(|input| {
        if let Some(action) = shortcuts.take(input, &actions, focus) {
            return PHOTO_SHORTCUTS
                .iter()
                .find(|(candidate, _)| *candidate == action)
                .map(|(_, key)| *key);
        }
        if focus != KeyFocus::Photo {
            return None;
        }
        // `consume_key` ignores an extra Shift, so the Shift forms come first.
        let fixed = MOVES
            .into_iter()
            .flat_map(|(key, step)| {
                [
                    (Modifiers::SHIFT, key, GridKey::Move { step, extend: true }),
                    (
                        Modifiers::NONE,
                        key,
                        GridKey::Move {
                            step,
                            extend: false,
                        },
                    ),
                ]
            })
            .chain([
                (Modifiers::NONE, Key::Space, GridKey::ToggleActive),
                (Modifiers::NONE, Key::Enter, GridKey::Open),
                (Modifiers::NONE, Key::Escape, GridKey::StopSelecting),
            ]);
        for (modifiers, key, command) in fixed {
            let at_edge = match command {
                GridKey::Move {
                    step,
                    extend: false,
                } => is_arrow(key) && !moves(step),
                _ => false,
            };
            if !at_edge && input.consume_key(modifiers, key) {
                return Some(command);
            }
        }
        None
    });
    pressed.or_else(|| take_review_key(ctx, shortcuts, focus).map(GridKey::Review))
}

fn is_arrow(key: egui::Key) -> bool {
    matches!(
        key,
        egui::Key::ArrowLeft | egui::Key::ArrowRight | egui::Key::ArrowUp | egui::Key::ArrowDown
    )
}

/// Carries out a grid key. `visible` and `placements` are the grid as
/// shown; `page_height` is how far Page Up and Page Down move.
pub(super) fn apply_grid_key(
    app: &mut CalibRawApp,
    key: GridKey,
    visible: &[usize],
    placements: &[egui::Rect],
    page_height: f32,
    open_asset: &mut Option<LibraryAsset>,
    library_action: &mut Option<LibraryAction>,
) {
    match key {
        GridKey::Move { step, extend } => {
            let from = app.library.active_position(visible);
            if let Some(target) = grid_step_target(placements, from, step, page_height) {
                app.library.activate(visible, target, extend);
            }
        }
        // While browsing, this starts selecting with the active photo.
        GridKey::ToggleActive => {
            if let Some(asset) = app.library.active_asset(visible) {
                app.library.toggle_selected(&asset.id);
            }
        }
        GridKey::Open => *open_asset = app.library.active_asset(visible),
        GridKey::StopSelecting => app.library.clear_selection(),
        GridKey::SelectAll => app.library.select_all(),
        GridKey::FocusCrops => {
            let mut view = app.library.view();
            view.focus_crops = !view.focus_crops;
            app.set_library_view(view);
        }
        GridKey::QuickPreview => app.open_quick_preview(),
        GridKey::Review(key) => {
            let position = app
                .library
                .active_position(visible)
                .filter(|_| !app.library.is_selecting());
            let targets = app.library.target_assets(visible);
            review_from_keyboard(app, key, visible, targets, position);
        }
        GridKey::Photo(key) => {
            // Like the bar and menus, no photo action starts while another runs.
            if library_actions_enabled(app) {
                let active = app.library.active_asset(visible);
                let targets = app.library.target_assets(visible);
                *library_action = photo_action(&app.library, key, active.as_ref(), targets);
            }
        }
    }
}

/// Changes the review of the `targets`. With `position`, the active photo's
/// among the `visible` ones, the change can also move on to its neighbour.
pub(super) fn review_from_keyboard(
    app: &mut CalibRawApp,
    ReviewKey { change, advance }: ReviewKey,
    visible: &[usize],
    targets: Vec<LibraryAsset>,
    position: Option<usize>,
) {
    if !library_actions_enabled(app) {
        return;
    }
    // Neighbours are found before the change, which can re-sort the photos or
    // hide the active one behind a filter.
    let neighbour = |offset: isize| {
        let index = visible.get(position?.checked_add_signed(offset)?)?;
        Some(app.library.entries[*index].asset.id.clone())
    };
    let (next, previous) = (neighbour(1), neighbour(-1));
    app.review_photos_from_keyboard(targets, change);
    let hidden = position.is_some()
        && app
            .library
            .active_position(&app.library.visible_entry_indices())
            .is_none();
    // Shift moves on; a photo the filters now hide hands over to its
    // neighbour.
    if advance || hidden {
        if let Some(asset_id) = next.or(previous.filter(|_| hidden)) {
            app.library.activate_id(asset_id);
        }
    }
}

/// Copying adjustments takes the `active` photo; the others take the
/// `targets`.
pub(super) fn photo_action(
    library: &LibraryState,
    key: PhotoKey,
    active: Option<&LibraryAsset>,
    targets: Vec<LibraryAsset>,
) -> Option<LibraryAction> {
    let active = active.cloned();
    let targets = Some(targets).filter(|targets| !targets.is_empty());
    match key {
        PhotoKey::CopyAdjustments => active.map(LibraryAction::CopyAdjustments),
        PhotoKey::ChooseAdjustmentsToCopy => active.map(LibraryAction::ChooseAdjustmentsToCopy),
        PhotoKey::PasteAdjustments => targets
            .filter(|_| library.has_copied_adjustments())
            .map(LibraryAction::PasteAdjustments),
        PhotoKey::Delete => targets.map(LibraryAction::Delete),
        PhotoKey::Export => targets.map(LibraryAction::Export),
    }
}
