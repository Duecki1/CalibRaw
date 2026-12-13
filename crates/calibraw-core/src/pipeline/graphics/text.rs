//! Laying out and drawing a block of text: harfrust shapes each line (kerning,
//! ligatures, complex scripts), skrifa supplies the glyph outlines and the
//! font's line metrics, and [`CoverageCanvas`] fills them.
//!
//! Layouts are in units of the font size (em) with y down from the block's top,
//! so a renderer draws the same block at any size. Outlines are drawn without
//! hinting, which would make the shapes depend on the size drawn.

use super::coverage::{Coverage, CoverageCanvas};
use super::fonts::FontData;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{GlyphId, MetadataProvider as _};

/// Characters a text block holds at most.
pub const MAX_TEXT_CHARS: usize = 2000;
/// Lines a text block holds at most.
pub const MAX_TEXT_LINES: usize = 64;

/// How the lines of a block line up with each other.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

impl TextAlign {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Center => "Center",
            Self::Right => "Right",
        }
    }

    /// Where a line of `width` starts in a block `block_width` wide.
    fn line_start(self, width: f32, block_width: f32) -> f32 {
        match self {
            Self::Left => 0.0,
            Self::Center => (block_width - width) * 0.5,
            Self::Right => block_width - width,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PlacedGlyph {
    id: GlyphId,
    /// The glyph's origin on its baseline, in em from the block's top left.
    origin: [f32; 2],
}

/// A block of text laid out in one font.
#[derive(Clone, Debug)]
pub struct TextLayout {
    font: FontData,
    glyphs: Vec<PlacedGlyph>,
    /// Left, top, right and bottom in em: the lines' advances and line
    /// heights, widened to any ink that reaches past them.
    bounds: [f32; 4],
    /// Identifies the text, font and alignment (`GraphicContent::key`), set
    /// by `text_layout`.
    pub(super) key: u64,
}

impl TextLayout {
    /// Lays out `text`, one line per line break, in `font`. Text past
    /// [`MAX_TEXT_CHARS`] or [`MAX_TEXT_LINES`] is left out. Renderers get
    /// layouts from `text_layout`, which keeps them.
    pub(super) fn new(text: &str, font: FontData, align: TextAlign) -> Self {
        let empty = |font| Self {
            font,
            glyphs: Vec::new(),
            bounds: [0.0; 4],
            key: 0,
        };
        let Some(font_ref) = font.font_ref() else {
            return empty(font);
        };
        let metrics = font_ref.metrics(Size::unscaled(), LocationRef::default());
        let units_per_em = f32::from(metrics.units_per_em.max(1));
        let ascent = metrics.ascent / units_per_em;
        let descent = metrics.descent / units_per_em;
        let mut line_height = ascent - descent + metrics.leading / units_per_em;
        if !(line_height.is_finite() && line_height > 0.0) {
            line_height = 1.2;
        }

        let shaper_data = harfrust::ShaperData::new(&font_ref);
        let shaper = shaper_data.shaper(&font_ref).build();
        let truncated: String = text.chars().take(MAX_TEXT_CHARS).collect();
        // Glyphs and advance of each line, from its own start.
        let lines: Vec<(Vec<PlacedGlyph>, f32)> = truncated
            .split('\n')
            .take(MAX_TEXT_LINES)
            .enumerate()
            .map(|(index, line)| {
                let mut buffer = harfrust::UnicodeBuffer::new();
                buffer.push_str(line.trim_end_matches('\r'));
                buffer.guess_segment_properties();
                let shaped = shaper.shape(buffer, harfrust::ShapeOptions::new());
                let baseline = ascent + index as f32 * line_height;
                let mut pen = 0.0f32;
                let glyphs = shaped
                    .glyph_infos()
                    .iter()
                    .zip(shaped.glyph_positions())
                    .map(|(info, position)| {
                        let glyph = PlacedGlyph {
                            id: GlyphId::new(info.glyph_id),
                            origin: [
                                (pen + position.x_offset as f32) / units_per_em,
                                baseline - position.y_offset as f32 / units_per_em,
                            ],
                        };
                        pen += position.x_advance as f32;
                        glyph
                    })
                    .collect();
                (glyphs, pen / units_per_em)
            })
            .collect();

        let block_width = lines.iter().map(|(_, width)| *width).fold(0.0, f32::max);
        let line_count = lines.len().max(1) as f32;
        let mut bounds = [
            0.0,
            0.0,
            block_width,
            ascent - descent + (line_count - 1.0) * line_height,
        ];
        let glyph_metrics = font_ref.glyph_metrics(Size::unscaled(), LocationRef::default());
        let mut glyphs = Vec::new();
        for (line, width) in lines {
            let start = align.line_start(width, block_width);
            for mut glyph in line {
                glyph.origin[0] += start;
                if let Some(ink) = glyph_metrics.bounds(glyph.id) {
                    // Font units have y up from the baseline.
                    bounds[0] = bounds[0].min(glyph.origin[0] + ink.x_min / units_per_em);
                    bounds[1] = bounds[1].min(glyph.origin[1] - ink.y_max / units_per_em);
                    bounds[2] = bounds[2].max(glyph.origin[0] + ink.x_max / units_per_em);
                    bounds[3] = bounds[3].max(glyph.origin[1] - ink.y_min / units_per_em);
                }
                glyphs.push(glyph);
            }
        }
        if bounds.iter().any(|value| !value.is_finite()) {
            return empty(font);
        }
        Self {
            font,
            glyphs,
            bounds,
            key: 0,
        }
    }

    /// The block's width and height in em; zero for text without glyphs.
    pub fn size_em(&self) -> [f32; 2] {
        if self.glyphs.is_empty() {
            return [0.0; 2];
        }
        [
            self.bounds[2] - self.bounds[0],
            self.bounds[3] - self.bounds[1],
        ]
    }

    /// The block's coverage with the font size `em_pixels` pixels: the block
    /// fills the canvas from its top left, which is
    /// `ceil(size_em() * em_pixels)` pixels in size.
    pub fn rasterize(&self, em_pixels: f32) -> Coverage {
        let [width, height] = self
            .size_em()
            .map(|extent| (extent * em_pixels).ceil().max(1.0) as u32);
        let mut canvas = CoverageCanvas::new(width, height);
        if let Some(font_ref) = self.font.font_ref() {
            let outlines = font_ref.outline_glyphs();
            for glyph in &self.glyphs {
                let Some(outline) = outlines.get(glyph.id) else {
                    continue;
                };
                let mut pen = CanvasPen {
                    canvas: &mut canvas,
                    origin: [
                        (glyph.origin[0] - self.bounds[0]) * em_pixels,
                        (glyph.origin[1] - self.bounds[1]) * em_pixels,
                    ],
                };
                let settings = DrawSettings::unhinted(Size::new(em_pixels), LocationRef::default());
                // A glyph that fails to draw is left out, as a missing glyph.
                let _ = outline.draw(settings, &mut pen);
                pen.canvas.close();
            }
        }
        canvas.finish()
    }
}

/// Draws an outline, in pixels with y up from the glyph's origin, into the
/// canvas at `origin`.
struct CanvasPen<'a> {
    canvas: &'a mut CoverageCanvas,
    origin: [f32; 2],
}

impl CanvasPen<'_> {
    fn point(&self, x: f32, y: f32) -> [f32; 2] {
        [self.origin[0] + x, self.origin[1] - y]
    }
}

impl OutlinePen for CanvasPen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let point = self.point(x, y);
        self.canvas.move_to(point);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let point = self.point(x, y);
        self.canvas.line_to(point);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (control, point) = (self.point(cx0, cy0), self.point(x, y));
        self.canvas.quad_to(control, point);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (first, second, point) = (self.point(cx0, cy0), self.point(cx1, cy1), self.point(x, y));
        self.canvas.cubic_to(first, second, point);
    }

    fn close(&mut self) {
        self.canvas.close();
    }
}
