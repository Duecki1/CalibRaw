//! Filtering by how a photo was taken: camera, lens, ISO and focal length.

use super::super::LibraryAssetMetadata;
use crate::i18n::{tr, tr_fmt};
use std::collections::BTreeSet;

/// The ranges a capture setting is filtered by. A setting is compared as its
/// nearest whole number, so a zoom at 34.6 mm counts as 35 mm.
///
/// Choices are numbered by [`Self::choice_of`]: 0 for photos whose setting is
/// unknown, 1 below the first start, then one from each start to the next.
pub(super) struct SettingRanges<const STARTS: usize> {
    starts: [u32; STARTS],
    /// Written after every value, such as " mm".
    unit: &'static str,
}

/// Full stops from the base ISO of most cameras to where noise dominates.
pub(super) const ISO_RANGES: SettingRanges<6> = SettingRanges {
    starts: [200, 400, 800, 1600, 3200, 6400],
    unit: "",
};
pub(super) const ISO_CHOICES: usize = ISO_RANGES.choice_count();

/// The lens's own focal length, not its 35 mm equivalent, which the metadata
/// does not hold.
pub(super) const FOCAL_LENGTH_RANGES: SettingRanges<5> = SettingRanges {
    starts: [20, 35, 70, 135, 300],
    unit: " mm",
};
pub(super) const FOCAL_LENGTH_CHOICES: usize = FOCAL_LENGTH_RANGES.choice_count();

impl<const STARTS: usize> SettingRanges<STARTS> {
    const fn choice_count(&self) -> usize {
        STARTS + 2
    }

    /// The choice `value` belongs to; a file without the setting reads as 0.
    pub(super) fn choice_of(&self, value: f32) -> usize {
        if !value.is_finite() || value <= 0.0 {
            return 0;
        }
        let value = value.round();
        1 + self
            .starts
            .iter()
            .take_while(|start| value >= **start as f32)
            .count()
    }

    /// Every choice's label, in the order of their numbers.
    pub(super) fn labels(&self) -> Vec<String> {
        let unit = self.unit;
        let with_unit = |value: u32| format!("{value}{unit}");
        let first = self.starts[0];
        let last = self.starts[STARTS - 1];
        let between = self
            .starts
            .windows(2)
            .map(|range| format!("{}–{}{unit}", range[0], range[1] - 1));
        [
            tr("Unknown").to_owned(),
            tr_fmt("Under {value}", &[("value", &with_unit(first))]),
        ]
        .into_iter()
        .chain(between)
        .chain([tr_fmt("{value} and over", &[("value", &with_unit(last))])])
        .collect()
    }
}

/// A piece of equipment photos are filtered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::library) enum Equipment {
    Camera,
    Lens,
}

impl Equipment {
    /// What `photo` names, as the Info panel shows it; `None` when its file
    /// names none or has not been read yet.
    pub(in crate::ui::library) fn of(self, photo: &LibraryAssetMetadata) -> &Option<String> {
        match self {
            Self::Camera => &photo.camera,
            Self::Lens => &photo.lens,
        }
    }
}

/// The cameras or lenses to show, by name; `None` stands for photos that name
/// none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct NameChoices(BTreeSet<Option<String>>);

impl NameChoices {
    /// The most characters of a name a menu row shows beside its label.
    const SHORT_NAME_CHARS: usize = 24;

    pub(super) fn any(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn has(&self, name: &Option<String>) -> bool {
        self.0.contains(name)
    }

    pub(super) fn toggle(&mut self, name: Option<String>) {
        if !self.0.remove(&name) {
            self.0.insert(name);
        }
    }

    fn shows(&self, name: &Option<String>) -> bool {
        !self.any() || self.has(name)
    }

    /// The names to offer: those of `photos`, and those chosen before the
    /// folder changed, so that they can be taken back. Photos without a name
    /// come last.
    pub(super) fn offered(&self, photos: BTreeSet<Option<String>>) -> Vec<Option<String>> {
        let mut offered: Vec<_> = photos.union(&self.0).cloned().collect();
        // `None` sorts before every name.
        if offered.first().is_some_and(Option::is_none) {
            offered.rotate_left(1);
        }
        offered
    }

    /// The names shown, or `None` for all.
    pub(super) fn summary(&self) -> Option<String> {
        self.any().then(|| {
            let names: Vec<&str> = self.0.iter().map(name_label).collect();
            names.join(", ")
        })
    }

    /// [`Self::summary`] for a menu row, which grows with its text: the first
    /// name, shortened, and how many more there are.
    pub(super) fn short_summary(&self) -> Option<String> {
        let first = name_label(self.0.first()?);
        let mut summary: String = first.chars().take(Self::SHORT_NAME_CHARS).collect();
        if summary.len() < first.len() {
            summary.push('…');
        }
        if self.0.len() > 1 {
            summary.push_str(&format!(" +{}", self.0.len() - 1));
        }
        Some(summary)
    }
}

/// How a filter lists a camera or lens.
pub(super) fn name_label(name: &Option<String>) -> &str {
    name.as_deref().unwrap_or_else(|| tr("Unknown"))
}

/// The capture filters. An empty selection means all values; choices within
/// one are combined with OR, and the filters with AND.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct CaptureFilter {
    pub(super) cameras: NameChoices,
    pub(super) lenses: NameChoices,
    /// Numbered by [`ISO_RANGES`].
    pub(super) iso: [bool; ISO_CHOICES],
    /// Numbered by [`FOCAL_LENGTH_RANGES`].
    pub(super) focal_length: [bool; FOCAL_LENGTH_CHOICES],
}

impl CaptureFilter {
    pub(super) fn active(&self) -> bool {
        self.cameras.any()
            || self.lenses.any()
            || super::any_selected(&self.iso)
            || super::any_selected(&self.focal_length)
    }

    pub(super) fn matches(&self, photo: &LibraryAssetMetadata) -> bool {
        self.cameras.shows(Equipment::Camera.of(photo))
            && self.lenses.shows(Equipment::Lens.of(photo))
            && super::allows(&self.iso, ISO_RANGES.choice_of(photo.iso_speed))
            && super::allows(
                &self.focal_length,
                FOCAL_LENGTH_RANGES.choice_of(photo.focal_length),
            )
    }
}
