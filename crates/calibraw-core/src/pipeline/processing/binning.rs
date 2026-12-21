//! Binning of a sensor mosaic to co-sited RGB ([`BinnedSensor`]) for reduced
//! proxies.

use crate::pipeline::{
    cfa_rgb_channel, lcm_usize, AiDenoisedImage, BinnedClipping, BinnedSensor, CfaKind,
    CompactPixelMap, LoadedRaw, SensorSaturation,
};
use rayon::prelude::*;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

/// The colour index of green.
const GREEN: u8 = 1;

/// Output rows binned together, so that the source rows they share are
/// decoded and horizontally filtered once ([`Binning::bin_band`]).
const BAND_ROWS: usize = 8;

/// One axis of the filter for one output pixel: the source positions it
/// reads and their weights.
type Taps = Vec<(u32, f32)>;

/// Column taps flattened into one contiguous slice plus per-column ranges,
/// avoiding pointer chasing in the inner horizontal filter loop.
struct FlatColumnTaps {
    offsets: Vec<usize>,
    taps: Vec<(u32, f32)>,
}

impl FlatColumnTaps {
    fn from_columns(columns: &[Taps]) -> Self {
        let total: usize = columns.iter().map(Vec::len).sum();
        let mut offsets = Vec::with_capacity(columns.len() + 1);
        let mut taps = Vec::with_capacity(total);
        offsets.push(0);
        for column in columns {
            taps.extend_from_slice(column);
            offsets.push(taps.len());
        }
        Self { offsets, taps }
    }

    #[inline]
    fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    #[inline]
    fn column(&self, px: usize) -> &[(u32, f32)] {
        &self.taps[self.offsets[px]..self.offsets[px + 1]]
    }
}

/// A binned region of a mosaic.
pub(super) struct BinnedMosaic {
    pub(super) sensor: BinnedSensor,
    /// The factor binning scales the sensor's noise variance by, per CFA
    /// channel (R, G1, B, G2), for `NoiseProfile::scaled_variance`.
    pub(super) variance_scale: [f32; 4],
}

/// Bins `region` of `raw`'s mosaic into `output` pixels of co-sited RGB.
/// Each colour is the triangle-filtered mean of its photosites around a
/// pixel's centre, with a half-width of the reduction or
/// [`min_binning_radius`], whichever is larger: every colour is estimated at
/// the same place and filtered for the output's own pixel spacing, so detail
/// finer than the output averages out instead of turning into false colour.
/// On a Bayer mosaic, red and blue are the binned green, in their units,
/// plus the filtered mean of their photosites' difference from the green at
/// them ([`green_guidance`], [`guide_by_green`]): they follow green's detail
/// as a demosaic does, so detail finer than their own photosite spacing does
/// not alias either. An AI-denoised Bayer mosaic is binned alongside with the
/// same weights, and so is where photosites clipped ([`BinnedClipping`]).
/// `None` once `cancel` is set, which is checked every [`BAND_ROWS`] rows.
pub(super) fn bin_mosaic(
    raw: &LoadedRaw,
    [x, y, region_width, region_height]: [u32; 4],
    [width, height]: [u32; 2],
    cancel: &AtomicBool,
) -> Option<BinnedMosaic> {
    let scale_x = f64::from(region_width) / f64::from(width);
    let scale_y = f64::from(region_height) / f64::from(height);
    let radius_x = scale_x.max(min_binning_radius(raw.cfa_kind));
    let radius_y = scale_y.max(min_binning_radius(raw.cfa_kind));
    // The filter's columns depend only on the output column, so they are
    // worked out once instead of for every row.
    let mut column_taps: Vec<Taps> = (0..width)
        .map(|px| triangle_taps(x, px, scale_x, radius_x, raw.width))
        .collect();
    // The source columns the taps reach, and one more on each side for the
    // greens beside each photosite.
    let span_start = column_taps
        .iter()
        .find_map(|taps| taps.first())
        .map_or(0, |&(sx, _)| sx);
    let span_end = column_taps
        .iter()
        .rev()
        .find_map(|taps| taps.last())
        .map_or(0, |&(sx, _)| sx + 1);
    let decoded = span_start.saturating_sub(1)..(span_end + 1).min(raw.width);
    for (sx, _) in column_taps.iter_mut().flatten() {
        *sx -= decoded.start;
    }
    let flat_column_taps = FlatColumnTaps::from_columns(&column_taps);
    let ai_image = raw.ai_denoised_image();
    let clip_level = SensorSaturation::CLIP_DETECTION * raw.sensor_saturation.level();
    let tapped_rows = row_span(y, height, scale_y, radius_y, raw.height);
    let binning = Binning {
        raw,
        ai_mosaic: ai_image.as_ref().and_then(AiDenoisedImage::bayer_cfa),
        clip_level: may_reach(raw, tapped_rows, decoded.clone(), clip_level).then_some(clip_level),
        span: (span_start - decoded.start) as usize..(span_end - decoded.start) as usize,
        decoded,
        column_taps: flat_column_taps,
        origin_y: y,
        scale_y,
        radius_y,
        guidance: green_guidance(raw),
    };

    // One plane of interleaved RGB rows for the sensor and one for the
    // AI-denoised mosaic, handed out to bands of rows that bin in parallel.
    let plane_len = width as usize * height as usize * 3;
    let band_len = width as usize * 3 * BAND_ROWS;
    let mut planes: Vec<Vec<f32>> = (0..binning.plane_count())
        .map(|_| vec![0.0; plane_len])
        .collect();
    let mut bands: Vec<Vec<&mut [f32]>> = (0..(height as usize).div_ceil(BAND_ROWS))
        .map(|_| Vec::with_capacity(planes.len()))
        .collect();
    for plane in &mut planes {
        for (band, rows) in bands.iter_mut().zip(plane.chunks_mut(band_len)) {
            band.push(rows);
        }
    }
    let inverse_counts = bands
        .into_par_iter()
        .enumerate()
        .map(|(band, mut rows)| {
            if cancel.load(Ordering::Relaxed) {
                return [0.0; 3];
            }
            binning.bin_band((band * BAND_ROWS) as u32, &mut rows)
        })
        .reduce(
            || [0.0f64; 3],
            |sum, band| std::array::from_fn(|color| sum[color] + band[color]),
        );
    if cancel.load(Ordering::Relaxed) {
        return None;
    }

    // A binned colour is a weighted mean of independent photosites, so its
    // variance is the sensor's times Σw²/(Σw)², averaged over the pixels. A
    // guided red is that mean plus the binned green less the mean green at
    // its photosites; both greens average nearly the same photosites, so it
    // keeps about the variance of the mean, as does blue.
    let pixels = f64::from(width) * f64::from(height);
    let [mut red, green, mut blue] = inverse_counts.map(|sum| (sum / pixels) as f32);
    if raw.cfa_kind == CfaKind::Monochrome {
        // Only green was binned; the photo's red and blue are that grey.
        planes.iter_mut().for_each(|plane| spread_green(plane));
        (red, blue) = (green, green);
    }
    let mut planes = planes.into_iter();
    let rgb = planes.next()?;
    let ai_rgb = binning.ai_mosaic.and_then(|_| planes.next());
    let clipping = match (planes.next(), planes.next()) {
        // The scan before binning only bounds the levels, so a region can
        // still turn out to have no clipped photosite.
        (Some(shares), Some(clipped_values)) if shares.iter().any(|share| *share > 0.0) => {
            Some(BinnedClipping::new(shares, clipped_values))
        }
        _ => None,
    };
    Some(BinnedMosaic {
        sensor: BinnedSensor::new(rgb, ai_rgb, clipping),
        variance_scale: [red, green, blue, green],
    })
}

/// The half-width, in photosites, of the binning filter at least: the
/// spacing of same-coloured photosites along an axis, so that every colour
/// has samples on both sides of a pixel's centre. Every 2×2 Bayer and 3×3
/// X-Trans window holds all three colours.
pub(super) fn min_binning_radius(cfa_kind: CfaKind) -> f64 {
    match cfa_kind {
        CfaKind::Bayer => 2.0,
        CfaKind::XTrans => 3.0,
        // Every photosite records the one colour.
        CfaKind::Monochrome => 1.0,
    }
}

/// Copies each pixel's green, the colour every photosite of a monochrome
/// mosaic has (`CfaKind::Monochrome`), to its red and blue.
fn spread_green(plane: &mut [f32]) {
    for pixel in plane.chunks_exact_mut(3) {
        let green = pixel[usize::from(GREEN)];
        pixel[0] = green;
        pixel[2] = green;
    }
}

/// One axis of the triangle filter for output pixel `index`: the source
/// positions in the window, clamped to `0..limit`, and their weights.
fn triangle_taps(origin: u32, index: u32, scale: f64, radius: f64, limit: u32) -> Taps {
    let center = f64::from(origin) + (f64::from(index) + 0.5) * scale;
    let first = (center - radius).floor().max(0.0) as u32;
    let last = ((center + radius).ceil().max(0.0) as u32).min(limit.saturating_sub(1));
    (first..=last)
        .filter_map(|position| {
            let weight = 1.0 - ((f64::from(position) + 0.5) - center).abs() / radius;
            (weight > 0.0).then_some((position, weight as f32))
        })
        .collect()
}

/// The source rows the row taps of `height` output rows reach.
fn row_span(origin: u32, height: u32, scale: f64, radius: f64, limit: u32) -> Range<u32> {
    let first = triangle_taps(origin, 0, scale, radius, limit)
        .first()
        .map_or(0, |&(row, _)| row);
    let last = triangle_taps(origin, height.saturating_sub(1), scale, radius, limit)
        .last()
        .map_or(0, |&(row, _)| row);
    first..last + 1
}

/// Whether a photosite of `rows` and `columns` of `raw`'s mosaic may reach
/// `level` in normalized sensor units. It compares codes against the lowest
/// code any photosite could reach the level at, over the channels' white
/// levels and the extremes of the black levels, so it never misses one.
fn may_reach(raw: &LoadedRaw, rows: Range<u32>, columns: Range<u32>, level: f32) -> bool {
    let (_, _, blacks) = raw.black_levels_per_pixel.storage_parts();
    let (lowest_black, highest_black) = blacks
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), &black| {
            (low.min(black), high.max(black))
        });
    if !lowest_black.is_finite() || !highest_black.is_finite() {
        return true;
    }
    // A photosite reaches the level at code `level * white + (1 - level) *
    // black`, linear in its black level, so the extremes bound it.
    let lowest_code = raw
        .white_levels
        .iter()
        .flat_map(|&white| {
            [lowest_black, highest_black]
                .map(|black| level * white.max(black + 1.0) + (1.0 - level) * black)
        })
        .fold(f32::INFINITY, f32::min);
    // An integer threshold keeps the scan a plain comparison of codes.
    let lowest_code = lowest_code.ceil().max(0.0);
    if lowest_code > f32::from(u16::MAX) {
        return false;
    }
    let lowest_code = lowest_code as u16;
    let width = raw.width as usize;
    let samples: &[u16] = &raw.raw_pixels;
    rows.into_par_iter().any(|y| {
        let start = y as usize * width;
        samples[start + columns.start as usize..start + columns.end as usize]
            .iter()
            .any(|&code| code >= lowest_code)
    })
}

/// Whether red and blue are binned as differences from green, and if so
/// the scale of green in each colour's units: the as-shot white balance of
/// green relative to that colour's, so green times it is what a neutral
/// photosite of the colour records. The differences are taken in these
/// units, in which neutral detail has none, while the binned values stay in
/// sensor units, so a later white balance still applies to them.
///
/// Only Bayer mosaics are guided. An X-Trans red or blue photosite has green
/// on both sides along one axis only, so the green at it cannot follow detail
/// along the other and guided colours fringe more than independently binned
/// ones.
fn green_guidance(raw: &LoadedRaw) -> Option<[f32; 3]> {
    if raw.cfa_kind != CfaKind::Bayer {
        return None;
    }
    let usable = |gain: f32| gain.is_finite() && gain > 0.0;
    let green = raw.wb_coeffs[usize::from(GREEN)];
    Some(std::array::from_fn(|color| {
        let gain = raw.wb_coeffs[color];
        if usable(gain) && usable(green) {
            green / gain
        } else {
            1.0
        }
    }))
}

/// What every band of one [`bin_mosaic`] shares.
struct Binning<'a> {
    raw: &'a LoadedRaw,
    ai_mosaic: Option<&'a [u16]>,
    /// The normalized level photosites clip at ([`BinnedClipping`]), when
    /// the region may hold one that reaches it.
    clip_level: Option<f32>,
    /// The source columns decoded for every row. Decoded rows and column
    /// taps count their columns from its start.
    decoded: Range<u32>,
    /// The decoded columns the column taps reach.
    span: Range<usize>,
    /// The taps of every output column.
    column_taps: FlatColumnTaps,
    origin_y: u32,
    scale_y: f64,
    radius_y: f64,
    guidance: Option<[f32; 3]>,
}

impl Binning<'_> {
    /// The planes binned: the sensor, the AI-denoised mosaic when there is
    /// one, then the two of [`BinnedClipping`] when photosites may clip.
    fn plane_count(&self) -> usize {
        1 + usize::from(self.ai_mosaic.is_some()) + 2 * usize::from(self.clip_level.is_some())
    }

    /// Bins the band of output rows from `first_py` into `planes`, each
    /// plane's interleaved RGB rows of the band. Returns, per colour, the sum
    /// over the band's pixels of Σw²/(Σw)².
    fn bin_band(&self, first_py: u32, planes: &mut [&mut [f32]]) -> [f64; 3] {
        let pixels = self.column_taps.len();
        let row_len = pixels * 3;
        let row_count = planes.first().map_or(0, |rows| rows.len() / row_len);
        let row_taps: Vec<Taps> = (first_py..first_py + row_count as u32)
            .map(|py| {
                triangle_taps(
                    self.origin_y,
                    py,
                    self.scale_y,
                    self.radius_y,
                    self.raw.height,
                )
            })
            .collect();
        let tapped = row_taps.iter().flatten().map(|&(sy, _)| sy);
        let (Some(first_row), Some(last_row)) = (tapped.clone().min(), tapped.max()) else {
            return [0.0; 3];
        };

        // Stream each source row through a single L1-resident horizontal filter
        // scratch and accumulate immediately into the band's <= BAND_ROWS
        // output rows, avoiding per-row heap allocations and cache thrashing.
        let value_planes = 1 + usize::from(self.ai_mosaic.is_some());
        let mut band_sums: Vec<RowSums> = (0..row_count)
            .map(|_| RowSums::new_zeroed(pixels, value_planes))
            .collect();
        let mut horiz = HorizRow::new(pixels, value_planes);
        let mut tap_cursor = vec![0usize; row_count];

        let mut push_source_row = |sy: u32, row: &SensorRow| {
            horiz.fill_from_sensor_row(row, &self.column_taps);
            for (r, taps) in row_taps.iter().enumerate() {
                let idx = tap_cursor[r];
                if let Some(&(ty, wy)) = taps.get(idx) {
                    if ty == sy {
                        band_sums[r].accumulate_horiz_row(&horiz, wy);
                        tap_cursor[r] = idx + 1;
                    }
                }
            }
        };

        if let Some(green_scale) = self.guidance {
            let standard_bayer = is_standard_bayer_checkerboard(&self.raw.color_indices);
            let mut prev = SensorRow::default();
            let mut curr = SensorRow::default();
            let mut next = SensorRow::default();
            let mut has_prev = if first_row > 0 {
                prev.decode_into(self, first_row - 1);
                true
            } else {
                false
            };
            curr.decode_into(self, first_row);
            for sy in first_row..=last_row {
                let has_next = if sy + 1 < self.raw.height {
                    next.decode_into(self, sy + 1);
                    true
                } else {
                    false
                };
                guide_by_green(
                    has_prev.then_some(&prev),
                    &mut curr,
                    has_next.then_some(&next),
                    self.span.clone(),
                    green_scale,
                    standard_bayer,
                );
                push_source_row(sy, &curr);
                // Rotate buffers so `prev` holds `sy` (its greens untouched),
                // `curr` holds `sy + 1`, and `next` reuses `old prev`'s memory.
                std::mem::swap(&mut prev, &mut curr);
                std::mem::swap(&mut curr, &mut next);
                has_prev = true;
            }
        } else {
            let mut row = SensorRow::default();
            for sy in first_row..=last_row {
                row.decode_into(self, sy);
                push_source_row(sy, &row);
            }
        }

        let mut inverse_counts = [0.0f64; 3];
        for (row, sums) in band_sums.iter().enumerate() {
            sums.write_row(self.guidance, planes, row * row_len);
            for (count, row_count) in inverse_counts.iter_mut().zip(sums.inverse_counts()) {
                *count += row_count;
            }
        }
        inverse_counts
    }
}

/// A source row of a mosaic over the decoded columns ([`Binning::decoded`]):
/// each photosite's colour, then a plane of values for each binned plane,
/// then each photosite's normalized value where it clipped and 0 elsewhere
/// (empty without a clip level or a clipped photosite in the row).
#[derive(Default)]
struct SensorRow {
    colors: Vec<u8>,
    planes: Vec<Vec<f32>>,
    clipped: Vec<f32>,
}

impl SensorRow {
    /// Decodes row `y` into `self`, reusing its existing buffers, normalized
    /// like `raw_sensor_at` (raw_sampling.wgsl) at black point 0: each
    /// photosite with its own black level and its channel's white level.
    fn decode_into(&mut self, binning: &Binning<'_>, y: u32) {
        let raw = binning.raw;
        let start_col = binning.decoded.start as usize;
        let end_col = binning.decoded.end as usize;
        let len = end_col - start_col;
        let row_start = y as usize * raw.width as usize;
        let color_pat = raw.color_indices.row_pattern(y as usize);
        let black_pat = raw.black_levels_per_pixel.row_pattern(y as usize);
        let clen = color_pat.len();
        let blen = black_pat.len();
        let cpow2 = clen.is_power_of_two();
        let bpow2 = blen.is_power_of_two();

        self.colors.clear();
        self.colors.reserve(len);
        // Precompute `(black, range)` per column when the pattern is short.
        let mut lut_color = [0u8; 64];
        let mut lut_black = [0.0f32; 64];
        let mut lut_range = [1.0f32; 64];
        let period = lcm_usize(clen, blen);
        let use_lut = period <= 64;
        if use_lut {
            for p in 0..period {
                let raw_ch = color_pat[p % clen].min(3);
                let ch = usize::from(raw_ch);
                let black = black_pat[p % blen];
                let white = raw.white_levels[ch].max(black + 1.0);
                lut_color[p] = cfa_rgb_channel(raw_ch) as u8;
                lut_black[p] = black;
                lut_range[p] = white - black;
            }
            let mut phase = start_col % period;
            for _ in 0..len {
                self.colors.push(lut_color[phase]);
                phase += 1;
                if phase == period {
                    phase = 0;
                }
            }
        } else {
            for x in start_col..end_col {
                let raw_ch = color_pat[if cpow2 { x & (clen - 1) } else { x % clen }].min(3);
                self.colors.push(cfa_rgb_channel(raw_ch) as u8);
            }
        }

        let plane_count = 1 + usize::from(binning.ai_mosaic.is_some());
        if self.planes.len() != plane_count {
            self.planes.resize_with(plane_count, Vec::new);
        }
        let sensor: &[u16] = &raw.raw_pixels;
        for (plane_idx, samples) in std::iter::once(sensor).chain(binning.ai_mosaic).enumerate() {
            let src = &samples[row_start + start_col..row_start + end_col];
            let out = &mut self.planes[plane_idx];
            out.clear();
            out.reserve(len);
            if use_lut && period == 2 {
                let p0 = start_col & 1;
                let (b0, r0) = (lut_black[p0], lut_range[p0]);
                let (b1, r1) = (lut_black[p0 ^ 1], lut_range[p0 ^ 1]);
                for (i, &sample) in src.iter().enumerate() {
                    let (black, range) = if (i & 1) == 0 { (b0, r0) } else { (b1, r1) };
                    out.push((f32::from(sample) - black) / range);
                }
            } else if use_lut {
                let mut phase = start_col % period;
                for &sample in src {
                    out.push((f32::from(sample) - lut_black[phase]) / lut_range[phase]);
                    phase += 1;
                    if phase == period {
                        phase = 0;
                    }
                }
            } else {
                for (offset, &sample) in src.iter().enumerate() {
                    let x = start_col + offset;
                    let ch = usize::from(
                        color_pat[if cpow2 { x & (clen - 1) } else { x % clen }].min(3),
                    );
                    let black = black_pat[if bpow2 { x & (blen - 1) } else { x % blen }];
                    let white = raw.white_levels[ch].max(black + 1.0);
                    out.push((f32::from(sample) - black) / (white - black));
                }
            }
        }
        // Taken from the recorded values before guidance turns red and blue
        // into differences from green.
        self.clipped.clear();
        if let (Some(level), Some(values)) = (binning.clip_level, self.planes.first()) {
            if values.iter().any(|&value| value >= level) {
                self.clipped.reserve(values.len());
                for &value in values {
                    self.clipped.push(if value >= level { value } else { 0.0 });
                }
            }
        }
    }
}

/// Whether `color_indices` is a 2×2 Bayer checkerboard where green occupies one
/// diagonal and non-green colours occupy the other, so every interior non-green
/// photosite has green neighbours on all four orthogonal sides and occurs on
/// every second column with the same colour across each row.
fn is_standard_bayer_checkerboard(color_indices: &CompactPixelMap<u8>) -> bool {
    if color_indices.storage_width() != 2 || color_indices.storage_height() != 2 {
        return false;
    }
    let row0 = color_indices.row_pattern(0);
    let row1 = color_indices.row_pattern(1);
    let c00 = cfa_rgb_channel(row0[0]) as u8;
    let c10 = cfa_rgb_channel(row0[1]) as u8;
    let c01 = cfa_rgb_channel(row1[0]) as u8;
    let c11 = cfa_rgb_channel(row1[1]) as u8;
    (c00 == GREEN && c11 == GREEN && c10 != GREEN && c01 != GREEN)
        || (c10 == GREEN && c01 == GREEN && c00 != GREEN && c11 != GREEN)
}

/// Turns the values of `row` in `columns` into what each photosite adds to
/// its colour's mean when red and blue are guided by green
/// ([`green_guidance`]): a green its value, a red or blue its difference
/// from the green at it, times its colour's `green_scale`. That green is
/// interpolated from the green neighbours along the axis where green changes
/// less, so that colour stays smooth across fine detail; they come from
/// `above`, `below` and the row's other decoded columns. Only red and blue
/// change and only greens are read, so the rows beside may already be
/// turned.
fn guide_by_green(
    above: Option<&SensorRow>,
    row: &mut SensorRow,
    below: Option<&SensorRow>,
    columns: Range<usize>,
    green_scale: [f32; 3],
    standard_bayer: bool,
) {
    let SensorRow { colors, planes, .. } = row;
    let width = colors.len();
    for (plane, values) in planes.iter_mut().enumerate() {
        // Fast path for interior rows of a standard 2x2 Bayer mosaic: every
        // non-green pixel at `0 < x < width - 1` has green neighbours on all
        // four sides, and non-green pixels occur every 2 columns.
        if standard_bayer {
            if let (Some(above_row), Some(below_row)) = (above, below) {
                let above_vals = &above_row.planes[plane];
                let below_vals = &below_row.planes[plane];
                let inner_start = columns.start.max(1);
                let inner_end = columns.end.min(width.saturating_sub(1));
                // Handle any boundary column (`0` or `width - 1`) with the general helper.
                if columns.start == 0 && columns.start < columns.end && colors[0] != GREEN {
                    guide_single_pixel(above, below, colors, values, plane, 0, green_scale);
                }
                if inner_start < inner_end {
                    let first = if colors[inner_start] == GREEN {
                        inner_start + 1
                    } else {
                        inner_start
                    };
                    if first < inner_end {
                        let scale = green_scale[usize::from(colors[first])];
                        let mut x = first;
                        while x < inner_end {
                            let l = values[x - 1];
                            let r = values[x + 1];
                            let u = above_vals[x];
                            let d = below_vals[x];
                            let dh = (l - r).abs();
                            let dv = (u - d).abs();
                            let green = if dh < dv {
                                0.5 * (l + r)
                            } else if dv < dh {
                                0.5 * (u + d)
                            } else {
                                // Grouping `(l + r) + (u + d)` matches
                                // `0.5 * (0.5 * (l + r) + 0.5 * (u + d))` in `guide_single_pixel`.
                                0.25 * ((l + r) + (u + d))
                            };
                            values[x] -= scale * green;
                            x += 2;
                        }
                    }
                }
                if columns.end == width
                    && width > 1
                    && columns.start < width
                    && colors[width - 1] != GREEN
                {
                    guide_single_pixel(above, below, colors, values, plane, width - 1, green_scale);
                }
                continue;
            }
        }
        for x in columns.clone() {
            if colors[x] == GREEN {
                continue;
            }
            guide_single_pixel(above, below, colors, values, plane, x, green_scale);
        }
    }
}

fn guide_single_pixel(
    above: Option<&SensorRow>,
    below: Option<&SensorRow>,
    colors: &[u8],
    values: &mut [f32],
    plane: usize,
    x: usize,
    green_scale: [f32; 3],
) {
    let green_beside = |row: Option<&SensorRow>, x: usize| {
        row.filter(|row| row.colors[x] == GREEN)
            .map(|row| row.planes[plane][x])
    };
    let pair = |a: Option<f32>, b: Option<f32>| match (a, b) {
        (Some(a), Some(b)) => Some((0.5 * (a + b), (a - b).abs())),
        (Some(green), None) | (None, Some(green)) => Some((green, f32::INFINITY)),
        (None, None) => None,
    };
    let green_at = |x: usize| (colors[x] == GREEN).then(|| values[x]);
    let left = x.checked_sub(1).and_then(green_at);
    let right = (x + 1 < colors.len()).then(|| green_at(x + 1)).flatten();
    let green = match (
        pair(left, right),
        pair(green_beside(above, x), green_beside(below, x)),
    ) {
        (Some((horizontal, dh)), Some((vertical, dv))) => {
            if dh < dv {
                horizontal
            } else if dv < dh {
                vertical
            } else {
                0.5 * (horizontal + vertical)
            }
        }
        (Some((green, _)), None) | (None, Some((green, _))) => green,
        // No green beside it in a malformed CFA map: no difference.
        (None, None) => values[x],
    };
    values[x] -= green_scale[usize::from(colors[x])] * green;
}

/// Reusable horizontal 1D triangle-filter scratch for one source row: per
/// output pixel and colour, Σwx·v, Σwx, Σwx² and optional clipped sums.
struct HorizRow {
    values: Vec<[f32; 3]>,
    weights: Vec<[f32; 3]>,
    squares: Vec<[f32; 3]>,
    clipped_weights: Vec<[f32; 3]>,
    clipped_values: Vec<[f32; 3]>,
    has_clipped: bool,
}

impl HorizRow {
    fn new(pixels: usize, planes: usize) -> Self {
        Self {
            values: vec![[0.0; 3]; pixels * planes],
            weights: vec![[0.0; 3]; pixels],
            squares: vec![[0.0; 3]; pixels],
            clipped_weights: Vec::new(),
            clipped_values: Vec::new(),
            has_clipped: false,
        }
    }

    fn fill_from_sensor_row(&mut self, row: &SensorRow, column_taps: &FlatColumnTaps) {
        let pixels = column_taps.len();
        let planes = row.planes.len();
        let row_clipped = !row.clipped.is_empty();
        self.has_clipped = row_clipped;
        let colors = &row.colors;
        if planes == 1 && !row_clipped {
            let plane0 = &row.planes[0];
            for px in 0..pixels {
                let mut v = [0.0f32; 3];
                let mut w = [0.0f32; 3];
                let mut sq = [0.0f32; 3];
                for &(x, wx) in column_taps.column(px) {
                    let x = x as usize;
                    let color = usize::from(colors[x]);
                    v[color] += wx * plane0[x];
                    w[color] += wx;
                    sq[color] += wx * wx;
                }
                self.values[px] = v;
                self.weights[px] = w;
                self.squares[px] = sq;
            }
            return;
        }
        self.values.fill([0.0; 3]);
        if row_clipped {
            self.clipped_weights.resize(pixels, [0.0; 3]);
            self.clipped_values.resize(pixels, [0.0; 3]);
        }
        for px in 0..pixels {
            let mut w = [0.0f32; 3];
            let mut sq = [0.0f32; 3];
            let mut cw = [0.0f32; 3];
            let mut cv = [0.0f32; 3];
            for &(x, wx) in column_taps.column(px) {
                let x = x as usize;
                let color = usize::from(colors[x]);
                for (plane, plane_vals) in row.planes.iter().enumerate() {
                    self.values[plane * pixels + px][color] += wx * plane_vals[x];
                }
                w[color] += wx;
                sq[color] += wx * wx;
                if row_clipped && row.clipped[x] > 0.0 {
                    cw[color] += wx;
                    cv[color] += wx * row.clipped[x];
                }
            }
            self.weights[px] = w;
            self.squares[px] = sq;
            if row_clipped {
                self.clipped_weights[px] = cw;
                self.clipped_values[px] = cv;
            }
        }
    }
}

/// The filter sums of one output row, per output pixel and colour.
#[derive(Default)]
struct RowSums {
    /// Σw·contribution of each plane, plane after plane.
    values: Vec<[f32; 3]>,
    /// Σw.
    weights: Vec<[f32; 3]>,
    /// Σw².
    squares: Vec<[f32; 3]>,
    /// Σw over clipped photosites, empty while no row read clipped.
    clipped_weights: Vec<[f32; 3]>,
    /// Σw·value over clipped photosites, empty while no row read clipped.
    clipped_values: Vec<[f32; 3]>,
}

impl RowSums {
    fn new_zeroed(pixels: usize, planes: usize) -> Self {
        Self {
            values: vec![[0.0; 3]; pixels * planes],
            weights: vec![[0.0; 3]; pixels],
            squares: vec![[0.0; 3]; pixels],
            clipped_weights: Vec::new(),
            clipped_values: Vec::new(),
        }
    }

    /// Accumulates one horizontally filtered source row with vertical weight `wy`.
    fn accumulate_horiz_row(&mut self, hrow: &HorizRow, wy: f32) {
        let wy2 = wy * wy;
        for (dst, src) in self.values.iter_mut().zip(&hrow.values) {
            dst[0] += wy * src[0];
            dst[1] += wy * src[1];
            dst[2] += wy * src[2];
        }
        for (dst, src) in self.weights.iter_mut().zip(&hrow.weights) {
            dst[0] += wy * src[0];
            dst[1] += wy * src[1];
            dst[2] += wy * src[2];
        }
        for (dst, src) in self.squares.iter_mut().zip(&hrow.squares) {
            dst[0] += wy2 * src[0];
            dst[1] += wy2 * src[1];
            dst[2] += wy2 * src[2];
        }
        if hrow.has_clipped {
            let pixels = self.weights.len();
            if self.clipped_weights.is_empty() {
                self.clipped_weights.resize(pixels, [0.0; 3]);
                self.clipped_values.resize(pixels, [0.0; 3]);
            }
            for (dst, src) in self.clipped_weights.iter_mut().zip(&hrow.clipped_weights) {
                dst[0] += wy * src[0];
                dst[1] += wy * src[1];
                dst[2] += wy * src[2];
            }
            for (dst, src) in self.clipped_values.iter_mut().zip(&hrow.clipped_values) {
                dst[0] += wy * src[0];
                dst[1] += wy * src[1];
                dst[2] += wy * src[2];
            }
        }
    }

    /// Writes each plane's means as interleaved RGB from `offset` of its
    /// output in `planes`, followed by the two planes of [`BinnedClipping`]
    /// when photosites may clip. Guided red and blue are differences from
    /// green, so green is added back to them. The window holds every colour
    /// of a Bayer or X-Trans mosaic ([`min_binning_radius`]); one a malformed
    /// CFA map leaves out adds nothing.
    fn write_row(&self, guidance: Option<[f32; 3]>, planes: &mut [&mut [f32]], offset: usize) {
        let pixels = self.weights.len();
        let green_scale = guidance.unwrap_or_default();
        let green = usize::from(GREEN);
        let value_planes = self.values.len() / pixels.max(1);
        let (value_outputs, clipping_outputs) = planes.split_at_mut(value_planes.min(planes.len()));
        if let [shares, clipped_values] = clipping_outputs {
            for (px, weights) in self.weights.iter().enumerate() {
                // Empty sums: no row the pixel reads clipped.
                let clipped = self
                    .clipped_weights
                    .get(px)
                    .zip(self.clipped_values.get(px));
                for (color, &weight) in weights.iter().enumerate() {
                    let destination = offset + px * 3 + color;
                    let (share, value) = match clipped {
                        Some((clipped_weights, clipped_sums)) if weight > 0.0 => (
                            clipped_weights[color] / weight,
                            clipped_sums[color] / weight,
                        ),
                        _ => (0.0, 0.0),
                    };
                    shares[destination] = share;
                    clipped_values[destination] = value;
                }
            }
        }
        for (plane, output) in value_outputs.iter_mut().enumerate() {
            let values = &self.values[plane * pixels..(plane + 1) * pixels];
            for (px, (sums, weights)) in values.iter().zip(&self.weights).enumerate() {
                let mean = |color: usize| {
                    if weights[color] > 0.0 {
                        sums[color] / weights[color]
                    } else {
                        0.0
                    }
                };
                for color in 0..3 {
                    let scale = if color == green {
                        0.0
                    } else {
                        green_scale[color]
                    };
                    output[offset + px * 3 + color] = scale * mean(green) + mean(color);
                }
            }
        }
    }

    /// Per colour, the sum over the row's pixels of Σw²/(Σw)².
    fn inverse_counts(&self) -> [f64; 3] {
        let mut inverse_counts = [0.0f64; 3];
        for (weights, squares) in self.weights.iter().zip(&self.squares) {
            for color in 0..3 {
                if weights[color] > 0.0 {
                    inverse_counts[color] +=
                        f64::from(squares[color] / (weights[color] * weights[color]));
                }
            }
        }
        inverse_counts
    }
}
