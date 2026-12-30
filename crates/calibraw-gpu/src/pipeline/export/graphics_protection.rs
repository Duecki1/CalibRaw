//! Where an export's Text and Image effects draw, which the final-size output
//! sharpening leaves as rendered: sharpening letters and logos would ring
//! around their edges and change their colours.
//!
//! A pixel is protected as much as the blocks cover it or any of the four
//! neighbours the sharpening reads (`output_sharpen_linear_row`), so no pixel
//! is sharpened against a block's edge. Coverage is a block's alpha times its
//! opacity: its text drawn at its size in the file, or its image's own alpha.
//! A block's mask is not read, so a block its mask hides in part still
//! protects all of it. The photo shows through a block in a blend mode other
//! than Normal, so such a block is sharpened with it.

use super::*;
use crate::pipeline::effect_lanes::text as lanes;
use crate::pipeline::graphics::{BlendMode, GraphicContent};
use crate::pipeline::{EffectComponent, MaskEffect, MaskEffectSettings, PackContext};

/// Longest side text is drawn at for its coverage; larger text is magnified.
const MAX_TEXT_RASTER_EDGE: f32 = 4096.0;

/// The blocks of an export over its window's rows.
pub(super) struct GraphicsProtection {
    blocks: Vec<ProtectedBlock>,
    /// The window's top-left pixel in the output raster.
    origin: [u32; 2],
}

/// One block placed in the output raster.
struct ProtectedBlock {
    /// Alpha times opacity, row-major.
    alpha: Vec<f32>,
    size: [usize; 2],
    /// The texels the block's extent covers.
    box_texels: [f32; 2],
    /// Centre and size of what the block draws, in output pixels.
    center: [f32; 2],
    extent: [f32; 2],
    cosine: f32,
    sine: f32,
    /// The output rows and columns the block reaches, with a pixel around it.
    rows: [i64; 2],
    columns: [i64; 2],
}

impl GraphicsProtection {
    /// The Text and Image blocks of `request`, if it has any that draw.
    pub(super) fn for_request(request: &ExportRequest<'_>) -> Option<Self> {
        let raster = [
            request.window.raster_width as f32,
            request.window.raster_height as f32,
        ];
        let short_edge = raster[0].min(raster[1]);
        let masks = request.masks;
        let lists = masks
            .masks
            .iter()
            .filter(|mask| mask.enabled)
            .flat_map(|mask| {
                std::iter::once((mask.effect, &mask.effect_settings, true)).chain(
                    mask.effect_components.iter().map(|component| {
                        (component.effect, &component.settings, component.enabled)
                    }),
                )
            })
            .chain(masks.global_effects.iter().map(
                |EffectComponent {
                     effect,
                     settings,
                     enabled,
                 }| (*effect, settings, *enabled),
            ));
        let blocks: Vec<ProtectedBlock> = lists
            .filter(|(effect, settings, enabled)| {
                *enabled
                    && matches!(effect, MaskEffect::Text | MaskEffect::Image)
                    && settings.effect_is_active(*effect)
            })
            .flat_map(|(effect, settings, _)| {
                (0..settings.instance_count(effect)).filter_map(move |instance| {
                    ProtectedBlock::new(settings, effect, instance, raster, short_edge)
                })
            })
            .collect();
        (!blocks.is_empty()).then_some(Self {
            blocks,
            origin: [request.window.left, request.window.top],
        })
    }

    /// Writes into `protect`, one value per pixel of window row `y`, how much
    /// of each pixel the sharpening leaves alone, 0 to 1. Pixels no block
    /// reaches are left as they are. Returns whether a block reaches the row.
    pub(super) fn protect_row(&self, y: u32, protect: &mut [f32]) -> bool {
        let row = i64::from(self.origin[1]) + i64::from(y);
        let left = i64::from(self.origin[0]);
        let mut reached = false;
        for block in &self.blocks {
            if row < block.rows[0] || row > block.rows[1] {
                continue;
            }
            let first = (block.columns[0] - left).max(0);
            let last = (block.columns[1] - left).min(protect.len() as i64 - 1);
            for x in first..=last {
                let column = (left + x) as f32;
                let row = row as f32;
                let covered = [(0.0, 0.0), (-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)]
                    .into_iter()
                    .map(|(dx, dy)| block.alpha_at([column + dx + 0.5, row + dy + 0.5]))
                    .fold(0.0f32, f32::max);
                if covered > 0.0 {
                    let value = &mut protect[x as usize];
                    *value = value.max(covered);
                    reached = true;
                }
            }
        }
        reached
    }
}

impl FinishProtection for GraphicsProtection {
    fn protect_row(&self, y: u32, protect: &mut [f32]) -> bool {
        GraphicsProtection::protect_row(self, y, protect)
    }
}

impl ProtectedBlock {
    /// Instance `instance` of `effect` in an output raster of `raster` pixels.
    fn new(
        settings: &MaskEffectSettings,
        effect: MaskEffect,
        instance: usize,
        raster: [f32; 2],
        short_edge: f32,
    ) -> Option<Self> {
        let content = settings.graphic(effect, instance)?;
        let slot = settings.pack(effect, &PackContext { instance })?;
        let lane = |lane: crate::pipeline::Lane| slot.rows()[lane.index() / 4][lane.index() % 4];
        let opacity = (lane(lanes::OPACITY) / 100.0).clamp(0.0, 1.0);
        let extent = [lane(lanes::EXTENT_W), lane(lanes::EXTENT_H)]
            .map(|percent| percent / 100.0 * short_edge);
        let covers = lane(lanes::BLEND) == BlendMode::Normal.shader_id() as f32;
        if !covers || opacity <= 0.0 || !extent.iter().all(|edge| *edge > 0.0) {
            return None;
        }
        let (alpha, size, box_texels) = match &content {
            GraphicContent::Text(layout) => {
                let unit = layout.size_em();
                let mut em = extent[0] / unit[0].max(f32::MIN_POSITIVE);
                let longest = unit[0].max(unit[1]) * em;
                if longest > MAX_TEXT_RASTER_EDGE {
                    em *= MAX_TEXT_RASTER_EDGE / longest;
                }
                let coverage = layout.rasterize(em);
                let size = [coverage.width() as usize, coverage.height() as usize];
                let alpha = coverage
                    .values()
                    .iter()
                    .map(|value| value * opacity)
                    .collect();
                (alpha, size, unit.map(|edge| edge * em))
            }
            GraphicContent::Image(image) => {
                let pixels = image.pixels().ok()?;
                let size = [image.width() as usize, image.height() as usize];
                let alpha = (0..size[1])
                    .flat_map(|y| pixels.row(y).chunks_exact(4))
                    .map(|pixel| f32::from(pixel[3]) / 255.0 * opacity)
                    .collect();
                (alpha, size, size.map(|edge| edge as f32))
            }
        };
        let angle = lane(lanes::ROTATION).to_radians();
        let (sine, cosine) = angle.sin_cos();
        let shift = lane(lanes::SHIFT) / 100.0 * short_edge;
        let center = [
            lane(lanes::CENTER_X) / 100.0 * raster[0] + shift * cosine,
            lane(lanes::CENTER_Y) / 100.0 * raster[1] + shift * sine,
        ];
        // Half the rotated block's bounding box, and a pixel for the
        // neighbours and the filter.
        let reach = [
            0.5 * (extent[0] * cosine.abs() + extent[1] * sine.abs()) + 2.0,
            0.5 * (extent[0] * sine.abs() + extent[1] * cosine.abs()) + 2.0,
        ];
        Some(Self {
            alpha,
            size,
            box_texels,
            center,
            extent,
            cosine,
            sine,
            rows: [
                (center[1] - reach[1]).floor() as i64,
                (center[1] + reach[1]).ceil() as i64,
            ],
            columns: [
                (center[0] - reach[0]).floor() as i64,
                (center[0] + reach[0]).ceil() as i64,
            ],
        })
    }

    /// The block's alpha at `point` in the output raster: graphic_at in
    /// graphics.wgsl, which draws it.
    fn alpha_at(&self, point: [f32; 2]) -> f32 {
        let offset = [point[0] - self.center[0], point[1] - self.center[1]];
        let local = [
            offset[0] * self.cosine + offset[1] * self.sine,
            -offset[0] * self.sine + offset[1] * self.cosine,
        ];
        let texel = [0, 1]
            .map(|axis| (local[axis] / self.extent[axis] + 0.5) * self.box_texels[axis] - 0.5);
        let base = texel.map(f32::floor);
        let blend = [texel[0] - base[0], texel[1] - base[1]];
        let at = |x: f32, y: f32| -> f32 {
            if x < 0.0 || y < 0.0 || x >= self.size[0] as f32 || y >= self.size[1] as f32 {
                return 0.0;
            }
            self.alpha[y as usize * self.size[0] + x as usize]
        };
        let top = at(base[0], base[1]) * (1.0 - blend[0]) + at(base[0] + 1.0, base[1]) * blend[0];
        let bottom = at(base[0], base[1] + 1.0) * (1.0 - blend[0])
            + at(base[0] + 1.0, base[1] + 1.0) * blend[0];
        top * (1.0 - blend[1]) + bottom * blend[1]
    }
}
