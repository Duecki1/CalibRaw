//! Anti-aliased coverage of filled outlines, for glyphs.
//!
//! Exact-area accumulation as in font-rs: every line segment adds, to the
//! cells it crosses, the signed area it closes towards the right edge, and a
//! running sum over the buffer turns those into coverage. Curves are flattened
//! into lines first. Overlapping contours of one winding add up and are capped
//! at full coverage, which renders the non-zero fill of glyph outlines.
//!
//! The arithmetic is scalar `f32` in a fixed order, so every platform rasterizes
//! the same text to the same values (render parity compares exports).
//!
//! Coordinates are pixels with y down; pixel (x, y) covers [x, x + 1) × [y, y + 1).

/// Largest distance, in pixels, a flattened curve may stray from the curve.
const FLATNESS: f32 = 0.05;
/// Lines one curve is flattened into at most.
const MAX_CURVE_SEGMENTS: u32 = 256;

/// The share of each pixel that filled outlines cover, 0 to 1, row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct Coverage {
    width: u32,
    height: u32,
    values: Vec<f32>,
}

impl Coverage {
    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Row-major coverage, `width × height` values.
    pub fn values(&self) -> &[f32] {
        &self.values
    }
}

/// Accumulates outlines into a canvas of fixed size.
pub(super) struct CoverageCanvas {
    width: usize,
    height: usize,
    /// Signed area deltas, one per pixel plus a margin that the last pixel of
    /// the last row may spill into; the running sum restores coverage.
    accumulation: Vec<f32>,
    /// The current contour's start and pen position.
    start: [f32; 2],
    pen: [f32; 2],
}

impl CoverageCanvas {
    pub(super) fn new(width: u32, height: u32) -> Self {
        let (width, height) = (width as usize, height as usize);
        Self {
            width,
            height,
            accumulation: vec![0.0; width * height + 4],
            start: [0.0; 2],
            pen: [0.0; 2],
        }
    }

    pub(super) fn move_to(&mut self, point: [f32; 2]) {
        self.close();
        self.start = point;
        self.pen = point;
    }

    pub(super) fn line_to(&mut self, point: [f32; 2]) {
        self.line(self.pen, point);
        self.pen = point;
    }

    pub(super) fn quad_to(&mut self, control: [f32; 2], point: [f32; 2]) {
        let from = self.pen;
        // The flattened curve strays at most a quarter of this from the curve.
        let deviation = length([
            from[0] - 2.0 * control[0] + point[0],
            from[1] - 2.0 * control[1] + point[1],
        ]) * 0.25;
        let segments = curve_segments(deviation);
        for step in 1..=segments {
            let t = step as f32 / segments as f32;
            let u = 1.0 - t;
            let next = [
                u * u * from[0] + 2.0 * u * t * control[0] + t * t * point[0],
                u * u * from[1] + 2.0 * u * t * control[1] + t * t * point[1],
            ];
            self.line_to(next);
        }
        self.pen = point;
    }

    pub(super) fn cubic_to(&mut self, first: [f32; 2], second: [f32; 2], point: [f32; 2]) {
        let from = self.pen;
        // Bounds how far the flattened curve strays from the cubic.
        let deviation = length([
            from[0] - 2.0 * first[0] + second[0],
            from[1] - 2.0 * first[1] + second[1],
        ])
        .max(length([
            first[0] - 2.0 * second[0] + point[0],
            first[1] - 2.0 * second[1] + point[1],
        ])) * 0.75;
        let segments = curve_segments(deviation);
        for step in 1..=segments {
            let t = step as f32 / segments as f32;
            let u = 1.0 - t;
            let next = std::array::from_fn(|axis| {
                u * u * u * from[axis]
                    + 3.0 * u * u * t * first[axis]
                    + 3.0 * u * t * t * second[axis]
                    + t * t * t * point[axis]
            });
            self.line_to(next);
        }
        self.pen = point;
    }

    /// Closes the open contour back to its start.
    pub(super) fn close(&mut self) {
        if self.pen != self.start {
            self.line(self.pen, self.start);
        }
        self.pen = self.start;
    }

    pub(super) fn finish(mut self) -> Coverage {
        self.close();
        let mut sum = 0.0f32;
        let values = self.accumulation[..self.width * self.height]
            .iter()
            .map(|delta| {
                sum += delta;
                sum.abs().min(1.0)
            })
            .collect();
        Coverage {
            width: self.width as u32,
            height: self.height as u32,
            values,
        }
    }

    /// Adds the signed area of the segment from `from` to `to`, kept inside
    /// the canvas so a malformed outline cannot write past it.
    fn line(&mut self, from: [f32; 2], to: [f32; 2]) {
        let clamp = |point: [f32; 2]| {
            [
                finite_or_zero(point[0]).clamp(0.0, self.width as f32),
                finite_or_zero(point[1]).clamp(0.0, self.height as f32),
            ]
        };
        let (from, to) = (clamp(from), clamp(to));
        if from[1] == to[1] {
            return;
        }
        let (direction, top, bottom) = if from[1] < to[1] {
            (1.0, from, to)
        } else {
            (-1.0, to, from)
        };
        let dx_dy = (bottom[0] - top[0]) / (bottom[1] - top[1]);
        let mut x = top[0];
        let first_row = top[1] as usize;
        let last_row = (bottom[1].ceil() as usize).min(self.height);
        for row in first_row..last_row {
            let row_start = row * self.width;
            let dy = ((row + 1) as f32).min(bottom[1]) - (row as f32).max(top[1]);
            let x_next = x + dx_dy * dy;
            let area = dy * direction;
            let (x0, x1) = if x < x_next { (x, x_next) } else { (x_next, x) };
            let x0_floor = x0.floor();
            let x0_cell = x0_floor as usize;
            let x1_ceil = x1.ceil();
            let x1_cell = x1_ceil as usize;
            if x1_cell <= x0_cell + 1 {
                // Within one pixel: its share right of the segment's middle.
                let middle = 0.5 * (x + x_next) - x0_floor;
                self.accumulation[row_start + x0_cell] += area - area * middle;
                self.accumulation[row_start + x0_cell + 1] += area * middle;
            } else {
                let slope = (x1 - x0).recip();
                let x0_fraction = x0 - x0_floor;
                let first = 0.5 * slope * (1.0 - x0_fraction) * (1.0 - x0_fraction);
                let x1_fraction = x1 - x1_ceil + 1.0;
                let last = 0.5 * slope * x1_fraction * x1_fraction;
                self.accumulation[row_start + x0_cell] += area * first;
                if x1_cell == x0_cell + 2 {
                    self.accumulation[row_start + x0_cell + 1] += area * (1.0 - first - last);
                } else {
                    let second = slope * (1.5 - x0_fraction);
                    self.accumulation[row_start + x0_cell + 1] += area * (second - first);
                    for cell in x0_cell + 2..x1_cell - 1 {
                        self.accumulation[row_start + cell] += area * slope;
                    }
                    let before_last = second + (x1_cell - x0_cell - 3) as f32 * slope;
                    self.accumulation[row_start + x1_cell - 1] += area * (1.0 - before_last - last);
                }
                self.accumulation[row_start + x1_cell] += area * last;
            }
            x = x_next;
        }
    }
}

fn length(vector: [f32; 2]) -> f32 {
    (vector[0] * vector[0] + vector[1] * vector[1]).sqrt()
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

/// Lines that keep a curve whose control polygon strays `deviation` pixels
/// within [`FLATNESS`]: the error falls with the square of the count.
fn curve_segments(deviation: f32) -> u32 {
    if deviation.is_nan() || deviation <= FLATNESS {
        return 1;
    }
    ((deviation / FLATNESS).sqrt().ceil() as u32).clamp(1, MAX_CURVE_SEGMENTS)
}
