//! Bilinear sampling of a mask's source image over a raster.
//!
//! Generated masks, the depth selection and the photo that guides range masks are mostly
//! smaller than the rasters made from them, so several raster rows lie between the same two
//! source rows. A reader interpolates each source row across the raster once and blends the
//! rows it holds, which gives every pixel the value sampling it on its own would.

use rayon::prelude::*;

/// Raster rows one job samples with one reader.
const BAND_ROWS: usize = 32;

/// The two source texels along an axis around a raster pixel's centre, clamped to the source,
/// and the weight of the upper one.
#[derive(Clone, Copy)]
struct Tap {
    lower: usize,
    upper: usize,
    weight: f32,
}

impl Tap {
    /// The tap of raster pixel `index` of `extent` over the span `low..high` (0–1) of an axis
    /// of `texels` texels.
    fn new(index: usize, extent: u32, texels: u32, [low, high]: [f32; 2]) -> Self {
        let sample = low + (index as f32 + 0.5) / extent as f32 * (high - low);
        let position = (sample * texels as f32 - 0.5).clamp(0.0, texels.saturating_sub(1) as f32);
        let lower = position.floor() as usize;
        Self {
            lower,
            upper: (lower + 1).min(texels as usize - 1),
            weight: position - lower as f32,
        }
    }
}

/// An image of `C` channels sampled over a raster. `texel` gives the channels of the texel at
/// an index into the image's rows, one after another.
pub(super) struct Bilinear<const C: usize, L> {
    columns: Vec<Tap>,
    height: u32,
    source: [u32; 2],
    rows_span: [f32; 2],
    texel: L,
}

impl<const C: usize, L: Fn(usize) -> [f32; C] + Sync> Bilinear<C, L> {
    /// A `raster` over `rect` (left, top, right and bottom, 0–1) of a `source`-sized image.
    /// `None` when either is empty.
    pub(super) fn new(
        raster: [u32; 2],
        source: [u32; 2],
        rect: [f32; 4],
        texel: L,
    ) -> Option<Self> {
        if raster.contains(&0) || source.contains(&0) {
            return None;
        }
        Some(Self {
            columns: (0..raster[0] as usize)
                .map(|x| Tap::new(x, raster[0], source[0], [rect[0], rect[2]]))
                .collect(),
            height: raster[1],
            source,
            rows_span: [rect[1], rect[3]],
            texel,
        })
    }

    /// A reader of the raster's rows. Reading them in order costs least.
    pub(super) fn reader(&self) -> BilinearReader<'_, C, L> {
        let row = || HeldRow {
            y: None,
            values: vec![[0.0; C]; self.columns.len()],
        };
        BilinearReader {
            image: self,
            above: row(),
            below: row(),
        }
    }

    /// `map` of every raster pixel's sample, row after row.
    pub(super) fn map<T: Copy + Default + Send>(
        &self,
        map: impl Fn([f32; C]) -> T + Sync,
    ) -> Vec<T> {
        let width = self.columns.len();
        let mut out = vec![T::default(); width * self.height as usize];
        out.par_chunks_mut(width * BAND_ROWS)
            .enumerate()
            .for_each(|(band, out)| {
                let mut reader = self.reader();
                let mut samples = vec![[0.0; C]; width];
                for (row, out) in out.chunks_exact_mut(width).enumerate() {
                    reader.read(band * BAND_ROWS + row, &mut samples);
                    for (out, sample) in out.iter_mut().zip(&samples) {
                        *out = map(*sample);
                    }
                }
            });
        out
    }
}

/// A source row interpolated at every raster column.
struct HeldRow<const C: usize> {
    y: Option<usize>,
    values: Vec<[f32; C]>,
}

/// Reads raster rows of a [`Bilinear`] image, holding the two source rows it last read.
pub(super) struct BilinearReader<'a, const C: usize, L> {
    image: &'a Bilinear<C, L>,
    above: HeldRow<C>,
    below: HeldRow<C>,
}

impl<const C: usize, L: Fn(usize) -> [f32; C] + Sync> BilinearReader<'_, C, L> {
    /// Writes the samples of raster row `y` to `out`, one per raster column.
    pub(super) fn read(&mut self, y: usize, out: &mut [[f32; C]]) {
        let image = self.image;
        let row = Tap::new(y, image.height, image.source[1], image.rows_span);
        if self.above.y != Some(row.lower) && self.below.y == Some(row.lower) {
            std::mem::swap(&mut self.above, &mut self.below);
        }
        for (held, source_y) in [(&mut self.above, row.lower), (&mut self.below, row.upper)] {
            if held.y == Some(source_y) {
                continue;
            }
            held.y = Some(source_y);
            let start = source_y * image.source[0] as usize;
            for (value, tap) in held.values.iter_mut().zip(&image.columns) {
                let left = (image.texel)(start + tap.lower);
                let right = (image.texel)(start + tap.upper);
                for ((value, left), right) in value.iter_mut().zip(left).zip(right) {
                    *value = left + (right - left) * tap.weight;
                }
            }
        }
        let above = self.above.values.as_flattened();
        let below = self.below.values.as_flattened();
        for ((out, above), below) in out.as_flattened_mut().iter_mut().zip(above).zip(below) {
            *out = above + (below - above) * row.weight;
        }
    }
}

/// `value / 255.0` of every 8-bit value.
pub(super) const UNIT_LEVELS: [f32; 256] = {
    let mut levels = [0.0; 256];
    let mut value = 0;
    while value < levels.len() {
        levels[value] = value as f32 / 255.0;
        value += 1;
    }
    levels
};
