//! What a camera look does to each group of colours in the photo.
//!
//! An average over all pixels hides a small subject: on a portrait in front
//! of a blue curtain, skin is one or two pixels in a hundred, and a look that
//! suits the curtain but turns the skin green still scores well. The fit
//! therefore also compares each hue of the preview on its own, before and
//! after the look.

use super::delta_e::ciede2000;
use super::solve::median;

/// CIELAB chroma below which a preview colour counts as neutral; its hue is
/// mostly noise.
const NEUTRAL_CHROMA: f32 = 12.0;
/// Hue sectors of equal width, the first centred on the CIELAB a* axis.
const HUE_SECTORS: usize = 8;
const SECTOR_DEGREES: f32 = 360.0 / HUE_SECTORS as f32;
pub(super) const GROUPS: usize = HUE_SECTORS + 1;
const NEUTRAL_GROUP: usize = HUE_SECTORS;
pub(super) const GROUP_LABELS: [&str; GROUPS] = [
    "red", "orange", "yellow", "green", "teal", "cyan", "blue", "magenta", "neutral",
];

/// Smaller groups, as a share of the compared pixels and as a count, are too
/// few to judge.
const MIN_GROUP_SHARE: f32 = 0.005;
const MIN_GROUP_SAMPLES: usize = 40;

/// How much further from the preview a look may move a group's median hue. It
/// must exceed both limits to count: the angle, in degrees, and the CIELAB hue
/// difference ΔH*ab. A few degrees are invisible on a pale colour, and ΔH*ab
/// alone would be strict on vivid ones. Set on the Demo and TestFiles photos
/// (2026-12).
const MAX_HUE_RISE: f32 = 5.0;
const MAX_HUE_DISTANCE_RISE: f32 = 2.5;
/// How much a look may raise a group's mean CIEDE2000.
const MAX_DELTA_E_RISE: f32 = 1.0;
/// A group whose mean CIEDE2000 falls to this share of the canonical render's
/// is much closer to the preview as a whole, so its hue is not held against
/// the look. It happens where the canonical render has another exposure.
const CLEARLY_CLOSER: f32 = 0.5;

/// How a look changed one group's distance from the preview, relative to the
/// canonical render. Negative values are improvements.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColourGroupChange {
    /// The group's name, for diagnostics.
    pub label: &'static str,
    /// The group's share of the compared pixels.
    pub share: f32,
    /// Change of the median hue error, in degrees of CIELAB hue; zero for
    /// neutrals, which have no meaningful hue.
    pub hue_rise: f32,
    /// The same change as CIELAB ΔH*ab, which grows with chroma.
    pub hue_distance_rise: f32,
    /// Mean CIEDE2000 under the look.
    pub delta_e: f32,
    /// Its change from the canonical render's.
    pub delta_e_rise: f32,
}

impl ColourGroupChange {
    /// Whether the group stays about as close to the preview as it was.
    pub fn is_acceptable(&self) -> bool {
        self.severity() <= 1.0
    }

    /// The larger rise, of hue or CIEDE2000, as a share of its limit.
    fn severity(&self) -> f32 {
        let delta_e = self.delta_e_rise / MAX_DELTA_E_RISE;
        if self.delta_e <= CLEARLY_CLOSER * (self.delta_e - self.delta_e_rise) {
            return delta_e;
        }
        (self.hue_rise / MAX_HUE_RISE)
            .min(self.hue_distance_rise / MAX_HUE_DISTANCE_RISE)
            .max(delta_e)
    }
}

/// One compared pixel in CIELAB.
pub(super) struct ComparedColour {
    pub(super) preview: [f32; 3],
    pub(super) canonical: [f32; 3],
    pub(super) looked: [f32; 3],
}

/// Signed hue errors of a group's samples against the preview.
#[derive(Default)]
struct HueErrors {
    degrees: Vec<f32>,
    distance: Vec<f32>,
}

impl HueErrors {
    fn push(&mut self, lab: [f32; 3], preview: [f32; 3]) {
        let degrees = hue_difference(hue(lab), hue(preview));
        let chroma = |lab: [f32; 3]| lab[1].hypot(lab[2]);
        self.degrees.push(degrees);
        // ΔH*ab, the signed form of √(Δa*² + Δb*² − ΔC*²), written as the
        // CIEDE2000 hue term is in Sharma, Wu and Dalal (2005).
        self.distance.push(
            2.0 * (chroma(lab) * chroma(preview)).sqrt() * (degrees.to_radians() * 0.5).sin(),
        );
    }

    /// The size of the median error, in degrees and as ΔH*ab.
    fn medians(&mut self) -> [f32; 2] {
        [median(&mut self.degrees), median(&mut self.distance)].map(f32::abs)
    }
}

#[derive(Default)]
struct Group {
    canonical_hue: HueErrors,
    looked_hue: HueErrors,
    canonical_delta_e: f64,
    looked_delta_e: f64,
    samples: usize,
}

/// The group the look serves worst, `None` when no group is large enough to
/// judge.
pub(super) fn worst_colour_group(
    colours: impl IntoIterator<Item = ComparedColour>,
) -> Option<ColourGroupChange> {
    let mut groups: [Group; GROUPS] = std::array::from_fn(|_| Group::default());
    let mut total = 0_usize;
    for colour in colours {
        let index = group_index(colour.preview);
        let group = &mut groups[index];
        if index != NEUTRAL_GROUP {
            group.canonical_hue.push(colour.canonical, colour.preview);
            group.looked_hue.push(colour.looked, colour.preview);
        }
        group.canonical_delta_e += f64::from(ciede2000(colour.canonical, colour.preview));
        group.looked_delta_e += f64::from(ciede2000(colour.looked, colour.preview));
        group.samples += 1;
        total += 1;
    }
    groups
        .into_iter()
        .zip(GROUP_LABELS)
        .filter_map(|(mut group, label)| {
            if !can_be_judged(group.samples, total) {
                return None;
            }
            let share = group.samples as f32 / total.max(1) as f32;
            let [delta_e, canonical_delta_e] = [group.looked_delta_e, group.canonical_delta_e]
                .map(|sum| (sum / group.samples as f64) as f32);
            let [degrees, distance] = group.looked_hue.medians();
            let [canonical_degrees, canonical_distance] = group.canonical_hue.medians();
            Some(ColourGroupChange {
                label,
                share,
                hue_rise: degrees - canonical_degrees,
                hue_distance_rise: distance - canonical_distance,
                delta_e,
                delta_e_rise: delta_e - canonical_delta_e,
            })
        })
        .max_by(|first, second| first.severity().total_cmp(&second.severity()))
}

/// Whether a group of `samples` out of `total` compared pixels is large enough
/// to judge.
pub(super) fn can_be_judged(samples: usize, total: usize) -> bool {
    samples >= MIN_GROUP_SAMPLES && samples as f32 >= MIN_GROUP_SHARE * total as f32
}

/// Whether enough of `colours`, in CIELAB, are neutral to judge neutrals by.
pub(super) fn has_neutrals(colours: impl IntoIterator<Item = [f32; 3]>) -> bool {
    let (mut neutrals, mut total) = (0, 0);
    for lab in colours {
        neutrals += usize::from(group_index(lab) == NEUTRAL_GROUP);
        total += 1;
    }
    can_be_judged(neutrals, total)
}

/// The group a CIELAB colour belongs to, an index into [`GROUP_LABELS`].
pub(super) fn group_index(lab: [f32; 3]) -> usize {
    if lab[1].hypot(lab[2]) < NEUTRAL_CHROMA {
        return NEUTRAL_GROUP;
    }
    let sector = (hue(lab).rem_euclid(360.0) / SECTOR_DEGREES).round() as usize;
    sector % HUE_SECTORS
}

/// The CIELAB hue angle in degrees, in `(-180, 180]`.
fn hue(lab: [f32; 3]) -> f32 {
    lab[2].atan2(lab[1]).to_degrees()
}

/// `hue - target` on the shorter way round, in degrees.
fn hue_difference(hue: f32, target: f32) -> f32 {
    (hue - target + 180.0).rem_euclid(360.0) - 180.0
}
