//! Post-processing a selected mask: connectivity, hole filling, edge-aware refinement, resizing.

use super::*;
use rayon::prelude::*;

pub(super) fn keep_prompt_connected_component(
    probabilities: Vec<f32>,
    width: u32,
    height: u32,
    prompts: &[ObjectPrompt],
    source_width: u32,
    source_height: u32,
    crop: ObjectCropRect,
) -> Vec<f32> {
    let width_usize = width as usize;
    let height_usize = height as usize;
    let mut visited = vec![false; probabilities.len()];
    let mut keep = vec![false; probabilities.len()];
    let mut stack = Vec::new();

    for prompt in prompts.iter().filter(|prompt| prompt.kind.is_foreground()) {
        let sx = (prompt.point[0].clamp(0.0, 1.0) * source_width as f32 - crop.x as f32)
            / crop.width.max(1) as f32
            * width as f32;
        let sy = (prompt.point[1].clamp(0.0, 1.0) * source_height as f32 - crop.y as f32)
            / crop.height.max(1) as f32
            * height as f32;
        let mut x = sx.round().clamp(0.0, width.saturating_sub(1) as f32) as usize;
        let mut y = sy.round().clamp(0.0, height.saturating_sub(1) as f32) as usize;
        if probabilities[y * width_usize + x] < 0.5 {
            if let Some((nx, ny)) =
                nearest_foreground(&probabilities, width_usize, height_usize, x, y, 16)
            {
                x = nx;
                y = ny;
            } else {
                continue;
            }
        }
        let start = y * width_usize + x;
        if visited[start] {
            continue;
        }
        visited[start] = true;
        stack.push(start);
        while let Some(index) = stack.pop() {
            keep[index] = true;
            let px = index % width_usize;
            let py = index / width_usize;
            for (nx, ny) in neighbors4(px, py, width_usize, height_usize) {
                let next = ny * width_usize + nx;
                if !visited[next] && probabilities[next] >= 0.5 {
                    visited[next] = true;
                    stack.push(next);
                }
            }
        }
    }

    if !keep.iter().any(|value| *value) {
        let mut largest = Vec::new();
        visited.fill(false);
        for index in 0..probabilities.len() {
            if visited[index] || probabilities[index] < 0.5 {
                continue;
            }
            let mut component = Vec::new();
            visited[index] = true;
            stack.push(index);
            while let Some(current) = stack.pop() {
                component.push(current);
                let px = current % width_usize;
                let py = current / width_usize;
                for (nx, ny) in neighbors4(px, py, width_usize, height_usize) {
                    let next = ny * width_usize + nx;
                    if !visited[next] && probabilities[next] >= 0.5 {
                        visited[next] = true;
                        stack.push(next);
                    }
                }
            }
            if component.len() > largest.len() {
                largest = component;
            }
        }
        for index in largest {
            keep[index] = true;
        }
    }

    fill_enclosed_component_holes(&mut keep, width_usize, height_usize);
    // Keep solid 1.0 opacity deep inside the selected component (so low-logit
    // SAM Tiny interiors never turn patchy grey), smoothly ramp over 2 px to
    // the boundary, and taper within 2 px outside (at 256x256) so distant blobs
    // drop cleanly without a wide ghost halo or discontinuous jump.
    let background: Vec<bool> = keep.iter().map(|selected| !*selected).collect();
    let dist_inside =
        crate::models::mask_refine::l1_distance_field(&background, width_usize, height_usize);
    let dist_outside =
        crate::models::mask_refine::l1_distance_field(&keep, width_usize, height_usize);
    probabilities
        .into_iter()
        .enumerate()
        .map(|(index, probability)| {
            if keep[index] {
                match dist_inside[index] {
                    1 => probability,
                    2 => 0.5 * (probability + 1.0),
                    _ => 1.0,
                }
            } else {
                match dist_outside[index] {
                    1 => probability.min(0.49),
                    2 => probability.min(0.49) * 0.35,
                    _ => 0.0,
                }
            }
        })
        .collect()
}

fn fill_enclosed_component_holes(selected: &mut [bool], width: usize, height: usize) {
    use std::collections::VecDeque;

    if width == 0 || height == 0 || selected.len() != width.saturating_mul(height) {
        return;
    }
    let mut exterior = vec![false; selected.len()];
    let mut queue = VecDeque::new();
    let seed = |x: usize, y: usize, exterior: &mut [bool], queue: &mut VecDeque<usize>| {
        let index = y * width + x;
        if !selected[index] && !exterior[index] {
            exterior[index] = true;
            queue.push_back(index);
        }
    };
    for x in 0..width {
        seed(x, 0, &mut exterior, &mut queue);
        if height > 1 {
            seed(x, height - 1, &mut exterior, &mut queue);
        }
    }
    for y in 0..height {
        seed(0, y, &mut exterior, &mut queue);
        if width > 1 {
            seed(width - 1, y, &mut exterior, &mut queue);
        }
    }
    while let Some(index) = queue.pop_front() {
        let x = index % width;
        let y = index / width;
        for (nx, ny) in neighbors4(x, y, width, height) {
            let next = ny * width + nx;
            if !selected[next] && !exterior[next] {
                exterior[next] = true;
                queue.push_back(next);
            }
        }
    }
    let max_hole_area = (selected.len() / 512).clamp(32, 2048);
    let mut visited_holes = vec![false; selected.len()];
    for start in 0..selected.len() {
        if selected[start] || exterior[start] || visited_holes[start] {
            continue;
        }
        let mut component = Vec::new();
        visited_holes[start] = true;
        queue.push_back(start);
        while let Some(index) = queue.pop_front() {
            component.push(index);
            let x = index % width;
            let y = index / width;
            for (nx, ny) in neighbors4(x, y, width, height) {
                let next = ny * width + nx;
                if !selected[next] && !exterior[next] && !visited_holes[next] {
                    visited_holes[next] = true;
                    queue.push_back(next);
                }
            }
        }
        if component.len() <= max_hole_area {
            for index in component {
                selected[index] = true;
            }
        }
    }
}

fn nearest_foreground(
    probabilities: &[f32],
    width: usize,
    height: usize,
    x: usize,
    y: usize,
    radius: usize,
) -> Option<(usize, usize)> {
    let mut best = None;
    let mut best_distance = usize::MAX;
    let min_x = x.saturating_sub(radius);
    let max_x = (x + radius).min(width.saturating_sub(1));
    let min_y = y.saturating_sub(radius);
    let max_y = (y + radius).min(height.saturating_sub(1));
    for ny in min_y..=max_y {
        for nx in min_x..=max_x {
            if probabilities[ny * width + nx] >= 0.5 {
                let distance = nx.abs_diff(x).pow(2) + ny.abs_diff(y).pow(2);
                if distance < best_distance {
                    best_distance = distance;
                    best = Some((nx, ny));
                }
            }
        }
    }
    best
}

fn neighbors4(
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) -> impl Iterator<Item = (usize, usize)> {
    let mut values = [(usize::MAX, usize::MAX); 4];
    let mut count = 0;
    if x > 0 {
        values[count] = (x - 1, y);
        count += 1;
    }
    if x + 1 < width {
        values[count] = (x + 1, y);
        count += 1;
    }
    if y > 0 {
        values[count] = (x, y - 1);
        count += 1;
    }
    if y + 1 < height {
        values[count] = (x, y + 1);
        count += 1;
    }
    values.into_iter().take(count)
}

/// Upsamples SAM's 256×256 probabilities onto `crop_rgba` and aligns edges to
/// the photo's RGB silhouette using the streaming 3-channel RGB guided filter
/// (He, Sun & Tang, ECCV 2010 / TPAMI 2013, §3.5) at up to `MAX_REFINE_EDGE`
/// resolution so CPU time and memory stay bounded even on large crops.
pub(super) fn refine_object_crop_mask(
    sam_probs: &[f32],
    sam_width: u32,
    sam_height: u32,
    crop_rgba: &ImageBuffer<Rgba<u8>, Vec<u8>>,
    strength: f32,
) -> Result<Vec<u8>> {
    const MAX_REFINE_EDGE: u32 = 1024;
    let strength = strength.clamp(0.0, 1.0);
    let (crop_width, crop_height) = crop_rgba.dimensions();
    if strength <= 0.001 || crop_width == 0 || crop_height == 0 {
        return Ok(resize_probability_u8(
            sam_probs,
            sam_width,
            sam_height,
            crop_width,
            crop_height,
        ));
    }

    let long_edge = crop_width.max(crop_height);
    let owned_scaled;
    let work_rgba = if long_edge > MAX_REFINE_EDGE {
        let scale = MAX_REFINE_EDGE as f32 / long_edge as f32;
        let work_w = (crop_width as f32 * scale).round().max(1.0) as u32;
        let work_h = (crop_height as f32 * scale).round().max(1.0) as u32;
        owned_scaled = image::imageops::resize(crop_rgba, work_w, work_h, FilterType::Triangle);
        &owned_scaled
    } else {
        crop_rgba
    };
    let (work_w, work_h) = work_rgba.dimensions();
    let mut values = resize_f32(sam_probs, sam_width, sam_height, work_w, work_h);

    // Radius spans ~1.0–2.5 SAM output texels in working pixels so the local
    // linear colour model covers SAM's 256x256 boundary transition.
    let texel = work_w.max(work_h) as f32 / sam_width.max(sam_height).max(1) as f32;
    let radius = ((texel * (1.0 + 1.5 * strength)).round() as usize).clamp(2, 12);
    let rel_eps = 0.07 - 0.04 * strength;
    let floor_eps = 1e-4;
    crate::models::mask_refine::guided_filter_rgb_f32(
        work_rgba.as_raw(),
        &mut values,
        work_w,
        work_h,
        radius,
        rel_eps,
        floor_eps,
    )?;

    // Gently tighten residual upsampling haze without introducing harsh stair-steps.
    values.par_iter_mut().for_each(|v| {
        *v = ((*v - 0.06) / 0.88).clamp(0.0, 1.0);
    });

    if work_w == crop_width && work_h == crop_height {
        Ok(values
            .par_iter()
            .map(|&value| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
            .collect())
    } else {
        Ok(resize_probability_u8(
            &values,
            work_w,
            work_h,
            crop_width,
            crop_height,
        ))
    }
}

pub(super) fn resize_probability_u8(
    values: &[f32],
    width: u32,
    height: u32,
    target_width: u32,
    target_height: u32,
) -> Vec<u8> {
    resize_f32(values, width, height, target_width, target_height)
        .par_iter()
        .map(|&value| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
        .collect()
}

pub(super) fn resize_f32(
    values: &[f32],
    width: u32,
    height: u32,
    target_width: u32,
    target_height: u32,
) -> Vec<f32> {
    if width == 0 || height == 0 || target_width == 0 || target_height == 0 {
        return Vec::new();
    }
    let width_usize = width as usize;
    let height_usize = height as usize;
    let target_width_usize = target_width as usize;
    let mut output = vec![0.0; target_width_usize * target_height as usize];
    output
        .par_chunks_mut(target_width_usize)
        .enumerate()
        .for_each(|(y, row)| {
            let source_y = ((y as f32 + 0.5) * height as f32 / target_height as f32 - 0.5)
                .clamp(0.0, height.saturating_sub(1) as f32);
            let y0 = source_y.floor() as usize;
            let y1 = (y0 + 1).min(height_usize - 1);
            let fy = source_y - y0 as f32;
            let row0 = &values[y0 * width_usize..(y0 + 1) * width_usize];
            let row1 = &values[y1 * width_usize..(y1 + 1) * width_usize];
            for (x, out) in row.iter_mut().enumerate() {
                let source_x = ((x as f32 + 0.5) * width as f32 / target_width as f32 - 0.5)
                    .clamp(0.0, width.saturating_sub(1) as f32);
                let x0 = source_x.floor() as usize;
                let x1 = (x0 + 1).min(width_usize - 1);
                let fx = source_x - x0 as f32;
                let top = row0[x0] + (row0[x1] - row0[x0]) * fx;
                let bottom = row1[x0] + (row1[x1] - row1[x0]) * fx;
                *out = top + (bottom - top) * fy;
            }
        });
    output
}
