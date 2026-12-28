//! Color labels in XMP, which every app stores in its own way.
//!
//! - `xmp:Label` holds a name of the app's choosing: Lightroom Classic writes
//!   the name its active label set gives the color, translated with its
//!   language ("Rot"). [`LabelNames`] says which name means which color; a
//!   name it does not know is no label here and stays in the file.
//! - `digiKam:ColorLabel` holds a number: 0 none, 1 red, 2 orange, 3 yellow,
//!   4 green, 5 blue, 6 magenta, 7 gray, 8 black, 9 white (`ColorLabel` in
//!   digiKam's `core/app/utils/digikam_globals.h`).
//! - `darktable:colorlabels` lists numbers: 0 red, 1 yellow, 2 green, 3 blue,
//!   4 purple (darktable's `src/common/colorlabels.h`). CalibRaw has one label
//!   per photo and reads the first.

use crate::sidecar::ColorLabel;
use serde::{Deserialize, Serialize};

/// The names the color labels have in `xmp:Label`, as the user gave them; an
/// empty one stands for the English name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct LabelNames {
    red: String,
    yellow: String,
    green: String,
    blue: String,
    purple: String,
}

impl LabelNames {
    /// The longest name kept, in characters. A longer one in a file matches
    /// no label.
    pub const MAX_CHARS: usize = 64;

    /// The English names, which darktable, digiKam and Lightroom Classic in
    /// English write.
    pub const fn english() -> Self {
        Self {
            red: String::new(),
            yellow: String::new(),
            green: String::new(),
            blue: String::new(),
            purple: String::new(),
        }
    }

    /// The name the user gave `label`; empty for its English name and for
    /// [`ColorLabel::None`].
    pub fn custom(&self, label: ColorLabel) -> &str {
        match label {
            ColorLabel::None => "",
            ColorLabel::Red => &self.red,
            ColorLabel::Yellow => &self.yellow,
            ColorLabel::Green => &self.green,
            ColorLabel::Blue => &self.blue,
            ColorLabel::Purple => &self.purple,
        }
    }

    /// Names `label` `name`, trimmed and shortened to [`Self::MAX_CHARS`];
    /// nothing for [`ColorLabel::None`].
    pub fn set_custom(&mut self, label: ColorLabel, name: &str) {
        let field = match label {
            ColorLabel::None => return,
            ColorLabel::Red => &mut self.red,
            ColorLabel::Yellow => &mut self.yellow,
            ColorLabel::Green => &mut self.green,
            ColorLabel::Blue => &mut self.blue,
            ColorLabel::Purple => &mut self.purple,
        };
        *field = shortened(name);
    }

    /// The name `label` is saved under; `None` for [`ColorLabel::None`].
    pub(super) fn name(&self, label: ColorLabel) -> Option<&str> {
        let custom = self.custom(label).trim();
        if custom.is_empty() {
            label.english_name()
        } else {
            Some(custom)
        }
    }

    /// The label called `name`, in any letter case: by the user's names, else
    /// by the English ones.
    pub(super) fn label(&self, name: &str) -> Option<ColorLabel> {
        let name = name.trim().to_lowercase();
        let is_name = |candidate: &str| candidate.trim().to_lowercase() == name;
        ColorLabel::COLORS
            .into_iter()
            .find(|label| {
                let custom = self.custom(*label);
                !custom.trim().is_empty() && is_name(custom)
            })
            .or_else(|| {
                ColorLabel::COLORS
                    .into_iter()
                    .find(|label| label.english_name().is_some_and(is_name))
            })
    }
}

fn shortened(name: &str) -> String {
    name.trim().chars().take(LabelNames::MAX_CHARS).collect()
}

/// The label an XMP file records. A name is kept as written, so what a cache
/// holds stays true when [`LabelNames`] change.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RecordedLabel {
    Color(ColorLabel),
    Name(String),
}

impl RecordedLabel {
    /// What `xmp:Label` records; an empty one records that there is no label.
    pub(super) fn named(name: &str) -> Self {
        if name.trim().is_empty() {
            Self::Color(ColorLabel::None)
        } else {
            Self::Name(shortened(name))
        }
    }

    /// The label this is by `names`: none for a name they do not know.
    pub(super) fn label(&self, names: &LabelNames) -> ColorLabel {
        match self {
            Self::Color(label) => *label,
            Self::Name(name) => names.label(name).unwrap_or_default(),
        }
    }
}

/// The label a `digiKam:ColorLabel` stands for: none for the colors CalibRaw
/// does not have.
pub(super) fn from_digikam(raw: &str) -> Option<ColorLabel> {
    Some(match raw.trim().parse::<u8>().ok()? {
        1 => ColorLabel::Red,
        3 => ColorLabel::Yellow,
        4 => ColorLabel::Green,
        5 => ColorLabel::Blue,
        6 => ColorLabel::Purple,
        0 | 2 | 7..=9 => ColorLabel::None,
        _ => return None,
    })
}

pub(super) const fn digikam_number(label: ColorLabel) -> u8 {
    match label {
        ColorLabel::None => 0,
        ColorLabel::Red => 1,
        ColorLabel::Yellow => 3,
        ColorLabel::Green => 4,
        ColorLabel::Blue => 5,
        ColorLabel::Purple => 6,
    }
}

/// The label an item of `darktable:colorlabels` stands for.
pub(super) fn from_darktable(raw: &str) -> Option<ColorLabel> {
    let number = raw.trim().parse::<usize>().ok()?;
    ColorLabel::COLORS.get(number).copied()
}

/// `label`'s number in `darktable:colorlabels`; `None` for no label, which
/// darktable stores by leaving the list out.
pub(super) fn darktable_number(label: ColorLabel) -> Option<usize> {
    ColorLabel::COLORS.iter().position(|color| *color == label)
}
