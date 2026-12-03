//! Auto source for Clone and Heal: the areas near a stroke whose
//! surroundings look most like the stroke's own.
//!
//! A source must continue the ring of pixels just outside the brush, in its
//! colours and in its edges, and hold nothing inside that its own ring does
//! not, such as another blemish. The search renders the neighbourhood once,
//! reduced so that the stroke spans at most `FINE_STROKE_EDGE` pixels, tries
//! every offset at a coarser scale, then the best few again at the render's
//! scale. Pixels are compared as Heal blends them: working Rec.2020 encoded
//! with the sRGB curve, so a difference weighs alike in shadows and
//! highlights.
//!
//! Offsets are whole render pixels, so a source found in a reduced render
//! lies within half a render pixel of its best native position.

use super::*;
use rayon::prelude::*;

/// Most sources found for one stroke.
const MAX_FOUND_SOURCES: usize = 8;
/// Coarse candidates refined at the render's scale.
const REFINED_CANDIDATES: usize = MAX_FOUND_SOURCES * 2;
/// How far from the stroke a source may lie, in stroke extents (the longer
/// edge of its bounds), and at least, in native pixels.
const REACH_PER_EXTENT: f32 = 2.5;
const MIN_REACH: f32 = 48.0;
/// Width of the compared ring outside the brush, relative to the largest
/// brush radius, and at least, in native pixels.
const RING_PER_RADIUS: f32 = 0.5;
const MIN_RING: f32 = 3.0;
/// Longest edge of the neighbourhood render, and the most render pixels the
/// stroke spans. Either reduces the render; neither enlarges it.
const RENDER_EDGE: f32 = 768.0;
const FINE_STROKE_EDGE: f32 = 128.0;
/// The coarse pass reduces the render further, until the stroke spans at
/// most `COARSE_STROKE_EDGE` pixels and the neighbourhood `COARSE_EDGE`.
const COARSE_STROKE_EDGE: usize = 32;
const COARSE_EDGE: usize = 192;
/// A source at the full reach costs this much more than one beside the
/// stroke, so that of two similar matches the nearer wins: its light, focus
/// and perspective are closer to the stroke's.
const DISTANCE_PENALTY: f32 = 0.5;
/// Weight of the ring's luminance gradients against its colours. Gradients
/// follow edges, which a colour difference barely registers in soft or flat
/// light, such as a faint line that must continue through the stroke. An
/// edge blurred over about three pixels differs about `3 * 3^2` times more
/// in its three colours than in its gradient, so this weighs a misplaced
/// edge about as much in each.
const GRADIENT_WEIGHT: f32 = 27.0;
/// Most one ring pixel adds to a source's cost: a difference of 0.1 in each
/// colour channel. What the stroke removes often reaches into its ring, as
/// the rest of a wire or a hair does; a source without it pays only for
/// those few pixels, while one that differs all around still costs the
/// most.
const RING_PIXEL_LIMIT: f32 = 3.0 * 0.1 * 0.1;
/// Added to every cost so that among perfect matches, as in a flat sky, the
/// nearest wins: one 8-bit code value, squared.
const COST_FLOOR: f32 = 1.0 / (255.0 * 255.0);
/// Found sources lie at least this share of the stroke's extent apart, so
/// that each one looks different.
const SEPARATION_PER_EXTENT: f32 = 0.5;

/// Sources for `request.retouch.destination`, in native pixels and best
/// first; empty when no area near the stroke can be one.
pub(super) fn find_sources(request: &RetouchRequest) -> Result<Vec<[f32; 2]>> {
    let raw = &request.raw;
    let brush = &request.brush;
    let stroke = retouch_stroke_bounds(raw.width, raw.height, brush)?;
    let largest_radius = brush
        .points
        .iter()
        .filter(|point| point.radius.is_finite())
        .map(|point| point.radius.max(0.5))
        .fold(0.5f32, f32::max);
    let ring_width = (largest_radius * RING_PER_RADIUS).max(MIN_RING);
    let extent = stroke.width.max(stroke.height) as f32;
    let reach = (extent * REACH_PER_EXTENT).max(MIN_REACH);
    let margin = reach + ring_width;
    let region = clipped_native_rect(
        raw.width,
        raw.height,
        stroke.x as f32 - margin,
        stroke.y as f32 - margin,
        stroke.right() as f32 + margin,
        stroke.bottom() as f32 + margin,
    )
    .context("Retouch stroke lies outside the image")?;
    let region_edge = region.width.max(region.height) as f32;
    let reduction = (region_edge / RENDER_EDGE)
        .max(extent / FINE_STROKE_EDGE)
        .max(1.0);

    let fine = Level::render(request, region, reduction).context("render retouch source search")?;
    ensure_not_cancelled(&request.cancellation)?;
    let search = Search {
        tool: request.retouch.tool,
        reach,
        separation: extent * SEPARATION_PER_EXTENT,
        cancellation: &request.cancellation,
    };
    let Some(fine_stroke) = Footprint::of(brush, ring_width, &fine) else {
        return Ok(Vec::new());
    };
    let [left, top, right, bottom] = fine_stroke.painted_bounds;
    let fine_stroke_edge = (right - left).max(bottom - top) as usize;
    let factor = fine_stroke_edge
        .div_ceil(COARSE_STROKE_EDGE)
        .max(fine.width.max(fine.height).div_ceil(COARSE_EDGE))
        .max(1);

    let found = if factor == 1 {
        let candidates = search.everywhere(&fine, &fine_stroke);
        search.select(candidates, &fine, MAX_FOUND_SOURCES)
    } else {
        let coarse = fine.reduced(factor);
        let Some(coarse_stroke) = Footprint::of(brush, ring_width, &coarse) else {
            return Ok(Vec::new());
        };
        let candidates = search.everywhere(&coarse, &coarse_stroke);
        let coarse_best = search.select(candidates, &coarse, REFINED_CANDIDATES);
        let factor = factor as i32;
        let refined = coarse_best
            .iter()
            .filter_map(|candidate| {
                let [x, y] = candidate.offset.map(|value| value * factor);
                search.best_within(
                    &fine,
                    &fine_stroke,
                    [x - factor, x + factor],
                    [y - factor, y + factor],
                )
            })
            .collect();
        search.select(refined, &fine, MAX_FOUND_SOURCES)
    };
    ensure_not_cancelled(&request.cancellation)?;

    let destination = request.retouch.destination;
    Ok(found
        .into_iter()
        .map(|candidate| {
            let [x, y] = fine.native_offset(candidate.offset);
            [destination[0] + x, destination[1] + y]
        })
        .collect())
}

/// A render of the stroke's neighbourhood at one scale.
struct Level {
    width: usize,
    height: usize,
    /// Working Rec.2020 encoded with the sRGB curve, row-major.
    pixels: Vec<[f32; 3]>,
    /// Horizontal and vertical gradients of the pixels' mean, smoothed.
    gradients: Vec<[f32; 2]>,
    /// Native position of the top-left corner.
    origin: [f32; 2],
    /// Native pixels per level pixel, horizontally and vertically.
    scale: [f32; 2],
}

impl Level {
    /// `region` with the request's existing edits, at its native size or
    /// reduced `reduction` times.
    fn render(request: &RetouchRequest, region: NativeRect, reduction: f32) -> Result<Self> {
        let job = retouch_crop_job(request, region, request.existing.clone());
        let (width, height, scene) = if reduction <= 1.0 {
            let scene = render_remove_scene_crop(job, GpuWait::Limited)?;
            (region.width, region.height, scene)
        } else {
            let edge = (region.width.max(region.height) as f32 / reduction).ceil() as u32;
            let crop = render_remove_scene_crop_resized(job, edge.max(1))?;
            (crop.width, crop.height, crop.pixels)
        };
        let (width, height) = (width as usize, height as usize);
        anyhow::ensure!(
            width > 0 && height > 0 && scene.len() == width * height * 3,
            "Retouch source search has an invalid RGB length"
        );
        let pixels = scene
            .chunks_exact(3)
            .map(|pixel| {
                pipeline_scene_to_working_rec2020(&request.raw, [pixel[0], pixel[1], pixel[2]]).map(
                    |value| {
                        let encoded = srgb_encode_signed(value);
                        if encoded.is_finite() {
                            encoded
                        } else {
                            0.0
                        }
                    },
                )
            })
            .collect();
        Ok(Self::new(
            width,
            height,
            pixels,
            [region.x as f32, region.y as f32],
            [
                region.width as f32 / width as f32,
                region.height as f32 / height as f32,
            ],
        ))
    }

    fn new(
        width: usize,
        height: usize,
        pixels: Vec<[f32; 3]>,
        origin: [f32; 2],
        scale: [f32; 2],
    ) -> Self {
        let gradients = luminance_gradients(width, height, &pixels);
        Self {
            width,
            height,
            pixels,
            gradients,
            origin,
            scale,
        }
    }

    /// This level reduced `factor` times by averaging blocks; a partial
    /// block at the right or bottom edge is dropped.
    fn reduced(&self, factor: usize) -> Self {
        let width = (self.width / factor).max(1);
        let height = (self.height / factor).max(1);
        let pixels = (0..width * height)
            .map(|index| {
                let (x, y) = (index % width, index / width);
                let mut sum = [0.0f32; 3];
                let mut count = 0.0f32;
                for source_y in y * factor..((y + 1) * factor).min(self.height) {
                    for source_x in x * factor..((x + 1) * factor).min(self.width) {
                        let pixel = self.pixels[source_y * self.width + source_x];
                        for channel in 0..3 {
                            sum[channel] += pixel[channel];
                        }
                        count += 1.0;
                    }
                }
                sum.map(|value| value / count.max(1.0))
            })
            .collect();
        Self::new(
            width,
            height,
            pixels,
            self.origin,
            self.scale.map(|scale| scale * factor as f32),
        )
    }

    /// Native centre of pixel `(x, y)`.
    fn native(&self, x: usize, y: usize) -> [f32; 2] {
        [
            self.origin[0] + (x as f32 + 0.5) * self.scale[0],
            self.origin[1] + (y as f32 + 0.5) * self.scale[1],
        ]
    }

    /// The level pixels whose centres may lie within the native rectangle
    /// `[left, right) x [top, bottom)`, as `[left, top, right, bottom)`.
    fn span(&self, left: f32, top: f32, right: f32, bottom: f32) -> [usize; 4] {
        let column = |native: f32, round: fn(f32) -> f32| {
            round((native - self.origin[0]) / self.scale[0]).clamp(0.0, self.width as f32) as usize
        };
        let row = |native: f32, round: fn(f32) -> f32| {
            round((native - self.origin[1]) / self.scale[1]).clamp(0.0, self.height as f32) as usize
        };
        [
            column(left, f32::floor),
            row(top, f32::floor),
            column(right, f32::ceil),
            row(bottom, f32::ceil),
        ]
    }

    fn native_offset(&self, offset: [i32; 2]) -> [f32; 2] {
        [
            offset[0] as f32 * self.scale[0],
            offset[1] as f32 * self.scale[1],
        ]
    }

    fn at(&self, position: [i32; 2]) -> [f32; 3] {
        self.pixels[position[1] as usize * self.width + position[0] as usize]
    }

    fn gradient_at(&self, position: [i32; 2]) -> [f32; 2] {
        self.gradients[position[1] as usize * self.width + position[0] as usize]
    }
}

/// Central differences of the channel mean after a 5-tap binomial blur,
/// which keeps sensor noise from dominating them. Edges repeat the border.
fn luminance_gradients(width: usize, height: usize, pixels: &[[f32; 3]]) -> Vec<[f32; 2]> {
    const TAPS: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];
    let clamped = |value: usize, offset: isize, limit: usize| {
        value.saturating_add_signed(offset).min(limit - 1)
    };
    let luminance: Vec<f32> = pixels
        .iter()
        .map(|pixel| (pixel[0] + pixel[1] + pixel[2]) / 3.0)
        .collect();
    let mut rows = vec![0.0f32; luminance.len()];
    for y in 0..height {
        for x in 0..width {
            rows[y * width + x] = TAPS
                .iter()
                .enumerate()
                .map(|(tap, weight)| {
                    weight * luminance[y * width + clamped(x, tap as isize - 2, width)]
                })
                .sum();
        }
    }
    let mut blurred = vec![0.0f32; luminance.len()];
    for y in 0..height {
        for x in 0..width {
            blurred[y * width + x] = TAPS
                .iter()
                .enumerate()
                .map(|(tap, weight)| {
                    weight * rows[clamped(y, tap as isize - 2, height) * width + x]
                })
                .sum();
        }
    }
    (0..width * height)
        .map(|index| {
            let (x, y) = (index % width, index / width);
            let at = |x: usize, y: usize| blurred[y * width + x];
            [
                (at(clamped(x, 1, width), y) - at(clamped(x, -1, width), y)) * 0.5,
                (at(x, clamped(y, 1, height)) - at(x, clamped(y, -1, height))) * 0.5,
            ]
        })
        .collect()
}

/// The stroke at one level.
struct Footprint {
    /// Pixels the brush paints: their centres lie inside a dab.
    painted: Vec<[i32; 2]>,
    /// Pixels within the ring width outside them, which a source continues.
    ring: Vec<[i32; 2]>,
    /// `painted` as a mask of the whole level, which sources stay off.
    painted_mask: Vec<bool>,
    /// `[left, top, right, bottom)` of the painted pixels, and of those and
    /// the ring together.
    painted_bounds: [i32; 4],
    bounds: [i32; 4],
}

impl Footprint {
    /// `None` when the brush paints no pixel centre of `level`, or leaves no
    /// ring inside it.
    fn of(brush: &RemoveBrushStroke, ring_width: f32, level: &Level) -> Option<Self> {
        // Native distance from each pixel centre to the nearest dab's edge,
        // negative inside a dab.
        let mut edge_distance = vec![f32::INFINITY; level.width * level.height];
        for point in &brush.points {
            if !point.x.is_finite() || !point.y.is_finite() || !point.radius.is_finite() {
                continue;
            }
            let radius = point.radius.max(0.5);
            let reach = radius + ring_width;
            let [left, top, right, bottom] = level.span(
                point.x - reach,
                point.y - reach,
                point.x + reach,
                point.y + reach,
            );
            for y in top..bottom {
                for x in left..right {
                    let [native_x, native_y] = level.native(x, y);
                    let distance = (native_x - point.x).hypot(native_y - point.y) - radius;
                    let slot = &mut edge_distance[y * level.width + x];
                    *slot = slot.min(distance);
                }
            }
        }

        let mut painted = Vec::new();
        let mut ring = Vec::new();
        let mut painted_mask = vec![false; edge_distance.len()];
        for (index, distance) in edge_distance.iter().enumerate() {
            let position = [(index % level.width) as i32, (index / level.width) as i32];
            if *distance < 0.0 {
                painted.push(position);
                painted_mask[index] = true;
            } else if *distance < ring_width {
                ring.push(position);
            }
        }
        if painted.is_empty() || ring.is_empty() {
            return None;
        }
        let painted_bounds = bounds_of(&painted);
        let ring_bounds = bounds_of(&ring);
        let bounds = [
            painted_bounds[0].min(ring_bounds[0]),
            painted_bounds[1].min(ring_bounds[1]),
            painted_bounds[2].max(ring_bounds[2]),
            painted_bounds[3].max(ring_bounds[3]),
        ];
        Some(Self {
            painted,
            ring,
            painted_mask,
            painted_bounds,
            bounds,
        })
    }

    /// Whether the stroke moved by `offset` covers a painted pixel.
    fn moved_overlaps_painted(&self, offset: [i32; 2], width: usize) -> bool {
        let [dx, dy] = offset;
        let [left, top, right, bottom] = self.painted_bounds;
        let boxes_meet = self.bounds[0] + dx < right
            && self.bounds[2] + dx > left
            && self.bounds[1] + dy < bottom
            && self.bounds[3] + dy > top;
        boxes_meet
            && self
                .painted
                .iter()
                .chain(&self.ring)
                .any(|&[x, y]| self.painted_mask[(y + dy) as usize * width + (x + dx) as usize])
    }
}

fn bounds_of(positions: &[[i32; 2]]) -> [i32; 4] {
    positions.iter().fold(
        [i32::MAX, i32::MAX, i32::MIN, i32::MIN],
        |[left, top, right, bottom], &[x, y]| {
            [left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)]
        },
    )
}

fn squared_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3)
        .map(|channel| (a[channel] - b[channel]).powi(2))
        .sum()
}

/// A source as an offset from the stroke, in level pixels.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    offset: [i32; 2],
    cost: f32,
}

struct Search<'a> {
    tool: RetouchTool,
    /// Native pixels.
    reach: f32,
    separation: f32,
    cancellation: &'a AtomicBool,
}

impl Search<'_> {
    /// Every offset that keeps the stroke and its ring inside `level`.
    fn everywhere(&self, level: &Level, stroke: &Footprint) -> Vec<Candidate> {
        let [left, top, right, bottom] = stroke.bounds;
        self.within(
            level,
            stroke,
            [-left, level.width as i32 - right],
            [-top, level.height as i32 - bottom],
        )
    }

    fn best_within(
        &self,
        level: &Level,
        stroke: &Footprint,
        x: [i32; 2],
        y: [i32; 2],
    ) -> Option<Candidate> {
        self.within(level, stroke, x, y).into_iter().min_by(ranking)
    }

    /// Candidates for the offsets in the inclusive ranges `x` and `y` that
    /// are valid sources; none once the job is cancelled.
    fn within(
        &self,
        level: &Level,
        stroke: &Footprint,
        x: [i32; 2],
        y: [i32; 2],
    ) -> Vec<Candidate> {
        (y[0]..=y[1])
            .into_par_iter()
            .flat_map_iter(|dy| {
                let cancelled = self.cancellation.load(Ordering::Acquire);
                (x[0]..=x[1]).filter_map(move |dx| {
                    let offset = [dx, dy];
                    (!cancelled)
                        .then(|| self.cost(level, stroke, offset))
                        .flatten()
                        .map(|cost| Candidate { offset, cost })
                })
            })
            .collect()
    }

    /// What copying the stroke from `offset` costs, or `None` when that
    /// source would leave the level or cover the stroke itself.
    fn cost(&self, level: &Level, stroke: &Footprint, offset: [i32; 2]) -> Option<f32> {
        let [dx, dy] = offset;
        let [left, top, right, bottom] = stroke.bounds;
        if left + dx < 0
            || top + dy < 0
            || right + dx > level.width as i32
            || bottom + dy > level.height as i32
            || stroke.moved_overlaps_painted(offset, level.width)
        {
            return None;
        }
        let moved = |[x, y]: [i32; 2]| [x + dx, y + dy];

        let mut difference = [0.0f32; 3];
        let mut source_sum = [0.0f32; 3];
        let mut source_squared = 0.0f32;
        for &position in &stroke.ring {
            let target = level.at(position);
            let source = level.at(moved(position));
            for channel in 0..3 {
                difference[channel] += target[channel] - source[channel];
                source_sum[channel] += source[channel];
                source_squared += source[channel] * source[channel];
            }
        }
        let count = stroke.ring.len() as f32;

        // How well the source's surroundings continue the stroke's, in
        // colour and in edges. Heal matches the source's colour and light to
        // the stroke's edge, so a constant colour difference costs it
        // nothing.
        let matched = match self.tool {
            RetouchTool::Clone => [0.0; 3],
            RetouchTool::Heal => difference.map(|value| value / count),
        };
        let ring_cost = stroke
            .ring
            .iter()
            .map(|&position| {
                let target = level.at(position);
                let source = level.at(moved(position));
                let colour: f32 = (0..3)
                    .map(|channel| (target[channel] - source[channel] - matched[channel]).powi(2))
                    .sum();
                let target_gradient = level.gradient_at(position);
                let source_gradient = level.gradient_at(moved(position));
                let gradient = (target_gradient[0] - source_gradient[0]).powi(2)
                    + (target_gradient[1] - source_gradient[1]).powi(2);
                (colour + GRADIENT_WEIGHT * gradient).min(RING_PIXEL_LIMIT)
            })
            .sum::<f32>()
            / count;

        // What the source holds beyond the variation of its own
        // surroundings: another blemish, a highlight. Structure that runs
        // through it, such as an edge, shows in its ring too.
        let source_mean = source_sum.map(|value| value / count);
        let source_spread =
            (source_squared / count - squared_distance(source_mean, [0.0; 3])).max(0.0);
        let inside = stroke
            .painted
            .iter()
            .map(|&position| squared_distance(level.at(moved(position)), source_mean))
            .sum::<f32>()
            / stroke.painted.len() as f32;
        let inside_cost = (inside - source_spread).max(0.0);

        let [native_x, native_y] = level.native_offset(offset);
        let distance = native_x.hypot(native_y);
        Some(
            (ring_cost + inside_cost + COST_FLOOR)
                * (1.0 + DISTANCE_PENALTY * distance / self.reach),
        )
    }

    /// The best `limit` candidates that lie `separation` apart, best first.
    fn select(
        &self,
        mut candidates: Vec<Candidate>,
        level: &Level,
        limit: usize,
    ) -> Vec<Candidate> {
        candidates.sort_by(ranking);
        let mut selected: Vec<Candidate> = Vec::with_capacity(limit);
        for candidate in candidates {
            if selected.len() == limit {
                break;
            }
            let apart = selected.iter().all(|kept| {
                let [x, y] = level.native_offset([
                    candidate.offset[0] - kept.offset[0],
                    candidate.offset[1] - kept.offset[1],
                ]);
                x.hypot(y) >= self.separation
            });
            if apart {
                selected.push(candidate);
            }
        }
        selected
    }
}

/// Cheaper first; ties go to the nearer offset, then to the first in
/// reading order, so a search always ranks alike.
fn ranking(a: &Candidate, b: &Candidate) -> std::cmp::Ordering {
    let length = |candidate: &Candidate| {
        let [x, y] = candidate.offset;
        x * x + y * y
    };
    a.cost
        .total_cmp(&b.cost)
        .then_with(|| length(a).cmp(&length(b)))
        .then_with(|| a.offset[1].cmp(&b.offset[1]))
        .then_with(|| a.offset[0].cmp(&b.offset[0]))
}
