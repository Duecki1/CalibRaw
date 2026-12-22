//! The guided filter (He, Sun and Tang, "Guided Image Filtering", 2010) over a raster's
//! coverage, in bands of rows.
//!
//! The filter averages the products of guide and coverage over a window around each pixel, fits
//! a linear function of the guide to them, and averages the fits over the same window. Its
//! products need up to 13 averages. Held as whole rasters, those streamed hundreds of megabytes
//! through memory for one export tile, so each band here keeps only the rows its window covers,
//! with a pixel's averages side by side.
//!
//! Every average is the one [`box_mean`](super::box_filter::box_mean) gives: sums slide along
//! the rows, then down bands of rows that each start their sums afresh.

use super::box_filter::BoxKernel;
use rayon::prelude::*;

/// Pixels fitted together, so the fit's arithmetic is vectorized.
pub(super) const LANES: usize = 8;

/// One value for each of [`LANES`] pixels.
pub(super) type Lanes = [f32; LANES];

/// Filters `coverage`, rows of `width` pixels, over windows reaching `radius` pixels.
///
/// `products` makes a writer of a row's `P` products from the row's number and coverage, `fit`
/// turns the products' averages into the `F` terms of the linear function, and `apply` makes a
/// writer of a row's coverage from the row's number and averaged terms. A writer is given rows
/// from top to bottom.
pub(super) fn guided_filter<const P: usize, const F: usize, Products, Apply>(
    coverage: &mut [f32],
    width: usize,
    radius: usize,
    products: impl Fn() -> Products + Sync,
    fit: impl Fn(&[Lanes; P]) -> [Lanes; F] + Sync,
    apply: impl Fn() -> Apply + Sync,
) where
    Products: FnMut(usize, &[f32], &mut [[f32; P]]),
    Apply: FnMut(usize, &[[f32; F]], &mut [f32]),
{
    let height = coverage.len() / width.max(1);
    if width == 0 || height == 0 {
        return;
    }
    let kernel = BoxKernel::whole(radius);
    let band_rows = kernel.band_rows();
    // Neighbouring bands read the same rows around the edge between them, so one job takes
    // several bands and prepares those rows once.
    let bands = height.div_ceil(band_rows);
    let job_rows = band_rows * bands.div_ceil(2 * rayon::current_num_threads()).max(1);

    let mut terms = vec![[0.0f32; F]; width * height];
    let source: &[f32] = coverage;
    terms
        .par_chunks_mut(width * job_rows)
        .enumerate()
        .for_each(|(job, terms)| {
            let mut products = products();
            let mut line = vec![[0.0f32; P]; width];
            let mut window = RowWindow::new(width, height, radius, |y, out| {
                products(y, &source[y * width..][..width], &mut line);
                kernel.filter_row(&line, out);
            });
            let mut sums = vec![[0.0f64; P]; width];
            let mut fitted = vec![[0.0f32; F]; width];
            for (row, terms) in terms.chunks_exact_mut(width).enumerate() {
                let y = job * job_rows + row;
                window.advance(y);
                if y.is_multiple_of(band_rows) {
                    kernel.start_sums(&mut sums, y, |y| window.row(y));
                }
                fit_row(&sums, kernel.scale(), &fit, &mut fitted);
                kernel.filter_row(&fitted, terms);
                kernel.slide_sums(&mut sums, y, |y| window.row(y));
            }
        });

    coverage
        .par_chunks_mut(width * band_rows)
        .enumerate()
        .for_each(|(band, coverage)| {
            let mut apply = apply();
            let row =
                |y: isize| &terms[y.clamp(0, height as isize - 1) as usize * width..][..width];
            let mut sums = vec![[0.0f64; F]; width];
            let mut means = vec![[0.0f32; F]; width];
            let first = band * band_rows;
            kernel.start_sums(&mut sums, first, row);
            for (y, coverage) in (first..).zip(coverage.chunks_exact_mut(width)) {
                let scale = kernel.scale();
                for (mean, sum) in means.as_flattened_mut().iter_mut().zip(sums.as_flattened()) {
                    *mean = (sum * scale) as f32;
                }
                apply(y, &means, coverage);
                kernel.slide_sums(&mut sums, y, row);
            }
        });
}

/// Writes the fit of each pixel's averages, its `sums` times `scale`, to `out`.
fn fit_row<const P: usize, const F: usize>(
    sums: &[[f64; P]],
    scale: f64,
    fit: &impl Fn(&[Lanes; P]) -> [Lanes; F],
    out: &mut [[f32; F]],
) {
    for (sums, out) in sums.chunks(LANES).zip(out.chunks_mut(LANES)) {
        let mut means = [[0.0f32; LANES]; P];
        for (lane, sums) in sums.iter().enumerate() {
            for (means, sum) in means.iter_mut().zip(sums) {
                means[lane] = (sum * scale) as f32;
            }
        }
        let fitted = fit(&means);
        for (lane, out) in out.iter_mut().enumerate() {
            for (out, fitted) in out.iter_mut().zip(&fitted) {
                *out = fitted[lane];
            }
        }
    }
}

/// The prepared rows a window reaches around the row it last advanced to.
struct RowWindow<const P: usize, Prepare> {
    /// Row `y` is at `y % capacity`.
    rows: Vec<[f32; P]>,
    width: usize,
    height: usize,
    radius: usize,
    capacity: usize,
    /// The first row not prepared yet.
    next: Option<usize>,
    prepare: Prepare,
}

impl<const P: usize, Prepare: FnMut(usize, &mut [[f32; P]])> RowWindow<P, Prepare> {
    fn new(width: usize, height: usize, radius: usize, prepare: Prepare) -> Self {
        // A step from row `y` to the next reads rows `y - radius` to `y + radius + 1`.
        let capacity = (2 * radius + 2).min(height);
        Self {
            rows: vec![[0.0; P]; width * capacity],
            width,
            height,
            radius,
            capacity,
            next: None,
            prepare,
        }
    }

    /// Prepares the rows a step from row `y` to the next reads. Rows are advanced to in order.
    fn advance(&mut self, y: usize) {
        let first = self.next.unwrap_or(y.saturating_sub(self.radius));
        let end = (y + self.radius + 2).min(self.height);
        for y in first..end {
            let start = y % self.capacity * self.width;
            (self.prepare)(y, &mut self.rows[start..][..self.width]);
        }
        self.next = Some(end.max(first));
    }

    /// Row `y`, or the raster's nearest one.
    fn row(&self, y: isize) -> &[[f32; P]] {
        let y = y.clamp(0, self.height as isize - 1) as usize;
        &self.rows[y % self.capacity * self.width..][..self.width]
    }
}
