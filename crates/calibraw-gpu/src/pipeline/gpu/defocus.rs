//! The GPU side of Lens Blur (`mask_effects/defocus.wgsl`): the textures its
//! passes build, one group of layers per Lens Blur slot, and the passes.
//!
//! - Local: each pixel's surfaces and focus slab sources, which every pass
//!   that sums pixels reads, the sources and slabs of
//!   bins 0 to 2 at their levels of this pipeline's image (one mip per level
//!   from the first bin's, [`defocus_levels`]; the bins share one group of
//!   source layers, each gathered right after its sources), the fill pyramid, the
//!   occupancy flags that let empty blocks skip their gather, and the result
//!   the first Blur stage blends. Every pipeline with a Lens Blur builds them
//!   in its output stage, before the Blur passes.
//! - Map: the sums, sources and slabs of bins 3 to 5 over a grid of the whole
//!   image ([`DEFOCUS_MAP_LONG`] cells along its longer edge, at most one per
//!   pixel, halved per bin) and the fill's coarser levels. The pass uniforms
//!   tell the shader the grid of the map a pipeline binds.
//!
//! The Draft tier ([`RenderTier`]), while a control is dragged, gathers every
//! local bin one level coarser and builds the map at half its grid: about a
//! sixteenth of the taps for each, with rims one coarser texel wide. A
//! pipeline reallocates its textures when its tier changes. Final, which
//! exports always render, is unchanged. A pipeline that renders the whole image
//!   builds it whenever a Lens Blur reaches those bins, so a zoomed view can
//!   share it ([`EffectInputs::share_defocus_map`]); an export builds it once
//!   in a prepass over its tiles ([`RawGpuPipeline::begin_export_defocus`]).
//!
//! Both are allocated when a Lens Blur first renders, each with a budget
//! reservation of its own, so pipelines whose edits hold none reserve
//! nothing. Until then the passes bind placeholders, which the shader never
//! reads: the first Blur stage ignores a result of another size.

use super::styled_glow::{full_image_grid, mip_levels, mip_size, texture_bytes, LevelTexture};
use super::*;
use crate::pipeline::effect_lanes::defocus::RADIUS;
use crate::pipeline::{EffectReach, NativeRect, COLOR_MIXER_SUPPORT};

/// The programs of Lens Blur's passes, in the order the pass plan places them.
pub(super) const DEFOCUS_PASSES: usize = 8;
pub(super) const DEFOCUS_ENTRIES: [&str; DEFOCUS_PASSES] = [
    "prepare_defocus",
    "build_defocus_sources",
    "gather_defocus",
    "build_defocus_fill",
    "halve_defocus_fill",
    "composite_defocus",
    "accumulate_defocus_map",
    "resolve_defocus_map",
];
const PREPARE: usize = 0;
const SOURCES: usize = 1;
const GATHER: usize = 2;
const FILL: usize = 3;
const HALVE: usize = 4;
const COMPOSITE: usize = 5;
const MAP_ACCUMULATE: usize = 6;
const MAP_RESOLVE: usize = 7;

pub(super) const DEFOCUS_LAYOUT_LABELS: [&str; DEFOCUS_PASSES] = [
    "bgl Lens Blur focus sources",
    "bgl Lens Blur bin sources",
    "bgl Lens Blur gather",
    "bgl Lens Blur fill",
    "bgl Lens Blur fill level",
    "bgl Lens Blur composite",
    "bgl Lens Blur map accumulation",
    "bgl Lens Blur map resolve",
];

/// The focus slab's largest radius ρ0 in shorter edges
/// (`DEFOCUS_FOCUS_RADIUS` in defocus.wgsl); bin b starts at ρ0·2^b.
pub(super) const DEFOCUS_FOCUS_RADIUS: f32 = 1.0 / 512.0;
/// Bins gathered from a pipeline's own pixels; the next three are the map's.
pub(super) const LOCAL_BINS: usize = 3;
const MAP_BINS: u32 = 3;
/// Octaves over which a bin's edge fades (`DEFOCUS_BIN_SOFTNESS`).
const BIN_SOFTNESS: f32 = 0.1;
/// A bin's widest radius in its starting radius (`DEFOCUS_BIN_REACH`).
const BIN_REACH: f32 = 2.144;
/// Cells of the map along the image's longer edge for bin 3 in the Final
/// tier ([`defocus_map_long`]; the pass uniforms tell the shader).
const DEFOCUS_MAP_LONG: u32 = 768;
/// The widest surroundings a source is compared with, in shorter edges
/// (`DEFOCUS_SURROUND_LIMIT`).
pub(super) const SURROUND_LIMIT: f32 = 0.007_812_5;
/// Edge of a bin's occupancy blocks, in texels at its level
/// (`DEFOCUS_BIN_BLOCK`).
pub(super) const BIN_BLOCK: u32 = 8;
/// How much coarser the Draft tier gathers, in octaves: each local bin's
/// level and the map's grid.
const DRAFT_OCTAVES: u32 = 1;
/// The map's slab mip of each map bin (`defocus_map_slab_mip`): bins 4 and
/// 5 are written at twice their sources' resolution, so their rims, one
/// source texel wide, are drawn smoothly.
const MAP_SLAB_MIPS: [u32; MAP_BINS as usize] = [0, 0, 1];
/// Layers per slot of what `prepare_defocus` writes per pixel
/// (`DEFOCUS_PIXEL_LAYERS`).
pub(super) const PIXEL_LAYERS: u32 = 4;
pub(super) const SOURCE_LAYERS: u32 = 5;
pub(super) const SLAB_LAYERS: u32 = 10;
/// Vectors of a map cell's sums (`DEFOCUS_CELL_VECTORS`).
pub(super) const CELL_VECTORS: u64 = 5;
const CELL_BYTES: u64 = 16;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Whether `mask` is an active Lens Blur slot, which takes layers.
pub(super) fn is_defocus(mask: &MaskData) -> bool {
    mask.applies(MaskEffect::Defocus)
}

/// Whether the Lens Blur slot `mask` reaches the map's bins on an image of
/// `aspect` (longer over shorter edge): its largest radius, in shorter edges,
/// reaches past bin 2's soft edge.
pub(super) fn defocus_reaches_map(mask: &MaskData, aspect: f32) -> bool {
    let first_map_bin = DEFOCUS_FOCUS_RADIUS * (LOCAL_BINS as f32 - BIN_SOFTNESS).exp2();
    mask.lane(RADIUS) * aspect > first_map_bin
}

/// The pipeline level of each local bin for an image whose shorter edge is
/// `short` pixels, in `tier`: in Final the level whose texel is a quarter of
/// bin 0's starting radius and an eighth of the others', so every bin spans
/// about 4 to 17 texels, in Draft one level above (`defocus_local_level` in
/// defocus.wgsl reads them from the pass uniforms, so they are decided here
/// once).
pub(super) fn defocus_levels(short: u32, tier: RenderTier) -> [u32; LOCAL_BINS] {
    std::array::from_fn(|bin| {
        let start = DEFOCUS_FOCUS_RADIUS * (1u32 << bin) as f32 * short.max(1) as f32;
        let texel = start / if bin == 0 { 4.0 } else { 8.0 };
        let level = texel.log2().round().max(0.0) as u32;
        match tier {
            RenderTier::Final => level,
            RenderTier::Draft => level + DRAFT_OCTAVES,
        }
    })
}

/// The mips of the local textures from the first bin's level: through the
/// last bin's and the fill's, which reaches past bin 2's widest radius.
fn local_mips(short: u32, levels: [u32; LOCAL_BINS]) -> u32 {
    let widest = DEFOCUS_FOCUS_RADIUS * 4.0 * BIN_REACH * short.max(1) as f32;
    let fill_top = (widest.max(1.0).log2().ceil() as u32 + 1).max(levels[2]);
    fill_top - levels[0] + 1
}

/// The mips of the local sources: through the last bin's level, the only
/// ones written (the fill pyramid above is in the slabs).
fn source_mips(levels: [u32; LOCAL_BINS]) -> u32 {
    levels[LOCAL_BINS - 1] - levels[0] + 1
}

/// The first mip's size of a local texture of `mips` levels from level
/// `first` over an image side of `side` pixels: every mip must hold the
/// texels of its full-image grid the image touches at any tile origin, one
/// more than the image's extent, and the sizes must halve exactly.
fn local_side(side: u32, first: u32, mips: u32) -> u32 {
    let unit = 1 << (mips - 1);
    unit * (side.div_ceil(1 << (first + mips - 1)) + 1)
}

/// The map's cells along the longer edge for bin 3: [`DEFOCUS_MAP_LONG`],
/// at most one per pixel, since a finer cell may hold no pixel's centre and
/// the empty cells would show as a lattice in small whole-image renders;
/// half as many in the Draft tier.
fn defocus_map_long(params: &GpuParams) -> u32 {
    let full = params.camera.full_width.max(params.camera.full_height);
    let long = full.clamp(1, DEFOCUS_MAP_LONG);
    match params.render_tier() {
        RenderTier::Final => long,
        RenderTier::Draft => (long >> DRAFT_OCTAVES).max(1),
    }
}

/// The map's grid for bin 3 (`defocus_map_grid` in defocus.wgsl), with
/// [`defocus_map_long`] cells along the longer edge.
fn defocus_map_grid(params: &GpuParams) -> [u32; 2] {
    let full = [params.camera.full_width, params.camera.full_height];
    full_image_grid(full, defocus_map_long(params))
}

/// Pixels past a tile's core that adding it to the map reads
/// (`accumulate_defocus_map`): the surroundings' taps, at most
/// [`SURROUND_LIMIT`] around the centre of a cell the core shares.
fn map_accumulation_reach(params: &GpuParams) -> u32 {
    let full = [params.camera.full_width, params.camera.full_height];
    let short = full[0].min(full[1]).max(1) as f32;
    let widest = mip_size(defocus_map_grid(params), MAP_BINS - 1);
    let cell = [0, 1]
        .map(|axis| full[axis].div_ceil(widest[axis].max(1)))
        .into_iter()
        .max()
        .unwrap_or(0);
    // One pixel more for the taps' and the cells' rounding.
    cell.div_ceil(2) + (SURROUND_LIMIT * short).ceil() as u32 + 1
}

/// Blocks of occupancy flags per region (`defocus_occupancy_region`).
fn occupancy_blocks([width, height]: [u32; 2]) -> u64 {
    u64::from(width.div_ceil(8) + 1) * u64::from(height.div_ceil(8) + 1)
}

/// A pass's uniforms (`DefocusPass` in defocus.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct DefocusPassUniform {
    pub(super) bin: u32,
    pub(super) mip: u32,
    pub(super) map_ready: u32,
    /// The bound map's cells along the longer edge for bin 3.
    pub(super) map_long: u32,
    pub(super) levels: [u32; 4],
    /// The first texels a local bin's gather and sources cover, and the first
    /// pixels the composite covers ([`DispatchSpan::origin`]).
    pub(super) gather_origin: [u32; 2],
    pub(super) composite_origin: [u32; 2],
    pub(super) sources_origin: [u32; 2],
    pub(super) padding: [u32; 2],
}

/// The pixels of a pipeline's image whose Lens Blur and Blur stages a render
/// reads, or without a blur the scene tone passes' result: Lens Blur's
/// composite, and what that reads, then cover them ([`DefocusSpans`]), and so
/// do the Blur stages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DefocusRead {
    /// All of them.
    Image,
    /// From `min` to `max`, exclusive. The rest of the slabs and the result
    /// keep what an earlier render left there, which the render must not read.
    Pixels { min: [u32; 2], max: [u32; 2] },
}

impl DefocusRead {
    /// What an export tile's Glow map pass (`accumulate_export_styled_glow_tile`)
    /// reads of Lens Blur: the tile's core, its tone histogram bounds, which
    /// alone the map adds up (`accumulate_styled_glow_map`), widened by how far
    /// the Blur stages after the first read around a pixel (blur.wgsl), as
    /// they run between Lens Blur and the map. The first stage reads Lens
    /// Blur's result at its own pixel only. The same around `kept`, a
    /// tile-local `[x, y, width, height]` of the creative pass's input the
    /// export keeps from this pass.
    pub(super) fn for_styled_glow_map(params: &GpuParams, kept: Option<[u32; 4]>) -> Self {
        let read = Self::around(params, params.camera.tone_histogram_bounds, 0);
        let (Self::Pixels { min, max }, Some([x, y, width, height])) = (read, kept) else {
            return read;
        };
        let blur = blur_stage_reach(params);
        let size = [params.camera.width, params.camera.height];
        let [first, last] = [[x, y], [x + width, y + height]];
        Self::Pixels {
            min: [0, 1].map(|axis| min[axis].min(first[axis].saturating_sub(blur))),
            max: [0, 1].map(|axis| max[axis].max((last[axis] + blur).min(size[axis]))),
        }
    }

    /// Its pixels as a tile-local `[x, y, width, height]`; `None` for all.
    pub(super) fn rect(self) -> Option<[u32; 4]> {
        match self {
            Self::Image => None,
            Self::Pixels { min, max } => Some([
                min[0],
                min[1],
                max[0].saturating_sub(min[0]),
                max[1].saturating_sub(min[1]),
            ]),
        }
    }

    /// Final tiles only read back `region` in full-image coordinates. Glow's
    /// far pyramid comes from the full-image prepass. Its near pyramid and
    /// the creative slots sample the same post-Blur image, then the view
    /// transform samples their result.
    pub(super) fn for_export_region(params: &GpuParams, region: NativeRect) -> Self {
        if params.renders_whole_image() {
            return Self::Image;
        }
        Self::around(
            params,
            [region.x, region.y, region.right(), region.bottom()],
            creative_input_reach(params),
        )
    }

    fn around(params: &GpuParams, bounds: [u32; 4], downstream: u32) -> Self {
        let camera = &params.camera;
        let origin = [
            i64::from(camera.tile_origin_x),
            i64::from(camera.tile_origin_y),
        ];
        let size = [i64::from(camera.width), i64::from(camera.height)];
        let bounds = bounds.map(i64::from);
        let reach = i64::from(blur_stage_reach(params) + downstream);
        let local = |axis: usize, global: i64, widen: i64| {
            (global - origin[axis] + widen).clamp(0, size[axis]) as u32
        };
        Self::Pixels {
            min: [0, 1].map(|axis| local(axis, bounds[axis], -reach)),
            max: [0, 1].map(|axis| local(axis, bounds[axis + 2], reach)),
        }
    }
}

/// How far the Blur stages after the first read around a pixel (blur.wgsl).
fn blur_stage_reach(params: &GpuParams) -> u32 {
    if params.needs_progressive_blur_passes() {
        MaskEffect::Blur
            .reach()
            .group()
            .map_or(0, |(_, pixels)| pixels)
    } else {
        0
    }
}

/// How far around the pixels it returns an export tile reads the creative
/// pass's input: the creative slots' and the Glow's reach, then the view
/// transform's.
pub(super) fn creative_input_reach(params: &GpuParams) -> u32 {
    let mut creative = 0;
    for effect in params
        .mask_slots()
        .iter()
        .filter_map(MaskData::active_effect)
    {
        match effect.reach() {
            EffectReach::Creative(pixels) | EffectReach::Glow(pixels) => {
                creative = creative.max(pixels);
            }
            // These passes precede Lens Blur or read its input. The first
            // Blur pass blends Lens Blur only at the current pixel.
            EffectReach::CaptureSharpening(_)
            | EffectReach::SceneEffects(_)
            | EffectReach::MaskBlur(_)
            | EffectReach::FocusBlur(_)
            | EffectReach::Pixel => {}
        }
    }
    creative + COLOR_MIXER_SUPPORT
}

/// A dispatch over part of a texture: from `origin`, a whole workgroup's
/// first texel, over `texels`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DispatchSpan {
    origin: [u32; 2],
    texels: [u32; 2],
}

impl DispatchSpan {
    /// The workgroups that cover texels `min` up to `max`, exclusive.
    fn covering(min: [u32; 2], max: [u32; 2]) -> Self {
        let origin = min.map(|texel| texel - texel % WORKGROUP_EDGE);
        Self {
            origin,
            texels: [0, 1].map(|axis| {
                if max[axis] > min[axis] {
                    max[axis] - origin[axis]
                } else {
                    0
                }
            }),
        }
    }

    /// The texels, of `size`, in the blocks of `block` texels the span's
    /// workgroups lie in and in the `around` blocks on every side; `block` is
    /// a multiple of a workgroup's edge. Nothing for an empty span.
    fn around_blocks(self, block: u32, around: u32, size: [u32; 2]) -> Self {
        if self.texels.contains(&0) {
            return self;
        }
        let first = [0, 1].map(|axis| {
            (self.origin[axis] / block)
                .saturating_sub(around)
                .saturating_mul(block)
                .min(size[axis])
        });
        let last = [0, 1].map(|axis| {
            // A workgroup is dispatched whole.
            let end = (self.origin[axis] + self.texels[axis]).next_multiple_of(WORKGROUP_EDGE);
            (end.div_ceil(block) + around)
                .saturating_mul(block)
                .min(size[axis])
        });
        Self::covering(first, last)
    }
}

/// What a render's local passes cover for a [`DefocusRead::Pixels`]: the
/// composite its pixels, the gathers what the composite samples, and the bins'
/// sources what those read, whole occupancy blocks of them. The fill covers its
/// whole textures: its widest texels reach as far as a tile's halo. So do the
/// pixels' surfaces, which the fill reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DefocusSpans {
    sources: [DispatchSpan; LOCAL_BINS],
    gathers: [DispatchSpan; LOCAL_BINS],
    composite: DispatchSpan,
}

impl DefocusSpans {
    /// The texels `dispatch` covers.
    fn texels(spans: Option<&Self>, dispatch: &DefocusDispatch) -> [u32; 2] {
        match (spans, dispatch.covers) {
            (Some(spans), Covers::Sources(bin)) => spans.sources[bin].texels,
            (Some(spans), Covers::Gather(bin)) => spans.gathers[bin].texels,
            (Some(spans), Covers::Composite) => spans.composite.texels,
            _ => dispatch.texels,
        }
    }
}

fn uniform_buffer(device: &wgpu::Device, label: &str) -> wgpu::Buffer {
    create_gpu_buffer(
        device,
        label,
        std::mem::size_of::<DefocusPassUniform>() as u64,
        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    )
}

/// What the local passes build over this pipeline's image.
pub(super) struct DefocusLocal {
    /// What `prepare_defocus` writes per pixel ([`PIXEL_LAYERS`]).
    pixels: LevelTexture,
    sources: LevelTexture,
    slabs: LevelTexture,
    result: LevelTexture,
    occupancy: wgpu::Buffer,
    /// A pass's uniforms: the bins' (also the fill's first level, prepare's
    /// and composite's), then each fill mip's from mip 1.
    bin_uniforms: [wgpu::Buffer; LOCAL_BINS],
    fill_uniforms: Vec<wgpu::Buffer>,
    image: [u32; 2],
    short: u32,
    levels: [u32; LOCAL_BINS],
    layers: u32,
    _reservation: Option<GpuBudgetReservation>,
}

impl DefocusLocal {
    fn build(
        device: &wgpu::Device,
        image: [u32; 2],
        short: u32,
        levels: [u32; LOCAL_BINS],
        layers: u32,
        reservation: Option<GpuBudgetReservation>,
    ) -> Self {
        let mips = local_mips(short, levels);
        let size = Self::level_size(image, levels, mips);
        Self {
            pixels: LevelTexture::new(
                device,
                image,
                1,
                PIXEL_LAYERS * layers,
                "calibraw Lens Blur pixels",
            ),
            sources: LevelTexture::new(
                device,
                size,
                source_mips(levels),
                layers * SOURCE_LAYERS,
                "calibraw Lens Blur sources",
            ),
            slabs: LevelTexture::new(
                device,
                size,
                mips,
                layers * SLAB_LAYERS,
                "calibraw Lens Blur slabs",
            ),
            result: LevelTexture::new(device, image, 1, layers, "calibraw Lens Blur result"),
            occupancy: create_gpu_buffer(
                device,
                "calibraw Lens Blur occupancy",
                Self::occupancy_bytes(image, layers),
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            bin_uniforms: std::array::from_fn(|_| {
                uniform_buffer(device, "calibraw Lens Blur bin pass")
            }),
            fill_uniforms: (1..mips)
                .map(|_| uniform_buffer(device, "calibraw Lens Blur fill pass"))
                .collect(),
            image,
            short,
            levels,
            layers,
            _reservation: reservation,
        }
    }

    fn level_size(image: [u32; 2], levels: [u32; LOCAL_BINS], mips: u32) -> [u32; 2] {
        image.map(|side| local_side(side, levels[0], mips))
    }

    fn occupancy_bytes(image: [u32; 2], layers: u32) -> u64 {
        occupancy_blocks(image) * 4 * u64::from(layers) * 4
    }

    /// Never read: the first Blur stage ignores a result of another size.
    fn placeholder(device: &wgpu::Device) -> Self {
        Self::build(
            device,
            [1, 1],
            1,
            defocus_levels(1, RenderTier::Final),
            1,
            None,
        )
    }

    /// Textures for `layers` Lens Blur slots over an image of `image`
    /// pixels whose full image's shorter edge is `short` pixels, gathered at
    /// `levels`.
    fn reserved(
        device: &wgpu::Device,
        image: [u32; 2],
        short: u32,
        levels: [u32; LOCAL_BINS],
        layers: u32,
    ) -> Result<Self> {
        let mips = local_mips(short, levels);
        let size = Self::level_size(image, levels, mips);
        let occupancy = Self::occupancy_bytes(image, layers);
        let bytes = texture_bytes(image, 1, PIXEL_LAYERS * layers)
            + texture_bytes(size, source_mips(levels), layers * SOURCE_LAYERS)
            + texture_bytes(size, mips, layers * SLAB_LAYERS)
            + texture_bytes(image, 1, layers)
            + occupancy;
        allocate_effect_resources(
            device,
            "Lens Blur textures",
            [size[0].max(image[0]), size[1].max(image[1])],
            layers * SLAB_LAYERS.max(SOURCE_LAYERS).max(PIXEL_LAYERS),
            occupancy,
            bytes,
            |reservation| Self::build(device, image, short, levels, layers, Some(reservation)),
        )
    }

    fn fits(&self, image: [u32; 2], short: u32, levels: [u32; LOCAL_BINS], layers: u32) -> bool {
        self.image == image && self.short == short && self.levels == levels && self.layers >= layers
    }

    fn mips(&self) -> u32 {
        self.slabs.levels.len() as u32
    }
}

/// The full-image map of bins 3 to 5 and the fill's coarse levels.
pub(super) struct DefocusMap {
    cells: wgpu::Buffer,
    sources: LevelTexture,
    slabs: LevelTexture,
    /// Each map bin's pass uniforms, then each fill mip's from mip 1.
    bin_uniforms: Vec<wgpu::Buffer>,
    fill_uniforms: Vec<wgpu::Buffer>,
    grid: [u32; 2],
    layers: u32,
    /// Bumped each time the owner builds the map, which pipelines sharing it
    /// then read anew (`output_parts`).
    revision: BuildRevision,
    _reservation: Option<GpuBudgetReservation>,
}

impl DefocusMap {
    fn build(
        device: &wgpu::Device,
        grid: [u32; 2],
        layers: u32,
        reservation: Option<GpuBudgetReservation>,
    ) -> Self {
        let bin_uniforms = (0..MAP_BINS)
            .map(|bin| {
                create_initialized_buffer(
                    device,
                    "calibraw Lens Blur map pass",
                    bytemuck::bytes_of(&DefocusPassUniform {
                        bin: LOCAL_BINS as u32 + bin,
                        mip: MAP_SLAB_MIPS[bin as usize],
                        map_long: Self::long_of(grid),
                        ..Default::default()
                    }),
                    wgpu::BufferUsages::UNIFORM,
                )
            })
            .collect();
        let mips = mip_levels(grid);
        let fill_uniforms = (1..mips)
            .map(|mip| {
                create_initialized_buffer(
                    device,
                    "calibraw Lens Blur map fill pass",
                    bytemuck::bytes_of(&DefocusPassUniform {
                        bin: LOCAL_BINS as u32,
                        mip,
                        map_long: Self::long_of(grid),
                        ..Default::default()
                    }),
                    wgpu::BufferUsages::UNIFORM,
                )
            })
            .collect();
        Self {
            cells: create_gpu_buffer(
                device,
                "calibraw Lens Blur map sums",
                Self::cells_bytes(grid, layers).max(CELL_BYTES),
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            sources: LevelTexture::new(
                device,
                grid,
                MAP_BINS.min(mips),
                layers * LOCAL_BINS as u32 * SOURCE_LAYERS,
                "calibraw Lens Blur map sources",
            ),
            slabs: LevelTexture::new(
                device,
                grid,
                mips,
                layers * SLAB_LAYERS,
                "calibraw Lens Blur map slabs",
            ),
            bin_uniforms,
            fill_uniforms,
            grid,
            layers,
            revision: BuildRevision::new(),
            _reservation: reservation,
        }
    }

    /// The bytes of the sums: per slot each map bin's cells at its grid,
    /// then the fill's at bin 3's (`defocus_cells_per_slot`).
    fn cells_bytes(grid: [u32; 2], layers: u32) -> u64 {
        let cells: u64 = (0..MAP_BINS)
            .map(|bin| {
                let [width, height] = mip_size(grid, bin);
                u64::from(width) * u64::from(height) * CELL_VECTORS
            })
            .sum::<u64>()
            + u64::from(grid[0]) * u64::from(grid[1]);
        cells * CELL_BYTES * u64::from(layers)
    }

    /// Never read: the composite is told no map is built.
    fn placeholder(device: &wgpu::Device) -> Self {
        Self::build(device, [2, 2], 1, None)
    }

    fn reserved(device: &wgpu::Device, grid: [u32; 2], layers: u32) -> Result<Self> {
        let mips = mip_levels(grid);
        let cells = Self::cells_bytes(grid, layers);
        let bytes = cells
            + texture_bytes(
                grid,
                MAP_BINS.min(mips),
                layers * LOCAL_BINS as u32 * SOURCE_LAYERS,
            )
            + texture_bytes(grid, mips, layers * SLAB_LAYERS);
        allocate_effect_resources(
            device,
            "Lens Blur full-image map",
            grid,
            layers * (LOCAL_BINS as u32 * SOURCE_LAYERS).max(SLAB_LAYERS),
            cells,
            bytes,
            |reservation| Self::build(device, grid, layers, Some(reservation)),
        )
    }

    fn fits(&self, grid: [u32; 2], layers: u32) -> bool {
        self.grid == grid && self.layers >= layers
    }

    /// The cells along the longer edge of a grid for bin 3, as
    /// `full_image_grid` made it.
    fn long_of(grid: [u32; 2]) -> u32 {
        grid[0].max(grid[1])
    }
}

/// One dispatch of a Lens Blur pass: its program, bind group and the texels
/// it covers per slot, all of them or a [`DefocusSpans`]' span.
#[derive(Clone)]
pub(super) struct DefocusDispatch {
    program: usize,
    bind_group: wgpu::BindGroup,
    texels: [u32; 2],
    covers: Covers,
    /// Per-bin cost variant for `gather_defocus` so empty bins do not skew
    /// timing estimates of occupied bins.
    cost_variant: u64,
}

/// Which span of [`DefocusSpans`] a dispatch covers when a render reads only
/// part of the result.
#[derive(Clone, Copy, Debug)]
enum Covers {
    All,
    Sources(usize),
    Gather(usize),
    Composite,
}

/// The dispatches of Lens Blur's passes over the bound textures.
#[derive(Clone)]
pub(super) struct DefocusBindGroups {
    /// The pixels' surfaces, which the map's accumulation and the local
    /// passes read.
    pixels: DefocusDispatch,
    /// The local passes in order: each bin's sources and gather, the fill and
    /// its levels, the composite.
    local: Vec<DefocusDispatch>,
    /// Map accumulation per bin, then its resolve per bin, gathers and fill
    /// levels.
    map_accumulate: Vec<DefocusDispatch>,
    map_levels: Vec<DefocusDispatch>,
    occupancy: wgpu::Buffer,
    map_cells: wgpu::Buffer,
    /// The view the first Blur stage reads.
    pub(super) result: wgpu::TextureView,
}

impl DefocusBindGroups {
    /// The bind group of `program`'s first dispatch, which the pass list
    /// records (`InputBoundPass::Defocus`).
    pub(super) fn first(&self, program: usize) -> &wgpu::BindGroup {
        &std::iter::once(&self.pixels)
            .chain(&self.local)
            .chain(&self.map_accumulate)
            .chain(&self.map_levels)
            .find(|dispatch| dispatch.program == program)
            .unwrap_or(&self.local[0])
            .bind_group
    }
}

/// What Lens Blur's passes bind besides its textures.
pub(super) struct DefocusSources<'a> {
    pub(super) layouts: &'a [wgpu::BindGroupLayout; DEFOCUS_PASSES],
    pub(super) camera_uniforms: &'a wgpu::Buffer,
    pub(super) mask_data: &'a wgpu::Buffer,
    pub(super) profile: &'a wgpu::Buffer,
    pub(super) scene: &'a wgpu::TextureView,
    /// The first Blur stage's input.
    pub(super) tex1: &'a wgpu::TextureView,
    pub(super) mask: &'a wgpu::TextureView,
    pub(super) mask_sampler: &'a wgpu::Sampler,
    pub(super) scene_bake_uniforms: &'a wgpu::Buffer,
    pub(super) scene_bake_layers: &'a wgpu::TextureView,
    pub(super) scene_working_image: &'a wgpu::TextureView,
}

impl DefocusSources<'_> {
    fn bind_groups(
        &self,
        device: &wgpu::Device,
        local: &DefocusLocal,
        map: &DefocusMap,
    ) -> DefocusBindGroups {
        // The passes that sum the pixels' surfaces.
        let sums = |program: usize, label: &str, extra: &[wgpu::BindGroupEntry<'_>]| {
            let mut entries = vec![
                buffer_binding(0, self.camera_uniforms),
                texture_binding(24, self.tex1),
                buffer_binding(33, self.mask_data),
                texture_binding(125, &local.pixels.all),
            ];
            entries.extend_from_slice(extra);
            create_bind_group(device, label, &self.layouts[program], &entries)
        };
        let gather = |label: &str,
                      sources: &wgpu::TextureView,
                      out: &wgpu::TextureView,
                      uniform: &wgpu::Buffer,
                      occupancy: &wgpu::Buffer| {
            create_bind_group(
                device,
                label,
                &self.layouts[GATHER],
                &[
                    buffer_binding(0, self.camera_uniforms),
                    buffer_binding(33, self.mask_data),
                    texture_binding(127, sources),
                    texture_binding(130, out),
                    buffer_binding(131, uniform),
                    buffer_binding(132, occupancy),
                ],
            )
        };
        let halve = |label: &str,
                     parent: &wgpu::TextureView,
                     out: &wgpu::TextureView,
                     uniform: &wgpu::Buffer| {
            create_bind_group(
                device,
                label,
                &self.layouts[HALVE],
                &[
                    buffer_binding(0, self.camera_uniforms),
                    buffer_binding(33, self.mask_data),
                    texture_binding(129, parent),
                    texture_binding(130, out),
                    buffer_binding(131, uniform),
                ],
            )
        };
        let image = local.image;
        let level_texels = |level: u32| mip_size(local.slabs_size(), level - local.levels[0]);

        let pixels = DefocusDispatch {
            program: PREPARE,
            bind_group: create_bind_group(
                device,
                "bg Lens Blur pixels",
                &self.layouts[PREPARE],
                &[
                    buffer_binding(0, self.camera_uniforms),
                    texture_binding(11, self.scene),
                    buffer_binding(20, self.profile),
                    texture_binding(24, self.tex1),
                    texture_binding(27, self.mask),
                    sampler_binding(28, self.mask_sampler),
                    buffer_binding(33, self.mask_data),
                    buffer_binding(85, self.scene_bake_uniforms),
                    texture_binding(113, self.scene_bake_layers),
                    texture_binding(117, self.scene_working_image),
                    texture_binding(126, &local.pixels.levels[0]),
                    buffer_binding(131, &local.bin_uniforms[0]),
                    buffer_binding(132, &local.occupancy),
                ],
            ),
            texels: image,
            covers: Covers::All,
            cost_variant: 0,
        };
        let mut local_dispatches = Vec::new();
        // Each bin's gather right after its sources: the bins share their
        // slot's source layers (`build_defocus_sources`).
        for bin in 0..LOCAL_BINS {
            let mip = (local.levels[bin] - local.levels[0]) as usize;
            local_dispatches.push(DefocusDispatch {
                program: SOURCES,
                bind_group: sums(
                    SOURCES,
                    "bg Lens Blur bin sources",
                    &[
                        texture_binding(128, &local.sources.levels[mip]),
                        buffer_binding(131, &local.bin_uniforms[bin]),
                        buffer_binding(132, &local.occupancy),
                    ],
                ),
                texels: level_texels(local.levels[bin]),
                covers: Covers::Sources(bin),
                cost_variant: 0,
            });
            local_dispatches.push(DefocusDispatch {
                program: GATHER,
                bind_group: gather(
                    "bg Lens Blur gather",
                    &local.sources.all,
                    &local.slabs.levels[mip],
                    &local.bin_uniforms[bin],
                    &local.occupancy,
                ),
                texels: level_texels(local.levels[bin]),
                covers: Covers::Gather(bin),
                cost_variant: bin as u64,
            });
        }
        local_dispatches.push(DefocusDispatch {
            program: FILL,
            bind_group: sums(
                FILL,
                "bg Lens Blur fill",
                &[
                    texture_binding(130, &local.slabs.levels[0]),
                    buffer_binding(131, &local.bin_uniforms[0]),
                ],
            ),
            texels: level_texels(local.levels[0]),
            covers: Covers::All,
            cost_variant: 0,
        });
        for mip in 1..local.mips() as usize {
            local_dispatches.push(DefocusDispatch {
                program: HALVE,
                bind_group: halve(
                    "bg Lens Blur fill level",
                    &local.slabs.levels[mip - 1],
                    &local.slabs.levels[mip],
                    &local.fill_uniforms[mip - 1],
                ),
                texels: mip_size(local.slabs_size(), mip as u32),
                covers: Covers::All,
                cost_variant: 0,
            });
        }
        local_dispatches.push(DefocusDispatch {
            program: COMPOSITE,
            bind_group: create_bind_group(
                device,
                "bg Lens Blur composite",
                &self.layouts[COMPOSITE],
                &[
                    buffer_binding(0, self.camera_uniforms),
                    sampler_binding(28, self.mask_sampler),
                    buffer_binding(33, self.mask_data),
                    texture_binding(125, &local.pixels.all),
                    texture_binding(129, &local.slabs.all),
                    buffer_binding(131, &local.bin_uniforms[0]),
                    buffer_binding(132, &local.occupancy),
                    texture_binding(133, &map.slabs.all),
                    texture_binding(135, &local.result.levels[0]),
                ],
            ),
            texels: image,
            covers: Covers::Composite,
            cost_variant: 0,
        });

        let map_accumulate = (0..MAP_BINS as usize)
            .map(|bin| DefocusDispatch {
                program: MAP_ACCUMULATE,
                bind_group: sums(
                    MAP_ACCUMULATE,
                    "bg Lens Blur map accumulation",
                    &[
                        buffer_binding(131, &map.bin_uniforms[bin]),
                        buffer_binding(134, &map.cells),
                    ],
                ),
                texels: mip_size(map.grid, bin as u32),
                covers: Covers::All,
                cost_variant: 0,
            })
            .collect();
        let mut map_levels: Vec<DefocusDispatch> = (0..MAP_BINS as usize)
            .map(|bin| DefocusDispatch {
                program: MAP_RESOLVE,
                bind_group: create_bind_group(
                    device,
                    "bg Lens Blur map resolve",
                    &self.layouts[MAP_RESOLVE],
                    &[
                        buffer_binding(0, self.camera_uniforms),
                        buffer_binding(33, self.mask_data),
                        texture_binding(
                            128,
                            &map.sources.levels[bin.min(map.sources.levels.len() - 1)],
                        ),
                        texture_binding(130, &map.slabs.levels[0]),
                        buffer_binding(131, &map.bin_uniforms[bin]),
                        buffer_binding(134, &map.cells),
                    ],
                ),
                texels: mip_size(map.grid, bin as u32),
                covers: Covers::All,
                cost_variant: 0,
            })
            .collect();
        for (bin, &slab_mip) in MAP_SLAB_MIPS.iter().enumerate() {
            let mip = (slab_mip as usize).min(map.slabs.levels.len() - 1);
            map_levels.push(DefocusDispatch {
                program: GATHER,
                bind_group: gather(
                    "bg Lens Blur map gather",
                    &map.sources.all,
                    &map.slabs.levels[mip],
                    &map.bin_uniforms[bin],
                    &local.occupancy,
                ),
                texels: mip_size(map.grid, mip as u32),
                covers: Covers::All,
                cost_variant: (LOCAL_BINS + bin) as u64,
            });
        }
        for mip in 1..map.slabs.levels.len() {
            map_levels.push(DefocusDispatch {
                program: HALVE,
                bind_group: halve(
                    "bg Lens Blur map fill level",
                    &map.slabs.levels[mip - 1],
                    &map.slabs.levels[mip],
                    &map.fill_uniforms[mip - 1],
                ),
                texels: mip_size(map.grid, mip as u32),
                covers: Covers::All,
                cost_variant: 0,
            });
        }
        DefocusBindGroups {
            pixels,
            local: local_dispatches,
            map_accumulate,
            map_levels,
            occupancy: local.occupancy.clone(),
            map_cells: map.cells.clone(),
            result: local.result.all.clone(),
        }
    }
}

impl DefocusLocal {
    fn slabs_size(&self) -> [u32; 2] {
        Self::level_size(self.image, self.levels, self.mips())
    }

    /// What the passes cover for a render that reads `read` of the result, in
    /// a tile whose first pixel lies at `tile_origin` on the full image; `None`
    /// for all of their textures.
    fn spans(&self, read: DefocusRead, tile_origin: [i32; 2]) -> Option<DefocusSpans> {
        let DefocusRead::Pixels { min, max } = read else {
            return None;
        };
        let gathers: [DispatchSpan; LOCAL_BINS] = std::array::from_fn(|bin| {
            let level = self.levels[bin];
            let size = mip_size(self.slabs_size(), level - self.levels[0]);
            let step = 1i64 << level;
            // The composite samples a bin's slabs bilinearly at texel
            // t = (p + tile origin + 0.5) / 2^level - level origin
            // (`defocus_local_sample`), reading texels floor(t - 0.5) and the
            // next; these bounds hold them with half a texel to spare.
            let texel = |axis: usize, pixel: u32, past: i64| {
                let origin = i64::from(tile_origin[axis]);
                let global = i64::from(pixel) + origin;
                (global.div_euclid(step) - origin.div_euclid(step) + past)
                    .clamp(0, i64::from(size[axis])) as u32
            };
            DispatchSpan::covering(
                [0, 1].map(|axis| texel(axis, min[axis], -1)),
                [0, 1].map(|axis| texel(axis, max[axis], 2)),
            )
        });
        let short = self.short.max(1) as f32;
        let sources = std::array::from_fn(|bin| {
            let level = self.levels[bin];
            // As `gather_defocus`: a workgroup reads the occupancy of the
            // blocks `span` around its own, which hold every source in reach.
            let start =
                DEFOCUS_FOCUS_RADIUS * (1u32 << bin) as f32 * short / (1u32 << level) as f32;
            let reach = (BIN_REACH * start + 1.0).ceil() as u32;
            gathers[bin].around_blocks(
                BIN_BLOCK,
                reach / BIN_BLOCK + 1,
                mip_size(self.slabs_size(), level - self.levels[0]),
            )
        });
        let composite = DispatchSpan::covering(min, max);
        Some(DefocusSpans {
            sources,
            gathers,
            composite,
        })
    }

    /// Writes the pass uniforms: the levels, whether the map is built, its
    /// cells along the longer edge and where `spans` start.
    fn write_uniforms(
        &self,
        queue: &wgpu::Queue,
        map_ready: bool,
        map_long: u32,
        spans: Option<&DefocusSpans>,
    ) {
        let levels = [self.levels[0], self.levels[1], self.levels[2], 0];
        let map_ready = u32::from(map_ready);
        for (bin, buffer) in self.bin_uniforms.iter().enumerate() {
            let uniform = DefocusPassUniform {
                bin: bin as u32,
                map_ready,
                map_long,
                levels,
                gather_origin: spans.map_or([0; 2], |spans| spans.gathers[bin].origin),
                composite_origin: spans.map_or([0; 2], |spans| spans.composite.origin),
                sources_origin: spans.map_or([0; 2], |spans| spans.sources[bin].origin),
                ..Default::default()
            };
            queue.write_buffer(buffer, 0, bytemuck::bytes_of(&uniform));
        }
        for (index, buffer) in self.fill_uniforms.iter().enumerate() {
            let uniform = DefocusPassUniform {
                mip: index as u32 + 1,
                map_ready,
                map_long,
                levels,
                ..Default::default()
            };
            queue.write_buffer(buffer, 0, bytemuck::bytes_of(&uniform));
        }
    }
}

/// The textures a pipeline binds: its own or placeholders, and a map of its
/// own or one it shares.
pub(super) struct DefocusInputs {
    placeholder_local: DefocusLocal,
    placeholder_map: Arc<DefocusMap>,
    local: Option<DefocusLocal>,
    map: Option<Arc<DefocusMap>>,
    /// The map is this pipeline's to build, not a full frame's it shares.
    owns_map: bool,
    /// What the gathers and composite of the render whose uniforms were
    /// written last cover.
    spans: Option<DefocusSpans>,
}

impl DefocusInputs {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        Self {
            placeholder_local: DefocusLocal::placeholder(device),
            placeholder_map: Arc::new(DefocusMap::placeholder(device)),
            local: None,
            map: None,
            owns_map: false,
            spans: None,
        }
    }

    fn local(&self) -> &DefocusLocal {
        self.local.as_ref().unwrap_or(&self.placeholder_local)
    }

    fn map(&self) -> &DefocusMap {
        self.map.as_deref().unwrap_or(&self.placeholder_map)
    }

    pub(super) fn local_fits(
        &self,
        image: [u32; 2],
        short: u32,
        levels: [u32; LOCAL_BINS],
        layers: u32,
    ) -> bool {
        self.local
            .as_ref()
            .is_some_and(|local| local.fits(image, short, levels, layers))
    }

    /// Allocates the local textures, releasing the ones they replace first.
    pub(super) fn allocate_local(
        &mut self,
        device: &wgpu::Device,
        image: [u32; 2],
        short: u32,
        levels: [u32; LOCAL_BINS],
        layers: u32,
    ) -> Result<()> {
        self.local = None;
        self.local = Some(DefocusLocal::reserved(
            device, image, short, levels, layers,
        )?);
        Ok(())
    }

    pub(super) fn owned_map_fits(&self, grid: [u32; 2], layers: u32) -> bool {
        self.owns_map && self.map.as_ref().is_some_and(|map| map.fits(grid, layers))
    }

    pub(super) fn allocate_map(
        &mut self,
        device: &wgpu::Device,
        grid: [u32; 2],
        layers: u32,
    ) -> Result<()> {
        self.map = None;
        self.owns_map = false;
        self.map = Some(Arc::new(DefocusMap::reserved(device, grid, layers)?));
        self.owns_map = true;
        Ok(())
    }

    /// Shares `map`, a full frame's; whether the bound map changed.
    pub(super) fn share_map(&mut self, map: &Arc<DefocusMap>) -> bool {
        if self
            .map
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, map))
        {
            return false;
        }
        self.map = Some(Arc::clone(map));
        self.owns_map = false;
        true
    }

    pub(super) fn shared_map(&self) -> Option<Arc<DefocusMap>> {
        self.map.clone()
    }

    /// The build of the bound map, if any.
    pub(super) fn map_revision(&self) -> Option<u64> {
        self.map.as_ref().map(|map| map.revision.get())
    }

    pub(super) fn owns_map(&self) -> bool {
        self.owns_map
    }

    pub(super) fn map_holds(&self, layers: u32) -> bool {
        self.map.as_ref().is_some_and(|map| map.layers >= layers)
    }

    /// Writes the local passes' uniforms for a render that reads `read` of
    /// the result in a tile at `tile_origin`, with the grid of the bound map,
    /// or `map_long` while none is bound.
    pub(super) fn write_uniforms(
        &mut self,
        queue: &wgpu::Queue,
        map_ready: bool,
        map_long: u32,
        read: DefocusRead,
        tile_origin: [i32; 2],
    ) {
        self.spans = None;
        if let Some(local) = &self.local {
            let map_long = self
                .map
                .as_ref()
                .map_or(map_long, |map| DefocusMap::long_of(map.grid));
            self.spans = local.spans(read, tile_origin);
            local.write_uniforms(queue, map_ready, map_long, self.spans.as_ref());
        }
    }

    pub(super) fn spans(&self) -> Option<DefocusSpans> {
        self.spans
    }

    /// The bind groups of the passes. The map's passes write a map only this
    /// pipeline owns; with a shared one they write the placeholder, while the
    /// composite reads the shared map.
    pub(super) fn bind_groups(
        &self,
        device: &wgpu::Device,
        sources: &DefocusSources<'_>,
    ) -> DefocusBindGroups {
        let mut groups = sources.bind_groups(device, self.local(), self.map());
        if !self.owns_map {
            let placeholder = sources.bind_groups(device, self.local(), &self.placeholder_map);
            groups.map_accumulate = placeholder.map_accumulate;
            groups.map_levels = placeholder.map_levels;
            groups.map_cells = placeholder.map_cells;
        }
        groups
    }
}

/// The bind group layouts of Lens Blur's passes, in program order.
pub(super) fn defocus_layout_entries() -> [Vec<wgpu::BindGroupLayoutEntry>; DEFOCUS_PASSES] {
    let float = wgpu::TextureSampleType::Float { filterable: true };
    let unfiltered = wgpu::TextureSampleType::Float { filterable: false };
    let write = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: FORMAT,
            view_dimension: wgpu::TextureViewDimension::D2Array,
        },
        count: None,
    };
    // The passes that sum the pixels' surfaces.
    let sums = |extra: &[wgpu::BindGroupLayoutEntry]| {
        let mut entries = vec![
            buffer_entry(0),
            texture_entry(24, unfiltered),
            storage_buffer_entry(33, true),
            texture_array_entry(125, unfiltered),
        ];
        entries.extend_from_slice(extra);
        entries
    };
    [
        vec![
            buffer_entry(0),
            texture_entry(11, unfiltered),
            storage_buffer_entry(20, true),
            texture_entry(24, unfiltered),
            texture_array_entry(27, float),
            sampler_entry(28),
            storage_buffer_entry(33, true),
            buffer_entry(85),
            texture_array_entry(113, float),
            texture_entry(117, float),
            write(126),
            buffer_entry(131),
            storage_buffer_entry(132, false),
        ],
        sums(&[
            write(128),
            buffer_entry(131),
            storage_buffer_entry(132, false),
        ]),
        vec![
            buffer_entry(0),
            storage_buffer_entry(33, true),
            texture_array_entry(127, unfiltered),
            write(130),
            buffer_entry(131),
            storage_buffer_entry(132, false),
        ],
        sums(&[write(130), buffer_entry(131)]),
        vec![
            buffer_entry(0),
            storage_buffer_entry(33, true),
            texture_array_entry(129, unfiltered),
            write(130),
            buffer_entry(131),
        ],
        vec![
            buffer_entry(0),
            sampler_entry(28),
            storage_buffer_entry(33, true),
            texture_array_entry(125, unfiltered),
            texture_array_entry(129, float),
            buffer_entry(131),
            storage_buffer_entry(132, false),
            texture_array_entry(133, float),
            write(135),
        ],
        sums(&[buffer_entry(131), storage_buffer_entry(134, false)]),
        vec![
            buffer_entry(0),
            storage_buffer_entry(33, true),
            write(128),
            write(130),
            buffer_entry(131),
            storage_buffer_entry(134, false),
        ],
    ]
}

/// The layers the textures need for `params`: one group per Lens Blur slot.
pub(super) fn defocus_layers(params: &GpuParams) -> u32 {
    params.defocus_slots() as u32
}

impl RawGpuPipeline {
    /// Allocates the textures `params` needs: the local ones for any Lens
    /// Blur, and for a pipeline that renders the whole image a map of its
    /// own when a Lens Blur reaches it, so that zoomed views can share it.
    /// Writes the pass uniforms for a render that reads `read` of the
    /// result. Returns whether the local textures are ready.
    pub(super) fn prepare_defocus(
        &self,
        queue: &wgpu::Queue,
        params: &GpuParams,
        read: DefocusRead,
    ) -> bool {
        let layers = defocus_layers(params);
        if layers == 0 {
            return false;
        }
        let image = [params.camera.width, params.camera.height];
        let short = params.camera.full_width.min(params.camera.full_height);
        let levels = defocus_levels(short, params.render_tier());
        let local = self.note_effect_allocation(
            EffectResource::LensBlurTextures,
            self.effect_inputs
                .allocate_defocus_local(image, short, levels, layers),
        );
        // The map adds up the pixels' surfaces, which the local textures hold.
        if local && params.renders_whole_image() && params.needs_defocus_map() {
            let grid = defocus_map_grid(params);
            self.note_effect_allocation(
                EffectResource::LensBlurMap,
                self.effect_inputs.allocate_defocus_map(grid, layers),
            );
        }
        let map_ready = params.needs_defocus_map() && self.effect_inputs.defocus_map_holds(layers);
        self.effect_inputs.write_defocus_uniforms(
            queue,
            map_ready,
            defocus_map_long(params),
            read,
            [params.camera.tile_origin_x, params.camera.tile_origin_y],
        );
        local
    }

    /// Encodes Lens Blur from the first Blur stage's input in the first work
    /// texture: the pixels' surfaces, for a pipeline that renders the whole
    /// image and owns its map the map, then the local passes and the
    /// composite.
    pub(super) fn encode_defocus(&self, encoder: &mut WorkEncoder<'_>, params: &GpuParams) {
        let groups = self.effect_inputs.defocus_bind_groups();
        let layers = defocus_layers(params);
        let tier_flag = u64::from(params.render_tier() == RenderTier::Draft) << 4;
        encoder.clear_buffer(&groups.occupancy, 0, None);
        self.dispatch_defocus(encoder, &groups.pixels, layers, 0);
        if params.renders_whole_image()
            && params.needs_defocus_map()
            && self.effect_inputs.owns_defocus_map()
        {
            encoder.clear_buffer(&groups.map_cells, 0, None);
            for dispatch in &groups.map_accumulate {
                self.dispatch_defocus(encoder, dispatch, layers, 0);
            }
            for dispatch in &groups.map_levels {
                let variant = if dispatch.program == GATHER {
                    dispatch.cost_variant | tier_flag
                } else {
                    0
                };
                self.dispatch_defocus(encoder, dispatch, layers, variant);
            }
            if let Some(map) = self.effect_inputs.defocus_map() {
                map.revision.bump();
            }
        }
        // The spans the uniforms were written with (`prepare_defocus`).
        let spans = self.effect_inputs.defocus_spans();
        for dispatch in &groups.local {
            let texels = DefocusSpans::texels(spans.as_ref(), dispatch);
            let variant = if dispatch.program == GATHER {
                dispatch.cost_variant | tier_flag
            } else {
                0
            };
            self.dispatch_defocus_over(encoder, dispatch, texels, layers, variant);
        }
    }

    fn dispatch_defocus(
        &self,
        encoder: &mut WorkEncoder<'_>,
        dispatch: &DefocusDispatch,
        layers: u32,
        variant: u64,
    ) {
        self.dispatch_defocus_over(encoder, dispatch, dispatch.texels, layers, variant);
    }

    /// Dispatches `dispatch` over `texels` from the origin its uniforms give.
    fn dispatch_defocus_over(
        &self,
        encoder: &mut WorkEncoder<'_>,
        dispatch: &DefocusDispatch,
        texels: [u32; 2],
        layers: u32,
        variant: u64,
    ) {
        let pass = &self.passes[self.indices.defocus_pass_index + dispatch.program];
        if let Some(demands) = encoder.program_demands() {
            demands.push(ProgramDemand::base(&pass.pipeline));
            return;
        }
        self.dispatch_pass(
            encoder,
            DispatchCall {
                label: &pass.pipeline.entry,
                pipeline: pass.pipeline.get(),
                bind_group: &dispatch.bind_group,
                workgroups: [
                    texels[0].div_ceil(WORKGROUP_EDGE),
                    texels[1].div_ceil(WORKGROUP_EDGE),
                    layers.max(1),
                ],
                work: pass.pipeline.work,
                variant,
                region: None,
            },
        );
    }

    /// Starts an export's Lens Blur map prepass when `params`, any tile's,
    /// reach the map: allocates it and clears its sums. Returns whether the
    /// tiles must add to it ([`Self::accumulate_export_defocus_tile`]).
    pub fn begin_export_defocus(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
    ) -> Result<bool> {
        self.forget_output();
        if !params.needs_defocus_map() {
            return Ok(false);
        }
        let grid = defocus_map_grid(params);
        self.effect_inputs
            .allocate_defocus_map(grid, defocus_layers(params))
            .context("allocate Lens Blur's full-image map")?;
        let groups = self.effect_inputs.defocus_bind_groups();
        let mut encoder = self.work(device, queue, "calibraw export Lens Blur map clear");
        encoder.clear_buffer(&groups.map_cells, 0, None);
        encoder.submit(None);
        Ok(true)
    }

    /// Adds the core of the export tile `params` describe to the Lens Blur
    /// map: renders the tile up to the first Blur stage's input from the RAW
    /// stage it holds, whose tone statistics the tone prepass resolved.
    /// `params` must set the tile's core as its tone histogram bounds.
    pub fn accumulate_export_defocus_tile(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
    ) {
        self.upload_params(queue, params);
        self.prepare_tiered_effects(queue, params, OutputPart::Scene);
        self.forget_output();
        let groups = self.effect_inputs.defocus_bind_groups();
        let mut encoder = self.work(device, queue, "calibraw export Lens Blur map tile");
        let timing = stage_timing::begin(device, || self.timed_stage_name("Export Lens Blur map"));
        // The accumulation alone reads the scene here.
        let bounds = self
            .local_rect_from_global(params, params.camera.tone_histogram_bounds)
            .filter(|_| !params.needs_scene_effects_pass())
            .map(|core| self.expand_local_rect(core, map_accumulation_reach(params)))
            .map(|read| self.scene_adjustment_bounds(read))
            .unwrap_or_default();
        self.encode_tone_guide(&mut encoder, bounds.guide);
        self.ensure_output_inputs(&mut encoder, params, scene_part_lights(params));
        let image_in_tex2 = self.encode_scene_adjustments(&mut encoder, params, bounds);
        self.encode_blur_stage_input(&mut encoder, image_in_tex2);
        let layers = defocus_layers(params);
        self.dispatch_defocus(&mut encoder, &groups.pixels, layers, 0);
        for dispatch in &groups.map_accumulate {
            self.dispatch_defocus(&mut encoder, dispatch, layers, 0);
        }
        encoder.submit(timing);
    }

    /// Resolves the Lens Blur map every tile added to and gathers its bins
    /// and fill levels.
    pub fn finish_export_defocus(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
    ) {
        let groups = self.effect_inputs.defocus_bind_groups();
        let mut encoder = self.work(device, queue, "calibraw export Lens Blur map levels");
        let layers = defocus_layers(params);
        let tier_flag = u64::from(params.render_tier() == RenderTier::Draft) << 4;
        for dispatch in &groups.map_levels {
            let variant = if dispatch.program == GATHER {
                dispatch.cost_variant | tier_flag
            } else {
                0
            };
            self.dispatch_defocus(&mut encoder, dispatch, layers, variant);
        }
        if let Some(map) = self.effect_inputs.defocus_map() {
            map.revision.bump();
        }
        encoder.submit(None);
    }
}
