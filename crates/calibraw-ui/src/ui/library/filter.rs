use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::sidecar::PhotoFlag;
use crate::ui::guide::{anchors, Anchor};
use egui_phosphor::bold;
use moduwu_design::MenuItem;

mod capture;
use capture::{CaptureFilter, DateChoices, FOCAL_LENGTH_RANGES, ISO_RANGES};

/// Lists the days the library's photos were taken on, asked for only while
/// the Date filter is open.
type PhotoDays<'a> = &'a dyn Fn() -> Vec<jiff::civil::Date>;

/// An empty selection means all values; choices within a group are combined with OR.
/// The groups and the filename search are combined with AND.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct LibraryPhotoFilter {
    ratings: [bool; 6],
    /// In the order of `flag_labels`: picked, unflagged, rejected.
    flags: [bool; 3],
    /// In the order of `edit_labels`: edited, unedited.
    edits: [bool; 2],
    capture: CaptureFilter,
}

impl LibraryPhotoFilter {
    pub(super) fn active(&self) -> bool {
        any_selected(&self.ratings)
            || any_selected(&self.flags)
            || any_selected(&self.edits)
            || self.capture.active()
    }

    pub(super) fn matches(&self, photo: &LibraryAssetMetadata) -> bool {
        let flag = match photo.review.flag {
            PhotoFlag::Picked => 0,
            PhotoFlag::Unflagged => 1,
            PhotoFlag::Rejected => 2,
        };
        let edit = if photo.edited { 0 } else { 1 };
        allows(&self.ratings, usize::from(photo.review.rating.min(5)))
            && allows(&self.flags, flag)
            && allows(&self.edits, edit)
            && self.capture.matches(photo)
    }

    /// The ratings the filter shows, such as "5★, 4★", or `None` for all.
    fn rating_summary(&self) -> Option<String> {
        let labels = (0..=5).rev().map(|rating| {
            let label = match rating {
                0 => tr("unrated").to_owned(),
                _ => format!("{rating}★"),
            };
            (rating, label)
        });
        chosen_labels(&self.ratings, labels)
    }

    /// The flags the filter shows, such as "Pick, Reject", or `None` for all.
    fn flag_summary(&self) -> Option<String> {
        chosen_labels(&self.flags, flag_labels().into_iter().enumerate())
    }

    /// The edit states the filter shows, such as "Edited", or `None` for all.
    fn edit_summary(&self) -> Option<String> {
        chosen_labels(&self.edits, edit_labels().into_iter().enumerate())
    }

    /// The ISO ranges the filter shows, such as "200–399", or `None` for all.
    fn iso_summary(&self) -> Option<String> {
        chosen_labels(
            &self.capture.iso,
            ISO_RANGES.labels().into_iter().enumerate(),
        )
    }

    /// The focal lengths the filter shows, such as "35–69 mm", or `None` for
    /// all.
    fn focal_length_summary(&self) -> Option<String> {
        chosen_labels(
            &self.capture.focal_length,
            FOCAL_LENGTH_RANGES.labels().into_iter().enumerate(),
        )
    }

    pub(super) fn summary(&self) -> String {
        // A range or a date alone does not say what it is of.
        let named = |name: &str, summary: Option<String>| {
            summary.map(|summary| format!("{name}: {summary}"))
        };
        [
            self.rating_summary(),
            self.flag_summary(),
            self.edit_summary(),
            named(tr("Date"), self.capture.dates.summary()),
            named(tr("ISO"), self.iso_summary()),
            named(tr("Focal length"), self.focal_length_summary()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

/// The flag filter's labels, in the order of `LibraryPhotoFilter::flags`.
fn flag_labels() -> [String; 3] {
    [tr("Pick"), tr("Unflagged"), tr("Reject")].map(str::to_owned)
}

/// The edit filter's labels, in the order of `LibraryPhotoFilter::edits`.
fn edit_labels() -> [String; 2] {
    [tr("Edited"), tr("Unedited")].map(str::to_owned)
}

fn any_selected(choices: &[bool]) -> bool {
    choices.iter().any(|selected| *selected)
}

/// Whether a filter with these `choices` shows photos of the one numbered
/// `choice`.
fn allows(choices: &[bool], choice: usize) -> bool {
    !any_selected(choices) || choices[choice]
}

/// The labels of the selected `choices`, out of each choice's number and
/// label, or `None` when none is.
fn chosen_labels(
    choices: &[bool],
    labels: impl IntoIterator<Item = (usize, String)>,
) -> Option<String> {
    any_selected(choices).then(|| {
        labels
            .into_iter()
            .filter(|(choice, _)| choices[*choice])
            .map(|(_, label)| label)
            .collect::<Vec<_>>()
            .join(", ")
    })
}

/// The icon of what a sort key sorts by.
fn sort_key_icon(key: LibrarySortKey) -> &'static str {
    match key {
        LibrarySortKey::Date => bold::CALENDAR_BLANK,
        LibrarySortKey::Name => bold::TEXT_AA,
        LibrarySortKey::Size => bold::FILE,
        LibrarySortKey::Rating => bold::STAR,
        LibrarySortKey::Flag => bold::FLAG,
        LibrarySortKey::Edits => bold::SLIDERS_HORIZONTAL,
    }
}

/// Sort & filter, laid out like the other menus and the same on every
/// platform: what to sort by as a list that closes the menu once a choice is
/// made, and the direction as a switch below it; the RAW + JPEG switch; the
/// rating, flag, edit and capture filters, whose lists stay open for several
/// choices;
/// Clear filters; and, where the header has no room for the View menu, its
/// options. Only a list closes the menu, so a sheet gets a close button.
fn sort_filter_menu(
    ui: &mut Ui,
    sort: &mut LibrarySortOrder,
    filter: &mut LibraryPhotoFilter,
    photo_days: PhotoDays<'_>,
    stack_raw_companions: &mut bool,
    compact_view: Option<&mut LibraryView>,
) {
    moduwu_design::menu_title_with_close(ui, tr("Sort & filter"));
    let sort_icon = match sort.direction {
        LibrarySortDirection::Ascending => bold::SORT_ASCENDING,
        LibrarySortDirection::Descending => bold::SORT_DESCENDING,
    };
    let sort_item = MenuItem::new(tr("Sort by"))
        .icon(sort_icon)
        .value(sort.key.label());
    moduwu_design::submenu(ui, sort_item, |ui| {
        for key in LibrarySortKey::ALL {
            let item = MenuItem::new(key.label())
                .icon(sort_key_icon(key))
                .selected(sort.key == key);
            if ui.add(item).clicked() {
                if sort.key != key {
                    *sort = LibrarySortOrder::by(key);
                }
                ui.close();
            }
        }
    });
    // The key's usual order on the left, its reverse on the right.
    let usual = sort.key.usual_direction();
    let reversed = match usual {
        LibrarySortDirection::Ascending => LibrarySortDirection::Descending,
        LibrarySortDirection::Descending => LibrarySortDirection::Ascending,
    };
    ui.add_space(moduwu_design::SPACE_XS);
    let width = menu_choice_width(ui);
    moduwu_design::segmented_control(
        ui,
        &mut sort.direction,
        &[
            (usual, sort.key.direction_label(usual)),
            (reversed, sort.key.direction_label(reversed)),
        ],
        width,
    );
    moduwu_design::menu_checkbox_item_with_icon(
        ui,
        stack_raw_companions,
        bold::STACK,
        tr("Show only the RAW"),
    )
    .on_hover_text(tr(
        "Cameras shooting RAW+JPEG save both files. Show each pair once, \
             as the RAW, and hide the JPEG with the same name.",
    ));

    ui.separator();
    let filter_item = |label, icon, summary: Option<String>| {
        let summary = summary.unwrap_or_else(|| tr("All").to_owned());
        MenuItem::new(label).icon(icon).value(summary)
    };
    let item = filter_item(tr("Rating"), bold::STAR, filter.rating_summary());
    moduwu_design::submenu(ui, item, |ui| rating_filter_menu(ui, sort, filter));
    let item = filter_item(tr("Flag"), bold::FLAG, filter.flag_summary());
    moduwu_design::submenu(ui, item, |ui| flag_filter_menu(ui, sort, filter));
    let item = filter_item(tr("Edits"), bold::SLIDERS_HORIZONTAL, filter.edit_summary());
    // Unlike ratings and flags, choosing an edit state or a capture setting
    // does not sort by it: the photos shown then all share it.
    moduwu_design::submenu(ui, item, |ui| {
        choice_rows(ui, &mut filter.edits, edit_labels().into_iter().enumerate());
    });
    let item = filter_item(
        tr("Date"),
        bold::CALENDAR_BLANK,
        filter.capture.dates.summary(),
    );
    moduwu_design::submenu(ui, item, |ui| {
        date_filter_menu(ui, &mut filter.capture.dates, photo_days);
    });
    let item = filter_item(tr("ISO"), bold::SUN, filter.iso_summary());
    moduwu_design::submenu(ui, item, |ui| {
        choice_rows(
            ui,
            &mut filter.capture.iso,
            ISO_RANGES.labels().into_iter().enumerate(),
        );
    });
    let item = filter_item(
        tr("Focal length"),
        bold::RULER,
        filter.focal_length_summary(),
    );
    moduwu_design::submenu(ui, item, |ui| {
        choice_rows(
            ui,
            &mut filter.capture.focal_length,
            FOCAL_LENGTH_RANGES.labels().into_iter().enumerate(),
        );
    });
    let clear_item = MenuItem::new(tr("Clear filters")).icon(bold::ARROW_COUNTER_CLOCKWISE);
    if ui.add_enabled(filter.active(), clear_item).clicked() {
        *filter = LibraryPhotoFilter::default();
    }
    if let Some(view) = compact_view {
        ui.separator();
        view_menu_items(ui, view);
    }
}

/// How wide a menu's segmented choices are in a popup; a sheet gives them
/// its own width.
const MENU_CHOICE_WIDTH: f32 = 320.0;

fn menu_choice_width(ui: &Ui) -> f32 {
    if moduwu_design::menu_sheet_open(ui.ctx()) {
        ui.available_width().max(1.0)
    } else {
        MENU_CHOICE_WIDTH
    }
}

/// The View menu's options, each a segmented control like the app's tabs
/// under a static label. Choosing keeps the menu open, so several options can
/// be changed at once.
fn view_menu_items(ui: &mut Ui, view: &mut LibraryView) {
    let width = menu_choice_width(ui);
    let sizes = LibraryThumbnailSize::ALL.map(|size| (size, size.label()));
    view_choice(
        ui,
        tr("Thumbnail size"),
        &mut view.thumbnail_size,
        &sizes,
        width,
    );
    view_choice(
        ui,
        tr("Thumbnail shape"),
        &mut view.square_thumbnails,
        &[(false, tr("Original")), (true, tr("Square"))],
        width,
    );
    view_choice(
        ui,
        tr("Folders"),
        &mut view.include_subfolders,
        &[(false, tr("This folder")), (true, tr("Include subfolders"))],
        width,
    );
}

fn view_choice<T: PartialEq + Copy>(
    ui: &mut Ui,
    heading: &str,
    value: &mut T,
    options: &[(T, &str)],
    width: f32,
) {
    ui.add_space(moduwu_design::SPACE_XS);
    // Normal text, as `form_row` labels its segmented controls.
    ui.label(heading);
    moduwu_design::segmented_control(ui, value, options, width);
}

/// The header's View menu, where it has room for one: a button as tall as
/// the filename search beside it.
pub(super) fn view_popup(ui: &mut Ui, view: &mut LibraryView) {
    let response = moduwu_design::large_labelled_icon_button(
        ui,
        moduwu_design::ButtonKind::Secondary,
        Some(moduwu_design::Icon::Grid),
        tr("Size"),
        None,
    );
    anchors::mark(ui, Anchor::LibraryFind, response.rect);
    moduwu_design::dropdown_menu(&response, |ui| {
        moduwu_design::menu_title_with_close(ui, tr("Size"));
        view_menu_items(ui, view);
    });
}

/// "All", then a row for each choice's number and label; several can be
/// chosen.
fn choice_rows(
    ui: &mut Ui,
    choices: &mut [bool],
    labels: impl IntoIterator<Item = (usize, String)>,
) {
    if all_row(ui, any_selected(choices)) {
        choices.fill(false);
    }
    for (choice, label) in labels {
        let selected = &mut choices[choice];
        if ui.add(MenuItem::new(label).selected(*selected)).clicked() {
            *selected = !*selected;
        }
    }
}

/// The row that shows every photo again, checked while nothing is `chosen`.
/// Returns whether it was clicked.
fn all_row(ui: &mut Ui, chosen: bool) -> bool {
    ui.add(MenuItem::new(tr("All")).selected(!chosen)).clicked()
}

/// The ratings to show; several can be chosen. The first one chosen sorts by
/// rating, unless the photos already are.
fn rating_filter_menu(ui: &mut Ui, sort: &mut LibrarySortOrder, filter: &mut LibraryPhotoFilter) {
    let had_ratings = any_selected(&filter.ratings);
    let labels = (0..=5).rev().map(|rating| {
        let label = match rating {
            0 => tr("Unrated").to_owned(),
            1 => tr("1 star").to_owned(),
            _ => tr_fmt("{rating} stars", &[("rating", &rating)]),
        };
        (rating, label)
    });
    choice_rows(ui, &mut filter.ratings, labels);
    if !had_ratings && any_selected(&filter.ratings) && sort.key != LibrarySortKey::Rating {
        *sort = LibrarySortOrder::by(LibrarySortKey::Rating);
    }
}

/// The flags to show; several can be chosen. The first one chosen sorts by
/// flag, unless the photos are sorted by rating or flag already.
fn flag_filter_menu(ui: &mut Ui, sort: &mut LibrarySortOrder, filter: &mut LibraryPhotoFilter) {
    let had_flags = any_selected(&filter.flags);
    choice_rows(ui, &mut filter.flags, flag_labels().into_iter().enumerate());
    if !had_flags
        && any_selected(&filter.flags)
        && !any_selected(&filter.ratings)
        && sort.key != LibrarySortKey::Flag
    {
        *sort = LibrarySortOrder::by(LibrarySortKey::Flag);
    }
}

/// The tallest a popup's list of months or days grows before it scrolls.
const DATE_LIST_HEIGHT: f32 = 320.0;

/// The months photos were taken in, newest first; each opens its days, to
/// show the whole month or some of them. Several can be chosen.
fn date_filter_menu(ui: &mut Ui, dates: &mut DateChoices, photo_days: PhotoDays<'_>) {
    let offered = dates.offered(photo_days());
    if all_row(ui, dates.any()) {
        dates.clear();
    }
    date_list(ui, |ui| {
        for (month, days) in offered.iter().rev() {
            let mut item = MenuItem::new(month.label());
            if let Some(summary) = dates.month_summary(*month) {
                item = item.value(summary);
            }
            moduwu_design::submenu(ui, item, |ui| {
                let whole = dates.shows_whole_month(*month);
                let whole_item = MenuItem::new(tr("Whole month")).selected(whole);
                if ui.add(whole_item).clicked() {
                    dates.toggle_month(*month);
                }
                date_list(ui, |ui| {
                    for day in days.iter().rev() {
                        let item = MenuItem::new(day.to_string()).selected(dates.has_day(*day));
                        if ui.add(item).clicked() {
                            dates.toggle_day(*day);
                        }
                    }
                });
            });
        }
    });
}

/// Scrolls a list that can outgrow the window; a sheet scrolls by itself.
fn date_list(ui: &mut Ui, rows: impl FnOnce(&mut Ui)) {
    if moduwu_design::menu_sheet_open(ui.ctx()) {
        rows(ui);
    } else {
        egui::ScrollArea::vertical()
            .max_height(DATE_LIST_HEIGHT)
            .show(ui, rows);
    }
}

/// How Sort & filter shows in the header. Either button is as tall as the
/// filename search beside it, and selected while a filter is active.
pub(super) enum SortFilterButton<'a> {
    /// The icon and label.
    Labelled,
    /// The icon alone, for a narrow library whose menu also holds the View
    /// options.
    Icon(&'a mut LibraryView),
}

pub(super) fn sort_filter_popup(
    ui: &mut Ui,
    sort: &mut LibrarySortOrder,
    filter: &mut LibraryPhotoFilter,
    photo_days: PhotoDays<'_>,
    stack_raw_companions: &mut bool,
    button: SortFilterButton<'_>,
) {
    let kind = if filter.active() {
        moduwu_design::ButtonKind::Selected
    } else {
        moduwu_design::ButtonKind::Secondary
    };
    let icon = moduwu_design::Icon::Sliders;
    let (response, compact_view) = match button {
        SortFilterButton::Icon(view) => (
            moduwu_design::large_icon_button(ui, kind, icon, tr("Sort & filter")),
            Some(view),
        ),
        SortFilterButton::Labelled => (
            moduwu_design::large_labelled_icon_button(
                ui,
                kind,
                Some(icon),
                tr("Sort & filter"),
                None,
            ),
            None,
        ),
    };
    let response = response.on_hover_text(format!(
        "{}{}",
        sort.label(),
        if filter.active() {
            format!(" · {}", filter.summary())
        } else {
            String::new()
        }
    ));
    anchors::mark(ui, Anchor::LibraryFind, response.rect);
    moduwu_design::dropdown_menu(&response, |ui| {
        sort_filter_menu(
            ui,
            sort,
            filter,
            photo_days,
            stack_raw_companions,
            compact_view,
        );
    });
}
