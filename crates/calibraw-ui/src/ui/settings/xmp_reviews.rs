//! The rows that choose how ratings, flags and color labels use XMP files,
//! where the platform offers them (`PlatformCaps::xmp_reviews`), and the
//! dialog that names the labels.

use super::{Setting, Settings};
use crate::app::{CalibRawApp, SettingsDialog};
use crate::i18n::tr;
use crate::sidecar::xmp_review::{LabelNames, XmpReviewSync, XmpSidecarName};
use crate::sidecar::ColorLabel;
use crate::ui::library::color_label_name;
use eframe::egui::{self, Ui};

const FIELD_WIDTH: f32 = 220.0;

impl Settings {
    pub(super) fn show_xmp_reviews(ui: &mut Ui, app: &mut CalibRawApp, setting: &Setting) {
        let mut settings = app.preferences.xmp_review.clone();
        moduwu_design::form_combo_with_help(
            ui,
            tr(setting.label),
            setting.key,
            sync_label(settings.sync),
            FIELD_WIDTH,
            sync_description(settings.sync),
            |ui| {
                for option in [
                    XmpReviewSync::Off,
                    XmpReviewSync::Read,
                    XmpReviewSync::ReadWrite,
                ] {
                    moduwu_design::combo_value(ui, &mut settings.sync, option, sync_label(option))
                        .on_hover_text(sync_description(option));
                }
            },
        );
        if settings.sync != XmpReviewSync::Off {
            moduwu_design::form_combo_with_help(
                ui,
                tr("XMP file name"),
                "settings-xmp-sidecar-name",
                name_example(settings.sidecar_name),
                FIELD_WIDTH,
                tr("The name looked for first and given to new XMP files. darktable and digiKam keep the photo's extension; Lightroom and Capture One drop it, so a RAW and a JPEG of the same name share one file."),
                |ui| {
                    for option in [XmpSidecarName::WithExtension, XmpSidecarName::Basename] {
                        moduwu_design::combo_value(
                            ui,
                            &mut settings.sidecar_name,
                            option,
                            name_example(option),
                        );
                    }
                },
            );
        }
        // Exports carry the names too, whatever the choice above.
        moduwu_design::form_row_with_help(
            ui,
            tr("Color label names"),
            FIELD_WIDTH,
            label_names_help(),
            |ui, _| {
                if moduwu_design::secondary_button(ui, tr("Manage…")).clicked() {
                    app.ui.label_name_drafts = ColorLabel::COLORS
                        .map(|label| settings.label_names.custom(label).to_owned());
                    app.ui.settings_dialog = Some(SettingsDialog::LabelNames);
                }
            },
        );
        app.set_xmp_review_settings(settings);
    }

    /// The dialog that names the color labels. The names apply together, as
    /// each change reads the library's XMP files again.
    pub(super) fn show_label_names_dialog(ctx: &egui::Context, app: &mut CalibRawApp) {
        if app.ui.settings_dialog != Some(SettingsDialog::LabelNames) {
            return;
        }
        let mut choice = moduwu_design::DialogAction::None;
        moduwu_design::Dialog::new("settings-label-names", tr("Color label names"))
            .show_with_footer(
                ctx,
                |ui| {
                    ui.add(egui::Label::new(label_names_help()).wrap());
                    let drafts = &mut app.ui.label_name_drafts;
                    for (label, draft) in ColorLabel::COLORS.into_iter().zip(drafts) {
                        ui.label(color_label_name(label));
                        let english = label.english_name().unwrap_or_default();
                        let id = ("settings-label-name", english);
                        moduwu_design::dialog_text_field(ui, draft, id, english);
                    }
                },
                |ui| {
                    choice = moduwu_design::dialog_confirmation_actions(
                        ui,
                        tr("Cancel"),
                        tr("Apply"),
                        true,
                        false,
                        moduwu_design::DialogKeyboard::CONFIRM_ON_ENTER,
                    );
                },
            );
        match choice {
            moduwu_design::DialogAction::None => return,
            moduwu_design::DialogAction::Cancel => {}
            moduwu_design::DialogAction::Confirm => {
                let mut label_names = LabelNames::default();
                for (label, draft) in ColorLabel::COLORS
                    .into_iter()
                    .zip(&app.ui.label_name_drafts)
                {
                    label_names.set_custom(label, draft);
                }
                app.set_xmp_review_settings(crate::sidecar::xmp_review::XmpReviewSettings {
                    label_names,
                    ..app.preferences.xmp_review.clone()
                });
            }
        }
        app.ui.settings_dialog = None;
    }
}

fn label_names_help() -> &'static str {
    tr("Lightroom saves a color label under its name, in its own language or as you renamed it. Enter the names your other apps use; an empty field stands for the English name.")
}

fn sync_label(sync: XmpReviewSync) -> &'static str {
    match sync {
        XmpReviewSync::Off => tr("Off"),
        XmpReviewSync::Read => tr("Read"),
        XmpReviewSync::ReadWrite => tr("Read and write"),
    }
}

fn sync_description(sync: XmpReviewSync) -> &'static str {
    match sync {
        XmpReviewSync::Off => tr("Ratings are kept in CalibRaw's own sidecar files only."),
        XmpReviewSync::Read => tr("Photos without CalibRaw edits or ratings show the rating their XMP file records. Changes are saved only to CalibRaw's own files."),
        XmpReviewSync::ReadWrite => tr("The rating in a photo's XMP file wins, and every change is saved to it too. Everything else in the file is kept."),
    }
}

/// The name of the sidecar of an example photo, the same in every language.
fn name_example(name: XmpSidecarName) -> &'static str {
    match name {
        XmpSidecarName::WithExtension => "IMG_0001.CR3.xmp",
        XmpSidecarName::Basename => "IMG_0001.xmp",
    }
}
