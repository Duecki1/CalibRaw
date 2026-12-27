//! How capture settings read as text, shared by the Info panel, the library's
//! hover card, the Develop toolbar and the export watermark's text, which
//! names them with [`CaptureDetail`] tokens.

use crate::pipeline::LoadedRaw;

/// Between the fields of a one-line metadata summary.
pub(crate) const FIELD_SEPARATOR: &str = " · ";

/// Metadata values are zero or non-finite when the file does not record them.
fn known(value: f32) -> Option<f32> {
    (value.is_finite() && value > 0.0).then_some(value)
}

pub(crate) fn format_aperture(value: f32) -> Option<String> {
    known(value).map(|value| format!("f/{value:.1}"))
}

pub(crate) fn format_shutter_speed(seconds: f32) -> Option<String> {
    known(seconds).map(|seconds| {
        if seconds < 0.5 {
            let denominator = (1.0 / seconds).round().max(1.0);
            format!("1/{denominator:.0} s")
        } else if (seconds - seconds.round()).abs() < 0.05 {
            format!("{seconds:.0} s")
        } else {
            format!("{seconds:.1} s")
        }
    })
}

pub(crate) fn format_iso(value: f32) -> Option<String> {
    known(value).map(|value| {
        if (value - value.round()).abs() < 0.05 {
            format!("ISO {value:.0}")
        } else {
            format!("ISO {value:.1}")
        }
    })
}

pub(crate) fn format_focal_length(value: f32) -> Option<String> {
    known(value).map(|value| {
        if (value - value.round()).abs() < 0.05 {
            format!("{value:.0} mm")
        } else {
            format!("{value:.1} mm")
        }
    })
}

/// When the photo was taken, out of its EXIF `dates`, as "2026-12-27 14:32:05" in the
/// camera's own time. The tags count in the order the Library sorts by: the original
/// date, the digitized date, then the file's.
pub(crate) fn format_capture_date(dates: &[(u16, String)]) -> Option<String> {
    [0x9003, 0x9004, 0x0132].into_iter().find_map(|tag| {
        dates
            .iter()
            .filter(|(candidate, _)| *candidate == tag)
            .find_map(|(_, value)| exif_date_text(value))
    })
}

/// EXIF writes a date as "YYYY:MM:DD HH:MM:SS", with spaces for the digits of an unknown
/// one (EXIF 2.32, DateTime). Some cameras write zeros for it, or `-` and `T` as separators.
fn exif_date_text(value: &str) -> Option<String> {
    let value = value.trim();
    let date = value.get(..10)?.replace(':', "-");
    let known = |part: &str| part.parse::<u32>().is_ok_and(|number| number > 0);
    if date.split('-').filter(|part| known(part)).count() != 3 {
        return None;
    }
    let time = value.get(11..19).filter(|time| {
        time.split(':').count() == 3 && time.split(':').all(|part| part.parse::<u32>().is_ok())
    });
    Some(match time {
        Some(time) => format!("{date} {time}"),
        None => date,
    })
}

/// A camera or lens name from its make and model, without the make twice
/// when the model already starts with it.
pub(crate) fn equipment_name(make: &str, model: &str) -> Option<String> {
    let make = make.trim();
    let model = model.trim();
    match (make.is_empty(), model.is_empty()) {
        (true, true) => None,
        (false, true) => Some(make.to_owned()),
        (true, false) => Some(model.to_owned()),
        (false, false)
            if model
                .to_ascii_lowercase()
                .starts_with(&make.to_ascii_lowercase()) =>
        {
            Some(model.to_owned())
        }
        (false, false) => Some(format!("{make} {model}")),
    }
}

/// A capture detail that text can name by its token, such as `{ISO}`, and
/// that each exported photo fills in with its own value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureDetail {
    Camera,
    Lens,
    Iso,
    ShutterSpeed,
    Aperture,
    FocalLength,
}

impl CaptureDetail {
    pub(crate) const ALL: [Self; 6] = [
        Self::Camera,
        Self::Lens,
        Self::Iso,
        Self::ShutterSpeed,
        Self::Aperture,
        Self::FocalLength,
    ];

    /// As the Info panel labels it.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Camera => "Camera",
            Self::Lens => "Lens",
            Self::Iso => "ISO",
            Self::ShutterSpeed => "Shutter speed",
            Self::Aperture => "Aperture",
            Self::FocalLength => "Focal length",
        }
    }

    /// The name between the token's braces. Saved in settings, so never
    /// renamed; the export name template uses the same names.
    const fn name(self) -> &'static str {
        match self {
            Self::Camera => "Camera",
            Self::Lens => "Lens",
            Self::Iso => "ISO",
            Self::ShutterSpeed => "ShutterSpeed",
            Self::Aperture => "Aperture",
            Self::FocalLength => "FocalLength",
        }
    }

    pub(crate) fn token(self) -> String {
        format!("{{{}}}", self.name())
    }

    /// `raw`'s value, as the Info panel shows it; `None` when the file does
    /// not record it.
    fn value(self, raw: &LoadedRaw) -> Option<String> {
        match self {
            Self::Camera => equipment_name(&raw.camera_make, &raw.camera_model),
            Self::Lens => equipment_name(&raw.lens_make, &raw.lens_model),
            Self::Iso => format_iso(raw.capture_metadata.iso_speed),
            Self::ShutterSpeed => format_shutter_speed(raw.capture_metadata.shutter_seconds),
            Self::Aperture => format_aperture(raw.aperture),
            Self::FocalLength => format_focal_length(raw.focal_length),
        }
    }

    /// `text` with each detail's token, in any letter case, replaced by
    /// `raw`'s value; a detail the file does not record becomes nothing.
    /// Other text in braces stays as it is.
    pub(crate) fn fill(text: &str, raw: &LoadedRaw) -> String {
        let mut filled = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            filled.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            let detail = after.find('}').and_then(|close| {
                Self::ALL
                    .into_iter()
                    .find(|detail| detail.name().eq_ignore_ascii_case(after[..close].trim()))
                    .map(|detail| (detail, close))
            });
            match detail {
                Some((detail, close)) => {
                    filled.push_str(&detail.value(raw).unwrap_or_default());
                    rest = &after[close + 1..];
                }
                None => {
                    filled.push('{');
                    rest = after;
                }
            }
        }
        filled.push_str(rest);
        filled
    }
}
