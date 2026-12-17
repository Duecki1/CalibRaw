//! Prepare the eight signed OKLab hue offsets once per mixer, shared by
//! photo and mask packing. The shader interpolates them per pixel.

use super::{split_eight, LEGACY_MIXER_HUE, LIMITED_MIXER_HUE, WIDE_MIXER_HUE};
use crate::pipeline::{MixerHueResponse, HSL_HUE_LIMIT};

/// Turns from Red through Magenta, in the order of MIXER_ANCHORS in
/// view_transform.wgsl. The layout contract checks the shared coordinates.
pub(super) const ANCHORS: [f32; 8] = [
    0.0812052, 0.1465993, 0.3049145, 0.3958204, 0.5410248, 0.7334778, 0.816039, 0.9121206,
];

/// The hue slider inputs or offsets of the shader, and the flags of the
/// response that reads them. The saved responses up to v1.6.0 take the raw
/// slider values. The others take offsets in turns, computed once here
/// because neighbouring bands move each other.
pub(super) fn pack_mixer_hue(
    values: [f32; 8],
    response: MixerHueResponse,
) -> ([f32; 4], [f32; 4], u32) {
    // migration: remove in v2.0.0, with the older responses.
    let (flags, spacing) = match response {
        MixerHueResponse::Original => (LEGACY_MIXER_HUE, None),
        MixerHueResponse::Limited => (LIMITED_MIXER_HUE, None),
        MixerHueResponse::Wide => (WIDE_MIXER_HUE, Some(Spacing::Ordered)),
        MixerHueResponse::Local => (0, Some(Spacing::Trailing)),
    };
    let (first, second) = split_eight(match spacing {
        Some(spacing) if values != [0.0; 8] => spaced_offsets(requested_offsets(values), spacing),
        _ => values,
    });
    (first, second, flags)
}

/// Each band's own move in turns: ±200 is 1.8 times the gap to the next
/// anchor on that side, so it passes it.
fn requested_offsets(values: [f32; 8]) -> [f32; 8] {
    std::array::from_fn(|i| {
        let amount = (values[i] / HSL_HUE_LIMIT).clamp(-1.0, 1.0);
        let gap = if amount >= 0.0 {
            ANCHORS[(i + 1) % 8] - ANCHORS[i]
        } else {
            ANCHORS[i] - ANCHORS[(i + 7) % 8]
        };
        1.8 * amount * (gap + 1.0).fract()
    })
}

/// How far apart the offsets of two hues may be.
#[derive(Clone, Copy)]
enum Spacing {
    /// The hues between two anchors shrink to a tenth at most and stretch to
    /// 1.9 times at most, so no hue passes another: a band moving past a
    /// neighbour pushes it ahead.
    ///
    /// migration: remove in v2.0.0, with `MixerHueResponse::Wide`.
    Ordered,
    /// Only the stretch is limited, to 3 times. Stretching spreads hue noise,
    /// while a band passing its neighbour does not, so it leaves the colours
    /// ahead alone. Behind it, 3 is the smallest whole stretch at which no
    /// single slider moves more than the next anchor: Blue at -200 moves 124.7
    /// degrees with Magenta, the second, 64.3 degrees behind, which takes at
    /// least 1 + 124.7 / 64.3 = 2.94.
    Trailing,
}

impl Spacing {
    /// The most the offset at `hue` may lie below and above the one at
    /// `source`, in turns. Both bounds obey the triangle inequality around
    /// the circle, so minima and maxima over the sources obey them too.
    fn limits(self, hue: f32, source: f32) -> (f32, f32) {
        match self {
            Self::Ordered => {
                let distance = (hue - source).abs();
                let limit = 0.9 * distance.min(1.0 - distance);
                (limit, limit)
            }
            Self::Trailing => (
                2.0 * (source - hue + 1.0).fract(),
                2.0 * (hue - source + 1.0).fract(),
            ),
        }
    }

    /// The lowest and highest offset at `hue` that each of `offsets` allows.
    fn bounds(self, offsets: &[f32; 8], hue: f32) -> (f32, f32) {
        let mut lower = f32::NEG_INFINITY;
        let mut upper = f32::INFINITY;
        for (&source, &shift) in ANCHORS.iter().zip(offsets) {
            let (below, above) = self.limits(hue, source);
            lower = lower.max(shift - below);
            upper = upper.min(shift + above);
        }
        (lower, upper)
    }
}

fn spaced_offsets(requested: [f32; 8], spacing: Spacing) -> [f32; 8] {
    // Carry neighbouring colours only as far as the spacing requires.
    // An isolated slider therefore gets its full travel even past a neighbour.
    let carried = ANCHORS.map(|hue| {
        let (lower, upper) = spacing.bounds(&requested, hue);
        lower.max(0.0) + upper.min(0.0)
    });
    // Opposing moves can demand incompatible spacings. Each envelope
    // obeys the limits (min and max preserve them), so their mean
    // does too. Where the shifts already fit, both equal the shift itself.
    ANCHORS.map(|hue| {
        let (lower, upper) = spacing.bounds(&carried, hue);
        (lower + upper) * 0.5
    })
}
