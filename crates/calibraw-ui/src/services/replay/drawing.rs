//! A mask appearing the way it is made in the app: a linear gradient is pulled
//! from its start to its end, a radial one from its centre outwards, brush
//! strokes run along their paths, and what the app finds by itself, such as an
//! AI selection, fades in. All components of a mask move at once, each in the
//! colour of what it does to the mask.

use super::frames::smoothstep;
use super::highlight::MaskProjector;
use crate::pipeline::{path_outline_points, BrushDab, MaskCombineMode, MaskGeometry, MaskStack};
use rayon::prelude::*;
use std::borrow::Cow;
use std::f32::consts::TAU;
use std::ops::Range;

/// Points a drawn ellipse or brush ring has.
const OUTLINE_SEGMENTS: usize = 96;
/// Points each curve of a drawn path has.
const PATH_SEGMENTS: usize = 16;
/// Steps from the middle of a line across the photo to either end.
const ACROSS_STEPS: i32 = 32;
/// The smallest ring around a brush, in canvas pixels per pixel of its width.
/// A ring the size of a finer brush would not be seen on a phone.
const SMALLEST_RING: f32 = 0.032;
/// Strokes of one brush that show a ring, at most.
const MOST_RINGS: usize = 6;
/// The share of its full length a pulled shape starts at.
const SMALLEST_PULL: f32 = 0.02;
/// The share of the time after which a component that fades in shows fully.
const FADE_SHARE: f32 = 0.6;

/// Where a mask's components show on the canvas.
pub(super) struct MaskOverlay {
    /// For each canvas pixel how much of it the mask adds, how much a
    /// subtraction takes away and how much an intersection applies to, 255 in
    /// all at most.
    pub(super) areas: Vec<[u8; 3]>,
    pub(super) guides: Guides,
}

/// The lines and points the app shows over a selected shape, in canvas pixels.
#[derive(Default)]
pub(super) struct Guides {
    /// Whether to add faint lines and points, which pile up in a mask of
    /// several components.
    detailed: bool,
    lines: Vec<GuideLine>,
    /// The points a shape is pulled by.
    points: Vec<[f32; 2]>,
}

struct GuideLine {
    points: Vec<[f32; 2]>,
    /// Whether it marks the edge of a feather or an axis, not the shape.
    faint: bool,
}

/// One mask, ready to be drawn over the photo.
pub(super) struct DrawnMask<'a> {
    projector: &'a MaskProjector<'a>,
    components: Vec<DrawnComponent>,
    invert: bool,
}

struct DrawnComponent {
    combine: MaskCombineMode,
    opacity: f32,
    /// A mask of this component alone, which adds it at full opacity.
    alone: MaskStack,
    /// Its coverage on the canvas, if it fades in as a whole.
    fading: Option<Vec<u8>>,
}

impl<'a> DrawnMask<'a> {
    /// Mask `index` of `masks`; `None` where the canvas shows nothing of it,
    /// as when the frame cuts it off or its components leave nothing.
    pub(super) fn new(
        projector: &'a MaskProjector<'a>,
        masks: &MaskStack,
        index: usize,
    ) -> Option<Self> {
        let mut mask = masks.masks[index].clone();
        mask.opacity = 1.0;
        mask.components
            .retain(|component| component.enabled && component.geometry.is_initialized());
        let alone = |mask| MaskStack {
            masks: vec![mask],
            subject_refinement: masks.subject_refinement.clone(),
            scene_depth: masks.scene_depth.clone(),
            ..MaskStack::default()
        };
        if !is_shown(&projector.coverage(&alone(mask.clone()), 0)) {
            return None;
        }
        let invert = std::mem::take(&mut mask.invert);
        let components = std::mem::take(&mut mask.components)
            .into_iter()
            .map(|mut component| {
                let combine = std::mem::replace(&mut component.combine, MaskCombineMode::Add);
                let opacity = std::mem::replace(&mut component.opacity, 1.0).clamp(0.0, 1.0);
                let is_pulled = is_pulled(&component.geometry);
                let mut only = mask.clone();
                only.components.push(component);
                let alone = alone(only);
                DrawnComponent {
                    combine,
                    opacity,
                    fading: (!is_pulled).then(|| projector.coverage(&alone, 0)),
                    alone,
                }
            })
            .collect();
        Some(Self {
            projector,
            components,
            invert,
        })
    }

    /// The mask once the share `progress` of it is drawn; all of it at 1.
    pub(super) fn at(&self, progress: f32) -> MaskOverlay {
        let mut guides = Guides {
            // Like the app, which shows these for the selected component only.
            detailed: self.components.len() == 1,
            ..Guides::default()
        };
        let steps: Vec<_> = self
            .components
            .iter()
            .map(|component| {
                let geometry = &component.alone.masks[0].components[0].geometry;
                guides.add(self.projector, geometry, progress);
                let (coverage, shown) = match &component.fading {
                    Some(whole) => (
                        Cow::Borrowed(whole.as_slice()),
                        smoothstep(progress / FADE_SHARE),
                    ),
                    None => (Cow::Owned(self.pulled_coverage(component, progress)), 1.0),
                };
                (component.combine, component.opacity * shown, coverage)
            })
            .collect();

        let [width, height] = self.projector.canvas().map(|edge| edge as usize);
        let [columns, rows] = self.projector.visible();
        let mut areas = vec![[0u8; 3]; width * height];
        areas
            .par_chunks_mut(width)
            .enumerate()
            .skip(rows.start as usize)
            .take(rows.len())
            .for_each(|(y, row)| {
                for x in columns.start as usize..columns.end as usize {
                    let mut share = PixelShare::default();
                    for (combine, opacity, coverage) in &steps {
                        let covered = f32::from(coverage[y * width + x]) / 255.0;
                        share.combine(*combine, covered, *opacity);
                    }
                    row[x] = share.areas(self.invert);
                }
            });
        MaskOverlay { areas, guides }
    }

    fn pulled_coverage(&self, component: &DrawnComponent, progress: f32) -> Vec<u8> {
        if progress >= 1.0 {
            return self.projector.coverage(&component.alone, 0);
        }
        let mut partly = component.alone.clone();
        let geometry = &mut partly.masks[0].components[0].geometry;
        *geometry = pulled(geometry, progress, self.projector.source_size());
        self.projector.coverage(&partly, 0)
    }
}

/// Whether enough of `coverage` is visible to be worth showing.
fn is_shown(coverage: &[u8]) -> bool {
    /// Coverage too faint to see under the tint.
    const FAINT: u8 = 12;
    /// A speck of fewer pixels is not noticed.
    const FEWEST_PIXELS: usize = 24;
    coverage
        .iter()
        .filter(|&&covered| covered > FAINT)
        .nth(FEWEST_PIXELS)
        .is_some()
}

/// What the components so far make of one pixel, in shares of it.
#[derive(Clone, Copy, Default)]
struct PixelShare {
    /// In the mask: as added, and as an intersection kept it.
    added: f32,
    kept: f32,
    /// Out of the mask again, through a subtraction or an intersection.
    removed: f32,
    dropped: f32,
}

impl PixelShare {
    /// Applies the next component, which covers the share `covered`. The mask
    /// itself, `added + kept`, comes out as the core combines it: the larger
    /// share for an addition, else the product, moved towards by `opacity`.
    fn combine(&mut self, combine: MaskCombineMode, covered: f32, opacity: f32) {
        let mask = self.added + self.kept;
        match combine {
            MaskCombineMode::Add => {
                let gained = (covered - mask).max(0.0) * opacity;
                self.added += gained;
                // What is added back no longer shows as taken away.
                let back = gained.min(self.removed);
                self.removed -= back;
                self.dropped = (self.dropped - (gained - back)).max(0.0);
            }
            MaskCombineMode::Subtract => {
                let taken = covered * opacity;
                self.removed += mask * taken;
                self.added *= 1.0 - taken;
                self.kept *= 1.0 - taken;
            }
            MaskCombineMode::Intersect => {
                let outside = (1.0 - covered) * opacity;
                self.dropped += mask * outside;
                self.kept = self.kept * (1.0 - outside) + self.added * covered * opacity;
                self.added *= 1.0 - opacity;
            }
        }
    }

    /// As [`MaskOverlay::areas`]. What an intersection leaves out keeps the
    /// colour it was added in, so that both shapes can be seen.
    fn areas(self, invert: bool) -> [u8; 3] {
        let areas = if invert {
            [1.0 - self.added - self.kept, 0.0, 0.0]
        } else {
            [self.added + self.dropped, self.removed, self.kept]
        };
        areas.map(|share| (share * 255.0) as u8)
    }
}

/// Whether the app makes this shape with a drag that can be repeated.
fn is_pulled(geometry: &MaskGeometry) -> bool {
    matches!(
        geometry,
        MaskGeometry::Brush { .. } | MaskGeometry::Radial { .. } | MaskGeometry::Linear { .. }
    )
}

/// `geometry` as it is with the share `progress` of the drag done.
/// `source_size` is the photo's, which its coordinates are shares of.
fn pulled(geometry: &MaskGeometry, progress: f32, source_size: [f32; 2]) -> MaskGeometry {
    let mut geometry = geometry.clone();
    if progress >= 1.0 {
        return geometry;
    }
    let share = smoothstep(progress).max(SMALLEST_PULL);
    match &mut geometry {
        MaskGeometry::Brush {
            stroke_starts,
            dabs,
            ..
        } => {
            // Every stroke is painted at once. Their order and the grouping of
            // their dabs stay, which matter where strokes overlap or erase.
            let mut drawn = Vec::with_capacity(dabs.len());
            let mut drawn_starts = Vec::with_capacity(stroke_starts.len());
            for stroke in strokes(stroke_starts, dabs.len()) {
                if stroke_starts.contains(&stroke.start) {
                    drawn_starts.push(drawn.len());
                }
                let stroke = &dabs[stroke];
                let (count, tip) = painted(stroke, share, source_size);
                drawn.extend_from_slice(&stroke[..count]);
                drawn.push(tip);
            }
            *dabs = drawn;
            *stroke_starts = drawn_starts;
        }
        MaskGeometry::Radial { radius, .. } => *radius = radius.map(|edge| edge * share),
        MaskGeometry::Linear { start, end, .. } => {
            *end = [0, 1].map(|axis| start[axis] + (end[axis] - start[axis]) * share);
        }
        _ => {}
    }
    geometry
}

/// The dabs of each stroke of a brush with `count` dabs.
fn strokes(stroke_starts: &[usize], count: usize) -> Vec<Range<usize>> {
    let mut bounds: Vec<usize> = stroke_starts
        .iter()
        .copied()
        .filter(|&start| start < count)
        .chain([0, count])
        .collect();
    bounds.sort_unstable();
    bounds.dedup();
    bounds.windows(2).map(|ends| ends[0]..ends[1]).collect()
}

fn distance(from: [f32; 2], to: [f32; 2]) -> f32 {
    (to[0] - from[0]).hypot(to[1] - from[1])
}

/// The length in pixels of a stroke's path.
fn stroke_length(stroke: &[BrushDab], [width, height]: [f32; 2]) -> f32 {
    let pixels = |dab: &BrushDab| [dab.center[0] * width, dab.center[1] * height];
    stroke
        .windows(2)
        .map(|dabs| distance(pixels(&dabs[0]), pixels(&dabs[1])))
        .sum()
}

/// How many dabs of a stroke, which has at least one, lie on the first `share`
/// of its path, and a dab where that ends, usually between two of them.
fn painted(stroke: &[BrushDab], share: f32, source_size: [f32; 2]) -> (usize, BrushDab) {
    let mut left = stroke_length(stroke, source_size) * share;
    for (index, dabs) in stroke.windows(2).enumerate() {
        let step = stroke_length(dabs, source_size);
        if left < step {
            let mix = |from: f32, to: f32| from + (to - from) * left / step;
            let tip = BrushDab {
                center: [0, 1].map(|axis| mix(dabs[0].center[axis], dabs[1].center[axis])),
                size: mix(dabs[0].size, dabs[1].size),
                ..dabs[0]
            };
            return (index + 1, tip);
        }
        left -= step;
    }
    (stroke.len(), stroke[stroke.len() - 1])
}

impl Guides {
    /// Adds what the app draws over `geometry` while it is made, with the share
    /// `progress` of it done: the ellipses of a radial shape, the axis and the
    /// lines a linear one starts, halves and ends at, a path's outline, and
    /// rings the size of the brush, though never too small to see, where its
    /// strokes have got to.
    fn add(&mut self, projector: &MaskProjector<'_>, geometry: &MaskGeometry, progress: f32) {
        let source_size = projector.source_size();
        let pixels = |uv: [f32; 2]| [uv[0] * source_size[0], uv[1] * source_size[1]];
        let on_shape = |point| projector.shape_point(point);
        let on_photo = |point| projector.stroke_point(point);
        match &pulled(geometry, progress, source_size) {
            MaskGeometry::Brush { .. } => {
                for (centre, radius) in rings(projector, geometry, progress) {
                    let ring = ellipse_outline(centre, [radius; 2], 0.0);
                    self.line(ring, on_photo, false);
                }
            }
            MaskGeometry::Radial {
                center,
                radius,
                rotation,
                feather,
                ..
            } => {
                let centre = pixels(*center);
                // Where the feather begins, as `rasterize_radial` has it.
                let inner = 1.0 - feather.clamp(0.0, 1.0) * 0.98;
                for (scale, faint) in [(1.0, false), (inner, true)] {
                    let radius = pixels(*radius).map(|edge| edge * scale);
                    let ellipse = ellipse_outline(centre, radius, *rotation);
                    self.line(ellipse, on_shape, faint);
                }
                self.point(on_shape(centre));
            }
            MaskGeometry::Linear {
                start,
                end,
                feather,
                ..
            } => {
                let ends = [pixels(*start), pixels(*end)];
                let axis = [ends[1][0] - ends[0][0], ends[1][1] - ends[0][1]];
                // Long enough to cross the photo from any point of it.
                let reach = 2.0 * source_size[0].hypot(source_size[1])
                    / axis[0].hypot(axis[1]).max(f32::EPSILON);
                let across = [-axis[1] * reach, axis[0] * reach];
                // The gradient's soft part, as `rasterize_linear` has it.
                let half_width = feather.clamp(0.02, 1.0) * 0.5;
                for (share, faint) in [
                    (0.5 - half_width, true),
                    (0.5, false),
                    (0.5 + half_width, true),
                ] {
                    let middle = [0, 1].map(|side| ends[0][side] + axis[side] * share);
                    // In steps, as one end may lie beyond the horizon of a
                    // perspective correction.
                    let line = (-ACROSS_STEPS..=ACROSS_STEPS)
                        .map(|step| step as f32 / ACROSS_STEPS as f32)
                        .map(|way| [0, 1].map(|side| middle[side] + across[side] * way))
                        .filter(|&point| on_shape(point).is_some())
                        .collect();
                    self.line(line, on_shape, faint);
                }
                self.line(ends.to_vec(), on_shape, true);
                for end in ends {
                    self.point(on_shape(end));
                }
            }
            MaskGeometry::Path { points, .. } => {
                let outline = path_outline_points(points, PATH_SEGMENTS)
                    .into_iter()
                    .map(pixels)
                    .collect();
                self.line(first_part(outline, smoothstep(progress)), on_photo, false);
            }
            _ => {}
        }
    }

    fn point(&mut self, place: Option<[f32; 2]>) {
        if self.detailed {
            self.points.extend(place);
        }
    }

    /// Adds the line through `points`, in pixels of the photo, unless part of
    /// it has no place on the canvas.
    fn line(
        &mut self,
        points: Vec<[f32; 2]>,
        place: impl Fn([f32; 2]) -> Option<[f32; 2]>,
        faint: bool,
    ) {
        if faint && !self.detailed {
            return;
        }
        if let Some(points) = points.into_iter().map(place).collect() {
            self.lines.push(GuideLine { points, faint });
        }
    }
}

/// The centre and radius, in pixels of the photo, of a ring for each of the
/// longest strokes of a brush. Strokes that end next to a longer one get none,
/// so that rings do not pile up; which those are does not change on the way.
fn rings(
    projector: &MaskProjector<'_>,
    geometry: &MaskGeometry,
    progress: f32,
) -> Vec<([f32; 2], f32)> {
    let MaskGeometry::Brush {
        stroke_starts,
        dabs,
        ..
    } = geometry
    else {
        return Vec::new();
    };
    let source_size = projector.source_size();
    let smallest = projector.canvas()[0] as f32 * SMALLEST_RING * projector.source_scale();
    // A dab's size is its radius, as a share of the photo's shorter edge.
    let ring = |dab: &BrushDab| {
        let radius = dab.size * source_size[0].min(source_size[1]);
        let centre = [
            dab.center[0] * source_size[0],
            dab.center[1] * source_size[1],
        ];
        (centre, radius.max(smallest))
    };
    let mut strokes: Vec<&[BrushDab]> = strokes(stroke_starts, dabs.len())
        .into_iter()
        .map(|stroke| &dabs[stroke])
        .collect();
    strokes.sort_by(|a, b| stroke_length(b, source_size).total_cmp(&stroke_length(a, source_size)));
    let mut chosen: Vec<(&[BrushDab], [f32; 2], f32)> = Vec::new();
    for stroke in strokes {
        let (end, radius) = ring(&stroke[stroke.len() - 1]);
        let apart = |&(_, other, other_radius): &(&[BrushDab], [f32; 2], f32)| {
            distance(end, other) > radius + other_radius
        };
        if chosen.len() < MOST_RINGS && chosen.iter().all(apart) {
            chosen.push((stroke, end, radius));
        }
    }
    chosen
        .into_iter()
        .map(|(stroke, ..)| ring(&painted(stroke, smoothstep(progress), source_size).1))
        .collect()
}

/// The closed outline of an ellipse turned by `rotation` radians.
fn ellipse_outline(centre: [f32; 2], radius: [f32; 2], rotation: f32) -> Vec<[f32; 2]> {
    let (sin, cos) = rotation.sin_cos();
    (0..=OUTLINE_SEGMENTS)
        .map(|index| {
            let angle = TAU * index as f32 / OUTLINE_SEGMENTS as f32;
            let [x, y] = [radius[0] * angle.cos(), radius[1] * angle.sin()];
            [centre[0] + cos * x - sin * y, centre[1] + sin * x + cos * y]
        })
        .collect()
}

/// The first `share` of the length of the line through `points`.
fn first_part(mut points: Vec<[f32; 2]>, share: f32) -> Vec<[f32; 2]> {
    let length: f32 = points
        .windows(2)
        .map(|ends| distance(ends[0], ends[1]))
        .sum();
    let mut left = length * share;
    for index in 1..points.len() {
        let (from, to) = (points[index - 1], points[index]);
        let step = distance(from, to);
        if left < step {
            points[index] = [0, 1].map(|axis| from[axis] + (to[axis] - from[axis]) * left / step);
            points.truncate(index + 1);
            break;
        }
        left -= step;
    }
    points
}

/// Opacity of a faint line, and its width beside another one's, as in the app.
const FAINT_OPACITY: f32 = 0.65;
const FAINT_WIDTH: f32 = 0.6;
/// Half the width of a line and the radius of a point, in pixels of a frame
/// 1080 pixels wide.
const HALF_LINE: f32 = 1.5;
const POINT_RADIUS: f32 = 8.0;
/// Width and opacity of the dark edge around both.
const EDGE_WIDTH: f32 = 1.5;
const EDGE_OPACITY: f32 = 0.3;

/// Draws `guides` into `frame`, rows of `width` RGB pixels, inside the columns
/// and rows of `area`, in white with a dark edge that keeps them visible on a
/// bright photo.
pub(super) fn draw_guides(
    frame: &mut [u8],
    width: u32,
    area: &[Range<u32>; 2],
    guides: &Guides,
    opacity: f32,
) {
    if guides.lines.is_empty() && guides.points.is_empty() {
        return;
    }
    let scale = width as f32 / 1080.0;
    let mut ink = Ink {
        opacity: vec![0.0; frame.len() / 3],
        width,
        area,
    };
    for (edge, strength, level) in [(EDGE_WIDTH, EDGE_OPACITY, 0.0), (0.0, 1.0, 255.0)] {
        for line in &guides.lines {
            let (breadth, visible) = if line.faint {
                (FAINT_WIDTH, FAINT_OPACITY)
            } else {
                (1.0, 1.0)
            };
            let half = (HALF_LINE * breadth + edge) * scale;
            for ends in line.points.windows(2) {
                ink.segment([ends[0], ends[1]], half, strength * visible);
            }
        }
        for &point in &guides.points {
            ink.segment([point; 2], (POINT_RADIUS + edge) * scale, strength);
        }
        ink.print(frame, level, opacity);
    }
}

/// How strongly a drawing in one grey covers each pixel of a frame. Where
/// strokes overlap the stronger one counts, so that neither the joints of an
/// outline nor crossing lines stand out.
struct Ink<'a> {
    opacity: Vec<f32>,
    width: u32,
    /// The columns and rows it may cover.
    area: &'a [Range<u32>; 2],
}

impl Ink<'_> {
    /// Adds everything within `half` pixels of the line between two points,
    /// which may be the same.
    fn segment(&mut self, [from, to]: [[f32; 2]; 2], half: f32, opacity: f32) {
        let axis = [to[0] - from[0], to[1] - from[1]];
        let length_squared = axis[0] * axis[0] + axis[1] * axis[1];
        if !length_squared.is_finite() {
            return;
        }
        let reach = half + 0.5;
        // Runs along the longer axis; `other` is the one across it.
        let along = usize::from(axis[1].abs() > axis[0].abs());
        let other = 1 - along;
        let slope = if axis[along] == 0.0 {
            0.0
        } else {
            axis[other] / axis[along]
        };
        let (low, high) = (from[along].min(to[along]), from[along].max(to[along]));
        let across = reach * slope.hypot(1.0);
        for position in pixels_between(low - reach, high + reach, &self.area[along]) {
            let on_line = (position as f32).clamp(low, high);
            let middle = from[other] + slope * (on_line - from[along]);
            for beside in pixels_between(middle - across, middle + across, &self.area[other]) {
                let [x, y] = if along == 0 {
                    [position, beside]
                } else {
                    [beside, position]
                };
                let offset = [x as f32 - from[0], y as f32 - from[1]];
                let share = if length_squared > 0.0 {
                    let along_axis = offset[0] * axis[0] + offset[1] * axis[1];
                    (along_axis / length_squared).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let away = distance(offset, axis.map(|edge| edge * share));
                let covered = (reach - away).clamp(0.0, 1.0) * opacity;
                let pixel = &mut self.opacity[y as usize * self.width as usize + x as usize];
                *pixel = pixel.max(covered);
            }
        }
    }

    /// Puts the drawing on `frame` in the grey `level` and clears it.
    fn print(&mut self, frame: &mut [u8], level: f32, opacity: f32) {
        let width = self.width as usize;
        frame
            .par_chunks_mut(width * 3)
            .zip(self.opacity.par_chunks_mut(width))
            .for_each(|(row, ink)| {
                for (pixel, ink) in row.chunks_exact_mut(3).zip(ink) {
                    let covered = std::mem::take(ink) * opacity;
                    if covered > 0.0 {
                        for channel in pixel {
                            let value = f32::from(*channel);
                            *channel = (value + (level - value) * covered).round() as u8;
                        }
                    }
                }
            });
    }
}

/// The pixels from `low` to `high` along one axis, inside `area`.
fn pixels_between(low: f32, high: f32, area: &Range<u32>) -> Range<u32> {
    // Casts to `u32` turn what lies before the first pixel into 0.
    let first = (low.ceil() as u32).max(area.start);
    let end = ((high + 1.0).floor() as u32).min(area.end);
    first..end.max(first)
}
