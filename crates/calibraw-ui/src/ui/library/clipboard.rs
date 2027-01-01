use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::photo_label::photo_name;

pub(super) fn image_paste_summary(
    mode: ImageClipboardMode,
    total: usize,
    completed: usize,
    destination: &str,
    errors: Vec<String>,
) -> Result<String, String> {
    let copy = mode == ImageClipboardMode::Copy;
    let one = total == 1;
    if errors.is_empty() {
        Ok(match (copy, one) {
            (true, true) => tr_fmt(
                "Copied {completed} photo to {destination}.",
                &[("completed", &completed), ("destination", &destination)],
            ),
            (true, false) => tr_fmt(
                "Copied {completed} photos to {destination}.",
                &[("completed", &completed), ("destination", &destination)],
            ),
            (false, true) => tr_fmt(
                "Moved {completed} photo to {destination}.",
                &[("completed", &completed), ("destination", &destination)],
            ),
            (false, false) => tr_fmt(
                "Moved {completed} photos to {destination}.",
                &[("completed", &completed), ("destination", &destination)],
            ),
        })
    } else {
        let details = errors.join(" · ");
        Err(match (copy, one) {
            (true, true) => tr_fmt(
                "Copied {completed} of {total} photo to {destination}. {details}",
                &[
                    ("completed", &completed),
                    ("total", &total),
                    ("destination", &destination),
                    ("details", &details),
                ],
            ),
            (true, false) => tr_fmt(
                "Copied {completed} of {total} photos to {destination}. {details}",
                &[
                    ("completed", &completed),
                    ("total", &total),
                    ("destination", &destination),
                    ("details", &details),
                ],
            ),
            (false, true) => tr_fmt(
                "Moved {completed} of {total} photo to {destination}. {details}",
                &[
                    ("completed", &completed),
                    ("total", &total),
                    ("destination", &destination),
                    ("details", &details),
                ],
            ),
            (false, false) => tr_fmt(
                "Moved {completed} of {total} photos to {destination}. {details}",
                &[
                    ("completed", &completed),
                    ("total", &total),
                    ("destination", &destination),
                    ("details", &details),
                ],
            ),
        })
    }
}

fn copy_asset_to_destination(
    asset: &LibraryAsset,
    destination: &LibraryTransferDestination,
    all_versions: bool,
    platform: &dyn Platform,
    steps: &JobSteps,
) -> Result<ImportedLibraryAsset, String> {
    let materialized = materialize_library_asset(asset, platform)?;
    import_materialized_library_asset(&materialized, destination, all_versions, platform, steps)
        .and_then(|imported| {
            if let Err(error) = preserve_imported_thumbnail(asset, &imported, platform) {
                rollback_imported_library_asset(imported, platform);
                Err(error)
            } else {
                Ok(imported)
            }
        })
}

/// `clipboard` with each photo file it moves once: a cut file goes with all
/// its versions, whichever were cut.
fn with_each_moved_file_once(mut clipboard: ImageClipboard) -> ImageClipboard {
    if clipboard.mode == ImageClipboardMode::Cut {
        let mut files = HashSet::new();
        clipboard
            .assets
            .retain(|asset| files.insert(LibraryAssetId::from(&asset.locator.with_copy(None))));
    }
    clipboard
}

/// Copied photos become new photos, each with the edits it was copied with.
/// The photos left when `steps` are cancelled stay on the clipboard.
fn run_image_paste(
    clipboard: ImageClipboard,
    destination: LibraryTransferDestination,
    platform: &dyn Platform,
    steps: &JobSteps,
) -> AssetTransferCompletion {
    let mode = clipboard.mode;
    let moves = mode == ImageClipboardMode::Cut;
    let total = clipboard.assets.len();
    let mut completed = 0usize;
    let mut errors = Vec::new();
    let mut remaining = clipboard.assets.clone();

    for asset in steps.each(clipboard.assets) {
        if moves && asset_is_at_destination(&asset, &destination) {
            completed += 1;
            remaining.retain(|candidate| candidate.id != asset.id);
            continue;
        }
        let result = copy_asset_to_destination(&asset, &destination, moves, platform, steps)
            .and_then(|imported| {
                if !moves {
                    return Ok(());
                }
                if let Err(error) = remove_moved_photo(&asset) {
                    rollback_imported_library_asset(imported, platform);
                    Err(error)
                } else {
                    Ok(())
                }
            });

        match result {
            Ok(()) => {
                completed += 1;
                remaining.retain(|candidate| candidate.id != asset.id);
            }
            // Left undone like the photos after it.
            Err(_) if steps.cancelled() => {}
            Err(error) => errors.push(format!("{}: {error}", photo_name(&asset.locator))),
        }
    }
    let undone = completed + errors.len() < total;
    note_cancelled(&mut errors, undone);

    let destination_label = match &destination {
        LibraryTransferDestination::LocalFolder(folder) => folder.display().to_string(),
        LibraryTransferDestination::LocalLibrary => tr("the library").to_owned(),
    };

    let result = image_paste_summary(mode, total, completed, &destination_label, errors);
    let remaining_clipboard = if moves && !remaining.is_empty() {
        Some(ImageClipboard {
            mode,
            assets: remaining,
        })
    } else {
        None
    };
    AssetTransferCompletion {
        result,
        clear_clipboard: moves && remaining_clipboard.is_none(),
        remaining_clipboard,
    }
}

fn run_duplicate_assets(
    assets: Vec<LibraryAsset>,
    platform: &dyn Platform,
    steps: &JobSteps,
) -> AssetTransferCompletion {
    let total = assets.len();
    let mut completed = 0usize;
    let mut errors = Vec::new();
    for asset in steps.each(assets) {
        let result = duplicate_destination(&asset).and_then(|destination| {
            copy_asset_to_destination(&asset, &destination, false, platform, steps).map(|_| ())
        });
        match result {
            Ok(()) => completed += 1,
            Err(_) if steps.cancelled() => {}
            Err(error) => errors.push(format!("{}: {error}", photo_name(&asset.locator))),
        }
    }
    let undone = completed + errors.len() < total;
    note_cancelled(&mut errors, undone);
    let one = total == 1;
    let result = match (errors.is_empty(), one) {
        (true, true) => Ok(tr_fmt(
            "Duplicated {completed} selected image",
            &[("completed", &completed)],
        )),
        (true, false) => Ok(tr_fmt(
            "Duplicated {completed} selected images",
            &[("completed", &completed)],
        )),
        (false, _) => Err(tr_fmt(
            "Duplicated {completed} of {total} selected images. {details}",
            &[
                ("completed", &completed),
                ("total", &total),
                ("details", &errors.join(" · ")),
            ],
        )),
    };
    AssetTransferCompletion {
        result,
        clear_clipboard: false,
        remaining_clipboard: None,
    }
}

pub(super) fn start_duplicate_assets(
    app: &mut CalibRawApp,
    assets: &[LibraryAsset],
    context: &egui::Context,
) {
    if app.library.local_mutation_in_progress() {
        app.library
            .report(tr("Another Library asset transfer is still running."));
        return;
    }
    if assets.is_empty() {
        return;
    }
    let assets = assets.to_vec();
    let total = assets.len();
    let status = if total == 1 {
        tr_fmt(
            "Duplicating {display_name}…",
            &[("display_name", &photo_name(&assets[0].locator))],
        )
    } else {
        tr_fmt("Duplicating {total} selected images…", &[("total", &total)])
    };
    let platform = Arc::clone(&app.library.platform);
    let action = FileAction::start(
        context,
        "calibraw-library-duplicate",
        tr("Duplicate"),
        status.clone(),
        total,
        move |steps| run_duplicate_assets(assets, &*platform, steps),
    );
    match action {
        Ok(action) => {
            app.library.asset_transfer = Some(action);
            app.library.status = status;
        }
        Err(error) => app.library.report(tr_fmt(
            "Could not start duplicate operation: {error}",
            &[("error", &error)],
        )),
    }
}

pub(super) fn start_image_clipboard_paste(
    app: &mut CalibRawApp,
    destination: LibraryTransferDestination,
    context: &egui::Context,
) {
    if app.library.local_mutation_in_progress() {
        app.library
            .report(tr("Another Library asset transfer is still running."));
        return;
    }
    let Some(clipboard) = app.library.image_clipboard.clone() else {
        app.library.report(tr("Copy or cut Library images first."));
        return;
    };
    let status = tr_fmt(
        "Pasting {paste_label}…",
        &[("paste_label", &clipboard.paste_label())],
    );
    let clipboard = with_each_moved_file_once(clipboard);
    let platform = Arc::clone(&app.library.platform);
    let action = FileAction::start(
        context,
        "calibraw-library-paste",
        tr("Paste"),
        status.clone(),
        clipboard.assets.len(),
        move |steps| run_image_paste(clipboard, destination, &*platform, steps),
    );
    match action {
        Ok(action) => {
            app.library.asset_transfer = Some(action);
            app.library.status = status;
        }
        Err(error) => app.library.report(tr_fmt(
            "Could not start Library paste: {error}",
            &[("error", &error)],
        )),
    }
}
