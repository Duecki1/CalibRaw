//! The preview of the LUT the pointer rests on in the Develop card. Saved
//! edits, history and export never contain it.
use super::*;

/// The table of the hovered LUT. One worker reads at a time and the newest row
/// waits for it, so crossing a long list on a slow drive reads two files, not
/// one for every row.
#[derive(Default)]
pub(super) struct HoverTable {
    /// The row whose table is wanted.
    wanted: Option<LutRef>,
    /// The table last read. While the next one is read it still holds the
    /// previous one, so the preview does not flash the photo without a LUT
    /// between rows.
    table: Option<Arc<CubeLut>>,
    reading: Option<(LutRef, mpsc::Receiver<LutTableResult>)>,
}

impl HoverTable {
    /// Ends the preview. A read under way finishes unused.
    pub(super) fn end(&mut self) {
        self.wanted = None;
        self.table = None;
    }

    /// Wants the table of `row`, which `cached` holds if it was read lately.
    fn want(&mut self, row: LutRef, cached: Option<Arc<CubeLut>>) {
        if cached.is_some() {
            self.table = cached;
            self.wanted = None;
        } else {
            self.wanted = Some(row);
        }
    }

    /// Takes a finished read. Returns whether the preview shows another table.
    fn poll(&mut self) -> bool {
        let Some((row, receiver)) = &self.reading else {
            return false;
        };
        let Some(result) = finished(receiver) else {
            return false;
        };
        let row = row.clone();
        self.reading = None;
        if self.wanted.as_ref() != Some(&row) {
            return false;
        }
        self.wanted = None;
        match result {
            Ok(table) => {
                self.table = Some(table);
                true
            }
            // A LUT that cannot be read is reported when it is chosen.
            Err(error) => {
                log::warn!("could not read the hovered LUT {row:?}: {error}");
                false
            }
        }
    }

    /// The row to read now that no read is under way.
    fn next(&self) -> Option<&LutRef> {
        self.wanted.as_ref().filter(|_| self.reading.is_none())
    }
}

impl LutState {
    /// Reads `row` for a preview, on a worker.
    fn read_for_preview(
        &self,
        row: &LutRef,
    ) -> Option<impl FnOnce() -> LutTableResult + Send + 'static> {
        let store = self.store()?;
        let folder = self.linked_folder().cloned();
        let row = row.clone();
        Some(move || match (row, folder) {
            (LutRef::Imported(id), _) => store.load(id),
            (LutRef::File(path), Some(folder)) => folder.load(&path),
            (LutRef::File(_), None) => {
                Err(LutLibraryError::Io(std::io::ErrorKind::NotFound.into()))
            }
        })
    }

    fn cached(&self, row: &LutRef) -> Option<Arc<CubeLut>> {
        match row {
            LutRef::Imported(id) => self.store()?.cached(*id),
            LutRef::File(path) => self.linked_folder()?.cached(path),
        }
    }
}

impl CalibRawApp {
    /// The look of the hovered row, at the edit's amount: `Some(None)` for
    /// the None row. `None` without a hovered row, and until the first
    /// hovered LUT's table is read.
    pub(super) fn hovered_look(&self) -> Option<Option<ResolvedLook>> {
        let choice = self.luts.hover.shown()?;
        if choice.is_none() {
            return Some(None);
        }
        let lut = self.luts.hover_table.table.clone()?;
        Some(Some(ResolvedLook::creative(lut, self.look_lut_amount())))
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
        match self.luts.hover.shown().cloned().flatten() {
            Some(row) => {
                let cached = self.luts.cached(&row);
                self.luts.hover_table.want(row, cached);
                self.read_hovered_lut();
            }
            None => self.luts.hover_table.end(),
        }
        self.sync_preview_look();
    }

    pub(super) fn poll_hovered_lut(&mut self) {
        if self.luts.hover_table.poll() {
            self.sync_preview_look();
        }
        self.read_hovered_lut();
    }

    fn read_hovered_lut(&mut self) {
        let Some(row) = self.luts.hover_table.next().cloned() else {
            return;
        };
        let Some(read) = self.luts.read_for_preview(&row) else {
            return;
        };
        self.luts.hover_table.reading = Some((row, spawn_ui_worker(&self.egui_ctx, read)));
    }
}
