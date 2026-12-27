//! Sensor data from LibRaw: active area, its pixel copy, CFA layout, black and white levels.

use super::*;

pub(super) fn normalize_libraw_linear_max<T>(value: T) -> u32
where
    u32: TryFrom<T>,
{
    u32::try_from(value).unwrap_or(0)
}

/// `len` samples of 0. The memory is requested zeroed, so its pages are
/// mapped by the threads that first write them instead of being filled here.
pub(super) fn zeroed_samples(len: usize) -> Result<Vec<u16>> {
    bytemuck::allocation::try_zeroed_vec(len)
        .map_err(|()| anyhow!("no memory for {len} RAW samples"))
}

/// Pentax cameras whose sensor masks its last columns, which the pinned LibRaw
/// keeps in the active area of their PEFs: LibRaw's normalized model, the
/// sensor's `[width, height]`, and the columns from the left that record light.
///
/// Measured on PEFs of both cameras: columns 5492 to 5503 hold only the black
/// level. rawspeed's data/cameras.xml crops the same 12 columns, and the
/// cameras' own DNGs leave them out of their ActiveArea.
const MASKED_RIGHT_COLUMNS: [(&str, [u16; 2], u16); 2] =
    [("K-S1", [5504, 3664], 5492), ("K-S2", [5504, 3664], 5492)];

/// Takes the columns of [`MASKED_RIGHT_COLUMNS`] out of the active area of the
/// file just opened in `ctx`.
pub(super) fn trim_masked_columns(ctx: &mut LibRawContext) {
    let data = ctx.data_mut();
    // A DNG declares its own active area.
    if data.idata.dng_version != 0 || c_array_to_string(&data.idata.normalized_make) != "Pentax" {
        return;
    }
    let model = c_array_to_string(&data.idata.normalized_model);
    let sensor = [data.sizes.raw_width, data.sizes.raw_height];
    let Some((_, _, width)) = MASKED_RIGHT_COLUMNS
        .iter()
        .find(|(name, dimensions, _)| *name == model && *dimensions == sensor)
    else {
        return;
    };
    // Margins of LibRaw's own, once it has them for these cameras, win.
    if data.sizes.left_margin != 0 || data.sizes.width != data.sizes.raw_width {
        return;
    }
    // `libraw_open_file` fills both, and `libraw_unpack` copies the first over
    // the second; LibRaw's `adjust_to_raw_inset_crop` sets both as well.
    data.sizes.width = *width;
    data.rawdata.sizes.width = *width;
}

type ActivePixelData = (
    u32,
    u32,
    Vec<u16>,
    CompactPixelMap<u8>,
    CompactPixelMap<f32>,
);

pub(super) struct ActivePixelCopy<'a> {
    pub(super) raw: *mut ffi::libraw_data_t,
    pub(super) raw_image: *const u16,
    pub(super) raw_dimensions: [u32; 2],
    pub(super) crop_origin: [u32; 2],
    pub(super) dimensions: [u32; 2],
    pub(super) raw_pitch: usize,
    pub(super) flip: i32,
    pub(super) cfa_kind: CfaKind,
    pub(super) cdesc: [u8; 4],
    pub(super) cfa_map: [u8; 4],
    pub(super) shared_black: u32,
    pub(super) cblack: &'a [u32],
}

/// Copies the active area out of the decoded sensor buffer, oriented, with its
/// CFA colour and black level per pixel.
///
/// # Safety
///
/// `raw` must be a live LibRaw context with the file opened, and `raw_image`
/// its sensor's buffer: `raw_height` rows of `raw_pitch` bytes (`raw_width`
/// samples when the pitch is 0), alive and unmodified during the call. The
/// crop and pitch are checked against these dimensions here.
pub(super) unsafe fn copy_active_pixels(request: ActivePixelCopy<'_>) -> Result<ActivePixelData> {
    let ActivePixelCopy {
        raw,
        raw_image,
        raw_dimensions: [raw_width, raw_height],
        crop_origin: [crop_x, crop_y],
        dimensions: [width, height],
        raw_pitch,
        flip,
        cfa_kind,
        cdesc,
        cfa_map,
        shared_black,
        cblack,
    } = request;
    let raw_width = raw_width as usize;
    let raw_height = raw_height as usize;
    let crop_x = crop_x as usize;
    let crop_y = crop_y as usize;
    let width = width as usize;
    let height = height as usize;
    let row_bytes = raw_width
        .checked_mul(std::mem::size_of::<u16>())
        .ok_or_else(|| anyhow!("RAW row size overflow"))?;
    let pitch = if raw_pitch == 0 { row_bytes } else { raw_pitch };
    if pitch < row_bytes {
        return Err(anyhow!(
            "LibRaw raw_pitch ({pitch}) is smaller than one decoded row ({row_bytes})"
        ));
    }
    if pitch % std::mem::align_of::<u16>() != 0 {
        return Err(anyhow!("LibRaw raw_pitch ({pitch}) is not u16-aligned"));
    }

    let crop_right = crop_x
        .checked_add(width)
        .ok_or_else(|| anyhow!("active RAW horizontal crop overflow"))?;
    let crop_bottom = crop_y
        .checked_add(height)
        .ok_or_else(|| anyhow!("active RAW vertical crop overflow"))?;
    if crop_bottom > raw_height || crop_right > raw_width {
        return Err(anyhow!("active RAW crop exceeds decoded RAW buffer"));
    }

    let (out_width, out_height) = match flip {
        5 | 6 => (height, width),
        _ => (width, height),
    };
    let output_len = out_width
        .checked_mul(out_height)
        .ok_or_else(|| anyhow!("oriented RAW dimensions overflow"))?;
    validate_raw_dimensions(out_width as u32, out_height as u32)?;
    let mut pixels = zeroed_samples(output_len).context("reserve oriented RAW pixel buffer")?;

    // Verify the full decoded buffer span once so `raw_y * pitch_u16` cannot
    // overflow for any `raw_y < raw_height` (`pitch` is u16-aligned above).
    raw_height
        .checked_mul(pitch)
        .ok_or_else(|| anyhow!("RAW buffer size overflow"))?;
    let pitch_u16 = pitch / std::mem::size_of::<u16>();

    // Matches `oriented_source_pos` and `(out_width, out_height)` above:
    // flips 3, 5 and 6 rotate, and 0 or any other value keeps identity.
    match flip {
        3 => {
            let raw_image_addr = raw_image as usize;
            pixels
                .par_chunks_mut(out_width)
                .enumerate()
                .for_each(|(y, destination)| {
                    let raw_y = crop_y + (height - 1 - y);
                    // SAFETY: `raw_y < raw_height`, `raw_height * pitch` did not
                    // overflow, `pitch` is u16-aligned, and `crop_x + width <= raw_width`
                    // (all checked above); the buffer is read-only across threads.
                    let source = unsafe {
                        let row_ptr = (raw_image_addr as *const u16).add(raw_y * pitch_u16);
                        std::slice::from_raw_parts(row_ptr.add(crop_x), width)
                    };
                    for (dst, &src) in destination.iter_mut().zip(source.iter().rev()) {
                        *dst = src;
                    }
                });
        }
        5 | 6 => {
            // 90° rotation: transpose in cache-friendly 32x32 tiles so each
            // source row read serves 32 consecutive photosites from one cache
            // line instead of striding across rows on every pixel.
            const TILE: usize = 32;
            let raw_image_addr = raw_image as usize;
            pixels
                .par_chunks_mut(out_width * TILE)
                .enumerate()
                .for_each(|(band_index, band)| {
                    let y0 = band_index * TILE;
                    let y_len = band.len() / out_width;
                    let base_ptr = raw_image_addr as *const u16;
                    for x0 in (0..out_width).step_by(TILE) {
                        let x_len = (out_width - x0).min(TILE);
                        if flip == 5 {
                            // `oriented_source_pos(x, y, w, h, 5) = (w - 1 - y, x)`.
                            // Decreasing `src_x` across `dy` stays contiguous in the source row.
                            let src_x_high = crop_x + (width - 1 - y0);
                            for dx in 0..x_len {
                                let raw_y = crop_y + x0 + dx;
                                // SAFETY: `raw_y < raw_height`, `raw_height * pitch` did not
                                // overflow, `src_x_high - (y_len - 1) >= crop_x`, and
                                // `src_x_high < raw_width` (checked above).
                                let row_ptr = unsafe { base_ptr.add(raw_y * pitch_u16) };
                                let dst_col = x0 + dx;
                                for dy in 0..y_len {
                                    // SAFETY: `src_x_high - dy` lies in `crop_x..crop_x + width`.
                                    band[dy * out_width + dst_col] =
                                        unsafe { *row_ptr.add(src_x_high - dy) };
                                }
                            }
                        } else {
                            // `oriented_source_pos(x, y, w, h, 6) = (y, h - 1 - x)`.
                            // Increasing `src_x` across `dy` stays contiguous in the source row.
                            let src_x_low = crop_x + y0;
                            for dx in 0..x_len {
                                let raw_y = crop_y + (height - 1 - (x0 + dx));
                                // SAFETY: `raw_y < raw_height`, `raw_height * pitch` did not
                                // overflow, and `src_x_low + y_len <= crop_x + width <= raw_width`.
                                let src_slice = unsafe {
                                    let row_ptr = base_ptr.add(raw_y * pitch_u16);
                                    std::slice::from_raw_parts(row_ptr.add(src_x_low), y_len)
                                };
                                let dst_col = x0 + dx;
                                for (dy, &sample) in src_slice.iter().enumerate() {
                                    band[dy * out_width + dst_col] = sample;
                                }
                            }
                        }
                    }
                });
        }
        _ => {
            let raw_image_addr = raw_image as usize;
            pixels
                .par_chunks_mut(out_width)
                .enumerate()
                .for_each(|(y, destination)| {
                    let raw_y = crop_y + y;
                    // SAFETY: `raw_y < raw_height`, `raw_height * pitch` did not
                    // overflow, `pitch` is u16-aligned, and `crop_x + width <= raw_width`
                    // (checked above), so the row slice lies inside the buffer the
                    // caller guarantees, which is read-only across threads.
                    let source = unsafe {
                        let row_ptr = (raw_image_addr as *const u16).add(raw_y * pitch_u16);
                        std::slice::from_raw_parts(row_ptr.add(crop_x), width)
                    };
                    destination.copy_from_slice(source);
                });
        }
    }

    let cfa_period = cfa_kind.period() as usize;
    let (black_rows, black_cols) = black_pattern_dimensions(cblack).unwrap_or((1, 1));
    let source_period_x = crate::pipeline::lcm_usize(cfa_period, black_cols).max(1);
    let source_period_y = crate::pipeline::lcm_usize(cfa_period, black_rows).max(1);
    let (period_width, period_height) = if matches!(flip, 5 | 6) {
        (
            source_period_y.min(out_width),
            source_period_x.min(out_height),
        )
    } else {
        (
            source_period_x.min(out_width),
            source_period_y.min(out_height),
        )
    };
    let pattern_len = period_width
        .checked_mul(period_height)
        .ok_or_else(|| anyhow!("RAW metadata pattern dimensions overflow"))?;
    let mut colors = Vec::new();
    colors
        .try_reserve_exact(pattern_len)
        .context("reserve compact oriented CFA pattern")?;
    let mut black_map = Vec::new();
    black_map
        .try_reserve_exact(pattern_len)
        .context("reserve compact oriented black-level pattern")?;

    for y in 0..period_height {
        for x in 0..period_width {
            let (src_x, src_y) = oriented_source_pos(x, y, width, height, flip);
            let raw_x = crop_x + src_x;
            let raw_y = crop_y + src_y;
            if cfa_kind == CfaKind::Monochrome {
                // LibRaw's `COLOR` answers 6 without filters; the one plane
                // is LibRaw's channel 0 and CalibRaw's green.
                colors.push(crate::pipeline::raw_loader::MONOCHROME_COLOR_INDEX);
                black_map.push(effective_black_level(shared_black, cblack, 0, src_x, src_y));
                continue;
            }
            // SAFETY: `raw` is a live context with the file opened (caller contract).
            let libraw_color = ffi::libraw_COLOR(raw, raw_y as i32, raw_x as i32);
            if !(0..=3).contains(&libraw_color) {
                return Err(anyhow!(
                    "LibRaw returned invalid CFA channel {libraw_color} at {raw_x},{raw_y}"
                ));
            }
            if cdesc[libraw_color as usize] == 0 {
                return Err(anyhow!(
                    "LibRaw used undescribed CFA channel {libraw_color} at {raw_x},{raw_y}"
                ));
            }
            colors.push(cfa_map[libraw_color as usize]);
            black_map.push(effective_black_level(
                shared_black,
                cblack,
                libraw_color as usize,
                src_x,
                src_y,
            ));
        }
    }

    let colors = CompactPixelMap::repeating(
        out_width as u32,
        out_height as u32,
        period_width as u32,
        period_height as u32,
        colors,
    );
    let black_map = CompactPixelMap::repeating(
        out_width as u32,
        out_height as u32,
        period_width as u32,
        period_height as u32,
        black_map,
    );

    Ok((
        out_width as u32,
        out_height as u32,
        pixels,
        colors,
        black_map,
    ))
}

pub(super) fn oriented_source_pos(
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    flip: i32,
) -> (usize, usize) {
    match flip {
        3 => (width - 1 - x, height - 1 - y),
        5 => (width - 1 - y, x),
        6 => (y, height - 1 - x),
        _ => (x, y),
    }
}

/// The inverse of [`oriented_source_pos`]: the oriented position of
/// active-area position `(x, y)` of a `width`×`height` area.
pub(super) fn oriented_target_pos(
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    flip: i32,
) -> (usize, usize) {
    match flip {
        3 => (width - 1 - x, height - 1 - y),
        5 => (y, width - 1 - x),
        6 => (height - 1 - y, x),
        _ => (x, y),
    }
}

pub(super) fn cdesc4(iparams: &ffi::libraw_iparams_t) -> [u8; 4] {
    [
        c_char_as_u8(iparams.cdesc[0]),
        c_char_as_u8(iparams.cdesc[1]),
        c_char_as_u8(iparams.cdesc[2]),
        c_char_as_u8(iparams.cdesc[3]),
    ]
}

/// The CFA LibRaw's `filters` code describes; `colors` tells a sensor without
/// filters that records one colour ([`CfaKind::Monochrome`]) from a linear
/// RAW of three.
pub(super) fn cfa_kind_from_filters(filters: u32, colors: i32) -> Result<CfaKind> {
    match filters {
        9 => Ok(CfaKind::XTrans),
        value if value >= 1000 => Ok(CfaKind::Bayer),
        0 if colors == 1 => Ok(CfaKind::Monochrome),
        0 => Err(anyhow!(
            "full-colour/linear RAW input is not supported by the CFA GPU pipeline"
        )),
        1 => Err(anyhow!(
            "Leaf CatchLight 16x16 CFA is not supported by the current demosaic paths"
        )),
        value => Err(anyhow!(
            "unsupported LibRaw CFA filter code {value}; expected Bayer or Fuji X-Trans"
        )),
    }
}

pub(super) fn canonical_cfa_map(cdesc: [u8; 4]) -> Result<[u8; 4]> {
    let mut map = [3u8; 4];
    let mut red_count = 0u8;
    let mut green_count = 0u8;
    let mut blue_count = 0u8;

    for index in 0..4 {
        map[index] = match cdesc[index] as char {
            'R' | 'r' => {
                red_count = red_count.saturating_add(1);
                0
            }
            'B' | 'b' => {
                blue_count = blue_count.saturating_add(1);
                2
            }
            'G' | 'g' => {
                let canonical = if green_count == 0 { 1 } else { 3 };
                green_count = green_count.saturating_add(1);
                canonical
            }
            '\0' => 3,
            other => {
                return Err(anyhow!(
                    "unsupported non-RGB CFA descriptor {other:?} in {:?}",
                    cdesc.map(char::from)
                ));
            }
        };
    }

    if red_count != 1 || blue_count != 1 || !(1..=2).contains(&green_count) {
        return Err(anyhow!(
                "unsupported RGB CFA descriptor {:?}; expected one red, one blue, and one or two green planes",
                cdesc.map(char::from)
            ));
    }

    Ok(map)
}

pub(super) fn canonicalize_f32x4(values: [f32; 4], cfa_map: [u8; 4]) -> [f32; 4] {
    let mut out = [0.0; 4];
    for physical in 0..4 {
        out[cfa_map[physical] as usize] = values[physical];
    }
    out
}

pub(super) fn logical_rgb_channel(cdesc: [u8; 4], cfa_channel: usize) -> Option<usize> {
    match cdesc[cfa_channel.min(3)] as char {
        'R' | 'r' => Some(0),
        'G' | 'g' => Some(1),
        'B' | 'b' => Some(2),
        _ => None,
    }
}

pub(in crate::pipeline::raw_loader) fn white_balance(mut wb: [f32; 4], cdesc: [u8; 4]) -> [f32; 4] {
    let mut green_sum = 0.0;
    let mut green_count = 0.0;

    for index in 0..4 {
        let is_green = matches!(cdesc[index] as char, 'G' | 'g');
        if is_green && wb[index].is_finite() && wb[index] > 0.0 {
            green_sum += wb[index];
            green_count += 1.0;
        }
    }

    let green_reference = if green_count > 0.0 {
        green_sum / green_count
    } else if wb[1].is_finite() && wb[1] > 0.0 {
        wb[1]
    } else {
        1.0
    };

    for value in &mut wb {
        *value = if value.is_finite() && *value > 0.0 {
            *value / green_reference
        } else {
            1.0
        };
    }

    wb
}

pub(super) fn black_levels(black: u32, cblack: &[u32]) -> [f32; 4] {
    let mut out = [black as f32; 4];
    for (index, value) in out.iter_mut().enumerate() {
        *value += cblack.get(index).copied().unwrap_or(0) as f32;
    }
    out
}

pub(super) fn effective_black_level(
    black: u32,
    cblack: &[u32],
    channel: usize,
    active_x: usize,
    active_y: usize,
) -> f32 {
    let channel_offset = cblack.get(channel.min(3)).copied().unwrap_or(0);
    let pattern_offset = black_pattern_dimensions(cblack)
        .and_then(|(rows, cols)| {
            let pattern_index = (active_y % rows)
                .checked_mul(cols)?
                .checked_add(active_x % cols)?
                .checked_add(6)?;
            cblack.get(pattern_index).copied()
        })
        .unwrap_or(0);

    black
        .saturating_add(channel_offset)
        .saturating_add(pattern_offset) as f32
}

fn black_pattern_dimensions(cblack: &[u32]) -> Option<(usize, usize)> {
    let rows = usize::try_from(*cblack.get(4)?).ok()?;
    let cols = usize::try_from(*cblack.get(5)?).ok()?;
    if rows == 0 || cols == 0 {
        return None;
    }
    let values = rows.checked_mul(cols)?;
    let end = 6usize.checked_add(values)?;
    (end <= cblack.len()).then_some((rows, cols))
}

pub(super) fn white_levels(maximum: u32, linear_max: [u32; 4], black_levels: [f32; 4]) -> [f32; 4] {
    let shared_fallback = (maximum != 0)
        .then_some(maximum)
        .or_else(|| linear_max.iter().copied().find(|value| *value != 0))
        .unwrap_or(65535);

    let mut out = [shared_fallback as f32; 4];
    for index in 0..4 {
        let candidate = linear_max[index];
        let candidate_is_sane = candidate != 0
            && candidate as f32 > black_levels[index] + 1.0
            && (maximum == 0 || candidate <= maximum);
        if candidate_is_sane {
            out[index] = candidate as f32;
        }
    }
    out
}

/// Resolves white levels, validates sensor levels, and finds sensor saturation
/// above the white level in a single pass over `raw_pixels`.
///
/// Combines:
/// - Lowering nominal white levels when the sensor saturates as a pile-up in
///   the top quarter of the nominal range (e.g. 12-bit Olympus ORFs whose
///   container ceiling is 4095 while the sensor clips at 3972).
/// - Rejecting invalid metadata where white is not above black or more than
///   half of the mosaic lies above white (e.g. cameras newer than LibRaw's
///   tables).
/// - Finding saturation above `linear_max` up to `maximum`, so linear
///   highlight headroom is not treated as clipped.
pub(super) fn resolve_sensor_levels(
    nominal_white_levels: [f32; 4],
    black_levels: [f32; 4],
    maximum: u32,
    raw_pixels: &[u16],
) -> Result<([f32; 4], SensorSaturation)> {
    const MIN_RANGE_FRACTION: f32 = 0.75;

    let nominal_white = nominal_white_levels.iter().copied().fold(0.0f32, f32::max);
    let black = black_levels.iter().copied().fold(0.0f32, f32::max);
    anyhow::ensure!(
        nominal_white > black + 1.0,
        "LibRaw white level {nominal_white_levels:?} is not above black level {black_levels:?}"
    );
    if raw_pixels.is_empty() {
        return Ok((nominal_white_levels, SensorSaturation::AT_WHITE));
    }

    let nominal_top = (nominal_white as usize).min(usize::from(u16::MAX));
    let ceiling = usize::try_from(maximum)
        .unwrap_or(usize::MAX)
        .min(usize::from(u16::MAX));
    // Keep exact per-code counts up through `max(nominal_top, ceiling)`, plus
    // one overflow bin when that bound is below `u16::MAX`.
    let exact_max = nominal_top.max(ceiling);
    let hist_top = exact_max.saturating_add(1).min(usize::from(u16::MAX));
    let histogram = code_histogram(raw_pixels, hist_top);

    let total = raw_pixels.len() as u64;
    let min_bin = min_saturation_bin(total);

    // 1. Saturation-adjusted white levels (below nominal white).
    let range = nominal_white - black;
    let window = ((range / 1024.0) as usize).max(2);
    let at_or_above_nominal: u64 = histogram[nominal_top..]
        .iter()
        .map(|&count| u64::from(count))
        .sum();
    let white_levels = if at_or_above_nominal >= min_bin {
        nominal_white_levels
    } else if let Some(candidate) = (0..nominal_top)
        .rev()
        .find(|&code| u64::from(histogram[code]) >= min_bin)
    {
        if (candidate as f32) >= black + MIN_RANGE_FRACTION * range
            && is_saturation_pile_up(&histogram, candidate, window, total)
        {
            let saturation = candidate as f32;
            nominal_white_levels.map(|white| white.min(saturation))
        } else {
            nominal_white_levels
        }
    } else {
        nominal_white_levels
    };

    // 2. Validate resolved sensor levels against the mosaic.
    let white = white_levels.iter().copied().fold(0.0f32, f32::max);
    anyhow::ensure!(
        white > black + 1.0,
        "LibRaw white level {white_levels:?} is not above black level {black_levels:?}"
    );
    let first_above = (white.floor() as usize).saturating_add(1);
    let above_white: u64 = if first_above < histogram.len() {
        histogram[first_above..]
            .iter()
            .map(|&count| u64::from(count))
            .sum()
    } else {
        0
    };
    anyhow::ensure!(
        above_white <= (raw_pixels.len() / 2) as u64,
        "{above_white} of {} RAW samples lie above LibRaw's white level {white_levels:?} \
         (black {black_levels:?}); the camera is likely newer than LibRaw's metadata tables",
        raw_pixels.len()
    );

    // 3. Sensor saturation above the white level up to LibRaw's `maximum`.
    let first_code = white as usize + 1;
    let saturation = if ceiling < first_code {
        SensorSaturation::AT_WHITE
    } else {
        let sat_window = (((white - black) / 1024.0) as usize).max(2);
        let candidate = (first_code..=ceiling)
            .rev()
            .find(|&code| u64::from(histogram[code]) >= min_bin);
        match candidate {
            Some(candidate) if is_saturation_pile_up(&histogram, candidate, sat_window, total) => {
                let level = (0..4)
                    .map(|channel| {
                        let channel_black = black_levels[channel];
                        (candidate as f32 - channel_black)
                            / (white_levels[channel] - channel_black).max(1.0)
                    })
                    .fold(f32::INFINITY, f32::min);
                SensorSaturation::new(level)
            }
            _ => SensorSaturation::AT_WHITE,
        }
    };

    Ok((white_levels, saturation))
}

/// Width of the band below a saturation candidate, in multiples of the top window.
const PILE_UP_BELOW_WINDOWS: usize = 16;
/// Minimum per-code density ratio between the top window and the band below it.
const PILE_UP_RATIO: u64 = 8;

/// Sample counts per code of `raw_pixels`; values above `top_code` are counted in its bin.
/// `MAX_SENSOR_PIXELS` is well under `u32::MAX`, so per-code counts never overflow `u32`.
fn code_histogram(raw_pixels: &[u16], top_code: usize) -> Vec<u32> {
    let len = top_code + 1;
    raw_pixels
        .par_chunks(1 << 18)
        .fold(
            || vec![0u32; len],
            |mut bins, chunk| {
                if top_code >= usize::from(u16::MAX) {
                    for &value in chunk {
                        bins[usize::from(value)] += 1;
                    }
                } else {
                    for &value in chunk {
                        bins[usize::from(value).min(top_code)] += 1;
                    }
                }
                bins
            },
        )
        .reduce(
            || vec![0u32; len],
            |mut sum, part| {
                for (a, b) in sum.iter_mut().zip(part) {
                    *a += b;
                }
                sum
            },
        )
}

/// The count a code needs to be a saturation candidate rather than isolated hot pixels.
fn min_saturation_bin(total: u64) -> u64 {
    (total / 1_000_000).max(16)
}

/// Whether the `window` codes ending at `candidate` are a saturation pile-up: they hold far more
/// samples per code than the band directly below, which a natural highlight tail never does.
fn is_saturation_pile_up(histogram: &[u32], candidate: usize, window: usize, total: u64) -> bool {
    if candidate < window * (PILE_UP_BELOW_WINDOWS + 1) || candidate >= histogram.len() {
        return false;
    }
    let top_start = candidate + 1 - window;
    let top: u64 = histogram[top_start..=candidate]
        .iter()
        .map(|&count| u64::from(count))
        .sum();
    let below: u64 = histogram[top_start - window * PILE_UP_BELOW_WINDOWS..top_start]
        .iter()
        .map(|&count| u64::from(count))
        .sum();
    let below_per_window = below.div_ceil(PILE_UP_BELOW_WINDOWS as u64).max(1);
    let min_pile_up = (total / 100_000).max(64);
    top >= min_pile_up && top >= PILE_UP_RATIO * below_per_window
}
