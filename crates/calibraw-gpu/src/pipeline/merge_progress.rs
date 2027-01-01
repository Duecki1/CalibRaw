//! What a merge tells its progress callback, which returns false to cancel. The callers put
//! it into words: the app in the user's language.
use super::raw_merge::Development;

#[derive(Clone, Copy, Debug)]
pub enum MergeStep {
    /// Works on the `number`th of `count` photos.
    Photo {
        number: usize,
        count: usize,
        work: PhotoWork,
    },
    /// Finds how a panorama's photos lie to each other.
    AligningPhotos,
    /// Blends the `part`th of `parts` tiles of a panorama.
    Blending { part: usize, parts: usize },
    /// Every photo is merged; turns the result into the master's pixels.
    Finishing,
}

/// What a merge does with one photo.
#[derive(Clone, Copy, Debug)]
pub enum PhotoWork {
    /// Opens and decodes it.
    Reading,
    FindingHotPixels,
    /// Repairs its hot pixels and corrects its lens.
    Correcting,
    /// Runs [`super::SourceDenoiser`].
    AiDenoising,
    Developing(Development),
    /// Finds what a panorama matches its photos by.
    FindingFeatures,
    Aligning,
    Merging,
}
