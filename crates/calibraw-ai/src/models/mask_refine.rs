use anyhow::Result;
use calibraw_core::pipeline::masks::guided_filter_rgb_rgba;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MaskCrop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

pub(super) fn mask_crop_above(
    mask: &[u8],
    width: u32,
    height: u32,
    threshold: u8,
    expand: f32,
) -> Option<MaskCrop> {
    if width == 0 || height == 0 || mask.len() != width as usize * height as usize {
        return None;
    }
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0;
    let mut max_y = 0;
    let mut found = false;
    for (index, &alpha) in mask.iter().enumerate() {
        if alpha < threshold {
            continue;
        }
        let x = index as u32 % width;
        let y = index as u32 / width;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
        found = true;
    }
    found.then(|| {
        expand_crop(
            MaskCrop {
                x: min_x,
                y: min_y,
                width: max_x - min_x + 1,
                height: max_y - min_y + 1,
            },
            width,
            height,
            expand,
        )
    })
}

pub(super) fn expand_crop(crop: MaskCrop, width: u32, height: u32, expand: f32) -> MaskCrop {
    let padding = (crop.width.max(crop.height) as f32 * expand.max(0.0)).round() as u32;
    let x0 = crop.x.saturating_sub(padding);
    let y0 = crop.y.saturating_sub(padding);
    let x1 = crop
        .x
        .saturating_add(crop.width)
        .saturating_add(padding)
        .min(width);
    let y1 = crop
        .y
        .saturating_add(crop.height)
        .saturating_add(padding)
        .min(height);
    MaskCrop {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

/// Blends `refined` (`crop.width` × `crop.height`) into `base` (`full_width` ×
/// `full_height`), feathering only along interior crop boundaries. Crop edges
/// that touch the photo border keep weight 1.0 so subjects reaching the frame
/// edge are not faded back to the coarse pass.
pub(super) fn merge_crop_pass(
    base: &mut [u8],
    full_width: u32,
    full_height: u32,
    crop: MaskCrop,
    refined: &[u8],
    feather: u32,
) {
    if crop.width == 0
        || crop.height == 0
        || refined.len() != crop.width as usize * crop.height as usize
    {
        return;
    }
    let touch_left = crop.x == 0;
    let touch_top = crop.y == 0;
    let touch_right = crop.x.saturating_add(crop.width) >= full_width;
    let touch_bottom = crop.y.saturating_add(crop.height) >= full_height;
    let cw = crop.width as usize;
    let ch = crop.height as usize;
    let fw = full_width as usize;
    for y in 0..ch {
        for x in 0..cw {
            let weight = crop_interior_weight(
                x,
                y,
                cw,
                ch,
                touch_left,
                touch_top,
                touch_right,
                touch_bottom,
                feather,
            );
            let source = y * cw + x;
            let target = (crop.y as usize + y) * fw + crop.x as usize + x;
            base[target] = (base[target] as f32 * (1.0 - weight) + refined[source] as f32 * weight)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
}

/// Blends `refined` into `base` only within `band_radius` pixels of `base`'s
/// silhouette contour AND within `band_radius` of `refined`'s own foreground,
/// provided the two masks agree (`IoU >= min_agreement`).
///
/// Mirrors `people::foreground::refine`: a crop pass that loses surrounding
/// scene context (e.g. a cropped perch or background) cannot amputate a limb
/// the full-frame pass found or invent disconnected foreground far from it,
/// while boundary pixels where both passes agree get full crop-pass detail.
#[allow(clippy::too_many_arguments)]
pub(super) fn merge_crop_boundary_band(
    base: &mut [u8],
    full_width: u32,
    full_height: u32,
    crop: MaskCrop,
    refined: &[u8],
    band_radius: u16,
    feather: u32,
    min_agreement: f32,
) {
    let cw = crop.width as usize;
    let ch = crop.height as usize;
    let fw = full_width as usize;
    let pixels = cw.saturating_mul(ch);
    if pixels == 0 || refined.len() != pixels || band_radius == 0 {
        return;
    }

    let mut intersection = 0u64;
    let mut union = 0u64;
    let mut base_fg = vec![false; pixels];
    let mut refined_fg = vec![false; pixels];
    for y in 0..ch {
        let base_row = (crop.y as usize + y) * fw + crop.x as usize;
        let crop_row = y * cw;
        for x in 0..cw {
            let b = base[base_row + x] >= 128;
            let r = refined[crop_row + x] >= 128;
            base_fg[crop_row + x] = b;
            refined_fg[crop_row + x] = r;
            intersection += u64::from(b && r);
            union += u64::from(b || r);
        }
    }
    if union == 0 || (intersection as f32 / union as f32) < min_agreement {
        return;
    }

    let mut base_contour = vec![false; pixels];
    for y in 0..ch {
        let row = y * cw;
        for x in 0..cw {
            let idx = row + x;
            let fg = base_fg[idx];
            if (x > 0 && base_fg[idx - 1] != fg)
                || (x + 1 < cw && base_fg[idx + 1] != fg)
                || (y > 0 && base_fg[idx - cw] != fg)
                || (y + 1 < ch && base_fg[idx + cw] != fg)
            {
                base_contour[idx] = true;
            }
        }
    }

    let dist_contour = l1_distance_field(&base_contour, cw, ch);
    let dist_refined = l1_distance_field(&refined_fg, cw, ch);

    let touch_left = crop.x == 0;
    let touch_top = crop.y == 0;
    let touch_right = crop.x.saturating_add(crop.width) >= full_width;
    let touch_bottom = crop.y.saturating_add(crop.height) >= full_height;
    let inner_band = (band_radius as f32 * 0.75).max(1.0);
    let outer_band = band_radius as f32;
    let ramp = (outer_band - inner_band).max(1.0);

    for y in 0..ch {
        let base_row = (crop.y as usize + y) * fw + crop.x as usize;
        let crop_row = y * cw;
        for x in 0..cw {
            let idx = crop_row + x;
            let d = dist_contour[idx].max(dist_refined[idx]);
            if d > band_radius {
                continue;
            }
            let band_weight = if (d as f32) <= inner_band {
                1.0
            } else {
                ((outer_band - d as f32) / ramp).clamp(0.0, 1.0)
            };
            let edge_weight = crop_interior_weight(
                x,
                y,
                cw,
                ch,
                touch_left,
                touch_top,
                touch_right,
                touch_bottom,
                feather,
            );
            let weight = band_weight * edge_weight;
            let target = base_row + x;
            base[target] = (base[target] as f32 * (1.0 - weight) + refined[idx] as f32 * weight)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn crop_interior_weight(
    x: usize,
    y: usize,
    cw: usize,
    ch: usize,
    touch_left: bool,
    touch_top: bool,
    touch_right: bool,
    touch_bottom: bool,
    feather: u32,
) -> f32 {
    if feather == 0 {
        return 1.0;
    }
    let mut edge = u32::MAX;
    if !touch_left {
        edge = edge.min(x as u32);
    }
    if !touch_top {
        edge = edge.min(y as u32);
    }
    if !touch_right {
        edge = edge.min((cw - 1 - x) as u32);
    }
    if !touch_bottom {
        edge = edge.min((ch - 1 - y) as u32);
    }
    if edge == u32::MAX {
        1.0
    } else {
        ((edge + 1) as f32 / feather as f32).min(1.0)
    }
}

/// Exact separable Manhattan (L1) distance transform from `seeds` in
/// `O(width * height)` using parallel horizontal sweeps and contiguous
/// vertical sweeps.
pub(super) fn l1_distance_field(seeds: &[bool], width: usize, height: usize) -> Vec<u16> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let mut dist: Vec<u16> = seeds
        .par_iter()
        .map(|&s| if s { 0 } else { u16::MAX })
        .collect();
    dist.par_chunks_mut(width).for_each(|row| {
        for x in 1..width {
            let left = row[x - 1].saturating_add(1);
            if left < row[x] {
                row[x] = left;
            }
        }
        for x in (0..width - 1).rev() {
            let right = row[x + 1].saturating_add(1);
            if right < row[x] {
                row[x] = right;
            }
        }
    });
    for y in 1..height {
        let (prev_rows, cur_rows) = dist.split_at_mut(y * width);
        let prev = &prev_rows[(y - 1) * width..];
        let cur = &mut cur_rows[..width];
        for (dst, &above) in cur.iter_mut().zip(prev) {
            *dst = (*dst).min(above.saturating_add(1));
        }
    }
    for y in (0..height - 1).rev() {
        let (cur_rows, next_rows) = dist.split_at_mut((y + 1) * width);
        let cur = &mut cur_rows[y * width..];
        let next = &next_rows[..width];
        for (dst, &below) in cur.iter_mut().zip(next) {
            *dst = (*dst).min(below.saturating_add(1));
        }
    }
    dist
}

/// Three-channel RGB guided filtering of `values` (`width` × `height`, `[0, 1]`)
/// against 8-bit sRGB `rgba` (He, Sun & Tang, "Guided Image Filtering", ECCV
/// 2010 / TPAMI 2013, §3.5), delegating to `calibraw-core`'s streaming row-band
/// implementation with contrast-scaled regularization
/// `eps = (rel_eps * mean_level)^2 + floor_eps`.
pub(super) fn guided_filter_rgb_f32(
    rgba: &[u8],
    values: &mut [f32],
    width: u32,
    height: u32,
    radius: usize,
    rel_eps: f32,
    floor_eps: f32,
) -> Result<()> {
    let pixels = width as usize * height as usize;
    anyhow::ensure!(
        rgba.len() == pixels * 4 && values.len() == pixels,
        "guided-filter image dimensions mismatch"
    );
    guided_filter_rgb_rgba(
        rgba,
        values,
        width as usize,
        height as usize,
        radius,
        rel_eps,
        floor_eps,
    );
    Ok(())
}

/// Three-channel RGB guided filtering of an 8-bit mask (`guided_filter_rgb_f32`).
pub(super) fn guided_filter_rgb_u8(
    rgba: &[u8],
    alpha: &mut [u8],
    width: u32,
    height: u32,
    radius: usize,
    rel_eps: f32,
    floor_eps: f32,
) -> Result<()> {
    let mut values = alpha
        .par_iter()
        .map(|&value| value as f32 * (1.0 / 255.0))
        .collect::<Vec<_>>();
    guided_filter_rgb_f32(rgba, &mut values, width, height, radius, rel_eps, floor_eps)?;
    alpha
        .par_iter_mut()
        .zip(values.par_iter())
        .for_each(|(alpha, &value)| {
            *alpha = (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        });
    Ok(())
}
