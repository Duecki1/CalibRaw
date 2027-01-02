//! HDD mode: when photo files are read one at a time.

use super::LibraryState;
use calibraw_core::serialized_reads;

#[derive(Clone, Copy, Debug)]
pub(crate) struct HddMode {
    /// Follow the drive the shown folder is on.
    pub(crate) automatic: bool,
    /// The choice while `automatic` is off.
    pub(crate) manual: bool,
    /// The shown folder is on a hard drive.
    hard_drive: bool,
}

impl HddMode {
    /// The saved choices; no folder is shown yet.
    pub(crate) fn new(automatic: bool, manual: bool) -> Self {
        Self {
            automatic,
            manual,
            hard_drive: false,
        }
    }

    pub(super) fn apply(self) {
        serialized_reads::set_enabled(if self.automatic {
            self.hard_drive
        } else {
            self.manual
        });
    }
}

impl LibraryState {
    pub(crate) fn hdd_mode(&self) -> HddMode {
        self.hdd_mode
    }

    pub(crate) fn set_automatic_hdd_mode(&mut self, automatic: bool) {
        self.hdd_mode.automatic = automatic;
        self.hdd_mode.apply();
    }

    pub(crate) fn set_manual_hdd_mode(&mut self, enabled: bool) {
        self.hdd_mode.manual = enabled;
        self.hdd_mode.apply();
    }

    /// Takes what a scan found out about the shown folder's drive.
    pub(super) fn set_on_hard_drive(&mut self, hard_drive: bool) {
        self.hdd_mode.hard_drive = hard_drive;
        self.hdd_mode.apply();
    }
}
