//! Prepare the eight signed OKLab hue offsets once per mixer, shared by
//! photo and mask packing. The shader interpolates them per pixel.

use super::{split_eight, LEGACY_MIXER_HUE, LIMITED_MIXER_HUE};
use crate::pipeline::{MixerHueResponse, HSL_HUE_LIMIT};

/// Turns from Red through Magenta, in the order of MIXER_ANCHORS in
/// view_transform.wgsl. The layout contract checks the shared coordinates.
pub(super) const ANCHORS: [f32; 8] = [
    0.0812052, 0.1465993, 0.3049145, 0.3958204, 0.5410248, 0.7334778, 0.816039, 0.9121206,
];

/// Keep the saved responses on their original raw slider inputs. Wide
/// offsets are computed once here in turns, including neighbouring bands.
pub(super) fn pack_mixer_hue(
    values: [f32; 8],
    response: MixerHueResponse,
) -> ([f32; 4], [f32; 4], u32) {
    // migration: remove in v2.0.0, with the older responses.
    let flags = match response {
        MixerHueResponse::Original => LEGACY_MIXER_HUE,
        MixerHueResponse::Limited => LIMITED_MIXER_HUE,
        MixerHueResponse::Wide => 0,
    };
    if flags != 0 || values == [0.0; 8] {
        let (first, second) = split_eight(values);
        return (first, second, flags);
    }
    // Same nominal travel as the original directed_hue_shift at ±200.
    let requested = std::array::from_fn(|i| {
        let amount = (values[i] / HSL_HUE_LIMIT).clamp(-1.0, 1.0);
        let gap = if amount >= 0.0 {
            ANCHORS[(i + 1) % 8] - ANCHORS[i]
        } else {
            ANCHORS[i] - ANCHORS[(i + 7) % 8]
        };
        1.8 * amount * (gap + 1.0).fract()
    });
    let (first, second) = split_eight(ordered_offsets(requested));
    (first, second, 0)
}

/// Retain v1.6's minimum gap of 10%. Also cap expansion at 190%,
/// limiting the slope to two with the shader's eased interpolation.
/// Each source bounds the offset here by its shortest circular distance,
/// including across the Magenta/Red seam.
fn bounds(offsets: &[f32; 8], hue: f32) -> (f32, f32) {
    let mut lower = f32::NEG_INFINITY;
    let mut upper = f32::INFINITY;
    for (&source, &shift) in ANCHORS.iter().zip(offsets) {
        let distance = (hue - source).abs();
        let limit = 0.9 * distance.min(1.0 - distance);
        lower = lower.max(shift - limit);
        upper = upper.min(shift + limit);
    }
    (lower, upper)
}

fn ordered_offsets(requested: [f32; 8]) -> [f32; 8] {
    // Carry neighbouring colours only as far as each direction requires.
    // An isolated slider therefore gets its full travel even past a neighbour.
    let carried = ANCHORS.map(|hue| {
        let (lower, upper) = bounds(&requested, hue);
        lower.max(0.0) + upper.min(0.0)
    });
    // Opposing moves can demand incompatible spacings. Each envelope
    // obeys both slope limits (min and max preserve them), so their mean
    // does too. Where the shifts already fit, both equal the shift itself.
    ANCHORS.map(|hue| {
        let (lower, upper) = bounds(&carried, hue);
        (lower + upper) * 0.5
    })
}
