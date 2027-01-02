//! Focus stacking of RAW frames into a floating-point master, or of rendered photos into
//! a 16-bit one ([`super::raw_merge::MergeSourceKind::master_samples`]).
use super::merge_progress::MergeStep;
use super::raw_merge::{
    ensure_distinct_sources, merge_sources, Exposures, HotPixelSearch, MergeJob, MergePlan,
    MergedImage, RasterSources, Unaligned,
};
use anyhow::{ensure, Context, Result};
use calibraw_core::pipeline::focus_stack::FocusStack;

/// Photos are taken in the order given, the focus order of a camera's bracket; the middle
/// one is the reference, which halves the largest focus-breathing difference to align.
/// `job.options.reject_motion` does not apply: a stack takes each detail from one frame.
/// The callback reports progress and returns false to cancel between frames/tiles.
pub fn stack_focus(
    job: MergeJob,
    mut progress: impl FnMut(MergeStep) -> bool,
) -> Result<MergedImage> {
    ensure_distinct_sources(job.photos)?;
    let count = job.photos.count();
    let mut order: Vec<usize> = (0..count).collect();
    order.swap(0, count / 2);
    let plan = MergePlan {
        order,
        exposures: Exposures::Equal,
        rasters: RasterSources::Accept,
        hot_pixels: HotPixelSearch::EachPhoto,
        unaligned: Unaligned::Fail,
    };
    let mut stack = None;
    let sources = merge_sources(job, plan, &mut progress, |camera, frame| {
        let stack = match &mut stack {
            Some(stack) => stack,
            None => stack.insert(FocusStack::new(camera.width, camera.height)?),
        };
        stack.add(frame.rgb, frame.registration)
    })?;
    ensure!(progress(MergeStep::Finishing), "Merge cancelled");
    let rgb = stack.context("Focus stack is empty")?.finish()?;
    Ok(sources.finish(rgb))
}
