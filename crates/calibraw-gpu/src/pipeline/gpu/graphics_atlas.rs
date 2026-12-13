//! The graphics atlas: the text and images Text and Image draw over the photo
//! (graphics.wgsl), rasterized at the size this pipeline renders them and
//! packed into one texture of the view pass.
//!
//! A block is rasterized at a scale (texels per unit of its
//! `GraphicContent::unit_extent`) rounded up to a step of 2^(1/8), so a
//! render never magnifies it and minifies it by at most 9%, and a slider
//! dragged across a size reuses each raster for a step instead of drawing it
//! again every frame. A block that shrinks keeps its raster until that is
//! [`REUSE_STEPS`] steps too large. An image larger than it is ever drawn at
//! its own size is held at its own size; a raster is never larger than
//! [`MAX_RASTER_EDGE`] a side, and a block drawn larger is magnified. When the
//! rasters do not fit the texture limit together, every one is drawn an octave
//! smaller until they do.
//!
//! Each raster keeps a transparent texel around it ([`GUTTER`]), which the
//! shader's bilinear filter fades the block's edge into. The atlas holds
//! premultiplied linear sRGB ([`GRAPHICS_ATLAS_FORMAT`]); text holds only
//! its coverage, in alpha, as the shader colours it.
//!
//! The atlas belongs to one pipeline and changes only with the slots it
//! draws, whose lanes carry the content and extent (`GraphicContent::lane_key`),
//! so the View part re-renders whenever it changes (output_parts.rs).

use super::{
    allocate_effect_resources, default_texture_view, graphics_atlas_texture_bytes,
    GpuBudgetReservation, MaskData, GRAPHICS_ATLAS_FORMAT,
};
use crate::pipeline::effect_lanes::text as lanes;
use crate::pipeline::graphics::GraphicContent;
use crate::pipeline::lanczos::ImageResampler;
use crate::pipeline::MaskEffect;
use anyhow::{anyhow, Context, Result};
use calibraw_core::color_math::srgb_encode;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Scale steps in a doubling.
const STEPS_PER_OCTAVE: i32 = 8;
/// Steps a held raster may be larger than a block needs before it is drawn
/// again smaller: 41%.
const REUSE_STEPS: i32 = 4;
/// Longest side of one raster, in texels.
const MAX_RASTER_EDGE: u32 = 4096;
/// Transparent texels on each side of a raster.
const GUTTER: u32 = 1;
/// Narrowest atlas, so a few small rasters share rows.
const MIN_ATLAS_WIDTH: u32 = 1024;
/// Octaves the rasters are reduced by at most to fit the texture limit.
const MAX_REDUCTIONS: i32 = 6;

/// What one mask slot draws (`GpuParams::graphics`).
#[derive(Clone, Debug)]
pub(super) struct SlotGraphic {
    pub(super) slot: usize,
    pub(super) content: GraphicContent,
}

/// The scale of a raster.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Scale {
    /// 2^(step / [`STEPS_PER_OCTAVE`]) texels per unit.
    Step(i32),
    /// An image at its own size.
    Native,
}

/// A raster's identity: its content at a scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RasterKey {
    content: u64,
    scale: Scale,
}

/// One block drawn at a scale.
struct Raster {
    /// Texels, without the gutter.
    size: [u32; 2],
    /// The texels the block's extent covers: its size at this scale, which
    /// for text may end inside the last texel.
    box_texels: [f32; 2],
    /// RGBA8, row-major: sRGB-encoded premultiplied linear sRGB.
    texels: Vec<u8>,
}

impl Raster {
    fn new(content: &GraphicContent, scale: Scale) -> Result<Self> {
        match content {
            GraphicContent::Text(layout) => {
                let Scale::Step(step) = scale else {
                    return Err(anyhow!("text has no size of its own"));
                };
                let em = step_scale(step);
                let coverage = layout.rasterize(em);
                let size = [coverage.width(), coverage.height()];
                let texels = coverage
                    .values()
                    .iter()
                    .flat_map(|value| [0, 0, 0, unorm8(*value)])
                    .collect();
                Ok(Self {
                    size,
                    box_texels: layout.size_em().map(|extent| extent * em),
                    texels,
                })
            }
            GraphicContent::Image(image) => {
                let size = match scale {
                    Scale::Native => [image.width(), image.height()],
                    Scale::Step(step) => content
                        .unit_extent()
                        .map(|extent| ((extent * step_scale(step)).round() as u32).max(1)),
                };
                let resampler = ImageResampler::new(image, size[0], size[1])?;
                let width = size[0] as usize;
                let mut texels = vec![0u8; width * size[1] as usize * 4];
                texels
                    .par_chunks_mut(width * 4)
                    .enumerate()
                    .for_each(|(y, row)| {
                        resampler.visit_row(y, 0..width, |x, color, coverage| {
                            let [red, green, blue] =
                                color.map(|channel| unorm8(srgb_encode(channel)));
                            row[x * 4..x * 4 + 4].copy_from_slice(&[
                                red,
                                green,
                                blue,
                                unorm8(coverage),
                            ]);
                        });
                    });
                Ok(Self {
                    size,
                    box_texels: size.map(|edge| edge as f32),
                    texels,
                })
            }
        }
    }
}

fn unorm8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn step_scale(step: i32) -> f32 {
    (step as f32 / STEPS_PER_OCTAVE as f32).exp2()
}

/// The texture the view pass binds at 62 (graphics.wgsl).
pub(super) struct GraphicsAtlasTexture {
    texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    size: [u32; 2],
    _reservation: Option<GpuBudgetReservation>,
}

impl GraphicsAtlasTexture {
    /// A texture of `size` texels; with a budget reservation unless it is the
    /// placeholder.
    pub(super) fn new(
        device: &wgpu::Device,
        size: [u32; 2],
        reservation: Option<GpuBudgetReservation>,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("calibraw graphics atlas"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: GRAPHICS_ATLAS_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[GRAPHICS_ATLAS_FORMAT],
        });
        Self {
            view: default_texture_view(&texture),
            texture,
            size,
            _reservation: reservation,
        }
    }

    fn reserved(device: &wgpu::Device, size: [u32; 2]) -> Result<Self> {
        allocate_effect_resources(
            device,
            "graphics atlas",
            size,
            1,
            0,
            graphics_atlas_texture_bytes(size[0], size[1])?,
            |reservation| Self::new(device, size, Some(reservation)),
        )
    }
}

/// A raster the atlas holds, and its top-left texel inside the gutter.
struct Held {
    raster: Arc<Raster>,
    origin: [u32; 2],
}

/// The rasters a pipeline holds and their texture.
#[derive(Default)]
pub(super) struct GraphicsAtlas {
    texture: Option<GraphicsAtlasTexture>,
    held: HashMap<RasterKey, Held>,
}

impl GraphicsAtlas {
    /// The texture, once rasters were uploaded.
    pub(super) fn texture(&self) -> Option<&GraphicsAtlasTexture> {
        self.texture.as_ref()
    }

    /// Rasterizes and uploads what `graphics` draw, at the scale a frame of
    /// `frame` pixels (the output frame, `effect_output_size`) shows them, and
    /// writes each raster's place into its slot's `ATLAS_*` lanes. Slots whose
    /// block draws nothing keep a zero `ATLAS_W`. Returns whether the texture
    /// was replaced, which the bind groups must follow.
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slots: &mut [MaskData],
        graphics: &[SlotGraphic],
        frame: [f32; 2],
    ) -> Result<bool> {
        let max_edge = device.limits().max_texture_dimension_2d;
        let raster_edge = MAX_RASTER_EDGE
            .min(max_edge.saturating_sub(2 * GUTTER))
            .max(1);
        let short_edge = frame[0].min(frame[1]);
        let mut replaced = false;
        for reduction in 0..=MAX_REDUCTIONS {
            let wanted = self.wanted(slots, graphics, short_edge, raster_edge, reduction);
            if wanted.is_empty() {
                self.held.clear();
                return Ok(self.texture.take().is_some());
            }
            let mut keys: Vec<RasterKey> = wanted.iter().map(|(_, key, _)| *key).collect();
            keys.sort_unstable_by_key(|key| (key.content, scale_order(key.scale)));
            keys.dedup();
            if keys.len() != self.held.len() || keys.iter().any(|key| !self.held.contains_key(key))
            {
                let rasters = self.rasters(&keys, &wanted)?;
                let Some((width, height, origins)) = pack(&rasters, max_edge) else {
                    continue;
                };
                replaced = self.upload(device, queue, &rasters, &origins, [width, height])?;
                self.held = keys
                    .iter()
                    .zip(rasters)
                    .zip(origins)
                    .map(|((key, raster), origin)| (*key, Held { raster, origin }))
                    .collect();
            }
            for (slot, key, _) in &wanted {
                let (Some(held), Some(data)) = (self.held.get(key), slots.get_mut(*slot)) else {
                    continue;
                };
                data.set_lane(lanes::ATLAS_X, held.origin[0] as f32);
                data.set_lane(lanes::ATLAS_Y, held.origin[1] as f32);
                data.set_lane(lanes::ATLAS_W, held.raster.box_texels[0]);
                data.set_lane(lanes::ATLAS_H, held.raster.box_texels[1]);
            }
            return Ok(replaced);
        }
        Err(anyhow!(
            "the text and images do not fit the GPU's largest texture"
        ))
    }

    /// Each drawn slot's raster, `reduction` octaves smaller than it is shown.
    fn wanted<'a>(
        &self,
        slots: &[MaskData],
        graphics: &'a [SlotGraphic],
        short_edge: f32,
        raster_edge: u32,
        reduction: i32,
    ) -> Vec<(usize, RasterKey, &'a GraphicContent)> {
        graphics
            .iter()
            .filter_map(|graphic| {
                let data = slots.get(graphic.slot)?;
                if !(data.applies(MaskEffect::Text) || data.applies(MaskEffect::Image)) {
                    return None;
                }
                let unit = graphic.content.unit_extent();
                let extent = [data.lane(lanes::EXTENT_W), data.lane(lanes::EXTENT_H)];
                // Texels per unit that draw the block at its size on screen.
                let scale = (0..2)
                    .filter(|&axis| unit[axis] > 0.0)
                    .map(|axis| extent[axis] / 100.0 * short_edge / unit[axis])
                    .fold(0.0f32, f32::max);
                if !(scale.is_finite() && scale > 0.0) {
                    return None;
                }
                let longest_unit = unit[0].max(unit[1]);
                let largest = ((raster_edge as f32 / longest_unit).log2() * STEPS_PER_OCTAVE as f32)
                    .floor() as i32;
                let needed = ((scale.log2() * STEPS_PER_OCTAVE as f32 - 1e-3).ceil() as i32)
                    .min(largest)
                    - reduction * STEPS_PER_OCTAVE;
                let content = graphic.content.key();
                let step = self.reused_step(content, needed).unwrap_or(needed);
                let scale = match &graphic.content {
                    GraphicContent::Image(image)
                        if step_scale(step) >= image.width().max(image.height()) as f32
                            && image.width().max(image.height()) <= raster_edge =>
                    {
                        Scale::Native
                    }
                    _ => Scale::Step(step),
                };
                Some((graphic.slot, RasterKey { content, scale }, &graphic.content))
            })
            .collect()
    }

    /// A held step of `content` at most [`REUSE_STEPS`] larger than `needed`.
    fn reused_step(&self, content: u64, needed: i32) -> Option<i32> {
        self.held
            .keys()
            .filter(|key| key.content == content)
            .filter_map(|key| match key.scale {
                Scale::Step(step) => Some(step),
                Scale::Native => None,
            })
            .filter(|step| (needed..=needed + REUSE_STEPS).contains(step))
            .min()
    }

    /// The rasters of `keys`, held ones reused and the others drawn.
    fn rasters(
        &self,
        keys: &[RasterKey],
        wanted: &[(usize, RasterKey, &GraphicContent)],
    ) -> Result<Vec<Arc<Raster>>> {
        keys.par_iter()
            .map(|key| {
                if let Some(held) = self.held.get(key) {
                    return Ok(Arc::clone(&held.raster));
                }
                let content = wanted
                    .iter()
                    .find(|(_, wanted, _)| wanted == key)
                    .map(|(_, _, content)| *content)
                    .context("a raster without content")?;
                Raster::new(content, key.scale).map(Arc::new)
            })
            .collect()
    }

    /// Writes `rasters` at `origins` into a texture of at least `size`,
    /// allocating one when the current one is smaller. Returns whether it was
    /// replaced.
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rasters: &[Arc<Raster>],
        origins: &[[u32; 2]],
        size: [u32; 2],
    ) -> Result<bool> {
        let fits = self
            .texture
            .as_ref()
            .is_some_and(|texture| texture.size[0] >= size[0] && texture.size[1] >= size[1]);
        if !fits {
            // Release the previous texture's reservation first. Rows are
            // allocated in blocks, so a block that grows as a slider is dragged
            // seldom needs another texture.
            self.texture = None;
            self.held.clear();
            let max_edge = device.limits().max_texture_dimension_2d;
            let allocated = [size[0], size[1].next_multiple_of(256).min(max_edge)];
            self.texture = Some(GraphicsAtlasTexture::reserved(device, allocated)?);
        }
        let texture = self
            .texture
            .as_ref()
            .context("the graphics atlas texture")?;
        // The packed region is written whole, so the gutters are transparent
        // whatever an earlier packing left there.
        let row_bytes = size[0] as usize * 4;
        let mut texels = vec![0u8; row_bytes * size[1] as usize];
        for (raster, origin) in rasters.iter().zip(origins) {
            let raster_row = raster.size[0] as usize * 4;
            for (y, source) in raster.texels.chunks_exact(raster_row).enumerate() {
                let start = (origin[1] as usize + y) * row_bytes + origin[0] as usize * 4;
                texels[start..start + raster_row].copy_from_slice(source);
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size[0] * 4),
                rows_per_image: Some(size[1]),
            },
            wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
        );
        Ok(!fits)
    }
}

fn scale_order(scale: Scale) -> i64 {
    match scale {
        Scale::Step(step) => i64::from(step),
        Scale::Native => i64::MAX,
    }
}

/// Places `rasters` in rows, tallest first: the atlas's width and height and
/// each raster's top-left texel inside its gutter, in the order given. `None`
/// when they do not fit `max_edge` a side.
fn pack(rasters: &[Arc<Raster>], max_edge: u32) -> Option<(u32, u32, Vec<[u32; 2]>)> {
    let padded = |raster: &Raster| raster.size.map(|edge| edge + 2 * GUTTER);
    let widest = rasters
        .iter()
        .map(|raster| padded(raster)[0])
        .max()
        .unwrap_or(1);
    let width = widest.max(MIN_ATLAS_WIDTH).min(max_edge);
    if widest > width {
        return None;
    }
    let mut order: Vec<usize> = (0..rasters.len()).collect();
    order.sort_by_key(|&index| std::cmp::Reverse(padded(&rasters[index])[1]));
    let mut origins = vec![[0, 0]; rasters.len()];
    let (mut x, mut y, mut row_height) = (0u32, 0u32, 0u32);
    for index in order {
        let [raster_width, raster_height] = padded(&rasters[index]);
        if x + raster_width > width {
            x = 0;
            y += row_height;
            row_height = 0;
        }
        origins[index] = [x + GUTTER, y + GUTTER];
        x += raster_width;
        row_height = row_height.max(raster_height);
    }
    let height = (y + row_height).max(1);
    (height <= max_edge).then_some((width, height, origins))
}
