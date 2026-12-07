//! A frame around the exported photo: flat borders of one colour that make the file larger than
//! the photo.
//!
//! The photo renders at its own size exactly as it would without a frame: tiles, resize, output
//! sharpening and the GPU finishing pass do not change, and sharpening never reaches across the
//! photo's edge. [`FrameWriter`] adds the borders around the photo's encoded rows on their way to
//! the encoder. They are encoded once, in the export's colour space and row format, so a border
//! row costs a copy. The picked colour is encoded exactly rather than gamut-compressed as the
//! photo's light is, so the border matches the picker and the preview. A watermark is placed against the whole file: the
//! photo's rows blend it shifted by the photo's position, and the border rows it reaches blend it
//! here. A carousel's slides have no frame.

use super::*;
use calibraw_core::color_math::{linear_srgb_to_rec2020, srgb_decode};
use std::ops::{Range, RangeInclusive};

/// Border widths, each in percent of the photo's shorter edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameSides {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl FrameSides {
    /// An instant-film print: narrow sides and a broad bottom bar.
    pub const INSTANT: Self = Self {
        top: 6.0,
        right: 6.0,
        bottom: 20.0,
        left: 6.0,
    };
    /// A gallery mat: wide all round, a little heavier below.
    pub const GALLERY: Self = Self {
        top: 15.0,
        right: 15.0,
        bottom: 20.0,
        left: 15.0,
    };
    /// Bars above and below only.
    pub const CINEMA: Self = Self {
        top: 12.0,
        right: 0.0,
        bottom: 12.0,
        left: 0.0,
    };

    pub const fn even(width: f32) -> Self {
        Self {
            top: width,
            right: width,
            bottom: width,
            left: width,
        }
    }

    fn sanitized(self) -> Self {
        let width = |value: f32| FrameShape::sanitized_width(value, 0.0);
        Self {
            top: width(self.top),
            right: width(self.right),
            bottom: width(self.bottom),
            left: width(self.left),
        }
    }
}

/// How the borders are measured. Widths are in percent of the photo's shorter edge, so a frame
/// looks the same on portrait, landscape and square photos.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameShape {
    /// The same border on every side.
    Even { width: f32 },
    /// A border of its own on each side.
    Sides(FrameSides),
    /// A file of `ratio` around the photo, at least `border` from every edge. The photo is
    /// centred across; `position` places it in the height left over, 0 at the top and 1 at the
    /// bottom.
    Ratio {
        ratio: OutputRatio,
        border: f32,
        position: f32,
    },
}

impl FrameShape {
    pub const WIDTH_RANGE: RangeInclusive<f32> = 0.0..=50.0;
    pub const DEFAULT_WIDTH: f32 = 5.0;
    pub const DEFAULT_POSITION: f32 = 0.5;

    /// `value` within [`Self::WIDTH_RANGE`]; a non-finite value is `default`.
    fn sanitized_width(value: f32, default: f32) -> f32 {
        if value.is_finite() {
            value.clamp(*Self::WIDTH_RANGE.start(), *Self::WIDTH_RANGE.end())
        } else {
            default
        }
    }

    fn sanitized(self) -> Self {
        match self {
            Self::Even { width } => Self::Even {
                width: Self::sanitized_width(width, Self::DEFAULT_WIDTH),
            },
            Self::Sides(sides) => Self::Sides(sides.sanitized()),
            Self::Ratio {
                ratio,
                border,
                position,
            } => Self::Ratio {
                ratio,
                border: Self::sanitized_width(border, Self::DEFAULT_WIDTH),
                position: if position.is_finite() {
                    position.clamp(0.0, 1.0)
                } else {
                    Self::DEFAULT_POSITION
                },
            },
        }
    }
}

impl Default for FrameShape {
    fn default() -> Self {
        Self::Even {
            width: Self::DEFAULT_WIDTH,
        }
    }
}

/// The colour of a frame, sRGB-encoded as it was picked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FrameColor([u8; 3]);

impl FrameColor {
    pub const WHITE: Self = Self([255; 3]);
    pub const BLACK: Self = Self([0; 3]);

    pub const fn from_srgb(rgb: [u8; 3]) -> Self {
        Self(rgb)
    }

    pub const fn srgb(self) -> [u8; 3] {
        self.0
    }

    /// The colour in display-linear Rec.2020, the space of export rows.
    fn linear_rec2020(self) -> [f32; 3] {
        linear_srgb_to_rec2020(
            self.0
                .map(|channel| srgb_decode(f32::from(channel) / 255.0)),
        )
    }
}

/// A frame drawn around an export.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExportFrame {
    shape: FrameShape,
    color: FrameColor,
}

/// Where a frame puts the photo: the file's width and height and the photo's top-left corner in
/// it, in the unit the photo was measured in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FramePlacement {
    pub file: [f64; 2],
    pub photo_origin: [f64; 2],
}

impl ExportFrame {
    /// Keeps the widths within [`FrameShape::WIDTH_RANGE`] and the position within 0–1;
    /// non-finite values take the defaults.
    pub fn new(shape: FrameShape, color: FrameColor) -> Self {
        Self {
            shape: shape.sanitized(),
            color,
        }
    }

    pub fn shape(self) -> FrameShape {
        self.shape
    }

    pub fn color(self) -> FrameColor {
        self.color
    }

    /// The file around a photo of `photo` (width, height) in any unit. Every border scales with
    /// the photo, so screen points place the frame as output pixels do.
    pub fn place(self, photo: [f64; 2]) -> FramePlacement {
        let [width, height] = photo;
        let percent = width.min(height) / 100.0;
        let sides = match self.shape {
            FrameShape::Even { width } => FrameSides::even(width),
            FrameShape::Sides(sides) => sides,
            FrameShape::Ratio {
                ratio,
                border,
                position,
            } => {
                let border = f64::from(border) * percent;
                let needed = [width + 2.0 * border, height + 2.0 * border];
                let (ratio_width, ratio_height) = ratio.lowest_terms();
                let ratio = f64::from(ratio_width) / f64::from(ratio_height);
                let file = if needed[0] / needed[1] >= ratio {
                    [needed[0], needed[0] / ratio]
                } else {
                    [needed[1] * ratio, needed[1]]
                };
                return FramePlacement {
                    file,
                    photo_origin: [
                        (file[0] - width) * 0.5,
                        border + (file[1] - needed[1]) * f64::from(position),
                    ],
                };
            }
        };
        let [top, right, bottom, left] = [sides.top, sides.right, sides.bottom, sides.left]
            .map(|side| f64::from(side) * percent);
        FramePlacement {
            file: [width + left + right, height + top + bottom],
            photo_origin: [left, top],
        }
    }

    /// The file and photo of an export of a `width` × `height` photo (after crop and geometry)
    /// with `settings`. The resize settings size the file. A ratio's file keeps the side they
    /// name exactly and takes the other from the ratio, so "long edge 1350" at 4:5 is exactly
    /// 1080 × 1350.
    fn layout(self, settings: &ExportSettings, width: u32, height: u32) -> Result<OutputLayout> {
        let photo = [width.max(1), height.max(1)].map(f64::from);
        let placement = self.place(photo);
        let native = placement
            .file
            .map(|edge| edge.round().clamp(1.0, f64::from(u32::MAX)) as u32);
        let (mut file_width, mut file_height) = settings.output_dimensions(native[0], native[1]);
        if let FrameShape::Ratio { ratio, .. } = self.shape {
            let (ratio_width, ratio_height) = ratio.lowest_terms();
            let keeps_width = match settings.resize_mode {
                ExportResizeMode::Width => true,
                ExportResizeMode::Height => false,
                ExportResizeMode::ShortEdge => ratio_width < ratio_height,
                ExportResizeMode::Original
                | ExportResizeMode::LongEdge
                | ExportResizeMode::Percentage => ratio_width >= ratio_height,
            };
            let follow = |kept: u32, kept_term: u32, other_term: u32| {
                ((f64::from(kept) * f64::from(other_term) / f64::from(kept_term)).round() as u32)
                    .max(1)
            };
            if keeps_width {
                file_height = follow(file_width, ratio_width, ratio_height);
            } else {
                file_width = follow(file_height, ratio_height, ratio_width);
            }
        }
        validate_export_dimensions(file_width, file_height)?;

        let scale = [
            f64::from(file_width) / placement.file[0],
            f64::from(file_height) / placement.file[1],
        ];
        let photo_width = ((photo[0] * scale[0]).round() as u32).clamp(1, file_width);
        let photo_height = ((photo[1] * scale[1]).round() as u32).clamp(1, file_height);
        let left =
            ((placement.photo_origin[0] * scale[0]).round() as u32).min(file_width - photo_width);
        let top =
            ((placement.photo_origin[1] * scale[1]).round() as u32).min(file_height - photo_height);
        Ok(OutputLayout {
            file: [file_width, file_height],
            photo: [left, top, photo_width, photo_height],
        })
    }
}

impl Default for ExportFrame {
    fn default() -> Self {
        Self::new(FrameShape::default(), FrameColor::WHITE)
    }
}

/// The file an export writes and where the photo sits in it, in output pixels. Without a frame
/// the photo is the whole file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputLayout {
    file: [u32; 2],
    /// Left, top, width and height.
    photo: [u32; 4],
}

impl OutputLayout {
    const fn unframed(width: u32, height: u32) -> Self {
        Self {
            file: [width, height],
            photo: [0, 0, width, height],
        }
    }

    pub fn file_size(self) -> (u32, u32) {
        (self.file[0], self.file[1])
    }

    pub fn photo_size(self) -> (u32, u32) {
        (self.photo[2], self.photo[3])
    }

    pub fn photo_origin(self) -> (u32, u32) {
        (self.photo[0], self.photo[1])
    }

    /// Whether the file has a border around the photo.
    pub fn is_framed(self) -> bool {
        self.file != [self.photo[2], self.photo[3]]
    }
}

impl ExportSettings {
    /// The file and photo of an export of a `width` × `height` photo (after crop and geometry):
    /// the resized photo alone, or with [`Self::frame`] the framed file the resize settings
    /// size. Fails when the file exceeds the export limits.
    pub fn output_layout(&self, width: u32, height: u32) -> Result<OutputLayout> {
        match self.frame {
            Some(frame) => frame.layout(self, width, height),
            None => {
                let (width, height) = self.output_dimensions(width, height);
                validate_export_dimensions(width, height)?;
                Ok(OutputLayout::unframed(width, height))
            }
        }
    }
}

/// A frame resolved for one export: its layout and colour.
#[derive(Clone, Copy, Debug)]
pub(super) struct PlacedFrame {
    pub(super) layout: OutputLayout,
    pub(super) color: FrameColor,
}

/// Writes the file rows of a framed export to `output`: the photo's encoded rows as they are
/// written, with the borders around them. The top border goes out before the first photo row
/// and the bottom border in [`Self::finish`].
pub(super) struct FrameWriter<'a, W> {
    output: W,
    layout: OutputLayout,
    row_format: ExportRowFormat,
    transform: Option<&'a OutputTransform>,
    /// The border colour across a whole file row, in linear Rec.2020 and encoded.
    linear_row: Vec<f32>,
    encoded_row: Vec<u8>,
    /// The watermark in file pixels, blended into the border it reaches.
    watermark: Option<PreparedWatermark>,
    /// Bytes of one photo row, and of the current one already written.
    photo_row_bytes: usize,
    written: usize,
    /// Photo rows completed.
    rows: u32,
    top_written: bool,
}

impl<'a, W: Write> FrameWriter<'a, W> {
    pub(super) fn new(
        output: W,
        frame: PlacedFrame,
        request: &ExportRequest<'a>,
        row_format: ExportRowFormat,
    ) -> Result<Self> {
        let layout = frame.layout;
        let (file_width, _) = layout.file_size();
        let (photo_width, _) = layout.photo_size();
        let linear_row = frame.color.linear_rec2020().repeat(file_width as usize);
        let transform = request.color.transform.as_ref();
        let encoded_row = match (row_format, transform) {
            // Float rows hold the linear colour itself.
            (ExportRowFormat::RgbF32Le, _) => {
                encode_output_row(&linear_row, transform, row_format)?
            }
            // The picked colour is encoded exactly, not compressed as the photo's light is, so
            // the border is the colour the picker and the preview show.
            (_, Some(transform)) => {
                let mut pixel = Vec::with_capacity(row_format.bytes_per_pixel());
                let device = transform
                    .transform_srgb_color(frame.color.srgb().map(|value| f32::from(value) / 255.0));
                push_device_pixel(&mut pixel, device, row_format);
                pixel.repeat(file_width as usize)
            }
            (_, None) => anyhow::bail!("integer export requires an output color transform"),
        };
        Ok(Self {
            output,
            layout,
            row_format,
            transform,
            linear_row,
            encoded_row,
            watermark: PreparedWatermark::for_file(request)?,
            photo_row_bytes: photo_width as usize * row_format.bytes_per_pixel(),
            written: 0,
            rows: 0,
            top_written: false,
        })
    }

    /// Writes `bytes` (a byte range) of file row `y`'s border, with the watermark where it
    /// reaches the row.
    fn write_border(&mut self, y: u32, bytes: Range<usize>) -> Result<()> {
        match &self.watermark {
            Some(watermark) if watermark.covers_row(y) => {
                let mut row = self.linear_row.clone();
                watermark.blend_row(y, &mut row);
                let mut encoded = encode_output_row(&row, self.transform, self.row_format)?;
                // Pixels the watermark leaves as they were (where it is transparent or does not
                // reach) keep the border's exact encoding.
                let pixel = self.row_format.bytes_per_pixel();
                for ((blended, flat), (out, exact)) in row
                    .chunks_exact(3)
                    .zip(self.linear_row.chunks_exact(3))
                    .zip(
                        encoded
                            .chunks_exact_mut(pixel)
                            .zip(self.encoded_row.chunks_exact(pixel)),
                    )
                {
                    if blended == flat {
                        out.copy_from_slice(exact);
                    }
                }
                self.output.write_all(&encoded[bytes])
            }
            _ => self.output.write_all(&self.encoded_row[bytes]),
        }
        .context("write export frame")
    }

    fn write_border_rows(&mut self, rows: Range<u32>) -> Result<()> {
        let row_bytes = self.encoded_row.len();
        rows.into_iter()
            .try_for_each(|y| self.write_border(y, 0..row_bytes))
    }

    /// The side borders' byte ranges of a file row.
    fn side_bytes(&self) -> [Range<usize>; 2] {
        let pixel = self.row_format.bytes_per_pixel();
        let left = self.layout.photo_origin().0 as usize * pixel;
        let right = left + self.photo_row_bytes;
        [0..left, right..self.encoded_row.len()]
    }

    fn write_photo_bytes(&mut self, bytes: &[u8]) -> Result<usize> {
        let (_, top) = self.layout.photo_origin();
        let (_, photo_height) = self.layout.photo_size();
        anyhow::ensure!(
            self.rows < photo_height,
            "the photo has more rows than its frame"
        );
        let y = top + self.rows;
        let [left, right] = self.side_bytes();
        if self.written == 0 {
            if !self.top_written {
                self.write_border_rows(0..top)?;
                self.top_written = true;
            }
            self.write_border(y, left)?;
        }
        let taken = bytes.len().min(self.photo_row_bytes - self.written);
        self.output
            .write_all(&bytes[..taken])
            .context("write framed photo row")?;
        self.written += taken;
        if self.written == self.photo_row_bytes {
            self.write_border(y, right)?;
            self.written = 0;
            self.rows += 1;
        }
        Ok(taken)
    }

    /// Writes the bottom border once every photo row has been written.
    pub(super) fn finish(mut self) -> Result<()> {
        let (_, top) = self.layout.photo_origin();
        let (_, photo_height) = self.layout.photo_size();
        let (_, file_height) = self.layout.file_size();
        anyhow::ensure!(
            self.written == 0 && self.rows == photo_height,
            "the photo ended before filling its frame"
        );
        if !self.top_written {
            self.write_border_rows(0..top)?;
        }
        self.write_border_rows(top + photo_height..file_height)
    }
}

impl<W: Write> Write for FrameWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.write_photo_bytes(bytes)
            .map_err(|error| std::io::Error::other(format!("{error:#}")))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}
