use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::ui::components::adjustment_slider::AdjustmentSlider;
use crate::ui::components::lut_browser::{CurrentLut, LutBrowser, LutCatalog, LutSelection};
use crate::ui::components::preview_list::ListHeight;

pub(super) fn show_library_export_settings_controls(
    ui: &mut Ui,
    format: &mut ExportFormat,
    settings: &mut ExportSettings,
    watermark: crate::app::WatermarkView<'_>,
    frame: crate::app::FrameView,
) -> crate::ui::sidebar::ExportControlsChange {
    // A batch exports photos of different sizes, so no one size shows.
    crate::ui::sidebar::export_settings_controls(
        ui,
        format,
        settings,
        crate::app::ExportFileSize::Unknown,
        None,
        watermark,
        frame,
    )
}

/// The LUT field of [`show_export_override_controls`].
#[derive(Clone, Copy)]
pub(super) struct ExportLutField<'a> {
    /// Whether there are LUTs to choose from.
    pub(super) available: bool,
    /// The file of the linked LUT folder being read to become the LUT.
    pub(super) picking: Option<&'a str>,
}

/// The preset and LUT a batch export applies to every photo. Returns whether
/// the list of LUTs was asked for.
pub(super) fn show_export_override_controls(
    ui: &mut Ui,
    choice: &mut crate::app::ExportOverrideChoice,
    presets: &[crate::presets::StoredPreset],
    lut: ExportLutField<'_>,
) -> bool {
    let mut choose_lut = false;
    if presets.is_empty() && !lut.available {
        return choose_lut;
    }
    const FIELD_WIDTH: f32 = 220.0;
    moduwu_design::titled_section(ui, tr("Apply to every photo"), |ui| {
        if !presets.is_empty() {
            let selected = choice
                .preset
                .as_deref()
                .and_then(|path| presets.iter().find(|stored| stored.path == path))
                .map_or_else(|| tr("None").to_owned(), preset_label);
            moduwu_design::form_combo_with_help(
                ui,
                tr("Preset"),
                "library-export-preset",
                selected,
                FIELD_WIDTH,
                tr("Applied on top of each photo's edit without changing it. Camera profile, lens correction and AI masks are left out."),
                |ui| {
                    moduwu_design::combo_value(ui, &mut choice.preset, None, tr("None"));
                    for stored in presets {
                        moduwu_design::combo_value(
                            ui,
                            &mut choice.preset,
                            Some(stored.path.clone()),
                            preset_label(stored),
                        );
                    }
                },
            );
        }
        if lut.available {
            let selected = match (lut.picking, &choice.look_lut) {
                (Some(path), _) => tr_fmt("Reading {name}…", &[("name", &path)]),
                (None, Some(entry)) => entry.name.clone(),
                (None, None) => tr("None").to_owned(),
            };
            let help = tr("Replaces each photo's LUT without changing its edit.");
            moduwu_design::form_row_with_help(ui, tr("LUT"), FIELD_WIDTH, help, |ui, width| {
                let height = moduwu_design::Metrics::of(ui.ctx()).control_height;
                choose_lut = ui
                    .allocate_ui(egui::vec2(width, height), |ui| {
                        moduwu_design::full_width_button(ui, selected)
                    })
                    .inner
                    .on_hover_text(help)
                    .clicked();
            });
            if choice.look_lut.is_some() {
                let mut percent = choice.look_amount * 100.0;
                if AdjustmentSlider::new(tr("LUT amount"), &mut percent, 0.0..=100.0)
                    .decimals(0)
                    .step(1.0)
                    .reset_to(crate::luts::LookLut::DEFAULT_AMOUNT * 100.0)
                    .show(ui)
                {
                    choice.look_amount = percent / 100.0;
                }
            }
        }
    });
    choose_lut
}

/// The dialog that chooses the LUT a batch export applies to every photo.
/// Returns the choice, or closes `browser` without one.
pub(super) fn show_export_lut_dialog(
    ctx: &egui::Context,
    browser: &mut Option<LutBrowser>,
    catalog: LutCatalog<'_>,
    current: Option<&crate::luts::LutEntry>,
) -> Option<crate::app::LutChoice> {
    const LIST_ROWS: f32 = 10.5;
    let open = browser.as_mut()?;
    let selection = LutSelection {
        current: current.map(|entry| CurrentLut {
            id: entry.id,
            name: &entry.name,
            missing: false,
        }),
        picking: None,
    };
    let mut chosen = None;
    let mut close = false;
    moduwu_design::Dialog::new("library-export-lut-dialog", tr("LUT")).show_with_footer(
        ctx,
        |ui| {
            open.show_search(ui, catalog);
            chosen = open
                .show_list(
                    ui,
                    "library-export-lut-list",
                    ListHeight::Rows(LIST_ROWS),
                    catalog,
                    selection,
                )
                .chosen;
        },
        |ui| {
            close = moduwu_design::secondary_button(ui, tr("Cancel")).clicked()
                || moduwu_design::dialog_keyboard_action(
                    ui,
                    moduwu_design::DialogKeyboard::CLOSE_ONLY,
                    false,
                ) == moduwu_design::DialogAction::Cancel;
        },
    );
    if chosen.is_some() || close {
        *browser = None;
    }
    chosen
}

fn preset_label(stored: &crate::presets::StoredPreset) -> String {
    format!("{} — {}", stored.preset.group(), stored.preset.name())
}

/// The templated export name stem for `source`, without an extension.
pub(super) fn library_export_stem(source: &Path, name_template: &str) -> String {
    let original_name = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("calibraw-export");
    let context = crate::export_naming::ExportNameContext::from_display_metadata(
        original_name,
        load_raw_display_metadata(source).ok(),
        crate::export_naming::edited_time_for_path(source),
    );
    crate::export_naming::render_export_stem_or_default(name_template, &context)
}

pub(super) fn library_export_jobs(
    paths: &[PathBuf],
    format: ExportFormat,
    name_template: &str,
    export_folder: &crate::export_folders::ExportFolderSetting,
) -> Option<Vec<(PathBuf, LibraryExportDestination)>> {
    if paths.is_empty() {
        return None;
    }
    if paths.len() == 1 {
        let source = &paths[0];
        let stem = library_export_stem(source, name_template);
        let directory = export_folder.start_directory(Some(source));
        let default_name =
            crate::export_naming::free_export_file_name(directory, &stem, format.extension());
        let destination = crate::ui::choose_export_file_path(format, &default_name, directory)?;
        return Some(vec![(
            source.clone(),
            LibraryExportDestination::Chosen(destination),
        )]);
    }

    let mut dialog = crate::platform::FileDialog::new();
    if let Some(directory) = export_folder.start_directory(paths.first().map(PathBuf::as_path)) {
        dialog = dialog.set_directory(directory);
    }
    let folder = dialog.pick_folder()?;
    // Names are numbered when each finished file is moved into place, so
    // photos sharing a stem and files that appear meanwhile both get the
    // next free name.
    Some(
        paths
            .iter()
            .map(|source| {
                let destination = LibraryExportDestination::InFolder {
                    folder: folder.clone(),
                    stem: library_export_stem(source, name_template),
                };
                (source.clone(), destination)
            })
            .collect(),
    )
}
