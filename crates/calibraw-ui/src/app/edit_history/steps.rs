//! What each step of the edit history changed, as the History panel lists
//! it: each value by the name of its control, with what it was and became,
//! as the control shows them.
use super::EditSnapshot;
use crate::app::SidebarTab;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{AdjustmentGroup, LoadedRaw};

/// The most changes a step keeps; one that changed more (a preset, Reset
/// all) lists these and how many more there were.
const MAX_LISTED_CHANGES: usize = 24;

/// A card or tool a history step can change. A step's icon is that of the
/// tool its first change was made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditPart {
    Crop,
    Masks,
    Retouch,
    CameraProfile,
    Light,
    ToneCurve,
    Lut,
    CameraMatch,
    Color,
    ColorGrading,
    Detail,
    Effects,
    ColorMixer,
    Calibration,
    FilmNegative,
    LensCorrections,
    /// RAW decoding settings no card owns (black point, demosaic,
    /// highlight reconstruction).
    Processing,
}

impl EditPart {
    /// The tool's name or the card's title, in English: the key [`tr`]
    /// translates.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Crop => "Crop",
            Self::Masks => "Masks",
            Self::Retouch => "Retouch",
            Self::CameraProfile => "Camera profile",
            Self::Light => "Light",
            Self::ToneCurve => "Tone curve",
            Self::Lut => "LUT",
            Self::CameraMatch => crate::app::CAMERA_MATCH_CARD_TITLE,
            Self::Color => "Color",
            Self::ColorGrading => "Color grading",
            Self::Detail => "Detail",
            Self::Effects => "Effects",
            Self::ColorMixer => "Color mixer",
            Self::Calibration => "Calibration",
            Self::FilmNegative => crate::app::FILM_NEGATIVE_CARD_TITLE,
            Self::LensCorrections => "Lens corrections",
            // The Edit panel, which most of these settings live beside.
            Self::Processing => "Edit",
        }
    }

    pub(super) const fn of_group(group: AdjustmentGroup) -> Self {
        match group {
            AdjustmentGroup::Light => Self::Light,
            AdjustmentGroup::ToneCurve => Self::ToneCurve,
            AdjustmentGroup::Color => Self::Color,
            AdjustmentGroup::ColorGrading => Self::ColorGrading,
            AdjustmentGroup::Detail => Self::Detail,
            AdjustmentGroup::Effects => Self::Effects,
            AdjustmentGroup::ColorMixer => Self::ColorMixer,
            AdjustmentGroup::Calibration => Self::Calibration,
        }
    }

    /// The rail tool the change was made with.
    const fn tool(self) -> SidebarTab {
        match self {
            Self::Crop => SidebarTab::Crop,
            Self::Masks => SidebarTab::Masks,
            Self::Retouch => SidebarTab::Inpainting,
            _ => SidebarTab::Adjustments,
        }
    }
}

/// Part of a changed value's name: a key [`tr`] translates, or text the user
/// wrote (a mask's name) or a value shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Label {
    Key(&'static str),
    Text(String),
}

impl Label {
    fn text(&self) -> &str {
        match self {
            Self::Key(key) => tr(key),
            Self::Text(text) => text,
        }
    }
}

/// How a value changed.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Change {
    /// From one value to another, as its control shows them.
    Values(Label, Label),
    /// Something added or removed, by a key such as "Added".
    Note(&'static str),
    /// Changed in a way that has no single value: a curve, a shape.
    Changed,
}

/// One value a step changed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ValueChange {
    pub(super) part: EditPart,
    /// Its name, outermost first: the mask or effect it belongs to, the
    /// section, then the control.
    pub(super) path: Vec<Label>,
    pub(super) change: Change,
}

impl ValueChange {
    fn name(&self) -> String {
        let mut name = String::new();
        for label in &self.path {
            if !name.is_empty() {
                name.push_str(" · ");
            }
            name.push_str(label.text());
        }
        name
    }

    fn values(&self) -> Option<String> {
        match &self.change {
            Change::Values(before, after) => Some(format!("{} → {}", before.text(), after.text())),
            Change::Note(note) => Some(tr(note).to_owned()),
            Change::Changed => None,
        }
    }
}

/// What one state of the edit history changed from the state before it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EditStep {
    /// The edit as the photo opened: the oldest state of its history.
    Opened,
    Changed {
        /// The first [`MAX_LISTED_CHANGES`], in panel order.
        changes: Vec<ValueChange>,
        /// How many changes there were in all.
        count: usize,
    },
}

impl EditStep {
    /// The step that leads from `previous` to `next`. `next` shares
    /// `previous`'s mask stack and Retouch edits where they did not change
    /// (`EditSnapshot::capture_successor`). `raw`, the open photo, gives the
    /// white balance in kelvin.
    pub(super) fn between(
        previous: &EditSnapshot,
        next: &EditSnapshot,
        raw: Option<&LoadedRaw>,
    ) -> Self {
        let mut changes = super::step_changes::between(previous, next, raw);
        let count = changes.len();
        changes.truncate(MAX_LISTED_CHANGES);
        Self::Changed { changes, count }
    }

    /// The step's name: "Opened", the value it changed, or the first of
    /// several and how many more.
    pub(crate) fn title(&self) -> String {
        let Self::Changed { changes, count } = self else {
            return tr("Opened").to_owned();
        };
        let Some(first) = changes.first() else {
            return tr(EditPart::Processing.name()).to_owned();
        };
        match count - 1 {
            0 => first.name(),
            more => tr_fmt(
                "{first} and {count} more",
                &[("first", &first.name()), ("count", &more)],
            ),
        }
    }

    /// What the value became, after what it was ("+0.00 → +0.50"), for a
    /// step that changed one value that has one.
    pub(crate) fn values(&self) -> Option<String> {
        match self {
            Self::Changed { changes, count: 1 } => changes.first().and_then(ValueChange::values),
            _ => None,
        }
    }

    /// Every change of the step, one per line, for its tooltip.
    pub(crate) fn details(&self) -> String {
        let Self::Changed { changes, count } = self else {
            return self.title();
        };
        let mut lines: Vec<String> = changes
            .iter()
            .map(|change| match change.values() {
                Some(values) => format!("{}: {values}", change.name()),
                None => change.name(),
            })
            .collect();
        if *count > changes.len() {
            lines.push(tr_fmt(
                "…and {count} more",
                &[("count", &(count - changes.len()))],
            ));
        }
        lines.join("\n")
    }

    /// The icon of the rail tool the step was made with; a photo for
    /// [`Self::Opened`].
    pub(crate) fn glyph(&self) -> &'static str {
        let part = match self {
            Self::Opened => return egui_phosphor::bold::IMAGE,
            Self::Changed { changes, .. } => changes.first().map(|change| change.part),
        };
        part.map_or(SidebarTab::Adjustments, EditPart::tool)
            .glyph()
            .glyph()
    }
}
