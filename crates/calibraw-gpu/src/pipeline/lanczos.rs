//! Lanczos-3 resampling: the kernel export resizing uses, and images resampled
//! with it in premultiplied linear light, which the export watermark blends
//! and the graphics atlas holds.

use anyhow::{Context, Result};
use calibraw_core::color_math::srgb_decode;
use calibraw_core::pipeline::graphics::GraphicImage;
use std::ops::Range;
use std::sync::Arc;

/// A source sample and its weight in one output sample.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SampleWeight {
    pub(crate) index: u32,
    pub(crate) weight: f32,
}

/// The source samples of each of `output` samples resampled from `source`,
/// with weights that sum to 1.
pub(crate) fn build_lanczos_contributions(
    source: u32,
    output: u32,
) -> Result<Vec<Vec<SampleWeight>>> {
    anyhow::ensure!(
        source > 0 && output > 0,
        "resize dimensions must be non-zero"
    );
    let mut all = Vec::new();
    all.try_reserve_exact(output as usize)
        .context("reserve resize contribution table")?;
    if source == output {
        for index in 0..output {
            all.push(vec![SampleWeight { index, weight: 1.0 }]);
        }
        return Ok(all);
    }

    let scale = source as f64 / output as f64;
    let filter_scale = scale.max(1.0);
    let support = 3.0 * filter_scale;
    for destination in 0..output {
        let center = (destination as f64 + 0.5) * scale - 0.5;
        let first = ((center - support).floor() as i64 + 1).max(0);
        let last = ((center + support).ceil() as i64 - 1).min(i64::from(source) - 1);
        anyhow::ensure!(first <= last, "resize kernel contains no source samples");
        let capacity = usize::try_from(last - first + 1)
            .context("resize kernel is too large for this platform")?;
        let mut samples = Vec::<SampleWeight>::new();
        samples
            .try_reserve_exact(capacity)
            .context("reserve resize kernel")?;
        for source_index in first..=last {
            let distance = (center - source_index as f64) / filter_scale;
            let weight = lanczos3(distance) / filter_scale;
            if weight.abs() <= 1e-15 {
                continue;
            }
            samples.push(SampleWeight {
                index: source_index as u32,
                weight: weight as f32,
            });
        }
        let sum: f32 = samples.iter().map(|sample| sample.weight).sum();
        anyhow::ensure!(
            sum.is_finite() && sum.abs() > 1e-12,
            "invalid resize kernel"
        );
        for sample in &mut samples {
            sample.weight /= sum;
        }
        all.push(samples);
    }
    Ok(all)
}

fn lanczos3(value: f64) -> f64 {
    let value = value.abs();
    if value < 1e-12 {
        return 1.0;
    }
    if value >= 3.0 {
        return 0.0;
    }
    let pi_value = std::f64::consts::PI * value;
    (pi_value.sin() / pi_value) * ((pi_value / 3.0).sin() / (pi_value / 3.0))
}

/// A [`GraphicImage`] resampled to another size, a row at a time, so no
/// resampled copy need be held: Lanczos-3 in premultiplied linear sRGB.
pub(crate) struct ImageResampler {
    /// The source pixels: sRGB-encoded RGBA8 with straight alpha.
    rgba: Arc<[u8]>,
    source_width: usize,
    /// Source columns and rows for each output column and row.
    columns: Vec<Vec<SampleWeight>>,
    rows: Vec<Vec<SampleWeight>>,
    /// Linear value of each sRGB code value.
    linear: [f32; 256],
}

impl ImageResampler {
    /// `image` resampled to `width` × `height` pixels. Decodes the image if it
    /// was not yet drawn.
    pub(crate) fn new(image: &GraphicImage, width: u32, height: u32) -> Result<Self> {
        let rgba = image.rgba().context("decode the image")?;
        Ok(Self {
            rgba,
            source_width: image.width() as usize,
            columns: build_lanczos_contributions(image.width(), width)?,
            rows: build_lanczos_contributions(image.height(), height)?,
            linear: std::array::from_fn(|code| srgb_decode(code as f32 / 255.0)),
        })
    }

    /// The resampled width and height.
    pub(crate) fn size(&self) -> [usize; 2] {
        [self.columns.len(), self.rows.len()]
    }

    /// Hands `pixel` each of `columns` of resampled row `y`: its column, its
    /// premultiplied linear sRGB colour and its coverage. Lanczos rings at hard
    /// edges, so both are clamped to a valid premultiplied pixel: the coverage
    /// to [0, 1] and each channel to [0, coverage]. Columns past the width and
    /// rows past the height are left out.
    pub(crate) fn visit_row(
        &self,
        y: usize,
        columns: Range<usize>,
        mut pixel: impl FnMut(usize, [f32; 3], f32),
    ) {
        let Some(weights) = self.rows.get(y) else {
            return;
        };
        let first = columns.start.min(self.columns.len());
        let last = columns.end.clamp(first, self.columns.len());
        let visible = &self.columns[first..last];
        // An integer sample center can drop the outer zero-weight taps.
        // The middle of a clipped row may therefore read past either end.
        let mut source_first = usize::MAX;
        let mut source_last = 0;
        for samples in visible {
            if let (Some(first), Some(last)) = (samples.first(), samples.last()) {
                source_first = source_first.min(first.index as usize);
                source_last = source_last.max(last.index as usize);
            }
        }
        if source_first > source_last {
            return;
        }

        // Vertical pass over the source columns the visible part reads, in
        // premultiplied linear sRGB.
        let source_stride = self.source_width * 4;
        let mut vertical = vec![[0.0f32; 4]; source_last - source_first + 1];
        for sample in weights {
            let start = sample.index as usize * source_stride;
            let source_row = &self.rgba[start..start + source_stride];
            let pixels = source_row[source_first * 4..(source_last + 1) * 4].chunks_exact(4);
            for (sum, pixel) in vertical.iter_mut().zip(pixels) {
                let alpha = f32::from(pixel[3]) / 255.0 * sample.weight;
                for channel in 0..3 {
                    sum[channel] += self.linear[usize::from(pixel[channel])] * alpha;
                }
                sum[3] += alpha;
            }
        }

        for (column, samples) in (first..).zip(visible) {
            let mut sums = [0.0f32; 4];
            for sample in samples {
                let value = vertical[sample.index as usize - source_first];
                for channel in 0..4 {
                    sums[channel] += value[channel] * sample.weight;
                }
            }
            let coverage = sums[3].clamp(0.0, 1.0);
            pixel(
                column,
                [
                    sums[0].clamp(0.0, coverage),
                    sums[1].clamp(0.0, coverage),
                    sums[2].clamp(0.0, coverage),
                ],
                coverage,
            );
        }
    }
}
