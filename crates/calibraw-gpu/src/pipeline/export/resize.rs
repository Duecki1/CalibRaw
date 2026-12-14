//! Linear-light Lanczos resizing and final-size output sharpening.

use super::*;

use crate::pipeline::lanczos::{build_lanczos_contributions, SampleWeight};

#[derive(Clone, Copy, Debug)]
struct OutputSampleWeight {
    output_index: u32,
    pub(super) weight: f32,
}

pub(super) struct FinalSizeOutputSharpen {
    pub(super) width: u32,
    pub(super) strength: f32,
    previous: Option<Arc<Vec<f32>>>,
    pub(super) current: Option<Arc<Vec<f32>>>,
    pub(super) pending: Vec<[Arc<Vec<f32>>; 3]>,
    pub(super) encoded_rows: u32,
    passthrough: bool,
    watermark: Option<PreparedWatermark>,
    /// Where Text and Image draw, which the sharpening leaves alone.
    protection: Option<GraphicsProtection>,
}

/// How strongly the final output is sharpened when `source` pixels (width, height) become
/// `output` pixels: more after a reduction, less after an enlargement.
pub(super) fn output_sharpen_strength(source: [u32; 2], output: [u32; 2], developed: bool) -> f32 {
    // At native size a developed photo has already been sharpened. Repeating
    // this step changes even an unedited sRGB round trip at colour edges.
    if developed && source == output {
        return 0.0;
    }
    let [source_width, source_height] = source;
    let [output_width, output_height] = output;
    let scale_x = source_width as f32 / output_width.max(1) as f32;
    let scale_y = source_height as f32 / output_height.max(1) as f32;
    let downsample = scale_x.max(scale_y).max(1.0);
    let upscale = (output_width as f32 / source_width.max(1) as f32)
        .max(output_height as f32 / source_height.max(1) as f32)
        .max(1.0);
    let downsample_boost = (downsample.log2() / 3.0).clamp(0.0, 1.0);
    let upscale_reduction = ((upscale - 1.0) / 2.0).clamp(0.0, 1.0);
    (0.44 + 0.22 * downsample_boost) * (1.0 - 0.28 * upscale_reduction)
}

impl FinalSizeOutputSharpen {
    pub(super) fn new(width: u32, strength: f32, format: ExportRowFormat) -> Self {
        Self {
            width,
            strength,
            previous: None,
            current: None,
            pending: Vec::new(),
            encoded_rows: 0,
            passthrough: strength == 0.0 || format == ExportRowFormat::RgbF32Le,
            watermark: None,
            protection: None,
        }
    }

    /// Leaves the pixels `protection` covers unsharpened.
    pub(super) fn with_protection(mut self, protection: Option<GraphicsProtection>) -> Self {
        self.protection = protection;
        self
    }

    /// Blends `watermark` over the sharpened rows.
    pub(super) fn with_watermark(mut self, watermark: Option<PreparedWatermark>) -> Self {
        self.watermark = watermark;
        self
    }

    pub(super) fn push_row<W: Write>(
        &mut self,
        mut row: Vec<f32>,
        output_transform: Option<&OutputTransform>,
        row_format: ExportRowFormat,
        output: &mut W,
    ) -> Result<()> {
        anyhow::ensure!(
            row.len() == checked_rgb_len(self.width, 1)?,
            "final-size sharpen row length does not match output width"
        );
        // Geometry can ring below black. Keep the integer output floor
        // even when we skip the sharpening pass. Float exports retain negatives.
        if self.passthrough && row_format != ExportRowFormat::RgbF32Le {
            for value in &mut row {
                *value = value.max(0.0);
            }
        }
        let row = Arc::new(row);
        if self.passthrough {
            self.pending.push([Arc::clone(&row), Arc::clone(&row), row]);
            return self.flush_full_batch(output_transform, row_format, output);
        }
        let Some(current) = self.current.take() else {
            self.current = Some(row);
            return Ok(());
        };
        let top = self.previous.as_ref().unwrap_or(&current);
        self.pending
            .push([Arc::clone(top), Arc::clone(&current), Arc::clone(&row)]);
        self.previous = Some(current);
        self.current = Some(row);
        self.flush_full_batch(output_transform, row_format, output)
    }

    pub(super) fn finish<W: Write>(
        &mut self,
        output_transform: Option<&OutputTransform>,
        row_format: ExportRowFormat,
        output: &mut W,
    ) -> Result<()> {
        if self.passthrough {
            return self.flush_batch(output_transform, row_format, output);
        }
        if let Some(current) = self.current.take() {
            let top = self.previous.as_ref().unwrap_or(&current);
            self.pending
                .push([Arc::clone(top), Arc::clone(&current), current]);
        }
        self.previous = None;
        self.flush_batch(output_transform, row_format, output)
    }

    fn flush_full_batch<W: Write>(
        &mut self,
        output_transform: Option<&OutputTransform>,
        row_format: ExportRowFormat,
        output: &mut W,
    ) -> Result<()> {
        if self.pending.len() >= EXPORT_CPU_ROW_BATCH {
            self.flush_batch(output_transform, row_format, output)?;
        }
        Ok(())
    }

    fn flush_batch<W: Write>(
        &mut self,
        output_transform: Option<&OutputTransform>,
        row_format: ExportRowFormat,
        output: &mut W,
    ) -> Result<()> {
        // Only a small band is retained. Rayon preserves indexed row order;
        // compression and writes stay sequential, with identical pixel math.
        let first_row = self.encoded_rows;
        let encoded: Result<Vec<Vec<u8>>> = self
            .pending
            .par_iter()
            .enumerate()
            .map(|(index, [top, center, bottom])| {
                let mut row = if self.passthrough {
                    Cow::Borrowed(center.as_slice())
                } else {
                    let mut sharpened =
                        output_sharpen_linear_row(top, center, bottom, self.strength)?;
                    if let Some(protection) = &self.protection {
                        protect_sharpened_row(
                            protection,
                            first_row + index as u32,
                            center,
                            &mut sharpened,
                        );
                    }
                    Cow::Owned(sharpened)
                };
                if let Some(watermark) = &self.watermark {
                    watermark.blend_row(first_row + index as u32, row.to_mut());
                }
                encode_output_row(&row, output_transform, row_format)
            })
            .collect();
        for row in encoded? {
            output
                .write_all(&row)
                .with_context(|| format!("write output row {}", self.encoded_rows))?;
            self.encoded_rows += 1;
        }
        self.pending.clear();
        Ok(())
    }
}

/// Takes the pixels of window row `y` that `protection` covers back toward
/// `center`, the row before sharpening, as far as they are covered.
/// `finish_rows` in output_finish.wgsl mirrors it.
fn protect_sharpened_row(
    protection: &GraphicsProtection,
    y: u32,
    center: &[f32],
    sharpened: &mut [f32],
) {
    let mut protect = vec![0.0f32; center.len() / 3];
    if !protection.protect_row(y, &mut protect) {
        return;
    }
    for ((amount, original), value) in protect
        .iter()
        .zip(center.chunks_exact(3))
        .zip(sharpened.chunks_exact_mut(3))
    {
        if *amount > 0.0 {
            for (value, original) in value.iter_mut().zip(original) {
                *value += (original.max(0.0) - *value) * amount;
            }
        }
    }
}

fn rec2020_luminance(pixel: &[f32]) -> f32 {
    (pixel[0] * 0.2627 + pixel[1] * 0.6780 + pixel[2] * 0.0593).max(1e-8)
}

/// Sharpens row `center` of display-linear RGB with the rows above and below it, which repeat
/// it at the image's edges. `finish_rows` in output_finish.wgsl mirrors it for the rows of an
/// sRGB export finished on the GPU.
pub(super) fn output_sharpen_linear_row(
    top: &[f32],
    center: &[f32],
    bottom: &[f32],
    strength: f32,
) -> Result<Vec<f32>> {
    anyhow::ensure!(
        top.len() == center.len() && center.len() == bottom.len() && center.len().is_multiple_of(3),
        "output sharpen rows have incompatible lengths"
    );
    let pixels = center.len() / 3;
    let mut sharpened = Vec::new();
    sharpened
        .try_reserve_exact(center.len())
        .context("reserve final-size sharpen row")?;
    sharpened.resize(center.len(), 0.0);

    for x in 0..pixels {
        let x_left = x.saturating_sub(1);
        let x_right = (x + 1).min(pixels.saturating_sub(1));
        let center_start = x * 3;
        let left_start = x_left * 3;
        let right_start = x_right * 3;
        let c = rec2020_luminance(&center[center_start..center_start + 3]);
        let l = rec2020_luminance(&center[left_start..left_start + 3]);
        let r = rec2020_luminance(&center[right_start..right_start + 3]);
        let u = rec2020_luminance(&top[center_start..center_start + 3]);
        let d = rec2020_luminance(&bottom[center_start..center_start + 3]);
        let center_ev = c.log2();

        let mut weighted = c * 4.0;
        let mut weight_sum = 4.0;
        for neighbour in [l, r, u, d] {
            let delta = neighbour.log2() - center_ev;
            let weight = (-4.2 * delta * delta).exp();
            weighted += neighbour * weight;
            weight_sum += weight;
        }
        let base = (weighted / weight_sum.max(1e-6)).max(1e-8);
        let detail_ev = center_ev - base.log2();

        let shadow = (1.0 - ((center_ev + 7.5) / 4.5).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let threshold = 0.0065 + 0.012 * shadow;
        let thresholded = detail_ev.signum() * (detail_ev.abs() - threshold).max(0.0);
        let edge = [l, r, u, d]
            .into_iter()
            .map(|value| (value.log2() - center_ev).abs())
            .fold(0.0f32, f32::max);
        let edge_select = (0.30 + 0.70 * ((edge - 0.008) / 0.16).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let delta_ev = (thresholded * strength * edge_select).clamp(-0.16, 0.18);
        let proposed = c * 2.0f32.powf(delta_ev);

        let local_min = c.min(l).min(r).min(u).min(d);
        let local_max = c.max(l).max(r).max(u).max(d);
        let target_luma = proposed.clamp(local_min * 0.985, local_max * 1.015);
        let gain = (target_luma / c).clamp(0.78, 1.28);
        for channel in 0..3 {
            sharpened[center_start + channel] = (center[center_start + channel] * gain).max(0.0);
        }
    }
    Ok(sharpened)
}

pub(super) struct LinearLightResizer {
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
    horizontal: Vec<Vec<SampleWeight>>,
    vertical_by_source: Vec<Vec<OutputSampleWeight>>,
    output_last_source: Vec<u32>,
    pub(super) pending_rows: Vec<Option<Vec<f32>>>,
    next_source_row: u32,
    next_output_row: u32,
    row_format: ExportRowFormat,
    output_sharpen: FinalSizeOutputSharpen,
}

impl LinearLightResizer {
    pub(super) fn new_with_format(
        source_width: u32,
        source_height: u32,
        output_width: u32,
        output_height: u32,
        row_format: ExportRowFormat,
        developed: bool,
    ) -> Result<Self> {
        validate_export_dimensions(output_width, output_height)?;
        anyhow::ensure!(
            source_width > 0 && source_height > 0,
            "source image is empty"
        );
        let vertical = build_lanczos_contributions(source_height, output_height)?;
        let (vertical_by_source, output_last_source) =
            invert_vertical_contributions(source_height, &vertical)?;
        let mut pending_rows = Vec::new();
        pending_rows
            .try_reserve_exact(output_height as usize)
            .context("reserve vertical resize row slots")?;
        pending_rows.resize_with(output_height as usize, || None);
        Ok(Self {
            source_width,
            source_height,
            output_width,
            output_height,
            horizontal: build_lanczos_contributions(source_width, output_width)?,
            vertical_by_source,
            output_last_source,
            pending_rows,
            next_source_row: 0,
            next_output_row: 0,
            row_format,
            output_sharpen: FinalSizeOutputSharpen::new(
                output_width,
                output_sharpen_strength(
                    [source_width, source_height],
                    [output_width, output_height],
                    developed,
                ),
                row_format,
            ),
        })
    }

    /// Blends `watermark` over the output rows.
    pub(super) fn with_graphics_protection(
        mut self,
        protection: Option<GraphicsProtection>,
    ) -> Self {
        self.output_sharpen = self.output_sharpen.with_protection(protection);
        self
    }

    pub(super) fn with_watermark(mut self, watermark: Option<PreparedWatermark>) -> Self {
        self.output_sharpen = self.output_sharpen.with_watermark(watermark);
        self
    }

    pub(super) fn push_source_row<W: Write>(
        &mut self,
        source_y: u32,
        source: &[f32],
        output_transform: Option<&OutputTransform>,
        output: &mut W,
    ) -> Result<()> {
        anyhow::ensure!(
            source_y == self.next_source_row,
            "source rows arrived out of order: got {source_y}, expected {}",
            self.next_source_row
        );
        anyhow::ensure!(
            source.len() == checked_rgb_len(self.source_width, 1)?,
            "source row length does not match export width"
        );
        let horizontal = resize_horizontal_row(source, &self.horizontal)?;
        let contribution_count = self
            .vertical_by_source
            .get(source_y as usize)
            .context("source resize row is outside the contribution table")?
            .len();
        for contribution_index in 0..contribution_count {
            let contribution = self.vertical_by_source[source_y as usize][contribution_index];
            {
                let output_index = contribution.output_index as usize;
                let slot = self
                    .pending_rows
                    .get_mut(output_index)
                    .context("output resize row is outside the pending table")?;
                if slot.is_none() {
                    let row_values = checked_rgb_len(self.output_width, 1)?;
                    let mut row = Vec::new();
                    row.try_reserve_exact(row_values)
                        .context("reserve active vertical resize row")?;
                    row.resize(row_values, 0.0f32);
                    *slot = Some(row);
                }
                let row = slot
                    .as_mut()
                    .context("pending output row failed to initialize")?;
                for (destination, value) in row.iter_mut().zip(&horizontal) {
                    *destination += *value * contribution.weight;
                }
            }
            self.write_ready_rows_through(
                source_y,
                contribution.output_index,
                output_transform,
                output,
            )?;
        }
        self.next_source_row += 1;
        Ok(())
    }

    pub(super) fn finish<W: Write>(
        &mut self,
        output_transform: Option<&OutputTransform>,
        output: &mut W,
    ) -> Result<()> {
        anyhow::ensure!(
            self.next_source_row == self.source_height,
            "linear resizer received {} of {} source rows",
            self.next_source_row,
            self.source_height
        );
        self.write_ready_rows_through(
            self.source_height - 1,
            self.output_height - 1,
            output_transform,
            output,
        )?;
        self.output_sharpen
            .finish(output_transform, self.row_format, output)?;
        anyhow::ensure!(
            self.next_output_row == self.output_height,
            "linear resizer produced {} of {} output rows",
            self.next_output_row,
            self.output_height
        );
        anyhow::ensure!(
            self.output_sharpen.encoded_rows == self.output_height,
            "output sharpen produced {} of {} rows",
            self.output_sharpen.encoded_rows,
            self.output_height
        );
        anyhow::ensure!(
            self.pending_rows.iter().all(Option::is_none),
            "linear resizer retained incomplete output rows"
        );
        Ok(())
    }

    fn write_ready_rows_through<W: Write>(
        &mut self,
        source_y: u32,
        completed_through_output: u32,
        output_transform: Option<&OutputTransform>,
        output: &mut W,
    ) -> Result<()> {
        while self.next_output_row < self.output_height
            && self.next_output_row <= completed_through_output
            && self.output_last_source[self.next_output_row as usize] <= source_y
        {
            let row = self.pending_rows[self.next_output_row as usize]
                .take()
                .context("completed resize row has no accumulated pixels")?;
            self.output_sharpen
                .push_row(row, output_transform, self.row_format, output)?;
            self.next_output_row += 1;
        }
        Ok(())
    }
}

fn invert_vertical_contributions(
    source_height: u32,
    vertical: &[Vec<SampleWeight>],
) -> Result<(Vec<Vec<OutputSampleWeight>>, Vec<u32>)> {
    let source_rows = source_height as usize;
    let mut counts = Vec::new();
    counts
        .try_reserve_exact(source_rows)
        .context("reserve vertical contribution counts")?;
    counts.resize(source_rows, 0usize);
    let mut output_last_source = Vec::new();
    output_last_source
        .try_reserve_exact(vertical.len())
        .context("reserve output resize boundaries")?;
    for samples in vertical {
        let last = samples
            .last()
            .map(|sample| sample.index)
            .context("vertical resampling kernel is empty")?;
        output_last_source.push(last);
        for sample in samples {
            let count = counts
                .get_mut(sample.index as usize)
                .context("vertical contribution references an invalid source row")?;
            *count = count
                .checked_add(1)
                .context("vertical contribution count overflow")?;
        }
    }

    let mut by_source = Vec::new();
    by_source
        .try_reserve_exact(source_rows)
        .context("reserve vertical contribution rows")?;
    for count in counts {
        let mut row = Vec::new();
        row.try_reserve_exact(count)
            .context("reserve vertical source contributions")?;
        by_source.push(row);
    }
    for (output_index, samples) in vertical.iter().enumerate() {
        let output_index =
            u32::try_from(output_index).context("output resize index does not fit in u32")?;
        for sample in samples {
            by_source[sample.index as usize].push(OutputSampleWeight {
                output_index,
                weight: sample.weight,
            });
        }
    }
    Ok((by_source, output_last_source))
}

fn resize_horizontal_row(source: &[f32], weights: &[Vec<SampleWeight>]) -> Result<Vec<f32>> {
    let values = weights
        .len()
        .checked_mul(3)
        .context("resize row overflow")?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(values)
        .context("reserve horizontal resize row")?;
    output.resize(values, 0.0f32);
    for (destination, samples) in weights.iter().enumerate() {
        for sample in samples {
            let source_start = usize::try_from(sample.index)
                .ok()
                .and_then(|index| index.checked_mul(3))
                .context("source resize index overflow")?;
            let destination_start = destination
                .checked_mul(3)
                .context("destination resize index overflow")?;
            for channel in 0..3 {
                output[destination_start + channel] +=
                    source[source_start + channel] * sample.weight;
            }
        }
    }
    Ok(output)
}
