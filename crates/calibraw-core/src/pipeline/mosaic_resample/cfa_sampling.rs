//! Resampling CFA data at corrected positions without mixing colour channels.

use crate::pipeline::{CfaKind, LoadedRaw};

#[derive(Clone, Copy)]
pub(super) struct CfaSample {
    pub(super) position: [f32; 2],
    pub(super) channel: u8,
    pub(super) output: [usize; 2],
}

/// How many same-colour X-Trans samples a corrected sample is weighted from.
const XTRANS_NEIGHBORS: usize = 4;

/// The mosaic samples a corrected CFA sample is interpolated from, and their
/// weights. Finding them is separate from reading them, so a mosaic whose black
/// level is the same at every pixel reads only its sample values.
#[derive(Clone, Copy)]
pub(super) enum CfaFootprint {
    /// One sample, taken as it is.
    Single(usize),
    /// Bilinear between four samples of one Bayer phase, `[top left, top right,
    /// bottom left, bottom right]`, mixed by `[horizontal, vertical]`.
    Bilinear { indices: [usize; 4], mix: [f32; 2] },
    /// The first `len` of `taps`, `(index, weight)` pairs of same-colour X-Trans
    /// samples, whose weights sum to `weight_sum`.
    Weighted {
        taps: [(usize, f32); XTRANS_NEIGHBORS],
        len: usize,
        weight_sum: f32,
    },
}

impl CfaFootprint {
    /// The samples of CFA colour `sample.channel` of `raw` around source
    /// position `sample.position`: samples of that colour only.
    #[inline]
    pub(super) fn locate(raw: &LoadedRaw, sample: CfaSample, bayer_repeats_2: bool) -> Self {
        let [x, y] = sample.position;
        let finite = x.is_finite() && y.is_finite();
        let interpolated = match raw.cfa_kind {
            CfaKind::Bayer if finite => bayer_phase_bilinear(raw, sample, bayer_repeats_2),
            CfaKind::XTrans if finite => xtrans_same_color_weighted(raw, x, y, sample.channel),
            _ => None,
        };
        interpolated
            .unwrap_or_else(|| Self::Single(nearest_matching_sample(raw, x, y, sample.channel)))
    }

    /// The sample value of `raw` at the footprint.
    pub(super) fn value(self, raw: &LoadedRaw) -> f32 {
        self.interpolate(|index| f32::from(raw.raw_pixels[index]))
    }

    /// The black level of `raw` at the footprint, interpolated like the value:
    /// read noise below black stays there, so it averages out downstream instead
    /// of lifting shadows.
    pub(super) fn black_level(self, raw: &LoadedRaw) -> f32 {
        self.interpolate(|index| raw.black_levels_per_pixel[index])
    }

    /// `read`, a per-pixel quantity of the mosaic, interpolated over the footprint.
    fn interpolate(self, read: impl Fn(usize) -> f32) -> f32 {
        match self {
            Self::Single(index) => read(index),
            Self::Bilinear {
                indices,
                mix: [horizontal, vertical],
            } => {
                let [a, b, c, d] = indices.map(read);
                lerp(lerp(a, b, horizontal), lerp(c, d, horizontal), vertical)
            }
            Self::Weighted {
                taps,
                len,
                weight_sum,
            } => {
                let sum = taps[..len]
                    .iter()
                    .fold(0.0f32, |sum, &(index, weight)| sum + read(index) * weight);
                sum / weight_sum
            }
        }
    }
}

fn xtrans_same_color_weighted(
    raw: &LoadedRaw,
    x: f32,
    y: f32,
    channel: u8,
) -> Option<CfaFootprint> {
    let max_x = raw.width.saturating_sub(1) as i32;
    let max_y = raw.height.saturating_sub(1) as i32;
    let center_x = x.floor() as i32;
    let center_y = y.floor() as i32;
    let mut nearest = [(f32::INFINITY, 0usize); XTRANS_NEIGHBORS];

    for sample_y in (center_y - 3)..=(center_y + 3) {
        if sample_y < 0 || sample_y > max_y {
            continue;
        }
        for sample_x in (center_x - 3)..=(center_x + 3) {
            if sample_x < 0 || sample_x > max_x {
                continue;
            }
            if *raw.color_indices.at(sample_x as usize, sample_y as usize) != channel {
                continue;
            }
            let index = sample_y as usize * raw.width as usize + sample_x as usize;
            let dx = sample_x as f32 - x;
            let dy = sample_y as f32 - y;
            let distance_squared = dx * dx + dy * dy;
            if distance_squared > 12.25 {
                continue;
            }
            if distance_squared < 1e-8 {
                return Some(CfaFootprint::Single(index));
            }

            if distance_squared < nearest[XTRANS_NEIGHBORS - 1].0 {
                let mut slot = XTRANS_NEIGHBORS - 1;
                while slot > 0 && distance_squared < nearest[slot - 1].0 {
                    nearest[slot] = nearest[slot - 1];
                    slot -= 1;
                }
                nearest[slot] = (distance_squared, index);
            }
        }
    }

    // `nearest` is sorted, so the samples found are its finite prefix.
    let mut taps = [(0usize, 0.0f32); XTRANS_NEIGHBORS];
    let mut len = 0;
    let mut weight_sum = 0.0f32;
    for (distance_squared, index) in nearest {
        if !distance_squared.is_finite() {
            continue;
        }
        let weight = 1.0 / distance_squared.max(1e-4).powi(2);
        taps[len] = (index, weight);
        len += 1;
        weight_sum += weight;
    }
    (weight_sum > 1e-6).then_some(CfaFootprint::Weighted {
        taps,
        len,
        weight_sum,
    })
}

#[inline]
fn bayer_phase_bilinear(
    raw: &LoadedRaw,
    sample: CfaSample,
    bayer_repeats_2: bool,
) -> Option<CfaFootprint> {
    let CfaSample {
        position: [x, y],
        channel,
        output: [output_x, output_y],
    } = sample;
    let (x0, x1, tx) = bayer_axis_samples(x, raw.width, (output_x as u32) & 1)?;
    let (y0, y1, ty) = bayer_axis_samples(y, raw.height, (output_y as u32) & 1)?;
    let indices = [
        (y0 * raw.width + x0) as usize,
        (y0 * raw.width + x1) as usize,
        (y1 * raw.width + x0) as usize,
        (y1 * raw.width + x1) as usize,
    ];
    // For a 2x2 repeating Bayer layout, `(x0, y0)`..`(x1, y1)` share both
    // parities with `(output_x, output_y)` (since `bayer_axis_samples` steps by
    // two from `output & 1`), so all four samples are guaranteed to have
    // `channel`. Any other layout is checked sample by sample.
    if !bayer_repeats_2 {
        let coords = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)];
        if coords
            .iter()
            .any(|&(cx, cy)| *raw.color_indices.at(cx as usize, cy as usize) != channel)
        {
            return None;
        }
    }
    Some(CfaFootprint::Bilinear {
        indices,
        mix: [tx, ty],
    })
}

fn bayer_axis_samples(coordinate: f32, extent: u32, phase: u32) -> Option<(u32, u32, f32)> {
    if extent == 0 {
        return None;
    }
    let maximum = extent - 1;
    let first = phase.min(maximum);
    if first > maximum {
        return None;
    }
    let last = first + ((maximum - first) / 2) * 2;
    if first == last {
        return Some((first, first, 0.0));
    }

    let lattice = ((coordinate - first as f32) * 0.5).clamp(0.0, ((last - first) / 2) as f32);
    let lower_step = lattice.floor() as u32;
    let upper_step = (lower_step + 1).min((last - first) / 2);
    let lower = first + lower_step * 2;
    let upper = first + upper_step * 2;
    let mix = if lower == upper {
        0.0
    } else {
        ((coordinate - lower as f32) / (upper - lower) as f32).clamp(0.0, 1.0)
    };
    Some((lower, upper, mix))
}

fn lerp(left: f32, right: f32, amount: f32) -> f32 {
    left + (right - left) * amount
}

fn nearest_matching_sample(raw: &LoadedRaw, x: f32, y: f32, channel: u8) -> usize {
    let max_x = raw.width.saturating_sub(1) as i32;
    let max_y = raw.height.saturating_sub(1) as i32;
    let center_x = x.round().clamp(0.0, max_x as f32) as i32;
    let center_y = y.round().clamp(0.0, max_y as f32) as i32;
    let center = center_y as usize * raw.width as usize + center_x as usize;
    if *raw.color_indices.at(center_x as usize, center_y as usize) == channel {
        return center;
    }

    let radius_limit: i32 = match raw.cfa_kind {
        crate::pipeline::CfaKind::Bayer => 3,
        crate::pipeline::CfaKind::XTrans => 6,
        crate::pipeline::CfaKind::Monochrome => 1,
    };
    let mut best = center;
    let mut best_distance = f32::INFINITY;
    for radius in 1..=radius_limit {
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx.abs() != radius && dy.abs() != radius {
                    continue;
                }
                let sample_x = (center_x + dx).clamp(0, max_x);
                let sample_y = (center_y + dy).clamp(0, max_y);
                if *raw.color_indices.at(sample_x as usize, sample_y as usize) != channel {
                    continue;
                }
                let index = sample_y as usize * raw.width as usize + sample_x as usize;
                let distance = (sample_x as f32 - x).powi(2) + (sample_y as f32 - y).powi(2);
                if distance < best_distance {
                    best = index;
                    best_distance = distance;
                }
            }
        }
        if best_distance.is_finite() {
            return best;
        }
    }
    best
}
