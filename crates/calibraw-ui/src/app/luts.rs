//! The LUT library and the LUT of the open photo.
//!
//! Imported `.cube` files are copied into the library (`calibraw_core::luts`)
//! and edits name their LUT by id. The open photo's LUT table is read off the
//! UI thread; the previews render the photo without it until it is read, and
//! when the library does not hold it.
//!
//! Resting the pointer on a LUT in the Develop card previews it: the previews
//! render the hovered LUT once its table is read, and saved edits, history
//! and export never contain it.
use super::*;
use crate::app::hover_preview::HoverPreview;
use crate::i18n::{tr, tr_fmt};
use crate::luts::{
    CubeLut, LookLut, LutEntry, LutId, LutLibrary, LutLibraryError, LutStore, ResolvedLook,
};
use crate::pipeline::CardSwitch;

/// The title of the Develop card that holds the LUT, which keys its reveal
/// and footer actions.
pub(crate) const LOOK_LUT_CARD_TITLE: &str = "LUT";

/// A row of the LUT list: a library LUT, or `None` for no LUT.
pub(crate) type LutChoice = Option<LutId>;

#[derive(Default)]
pub(crate) struct LutState {
    /// `None` without a writable app data folder, or when its LUT list could
    /// not be read (`failure`).
    library: Option<LutLibrary>,
    /// Why the library could not be opened.
    failure: Option<String>,
    /// The table being read for the open photo's LUT.
    loading: Option<LutTableLoad>,
    /// Apply the first LUT of the next import to the open photo, for an
    /// import started from the Develop card.
    pub(crate) apply_next_import: bool,
    /// The LUT whose removal waits for confirmation in Settings.
    pub(crate) pending_remove: Option<LutId>,
    /// The LUT being renamed in Settings.
    pub(crate) rename: Option<LutRename>,
    /// The LUT the preview last could not upload, reported once.
    reported_upload_failure: Option<LutId>,
    /// The row of the Develop card's list the pointer rests on.
    pub(crate) hover: HoverPreview<LutChoice>,
    /// The table of the hovered LUT once read. While the next hovered LUT is
    /// read it still holds the previous one, so the preview does not flash
    /// the photo without a LUT between rows.
    hover_table: Option<Arc<CubeLut>>,
    /// The table being read for the hovered LUT.
    hover_loading: Option<LutTableLoad>,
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
    receiver: mpsc::Receiver<Result<Arc<CubeLut>, LutLibraryError>>,
}

impl LutTableLoad {
    /// Reads `id` from `store` on a worker.
    fn start(ctx: &egui::Context, store: LutStore, id: LutId) -> Self {
        Self {
            id,
            receiver: spawn_ui_worker(ctx, move || store.load(id)),
        }
    }

    /// The read's result once it is done.
    fn try_finish(&self) -> Option<Result<Arc<CubeLut>, LutLibraryError>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(LutLibraryError::InvalidIndex(
                tr("the LUT reader stopped unexpectedly").to_owned(),
            ))),
        }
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

    /// Adds the `.cube` file `bytes`, named as [`LutLibrary::import`] names
    /// it; nothing changes when the library already holds it.
    pub(crate) fn import_bytes(&mut self, bytes: &[u8], file_name: &str) -> Result<(), String> {
        let library = self
            .library
            .as_mut()
            .ok_or_else(|| tr("the LUT library is not available").to_owned())?;
        library
            .import(bytes, file_name)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// Reads library LUTs on any thread.
    pub(crate) fn store(&self) -> Option<LutStore> {
        self.library.as_ref().map(|library| library.store().clone())
    }

    fn end_hover_table(&mut self) {
        self.hover_table = None;
        self.hover_loading = None;
    }
}

/// Whether both render the same LUT at the same amount and exposure.
fn same_look(left: Option<&ResolvedLook>, right: Option<&ResolvedLook>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => {
            Arc::ptr_eq(&left.lut, &right.lut)
                && left.amount == right.amount
                && left.exposure_ev == right.exposure_ev
                && left.balance == right.balance
        }
        _ => false,
    }
}

/// Scene corrections applied before tone analysis.
fn look_scene(look: Option<&ResolvedLook>) -> (f32, crate::pipeline::camera_look::CameraBalance) {
    look.map(|look| (look.exposure_ev, look.balance))
        .unwrap_or_default()
}

/// The notice for a LUT the library does not hold.
pub(crate) fn missing_look_lut_notice(look: &LookLut) -> String {
    tr_fmt(
        "The LUT “{name}” is not in the LUT library; the photo is shown without it.",
        &[("name", &look.name)],
    )
}

/// `look` loaded for an export, which fails rather than leave out a LUT the
/// library does not hold.
pub(in crate::app) fn resolve_look_for_export(
    store: Option<&LutStore>,
    look: &LookLut,
) -> Result<ResolvedLook, String> {
    let missing = || {
        tr_fmt(
            "The LUT “{name}” is not in the LUT library. Import it, or choose another LUT, to export this photo.",
            &[("name", &look.name)],
        )
    };
    let lut = store
        .ok_or_else(missing)?
        .load(look.id)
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
                None => Some(resolve_look_for_export(self.luts.store().as_ref(), look)?),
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

    /// The override `choice` describes, with the preset and LUT it names
    /// looked up in their libraries.
    pub(crate) fn export_override(&self, choice: &ExportOverrideChoice) -> ExportOverride {
        let preset = choice
            .preset
            .as_deref()
            .and_then(|path| self.presets.get(path));
        let look_lut = choice
            .look_lut
            .and_then(|id| self.luts.entry(id))
            .map(|entry| LookLut {
                amount: choice.look_amount,
                ..LookLut::new(entry)
            });
        ExportOverride::new(preset, look_lut)
    }

    /// Selects library LUT `id`, or no LUT, as a change of the edit. The
    /// amount carries over from the previous LUT.
    pub(crate) fn select_look_lut(&mut self, id: Option<LutId>) {
        if self.luts.hover.suppress(&id) {
            self.luts.end_hover_table();
        }
        let amount = self
            .develop
            .look_lut
            .as_ref()
            .map_or(LookLut::DEFAULT_AMOUNT, |look| look.amount);
        let look = id.and_then(|id| self.luts.entry(id)).map(|entry| LookLut {
            amount,
            ..LookLut::new(entry)
        });
        self.set_look_lut(look);
        // Ends the hover preview even when the edit already used this LUT.
        self.sync_preview_look();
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
        if self.develop.look_lut_table.as_ref().map(|table| table.id()) != wanted {
            self.develop.look_lut_table = None;
            self.read_look_lut_table();
        }
        self.sync_preview_look();
    }

    /// Installs the LUT a document load read with the photo, or the reason
    /// it could not, without reading it again.
    pub(in crate::app) fn install_loaded_look_lut(
        &mut self,
        look_lut: Option<LookLut>,
        table: Option<Arc<CubeLut>>,
    ) {
        self.luts.loading = None;
        self.develop.look_lut = look_lut;
        self.develop.look_lut_table = table;
        self.develop.target_look = self.preview_look();
    }

    fn read_look_lut_table(&mut self) {
        let Some(id) = self.develop.look_lut.as_ref().map(|look| look.id) else {
            self.luts.loading = None;
            return;
        };
        if self.luts.loading.as_ref().is_some_and(|load| load.id == id) {
            return;
        }
        let Some(store) = self.luts.store() else {
            self.luts.loading = None;
            self.report_missing_look_lut();
            return;
        };
        if let Some(table) = store.cached(id) {
            self.luts.loading = None;
            self.develop.look_lut_table = Some(table);
            return;
        }
        self.luts.loading = Some(LutTableLoad::start(&self.egui_ctx, store, id));
    }

    pub(in crate::app) fn poll_look_lut_table(&mut self) {
        self.poll_hover_lut_table();
        let Some(load) = self.luts.loading.as_ref() else {
            return;
        };
        let Some(result) = load.try_finish() else {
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
        if let Some(look) = &self.develop.look_lut {
            self.ui.notice = Some(missing_look_lut_notice(look));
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

    /// The look of the hovered row, at the edit's amount: `Some(None)` for
    /// the None row. `None` without a hovered row, and until the first
    /// hovered LUT's table is read.
    fn hovered_look(&self) -> Option<Option<ResolvedLook>> {
        let choice = self.luts.hover.shown()?;
        if choice.is_none() {
            return Some(None);
        }
        let lut = self.luts.hover_table.clone()?;
        let amount = self
            .develop
            .look_lut
            .as_ref()
            .map_or(LookLut::DEFAULT_AMOUNT, |look| look.amount);
        Some(Some(ResolvedLook::creative(lut, amount)))
    }

    /// Starts, switches or ends the LUT hover preview. Runs once per frame
    /// after the LUT card has reported the row under the pointer.
    pub(in crate::app) fn sync_lut_hover_preview(&mut self) {
        self.sync_lut_hover_preview_at(Instant::now());
    }

    fn sync_lut_hover_preview_at(&mut self, now: Instant) {
        let (changed, wait) = self.luts.hover.advance(now);
        if let Some(wait) = wait {
            self.egui_ctx.request_repaint_after(wait);
        }
        if !changed {
            return;
        }
        match self.luts.hover.shown().copied().flatten() {
            Some(id) => self.read_hover_lut_table(id),
            None => self.luts.end_hover_table(),
        }
        self.sync_preview_look();
    }

    fn read_hover_lut_table(&mut self, id: LutId) {
        if self.luts.hover_table.as_ref().map(|table| table.id()) == Some(id) {
            self.luts.hover_loading = None;
            return;
        }
        let Some(store) = self.luts.store() else {
            return;
        };
        if let Some(table) = store.cached(id) {
            self.luts.hover_loading = None;
            self.luts.hover_table = Some(table);
        } else if self.luts.hover_loading.as_ref().map(|load| load.id) != Some(id) {
            self.luts.hover_loading = Some(LutTableLoad::start(&self.egui_ctx, store, id));
        }
    }

    fn poll_hover_lut_table(&mut self) {
        let Some(load) = self.luts.hover_loading.as_ref() else {
            return;
        };
        let Some(result) = load.try_finish() else {
            return;
        };
        let id = load.id;
        self.luts.hover_loading = None;
        if self.luts.hover.shown().copied().flatten() != Some(id) {
            return;
        }
        match result {
            Ok(table) => {
                self.luts.hover_table = Some(table);
                self.sync_preview_look();
            }
            // A LUT that cannot be read is reported when it is chosen.
            Err(error) => log::warn!("could not read the hovered LUT {id}: {error}"),
        }
    }

    /// Brings the previews' looks up to date, rendering the Output stage
    /// again when they changed, or from the Tone stage, which measures the
    /// profiled scene, when a camera look's exposure changed.
    pub(in crate::app) fn sync_preview_look(&mut self) {
        let look = self.preview_look();
        if same_look(look.as_ref(), self.develop.target_look.as_ref()) {
            return;
        }
        let scene_changed =
            look_scene(look.as_ref()) != look_scene(self.develop.target_look.as_ref());
        self.develop.target_look = look;
        self.queue_preview_processing(if scene_changed {
            ProcessingStage::Tone
        } else {
            ProcessingStage::Output
        });
    }

    /// Asks for `.cube` files to add to the library. With `apply`, the first
    /// imported LUT becomes the open photo's.
    pub(crate) fn choose_lut_files_to_import(&mut self, apply: bool) {
        if !self.luts.is_available() {
            return;
        }
        if self.caps().has_folders() {
            if self.ui.desktop_picker_receiver.is_some() {
                return;
            }
            let dialog = crate::platform::FileDialog::new().add_filter(tr("3D LUTs"), &["cube"]);
            self.luts.apply_next_import = apply;
            self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
                DesktopPickerEvent::LutFiles(dialog.pick_files_on_worker())
            }));
        } else {
            match self.platform.open_lut_files() {
                Ok(()) => self.luts.apply_next_import = apply,
                Err(error) => self.report_error(ErrorKind::Luts, error),
            }
        }
    }

    /// Adds the `.cube` files at `paths` to the library.
    pub(crate) fn import_lut_files(&mut self, paths: &[PathBuf]) {
        let apply = std::mem::take(&mut self.luts.apply_next_import);
        let Some(library) = self.luts.library.as_mut() else {
            return;
        };
        let mut imported = Vec::new();
        let mut failures = Vec::new();
        for path in paths {
            match library.import_file(path) {
                Ok(import) => imported.push(import.entry),
                Err(error) => failures.push(format!(
                    "{}: {error}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                )),
            }
        }
        if apply && self.develop.loaded_raw.is_some() {
            if let Some(entry) = imported.first() {
                self.select_look_lut(Some(entry.id));
            }
        }
        let summary = if imported.len() == 1 {
            tr_fmt("Imported {count} LUT.", &[("count", &imported.len())])
        } else {
            tr_fmt("Imported {count} LUTs.", &[("count", &imported.len())])
        };
        if failures.is_empty() {
            self.ui.notice = Some(summary);
        } else {
            self.report_error(
                ErrorKind::Luts,
                format!("{summary} {}", failures.join(" · ")),
            );
        }
    }

    /// Imports the files a platform picker copied into `folder`, then deletes it.
    pub(in crate::app) fn import_staged_lut_files(&mut self, folder: &Path) {
        let mut paths: Vec<PathBuf> = match std::fs::read_dir(folder) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .collect(),
            Err(error) => {
                self.luts.apply_next_import = false;
                self.report_error(
                    ErrorKind::Luts,
                    tr_fmt(
                        "Could not read the picked LUT files: {error}",
                        &[("error", &error)],
                    ),
                );
                return;
            }
        };
        // Staged names start with their position in the selection.
        paths.sort();
        self.import_lut_files(&paths);
        if let Err(error) = std::fs::remove_dir_all(folder) {
            log::warn!("could not delete the LUT import folder: {error}");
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
    /// and render without it.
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
                    self.sync_preview_look();
                }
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
