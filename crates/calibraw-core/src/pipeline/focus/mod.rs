//! Where the camera focused and what is sharp, for Focus crops and Quick preview in
//! the library and the Focus overlay in Develop.
//!
//! The focus point is the one the camera recorded in the file ([`FocusArea`],
//! read by `exif_metadata`); a photo without one has none. What is sharp is
//! measured from the pixels: [`SharpnessMap`] scores each small cell, and
//! [`SharpEdges`] are the edges in the sharp ones.
//!
//! The library reads the camera's picture ([`FocusPicture`]); Develop reads
//! the open photo's own samples ([`source_focus`]), so its map lies exactly
//! over the photo.

mod edges;
mod picture;
mod sharpness;
mod source;

pub use edges::SharpEdges;
pub use picture::FocusPicture;
pub use sharpness::SharpnessMap;
pub use source::source_focus;

use serde::{Deserialize, Serialize};

/// The sharpest percent of a photo scores below this only when nothing in it
/// is sharp ([`SharpnessMap::overall`]).
///
/// Measured on 19 photos of 33 megapixels, blurred by a Gaussian: none of the
/// originals score below it, all do with a sigma of 3 pixels, and up to a
/// quarter with 2. So it finds clear misses only; frames of a burst are
/// compared with each other instead ([`FocusAnalysis::focus_sharpness`]). Blur
/// along one direction, as from camera shake, leaves the edges along it sharp
/// and is often not found.
pub const SOFT_OVERALL: f32 = 0.40;

/// Where the camera focused: a part of the upright photo, in fractions of its
/// width and height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FocusArea {
    pub center: [f32; 2],
    pub size: [f32; 2],
}

/// What is known of a photo's focus.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FocusAnalysis {
    pub map: SharpnessMap,
    /// `None` when the file states no focus point.
    pub area: Option<FocusArea>,
    /// Whether the picture is large enough to tell sharp from slightly soft.
    pub judgeable: bool,
}

impl FocusAnalysis {
    /// Whether nothing in the photo is sharp. `false` when the picture is too
    /// small to tell.
    pub fn is_soft(&self) -> bool {
        self.judgeable && self.map.overall() < SOFT_OVERALL
    }

    /// How sharp the photo is where the camera focused, from 0 to 1, for
    /// comparing the frames of a burst.
    pub fn focus_sharpness(&self) -> Option<f32> {
        Some(self.map.around(self.area?.center))
    }
}
