//! Comparing the frames of a burst: which is the sharpest, and which are
//! softer than they need to be.
//!
//! The frames are compared where the camera focused each of them, so that one
//! frame's sharp background does not win against another's sharp subject.
//! Frames without a focus point are not compared, nor are those of an exposure
//! bracket with each other: a darker frame shows less detail, not less focus.
//!
//! Both are suggestions. They mark photos and filter them; they rate, flag and
//! delete nothing.

use super::*;
use crate::ui::library::badges::BADGE_EDGE;
use std::hash::{DefaultHasher, Hash, Hasher};

/// A frame less sharp at its focus point than this share of the sharpest frame
/// of its burst is softer than it needs to be.
const SOFT_IN_BURST: f32 = 0.70;
/// The longest pause within a burst, in seconds of the capture date. EXIF
/// dates count whole seconds, so frames taken less than a second apart have
/// dates that differ by one at most.
const BURST_PAUSE_SECONDS: u64 = 1;
/// Frames this many stops of exposure apart are bracketed on purpose. Automatic
/// exposure follows the light in steps of a third of a stop.
const BRACKET_STOPS: f32 = 0.6;
/// A longer burst is compared in parts, which bounds how long one comparison
/// takes on the UI thread.
const MAX_BURST_FRAMES: usize = 60;
/// Bursts are compared at most this often while photos are read.
const COMPARE_INTERVAL: Duration = Duration::from_millis(500);
/// Once this is used up, the remaining bursts wait for the next time.
const COMPARE_BUDGET: Duration = Duration::from_millis(3);

/// What comparing a photo with its burst found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::library) enum FocusVerdict {
    /// The sharpest frame of its burst.
    Sharpest,
    /// Softer than the best frame of its burst, or nothing in it is sharp.
    PossiblySoft,
}

impl FocusVerdict {
    pub(in crate::ui::library) fn label(self) -> &'static str {
        match self {
            Self::Sharpest => tr("Sharpest of burst"),
            Self::PossiblySoft => tr("Possibly soft"),
        }
    }

    pub(super) const fn icon(self) -> &'static str {
        match self {
            Self::Sharpest => FOCUS_ICON,
            // As image editors draw their blur tool.
            Self::PossiblySoft => SOFT_ICON,
        }
    }
}

/// Stands for possibly soft photos.
pub(in crate::ui::library) const SOFT_ICON: &str = egui_phosphor::bold::DROP;

/// Marks a photo's focus in a thumbnail's top-right corner, unless the tile
/// has no room for it.
pub(in crate::ui::library) fn paint_verdict_badge(
    ui: &Ui,
    badges: &mut BadgeSlots,
    verdict: Option<FocusVerdict>,
) {
    if let Some(verdict) = verdict {
        if let Some(slot) = badges.place(Corner::TopRight, BADGE_EDGE) {
            paint_glyph_badge(ui.painter(), slot, verdict.icon());
        }
    }
}

/// When the bursts are compared next.
#[derive(Clone, Copy, Default)]
pub(super) struct BurstComparison {
    /// Something changed since the last pass over the photos began.
    due: bool,
    compared_at: Option<Instant>,
    /// How many photos, by date, the pass under way has gone through.
    resume_at: usize,
}

impl BurstComparison {
    pub(super) fn photos_changed(&mut self) {
        self.due = true;
    }
}

/// Whether `later`, taken no earlier than `earlier`, may be the next frame of
/// its burst.
pub(super) fn continues_burst(earlier: &LibraryAsset, later: &LibraryAsset) -> bool {
    let (from, to) = (earlier.metadata.taken_seconds, later.metadata.taken_seconds);
    from != 0
        && to
            .checked_sub(from)
            .is_some_and(|pause| pause <= BURST_PAUSE_SECONDS)
        && same_kind(earlier, later)
}

/// Whether two photos come from the same camera in the same format. A RAW and
/// its JPEG are sharpened differently, so they are not compared.
pub(super) fn same_kind(a: &LibraryAsset, b: &LibraryAsset) -> bool {
    let extension = |asset: &LibraryAsset| {
        Path::new(&asset.display_name)
            .extension()
            .map(std::ffi::OsStr::to_ascii_lowercase)
    };
    a.metadata.camera == b.metadata.camera && extension(a) == extension(b)
}

/// The exposure that a photo's settings give, in stops. A setting that is not
/// known counts as 1, as it does for each frame of the burst.
fn exposure_stops(asset: &LibraryAsset) -> f32 {
    let known = |setting: f32| if setting > 0.0 { setting } else { 1.0 };
    let settings = &asset.metadata;
    let light = known(settings.shutter_seconds) / known(settings.aperture).powi(2);
    (light * known(settings.iso_speed)).log2()
}

fn same_file(a: &SidecarTarget, b: &SidecarTarget) -> bool {
    match (a, b) {
        (SidecarTarget::Desktop(a), SidecarTarget::Desktop(b)) => a.path() == b.path(),
        (SidecarTarget::Android(a), SidecarTarget::Android(b)) => a.raw_uri == b.raw_uri,
        _ => false,
    }
}

/// The entries of one photo file: the photo and its virtual copies.
type Frame = Vec<usize>;

impl LibraryState {
    /// Compares the bursts whose photos have all been read since the last
    /// time.
    pub(super) fn compare_bursts(&mut self, context: &egui::Context) {
        let BurstComparison { due, resume_at, .. } = self.focus.bursts;
        if !(due || resume_at > 0) || !self.uses_focus() {
            return;
        }
        let since_last = self
            .focus
            .bursts
            .compared_at
            .map_or(COMPARE_INTERVAL, |last| last.elapsed());
        if let Some(wait) = COMPARE_INTERVAL
            .checked_sub(since_last)
            .filter(|wait| !wait.is_zero())
        {
            context.request_repaint_after(wait);
            return;
        }
        let started = Instant::now();
        self.focus.bursts = BurstComparison {
            // What changed while a pass was under way needs another one.
            due: due && resume_at > 0,
            compared_at: Some(started),
            resume_at: 0,
        };

        let mut dated: Vec<(u64, usize)> = self
            .entries
            .iter()
            .enumerate()
            // A JPEG hidden under its RAW is not read, so its burst would wait
            // for it.
            .filter(|(_, entry)| !self.hides_raw_companion(&entry.asset.id))
            .map(|(index, entry)| (entry.asset.metadata.taken_seconds, index))
            .collect();
        dated.sort_unstable();
        // Photos without a date are each on their own.
        let runs = dated.chunk_by(|earlier, later| {
            earlier.0 != 0 && later.0 - earlier.0 <= BURST_PAUSE_SECONDS
        });
        let mut passed = 0;
        for run in runs {
            passed += run.len();
            if passed <= resume_at {
                continue;
            }
            for kind in self.frames_by_kind(run) {
                for burst in kind.chunks(MAX_BURST_FRAMES) {
                    for frames in self.frames_by_exposure(burst) {
                        self.compare_burst(&frames);
                    }
                }
            }
            if started.elapsed() > COMPARE_BUDGET {
                self.focus.bursts.resume_at = passed;
                break;
            }
        }
        let BurstComparison { due, resume_at, .. } = self.focus.bursts;
        if due || resume_at > 0 {
            context.request_repaint_after(COMPARE_INTERVAL);
        }
    }

    /// The photos of a run without a pause, by camera and format.
    fn frames_by_kind(&self, run: &[(u64, usize)]) -> Vec<Vec<Frame>> {
        let asset = |index: usize| &self.entries[index].asset;
        let mut kinds: Vec<Vec<Frame>> = Vec::new();
        let (copies, photos): (Vec<usize>, Vec<usize>) = run
            .iter()
            .map(|&(_, index)| index)
            .partition(|&index| asset(index).virtual_copy().is_some());
        for index in photos {
            let kind = kinds
                .iter_mut()
                .find(|frames| same_kind(asset(frames[0][0]), asset(index)));
            match kind {
                Some(frames) => frames.push(vec![index]),
                None => kinds.push(vec![vec![index]]),
            }
        }
        for index in copies {
            let photo = kinds
                .iter_mut()
                .flatten()
                .find(|frame| same_file(&asset(frame[0]).locator, &asset(index).locator));
            match photo {
                Some(frame) => frame.push(index),
                None => kinds.push(vec![vec![index]]),
            }
        }
        kinds
    }

    /// The frames of a burst, those of an exposure bracket apart.
    fn frames_by_exposure(&self, burst: &[Frame]) -> Vec<Vec<Frame>> {
        let stops = |frame: &Frame| exposure_stops(&self.entries[frame[0]].asset);
        let mut frames = burst.to_vec();
        frames.sort_by(|a, b| stops(a).total_cmp(&stops(b)));
        frames
            .chunk_by(|darker, brighter| stops(brighter) - stops(darker) < BRACKET_STOPS)
            .map(<[Frame]>::to_vec)
            .collect()
    }

    /// Judges the `frames` of a burst, or a photo on its own, once each has
    /// been read. Does nothing when they were compared before.
    fn compare_burst(&mut self, frames: &[Frame]) {
        // A copy hidden or not yet read has its photo's focus.
        let known = |frame: &Frame| {
            frame
                .iter()
                .map(|&index| &self.entries[index].focus)
                .find(|focus| focus.is_settled())
        };
        if !frames.iter().all(|frame| known(frame).is_some()) {
            return;
        }
        let mut hasher = DefaultHasher::new();
        for &index in frames.iter().flatten() {
            let asset = &self.entries[index].asset;
            asset.id.hash(&mut hasher);
            asset.metadata.bytes.hash(&mut hasher);
            asset.metadata.modified_seconds.hash(&mut hasher);
        }
        let burst = Some(hasher.finish());
        if frames
            .iter()
            .flatten()
            .all(|&index| self.entries[index].focus.compared == burst)
        {
            return;
        }

        // Of photos that could not be read, or too small to judge, nothing is said.
        let judged = |frame: &Frame| match &known(frame)?.state {
            FocusState::Known { analysis, soft } if analysis.judgeable => Some((analysis, *soft)),
            _ => None,
        };
        let sharpness = |frame: &Frame| judged(frame)?.0.focus_sharpness();
        let compared: Vec<(usize, f32)> = frames
            .iter()
            .enumerate()
            .filter_map(|(position, frame)| Some((position, sharpness(frame)?)))
            .collect();
        // A photo on its own is not the sharpest of anything.
        let sharpest = compared
            .iter()
            .filter(|_| compared.len() > 1)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let limit = sharpest.map_or(0.0, |(_, best)| best * SOFT_IN_BURST);
        let verdicts: Vec<Option<FocusVerdict>> = frames
            .iter()
            .enumerate()
            .map(|(position, frame)| {
                let (_, soft) = judged(frame)?;
                if soft || sharpness(frame).is_some_and(|sharpness| sharpness < limit) {
                    Some(FocusVerdict::PossiblySoft)
                } else {
                    let is_sharpest = sharpest.is_some_and(|(best, _)| *best == position);
                    is_sharpest.then_some(FocusVerdict::Sharpest)
                }
            })
            .collect();
        for (frame, verdict) in frames.iter().zip(verdicts) {
            for &index in frame {
                let focus = &mut self.entries[index].focus;
                focus.verdict = verdict;
                focus.compared = burst;
            }
        }
    }
}
