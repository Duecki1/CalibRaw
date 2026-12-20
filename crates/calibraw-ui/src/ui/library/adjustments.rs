use super::*;
use crate::i18n::{tr, tr_fmt};

use crate::app::{EditTransfer, EditTransferOrigin, ErrorKind, PresetAmount};
use crate::sidecar::AdjustmentPasteMode;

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
        move |app, _, ctx, (asset, edits)| {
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
                        &[("display_name", &asset.display_name)],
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
            report_adjustment_status(app, ctx, status);
        },
    );
}

pub(super) fn inspect_adjustment_paste(
    app: &mut CalibRawApp,
    assets: Vec<LibraryAsset>,
    frame: &eframe::Frame,
) {
    let mut reader = app.library_edit_reader(&assets);
    app.queue_adjustment_job(
        frame,
        move || {
            let mut edited_count = 0;
            let mut failures = Vec::new();
            for asset in &assets {
                match reader.read(asset) {
                    Ok(edits) => {
                        edited_count +=
                            usize::from(crate::sidecar::edit_state_has_adjustments(&edits))
                    }
                    Err(error) => failures.push(format!("{}: {error}", asset.display_name)),
                }
            }
            (assets, edited_count, failures)
        },
        |app, frame, ctx, (assets, edited_count, failures)| {
            if !failures.is_empty() {
                let status = tr_fmt(
                    "Could not inspect selected adjustments. {details}",
                    &[("details", &failures.join(" · "))],
                );
                report_adjustment_status(app, ctx, status);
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
        }
    }

    fn verb(&self) -> LibraryEditVerb {
        match self {
            Self::Paste(..) => LibraryEditVerb::PastedAdjustments,
            Self::Preset(preset, _) => LibraryEditVerb::AppliedPreset(preset.name().to_owned()),
            Self::Film(film) if film.is_positive() => LibraryEditVerb::RemovedFilmNegative,
            Self::Film(_) => LibraryEditVerb::AppliedFilmNegative,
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
        app.library.status = tr("Copy adjustments from an image first.").to_owned();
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
        app.library.status = tr("That preset no longer exists.").to_owned();
    }
}

pub(super) fn start_transfer(
    app: &mut CalibRawApp,
    mut assets: Vec<LibraryAsset>,
    transfer: LibraryTransfer,
    frame: &eframe::Frame,
) {
    let total = assets.len();
    let current = assets
        .iter()
        .position(|asset| app.library_asset_is_current(asset))
        .map(|index| assets.remove(index));
    let mut files = app.library_edit_reader(&[]);
    app.queue_adjustment_job(
        frame,
        move || {
            let outcome = files.transfer(assets, transfer.transfer());
            (transfer, outcome)
        },
        move |app, frame, ctx, (transfer, mut outcome)| {
            if let Some(asset) = current {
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
                    Ok(refresh) => {
                        outcome.completed += 1;
                        if refresh || app.open_photo_ai_denoise_missing() {
                            outcome.ai_refresh.push(asset);
                        }
                    }
                    Err(error) => outcome
                        .failures
                        .push(format!("{}: {error}", asset.display_name)),
                }
            }
            finish_library_edit_transfer(app, transfer.verb(), total, outcome, ctx);
        },
    );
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
        app.detach_for_adjustment_reset();
    }
    let camera_match = app.camera_match_enabled();
    let platform = Arc::clone(&app.platform);
    let total = assets.len();
    app.queue_adjustment_job(
        frame,
        move || {
            let mut changed = 0;
            let mut failures = Vec::new();
            let mut cleared = Vec::new();
            let mut reopen = None;
            for asset in assets {
                let is_current = current.as_ref().is_some_and(|open| open.id == asset.id);
                let time = editing_time.filter(|_| is_current);
                let reset = match &asset.locator {
                    LibraryLocator::Desktop(path) => {
                        crate::sidecar::reset_desktop_adjustments(path, time, camera_match)
                    }
                    LibraryLocator::Android { uri } => platform
                        .reset_adjustments(uri, &asset.display_name, time, camera_match)
                        .map(|()| true),
                };
                // Restore the editor's save target, including after a failed provider write.
                if is_current {
                    reopen = Some(asset.clone());
                }
                match reset {
                    Ok(reset) => {
                        changed += usize::from(reset);
                        cleared.push(asset);
                    }
                    Err(error) => failures.push(format!("{}: {error}", asset.display_name)),
                }
            }
            (changed, failures, cleared, reopen)
        },
        move |app, frame, ctx, (changed, failures, cleared, reopen)| {
            for asset in cleared {
                app.library
                    .invalidate_adjustment_thumbnail_for_asset(&asset);
            }
            app.library.clear_selection();
            app.library.refresh(ctx);
            app.library.status = reset_status(total, changed, &failures);
            if let Some(asset) = reopen {
                match &asset.locator {
                    LibraryLocator::Desktop(path) => {
                        app.reload_desktop_library_document_after_reset(path.clone(), frame)
                    }
                    LibraryLocator::Android { uri } => app
                        .reload_android_library_document_after_reset(
                            uri,
                            &asset.display_name,
                            crate::app::ReloadAfter::Reset,
                        ),
                }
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
                &[("name", &asset.display_name)],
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
        LibraryLocator::Desktop(path) => {
            std::fs::metadata(path).ok().map(|metadata| metadata.len())
        }
        LibraryLocator::Android { .. } => Some(asset.metadata.bytes),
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
    app.ui.notice = Some(tr_fmt(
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
        app.detach_for_adjustment_reset();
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
                LibraryLocator::Desktop(path) => {
                    crate::sidecar::restore_desktop_edits(path, edits, start, editing_time)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                }
                LibraryLocator::Android { uri } => {
                    platform.restore_edits(uri, &asset.display_name, edits, start, editing_time)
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
                    app.library.status = tr_fmt(
                        "Imported the edit of {name}.",
                        &[("name", &asset.display_name)],
                    );
                }
                Err(error) => app.report_error(
                    ErrorKind::EditImport,
                    tr_fmt("Could not import the edit: {error}", &[("error", &error)]),
                ),
            }
            // Restore the editor's save target, including after a failed write.
            if current {
                match &asset.locator {
                    LibraryLocator::Desktop(path) => {
                        app.reload_desktop_library_document_after_reset(path.clone(), frame)
                    }
                    LibraryLocator::Android { uri } => app
                        .reload_android_library_document_after_reset(
                            uri,
                            &asset.display_name,
                            crate::app::ReloadAfter::EditImport,
                        ),
                }
            }
        },
    );
}

fn reset_status(total: usize, changed: usize, failures: &[String]) -> String {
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
                ("cleared", &total.saturating_sub(failures.len())),
                ("total", &total),
                ("details", &failures.join(" · ")),
            ],
        ),
    }
}

/// The action a Library edit transfer reports, kept whole so every status
/// sentence can be translated as one piece.
enum LibraryEditVerb {
    PastedAdjustments,
    AppliedPreset(String),
    RemovedFilmNegative,
    AppliedFilmNegative,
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
    }
}

fn finish_library_edit_transfer(
    app: &mut CalibRawApp,
    verb: LibraryEditVerb,
    total: usize,
    outcome: crate::app::LibraryEditTransferOutcome,
    context: &egui::Context,
) {
    let crate::app::LibraryEditTransferOutcome {
        completed,
        ai_refresh,
        failures,
        saved,
    } = outcome;
    for (id, edited) in saved {
        app.library.show_saved_edit_state(&id, edited);
    }
    app.library.clear_selection();
    app.library.refresh(context);
    let status = edit_transfer_status(&verb, completed, total, &failures);
    if matches!(verb, LibraryEditVerb::PastedAdjustments) {
        report_adjustment_status(app, context, status);
    } else {
        app.library.status = status;
    }
    app.library.ai_mask_refresh_prompt =
        (!ai_refresh.is_empty()).then_some(LibraryAiMaskRefreshPrompt { assets: ai_refresh });
}

pub(super) fn report_adjustment_status(app: &mut CalibRawApp, ctx: &egui::Context, status: String) {
    if app.ui.active_tab == crate::app::AppTab::Develop {
        let until = ctx.input(|input| input.time) + 3.5;
        app.library.develop_adjustment_feedback = Some((status.clone(), until));
    }
    app.library.status = status;
}

pub(crate) fn show_develop_adjustment_feedback(ui: &mut Ui, app: &mut CalibRawApp) {
    let Some((message, until)) = &app.library.develop_adjustment_feedback else {
        return;
    };
    let remaining = until - ui.input(|input| input.time);
    if remaining <= 0.0 {
        app.library.develop_adjustment_feedback = None;
        return;
    }
    let top = moduwu_design::Metrics::of(ui.ctx()).toolbar_height + 20.0;
    let width = (ui.ctx().content_rect().width() - 48.0).clamp(1.0, 440.0);
    egui::Area::new(egui::Id::new("develop-adjustment-feedback"))
        .order(egui::Order::Foreground)
        .interactable(false)
        .anchor(Align2::CENTER_TOP, egui::vec2(0.0, top))
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(width);
                ui.label(message);
            });
        });
    ui.ctx()
        .request_repaint_after(Duration::from_secs_f64(remaining));
}

pub(super) fn start_library_ai_mask_refresh_for_assets(
    app: &mut CalibRawApp,
    assets: Vec<LibraryAsset>,
    frame: &eframe::Frame,
) {
    start_local_library_ai_mask_refresh(app, &assets, frame);
}
