//! The table of a photo's details: Info shows it for the open photo, the
//! library's Quick preview for one that is not open.

use super::capture_format::{
    format_capture_date, format_flash, format_focus_distance, CaptureDetail,
};
use crate::i18n::tr;
use crate::pipeline::CaptureMetadata;
use eframe::egui::{self, Ui};
use std::path::Path;

/// What the table says of a detail that not every photo has.
pub(crate) enum Detail {
    Recorded(String),
    NotRecorded,
    /// The file has not been read for it. Its row is empty, so the rows below
    /// stay in place when it arrives.
    Unread,
}

impl From<Option<String>> for Detail {
    fn from(value: Option<String>) -> Self {
        value.map_or(Self::NotRecorded, Self::Recorded)
    }
}

/// What has been read of a photo's EXIF.
pub(crate) enum Exif<'a> {
    Read {
        capture: &'a CaptureMetadata,
        /// In metres; 0 when the file has none.
        focus_distance: f32,
    },
    Unreadable,
    Unread,
}

/// The Capture and Equipment sections. `setting` says what is known of each
/// setting, which a view may know before the rest of the EXIF.
pub(crate) fn show_capture(
    ui: &mut Ui,
    setting: impl Fn(CaptureDetail) -> Detail,
    exif: &Exif<'_>,
) {
    let recorded = |value: fn(&CaptureMetadata, f32) -> Option<String>| match *exif {
        Exif::Read {
            capture,
            focus_distance,
        } => value(capture, focus_distance).into(),
        Exif::Unreadable => Detail::NotRecorded,
        Exif::Unread => Detail::Unread,
    };
    let setting_rows = |ui: &mut Ui, details: &[CaptureDetail]| {
        for detail in details {
            detail_row(ui, detail.label(), &setting(*detail));
        }
    };
    moduwu_design::titled_section(ui, tr("Capture"), |ui| {
        let date = recorded(|capture, _| format_capture_date(&capture.exif_dates));
        detail_row(ui, "Date", &date);
        setting_rows(
            ui,
            &[
                CaptureDetail::Iso,
                CaptureDetail::ShutterSpeed,
                CaptureDetail::Aperture,
                CaptureDetail::FocalLength,
            ],
        );
        let focus_distance = recorded(|_, focus_distance| format_focus_distance(focus_distance));
        detail_row(ui, "Focus distance", &focus_distance);
        let flash = recorded(|capture, _| capture.flash.map(format_flash));
        detail_row(ui, "Flash", &flash);
    });
    moduwu_design::titled_section(ui, tr("Equipment"), |ui| {
        setting_rows(ui, &[CaptureDetail::Camera, CaptureDetail::Lens]);
    });
}

/// The rows of where the photo's file is and how large it is, as far as known.
pub(crate) fn file_rows(ui: &mut Ui, folder: Option<&Path>, bytes: Option<u64>) {
    if let Some(folder) = folder {
        metadata_row(ui, "Location", &folder.display().to_string());
    }
    if let Some(bytes) = bytes {
        metadata_row(ui, "File size", &format_file_size(bytes));
    }
}

/// The rows of the photo's size in pixels.
pub(crate) fn dimension_rows(ui: &mut Ui, [width, height]: [u32; 2]) {
    metadata_row(ui, "Dimensions", &pixel_size(width, height));
    let megapixels = f64::from(width) * f64::from(height) / 1_000_000.0;
    metadata_row(ui, "Resolution", &format!("{megapixels:.1} MP"));
}

/// The Description section, for a photo that names its creator or has a
/// caption.
pub(crate) fn show_description(ui: &mut Ui, capture: &CaptureMetadata) {
    let (creator, caption) = (capture.artist.trim(), capture.description.trim());
    if creator.is_empty() && caption.is_empty() {
        return;
    }
    moduwu_design::titled_section(ui, tr("Description"), |ui| {
        if !creator.is_empty() {
            metadata_row(ui, "Creator", creator);
        }
        if !caption.is_empty() {
            metadata_row(ui, "Caption", caption);
        }
    });
}

/// A row of the table: `label`, translated, in weak caption text, centred on
/// the first line of `value` in body text, as the type scale pairs them.
pub(crate) fn metadata_row(ui: &mut Ui, label: &'static str, value: &str) {
    let label_width = (ui.available_width() * 0.36).clamp(92.0, 132.0);
    let line_gap = ui.text_style_height(&egui::TextStyle::Body)
        - ui.text_style_height(&egui::TextStyle::Small);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(label_width);
                ui.add_space((line_gap * 0.5).max(0.0));
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(tr(label))
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    )
                    .wrap(),
                );
            },
        );
        ui.add(egui::Label::new(value).wrap());
    });
    ui.add_space(moduwu_design::SPACE_XXS);
}

fn detail_row(ui: &mut Ui, label: &'static str, detail: &Detail) {
    let value = match detail {
        Detail::Recorded(value) => value,
        Detail::NotRecorded => tr("Not recorded"),
        Detail::Unread => "",
    };
    metadata_row(ui, label, value);
}

/// An image's width and height, as this table and the Export and Crop panels
/// show them.
pub(crate) fn pixel_size(width: u32, height: u32) -> String {
    format!("{width} × {height} px")
}

/// The format a file's name tells: its extension in capitals, or "RAW".
pub(crate) fn format_name(file_name: &str) -> String {
    Path::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .filter(|extension| !extension.is_empty())
        .map_or_else(|| "RAW".to_owned(), str::to_uppercase)
}

fn format_file_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
