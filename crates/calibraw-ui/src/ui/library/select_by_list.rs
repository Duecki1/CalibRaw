//! Select by list: selects the photos a list of names asks for, such as the
//! picks a client sends back.

use super::LibraryState;
use crate::i18n::{tr, tr_fmt};
use eframe::egui::{self, Ui};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// Names as cameras give them, to show what a list looks like.
const EXAMPLE: &str = "DSC01234, DSC01240, DSC01251";
/// What separates the entries of a list; the last three are East Asian.
const SEPARATORS: [char; 6] = [',', ';', '\n', '，', '、', '；'];
/// The digits cameras number files with: the names DCF (JEITA CP-3461)
/// defines end in 0001 to 9999.
const NUMBER_DIGITS: usize = 4;
/// The tallest the list gets before it scrolls.
const LIST_HEIGHT: f32 = 160.0;

#[derive(Default)]
pub(super) struct SelectByListDialog {
    list: String,
    focus_requested: bool,
    names: ShownNames,
    matches: ListMatches,
}

/// What a list asks for, among the photos the grid shows.
#[derive(Default)]
struct ListMatches {
    /// Entry indices, ascending.
    photos: Vec<usize>,
    /// The names no photo has, as the list writes them.
    missing: Vec<String>,
}

/// The names of the photos the grid shows, in lower case, with the entry
/// indices of the photos that have them.
#[derive(Default)]
struct ShownNames {
    photo_count: usize,
    /// By filename and by filename without its extension.
    whole: HashMap<String, Vec<usize>>,
    /// By the camera's name within a longer one, as in `DSC01234-Edit`, and
    /// by the number it ends in, without leading zeros.
    parts: HashMap<String, Vec<usize>>,
}

impl ShownNames {
    fn of(library: &LibraryState, shown: &[usize]) -> Self {
        let mut names = Self {
            photo_count: shown.len(),
            ..Self::default()
        };
        let add = |names: &mut HashMap<String, Vec<usize>>, name: &str, photo| {
            names.entry(name.to_owned()).or_default().push(photo);
        };
        for &photo in shown {
            let file = library.entries[photo].asset.display_name.to_lowercase();
            let stem = without_extension(&file);
            add(&mut names.whole, stem, photo);
            if stem != file {
                add(&mut names.whole, &file, photo);
            }
            let parts = stem.split(|c: char| !c.is_alphanumeric());
            for part in parts.filter(|part| looks_like_a_name(part)) {
                add(&mut names.parts, part, photo);
                let letters = part.trim_end_matches(|c: char| c.is_ascii_digit());
                let number = &part[letters.len()..];
                if looks_like_a_name(number) {
                    add(&mut names.parts, number.trim_start_matches('0'), photo);
                }
            }
        }
        names
    }

    /// The photos called `name`. A list often names the JPEGs a client saw,
    /// so another extension finds the photo too.
    fn find(&self, name: &str) -> Option<&[usize]> {
        let name = name.to_lowercase();
        let stem = without_extension(&name);
        self.whole
            .get(&name)
            .or_else(|| self.whole.get(stem))
            .or_else(|| {
                if !looks_like_a_name(stem) {
                    None
                } else if stem.bytes().all(|byte| byte.is_ascii_digit()) {
                    self.parts.get(stem.trim_start_matches('0'))
                } else {
                    self.parts.get(stem)
                }
            })
            .map(Vec::as_slice)
    }
}

fn without_extension(name: &str) -> &str {
    Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name)
}

/// Whether `word` holds a camera's file number, unlike the list numbers,
/// quantities and remarks that lists have beside the names.
fn looks_like_a_name(word: &str) -> bool {
    word.bytes().filter(u8::is_ascii_digit).count() >= NUMBER_DIGITS
}

impl ListMatches {
    /// Entries stand between [`SEPARATORS`]. One that is not a photo's name
    /// as a whole may hold several with spaces between, or remarks.
    fn of(list: &str, names: &ShownNames) -> Self {
        let mut photos = BTreeSet::new();
        let mut missing = Vec::new();
        for entry in list.split(SEPARATORS).map(str::trim) {
            if entry.is_empty() {
                continue;
            }
            if let Some(found) = names.find(entry) {
                photos.extend(found);
                continue;
            }
            let mut names_a_photo = false;
            for word in entry.split_whitespace() {
                let found = names.find(word);
                photos.extend(found.unwrap_or_default());
                if found.is_none() && looks_like_a_name(word) {
                    missing.push(word.to_owned());
                }
                names_a_photo |= found.is_some() || looks_like_a_name(word);
            }
            if !names_a_photo {
                missing.push(entry.to_owned());
            }
        }
        Self {
            photos: photos.into_iter().collect(),
            missing,
        }
    }
}

impl SelectByListDialog {
    fn look_up(&mut self, library: &LibraryState, shown: &[usize]) {
        self.names = ShownNames::of(library, shown);
        self.matches = ListMatches::of(&self.list, &self.names);
    }

    fn show_list(&mut self, ui: &mut Ui, library: &LibraryState) {
        let response = egui::ScrollArea::vertical()
            .max_height(LIST_HEIGHT)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.list)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::same(moduwu_design::SPACE_SM as i8))
                        .hint_text(EXAMPLE),
                )
            })
            .inner;
        moduwu_design::request_initial_focus(&response, &mut self.focus_requested);
        if self.list.trim().is_empty() {
            self.matches = ListMatches::default();
            return;
        }
        let shown = library.visible_entry_indices();
        if self.names.photo_count != shown.len() {
            // The first name, or a folder still being scanned gained photos.
            self.look_up(library, &shown);
        } else if response.changed() {
            self.matches = ListMatches::of(&self.list, &self.names);
        }
        ui.add_space(moduwu_design::SPACE_SM);
        ui.label(tr_fmt(
            "Photos found: {count}",
            &[("count", &self.matches.photos.len())],
        ));
        if !self.matches.missing.is_empty() {
            let names = self.matches.missing.join(", ");
            ui.colored_label(
                ui.visuals().warn_fg_color,
                tr_fmt("Not among the photos shown: {names}", &[("names", &names)]),
            );
        }
    }
}

/// The dialog, while it is open.
pub(super) fn show_dialog(ctx: &egui::Context, library: &mut LibraryState) {
    let Some(mut dialog) = library.select_by_list.take() else {
        return;
    };
    let mut action = moduwu_design::DialogAction::None;
    let found = Cell::new(false);
    moduwu_design::Dialog::new("library-select-by-list", tr("Select by list")).show_with_footer(
        ctx,
        |ui| {
            dialog.show_list(ui, library);
            found.set(!dialog.matches.photos.is_empty());
        },
        |ui| {
            action = moduwu_design::dialog_confirmation_actions(
                ui,
                tr("Cancel"),
                tr("Select"),
                found.get(),
                false,
                moduwu_design::DialogKeyboard::CLOSE_ONLY,
            );
        },
    );
    match action {
        moduwu_design::DialogAction::Confirm => {
            // The photos may have been sorted since the names were looked up.
            dialog.look_up(library, &library.visible_entry_indices());
            library.select_entries(&dialog.matches.photos);
        }
        moduwu_design::DialogAction::Cancel => {}
        moduwu_design::DialogAction::None => library.select_by_list = Some(dialog),
    }
}
