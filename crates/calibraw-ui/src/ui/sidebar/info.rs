use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::CfaKind;
use crate::ui::photo_details::{
    dimension_rows, file_rows, format_name, metadata_row, pixel_size, show_capture,
    show_description, Exif,
};

impl Sidebar {
    pub(crate) fn show_info(ui: &mut Ui, app: &CalibRawApp) {
        let Some(raw) = app.develop.photo_raw() else {
            ui.weak(tr("Open a photo to view its metadata."));
            return;
        };

        let file_name = Self::open_photo_name(app);
        moduwu_design::titled_section(ui, tr("File"), |ui| {
            metadata_row(ui, "Name", &file_name);
            metadata_row(
                ui,
                "Format",
                &source_format_description(&file_name, app.current_rendered_format(), raw),
            );
            metadata_row(
                ui,
                "Editing time",
                &crate::app::format_usage_duration(app.raw_edit_duration()),
            );
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
            if let Some(copy) = app.open_virtual_copy() {
                metadata_row(ui, "Virtual copy", &copy.number().to_string());
            }
            // A media-library photo is open from a temporary copy.
            if let Some(photo) = app.open_folder_photo() {
                let bytes = app.library.photo_file_bytes(photo);
                file_rows(ui, photo.path().parent(), bytes);
            }
        });

        let exif = Exif::Read {
            capture: &raw.capture_metadata,
            focus_distance: raw.focus_distance,
        };
        show_capture(ui, |detail| detail.value(raw).into(), &exif);

        moduwu_design::titled_section(ui, tr("Image"), |ui| {
            dimension_rows(ui, [raw.width, raw.height]);
            if !raw.is_display_referred_raster() {
                metadata_row(
                    ui,
                    "Sensor pattern",
                    match raw.cfa_kind {
                        // A linear DNG was demosaiced before it was saved.
                        _ if raw.is_camera_linear_raster() => tr("Demosaiced in camera"),
                        CfaKind::Bayer => "Bayer",
                        CfaKind::XTrans => "X-Trans",
                        CfaKind::Monochrome => tr("Monochrome"),
                    },
                );
            }

            let cropped = app
                .develop
                .geometry
                .crop_pixel_dimensions(raw.width, raw.height);
            if cropped != (raw.width, raw.height) {
                metadata_row(ui, "Cropped size", &pixel_size(cropped.0, cropped.1));
            }
        });

        show_description(ui, &raw.capture_metadata);
    }
}

/// "JPEG · rendered photo", "TIFF · rendered image", "DNG · linear RAW" (a DNG
/// the camera demosaiced before saving, as phones do) or "NEF · camera RAW".
fn source_format_description(
    file_name: &str,
    rendered: Option<crate::pipeline::RenderedImageFormat>,
    raw: &crate::pipeline::LoadedRaw,
) -> String {
    if let Some(format) = rendered {
        return tr_fmt("{format} · rendered photo", &[("format", &format.label())]);
    }
    let description = if raw.is_display_referred_raster() {
        "{format} · rendered image"
    } else if raw.is_camera_linear_raster() {
        "{format} · linear RAW"
    } else {
        "{format} · camera RAW"
    };
    tr_fmt(description, &[("format", &format_name(file_name))])
}

impl Sidebar {
    /// The open photo's file name, as Info shows it.
    pub(crate) fn open_photo_name(app: &CalibRawApp) -> String {
        display_file_name(
            app.develop.current_label.as_deref(),
            app.develop.current_path.as_deref(),
        )
    }
}

fn display_file_name(label: Option<&str>, path: Option<&std::path::Path>) -> String {
    label
        .filter(|label| !label.trim().is_empty())
        .and_then(|label| std::path::Path::new(label).file_name())
        .or_else(|| path.and_then(std::path::Path::file_name))
        .and_then(std::ffi::OsStr::to_str)
        .or_else(|| label.filter(|label| !label.trim().is_empty()))
        .unwrap_or_else(|| tr("Not available"))
        .to_owned()
}
