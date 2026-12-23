//! Radial, linear and path shape rasterization and outlines.

use super::*;

pub(super) fn rasterize_radial(
    space: MaskRasterSpace,
    center: [f32; 2],
    radius: [f32; 2],
    rotation: f32,
    feather: f32,
) -> Vec<f32> {
    let [width, height] = space.raster;
    let [image_width, image_height] = space.image.size;
    let row_stride = width as usize;
    let mut out = raster_buffers::coverage_buffer(row_stride * height as usize, 0.0);
    let cos_r = rotation.cos();
    let sin_r = rotation.sin();
    let rx = (radius[0].abs() * image_width.max(1) as f32).max(1.0);
    let ry = (radius[1].abs() * image_height.max(1) as f32).max(1.0);
    let inner = (1.0 - feather.clamp(0.0, 1.0) * 0.98).clamp(0.0, 0.995);

    // At `distance >= 1`, outside the ellipse, the coverage is exactly 0, which
    // `out` holds already; only pixels inside the ellipse's bounding box, with
    // a percent to spare, are evaluated. Its half extents, in image pixels:
    let half_width = (rx * cos_r).hypot(ry * sin_r) * 1.01;
    let half_height = (rx * sin_r).hypot(ry * cos_r) * 1.01;
    let image_size = [image_width.max(1) as f32, image_height.max(1) as f32];
    let bounds = space.pixels_within_uv(
        [
            center[0] - half_width / image_size[0],
            center[0] + half_width / image_size[0],
        ],
        [
            center[1] - half_height / image_size[1],
            center[1] + half_height / image_size[1],
        ],
    );
    let (columns, rows) = bounds.unwrap_or((0..width as usize, 0..height as usize));

    out[rows.start * row_stride..rows.end * row_stride]
        .par_chunks_mut(row_stride)
        .enumerate()
        .for_each(|(row_in_bounds, row)| {
            let y = rows.start + row_in_bounds;
            for (x, value) in row
                .iter_mut()
                .enumerate()
                .skip(columns.start)
                .take(columns.len())
            {
                let [u, v] = space.shape_uv(x, y);
                let dy = (v - center[1]) * image_height.max(1) as f32;
                let dx = (u - center[0]) * image_width.max(1) as f32;
                let local_x = cos_r * dx + sin_r * dy;
                let local_y = -sin_r * dx + cos_r * dy;
                let distance = ((local_x / rx).powi(2) + (local_y / ry).powi(2)).sqrt();
                *value = 1.0 - smoothstep(inner, 1.0, distance);
            }
        });
    out
}

/// Flatten a closed freeform path into normalized source-coordinate line
/// segments. Straight points (zero-length handles) remain polygon corners;
/// non-zero handles form cubic Bézier segments.
pub fn path_outline_points(points: &[PathPoint], segments_per_curve: usize) -> Vec<[f32; 2]> {
    if points.len() < 2 {
        return points.iter().map(|point| point.position).collect();
    }
    let steps = segments_per_curve.max(1);
    let mut out = Vec::with_capacity(points.len() * steps + 1);
    for index in 0..points.len() {
        let current = points[index];
        let next = points[(index + 1) % points.len()];
        if index == 0 {
            out.push(current.position);
        }
        let p0 = current.position;
        let p1 = current.outgoing();
        let p2 = next.incoming();
        let p3 = next.position;
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let omt = 1.0 - t;
            let omt2 = omt * omt;
            let t2 = t * t;
            out.push([
                omt2 * omt * p0[0]
                    + 3.0 * omt2 * t * p1[0]
                    + 3.0 * omt * t2 * p2[0]
                    + t2 * t * p3[0],
                omt2 * omt * p0[1]
                    + 3.0 * omt2 * t * p1[1]
                    + 3.0 * omt * t2 * p2[1]
                    + t2 * t * p3[1],
            ]);
        }
    }
    out
}

/// Coverage of the closed path through `points`, which are in full-image
/// coordinates whichever part of the photo `space` covers.
pub(super) fn rasterize_path(
    space: MaskRasterSpace,
    points: &[PathPoint],
    grow: f32,
    feather: f32,
) -> Vec<f32> {
    let [width, height] = space.raster;
    if width == 0 || height == 0 || points.len() < 3 {
        return vec![0.0; width as usize * height as usize];
    }
    // A small fixed subdivision is enough for the mask atlas while keeping
    // scanline rasterization bounded even for large paths.
    let outline = path_outline_points(points, 12);
    if outline.len() < 4 {
        return vec![0.0; width as usize * height as usize];
    }
    let raster_outline = outline
        .iter()
        .map(|&point| {
            let mut point = point;
            if let Some(crop) = space.image.crop() {
                crop.point(&mut point);
            }
            [point[0] * width as f32, point[1] * height as f32]
        })
        .collect::<Vec<_>>();
    let mut out = raster_buffers::coverage_buffer(width as usize * height as usize, 0.0);
    fill_outline(&raster_outline, width as usize, &mut out);

    if grow.abs() > 1e-5 || feather > 1e-5 {
        let short_edge = width.min(height) as f32 * space.image.crop_scale();
        let depth = (space.image.crop().is_some() && feather > 0.0)
            // A raster's distances count from pixel centres, half a pixel further.
            .then(|| path_depth(&outline, space.image.full) * short_edge + 0.5);
        shape_path_coverage(&mut out, width, height, short_edge, [grow, feather], depth);
    }
    out
}

/// Sets the pixels of `out`, rows of `width`, whose centres lie inside the
/// closed `outline` (in pixels) to 1.
fn fill_outline(outline: &[[f32; 2]], width: usize, out: &mut [f32]) {
    out.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
        let py = y as f32 + 0.5;
        let mut intersections = Vec::with_capacity(outline.len() / 2 + 2);
        for pair in outline.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if (a[1] <= py && b[1] > py) || (b[1] <= py && a[1] > py) {
                let t = (py - a[1]) / (b[1] - a[1]);
                intersections.push(a[0] + (b[0] - a[0]) * t);
            }
        }
        intersections.sort_unstable_by(|a, b| a.total_cmp(b));
        for pair in intersections.chunks_exact(2) {
            let left = pair[0].min(pair[1]);
            let right = pair[0].max(pair[1]);
            let start = (left - 0.5).ceil().max(0.0) as usize;
            let end = (right - 0.5).floor().min((width - 1) as f32) as isize;
            if end >= start as isize {
                row[start..=end as usize].fill(1.0);
            }
        }
    });
}

/// Longest edge of the raster [`path_depth`] measures a shape on.
const PATH_DEPTH_EDGE: f32 = 1024.0;

/// How deep the shape inside `outline` (closed, in full-image coordinates) is:
/// the largest distance from a point of the photo inside it to the nearest one
/// outside, as a share of the shorter edge of an image of `full` pixels. A part
/// of the photo cannot measure it, since the deepest point or the nearest edge
/// may lie elsewhere. It depends on nothing but the shape and the photo, so all
/// parts agree.
fn path_depth(outline: &[[f32; 2]], full: [u32; 2]) -> f32 {
    let full = full.map(|edge| edge.max(1) as f32);
    let mut low = [f32::INFINITY; 2];
    let mut high = [f32::NEG_INFINITY; 2];
    for point in outline {
        for axis in 0..2 {
            low[axis] = low[axis].min((point[axis] * full[axis]).clamp(0.0, full[axis]));
            high[axis] = high[axis].max((point[axis] * full[axis]).clamp(0.0, full[axis]));
        }
    }
    let longest = (high[0] - low[0]).max(high[1] - low[1]);
    if !longest.is_finite() || longest <= 0.0 {
        return 0.0;
    }
    // Two pixels of the surroundings show where the shape ends, except at the
    // photo's own edge, which is no edge of the shape.
    let scale = ((PATH_DEPTH_EDGE - 4.0) / longest).min(1.0);
    let origin: [f32; 2] = std::array::from_fn(|axis| (low[axis] - 2.0 / scale).max(0.0));
    let [width, height] = std::array::from_fn(|axis| {
        let end = (high[axis] + 2.0 / scale).min(full[axis]);
        ((end - origin[axis]) * scale).round().max(1.0) as usize
    });
    let raster_outline = outline
        .iter()
        .map(|point| std::array::from_fn(|axis| (point[axis] * full[axis] - origin[axis]) * scale))
        .collect::<Vec<[f32; 2]>>();
    let mut inside = raster_buffers::coverage_buffer(width * height, 0.0);
    fill_outline(&raster_outline, width, &mut inside);
    let binary = inside.iter().map(|value| *value as u8).collect::<Vec<_>>();
    raster_buffers::recycle(inside);
    if binary.iter().all(|inside| *inside == 1) {
        // The whole photo is inside, so nothing limits the feather.
        return f32::INFINITY;
    }
    let depth = raster_cache::prepared_contour(binary, width, height)
        .map_or(0.0, |contour| contour.deepest_inside);
    (depth - 0.5).max(0.0) / scale / full[0].min(full[1])
}

pub(super) fn rasterize_linear(
    space: MaskRasterSpace,
    start: [f32; 2],
    end: [f32; 2],
    feather: f32,
) -> Vec<f32> {
    let [width, height] = space.raster;
    let [image_width, image_height] = space.image.size;
    let row_stride = width as usize;
    let mut out = raster_buffers::coverage_buffer(row_stride * height as usize, 0.0);
    let sx = start[0] * image_width.max(1) as f32;
    let sy = start[1] * image_height.max(1) as f32;
    let dx = (end[0] - start[0]) * image_width.max(1) as f32;
    let dy = (end[1] - start[1]) * image_height.max(1) as f32;
    let length_sq = (dx * dx + dy * dy).max(1.0);
    let width_factor = feather.clamp(0.02, 1.0);
    let edge0 = 0.5 - 0.5 * width_factor;
    let edge1 = 0.5 + 0.5 * width_factor;

    out.par_chunks_mut(row_stride)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, value) in row.iter_mut().enumerate() {
                let [u, v] = space.shape_uv(x, y);
                let px = u * image_width.max(1) as f32;
                let py = v * image_height.max(1) as f32;
                let t = ((px - sx) * dx + (py - sy) * dy) / length_sq;
                *value = 1.0 - smoothstep(edge0, edge1, t);
            }
        });
    out
}

pub(super) fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    if edge1 <= edge0 {
        return if value < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn ellipse_outline_points(
    center: [f32; 2],
    radius: [f32; 2],
    rotation: f32,
    segments: usize,
) -> Vec<[f32; 2]> {
    let cos_r = rotation.cos();
    let sin_r = rotation.sin();
    (0..=segments.max(12))
        .map(|index| {
            let angle = TAU * index as f32 / segments.max(12) as f32;
            let x = radius[0] * angle.cos();
            let y = radius[1] * angle.sin();
            [
                center[0] + cos_r * x - sin_r * y,
                center[1] + sin_r * x + cos_r * y,
            ]
        })
        .collect()
}
