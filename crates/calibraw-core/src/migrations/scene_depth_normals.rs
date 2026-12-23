//! Scene normals that development builds between 1.6.1 and the next release
//! saved with DA3Metric-Large's depth.
//!
//! migration: remove in v2.0.0
//!
//! They came from a narrow filter that read the model's blurred outlines and
//! small depth steps as walls, which Relight drew as dark lines and hard-edged
//! patches. The normals follow from the depth stored beside them, so they are
//! derived again as [`SceneNormals::of_inverse_depth`] does for a new result,
//! without running the model. `normals_version` tells the two apart; the
//! schema cannot, because edits use the oldest one that holds them.
//!
//! Normals in the legacy XY encoding came from a model of their own and are
//! left alone (`scene_depth_model`).
//!
//! To remove: delete this file and `SceneNormals::of_disparity`, and ignore a
//! stored `normals_version`.

use crate::pipeline::{
    DisparityMap, MaskImage, SceneCamera, SceneDepth, SceneNormalEncoding, SceneNormals,
};

/// The version of octahedral normals from `SceneNormals::of_inverse_depth`.
const CURRENT: u8 = 1;
/// The longer edge of the largest result the model gives; a larger one did not
/// come from it.
const LARGEST_EDGE: u32 = 1008;

/// What to store as the `normals_version` of `depth`.
pub(crate) fn version(depth: &SceneDepth) -> u8 {
    match depth.normals().encoding() {
        SceneNormalEncoding::Octahedral => CURRENT,
        SceneNormalEncoding::LegacyXy => 0,
    }
}

/// Whether a `normals_version` is left out of the file.
pub(crate) fn is_left_out(version: &u8) -> bool {
    *version == 0
}

/// The normals derived again when those stored with `version` and `encoding`
/// are outdated.
pub(crate) fn migrate(
    version: u8,
    encoding: SceneNormalEncoding,
    disparity: &DisparityMap,
    sky: &MaskImage,
    camera: &SceneCamera,
) -> Option<SceneNormals> {
    let outdated = version < CURRENT && encoding == SceneNormalEncoding::Octahedral;
    if !outdated || disparity.width().max(disparity.height()) > LARGEST_EDGE {
        return None;
    }
    SceneNormals::of_disparity(disparity, sky, camera)
}
