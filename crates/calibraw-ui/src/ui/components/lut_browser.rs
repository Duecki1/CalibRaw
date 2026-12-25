//! The list to choose a LUT from: the library's, and those of the linked LUT
//! folder one folder at a time, with a search across all of them. The LUT card
//! in Develop and the batch export dialog each keep one [`LutBrowser`].

use super::preview_list::{preview_list, preview_list_header, ListHeight, PreviewListItem};
use crate::app::{LutChoice, LutRef};
use crate::i18n::{tr, tr_fmt};
use crate::luts::{LutEntry, LutFile, LutFolder, LutId};
use eframe::egui::Ui;
use egui_phosphor::bold;
use std::collections::BTreeMap;
use std::sync::Arc;

/// More LUTs than this get a search field.
const SEARCH_FROM_LUTS: usize = 8;

/// The LUTs there are to choose from.
#[derive(Clone, Copy)]
pub(crate) struct LutCatalog<'a> {
    /// The library's, sorted by name.
    pub(crate) imported: &'a [LutEntry],
    pub(crate) folder: Option<&'a LutFolder>,
}

impl LutCatalog<'_> {
    fn len(&self) -> usize {
        self.imported.len() + self.folder.map_or(0, |folder| folder.files().len())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The LUT in use, which the list marks.
#[derive(Clone, Copy)]
pub(crate) struct CurrentLut<'a> {
    pub(crate) id: LutId,
    pub(crate) name: &'a str,
    /// It is in use but could not be found.
    pub(crate) missing: bool,
}

/// What a [`LutBrowser`] marks as chosen.
#[derive(Clone, Copy, Default)]
pub(crate) struct LutSelection<'a> {
    pub(crate) current: Option<CurrentLut<'a>>,
    /// The file of the linked folder that is being read to become the LUT.
    pub(crate) picking: Option<&'a str>,
}

#[derive(Default)]
pub(crate) struct LutBrowserResponse {
    pub(crate) chosen: Option<LutChoice>,
    /// The row a hovering pointer rests on; `Some(None)` is the None row.
    pub(crate) hovered: Option<LutChoice>,
}

/// What a browser shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Place {
    /// The linked folder itself, with the library as one of its folders; or
    /// the library when no folder is linked.
    #[default]
    Top,
    Imported,
    /// A folder below the linked one.
    Folder(String),
}

impl Place {
    fn parent(&self) -> Self {
        match self {
            Self::Folder(path) => match path.rsplit_once('/') {
                Some((parent, _)) => Self::Folder(parent.to_owned()),
                None => Self::Top,
            },
            Self::Top | Self::Imported => Self::Top,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Top => "",
            Self::Imported => tr("Imported"),
            Self::Folder(path) => last_part(path),
        }
    }
}

fn last_part(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

#[derive(Clone)]
enum Row {
    None,
    Open(Place),
    Lut {
        lut: LutRef,
        name: String,
        /// Where a search found it.
        origin: Option<String>,
    },
}

/// What a click on a row does.
#[derive(Clone)]
enum RowAction {
    Open(Place),
    Choose(LutChoice),
}

/// The state of one list: where it is and what is searched for.
#[derive(Clone, Default)]
pub(crate) struct LutBrowser {
    place: Place,
    query: String,
    listed: Listed,
}

/// The rows of a place or search, listed again when one of the values they
/// come from changes: a linked folder can hold thousands of files.
#[derive(Clone, Default)]
struct Listed {
    imported: Vec<LutEntry>,
    /// `None` without a linked folder.
    files: Option<Arc<Vec<LutFile>>>,
    place: Place,
    query: String,
    /// Empty until the first listing, which always has a row.
    rows: Vec<Row>,
}

impl LutBrowser {
    /// The folder of the linked folder the list shows, empty for the linked
    /// folder itself; `None` for the library.
    pub(crate) fn folder(&self) -> Option<&str> {
        match &self.place {
            Place::Top => Some(""),
            Place::Imported => None,
            Place::Folder(path) => Some(path),
        }
    }

    /// Shows the search field, when there are enough LUTs for one.
    pub(crate) fn show_search(&mut self, ui: &mut Ui, catalog: LutCatalog<'_>) {
        if catalog.len() <= SEARCH_FROM_LUTS {
            self.query.clear();
            return;
        }
        let height = moduwu_design::Metrics::of(ui.ctx()).control_height;
        ui.add_sized(
            [ui.available_width(), height],
            moduwu_design::singleline_text_edit(&mut self.query).hint_text(tr_fmt(
                "{icon} Search LUTs…",
                &[("icon", &bold::MAGNIFYING_GLASS)],
            )),
        );
        // Rows lie closer together than this and would seem part of the field.
        ui.add_space(moduwu_design::SPACE_XS);
    }

    /// Shows the rows, `height` tall or shorter when they all fit. The way
    /// back and the LUT in use, when no row is it, stay above the scrolling
    /// rows.
    pub(crate) fn show_list(
        &mut self,
        ui: &mut Ui,
        id_salt: &str,
        height: ListHeight,
        catalog: LutCatalog<'_>,
        selection: LutSelection<'_>,
    ) -> LutBrowserResponse {
        let searched = self.listed.query.clone();
        self.list(catalog);
        let searching = !self.listed.query.is_empty();
        let marks = Marks::new(catalog, selection);
        let mut headers = Vec::new();
        if !searching && self.place != Place::Top {
            headers.push(PreviewListItem {
                icon: Some(bold::ARROW_LEFT),
                ..PreviewListItem::choice(
                    RowAction::Open(self.place.parent()),
                    self.place.name(),
                    false,
                )
            });
        }
        headers.extend(self.current_header(selection, &marks, searching));

        let mut clicked = None;
        let mut hovered = None;
        let height = height.below_headers(headers.len());
        for header in headers {
            clicked = preview_list_header(ui, header).clicked.or(clicked);
        }
        if self.listed.rows.is_empty() {
            ui.weak(tr("No matching LUTs"));
        } else {
            let rows = &self.listed.rows;
            // Each place keeps how far it was scrolled.
            let list = preview_list(
                ui,
                (id_salt, self.folder()),
                height,
                searched != self.listed.query,
                rows.len(),
                |index| marks.item(&rows[index]),
            );
            clicked = list.clicked.or(clicked);
            hovered = list.hovered;
        }
        let mut response = LutBrowserResponse::default();
        match clicked {
            Some(RowAction::Open(place)) => {
                self.place = place;
                self.query.clear();
            }
            Some(RowAction::Choose(choice)) => response.chosen = Some(choice),
            None => {}
        }
        if let Some(RowAction::Choose(choice)) = hovered {
            response.hovered = Some(choice);
        }
        response
    }

    /// The LUT in use when none of the rows is it: a click shows it where it
    /// is, if that is known. A search shows it only when it is missing.
    fn current_header(
        &self,
        selection: LutSelection<'_>,
        marks: &Marks<'_>,
        searching: bool,
    ) -> Option<PreviewListItem<RowAction>> {
        let current = selection
            .current
            .filter(|current| selection.picking.is_none() && (current.missing || !searching))?;
        if self.listed.rows.iter().any(|row| marks.is_selected(row)) {
            return None;
        }
        let place = match (&marks.current_files[..], &self.listed.files) {
            ([file, ..], _) => file
                .rsplit_once('/')
                .map_or(Place::Top, |(folder, _)| Place::Folder(folder.to_owned())),
            ([], Some(_)) if marks.is_imported(current.id) => Place::Imported,
            _ => self.place.clone(),
        };
        let label = if current.missing {
            tr_fmt("{name} (missing)", &[("name", &current.name)])
        } else {
            current.name.to_owned()
        };
        Some(PreviewListItem {
            enabled: !current.missing,
            ..PreviewListItem::choice(RowAction::Open(place), label, true)
        })
    }

    /// Lists the rows again if anything they come from changed.
    fn list(&mut self, catalog: LutCatalog<'_>) {
        let files = catalog.folder.map(LutFolder::files);
        let query = self.query.trim().to_lowercase();
        let same_files = match (&files, &self.listed.files) {
            (Some(files), Some(listed)) => Arc::ptr_eq(files, listed),
            (None, None) => true,
            _ => false,
        };
        // A folder that is gone gives way to the nearest one that is left.
        while !place_exists(&self.place, catalog.imported, files.as_deref()) {
            self.place = self.place.parent();
        }
        if same_files
            && !self.listed.rows.is_empty()
            && self.listed.place == self.place
            && self.listed.query == query
            && self.listed.imported == catalog.imported
        {
            return;
        }
        let rows = if query.is_empty() {
            place_rows(&self.place, catalog.imported, files.as_deref())
        } else {
            search_rows(&query, catalog.imported, files.as_deref())
        };
        self.listed = Listed {
            imported: catalog.imported.to_vec(),
            files,
            place: self.place.clone(),
            query,
            rows,
        };
    }
}

/// Which rows are the LUT in use.
struct Marks<'a> {
    catalog: LutCatalog<'a>,
    selection: LutSelection<'a>,
    /// The files known to be the LUT in use.
    current_files: Vec<String>,
}

impl<'a> Marks<'a> {
    fn new(catalog: LutCatalog<'a>, selection: LutSelection<'a>) -> Self {
        let current_files = match (selection.current, catalog.folder) {
            (Some(current), Some(folder)) => folder.paths_of(current.id),
            _ => Vec::new(),
        };
        Self {
            catalog,
            selection,
            current_files,
        }
    }

    fn is_imported(&self, id: LutId) -> bool {
        self.catalog.imported.iter().any(|entry| entry.id == id)
    }

    fn is_selected(&self, row: &Row) -> bool {
        let lut = match row {
            Row::None => {
                return self.selection.current.is_none() && self.selection.picking.is_none()
            }
            Row::Open(_) => return false,
            Row::Lut { lut, .. } => lut,
        };
        match (lut, self.selection.picking) {
            (LutRef::File(path), Some(picking)) => path == picking,
            (LutRef::Imported(_), Some(_)) => false,
            (LutRef::File(path), None) => self.current_files.contains(path),
            (LutRef::Imported(id), None) => self
                .selection
                .current
                .is_some_and(|current| current.id == *id),
        }
    }

    fn item(&self, row: &Row) -> PreviewListItem<RowAction> {
        let selected = self.is_selected(row);
        match row {
            Row::None => PreviewListItem::choice(RowAction::Choose(None), tr("None"), selected),
            Row::Open(place) => PreviewListItem {
                icon: Some(bold::FOLDER),
                ..PreviewListItem::choice(RowAction::Open(place.clone()), place.name(), selected)
            },
            Row::Lut { lut, name, origin } => PreviewListItem {
                detail: origin.clone(),
                ..PreviewListItem::choice(RowAction::Choose(Some(lut.clone())), name, selected)
            },
        }
    }
}

fn place_exists(place: &Place, imported: &[LutEntry], files: Option<&Vec<LutFile>>) -> bool {
    match place {
        Place::Top => true,
        Place::Imported => files.is_some() && !imported.is_empty(),
        Place::Folder(path) => {
            files.is_some_and(|files| files.iter().any(|file| below(file.path(), path).is_some()))
        }
    }
}

/// `path` relative to the folder `folder` it is in, at any depth.
fn below<'a>(path: &'a str, folder: &str) -> Option<&'a str> {
    if folder.is_empty() {
        return Some(path);
    }
    path.strip_prefix(folder)?.strip_prefix('/')
}

fn imported_row(entry: &LutEntry, origin: Option<String>) -> Row {
    Row::Lut {
        lut: LutRef::Imported(entry.id),
        name: entry.name.clone(),
        origin,
    }
}

/// The rows of `place`: its folders, then its LUTs.
fn place_rows(place: &Place, imported: &[LutEntry], files: Option<&Vec<LutFile>>) -> Vec<Row> {
    let mut rows = Vec::new();
    if *place == Place::Top {
        rows.push(Row::None);
    }
    let (folder, files) = match (place, files) {
        (Place::Top, Some(files)) => {
            if !imported.is_empty() {
                rows.push(Row::Open(Place::Imported));
            }
            ("", files)
        }
        (Place::Folder(path), Some(files)) => (path.as_str(), files),
        (Place::Imported, _) | (_, None) => {
            rows.extend(imported.iter().map(|entry| imported_row(entry, None)));
            return rows;
        }
    };
    let mut folders = BTreeMap::new();
    let mut luts = Vec::new();
    for file in files {
        let Some(rest) = below(file.path(), folder) else {
            continue;
        };
        match rest.split_once('/') {
            Some((name, _)) => {
                let path = &file.path()[..file.path().len() - rest.len() + name.len()];
                folders
                    .entry((name.to_lowercase(), name))
                    .or_insert_with(|| Row::Open(Place::Folder(path.to_owned())));
            }
            None => luts.push(Row::Lut {
                lut: LutRef::File(file.path().to_owned()),
                name: file.name().to_owned(),
                origin: None,
            }),
        }
    }
    rows.extend(folders.into_values());
    rows.extend(luts);
    rows
}

/// Every LUT whose name, or folder names, hold each word of the lowercase
/// `query`, by name.
fn search_rows(query: &str, imported: &[LutEntry], files: Option<&Vec<LutFile>>) -> Vec<Row> {
    let words: Vec<&str> = query.split_whitespace().collect();
    let matches = |text: &str| {
        let text = text.to_lowercase();
        words.iter().all(|word| text.contains(word))
    };
    let origin = files.map(|_| tr("Imported").to_owned());
    let mut rows: Vec<(String, Row)> = imported
        .iter()
        .filter(|entry| matches(&entry.name))
        .map(|entry| {
            (
                entry.name.to_lowercase(),
                imported_row(entry, origin.clone()),
            )
        })
        .collect();
    for file in files.into_iter().flatten() {
        let folder = file.folder();
        if matches(&format!("{folder}/{}", file.name())) {
            let row = Row::Lut {
                lut: LutRef::File(file.path().to_owned()),
                name: file.name().to_owned(),
                origin: (!folder.is_empty()).then(|| folder.to_owned()),
            };
            rows.push((file.name().to_lowercase(), row));
        }
    }
    rows.sort_by(|(left, _), (right, _)| left.cmp(right));
    rows.into_iter().map(|(_, row)| row).collect()
}
