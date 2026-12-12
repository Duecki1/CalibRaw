//! Exact box footprints shared by display reductions, linear thumbnails and
//! proxy planes. Pixel edges are integers in units of 1/output_length of a
//! source pixel, so adjacent boxes split boundary pixels without gaps.

/// Precompute edge coverage once per axis, keeping division out of the
/// pixel loop. Interior pixels have weight `unit`.
struct Span {
    first: u32,
    last: u32,
    left: u32,
    right: u32,
    unit: u32,
}

impl Span {
    fn axis(input: u32, output: u32) -> (Vec<Self>, u32) {
        debug_assert!(output > 0 && output <= input);
        // Keep unit weights for integer reductions.
        let (width, unit) = if input.is_multiple_of(output) {
            (input / output, 1)
        } else {
            (input, output)
        };
        let spans = (0..u64::from(output))
            .map(|i| {
                let start = i * u64::from(width);
                let end = start + u64::from(width);
                let scale = u64::from(unit);
                // The last covered pixel contains the final unit before end.
                Self {
                    first: (start / scale) as u32,
                    last: ((end - 1) / scale) as u32,
                    left: unit - (start % scale) as u32,
                    right: ((end - 1) % scale) as u32 + 1,
                    unit,
                }
            })
            .collect();
        (spans, width)
    }

    fn samples(&self) -> impl Iterator<Item = (usize, f64)> + '_ {
        (self.first..=self.last).map(|pixel| {
            let weight = if pixel == self.first {
                self.left
            } else if pixel == self.last {
                self.right
            } else {
                self.unit
            };
            (pixel as usize, f64::from(weight))
        })
    }
}

/// A reduction from a nonempty source region to a nonempty output contained
/// in it. Coordinates passed to the sampler are relative to the region.
pub(crate) struct AreaFilter {
    columns: Vec<Span>,
    rows: Vec<Span>,
    area: f64,
}

impl AreaFilter {
    pub(crate) fn new(input: [u32; 2], output: [u32; 2]) -> Self {
        let (columns, width) = Span::axis(input[0], output[0]);
        let (rows, height) = Span::axis(input[1], output[1]);
        let area = f64::from(width) * f64::from(height);
        Self {
            columns,
            rows,
            area,
        }
    }

    /// Average all linear channels with the same coverage. Accumulate in
    /// f64 even for very large reductions, preserving negatives and HDR.
    pub(crate) fn average<const N: usize>(
        &self,
        x: usize,
        y: usize,
        sample: impl Fn(usize, usize) -> [f32; N],
    ) -> [f32; N] {
        let mut sum = [0.0; N];
        for (sy, wy) in self.rows[y].samples() {
            for (sx, wx) in self.columns[x].samples() {
                let weight = wx * wy;
                let values = sample(sx, sy);
                for i in 0..N {
                    sum[i] += f64::from(values[i]) * weight;
                }
            }
        }
        sum.map(|v| (v / self.area) as f32)
    }
}
