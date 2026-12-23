//! Depth Range masks saved before their positions followed distance, by
//! schemas 1 to 15.
//!
//! migration: remove in v2.0.0
//!
//! Near, Far and their feathers were positions in disparity, which crowds
//! everything but the nearest surfaces into the far end of the slider. New
//! masks use the log of distance ([`DepthRangeScale::Distance`]) and say so
//! in `scale`. A mask saved without it keeps selecting in disparity
//! ([`DepthRangeScale::Disparity`]): the two scales bend its fades
//! differently and depend on the photo's camera, which a preset does not
//! have, so its positions cannot be converted exactly. It is written without
//! `scale` again, so its file and fingerprint stay as they were and nothing
//! needs saving again.
//!
//! To remove: delete this file and [`DepthRangeScale`] with the disparity
//! map of `SceneDepth` and `SceneCamera::selection`, and ignore a stored
//! `scale`.

use crate::pipeline::{DepthRangeScale, MaskGeometry, MaskStack};

/// The scale of a mask stored with `scale`, absent in older files.
pub(crate) fn stored(scale: Option<DepthRangeScale>) -> DepthRangeScale {
    scale.unwrap_or(DepthRangeScale::Disparity)
}

/// Whether a mask's `scale` is left out of the file.
pub(crate) fn is_left_out(scale: &DepthRangeScale) -> bool {
    *scale == DepthRangeScale::Disparity
}

/// Whether readers up to schema 15, which ignore `scale`, would show a mask of
/// `masks` with another selection.
pub(crate) fn uses_distance(masks: &MaskStack) -> bool {
    masks
        .masks
        .iter()
        .flat_map(|mask| &mask.components)
        .any(|component| {
            matches!(
                &component.geometry,
                MaskGeometry::DepthRange { range, .. } if range.scale == DepthRangeScale::Distance
            )
        })
}
