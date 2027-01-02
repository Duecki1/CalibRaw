use super::*;
use crate::i18n::{tr, tr_fmt};

use crate::app::{
    AiRefreshPhoto, EditTransfer, EditTransferOrigin, ErrorKind, LibraryEditTransferOutcome,
    PresetAmount,
};
use crate::photo_label::photo_name;
use crate::sidecar::{AdjustmentPasteMode, BatchAiDenoise, BatchEdit};

pub(super) fn copy_adjustments(
    app: &mut CalibRawApp,
    asset: LibraryAsset,
    choose: bool,
    frame: &eframe::Frame,
) {
    let mut reader = app.library_edit_reader(std::slice::from_ref(&asset));
    app.queue_adjustment_job(
        frame,
        move || {
            let edits = reader.read(&asset);
            (asset, edits)
        },
        move |app, _, _, (asset, edits)| {
            let selection = app.preferences.adjustment_copy_settings.into();
            let status = match edits {
                Ok(edits) if choose => {
                    app.library
                        .open_adjustment_copy_dialog(asset, edits, selection);
                    return;
                }
                Ok(edits) => {
                    app.library.install_adjustment_clipboard(edits, selection);
                    tr_fmt(
                        "Copied adjustments from {display_name}",
                        &[("display_name", &photo_name(&asset.locator))],
                    )
                }
                Err(error) => {
                    let status =
                        tr_fmt("Could not copy adjustments: {error}", &[("error", &error)]);
                    if choose {
                        app.report_error(ErrorKind::LibraryAdjustments, status);
                        return;
                    }
                    status
                }
            };
            app.library.report(status);
        },
    );
}

pub(super) fn inspect_adjustment_paste(
    app: &mut CalibRawApp,
    assets: Vec<LibraryAsset>,
    frame: &eframe::Frame,
) {
    let mut reader = app.library_edit_reader(&assets);
    app.queue_library_steps(
        LibraryJob::Adjust,
        frame,
        assets.len(),
        move |steps| {
            let mut edited_count = 0;
            let mut failures = Vec::new();
            for asset in steps.each(&assets) {
                match reader.read(asset) {
                    Ok(edits) => {
                        edited_count +=
                            usize::from(crate::sidecar::edit_state_has_adjustments(&edits))
                    }
                    Err(error) => failures.push(format!("{}: {error}", photo_name(&asset.locator))),
                }
            }
            (assets, edited_count, failures, steps.cancelled())
        },
        |app, frame, _, (assets, edited_count, failures, cancelled)| {
            if cancelled {
                // Nothing was pasted yet.
            } else if !failures.is_empty() {
                let status = tr_fmt(
                    "Could not inspect selected adjustments. {details}",
                    &[("details", &failures.join(" · "))],
                );
                app.library.report(status);
            } else if edited_count > 0 {
                app.library.adjustment_paste_dialog = Some(LibraryAdjustmentPasteDialog {
                    assets,
                    edited_count,
                });
            } else {
                apply_library_adjustment_paste(app, assets, AdjustmentPasteMode::Merge, frame);
            }
        },
    );
}

pub(super) enum LibraryTransfer {
    Paste(Box<AdjustmentClipboard>, AdjustmentPasteMode),
    Preset(Box<crate::presets::Preset>, PresetAmount),
    Film(crate::pipeline::FilmSource),
    Batch(BatchEdit),
}

impl LibraryTransfer {
    fn transfer(&self) -> EditTransfer<'_> {
        match self {
            Self::Paste(clipboard, mode) => EditTransfer::Paste {
                clipboard,
                mode: *mode,
            },
            Self::Preset(preset, amount) => EditTransfer::Preset {
                preset,
                amount: *amount,
            },
            Self::Film(film) => EditTransfer::Film(*film),
            Self::Batch(edit) => EditTransfer::Batch(edit),
        }
    }

    /// Whether the transfer itself asks for the AI results it needs, which
    /// are otherwise offered.
    fn requests_ai_results(&self) -> bool {
        matches!(
            self,
            Self::Batch(BatchEdit {
                ai_denoise: Some(BatchAiDenoise::On { .. }),
                ..
            })
        )
    }

    fn verb(&self) -> LibraryEditVerb {
        match self {
            Self::Paste(..) => LibraryEditVerb::PastedAdjustments,
            Self::Preset(preset, _) => LibraryEditVerb::AppliedPreset(preset.name().to_owned()),
            Self::Film(film) if film.is_positive() => LibraryEditVerb::RemovedFilmNegative,
            Self::Film(_) => LibraryEditVerb::AppliedFilmNegative,
            Self::Batch(_) => LibraryEditVerb::BatchEdited,
        }
    }
}

pub(super) fn apply_library_adjustment_paste(
    app: &mut CalibRawApp,
    assets: Vec<LibraryAsset>,
    mode: AdjustmentPasteMode,
    frame: &eframe::Frame,
) {
    if let Some(clipboard) = app.library.adjustment_clipboard.clone() {
        start_transfer(
            app,
            assets,
            LibraryTransfer::Paste(Box::new(clipboard), mode),
            frame,
        );
    } else {
        app.library
            .report(tr("Copy adjustments from an image first."));
    }
}

pub(super) fn apply_library_preset(
    app: &mut CalibRawApp,
    assets: Vec<LibraryAsset>,
    path: &Path,
    frame: &eframe::Frame,
) {
    if let Some(preset) = app.preset_at(path).cloned() {
        let amount = app.preset_amount();
        start_transfer(
            app,
            assets,
            LibraryTransfer::Preset(Box::new(preset), amount),
            frame,
        );
    } else {
        app.library.report(tr("That preset no longer exists."));
    }
}

pub(super) fn start_transfer(
    app: &mut CalibRawApp,
    assets: Vec<LibraryAsset>,
    transfer: LibraryTransfer,
    frame: &eframe::Frame,
) {
    start_transfer_then_open(app, assets, transfer, None, frame);
}

/// [`start_transfer`], after which `closed`, a photo closed for an action
/// before it, opens again.
pub(super) fn start_transfer_then_open(
    app: &mut CalibRawApp,
    mut assets: Vec<LibraryAsset>,
    transfer: LibraryTransfer,
    closed: Option<SidecarTarget>,
    frame: &eframe::Frame,
) {
    let total = assets.len();
    let current = assets
        .iter()
        .position(|asset| app.library_asset_is_current(asset))
        .map(|index| assets.remove(index));
    let mut files = app.library_edit_reader(&[]);
    let work = move |steps: &JobSteps| {
        let outcome = files.transfer(assets, transfer.transfer(), steps);
        (transfer, outcome)
    };
    let finish =
        move |app: &mut CalibRawApp,
              frame: &eframe::Frame,
              ctx: &egui::Context,
              (transfer, mut outcome): (LibraryTransfer, LibraryEditTransferOutcome)| {
            if outcome.cancelled {
                let undone = outcome.completed + outcome.failures.len() < total;
                note_cancelled(&mut outcome.failures, undone);
            } else if let Some(asset) = current {
                let result = if app.library_asset_is_current(&asset) {
                    app.apply_edit_transfer_to_current(
                        transfer.transfer(),
                        EditTransferOrigin::Library,
                        frame,
                    )
                } else {
                    Err(tr("The destination image is not loaded.").to_owned())
                };
                match result {
                    Ok(masks_needed) => {
                        outcome.completed += 1;
                        if masks_needed || app.open_photo_ai_denoise_missing() {
                            outcome.ai_refresh.push(AiRefreshPhoto {
                                asset,
                                masks_needed,
                            });
                        }
                    }
                    Err(error) => outcome
                        .failures
                        .push(format!("{}: {error}", photo_name(&asset.locator))),
                }
            }
            finish_library_edit_transfer(app, &transfer, total, outcome, ctx);
            if let Some(photo) = closed {
                app.reopen_photo(photo, frame);
            }
        };
    app.queue_library_steps(LibraryJob::Adjust, frame, total, work, finish);
}

pub(super) fn reset_adjustments(
    app: &mut CalibRawApp,
    assets: Vec<LibraryAsset>,
    frame: &eframe::Frame,
) {
    let current = assets
        .iter()
        .find(|asset| app.library_asset_is_current(asset))
        .cloned();
    let editing_time = current.as_ref().map(|_| app.raw_editing_time_ms());
    if current.is_some() {
        // Queue the last edit before clearing its save target. The reset job
        // starts once the writer has finished, even on a slow provider.
        app.detach_open_photo();
    }
    let camera_match = app.camera_match_enabled();
    let platform = Arc::clone(&app.platform);
    let total = assets.len();
    app.queue_library_steps(
        LibraryJob::Adjust,
        frame,
        total,
        move |steps| {
            let mut changed = 0;
            let mut failures = Vec::new();
            let mut cleared = Vec::new();
            for asset in steps.each(assets) {
                let is_current = current.as_ref().is_some_and(|open| open.id == asset.id);
                let time = editing_time.filter(|_| is_current);
                let reset = match &asset.locator {
                    SidecarTarget::Desktop(photo) => {
                        crate::sidecar::reset_desktop_adjustments(photo, time, camera_match)
                    }
                    SidecarTarget::Android(photo) => platform
                        .reset_adjustments(photo, time, camera_match)
                        .map(|()| true),
                };
                match reset {
                    Ok(reset) => {
                        changed += usize::from(reset);
                        cleared.push(asset);
                    }
                    Err(error) => failures.push(format!("{}: {error}", photo_name(&asset.locator))),
                }
            }
            let undone = cleared.len() + failures.len() < total;
            note_cancelled(&mut failures, undone);
            // Restore the editor's save target, including after a failed
            // provider write or a cancel before its turn.
            (changed, failures, cleared, current)
        },
        move |app, frame, ctx, (changed, failures, cleared, reopen)| {
            let count = cleared.len();
            for asset in cleared {
                app.library
                    .invalidate_adjustment_thumbnail_for_asset(&asset);
            }
            app.library.clear_selection();
            app.library.refresh(ctx);
            app.library
                .report(reset_status(total, count, changed, &failures));
            if let Some(asset) = reopen {
                app.reload_library_photo(asset.locator, crate::app::ReloadAfter::Reset, frame);
            }
        },
    );
}

/// Applies an imported edit file to `asset` and returns whether it started.
/// Made for this photo (same name, and same size where both are known), it
/// replaces the photo's saved edit whole and an open photo is opened again,
/// as after Reset adjustments; made for another photo, it is pasted like
/// copied edits, every category replacing the photo's.
pub(crate) fn apply_imported_edit(
    app: &mut CalibRawApp,
    asset: LibraryAsset,
    package: crate::sidecar::package::EditPackage,
    frame: &eframe::Frame,
) -> bool {
    let current = app.library_asset_is_current(&asset);
    if !current && !app.library.entry_indices.contains_key(&asset.id) {
        app.report_error(
            ErrorKind::EditImport,
            tr_fmt(
                "{name} is no longer in the library, so the edit was not imported.",
                &[("name", &photo_name(&asset.locator))],
            ),
        );
        return false;
    }
    if app.adjusting_photos() {
        app.report_error(
            ErrorKind::EditImport,
            tr("Another change to photos is running, so the edit was not imported."),
        );
        return false;
    }
    let bytes = match &asset.locator {
        SidecarTarget::Desktop(photo) => std::fs::metadata(photo.path())
            .ok()
            .map(|metadata| metadata.len()),
        SidecarTarget::Android(_) => Some(asset.metadata.bytes),
    };
    if package.photo().matches(&asset.display_name, bytes) {
        restore_imported_edit(app, asset, package.into_sidecar(), frame);
        return true;
    }
    let photo = package.photo().name.clone();
    let clipboard = AdjustmentClipboard {
        edits: package.into_sidecar().edits,
        selection: crate::sidecar::EditSelection::ALL,
    };
    start_transfer(
        app,
        vec![asset],
        LibraryTransfer::Paste(Box::new(clipboard), AdjustmentPasteMode::Replace),
        frame,
    );
    app.announce(tr_fmt(
        "The edit was made for {photo}, so it was pasted like copied edits.",
        &[("photo", &photo)],
    ));
    true
}

/// Replaces the saved edit of `asset` with `sidecar`'s edits and start,
/// keeping its review, then opens it again if it is open.
fn restore_imported_edit(
    app: &mut CalibRawApp,
    asset: LibraryAsset,
    sidecar: crate::sidecar::LoadedSidecar,
    frame: &eframe::Frame,
) {
    let current = app.library_asset_is_current(&asset);
    let editing_time = current.then(|| app.raw_editing_time_ms());
    if current {
        // Queue the last edit before clearing its save target, as Reset
        // adjustments does.
        app.detach_open_photo();
    }
    let start = sidecar.start.map_or(
        crate::sidecar::SidecarStart::Keep,
        crate::sidecar::SidecarStart::Set,
    );
    let edits = sidecar.edits;
    let platform = Arc::clone(&app.platform);
    app.queue_adjustment_job(
        frame,
        move || {
            let restored = match &asset.locator {
                SidecarTarget::Desktop(photo) => {
                    crate::sidecar::restore_desktop_edits(photo, edits, start, editing_time)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                }
                SidecarTarget::Android(photo) => {
                    platform.restore_edits(photo, edits, start, editing_time)
                }
            };
            (asset, restored)
        },
        move |app, frame, ctx, (asset, restored)| {
            app.library
                .invalidate_adjustment_thumbnail_for_asset(&asset);
            app.library.refresh(ctx);
            match restored {
                Ok(()) => {
                    app.library.report(tr_fmt(
                        "Imported the edit of {name}.",
                        &[("name", &photo_name(&asset.locator))],
                    ));
                }
                Err(error) => app.report_error(
                    ErrorKind::EditImport,
                    tr_fmt("Could not import the edit: {error}", &[("error", &error)]),
                ),
            }
            // Restore the editor's save target, including after a failed write.
            if current {
                app.reload_library_photo(asset.locator, crate::app::ReloadAfter::EditImport, frame);
            }
        },
    );
}

fn reset_status(total: usize, cleared: usize, changed: usize, failures: &[String]) -> String {
    match (failures.is_empty(), total == 1) {
        (true, true) => tr_fmt(
            "Cleared all adjustments for {total} selected image ({changed} changed)",
            &[("total", &total), ("changed", &changed)],
        ),
        (true, false) => tr_fmt(
            "Cleared all adjustments for {total} selected images ({changed} changed)",
            &[("total", &total), ("changed", &changed)],
        ),
        (false, _) => tr_fmt(
            "Cleared all adjustments for {cleared} of {total} selected images. {details}",
            &[
                ("cleared", &cleared),
                ("total", &total),
                ("details", &failures.join(" · ")),
            ],
        ),
    }
}

/// Adds to `failures`, which a status lists after its counts, that the person
/// cancelled the job where that left photos undone.
pub(super) fn note_cancelled(failures: &mut Vec<String>, undone: bool) {
    if undone {
        failures.push(tr("Cancelled").to_owned());
    }
}

/// The action a Library edit transfer reports, kept whole so every status
/// sentence can be translated as one piece.
enum LibraryEditVerb {
    PastedAdjustments,
    AppliedPreset(String),
    RemovedFilmNegative,
    AppliedFilmNegative,
    BatchEdited,
}

/// The Library status after an edit transfer; `failures` are listed after the
/// counts when any photo could not be changed.
fn edit_transfer_status(
    verb: &LibraryEditVerb,
    completed: usize,
    total: usize,
    failures: &[String],
) -> String {
    if !failures.is_empty() {
        let details = failures.join(" · ");
        return match verb {
            LibraryEditVerb::PastedAdjustments => tr_fmt(
                "Pasted adjustments to {completed} of {total} selected images. {details}",
                &[
                    ("completed", &completed),
                    ("total", &total),
                    ("details", &details),
                ],
            ),
            LibraryEditVerb::AppliedPreset(preset) => tr_fmt(
                "Applied preset “{preset}” to {completed} of {total} selected images. {details}",
                &[
                    ("preset", preset),
                    ("completed", &completed),
                    ("total", &total),
                    ("details", &details),
                ],
            ),
            LibraryEditVerb::RemovedFilmNegative => tr_fmt(
                "Removed Film negative from {completed} of {total} selected images. {details}",
                &[
                    ("completed", &completed),
                    ("total", &total),
                    ("details", &details),
                ],
            ),
            LibraryEditVerb::AppliedFilmNegative => tr_fmt(
                "Applied Film negative to {completed} of {total} selected images. {details}",
                &[
                    ("completed", &completed),
                    ("total", &total),
                    ("details", &details),
                ],
            ),
            LibraryEditVerb::BatchEdited => tr_fmt(
                "Applied batch edit to {completed} of {total} selected images. {details}",
                &[
                    ("completed", &completed),
                    ("total", &total),
                    ("details", &details),
                ],
            ),
        };
    }
    let one = completed == 1;
    match (verb, one) {
        (LibraryEditVerb::PastedAdjustments, true) => tr_fmt(
            "Pasted adjustments to {completed} selected image",
            &[("completed", &completed)],
        ),
        (LibraryEditVerb::PastedAdjustments, false) => tr_fmt(
            "Pasted adjustments to {completed} selected images",
            &[("completed", &completed)],
        ),
        (LibraryEditVerb::AppliedPreset(preset), true) => tr_fmt(
            "Applied preset “{preset}” to {completed} selected image",
            &[("preset", preset), ("completed", &completed)],
        ),
        (LibraryEditVerb::AppliedPreset(preset), false) => tr_fmt(
            "Applied preset “{preset}” to {completed} selected images",
            &[("preset", preset), ("completed", &completed)],
        ),
        (LibraryEditVerb::RemovedFilmNegative, true) => tr_fmt(
            "Removed Film negative from {completed} selected image",
            &[("completed", &completed)],
        ),
        (LibraryEditVerb::RemovedFilmNegative, false) => tr_fmt(
            "Removed Film negative from {completed} selected images",
            &[("completed", &completed)],
        ),
        (LibraryEditVerb::AppliedFilmNegative, true) => tr_fmt(
            "Applied Film negative to {completed} selected image",
            &[("completed", &completed)],
        ),
        (LibraryEditVerb::AppliedFilmNegative, false) => tr_fmt(
            "Applied Film negative to {completed} selected images",
            &[("completed", &completed)],
        ),
        // It is offered for several photos only.
        (LibraryEditVerb::BatchEdited, _) => tr_fmt(
            "Applied batch edit to {completed} selected images",
            &[("completed", &completed)],
        ),
    }
}

fn finish_library_edit_transfer(
    app: &mut CalibRawApp,
    transfer: &LibraryTransfer,
    total: usize,
    outcome: LibraryEditTransferOutcome,
    context: &egui::Context,
) {
    let LibraryEditTransferOutcome {
        completed,
        ai_refresh,
        failures,
        saved,
        cancelled,
    } = outcome;
    for (id, edited) in saved {
        app.library.show_saved_edit_state(&id, edited);
    }
    app.library.clear_selection();
    app.library.refresh(context);
    let status = edit_transfer_status(&transfer.verb(), completed, total, &failures);
    app.library.report(status);
    app.library.ai_mask_refresh_prompt =
        (!ai_refresh.is_empty()).then(|| LibraryAiMaskRefreshPrompt {
            photos: ai_refresh,
            requested: transfer.requests_ai_results() && !cancelled,
        });
}
