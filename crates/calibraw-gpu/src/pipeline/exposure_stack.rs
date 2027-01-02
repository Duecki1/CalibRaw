//! Long exposures and star trails: stacks a sequence of RAW frames into a floating-point
//! master, or of rendered photos into a 16-bit one
//! ([`super::raw_merge::MergeSourceKind::master_samples`]).
use super::merge_progress::MergeStep;
use super::raw_merge::{
    ensure_distinct_sources, merge_sources, Exposures, HotPixelSearch, MergeJob, MergePlan,
    MergedImage, RasterSources, Unaligned,
};
use anyhow::{ensure, Context, Result};
use calibraw_core::pipeline::stack::{ExposureStack, StackBlend, StackFrame};

/// Stacks the photos on the grid of the first, showing `blend` of them. A photo that cannot
/// be aligned to it is left out. Hot pixels are told from stars by looking at several photos.
/// `job.options.reject_motion` does not apply: what moves is what a stack shows. The
/// callback reports progress and returns false to cancel between frames/tiles.
pub fn stack_exposures(
    job: MergeJob,
    blend: StackBlend,
    mut progress: impl FnMut(MergeStep) -> bool,
) -> Result<MergedImage> {
    ensure_distinct_sources(job.photos)?;
    let plan = MergePlan {
        order: (0..job.photos.count()).collect(),
        exposures: Exposures::Recorded,
        rasters: RasterSources::Accept,
        hot_pixels: HotPixelSearch::Sequence,
        unaligned: Unaligned::LeaveOut,
    };
    let mut stack = None;
    let sources = merge_sources(job, plan, &mut progress, |camera, frame| {
        let stack = match &mut stack {
            Some(stack) => stack,
            None => stack.insert(ExposureStack::new(camera.width, camera.height, blend)?),
        };
        stack.add(StackFrame {
            rgb: frame.rgb,
            exposure: frame.exposure,
            alignment: frame.registration.alignment,
        })
    })?;
    ensure!(progress(MergeStep::Finishing), "Merge cancelled");
    let rgb = stack.context("Nothing to merge")?.finish()?;
    Ok(sources.finish(rgb))
}
