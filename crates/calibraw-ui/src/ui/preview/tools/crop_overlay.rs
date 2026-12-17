//! The composition guides drawn inside the crop.
//!
//! Everything is in screen points. The crop rectangle on screen is the output
//! frame as it will be exported, after rotation, skews, flips, quarter turns
//! and the aspect stretch, so the guides are laid out in the rectangle's own
//! axes and need no transform of their own.
//!
//! Constructions: thirds and golden sections divide each side; the grid is
//! square and centred; the diagonal method draws 45° lines from every corner
//! across the square at that end (darktable's "diagonal method"); the golden
//! triangles are one diagonal plus the perpendiculars to it from the other
//! two corners; the golden spiral is darktable's whirling squares, a quarter
//! arc in each square, stretched per axis when the crop is not golden.

use crate::app::{CropOverlay, CropOverlayFlip};
use eframe::egui::{self, Pos2, Rect};

/// 1/φ with φ = (1 + √5) / 2: the larger golden section of a unit length.
const GOLDEN: f32 = 0.618_034;
/// Grid cells across the crop's short side.
const GRID_CELLS: f32 = 8.0;
/// Smallest grid cell, in points, so a crop small on screen does not fill
/// with lines.
const MIN_GRID_CELL: f32 = 8.0;
/// The spiral stops at a square whose smaller side is under this, in points.
const MIN_SPIRAL_SQUARE: f32 = 2.0;
/// Most squares the spiral is built from.
const MAX_SPIRAL_STEPS: usize = 12;
/// Screen length of one arc segment, in points.
const ARC_SEGMENT_LENGTH: f32 = 4.0;

/// An overlay's lines on screen: straight segments, and curves as polylines.
pub(super) struct OverlayLines {
    pub(super) segments: Vec<[Pos2; 2]>,
    pub(super) curves: Vec<Vec<Pos2>>,
}

/// The lines of `overlay` over the crop `rect`, faced as `flip` says when the
/// overlay is asymmetric.
pub(super) fn overlay_lines(
    overlay: CropOverlay,
    flip: CropOverlayFlip,
    rect: Rect,
) -> OverlayLines {
    let mut lines = OverlayLines {
        segments: Vec::new(),
        curves: Vec::new(),
    };
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return lines;
    }
    match overlay {
        CropOverlay::None => {}
        CropOverlay::Thirds => lines.segments = fraction_lines(rect, &[1.0 / 3.0, 2.0 / 3.0]),
        CropOverlay::GoldenRatio => lines.segments = fraction_lines(rect, &[1.0 - GOLDEN, GOLDEN]),
        CropOverlay::Grid => lines.segments = square_grid(rect),
        CropOverlay::Diagonals => lines.segments = diagonals(rect),
        CropOverlay::Triangles => lines.segments = triangles(rect, flip.mirrors()),
        CropOverlay::GoldenSpiral => lines = golden_spiral(rect, flip.mirrors()),
    }
    lines
}

/// A vertical then a horizontal line at each fraction of the sides.
fn fraction_lines(rect: Rect, fractions: &[f32]) -> Vec<[Pos2; 2]> {
    let mut segments = Vec::with_capacity(fractions.len() * 2);
    for &fraction in fractions {
        let x = egui::lerp(rect.left()..=rect.right(), fraction);
        let y = egui::lerp(rect.top()..=rect.bottom(), fraction);
        segments.push([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())]);
        segments.push([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)]);
    }
    segments
}

/// Square cells, `GRID_CELLS` across the short side, with lines through the
/// centre and at whole cells from it while they stay strictly inside.
fn square_grid(rect: Rect) -> Vec<[Pos2; 2]> {
    let cell = (rect.width().min(rect.height()) / GRID_CELLS).max(MIN_GRID_CELL);
    let centre = rect.center();
    let mut segments = Vec::new();
    for x in grid_positions(centre.x, cell, rect.left(), rect.right()) {
        segments.push([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())]);
    }
    for y in grid_positions(centre.y, cell, rect.top(), rect.bottom()) {
        segments.push([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)]);
    }
    segments
}

/// `centre` and every `centre ± k·cell` strictly between `min` and `max`.
fn grid_positions(centre: f32, cell: f32, min: f32, max: f32) -> Vec<f32> {
    let mut positions = vec![centre];
    for k in 1.. {
        let offset = k as f32 * cell;
        let (before, after) = (centre - offset, centre + offset);
        let before_inside = before > min;
        let after_inside = after < max;
        if !before_inside && !after_inside {
            break;
        }
        if before_inside {
            positions.push(before);
        }
        if after_inside {
            positions.push(after);
        }
    }
    positions
}

/// 45° lines from each corner across the square at that end of the long side.
fn diagonals(rect: Rect) -> Vec<[Pos2; 2]> {
    let (x0, y0, w, h) = (rect.left(), rect.top(), rect.width(), rect.height());
    if w >= h {
        vec![
            [Pos2::new(x0, y0), Pos2::new(x0 + h, y0 + h)],
            [Pos2::new(x0, y0 + h), Pos2::new(x0 + h, y0)],
            [Pos2::new(x0 + w, y0), Pos2::new(x0 + w - h, y0 + h)],
            [Pos2::new(x0 + w, y0 + h), Pos2::new(x0 + w - h, y0)],
        ]
    } else {
        vec![
            [Pos2::new(x0, y0), Pos2::new(x0 + w, y0 + w)],
            [Pos2::new(x0 + w, y0), Pos2::new(x0, y0 + w)],
            [Pos2::new(x0, y0 + h), Pos2::new(x0 + w, y0 + h - w)],
            [Pos2::new(x0 + w, y0 + h), Pos2::new(x0, y0 + h - w)],
        ]
    }
}

/// The diagonal from the top left to the bottom right, and from each other
/// corner a line to its foot on it, all at right angles on screen. Mirroring
/// both ways gives the same figure, so it alternates with every turn.
fn triangles(rect: Rect, mirrors: (bool, bool)) -> Vec<[Pos2; 2]> {
    let (w2, h2) = (rect.width().powi(2), rect.height().powi(2));
    // The foot of the perpendicular from a corner C is A + t·(w, h) with
    // t = ((C − A)·(w, h)) / (w² + h²), which is (t, t) in rect fractions.
    let bottom_left_foot = h2 / (w2 + h2);
    let top_right_foot = w2 / (w2 + h2);
    let point = |uv: [f32; 2]| unit_to_screen(rect, false, mirrors, uv);
    vec![
        [point([0.0, 0.0]), point([1.0, 1.0])],
        [
            point([0.0, 1.0]),
            point([bottom_left_foot, bottom_left_foot]),
        ],
        [point([1.0, 0.0]), point([top_right_foot, top_right_foot])],
    ]
}

/// The side of the remaining rectangle the next square is cut from.
#[derive(Clone, Copy)]
enum SpiralCut {
    Left,
    Top,
    Right,
    Bottom,
}

/// Whirling squares and their quarter arcs, built in a landscape unit frame
/// whose first axis runs along the crop's long side, then mirrored.
fn golden_spiral(rect: Rect, mirrors: (bool, bool)) -> OverlayLines {
    let transpose = rect.height() > rect.width();
    let long = rect.width().max(rect.height());
    let short = rect.width().min(rect.height());
    let point = |uv: [f32; 2]| unit_to_screen(rect, transpose, mirrors, uv);
    let (mut x0, mut y0, mut x1, mut y1) = (0.0_f32, 0.0_f32, 1.0_f32, 1.0_f32);
    let mut segments = Vec::new();
    let mut spiral: Vec<Pos2> = Vec::new();
    for step in 0..MAX_SPIRAL_STEPS {
        let cut = [
            SpiralCut::Left,
            SpiralCut::Top,
            SpiralCut::Right,
            SpiralCut::Bottom,
        ][step % 4];
        let (square_width, square_height) = match cut {
            SpiralCut::Left | SpiralCut::Right => (GOLDEN * (x1 - x0), y1 - y0),
            SpiralCut::Top | SpiralCut::Bottom => (x1 - x0, GOLDEN * (y1 - y0)),
        };
        if (square_width * long).min(square_height * short) < MIN_SPIRAL_SQUARE {
            break;
        }
        // The cut line, then the arc from `start` to `end` about `centre`.
        let (cut_line, start, end, centre) = match cut {
            SpiralCut::Left => {
                let s = x0 + GOLDEN * (x1 - x0);
                let ends = ([s, y0], [s, y1]);
                let arc = ([x0, y1], [s, y0], [s, y1]);
                x0 = s;
                (ends, arc.0, arc.1, arc.2)
            }
            SpiralCut::Top => {
                let s = y0 + GOLDEN * (y1 - y0);
                let ends = ([x0, s], [x1, s]);
                let arc = ([x0, y0], [x1, s], [x0, s]);
                y0 = s;
                (ends, arc.0, arc.1, arc.2)
            }
            SpiralCut::Right => {
                let s = x1 - GOLDEN * (x1 - x0);
                let ends = ([s, y0], [s, y1]);
                let arc = ([x1, y0], [s, y1], [s, y0]);
                x1 = s;
                (ends, arc.0, arc.1, arc.2)
            }
            SpiralCut::Bottom => {
                let s = y1 - GOLDEN * (y1 - y0);
                let ends = ([x0, s], [x1, s]);
                let arc = ([x1, y1], [x0, s], [x1, s]);
                y1 = s;
                (ends, arc.0, arc.1, arc.2)
            }
        };
        segments.push([point(cut_line.0), point(cut_line.1)]);
        let (start, end, centre) = (point(start), point(end), point(centre));
        // An axis-aligned quarter ellipse: X(θ) = C + (P − C)·cos θ + (Q − C)·sin θ.
        let (from, to) = (start - centre, end - centre);
        let radius = from.length().max(to.length());
        let arc_segments = (radius / ARC_SEGMENT_LENGTH).ceil().clamp(4.0, 32.0) as usize;
        // Each arc starts where the previous one ended, so it adds its points
        // after the first.
        let first = usize::from(!spiral.is_empty());
        spiral.extend((first..=arc_segments).map(|index| {
            let angle = std::f32::consts::FRAC_PI_2 * index as f32 / arc_segments as f32;
            centre + from * angle.cos() + to * angle.sin()
        }));
    }
    OverlayLines {
        segments,
        curves: if spiral.len() >= 2 {
            vec![spiral]
        } else {
            Vec::new()
        },
    }
}

/// Maps a point of a unit frame to screen: swapped to the crop's axes when
/// `transpose` is set, then mirrored (horizontally, vertically).
fn unit_to_screen(rect: Rect, transpose: bool, mirrors: (bool, bool), [a, b]: [f32; 2]) -> Pos2 {
    let (mut u, mut v) = if transpose { (b, a) } else { (a, b) };
    if mirrors.0 {
        u = 1.0 - u;
    }
    if mirrors.1 {
        v = 1.0 - v;
    }
    Pos2::new(
        egui::lerp(rect.left()..=rect.right(), u),
        egui::lerp(rect.top()..=rect.bottom(), v),
    )
}
