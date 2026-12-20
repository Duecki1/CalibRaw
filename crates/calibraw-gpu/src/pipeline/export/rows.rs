//! Row formats: raster validation, output encoding and tile stitching.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExportRowFormat {
    Rgb8,
    Rgba8,
    Rgba16Be,
    Rgb16Le,
    RgbF32Le,
}

impl ExportRowFormat {
    pub(super) const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgb8 => 3,
            Self::Rgba8 => 4,
            Self::Rgb16Le => 6,
            Self::Rgba16Be => 8,
            Self::RgbF32Le => 12,
        }
    }

    /// The samples `OutputFinish` packs rows of this format into; `None` for a float master,
    /// whose rows are neither sharpened nor encoded.
    pub(super) const fn finished_samples(self) -> Option<FinishedSamples> {
        match self {
            Self::Rgb8 | Self::Rgba8 => Some(FinishedSamples::Eight),
            Self::Rgb16Le | Self::Rgba16Be => Some(FinishedSamples::Sixteen),
            Self::RgbF32Le => None,
        }
    }

    /// A row of this format from `packed`, a row `OutputFinish` finished into
    /// [`Self::finished_samples`]: opaque RGBA, 8-bit or little-endian 16-bit.
    pub(super) fn unpack_finished(self, mut packed: Vec<u8>) -> Vec<u8> {
        match self {
            Self::Rgba8 => packed,
            Self::Rgb8 => packed
                .chunks_exact(4)
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
                .collect(),
            Self::Rgb16Le => packed
                .chunks_exact(8)
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3], pixel[4], pixel[5]])
                .collect(),
            Self::Rgba16Be => {
                packed
                    .chunks_exact_mut(2)
                    .for_each(|sample| sample.swap(0, 1));
                packed
            }
            Self::RgbF32Le => unreachable!("float rows are not finished on the GPU"),
        }
    }
}

/// Writes encoded output rows to one writer per slide, cutting each row into equal slides from
/// left to right. One writer receives the rows unchanged.
pub(super) struct SlideWriter<'a, W> {
    slides: &'a mut [W],
    /// Bytes of one slide's part of a row.
    slide_row_bytes: usize,
    /// The slide being written and how much of its row part it already has.
    current: usize,
    written: usize,
}

impl<'a, W> SlideWriter<'a, W> {
    pub(super) fn new(slides: &'a mut [W], slide_width: u32, row_format: ExportRowFormat) -> Self {
        Self {
            slides,
            slide_row_bytes: slide_width as usize * row_format.bytes_per_pixel(),
            current: 0,
            written: 0,
        }
    }
}

impl<W: Write> Write for SlideWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let slide_count = self.slides.len();
        let remaining = self.slide_row_bytes - self.written;
        let slide = self
            .slides
            .get_mut(self.current)
            .ok_or_else(|| std::io::Error::other("an export needs an output"))?;
        let written = slide.write(&bytes[..bytes.len().min(remaining)])?;
        self.written += written;
        if self.written == self.slide_row_bytes {
            self.written = 0;
            self.current = (self.current + 1) % slide_count;
        }
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.slides.iter_mut().try_for_each(Write::flush)
    }
}

pub(super) fn validate_linear_rgb_raster(bytes: &[u8], width: u32, height: u32) -> Result<&[f32]> {
    let expected_values = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(3))
        .context("linear RGB raster size overflow")?;
    let expected_bytes = expected_values
        .checked_mul(std::mem::size_of::<f32>() as u64)
        .context("linear RGB raster byte size overflow")?;
    anyhow::ensure!(
        u64::try_from(bytes.len()).unwrap_or(u64::MAX) == expected_bytes,
        "linear RGB raster length does not match its dimensions"
    );
    bytemuck::try_cast_slice(bytes)
        .map_err(|error| anyhow::anyhow!("map linear RGB raster: {error}"))
}

pub(super) fn validate_rgb_raster_len(bytes: &[u8], width: u32, height: u32) -> Result<()> {
    let expected = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(3))
        .context("RGB raster size overflow")?;
    anyhow::ensure!(
        u64::try_from(bytes.len()).unwrap_or(u64::MAX) == expected,
        "RGB raster length does not match its dimensions"
    );
    Ok(())
}

pub(super) fn encode_output_row(
    row: &[f32],
    transform: Option<&OutputTransform>,
    row_format: ExportRowFormat,
) -> Result<Vec<u8>> {
    anyhow::ensure!(
        row.len().is_multiple_of(3),
        "linear RGB row has an invalid length"
    );
    let pixels = row.len() / 3;
    let bytes = pixels
        .checked_mul(row_format.bytes_per_pixel())
        .context("encoded row overflow")?;
    let mut encoded = Vec::new();
    encoded
        .try_reserve_exact(bytes)
        .context("reserve encoded export row")?;

    if row_format == ExportRowFormat::RgbF32Le {
        for rgb in row.chunks_exact(3) {
            anyhow::ensure!(
                rgb.iter().all(|value| value.is_finite()),
                "export contains NaN or infinity"
            );
            for value in rgb {
                encoded.extend_from_slice(&value.to_le_bytes());
            }
        }
        return Ok(encoded);
    }

    let transform = transform.context("integer export requires an output color transform")?;
    match row_format {
        ExportRowFormat::Rgb8 => {
            for rgb in row.chunks_exact(3) {
                anyhow::ensure!(
                    rgb[0].is_finite() && rgb[1].is_finite() && rgb[2].is_finite(),
                    "export contains NaN or infinity"
                );
                let [r, g, b] = transform.transform_rgb_u8([rgb[0], rgb[1], rgb[2]]);
                encoded.extend_from_slice(&[r, g, b]);
            }
        }
        ExportRowFormat::Rgba8 => {
            for rgb in row.chunks_exact(3) {
                anyhow::ensure!(
                    rgb[0].is_finite() && rgb[1].is_finite() && rgb[2].is_finite(),
                    "export contains NaN or infinity"
                );
                let [r, g, b] = transform.transform_rgb_u8([rgb[0], rgb[1], rgb[2]]);
                encoded.extend_from_slice(&[r, g, b, 255]);
            }
        }
        ExportRowFormat::Rgba16Be | ExportRowFormat::Rgb16Le => {
            for rgb in row.chunks_exact(3) {
                anyhow::ensure!(
                    rgb[0].is_finite() && rgb[1].is_finite() && rgb[2].is_finite(),
                    "export contains NaN or infinity"
                );
                push_device_pixel(
                    &mut encoded,
                    transform.transform_rgb([rgb[0], rgb[1], rgb[2]]),
                    row_format,
                );
            }
        }
        ExportRowFormat::RgbF32Le => unreachable!(),
    }
    Ok(encoded)
}

/// Appends `device`, encoded output RGB in `[0, 1]`, to `encoded` as one pixel of an integer
/// `row_format`; opaque alpha where it has one. A float row holds linear light, not device
/// values, and gets nothing.
pub(super) fn push_device_pixel(
    encoded: &mut Vec<u8>,
    device: [f32; 3],
    row_format: ExportRowFormat,
) {
    match row_format {
        ExportRowFormat::Rgb8 | ExportRowFormat::Rgba8 => {
            for value in device {
                encoded.push((value.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
            if row_format == ExportRowFormat::Rgba8 {
                encoded.push(255);
            }
        }
        ExportRowFormat::Rgba16Be | ExportRowFormat::Rgb16Le => {
            for value in device {
                let sample = (value.clamp(0.0, 1.0) * 65_535.0).round() as u16;
                if row_format == ExportRowFormat::Rgb16Le {
                    encoded.extend_from_slice(&sample.to_le_bytes());
                } else {
                    encoded.extend_from_slice(&sample.to_be_bytes());
                }
            }
            if row_format == ExportRowFormat::Rgba16Be {
                encoded.extend_from_slice(&u16::MAX.to_be_bytes());
            }
        }
        ExportRowFormat::RgbF32Le => {}
    }
}

/// Copies `rgb`, the developed pixels of `part` (source pixels), into `band`, the rows of
/// `band_rect` that hold it.
pub(super) fn stitch_linear_tile_into_band(
    band: &mut [f32],
    band_rect: NativeRect,
    part: NativeRect,
    rgb: &[f32],
) -> Result<()> {
    anyhow::ensure!(
        part.x >= band_rect.x
            && part.y >= band_rect.y
            && part.right() <= band_rect.right()
            && part.bottom() <= band_rect.bottom(),
        "tile is in the wrong export band"
    );
    let source_row_values = checked_rgb_len(part.width, 1)?;
    anyhow::ensure!(
        rgb.len() == checked_rgb_len(part.width, part.height)?,
        "GPU tile readback length does not match tile dimensions"
    );
    let (left, top) = (
        (part.x - band_rect.x) as usize,
        (part.y - band_rect.y) as usize,
    );
    for row in 0..part.height as usize {
        let source_start = row
            .checked_mul(source_row_values)
            .context("tile source row overflow")?;
        let destination_pixel = (top + row)
            .checked_mul(band_rect.width as usize)
            .and_then(|value| value.checked_add(left))
            .context("tile destination row overflow")?;
        let destination_start = destination_pixel
            .checked_mul(3)
            .context("tile destination channel overflow")?;
        let destination_end = destination_start
            .checked_add(source_row_values)
            .context("tile destination end overflow")?;
        band.get_mut(destination_start..destination_end)
            .context("tile destination is outside its export band")?
            .copy_from_slice(&rgb[source_start..source_start + source_row_values]);
    }
    Ok(())
}

pub(super) fn checked_rgb_len(width: u32, height: u32) -> Result<usize> {
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .context("image pixel count overflow")?;
    let values = pixels.checked_mul(3).context("RGB value count overflow")?;
    usize::try_from(values).context("RGB allocation does not fit this platform")
}
