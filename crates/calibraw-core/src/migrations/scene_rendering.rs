//! The rendering of bright and out-of-gamut colours for edits saved by v1.6.1
//! and earlier.
//!
//! migration: remove in v2.0.0
//!
//! Those versions preserved the RGB hue through the sigmoid, which held bright
//! blue LED light at one flat blue up to a hard white centre. New edits render
//! as darktable's sigmoid does with attenuated primaries
//! ([`SceneRendering::AttenuatedPrimaries`]) and store the choice in
//! `exposure`. A sidecar saved without it keeps the rendering it was edited
//! with, [`SceneRendering::HuePreserving`], while its photo differs from its
//! start. A photo at its start takes the new one, as one opened for the first
//! time does, and its Camera match look, which corrects the old rendering, is
//! fitted again when it is next open. A preset saved without the choice keeps
//! the old rendering when it carries the RAW processing settings, which hold
//! it; any other preset does not set it.
//!
//! Readers up to v1.6.1 ignore the choice and render every edit as they always
//! have. No edit is lost, so it does not raise a file's schema.
//!
//! [`LegacySceneRendering`] reads whether a serialized `edits` object holds
//! the choice, in the same pass as the decoded edit.
//!
//! To remove: delete this file, its calls in `sidecar.rs` and `presets.rs`,
//! [`SceneRendering::HuePreserving`] and what it selects in calibraw-gpu
//! (`SCENE_RENDERING_HUE_PRESERVING`): `compress_scene_gamut` in color.wgsl,
//! and `hue_preserving_sigmoid` and `sigmoid_path_to_white` in tonemap.wgsl.
//! Read a stored `"hue_preserving"` as [`SceneRendering::AttenuatedPrimaries`]
//! (`#[serde(alias)]`), so files that hold it still open.

use crate::pipeline::{ExposureParams, SceneRendering};
use crate::sidecar::EditState;
use serde::de::IgnoredAny;
use serde::Deserialize;

/// Whether a serialized `edits` object holds the scene rendering. Every other
/// field is ignored, so this reads any edit, old or current.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub(crate) struct LegacySceneRendering {
    #[serde(default)]
    exposure: SavedExposure,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct SavedExposure {
    #[serde(default)]
    scene_rendering: Option<IgnoredAny>,
}

impl LegacySceneRendering {
    /// Gives `exposure`, decoded from the same `edits` object as `self`, the
    /// rendering it was saved with when the file holds none: the old one when
    /// `keeps_rendering`, else its default. Returns whether the file holds
    /// none, so that it is saved again in the current layout.
    pub(crate) fn migrate(self, exposure: &mut ExposureParams, keeps_rendering: bool) -> bool {
        if self.exposure.scene_rendering.is_some() {
            return false;
        }
        if keeps_rendering {
            exposure.scene_rendering = SceneRendering::HuePreserving;
        }
        true
    }

    /// [`Self::migrate`] for a photo's `edits`, which keep their rendering
    /// when `edited`. A look an unedited photo holds waits for a new fit.
    pub(crate) fn migrate_photo(self, edits: &mut EditState, edited: bool) -> bool {
        let migrated = self.migrate(&mut edits.exposure, edited);
        if migrated && !edited {
            edits.camera_match = std::mem::take(&mut edits.camera_match).awaiting_refit();
        }
        migrated
    }
}
