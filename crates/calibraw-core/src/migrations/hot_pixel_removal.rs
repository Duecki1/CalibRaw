//! Hot pixel removal for edits saved by v1.6.1 and earlier.
//!
//! migration: remove in v2.0.0
//!
//! Hot pixel removal was off unless the user turned it on, and files left it
//! out while off. New edits repair hot pixels by default and store the choice
//! in `exposure` in every file. A sidecar saved without it keeps the source
//! it was edited with, removal off, while its photo differs from its start
//! and holds adjustments; any other sidecar takes the new default, as a photo
//! opened for the first time does. A preset saved without it takes the new
//! default too: earlier presets could not hold the choice and v1.6.1 never
//! wrote "off", so a missing field is never a chosen "off". Presets and
//! Lightroom imports therefore need no code.
//!
//! An edit that keeps removal off differs from the defaults in Detail, so
//! Detail shows as edited on it, and copying or pasting Detail from it carries
//! "off". A new preset made from it leaves Detail unselected unless another
//! Detail setting changed (`presets::suggested_selection`), so a preset does
//! not spread "off" unasked; that also means a preset meant to keep hot
//! pixels includes Detail by choice. A raster photo migrates the same way;
//! removal does nothing there.
//!
//! [`LegacyHotPixelRemoval`] reads whether a serialized `edits` object holds
//! the choice, in the same pass as the decoded edit. Checks that compare a
//! serialized `edits` object with the defaults without decoding it leave the
//! field out of the defaults with [`defaults_without_it`].
//!
//! To remove: delete this file and its calls in `sidecar.rs` and
//! `capture_sharpening.rs`. A file without the field then reads as removal
//! on. Keep the rule in `presets::suggested_selection`: the files this
//! migrated were saved again with removal off.

use crate::pipeline::ExposureParams;
use serde::de::IgnoredAny;
use serde::Deserialize;
use serde_json::Value;

/// Whether a serialized `edits` object holds the hot pixel removal choice.
/// Every other field is ignored, so this reads any edit, old or current.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub(crate) struct LegacyHotPixelRemoval {
    #[serde(default)]
    exposure: SavedExposure,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct SavedExposure {
    #[serde(default)]
    hot_pixel_removal: Option<IgnoredAny>,
}

impl LegacyHotPixelRemoval {
    /// Gives `exposure`, decoded from the same `edits` object as `self`, the
    /// choice it rendered with when the file holds none: removal off when
    /// `keeps_rendering`, else left at its default. Returns whether the file
    /// holds none, so that it is saved again in the current layout.
    pub(crate) fn migrate(self, exposure: &mut ExposureParams, keeps_rendering: bool) -> bool {
        if self.exposure.hot_pixel_removal.is_some() {
            return false;
        }
        if keeps_rendering {
            exposure.hot_pixel_removal = false;
        }
        true
    }
}

/// Leaves the choice out of `defaults`, a serialized `edits` object at the
/// defaults, when the serialized `edits` hold none: the versions that saved
/// such files wrote none at their defaults.
pub(crate) fn defaults_without_it(edits: &Value, defaults: &mut Value) {
    let without_it = edits
        .get("exposure")
        .is_some_and(|exposure| exposure.get("hot_pixel_removal").is_none());
    if without_it {
        if let Some(exposure) = defaults.get_mut("exposure").and_then(Value::as_object_mut) {
            exposure.remove("hot_pixel_removal");
        }
    }
}
