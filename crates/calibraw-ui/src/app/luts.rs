//! The LUTs a photo can use and the LUT of the open photo.
//!
//! LUTs come from the library, into which `.cube` files are copied
//! ([`import`]), and from one linked folder, whose files are used where they
//! are ([`folder`]); both are in `calibraw_core::luts`. Edits name their LUT by
//! id. The open photo's LUT table is read off the UI thread; the previews
//! render the photo without it until it is read, and when it is missing.
//!
//! Resting the pointer on a LUT in the Develop card previews it ([`hover`]).
use super::*;
use crate::app::hover_preview::HoverPreview;
use crate::i18n::{tr, tr_fmt};
use crate::luts::{
    CubeLut, LookLut, LutEntry, LutFolder, LutId, LutLibrary, LutLibraryError, LutSources,
    LutStore, ResolvedLook,
};
use crate::pipeline::{affected_look_stage, CardSwitch};
use crate::ui::components::lut_browser::{LutBrowser, LutCatalog};

mod folder;
mod hover;
mod import;
use folder::LinkedLutFolder;
pub(crate) use folder::LutFolderStatus;
use hover::HoverTable;
use import::{ImportRequest, LutImport};

/// The title of the Develop card that holds the LUT, which keys its reveal
/// and footer actions.
pub(crate) const LOOK_LUT_CARD_TITLE: &str = "LUT";

/// A LUT that can be chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LutRef {
    /// One of the library.
    Imported(LutId),
    /// A file of the linked folder, by its path there.
    File(String),
}

/// A row of a LUT list: a LUT, or `None` for no LUT.
pub(crate) type LutChoice = Option<LutRef>;

type LutTableResult = Result<Arc<CubeLut>, LutLibraryError>;

/// The linked LUT folder as the settings save it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct LutFolderSetting {
    /// Its path, or the tree URI Android's folder picker returned.
    pub(crate) location: String,
    /// Its name, for display.
    pub(crate) label: String,
}

#[derive(Default)]
pub(crate) struct LutState {
    /// `None` without a writable app data folder, or when its LUT list could
    /// not be read (`failure`).
    library: Option<LutLibrary>,
    /// Why the library could not be opened.
    failure: Option<String>,
    folder: Option<LinkedLutFolder>,
    /// What the Develop card shows.
    pub(crate) browser: LutBrowser,
    /// The table being read for the open photo's LUT.
    loading: Option<LutTableLoad>,
    /// The file of the linked folder being read to choose it.
    pick: Option<LutPick>,
    /// The LUT last picked for a batch export, until its dialog takes it.
    export_pick: Option<LutEntry>,
    /// What the next import does with the picked files.
    import_request: ImportRequest,
    /// The running import.
    import: Option<LutImport>,
    /// The LUT whose removal waits for confirmation in Settings.
    pub(crate) pending_remove: Option<LutId>,
    /// The LUT being renamed in Settings.
    pub(crate) rename: Option<LutRename>,
    /// The LUT the preview last could not upload, reported once.
    reported_upload_failure: Option<LutId>,
    /// The row of the Develop card's list the pointer rests on.
    pub(crate) hover: HoverPreview<LutChoice>,
    hover_table: HoverTable,
}

/// The Settings dialog that renames a library LUT.
pub(crate) struct LutRename {
    pub(crate) id: LutId,
    /// The name typed so far.
    pub(crate) name: String,
    pub(crate) focus_requested: bool,
}

struct LutTableLoad {
    id: LutId,
    receiver: mpsc::Receiver<LutTableResult>,
}

/// A file of the linked folder that is being chosen: reading it gives the id
/// an edit names it by.
struct LutPick {
    target: PickTarget,
    path: String,
    receiver: mpsc::Receiver<Result<LutEntry, LutLibraryError>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickTarget {
    /// The open photo.
    Photo,
    /// Every photo of a batch export.
    Export,
}

/// The result of a LUT worker once it is done.
fn finished<T>(
    receiver: &mpsc::Receiver<Result<T, LutLibraryError>>,
) -> Option<Result<T, LutLibraryError>> {
    match receiver.try_recv() {
        Ok(result) => Some(result),
        Err(mpsc::TryRecvError::Empty) => None,
        Err(mpsc::TryRecvError::Disconnected) => Some(Err(LutLibraryError::InvalidIndex(
            tr("the LUT reader stopped unexpectedly").to_owned(),
        ))),
    }
}

impl LutState {
    pub(crate) fn open(folder: Option<PathBuf>) -> Self {
        let Some(folder) = folder else {
            return Self::default();
        };
        match LutLibrary::open(folder) {
            Ok(library) => Self {
                library: Some(library),
                ..Self::default()
            },
            Err(error) => {
                log::warn!("could not read the LUT library: {error}");
                Self {
                    failure: Some(tr_fmt(
                        "Could not read the LUT library: {error}",
                        &[("error", &error)],
                    )),
                    ..Self::default()
                }
            }
        }
    }

    pub(crate) fn is_available(&self) -> bool {
        self.library.is_some()
    }

    pub(crate) fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// Every library LUT, sorted by name.
    pub(crate) fn entries(&self) -> &[LutEntry] {
        self.library.as_ref().map_or(&[], LutLibrary::entries)
    }

    pub(crate) fn entry(&self, id: LutId) -> Option<&LutEntry> {
        self.library.as_ref()?.entry(id)
    }

    /// Lists the LUTs an import stored ([`LutStore::import`]) and returns
    /// their entries.
    pub(crate) fn add_imported(&mut self, stored: Vec<LutEntry>) -> Result<Vec<LutEntry>, String> {
        self.library
            .as_mut()
            .ok_or_else(|| tr("the LUT library is not available").to_owned())?
            .add(stored)
            .map_err(|error| error.to_string())
    }

    /// Reads the LUTs CalibRaw holds, on any thread.
    pub(crate) fn store(&self) -> Option<LutStore> {
        self.library.as_ref().map(|library| library.store().clone())
    }

    /// Reads the LUTs of edits that CalibRaw holds, without the linked folder.
    pub(in crate::app) fn held(&self) -> Option<LutSources> {
        Some(LutSources::new(self.store()?, None))
    }

    /// Reads the LUTs of edits, also from the linked folder. For workers.
    pub(crate) fn sources(&self) -> Option<LutSources> {
        Some(LutSources::new(
            self.store()?,
            self.linked_folder().cloned(),
        ))
    }

    /// The LUTs to choose from.
    pub(crate) fn catalog(&self) -> LutCatalog<'_> {
        LutCatalog {
            imported: self.entries(),
            folder: self.linked_folder(),
        }
    }

    fn is_picking(&self, target: PickTarget) -> Option<&str> {
        self.pick
            .as_ref()
            .filter(|pick| pick.target == target)
            .map(|pick| pick.path.as_str())
    }

    /// The file being read to become the open photo's LUT.
    pub(crate) fn picking_for_photo(&self) -> Option<&str> {
        self.is_picking(PickTarget::Photo)
    }

    /// The file being read to become a batch export's LUT.
    pub(crate) fn picking_for_export(&self) -> Option<&str> {
        self.is_picking(PickTarget::Export)
    }

    /// The LUT picked for a batch export since this was last asked.
    pub(crate) fn take_export_pick(&mut self) -> Option<LutEntry> {
        self.export_pick.take()
    }

    pub(crate) fn cancel_export_pick(&mut self) {
        self.cancel_pick(PickTarget::Export);
        self.export_pick = None;
    }

    fn cancel_pick(&mut self, target: PickTarget) {
        if self.is_picking(target).is_some() {
            self.pick = None;
        }
    }
}

/// The notice for a LUT CalibRaw does not have.
pub(crate) fn missing_look_lut_notice(look: &LookLut) -> String {
    tr_fmt(
        "The LUT “{name}” is not in the LUT library; the photo is shown without it.",
        &[("name", &look.name)],
    )
}

/// `look` loaded for an export, which fails rather than leave out a missing LUT.
/// `sources` with a linked folder may wait for it, so only workers pass one.
pub(in crate::app) fn resolve_look_for_export(
    sources: Option<&LutSources>,
    look: &LookLut,
) -> Result<ResolvedLook, String> {
    let missing = || {
        tr_fmt(
            "The LUT “{name}” is not in the LUT library. Import it, or choose another LUT, to export this photo.",
            &[("name", &look.name)],
        )
    };
    let lut = sources
        .ok_or_else(missing)?
        .load(look)
        .map_err(|error| match error {
            LutLibraryError::NotFound(_) => missing(),
            error => tr_fmt(
                "Could not read the LUT “{name}”: {error}",
                &[("name", &look.name), ("error", &error)],
            ),
        })?;
    Ok(ResolvedLook::creative(lut, look.amount))
}

impl CalibRawApp {
    /// The edit's looks for an export of the open photo: its camera look
    /// and its LUT, which must be in the library, while their cards are on.
    pub(in crate::app) fn look_for_export(&self) -> Result<Option<ResolvedLook>, String> {
        let exposure = &self.develop.exposure;
        let lut = self
            .develop
            .look_lut
            .as_ref()
            .filter(|_| exposure.card_on(CardSwitch::Lut));
        let creative = match lut {
            None => None,
            Some(look) => match self.creative_look() {
                Some(resolved) => Some(resolved),
                None => Some(resolve_look_for_export(self.luts.held().as_ref(), look)?),
            },
        };
        Ok(ResolvedLook::of_edit(
            creative,
            self.develop
                .camera_match
                .look()
                .filter(|_| exposure.card_on(CardSwitch::CameraMatch)),
        ))
    }

    /// The override `choice` describes, with the preset it names looked up.
    pub(crate) fn export_override(&self, choice: &ExportOverrideChoice) -> ExportOverride {
        let preset = choice
            .preset
            .as_deref()
            .and_then(|path| self.presets.get(path));
        let look_lut = choice.look_lut.as_ref().map(|entry| LookLut {
            amount: choice.look_amount,
            ..LookLut::new(entry)
        });
        ExportOverride::new(preset, look_lut)
    }

    /// Selects a LUT, or no LUT, as a change of the edit. A file of the linked
    /// folder is read first and applies once that is done.
    pub(crate) fn select_look_lut(&mut self, choice: LutChoice) {
        self.luts.cancel_pick(PickTarget::Photo);
        let entry = match &choice {
            None => None,
            Some(LutRef::Imported(id)) => self.luts.entry(*id).cloned(),
            Some(LutRef::File(path)) => {
                self.pick_lut_file(path.clone(), PickTarget::Photo);
                return;
            }
        };
        self.apply_look_lut(&choice, entry.as_ref());
    }

    /// Selects the LUT of a batch export, which its dialog takes with
    /// [`LutState::take_export_pick`].
    pub(crate) fn pick_export_lut(&mut self, lut: LutRef) {
        self.luts.cancel_export_pick();
        match lut {
            LutRef::Imported(id) => self.luts.export_pick = self.luts.entry(id).cloned(),
            LutRef::File(path) => self.pick_lut_file(path, PickTarget::Export),
        }
    }

    /// Reads the file `path` of the linked folder on a worker, which keeps a
    /// copy. The newest pick replaces one still being read.
    fn pick_lut_file(&mut self, path: String, target: PickTarget) {
        let Some(folder) = self.luts.linked_folder().cloned() else {
            return;
        };
        let file = path.clone();
        self.luts.pick = Some(LutPick {
            target,
            path,
            receiver: spawn_ui_worker(&self.egui_ctx, move || folder.choose(&file)),
        });
    }

    fn poll_lut_pick(&mut self) {
        let Some(result) = self
            .luts
            .pick
            .as_ref()
            .and_then(|pick| finished(&pick.receiver))
        else {
            return;
        };
        let Some(pick) = self.luts.pick.take() else {
            return;
        };
        match (result, pick.target) {
            (Ok(entry), PickTarget::Photo) => {
                self.apply_look_lut(&Some(LutRef::File(pick.path)), Some(&entry));
            }
            (Ok(entry), PickTarget::Export) => self.luts.export_pick = Some(entry),
            (Err(error), _) => self.report_error(
                ErrorKind::Luts,
                tr_fmt(
                    "Could not read the LUT “{name}”: {error}",
                    &[("name", &pick.path), ("error", &error)],
                ),
            ),
        }
    }

    /// Makes `entry`, chosen by `choice`, the edit's LUT. The amount carries
    /// over from the previous LUT.
    fn apply_look_lut(&mut self, choice: &LutChoice, entry: Option<&LutEntry>) {
        if self.luts.hover.suppress(choice) {
            self.luts.hover_table.end();
        }
        let amount = self.look_lut_amount();
        self.set_look_lut(entry.map(|entry| LookLut {
            amount,
            ..LookLut::new(entry)
        }));
        // Ends the hover preview even when the edit already used this LUT.
        self.sync_preview_look();
    }

    /// The amount of the edit's LUT, or the one a LUT would start at.
    fn look_lut_amount(&self) -> f32 {
        self.develop
            .look_lut
            .as_ref()
            .map_or(LookLut::DEFAULT_AMOUNT, |look| look.amount)
    }

    /// Sets the amount of the edit's LUT, 0–1.
    pub(crate) fn set_look_lut_amount(&mut self, amount: f32) {
        if let Some(look) = &self.develop.look_lut {
            let look = LookLut {
                amount: amount.clamp(0.0, 1.0),
                ..look.clone()
            };
            self.set_look_lut(Some(look));
        }
    }

    fn set_look_lut(&mut self, look_lut: Option<LookLut>) {
        if self.develop.look_lut == look_lut {
            return;
        }
        self.install_look_lut(look_lut);
        self.note_edit_changed();
    }

    /// Makes `look_lut` the open photo's LUT and reads its table unless it
    /// is the one already read.
    pub(crate) fn install_look_lut(&mut self, look_lut: Option<LookLut>) {
        self.develop.look_lut = look_lut;
        let wanted = self.develop.look_lut.as_ref().map(|look| look.id);
        self.luts.cancel_pick(PickTarget::Photo);
        self.luts.end_other_search(wanted);
        if self.develop.look_lut_table.as_ref().map(|table| table.id()) != wanted {
            self.develop.look_lut_table = None;
            self.read_look_lut_table();
        }
        self.sync_preview_look();
    }

    /// Installs the LUT a document load read with the photo. One it did not
    /// find is looked for in the linked folder.
    pub(in crate::app) fn install_loaded_look_lut(
        &mut self,
        look_lut: Option<LookLut>,
        table: Option<Arc<CubeLut>>,
    ) {
        self.luts.loading = None;
        self.luts.cancel_pick(PickTarget::Photo);
        self.luts
            .end_other_search(look_lut.as_ref().map(|look| look.id));
        self.develop.look_lut = look_lut;
        self.develop.look_lut_table = table;
        if self.look_lut_is_missing() && self.luts.linked_folder().is_some() {
            self.read_look_lut_table();
        }
        self.develop.target_look = self.preview_look();
    }

    /// Whether the edit names a LUT whose table neither is there nor is being
    /// read.
    fn look_lut_is_missing(&self) -> bool {
        self.develop.look_lut.is_some()
            && self.develop.look_lut_table.is_none()
            && self.luts.loading.is_none()
    }

    /// Whether the photo renders without the LUT its edit names, and nothing
    /// is under way that may still find it.
    pub(crate) fn look_lut_not_found(&self) -> bool {
        self.look_lut_is_missing() && !self.luts.is_scanning_folder()
    }

    fn read_look_lut_table(&mut self) {
        let Some(look) = self.develop.look_lut.clone() else {
            self.luts.loading = None;
            return;
        };
        if self
            .luts
            .loading
            .as_ref()
            .is_some_and(|load| load.id == look.id)
        {
            return;
        }
        self.luts.loading = None;
        let Some(sources) = self.luts.sources() else {
            self.report_missing_look_lut();
            return;
        };
        if let Some(table) = sources.store().cached(look.id) {
            self.develop.look_lut_table = Some(table);
            return;
        }
        self.luts.loading = Some(LutTableLoad {
            id: look.id,
            receiver: spawn_ui_worker(&self.egui_ctx, move || sources.load(&look)),
        });
    }

    /// Takes what the LUT workers finished.
    pub(in crate::app) fn poll_luts(&mut self) {
        self.poll_lut_folder();
        self.poll_lut_import();
        self.poll_lut_pick();
        self.poll_hovered_lut();
        self.poll_look_lut_table();
    }

    fn poll_look_lut_table(&mut self) {
        let Some(load) = self.luts.loading.as_ref() else {
            return;
        };
        let Some(result) = finished(&load.receiver) else {
            return;
        };
        let id = load.id;
        self.luts.loading = None;
        if self.develop.look_lut.as_ref().map(|look| look.id) != Some(id) {
            return;
        }
        match result {
            Ok(table) => {
                self.develop.look_lut_table = Some(table);
                self.sync_preview_look();
            }
            // The end of the scan looks for it again.
            Err(LutLibraryError::NotFound(_)) if self.luts.is_scanning_folder() => {}
            Err(LutLibraryError::NotFound(_)) => self.report_missing_look_lut(),
            Err(error) => self.report_error(
                ErrorKind::Luts,
                tr_fmt(
                    "Could not read the photo's LUT: {error}",
                    &[("error", &error)],
                ),
            ),
        }
    }

    /// Reports that the preview could not upload its LUT, once per LUT. The
    /// preview renders without it (`RawGpuPipeline::prepare_look_lut`).
    pub(in crate::app) fn report_look_lut_upload_failure(&mut self, error: &anyhow::Error) {
        let id = self.develop.target_look.as_ref().map(|look| look.lut.id());
        if id.is_none() || self.luts.reported_upload_failure == id {
            return;
        }
        self.luts.reported_upload_failure = id;
        self.report_error(
            ErrorKind::Preview,
            tr_fmt(
                "The preview is shown without its LUT: {error}",
                &[("error", &format!("{error:#}"))],
            ),
        );
    }

    fn report_missing_look_lut(&mut self) {
        let Some(look) = &self.develop.look_lut else {
            return;
        };
        let notice = missing_look_lut_notice(look);
        // A photo opened in the background reported it as it loaded.
        if !self.ui.error_dialogs.says(&notice) {
            self.announce(notice);
        }
    }

    /// The edit's LUT at its amount, once its table is read.
    pub(in crate::app) fn creative_look(&self) -> Option<ResolvedLook> {
        let look = self.develop.look_lut.as_ref()?;
        let lut = self.develop.look_lut_table.clone()?;
        Some(ResolvedLook::creative(lut, look.amount))
    }

    /// The looks the edited previews render: the camera look unless the
    /// Camera match card is switched off, then a hovered LUT once its table
    /// is read, otherwise the edit's, unless the LUT card is switched off.
    /// A history state the pointer rests on shows its own looks instead.
    pub(in crate::app) fn preview_look(&self) -> Option<ResolvedLook> {
        if let Some(look) = self.previewed_edit_state_look() {
            return look;
        }
        let exposure = &self.develop.exposure;
        let creative = match self.hovered_look() {
            Some(hovered) => hovered,
            None => self
                .creative_look()
                .filter(|_| exposure.card_on(CardSwitch::Lut)),
        };
        let camera = self
            .develop
            .camera_match
            .look()
            .filter(|_| exposure.card_on(CardSwitch::CameraMatch));
        ResolvedLook::of_edit(creative, camera)
    }

    /// Brings the previews' looks up to date, rendering again from the stage a
    /// change reaches.
    pub(in crate::app) fn sync_preview_look(&mut self) {
        let look = self.preview_look();
        if let Some(stage) = affected_look_stage(self.develop.target_look.as_ref(), look.as_ref()) {
            self.develop.target_look = look;
            self.queue_preview_processing(stage);
        }
    }

    /// Opens the rename dialog for LUT `id`.
    pub(crate) fn start_lut_rename(&mut self, id: LutId) {
        self.luts.rename = self.luts.entry(id).map(|entry| LutRename {
            id,
            name: entry.name.clone(),
            focus_requested: false,
        });
    }

    pub(crate) fn rename_lut(&mut self, id: LutId, name: &str) {
        let Some(library) = self.luts.library.as_mut() else {
            return;
        };
        match library.rename(id, name) {
            Ok(name) => {
                self.luts.rename = None;
                self.ui.notice = Some(tr_fmt("Renamed the LUT to “{name}”.", &[("name", &name)]));
            }
            Err(error) => self.report_error(
                ErrorKind::Luts,
                tr_fmt("Could not rename the LUT: {error}", &[("error", &error)]),
            ),
        }
    }

    /// Removes LUT `id` from the library. Edits that use it keep naming it
    /// and render without it, unless the linked folder has it.
    pub(crate) fn remove_lut(&mut self, id: LutId) {
        self.luts.pending_remove = None;
        let Some(library) = self.luts.library.as_mut() else {
            return;
        };
        let name = library.entry(id).map(|entry| entry.name.clone());
        match library.remove(id) {
            Ok(()) => {
                if self.develop.look_lut.as_ref().map(|look| look.id) == Some(id) {
                    self.develop.look_lut_table = None;
                    if self.luts.linked_folder().is_some() {
                        self.read_look_lut_table();
                    }
                    self.sync_preview_look();
                }
                let export = &mut self.export.override_choice;
                export.look_lut = export.look_lut.take().filter(|entry| entry.id != id);
                self.ui.notice =
                    name.map(|name| tr_fmt("Removed the LUT “{name}”.", &[("name", &name)]));
            }
            Err(error) => self.report_error(
                ErrorKind::Luts,
                tr_fmt("Could not remove the LUT: {error}", &[("error", &error)]),
            ),
        }
    }
}
