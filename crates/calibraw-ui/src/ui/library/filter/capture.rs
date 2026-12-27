//! Filtering by how and when a photo was taken: ISO, focal length and date.

use super::super::LibraryAssetMetadata;
use crate::i18n::{tr, tr_fmt};
use jiff::civil::Date;
use std::collections::{BTreeMap, BTreeSet};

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

/// A calendar month, ordered by time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Month {
    year: i16,
    month: i8,
}

impl Month {
    fn of(day: Date) -> Self {
        Self {
            year: day.year(),
            month: day.month(),
        }
    }

    /// Written like the dates in the Info panel, "2026-12".
    pub(super) fn label(self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
    }
}

/// The days photos were taken on, by month.
pub(super) type DaysByMonth = BTreeMap<Month, BTreeSet<Date>>;

/// The dates to show. Each month chosen shows its chosen days, or all of them
/// when it has none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DateChoices(DaysByMonth);

impl DateChoices {
    pub(super) fn any(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    fn shows(&self, day: Date) -> bool {
        self.0
            .get(&Month::of(day))
            .is_some_and(|days| days.is_empty() || days.contains(&day))
    }

    pub(super) fn shows_whole_month(&self, month: Month) -> bool {
        self.0.get(&month).is_some_and(BTreeSet::is_empty)
    }

    /// Whether `day` itself was chosen, rather than its whole month.
    pub(super) fn has_day(&self, day: Date) -> bool {
        self.0
            .get(&Month::of(day))
            .is_some_and(|days| days.contains(&day))
    }

    /// Shows the whole month, in place of its chosen days, or none of it.
    pub(super) fn toggle_month(&mut self, month: Month) {
        if self.shows_whole_month(month) {
            self.0.remove(&month);
        } else {
            self.0.insert(month, BTreeSet::new());
        }
    }

    /// Adds the day to those shown of its month, or removes it. The first one
    /// takes the place of the whole month.
    pub(super) fn toggle_day(&mut self, day: Date) {
        let month = Month::of(day);
        let days = self.0.entry(month).or_default();
        if !days.remove(&day) {
            days.insert(day);
        } else if days.is_empty() {
            self.0.remove(&month);
        }
    }

    /// What is shown of `month`, or `None` when nothing is.
    pub(super) fn month_summary(&self, month: Month) -> Option<String> {
        self.0.get(&month).map(|days| match days.len() {
            0 => tr("All").to_owned(),
            _ => days
                .iter()
                .map(|day| format!("{:02}", day.day()))
                .collect::<Vec<_>>()
                .join(", "),
        })
    }

    /// The dates shown, newest first, such as "2026-12, 2026-11-03".
    pub(super) fn summary(&self) -> Option<String> {
        self.any().then(|| {
            self.0
                .iter()
                .rev()
                .flat_map(|(month, days)| {
                    let whole = days.is_empty().then(|| month.label());
                    whole
                        .into_iter()
                        .chain(days.iter().rev().map(Date::to_string))
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
    }

    /// The days to offer: those of `photos`, and those chosen before the
    /// folder changed, so that they can be taken back.
    pub(super) fn offered(&self, photo_days: Vec<Date>) -> DaysByMonth {
        let mut offered = self.0.clone();
        for day in photo_days {
            offered.entry(Month::of(day)).or_default().insert(day);
        }
        offered
    }
}

/// The capture filters. An empty selection means all values; choices within
/// one are combined with OR, and the three with AND.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct CaptureFilter {
    pub(super) dates: DateChoices,
    /// Numbered by [`ISO_RANGES`].
    pub(super) iso: [bool; ISO_CHOICES],
    /// Numbered by [`FOCAL_LENGTH_RANGES`].
    pub(super) focal_length: [bool; FOCAL_LENGTH_CHOICES],
}

impl CaptureFilter {
    pub(super) fn active(&self) -> bool {
        self.dates.any()
            || super::any_selected(&self.iso)
            || super::any_selected(&self.focal_length)
    }

    pub(super) fn matches(&self, photo: &LibraryAssetMetadata) -> bool {
        (!self.dates.any() || photo.day.is_some_and(|day| self.dates.shows(day)))
            && super::allows(&self.iso, ISO_RANGES.choice_of(photo.iso_speed))
            && super::allows(
                &self.focal_length,
                FOCAL_LENGTH_RANGES.choice_of(photo.focal_length),
            )
    }
}
