//! HDR merge of a RAW exposure bracket into a floating-point master, and of a burst of equal
//! exposures, which reduces noise.
use super::merge_progress::MergeStep;
use super::raw_merge::{
    ensure_distinct_sources, merge_sources, Exposures, HotPixelSearch, MergeJob, MergePlan,
    MergedImage, OpenPhotos, RasterSources, Unaligned,
};
use super::*;
use anyhow::{ensure, Context, Result};
use calibraw_core::pipeline::hdr::{
    collected_light, exposure_scale, FrameSet, HdrAccumulator, HdrFrame, PhotoExposure,
};

/// Merges a bracket. `job.options.reject_motion` deghosts. The callback reports progress and
/// returns false to cancel between frames/tiles.
pub fn merge_hdr_bracket(
    job: MergeJob,
    mut progress: impl FnMut(MergeStep) -> bool,
) -> Result<MergedImage> {
    ensure_distinct_sources(job.photos)?;
    let photos = OpenPhotos::open(job.photos, &mut progress)?;
    let exposures = photos
        .paths()
        .map(|path| {
            let metadata = load_raw_display_metadata(path)?;
            let not_a_bracket =
                || format!("{} is not a RAW exposure bracket source", path.display());
            Ok(PhotoExposure {
                exposure: exposure_scale(
                    metadata.shutter_seconds,
                    metadata.iso_speed,
                    metadata.aperture,
                )
                .with_context(not_a_bracket)?,
                light: collected_light(metadata.shutter_seconds, metadata.aperture)
                    .with_context(not_a_bracket)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // The middle exposure is the reference; it is processed first.
    let mut order: Vec<usize> = (0..exposures.len()).collect();
    order.sort_by(|&a, &b| exposures[a].exposure.total_cmp(&exposures[b].exposure));
    order.swap(0, exposures.len() / 2);
    merge(
        MergeJob {
            photos: &photos,
            ..job
        },
        MergePlan {
            order,
            exposures: Exposures::Known(exposures),
            // Exposures are weighed by how close their sensor values came to clipping.
            rasters: RasterSources::Refuse,
            hot_pixels: HotPixelSearch::EachPhoto,
            unaligned: Unaligned::Fail,
        },
        FrameSet::Bracket,
        progress,
    )
}

/// Merges a burst of equal exposures into one with less noise, on the grid of the middle
/// photo. A photo that cannot be aligned to it is left out. `job.options.reject_motion` keeps the
/// middle photo where something moved; the noise each photo is measured to have tells
/// motion from it.
pub fn denoise_burst(
    job: MergeJob,
    progress: impl FnMut(MergeStep) -> bool,
) -> Result<MergedImage> {
    ensure_distinct_sources(job.photos)?;
    let mut order: Vec<usize> = (0..job.photos.count()).collect();
    order.swap(0, job.photos.count() / 2);
    merge(
        job,
        MergePlan {
            order,
            exposures: Exposures::Recorded,
            rasters: RasterSources::Refuse,
            hot_pixels: HotPixelSearch::EachPhoto,
            unaligned: Unaligned::LeaveOut,
        },
        FrameSet::Burst,
        progress,
    )
}

fn merge(
    job: MergeJob,
    plan: MergePlan,
    frames: FrameSet,
    mut progress: impl FnMut(MergeStep) -> bool,
) -> Result<MergedImage> {
    let reject_motion = job.options.reject_motion;
    let mut accumulator = None;
    let sources = merge_sources(job, plan, &mut progress, |camera, frame| {
        let accumulator = match &mut accumulator {
            Some(accumulator) => accumulator,
            None => accumulator.insert(HdrAccumulator::new(
                camera.width,
                camera.height,
                reject_motion,
                frames,
            )?),
        };
        accumulator.add(HdrFrame {
            rgb: frame.rgb,
            peak: frame.peak,
            exposure: frame.exposure.exposure,
            light: frame.exposure.light,
            registration: frame.registration,
            noise: frame.noise,
        })
    })?;
    ensure!(progress(MergeStep::Finishing), "Merge cancelled");
    let rgb = accumulator.context("Nothing to merge")?.finish()?;
    Ok(sources.finish(rgb))
}
