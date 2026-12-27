//! Keeps the Library grid on the photos it showed when it reappears after
//! Develop, a phone's Folders page or any other view. egui keeps the scroll
//! offset in points, which no longer points at the same photos when the
//! entries were rescanned or their rows reflowed meanwhile, and which egui
//! clamps for good in any pass whose content is briefly shorter
//! (`ScrollArea` clamps the offset at the end of every pass it shows).

use super::*;

/// The photo the grid is anchored to and whether it is being restored.
#[derive(Default)]
pub(in crate::ui::library) struct GridAnchor {
    /// The first photo whose tile reaches into the viewport, and its top
    /// minus the viewport's top, in points.
    asset: Option<(LibraryAssetId, f32)>,
    /// The grid's content width when the anchor was taken, in points.
    width: Option<f32>,
    /// `Context::cumulative_pass_nr` of the last pass that drew the grid;
    /// discarded passes count, so a pass that drew the other tab is a gap.
    shown_pass: Option<u64>,
    /// Whether the grid was scrolled away from its top then.
    scrolled: bool,
    /// See [`Self::hold`].
    holding: bool,
    restoring: bool,
}

impl GridAnchor {
    /// Starts a pass of the grid: when the previous pass did not draw it,
    /// the grid reappears and its anchor is restored.
    pub(in crate::ui::library) fn begin_pass(&mut self, pass_nr: u64) {
        if self.shown_pass.is_some_and(|shown| pass_nr > shown + 1) {
            self.restoring = true;
        }
    }

    /// Keeps the grid on the photos it shows while new ones join it, until
    /// the grid is used. A grid at its top stays there, where the newest
    /// photos appear.
    pub(in crate::ui::library) fn hold(&mut self) {
        self.holding = self.scrolled && self.asset.is_some();
        self.hold_again();
    }

    /// Puts the grid back after photos moved while it is held.
    pub(in crate::ui::library) fn hold_again(&mut self) {
        self.restoring |= self.holding;
    }

    /// Ends [`Self::hold`]; a restore that runs goes on.
    pub(in crate::ui::library) fn release(&mut self) {
        self.holding = false;
    }

    /// The content width to lay the grid out at for the restore, while one
    /// runs.
    pub(in crate::ui::library) fn restoring_width(&self) -> Option<f32> {
        self.width
            .filter(|_| self.restoring && self.asset.is_some())
    }

    /// The scroll offset that puts the anchor photo where it was, given the
    /// grid laid out at [`Self::restoring_width`]. A photo that is gone once
    /// the scan has finished ends the restore.
    pub(in crate::ui::library) fn restore_offset(
        &mut self,
        placements: &[egui::Rect],
        visible: &[usize],
        entries: &[LibraryEntry],
        scanning: bool,
    ) -> Option<f32> {
        let rect = self.anchor_rect(placements, visible, entries);
        if rect.is_none() && !scanning {
            self.restoring = false;
        }
        let (_, from_top) = self.asset.as_ref()?;
        Some((rect?.top() - from_top).max(0.0))
    }

    /// Records what this pass showed. While restoring, a grid whose width
    /// changed meanwhile (the window was resized in Develop) returns the
    /// offset that corrects it, and the restore ends once the anchor is
    /// found in a finished scan; otherwise the anchor is taken anew.
    pub(in crate::ui::library) fn note(
        &mut self,
        shown: GridPass<'_>,
        entries: &[LibraryEntry],
        scanning: bool,
    ) -> Option<f32> {
        self.shown_pass = Some(shown.pass_nr);
        if self.restoring {
            let rect = self.anchor_rect(shown.placements, shown.visible, entries);
            let correction = rect
                .zip(self.asset.as_ref())
                .filter(|_| self.width != Some(shown.width))
                .map(|(rect, (_, from_top))| (rect.top() - from_top).max(0.0));
            self.width = Some(shown.width);
            if rect.is_some() && !scanning {
                self.restoring = false;
            }
            return correction;
        }
        let top = shown.viewport.min.y;
        self.scrolled = top > 0.0;
        self.asset = shown
            .placements
            .iter()
            .zip(shown.visible)
            .find(|(rect, _)| rect.bottom() > top)
            .map(|(rect, &index)| (entries[index].asset.id.clone(), rect.top() - top));
        self.width = Some(shown.width);
        None
    }

    /// Leaves the grid where egui has it: the user scrolled, pressed or used
    /// a grid key, or a reveal scrolls to the active photo.
    pub(in crate::ui::library) fn end_restore(&mut self) {
        self.holding = false;
        self.restoring = false;
    }

    fn anchor_rect(
        &self,
        placements: &[egui::Rect],
        visible: &[usize],
        entries: &[LibraryEntry],
    ) -> Option<egui::Rect> {
        let (asset, _) = self.asset.as_ref()?;
        let position = visible
            .iter()
            .position(|&index| entries[index].asset.id == *asset)?;
        placements.get(position).copied()
    }
}

/// One pass of the grid: its layout relative to the content's top-left, in
/// points, and the viewport in the same space.
pub(in crate::ui::library) struct GridPass<'a> {
    pub(in crate::ui::library) placements: &'a [egui::Rect],
    pub(in crate::ui::library) visible: &'a [usize],
    pub(in crate::ui::library) viewport: egui::Rect,
    pub(in crate::ui::library) width: f32,
    pub(in crate::ui::library) pass_nr: u64,
}
