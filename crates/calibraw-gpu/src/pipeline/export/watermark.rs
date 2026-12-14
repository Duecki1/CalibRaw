//! A watermark image blended over the finished export.
//!
//! The watermark is placed in the output file (after crop, rotation and
//! resize), or on each slide of a carousel, and blended into the final linear
//! Rec.2020 rows after output sharpening and before encoding, so it is never
//! sharpened and every format and bit depth receives the same pixels. A framed
//! file places it against the whole file: the photo's rows blend it shifted by
//! the photo's position, and the frame blends it into the border it reaches.

use super::*;
use crate::pipeline::lanczos::ImageResampler;
use calibraw_core::color_math::linear_srgb_to_rec2020;
use calibraw_core::pipeline::graphics::GraphicImage;
use std::ops::RangeInclusive;

/// The side or corner of the output a watermark is placed against.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WatermarkAnchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    #[default]
    BottomRight,
}

impl WatermarkAnchor {
    /// Row by row, from the top left.
    pub const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
        Self::Left,
        Self::Center,
        Self::Right,
        Self::BottomLeft,
        Self::Bottom,
        Self::BottomRight,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top left",
            Self::Top => "Top",
            Self::TopRight => "Top right",
            Self::Left => "Left",
            Self::Center => "Center",
            Self::Right => "Right",
            Self::BottomLeft => "Bottom left",
            Self::Bottom => "Bottom",
            Self::BottomRight => "Bottom right",
        }
    }

    /// Horizontal and vertical alignment: 0 against the left or top edge,
    /// 0.5 centered, 1 against the right or bottom edge.
    pub const fn alignment(self) -> [f32; 2] {
        match self {
            Self::TopLeft => [0.0, 0.0],
            Self::Top => [0.5, 0.0],
            Self::TopRight => [1.0, 0.0],
            Self::Left => [0.0, 0.5],
            Self::Center => [0.5, 0.5],
            Self::Right => [1.0, 0.5],
            Self::BottomLeft => [0.0, 1.0],
            Self::Bottom => [0.5, 1.0],
            Self::BottomRight => [1.0, 1.0],
        }
    }

    /// The anchor of the column (0 left, 1 centre, 2 right) and row (0 top,
    /// 1 middle, 2 bottom); larger values are the last.
    fn of_cell(column: usize, row: usize) -> Self {
        Self::ALL[row.min(2) * 3 + column.min(2)]
    }
}

/// Where a watermark sits in the output frame: its size, the side, corner or
/// centre it is measured from ([`WatermarkAnchor`]), and its offset from
/// there. The size is the watermark's longer side and the offset a distance,
/// both as a percentage of the output's shorter edge, so the watermark keeps
/// its size and its distance from the edges it is measured from on portrait,
/// landscape and square photos.
///
/// On each axis the offset points inward from an edge the anchor touches, and
/// right or down from a centre: an anchor with the same offset on both axes
/// is that anchor with a margin, as the placement's nine positions were
/// before it was dragged freely.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WatermarkPlacement {
    anchor: WatermarkAnchor,
    offset: [f32; 2],
    size: f32,
}

impl WatermarkPlacement {
    pub const SIZE_RANGE: RangeInclusive<f32> = 2.0..=100.0;
    pub const DEFAULT_SIZE: f32 = 20.0;
    /// The distance from the edges of the default placement, and of the
    /// positions a dragged watermark snaps to.
    pub const DEFAULT_MARGIN: f32 = 3.0;
    /// The largest offset kept, either way; a 10:1 panorama's long edge is
    /// 1000% of its shorter one.
    pub const OFFSET_LIMIT: f32 = 1000.0;

    /// Keeps the offset and size within their ranges; non-finite values take
    /// the defaults.
    pub fn new(anchor: WatermarkAnchor, offset: [f32; 2], size: f32) -> Self {
        let within = |value: f32, range: RangeInclusive<f32>, default: f32| {
            if value.is_finite() {
                value.clamp(*range.start(), *range.end())
            } else {
                default
            }
        };
        let offset_range = -Self::OFFSET_LIMIT..=Self::OFFSET_LIMIT;
        Self {
            anchor,
            offset: offset.map(|offset| within(offset, offset_range.clone(), 0.0)),
            size: within(size, Self::SIZE_RANGE, Self::DEFAULT_SIZE),
        }
    }

    /// Against `anchor`, `margin` away from the edges it touches; a centred
    /// axis has no margin.
    pub fn with_margin(anchor: WatermarkAnchor, margin: f32, size: f32) -> Self {
        let offset = anchor
            .alignment()
            .map(|alignment| if alignment == 0.5 { 0.0 } else { margin });
        Self::new(anchor, offset, size)
    }

    pub fn anchor(self) -> WatermarkAnchor {
        self.anchor
    }

    /// Horizontal and vertical, in percent of the output's shorter edge.
    pub fn offset(self) -> [f32; 2] {
        self.offset
    }

    pub fn size(self) -> f32 {
        self.size
    }

    /// The same placement with the longer side `size`, kept within
    /// [`Self::SIZE_RANGE`]; it stays the same distance from its anchor.
    pub fn with_size(self, size: f32) -> Self {
        Self::new(self.anchor, self.offset, size)
    }

    /// The watermark's left and top edges, width and height for an image of
    /// `image` pixels, in the units of `frame`, the output's width and
    /// height. It may extend past the frame.
    pub fn rect(self, image: [u32; 2], frame: [f32; 2]) -> [f32; 4] {
        let shorter_edge = frame[0].min(frame[1]);
        let extent = self.extent(image, shorter_edge);
        let alignment = self.anchor.alignment();
        let origin = |axis: usize| {
            let offset = shorter_edge * self.offset[axis] / 100.0;
            alignment[axis] * (frame[axis] - extent[axis]) + inward(alignment[axis]) * offset
        };
        [origin(0), origin(1), extent[0], extent[1]]
    }

    /// The placement measured from the same anchor whose watermark of `image`
    /// pixels has its left and top edges at `origin`, in the units of `frame`.
    pub fn with_origin(self, image: [u32; 2], frame: [f32; 2], origin: [f32; 2]) -> Self {
        let shorter_edge = frame[0].min(frame[1]).max(f32::MIN_POSITIVE);
        let extent = self.extent(image, shorter_edge);
        let alignment = self.anchor.alignment();
        let offset = std::array::from_fn(|axis| {
            let from_anchor = origin[axis] - alignment[axis] * (frame[axis] - extent[axis]);
            inward(alignment[axis]) * from_anchor * 100.0 / shorter_edge
        });
        Self::new(self.anchor, offset, self.size)
    }

    /// [`Self::with_origin`], measured from the anchor nearest the
    /// watermark: on each axis, the edge or the centre of the third of the
    /// frame its centre lies in. A watermark moved near an edge keeps its
    /// distance from that edge on photos of other shapes.
    pub fn moved_to(self, image: [u32; 2], frame: [f32; 2], origin: [f32; 2]) -> Self {
        let shorter_edge = frame[0].min(frame[1]);
        let extent = self.extent(image, shorter_edge);
        let third = |axis: usize| {
            let center = (origin[axis] + extent[axis] * 0.5) / frame[axis].max(f32::MIN_POSITIVE);
            (center * 3.0).floor().clamp(0.0, 2.0) as usize
        };
        Self {
            anchor: WatermarkAnchor::of_cell(third(0), third(1)),
            ..self
        }
        .with_origin(image, frame, origin)
    }

    /// The width and height of a watermark of `image` pixels in a frame with
    /// a `shorter_edge`.
    fn extent(self, image: [u32; 2], shorter_edge: f32) -> [f32; 2] {
        let longer_side = shorter_edge * self.size / 100.0;
        let [width, height] = image.map(|edge| edge.max(1) as f32);
        if width >= height {
            [longer_side, longer_side * height / width]
        } else {
            [longer_side * width / height, longer_side]
        }
    }
}

/// The direction an offset points along an axis of `alignment`: inward from
/// the right or bottom edge, right or down otherwise.
fn inward(alignment: f32) -> f32 {
    if alignment == 1.0 {
        -1.0
    } else {
        1.0
    }
}

impl Default for WatermarkPlacement {
    fn default() -> Self {
        Self::with_margin(
            WatermarkAnchor::default(),
            Self::DEFAULT_MARGIN,
            Self::DEFAULT_SIZE,
        )
    }
}

/// How opaque a watermark is drawn, in percent: 100 keeps the image's own
/// alpha, 0 hides it. It scales the image's alpha uniformly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WatermarkOpacity(f32);

impl WatermarkOpacity {
    pub const RANGE: RangeInclusive<f32> = 0.0..=100.0;
    pub const DEFAULT: f32 = 100.0;

    /// Keeps the percentage within [`Self::RANGE`]; a non-finite value takes
    /// the default.
    pub fn new(percent: f32) -> Self {
        Self(if percent.is_finite() {
            percent.clamp(*Self::RANGE.start(), *Self::RANGE.end())
        } else {
            Self::DEFAULT
        })
    }

    pub fn percent(self) -> f32 {
        self.0
    }

    /// The factor applied to the watermark's alpha, 0 to 1.
    pub fn fraction(self) -> f32 {
        self.0 / 100.0
    }
}

impl Default for WatermarkOpacity {
    fn default() -> Self {
        Self::new(Self::DEFAULT)
    }
}

/// A watermark drawn over an export. The image is shared by every item of a
/// batch.
#[derive(Clone, Debug)]
pub struct ExportWatermark {
    pub image: GraphicImage,
    pub placement: WatermarkPlacement,
    pub opacity: WatermarkOpacity,
}

/// Images are compared by the file they were made from
/// (`GraphicImage`'s equality), never by their pixels.
impl PartialEq for ExportWatermark {
    fn eq(&self, other: &Self) -> bool {
        self.image == other.image
            && self.placement == other.placement
            && self.opacity == other.opacity
    }
}

/// A watermark resolved for one file size: its pixel rectangle and the
/// Lanczos weights that resample the image into it, in the pixels of the rows
/// it is blended into. Rows are resampled as they are blended, so no resampled
/// copy of the image is held.
pub(super) struct PreparedWatermark {
    /// The image at its size in the file.
    image: ImageResampler,
    /// The image's own width and height.
    source: [u32; 2],
    /// Values of one slide's part of a row; a normal export is one slide.
    slide_row_values: usize,
    /// The watermark's top-left pixel in the rows it is blended into; it may
    /// lie outside them.
    left: i64,
    top: i64,
    /// [`WatermarkOpacity::fraction`]; 1 leaves the blend bit-identical to a
    /// watermark without an opacity.
    opacity: f32,
}

impl PreparedWatermark {
    /// The watermark of `request` over the rows it renders: each slide's, or
    /// the photo's inside its frame.
    pub(super) fn for_request(request: &ExportRequest<'_>) -> Result<Option<Self>> {
        let origin = request
            .frame
            .map_or((0, 0), |frame| frame.layout.photo_origin());
        let Some(watermark) = request.watermark else {
            return Ok(None);
        };
        let prepared = Self::new(
            watermark,
            request.file_size(),
            origin,
            request.slide_width(),
        )?;
        let (file_width, file_height) = request.file_size();
        let [placed_width, placed_height] = prepared.image.size();
        calibraw_core::diagnostics::record(format!(
            "Export watermark: source={}x{} placed={placed_width}x{placed_height} at ({}, {}) in {file_width}x{file_height} opacity={}%",
            prepared.source[0],
            prepared.source[1],
            prepared.left + i64::from(origin.0),
            prepared.top + i64::from(origin.1),
            watermark.opacity.percent(),
        ));
        Ok(Some(prepared))
    }

    /// The watermark of `request` over whole file rows, for the frame's border.
    pub(super) fn for_file(request: &ExportRequest<'_>) -> Result<Option<Self>> {
        let (file_width, _) = request.file_size();
        request
            .watermark
            .map(|watermark| Self::new(watermark, request.file_size(), (0, 0), file_width))
            .transpose()
    }

    /// Places `watermark` in a `file` (width, height) and counts its pixels
    /// from `origin` in the file, for rows `row_width` pixels a slide.
    fn new(
        watermark: &ExportWatermark,
        (file_width, file_height): (u32, u32),
        origin: (u32, u32),
        row_width: u32,
    ) -> Result<Self> {
        let image = &watermark.image;
        let source = [image.width(), image.height()];
        let [left, top, width, height] = watermark
            .placement
            .rect(source, [file_width as f32, file_height as f32]);
        let [left, top] = [left, top].map(|edge| edge.round() as i64);
        let [width, height] = [width, height].map(|edge| (edge.round() as u32).max(1));
        Ok(Self {
            image: ImageResampler::new(image, width, height)
                .context("prepare the watermark image")?,
            source,
            slide_row_values: row_width.max(1) as usize * 3,
            left: left - i64::from(origin.0),
            top: top - i64::from(origin.1),
            opacity: watermark.opacity.fraction(),
        })
    }

    /// Whether the watermark reaches row `y`.
    pub(super) fn covers_row(&self, y: u32) -> bool {
        usize::try_from(i64::from(y) - self.top).is_ok_and(|row| row < self.image.size()[1])
    }

    /// Blends the watermark over output row `y` on every slide, each clipped
    /// to its own slide.
    pub(super) fn blend_row(&self, y: u32, row: &mut [f32]) {
        self.visit_row(y, row.len() / 3, |x, color, alpha| {
            let start = x * 3;
            for channel in 0..3 {
                row[start + channel] = color[channel] + row[start + channel] * (1.0 - alpha);
            }
        });
    }

    /// Hands `pixel` each pixel of output row `y` (`width` pixels, every slide) the watermark
    /// covers: its column, its premultiplied linear Rec.2020 colour and its alpha. The pixel
    /// under it is blended as `colour + pixel * (1 - alpha)`.
    fn visit_row(&self, y: u32, width: usize, mut pixel: impl FnMut(usize, [f32; 3], f32)) {
        let slide_width = self.slide_row_values / 3;
        for slide in 0..width / slide_width {
            let left = slide * slide_width;
            self.visit_slide_row(y, slide_width, |x, color, alpha| {
                pixel(left + x, color, alpha);
            });
        }
    }

    /// [`Self::visit_row`] over row `y` of one slide, `width` pixels: the watermark resampled
    /// in premultiplied linear light. The opacity scales the resampled premultiplied pixel,
    /// colour and alpha alike.
    fn visit_slide_row(&self, y: u32, width: usize, mut pixel: impl FnMut(usize, [f32; 3], f32)) {
        let Ok(local_y) = usize::try_from(i64::from(y) - self.top) else {
            return;
        };
        let columns = self.image.size()[0] as i64;
        // Watermark columns that land inside the output.
        let first = (-self.left).clamp(0, columns) as usize;
        let last = (width as i64 - self.left).clamp(0, columns) as usize;
        self.image
            .visit_row(local_y, first..last, |column, color, coverage| {
                // The opacity is applied after the resampler's clamps, so
                // scaling a valid pixel keeps it valid.
                let alpha = coverage * self.opacity;
                if alpha <= 0.0 {
                    return;
                }
                let color = linear_srgb_to_rec2020(color.map(|channel| channel * self.opacity));
                pixel((self.left + column as i64) as usize, color, alpha);
            });
    }
}

/// What [`PreparedWatermark::blend_row`] blends, for the GPU to blend the same way.
impl FinishOverlay for PreparedWatermark {
    fn overlay_row(&self, y: u32, overlay: &mut [[f32; 4]]) -> bool {
        let mut covered = false;
        self.visit_row(y, overlay.len(), |x, color, alpha| {
            overlay[x] = [color[0], color[1], color[2], alpha];
            covered = true;
        });
        covered
    }
}
