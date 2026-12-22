//! The GPU side of the Glow with styles (`mask_effects/styled_glow.wgsl`): its
//! two pyramids of what each Glow slot emits, one layer per slot, and the
//! passes that build them.
//!
//! - The near pyramid covers this pipeline's image at half to a sixteenth of
//!   its resolution ([`STYLED_GLOW_NEAR_LEVELS`]). Every pipeline with a Glow
//!   builds it in its output stage, before the creative pass reads it.
//! - The full-image map averages the emission over a grid of the whole image
//!   ([`STYLED_GLOW_MAP_LONG`] cells along its longer edge) and halves it down
//!   to a texel. A pipeline that renders the whole image builds it in its
//!   output stage whenever a Glow is active, so a zoomed view of it can share
//!   it at any spread ([`EffectInputs::share_styled_glow_map`]). An export
//!   builds it once in a prepass over its tiles
//!   ([`RawGpuPipeline::begin_export_styled_glow`]).
//! - Motion, Streak and Star spread the map's first level into streaks,
//!   which the map texture keeps in a second set of layers at mip 0, so they
//!   are built and shared with the map and the creative pass binds nothing
//!   more. A scratch texture takes every other pass of the streak filter.
//!   Star filters its lines one after another ([`StyledGlowStreaks`]): a
//!   second scratch texture holds the line being filtered while the streak
//!   layers and the first scratch texture take turns holding the sum of the
//!   lines before it.
//! - A Bloom, Diffusion or Halation that splits (Split) has its spread built
//!   on the map's grid into its streak layers, which it does not otherwise
//!   use, so the creative pass reads it at each channel's position.
//! - Shape spreads the map into a shape around each light, gathered from
//!   the map's mips, into its streak layers, which it does not otherwise use,
//!   so the creative pass reads it as it reads streaks. The map's alpha, the
//!   squared luminance of its cells, tells lights from lit areas. The Draft
//!   tier ([`RenderTier`]), while a control is dragged, gathers one mip
//!   coarser than Final, which exports always render, with rims twice as wide.
//!
//! Both are allocated when a Glow first renders, each with a budget
//! reservation of its own sized for the slots, so pipelines whose edits hold
//! none reserve nothing. Until then their passes bind placeholders that hold
//! the same levels at a few texels, and the shader is told through the effect
//! uniforms whether either is ready (`EffectsUniforms::glow_diffusion`).

use super::*;
use crate::pipeline::effect_lanes::styled_glow::{AXES, SPLIT as SPLIT_LANE, STYLE};
use crate::pipeline::{GlowStyle, StarPoints};

/// The programs of the Glow's passes, in the order the pass plan places them.
pub(super) const STYLED_GLOW_PASSES: usize = 10;
pub(super) const STYLED_GLOW_ENTRIES: [&str; STYLED_GLOW_PASSES] = [
    "build_styled_glow_near_first",
    "build_styled_glow_near_level",
    "accumulate_styled_glow_map",
    "resolve_styled_glow_map",
    "build_styled_glow_map_level",
    "blur_styled_glow_streak_across",
    "build_styled_glow_streak",
    "add_styled_glow_streak",
    "build_styled_glow_split",
    "build_styled_glow_shape",
];
const NEAR_FIRST: usize = 0;
const NEAR_LEVEL: usize = 1;
const MAP_ACCUMULATE: usize = 2;
const MAP_RESOLVE: usize = 3;
const MAP_LEVEL: usize = 4;
const STREAK_ACROSS: usize = 5;
const STREAK_ALONG: usize = 6;
const STREAK_ADD: usize = 7;
const SPLIT: usize = 8;
const SHAPE: usize = 9;

/// The shape pass's uniform x in the Draft tier
/// (`STYLED_GLOW_SHAPE_DRAFT` in styled_glow.wgsl; [`shape_uniforms`]).
pub(super) const STYLED_GLOW_SHAPE_DRAFT: u32 = 1;

/// Passes of the streak filter in each direction, their taps 4^n cells apart:
/// together they reach 4^6 − 1 cells, past the map's longer edge. The passes
/// along a line alternate between two textures after the one across, so an
/// even count ends where the pass across wrote.
const STREAK_STEPS: usize = 6;
const _: () = assert!(STREAK_STEPS.is_multiple_of(2));
/// The most lines a render filters streaks along: a Star's with the most
/// Points.
const STREAK_LINES: usize = StarPoints::MOST_AXES as usize;

/// The streak passes a render runs, from the Glow slots' styles.
///
/// Every line takes a pass across and its passes along. Line 0 is filtered
/// in the streak layers with the scratch texture, as Motion and Streak need
/// it. Each further line (Star's) is filtered in the second scratch texture
/// and added to the sum of the lines before it, which ends in the streak
/// layers after even lines and in the scratch texture after odd ones; after
/// an even count of lines a last add moves it into the streak layers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StyledGlowStreaks {
    /// The lines of the slot with the most; 0 without streaks.
    lines: usize,
    /// Whether any slot streaks both ways (Streak, Star), not only toward
    /// the direction (Motion).
    both_ways: bool,
}

impl StyledGlowStreaks {
    pub(super) const NONE: Self = Self {
        lines: 0,
        both_ways: false,
    };

    pub(super) fn any(self) -> bool {
        self.lines > 0
    }

    /// The streaks of both `self` and `other`.
    fn union(self, other: Self) -> Self {
        Self {
            lines: self.lines.max(other.lines),
            both_ways: self.both_ways || other.both_ways,
        }
    }

    /// The passes along a line, after the one across it.
    fn along_passes(self) -> usize {
        if self.both_ways {
            2 * STREAK_STEPS
        } else {
            STREAK_STEPS
        }
    }
}

/// Cells of the full-image map along the image's longer edge
/// (`STYLED_GLOW_MAP_LONG` in styled_glow.wgsl).
pub(super) const STYLED_GLOW_MAP_LONG: u32 = 768;
/// Levels of the near pyramid. Their reach past a pixel, 63 pixels with the
/// B-spline read of the last, fits the export halo `GLOW_SUPPORT` reserves.
pub(super) const STYLED_GLOW_NEAR_LEVELS: u32 = 4;
const STYLED_GLOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Bytes of one cell of the map's sums: an RGBA f32 vector.
const STYLED_GLOW_CELL_BYTES: u64 = 16;

/// Whether `mask` is an active Glow slot, which takes a layer.
pub(super) fn is_styled_glow(mask: &MaskData) -> bool {
    mask.applies(MaskEffect::StyledGlow)
}

/// The streak passes the Glow slot `mask` needs.
pub(super) fn styled_glow_streaks(mask: &MaskData) -> StyledGlowStreaks {
    let (lines, both_ways) = match GlowStyle::from_shader_value(mask.lane(STYLE)) {
        Some(GlowStyle::Motion) => (1, false),
        Some(GlowStyle::Streak) => (1, true),
        // The lane holds a whole count of 2 to STREAK_LINES.
        Some(GlowStyle::Star) => ((mask.lane(AXES) as usize).clamp(1, STREAK_LINES), true),
        _ => return StyledGlowStreaks::NONE,
    };
    StyledGlowStreaks { lines, both_ways }
}

/// Whether the Glow slot `mask` draws shapes (`build_styled_glow_shape`).
pub(super) fn is_shape(mask: &MaskData) -> bool {
    GlowStyle::from_shader_value(mask.lane(STYLE)) == Some(GlowStyle::Shape)
}

/// Whether any Glow slot of `masks` draws shapes.
pub(super) fn styled_glow_shapes_of<'a>(masks: impl IntoIterator<Item = &'a MaskData>) -> bool {
    masks
        .into_iter()
        .filter(|mask| is_styled_glow(mask))
        .any(is_shape)
}

/// Whether the Glow slot `mask` spreads all around and splits, so its split
/// spread is built (`build_styled_glow_split`).
fn splits_spread(mask: &MaskData) -> bool {
    !styled_glow_streaks(mask).any() && !is_shape(mask) && mask.lane(SPLIT_LANE) > 0.0
}

/// Whether any Glow slot of `masks` needs its split spread built.
pub(super) fn styled_glow_splits_spread<'a>(masks: impl IntoIterator<Item = &'a MaskData>) -> bool {
    masks
        .into_iter()
        .filter(|mask| is_styled_glow(mask))
        .any(splits_spread)
}

/// The streaks every Glow slot of `masks` needs.
pub(super) fn styled_glow_streaks_of<'a>(
    masks: impl IntoIterator<Item = &'a MaskData>,
) -> StyledGlowStreaks {
    masks
        .into_iter()
        .filter(|mask| is_styled_glow(mask))
        .map(styled_glow_streaks)
        .fold(StyledGlowStreaks::NONE, StyledGlowStreaks::union)
}

/// log2 of the deviation of the widest near level in shorter edges of an
/// image `short_edge` pixels short, as `styled_glow_near_deviation` in
/// styled_glow.wgsl gives it.
pub(super) fn styled_glow_near_top(short_edge: u32) -> f32 {
    let texels = (1u64 << (2 * STYLED_GLOW_NEAR_LEVELS)) as f32;
    let variance = 0.25 * (texels - 1.0) + texels / 3.0;
    0.5 * variance.log2() - (short_edge.max(1) as f32).log2()
}

/// The map's grid for a whole image of `full` pixels, as
/// `Common::full_image_grid(STYLED_GLOW_MAP_LONG)` gives it.
pub(super) fn styled_glow_map_grid(full: [u32; 2]) -> [u32; 2] {
    full_image_grid(full, STYLED_GLOW_MAP_LONG)
}

/// A grid over a whole image of `full` pixels with `long` cells along its
/// longer edge, as `Common::full_image_grid` gives it.
pub(super) fn full_image_grid([width, height]: [u32; 2], long_cells: u32) -> [u32; 2] {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let long = width.max(height);
    let cells = |side: f32| ((long_cells as f32 * side / long).round() as u32).clamp(1, long_cells);
    [cells(width), cells(height)]
}

/// The size of the near pyramid's first level for an image of `size` pixels:
/// every level must hold the texels of its full-image grid that the image
/// touches at any tile origin, one more than the image's extent at that
/// level, and the sizes must halve exactly through the mips.
fn near_size([width, height]: [u32; 2]) -> [u32; 2] {
    let unit = 1 << (STYLED_GLOW_NEAR_LEVELS - 1);
    let first = |side: u32| unit * (side.div_ceil(1 << STYLED_GLOW_NEAR_LEVELS) + 1);
    [first(width), first(height)]
}

pub(super) fn mip_levels([width, height]: [u32; 2]) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}

pub(super) fn mip_size([width, height]: [u32; 2], mip: u32) -> [u32; 2] {
    [(width >> mip).max(1), (height >> mip).max(1)]
}

/// The bytes of a texture of `size` with `mips` levels and `layers` layers.
pub(super) fn texture_bytes(size: [u32; 2], mips: u32, layers: u32) -> u64 {
    (0..mips)
        .map(|mip| {
            let [width, height] = mip_size(size, mip);
            u64::from(width) * u64::from(height) * 8
        })
        .sum::<u64>()
        * u64::from(layers)
}

/// A texture array with `mips` levels, its view of every level and a view of
/// each level alone (the Glow's pyramids, Lens Blur's textures in defocus.rs).
pub(super) struct LevelTexture {
    texture: wgpu::Texture,
    pub(super) all: wgpu::TextureView,
    pub(super) levels: Vec<wgpu::TextureView>,
}

impl LevelTexture {
    pub(super) fn new(
        device: &wgpu::Device,
        size: [u32; 2],
        mips: u32,
        layers: u32,
        label: &str,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: layers,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: STYLED_GLOW_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[STYLED_GLOW_FORMAT],
        });
        let view = |base_mip_level, mip_level_count| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some(label),
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                base_mip_level,
                mip_level_count,
                ..Default::default()
            })
        };
        Self {
            all: view(0, None),
            levels: (0..mips).map(|mip| view(mip, Some(1))).collect(),
            texture,
        }
    }

    /// A view of every mip of layers `base` to `base + count`.
    fn layers(&self, base: u32, count: u32, label: &str) -> wgpu::TextureView {
        self.texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some(label),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_array_layer: base,
            array_layer_count: Some(count),
            ..Default::default()
        })
    }

    /// A view of mip 0's layers `base` to `base + count`.
    fn first_level_layers(&self, base: u32, count: u32, label: &str) -> wgpu::TextureView {
        self.texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some(label),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_mip_level: 0,
            mip_level_count: Some(1),
            base_array_layer: base,
            array_layer_count: Some(count),
            ..Default::default()
        })
    }
}

/// The near pyramid: level `mip + 1` in mip `mip`, one layer per Glow slot.
pub(super) struct StyledGlowNear {
    texture: LevelTexture,
    /// Per mip from 1, the level it holds (`styled_glow_level`).
    level_numbers: Vec<wgpu::Buffer>,
    size: [u32; 2],
    layers: u32,
    _reservation: Option<GpuBudgetReservation>,
}

impl StyledGlowNear {
    fn build(
        device: &wgpu::Device,
        size: [u32; 2],
        layers: u32,
        reservation: Option<GpuBudgetReservation>,
    ) -> Self {
        let level_numbers = (1..STYLED_GLOW_NEAR_LEVELS)
            .map(|mip| {
                create_initialized_buffer(
                    device,
                    "calibraw Glow near level",
                    bytemuck::bytes_of(&[mip + 1, 0, 0, 0]),
                    wgpu::BufferUsages::UNIFORM,
                )
            })
            .collect();
        Self {
            texture: LevelTexture::new(
                device,
                size,
                STYLED_GLOW_NEAR_LEVELS,
                layers,
                "calibraw Glow near pyramid",
            ),
            level_numbers,
            size,
            layers,
            _reservation: reservation,
        }
    }

    /// Never read: its levels hold the structure of a real pyramid at a few
    /// texels, so every pass has a bind group.
    fn placeholder(device: &wgpu::Device) -> Self {
        Self::build(device, near_size([1, 1]), 1, None)
    }

    /// A pyramid for an image of `image` pixels and `layers` Glow slots.
    fn reserved(device: &wgpu::Device, image: [u32; 2], layers: u32) -> Result<Self> {
        let size = near_size(image);
        allocate_effect_resources(
            device,
            "Glow near pyramid",
            size,
            layers,
            0,
            texture_bytes(size, STYLED_GLOW_NEAR_LEVELS, layers),
            |reservation| Self::build(device, size, layers, Some(reservation)),
        )
    }
}

/// The full-image map: the sums tiles add to, and the mean emission per cell
/// halved down to a texel, one layer per Glow slot; then, at mip 0, the
/// streaks of each slot.
pub(super) struct StyledGlowMap {
    cells: wgpu::Buffer,
    /// `2 × layers` layers: the map's, then the streaks'.
    texture: LevelTexture,
    /// Every mip of the map layers, which the split pass reads while it
    /// writes the streak layers.
    map_layers: wgpu::TextureView,
    /// Mip 0's map layers and streak layers.
    first_level: wgpu::TextureView,
    streaks: wgpu::TextureView,
    /// Every other pass of the streak filter along line 0, and the sum of
    /// odd lines; `layers` layers at mip 0's size.
    scratch: LevelTexture,
    /// Star's further lines while they are filtered, as `scratch`.
    line: LevelTexture,
    grid: [u32; 2],
    layers: u32,
    /// Bumped each time the owner builds the map, which pipelines sharing it
    /// then read anew (`output_parts`).
    revision: BuildRevision,
    _reservation: Option<GpuBudgetReservation>,
}

impl StyledGlowMap {
    fn build(
        device: &wgpu::Device,
        grid: [u32; 2],
        cell_layers: u32,
        layers: u32,
        reservation: Option<GpuBudgetReservation>,
    ) -> Self {
        let texture = LevelTexture::new(
            device,
            grid,
            mip_levels(grid),
            2 * layers,
            "calibraw Glow full-image map",
        );
        Self {
            cells: create_gpu_buffer(
                device,
                "calibraw Glow map sums",
                Self::cells_bytes(grid, cell_layers).max(STYLED_GLOW_CELL_BYTES),
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            map_layers: texture.layers(0, layers, "calibraw Glow map layers"),
            first_level: texture.first_level_layers(0, layers, "calibraw Glow map first level"),
            streaks: texture.first_level_layers(layers, layers, "calibraw Glow streaks"),
            texture,
            scratch: LevelTexture::new(device, grid, 1, layers, "calibraw Glow streak scratch"),
            line: LevelTexture::new(device, grid, 1, layers, "calibraw Glow streak line"),
            grid,
            layers,
            revision: BuildRevision::new(),
            _reservation: reservation,
        }
    }

    /// Never read: the shader is told no map is ready. Two levels and no
    /// room for sums, so every pass has a bind group and adds nothing.
    fn placeholder(device: &wgpu::Device) -> Self {
        Self::build(device, [2, 2], 0, 1, None)
    }

    fn cells_bytes([width, height]: [u32; 2], layers: u32) -> u64 {
        u64::from(width) * u64::from(height) * STYLED_GLOW_CELL_BYTES * u64::from(layers)
    }

    /// A map of `grid` cells for `layers` Glow slots.
    fn reserved(device: &wgpu::Device, grid: [u32; 2], layers: u32) -> Result<Self> {
        let cells = Self::cells_bytes(grid, layers);
        allocate_effect_resources(
            device,
            "Glow full-image map",
            grid,
            2 * layers,
            cells,
            texture_bytes(grid, mip_levels(grid), 2 * layers)
                + 2 * texture_bytes(grid, 1, layers)
                + cells,
            |reservation| Self::build(device, grid, layers, layers, Some(reservation)),
        )
    }

    /// Whether it holds `grid` cells and room for `layers` slots.
    fn fits(&self, grid: [u32; 2], layers: u32) -> bool {
        self.grid == grid && self.layers >= layers
    }
}

/// One dispatch of a Glow pass: its bind group and the texels it covers.
#[derive(Clone)]
pub(super) struct StyledGlowDispatch {
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) texels: [u32; 2],
}

/// The bind groups of the Glow's passes over the bound pyramids: the first
/// near level and the map's sums from either work texture, then each further
/// level from the one before.
#[derive(Clone)]
pub(super) struct StyledGlowBindGroups {
    /// Reading the first work texture, then the second.
    pub(super) near_first: [StyledGlowDispatch; 2],
    pub(super) near_levels: Vec<StyledGlowDispatch>,
    pub(super) map_accumulate: [StyledGlowDispatch; 2],
    pub(super) map_resolve: StyledGlowDispatch,
    pub(super) map_levels: Vec<StyledGlowDispatch>,
    /// The streak filter per line ([`StyledGlowStreaks`]): across, then
    /// [`STREAK_STEPS`] passes toward the direction and as many back, then,
    /// from line 1, the add into the sum.
    pub(super) streak_lines: Vec<StyledGlowStreakLine>,
    /// After an even count of lines: the sum moved into the streak layers.
    pub(super) streak_last_add: StyledGlowDispatch,
    /// The split spread into the streak layers.
    pub(super) split: StyledGlowDispatch,
    /// The shapes into the streak layers, per tier ([`shape_uniforms`]).
    pub(super) shape: PerTier<StyledGlowDispatch>,
    /// The sums the accumulation adds to, cleared before a new image.
    pub(super) map_cells: wgpu::Buffer,
}

impl StyledGlowBindGroups {
    /// The bind group of `program`'s first dispatch, which the pass list
    /// records (`InputBoundPass::StyledGlow`).
    pub(super) fn first(&self, program: usize) -> &wgpu::BindGroup {
        match program {
            NEAR_FIRST => &self.near_first[0].bind_group,
            NEAR_LEVEL => &self.near_levels[0].bind_group,
            MAP_ACCUMULATE => &self.map_accumulate[0].bind_group,
            MAP_RESOLVE => &self.map_resolve.bind_group,
            MAP_LEVEL => &self.map_levels[0].bind_group,
            STREAK_ACROSS => &self.streak_lines[0].across.bind_group,
            STREAK_ALONG => &self.streak_lines[0].along[0].bind_group,
            STREAK_ADD => &self.streak_last_add.bind_group,
            SPLIT => &self.split.bind_group,
            _ => &self.shape.for_tier(RenderTier::Final).bind_group,
        }
    }
}

/// The dispatches of the streak filter along one line.
#[derive(Clone)]
pub(super) struct StyledGlowStreakLine {
    across: StyledGlowDispatch,
    along: Vec<StyledGlowDispatch>,
    /// Lines after the first: the line added to the sum.
    add: Option<StyledGlowDispatch>,
}

/// What the Glow's passes bind besides the pyramids.
pub(super) struct StyledGlowSources<'a> {
    pub(super) layouts: &'a [wgpu::BindGroupLayout; STYLED_GLOW_PASSES],
    pub(super) camera_uniforms: &'a wgpu::Buffer,
    pub(super) mask_data: &'a wgpu::Buffer,
    pub(super) tex1: &'a wgpu::TextureView,
    pub(super) tex2: &'a wgpu::TextureView,
    pub(super) mask: &'a wgpu::TextureView,
    pub(super) mask_sampler: &'a wgpu::Sampler,
}

impl StyledGlowSources<'_> {
    fn bind_groups(
        &self,
        device: &wgpu::Device,
        near: &StyledGlowNear,
        map: &StyledGlowMap,
        uniforms: &StyledGlowUniforms,
    ) -> StyledGlowBindGroups {
        let streak_uniforms = &uniforms.streaks;
        let inputs = [self.tex1, self.tex2];
        let near_first = inputs.map(|input| StyledGlowDispatch {
            bind_group: create_bind_group(
                device,
                "bg Glow near pyramid first level",
                &self.layouts[NEAR_FIRST],
                &[
                    buffer_binding(0, self.camera_uniforms),
                    texture_binding(24, input),
                    texture_binding(27, self.mask),
                    sampler_binding(28, self.mask_sampler),
                    buffer_binding(33, self.mask_data),
                    texture_binding(120, &near.texture.levels[0]),
                ],
            ),
            texels: near.size,
        });
        let near_levels = (1..STYLED_GLOW_NEAR_LEVELS as usize)
            .map(|mip| StyledGlowDispatch {
                bind_group: create_bind_group(
                    device,
                    "bg Glow near pyramid level",
                    &self.layouts[NEAR_LEVEL],
                    &[
                        buffer_binding(0, self.camera_uniforms),
                        sampler_binding(28, self.mask_sampler),
                        buffer_binding(33, self.mask_data),
                        texture_binding(120, &near.texture.levels[mip]),
                        texture_binding(121, &near.texture.levels[mip - 1]),
                        buffer_binding(123, &near.level_numbers[mip - 1]),
                    ],
                ),
                texels: mip_size(near.size, mip as u32),
            })
            .collect();
        let map_accumulate = inputs.map(|input| StyledGlowDispatch {
            bind_group: create_bind_group(
                device,
                "bg Glow map accumulation",
                &self.layouts[MAP_ACCUMULATE],
                &[
                    buffer_binding(0, self.camera_uniforms),
                    texture_binding(24, input),
                    texture_binding(27, self.mask),
                    sampler_binding(28, self.mask_sampler),
                    buffer_binding(33, self.mask_data),
                    texture_binding(121, &map.first_level),
                    buffer_binding(122, &map.cells),
                ],
            ),
            texels: map.grid,
        });
        let map_resolve = StyledGlowDispatch {
            bind_group: create_bind_group(
                device,
                "bg Glow map resolve",
                &self.layouts[MAP_RESOLVE],
                &[
                    buffer_binding(0, self.camera_uniforms),
                    buffer_binding(33, self.mask_data),
                    buffer_binding(122, &map.cells),
                    texture_binding(120, &map.texture.levels[0]),
                ],
            ),
            texels: map.grid,
        };
        let map_levels = (1..map.texture.levels.len())
            .map(|mip| StyledGlowDispatch {
                bind_group: create_bind_group(
                    device,
                    "bg Glow map level",
                    &self.layouts[MAP_LEVEL],
                    &[
                        buffer_binding(0, self.camera_uniforms),
                        sampler_binding(28, self.mask_sampler),
                        buffer_binding(33, self.mask_data),
                        texture_binding(120, &map.texture.levels[mip]),
                        texture_binding(121, &map.texture.levels[mip - 1]),
                    ],
                ),
                texels: mip_size(map.grid, mip as u32),
            })
            .collect();
        // Line 0 runs in the streak layers and the scratch texture; line k
        // after it in the line texture and the texture its sum goes to,
        // which is the streak layers for even k and the scratch texture for
        // odd k, adding to the other.
        let sum_of = |line: usize| {
            if line.is_multiple_of(2) {
                &map.streaks
            } else {
                &map.scratch.levels[0]
            }
        };
        let streak_lines = (0..STREAK_LINES)
            .map(|line| {
                let (start, other) = if line == 0 {
                    (&map.streaks, &map.scratch.levels[0])
                } else {
                    (&map.line.levels[0], sum_of(line))
                };
                StyledGlowStreakLine {
                    across: self.streak_pass(
                        device,
                        STREAK_ACROSS,
                        map,
                        [&map.first_level, start],
                        None,
                        &streak_uniforms.lines[line],
                    ),
                    along: streak_uniforms.along[line]
                        .iter()
                        .enumerate()
                        .map(|(pass, uniform)| {
                            let (read, write) = if pass.is_multiple_of(2) {
                                (start, other)
                            } else {
                                (other, start)
                            };
                            self.streak_pass(
                                device,
                                STREAK_ALONG,
                                map,
                                [read, write],
                                None,
                                uniform,
                            )
                        })
                        .collect(),
                    add: (line > 0).then(|| {
                        self.streak_pass(
                            device,
                            STREAK_ADD,
                            map,
                            [start, sum_of(line)],
                            Some(sum_of(line - 1)),
                            &streak_uniforms.lines[line],
                        )
                    }),
                }
            })
            .collect();
        // Past every slot's lines, so each keeps its sum.
        let streak_last_add = self.streak_pass(
            device,
            STREAK_ADD,
            map,
            [&map.line.levels[0], &map.streaks],
            Some(&map.scratch.levels[0]),
            &streak_uniforms.lines[STREAK_LINES],
        );
        // The split and shape passes read every mip of the map layers and
        // write the streak layers; the shape pass reads its tier's uniform.
        let into_streaks = |program: usize, label: &str, uniform: Option<&wgpu::Buffer>| {
            let mut entries = vec![
                buffer_binding(0, self.camera_uniforms),
                sampler_binding(28, self.mask_sampler),
                buffer_binding(33, self.mask_data),
                texture_binding(119, &map.map_layers),
                texture_binding(120, &map.streaks),
            ];
            if let Some(uniform) = uniform {
                entries.push(buffer_binding(123, uniform));
            }
            StyledGlowDispatch {
                bind_group: create_bind_group(device, label, &self.layouts[program], &entries),
                texels: map.grid,
            }
        };
        StyledGlowBindGroups {
            near_first,
            near_levels,
            map_accumulate,
            map_resolve,
            map_levels,
            streak_lines,
            streak_last_add,
            split: into_streaks(SPLIT, "bg Glow split", None),
            shape: uniforms
                .shape
                .map(|uniform| into_streaks(SHAPE, "bg Glow shapes", Some(uniform))),
            map_cells: map.cells.clone(),
        }
    }

    /// A streak pass of `program` reading `read`, and `sum` for an add, into
    /// `write`, with the uniform `uniform`.
    fn streak_pass(
        &self,
        device: &wgpu::Device,
        program: usize,
        map: &StyledGlowMap,
        [read, write]: [&wgpu::TextureView; 2],
        sum: Option<&wgpu::TextureView>,
        uniform: &wgpu::Buffer,
    ) -> StyledGlowDispatch {
        let label = match program {
            STREAK_ACROSS => "bg Glow streaks across",
            STREAK_ALONG => "bg Glow streaks along",
            _ => "bg Glow streaks add",
        };
        let mut entries = vec![
            buffer_binding(0, self.camera_uniforms),
            sampler_binding(28, self.mask_sampler),
            buffer_binding(33, self.mask_data),
            texture_binding(120, write),
            texture_binding(121, read),
            buffer_binding(123, uniform),
        ];
        if let Some(sum) = sum {
            entries.push(texture_binding(136, sum));
        }
        StyledGlowDispatch {
            bind_group: create_bind_group(device, label, &self.layouts[program], &entries),
            texels: map.grid,
        }
    }
}

/// The uniforms of the streak passes (`styled_glow_level` in
/// styled_glow.wgsl), whose z is the line a pass filters.
struct StreakUniforms {
    /// Per line, and one past the last for the last add: the line alone, for
    /// the passes across and the adds.
    lines: Vec<wgpu::Buffer>,
    /// Per line, its passes along in order: the taps' spacing in cells, 4^n
    /// for pass n, and 1 for the passes back.
    along: Vec<Vec<wgpu::Buffer>>,
}

impl StreakUniforms {
    fn new(device: &wgpu::Device) -> Self {
        let buffer = |uniform: [u32; 4]| {
            create_initialized_buffer(
                device,
                "calibraw Glow streak pass",
                bytemuck::bytes_of(&uniform),
                wgpu::BufferUsages::UNIFORM,
            )
        };
        Self {
            lines: (0..=STREAK_LINES as u32)
                .map(|line| buffer([0, 0, line, 0]))
                .collect(),
            along: (0..STREAK_LINES as u32)
                .map(|line| {
                    [0u32, 1]
                        .into_iter()
                        .flat_map(|backward| {
                            (0..STREAK_STEPS as u32)
                                .map(move |step| [1 << (2 * step), backward, line, 0])
                        })
                        .map(buffer)
                        .collect()
                })
                .collect(),
        }
    }
}

/// One of a pass's resources for each [`RenderTier`].
#[derive(Clone)]
pub(super) struct PerTier<T> {
    final_tier: T,
    draft: T,
}

impl<T> PerTier<T> {
    fn new(mut make: impl FnMut(RenderTier) -> T) -> Self {
        Self {
            final_tier: make(RenderTier::Final),
            draft: make(RenderTier::Draft),
        }
    }

    fn for_tier(&self, tier: RenderTier) -> &T {
        match tier {
            RenderTier::Final => &self.final_tier,
            RenderTier::Draft => &self.draft,
        }
    }

    fn map<U>(&self, mut make: impl FnMut(&T) -> U) -> PerTier<U> {
        PerTier {
            final_tier: make(&self.final_tier),
            draft: make(&self.draft),
        }
    }
}

/// The shape pass's uniforms (`styled_glow_level` in styled_glow.wgsl): x is
/// [`STYLED_GLOW_SHAPE_DRAFT`] in Draft, where the pass gathers one mip
/// coarser, a quarter of the taps, which dominate its cost; 0 in Final.
fn shape_uniforms(device: &wgpu::Device) -> PerTier<wgpu::Buffer> {
    PerTier::new(|tier| {
        let draft = match tier {
            RenderTier::Final => 0,
            RenderTier::Draft => STYLED_GLOW_SHAPE_DRAFT,
        };
        create_initialized_buffer(
            device,
            "calibraw Glow shape pass",
            bytemuck::bytes_of(&[draft, 0, 0, 0]),
            wgpu::BufferUsages::UNIFORM,
        )
    })
}

/// The uniforms of the passes with one, which no render changes.
struct StyledGlowUniforms {
    streaks: StreakUniforms,
    shape: PerTier<wgpu::Buffer>,
}

/// The pyramids a pipeline binds: its own or placeholders, and a map of its
/// own or one it shares.
pub(super) struct StyledGlowInputs {
    placeholder_near: StyledGlowNear,
    placeholder_map: Arc<StyledGlowMap>,
    near: Option<StyledGlowNear>,
    map: Option<Arc<StyledGlowMap>>,
    /// The map is this pipeline's to build, not a full frame's it shares.
    owns_map: bool,
    uniforms: StyledGlowUniforms,
}

impl StyledGlowInputs {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        Self {
            placeholder_near: StyledGlowNear::placeholder(device),
            placeholder_map: Arc::new(StyledGlowMap::placeholder(device)),
            near: None,
            map: None,
            owns_map: false,
            uniforms: StyledGlowUniforms {
                streaks: StreakUniforms::new(device),
                shape: shape_uniforms(device),
            },
        }
    }

    pub(super) fn near(&self) -> &StyledGlowNear {
        self.near.as_ref().unwrap_or(&self.placeholder_near)
    }

    pub(super) fn map(&self) -> &StyledGlowMap {
        self.map.as_deref().unwrap_or(&self.placeholder_map)
    }

    /// The near pyramid's view of every level and the map's, as the creative
    /// pass reads them.
    pub(super) fn creative_views(&self) -> (&wgpu::TextureView, &wgpu::TextureView) {
        (&self.near().texture.all, &self.map().texture.all)
    }

    /// Whether a near pyramid for `layers` slots of an image of `image`
    /// pixels is allocated.
    pub(super) fn near_fits(&self, image: [u32; 2], layers: u32) -> bool {
        self.near
            .as_ref()
            .is_some_and(|near| near.size == near_size(image) && near.layers >= layers)
    }

    /// Allocates the near pyramid for `layers` slots of an image of `image`
    /// pixels, releasing the one it replaces first.
    pub(super) fn allocate_near(
        &mut self,
        device: &wgpu::Device,
        image: [u32; 2],
        layers: u32,
    ) -> Result<()> {
        self.near = None;
        self.near = Some(StyledGlowNear::reserved(device, image, layers)?);
        Ok(())
    }

    /// Whether this pipeline owns a map of `grid` cells for `layers` slots.
    pub(super) fn owned_map_fits(&self, grid: [u32; 2], layers: u32) -> bool {
        self.owns_map && self.map.as_ref().is_some_and(|map| map.fits(grid, layers))
    }

    /// Allocates a map of this pipeline's own, releasing the one it replaces
    /// first.
    pub(super) fn allocate_map(
        &mut self,
        device: &wgpu::Device,
        grid: [u32; 2],
        layers: u32,
    ) -> Result<()> {
        self.map = None;
        self.owns_map = false;
        self.map = Some(Arc::new(StyledGlowMap::reserved(device, grid, layers)?));
        self.owns_map = true;
        Ok(())
    }

    /// Shares `map`, a full frame's; whether the bound map changed.
    pub(super) fn share_map(&mut self, map: &Arc<StyledGlowMap>) -> bool {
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

    /// This pipeline's map, own or shared.
    pub(super) fn shared_map(&self) -> Option<Arc<StyledGlowMap>> {
        self.map.clone()
    }

    /// The build of the bound map, if any.
    pub(super) fn map_revision(&self) -> Option<u64> {
        self.map.as_ref().map(|map| map.revision.get())
    }

    /// Whether this pipeline builds the map it binds.
    pub(super) fn owns_map(&self) -> bool {
        self.owns_map
    }

    /// Whether a map is bound that holds `layers` slots.
    pub(super) fn map_holds(&self, layers: u32) -> bool {
        self.map.as_ref().is_some_and(|map| map.layers >= layers)
    }

    /// The bind groups of the passes over these pyramids. The map's passes
    /// write a map only this pipeline owns; with a shared one they bind the
    /// placeholder.
    pub(super) fn bind_groups(
        &self,
        device: &wgpu::Device,
        sources: &StyledGlowSources<'_>,
    ) -> StyledGlowBindGroups {
        let map = if self.owns_map {
            self.map()
        } else {
            &self.placeholder_map
        };
        sources.bind_groups(device, self.near(), map, &self.uniforms)
    }
}

/// The bind group layouts of the Glow's passes, in program order.
pub(super) fn styled_glow_layout_entries() -> [Vec<wgpu::BindGroupLayoutEntry>; STYLED_GLOW_PASSES]
{
    let level_out = wgpu::BindGroupLayoutEntry {
        binding: 120,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: STYLED_GLOW_FORMAT,
            view_dimension: wgpu::TextureViewDimension::D2Array,
        },
        count: None,
    };
    let parent = texture_array_entry(121, wgpu::TextureSampleType::Float { filterable: true });
    let input = texture_entry(24, wgpu::TextureSampleType::Float { filterable: false });
    let mask = texture_array_entry(27, wgpu::TextureSampleType::Float { filterable: true });
    let into_streaks = vec![
        buffer_entry(0),
        sampler_entry(28),
        storage_buffer_entry(33, true),
        texture_array_entry(119, wgpu::TextureSampleType::Float { filterable: true }),
        level_out,
    ];
    let shape = [into_streaks.as_slice(), &[buffer_entry(123)]].concat();
    [
        vec![
            buffer_entry(0),
            input,
            mask,
            sampler_entry(28),
            storage_buffer_entry(33, true),
            level_out,
        ],
        vec![
            buffer_entry(0),
            sampler_entry(28),
            storage_buffer_entry(33, true),
            level_out,
            parent,
            buffer_entry(123),
        ],
        vec![
            buffer_entry(0),
            input,
            mask,
            sampler_entry(28),
            storage_buffer_entry(33, true),
            parent,
            storage_buffer_entry(122, false),
        ],
        vec![
            buffer_entry(0),
            storage_buffer_entry(33, true),
            storage_buffer_entry(122, false),
            level_out,
        ],
        vec![
            buffer_entry(0),
            sampler_entry(28),
            storage_buffer_entry(33, true),
            level_out,
            parent,
        ],
        vec![
            buffer_entry(0),
            sampler_entry(28),
            storage_buffer_entry(33, true),
            level_out,
            parent,
            buffer_entry(123),
        ],
        vec![
            buffer_entry(0),
            sampler_entry(28),
            storage_buffer_entry(33, true),
            level_out,
            parent,
            buffer_entry(123),
        ],
        vec![
            buffer_entry(0),
            sampler_entry(28),
            storage_buffer_entry(33, true),
            level_out,
            parent,
            buffer_entry(123),
            texture_array_entry(136, wgpu::TextureSampleType::Float { filterable: true }),
        ],
        into_streaks,
        shape,
    ]
}

pub(super) const STYLED_GLOW_LAYOUT_LABELS: [&str; STYLED_GLOW_PASSES] = [
    "bgl Glow near pyramid first level",
    "bgl Glow near pyramid level",
    "bgl Glow map accumulation",
    "bgl Glow map resolve",
    "bgl Glow map level",
    "bgl Glow streaks across",
    "bgl Glow streaks along",
    "bgl Glow streaks add",
    "bgl Glow split",
    "bgl Glow shapes",
];

/// The layers the pyramids need for `params`: one per Glow slot.
pub(super) fn styled_glow_layers(params: &GpuParams) -> u32 {
    params.styled_glow_slots() as u32
}

impl RawGpuPipeline {
    /// The full image's size at this pipeline's processing resolution.
    fn styled_glow_full_size(params: &GpuParams) -> [u32; 2] {
        [params.camera.full_width, params.camera.full_height]
    }

    /// Allocates the pyramids `params` needs: the near one for any Glow, and
    /// for a pipeline that renders the whole image a map of its own, which it
    /// builds whatever the spread so that zoomed views can share it. Returns
    /// whether the near pyramid and the map are ready to be read.
    pub(super) fn prepare_styled_glow(&self, params: &GpuParams) -> (bool, bool) {
        let layers = styled_glow_layers(params);
        if layers == 0 {
            return (false, false);
        }
        let image = [params.camera.width, params.camera.height];
        let near = self.note_effect_allocation(
            EffectResource::GlowPyramid,
            self.effect_inputs.allocate_styled_glow_near(image, layers),
        );
        if params.renders_whole_image() {
            let grid = styled_glow_map_grid(Self::styled_glow_full_size(params));
            self.note_effect_allocation(
                EffectResource::GlowMap,
                self.effect_inputs.allocate_styled_glow_map(grid, layers),
            );
        }
        let map =
            params.needs_styled_glow_map() && self.effect_inputs.styled_glow_map_holds(layers);
        (near, map)
    }

    /// Builds the near pyramid from the creative pass's input, in the second
    /// work texture when `image_in_tex2`, and, for a pipeline that renders
    /// the whole image, the full-image map.
    pub(super) fn encode_styled_glow(
        &self,
        encoder: &mut WorkEncoder<'_>,
        params: &GpuParams,
        image_in_tex2: bool,
    ) {
        let groups = self.effect_inputs.styled_glow_bind_groups();
        let input = usize::from(image_in_tex2);
        self.dispatch_styled_glow(encoder, NEAR_FIRST, &groups.near_first[input]);
        for dispatch in &groups.near_levels {
            self.dispatch_styled_glow(encoder, NEAR_LEVEL, dispatch);
        }
        if params.renders_whole_image() && self.effect_inputs.owns_styled_glow_map() {
            encoder.clear_buffer(&groups.map_cells, 0, None);
            self.dispatch_styled_glow(encoder, MAP_ACCUMULATE, &groups.map_accumulate[input]);
            self.encode_styled_glow_map_levels(encoder, &groups, params);
            if let Some(map) = self.effect_inputs.styled_glow_map() {
                map.revision.bump();
            }
        }
    }

    /// The map's first level from its sums, then the levels after it, the
    /// streaks, the split spreads and the shapes of `params`' Glow slots.
    fn encode_styled_glow_map_levels(
        &self,
        encoder: &mut WorkEncoder<'_>,
        groups: &StyledGlowBindGroups,
        params: &GpuParams,
    ) {
        let streaks = params.styled_glow_streaks();
        self.dispatch_styled_glow(encoder, MAP_RESOLVE, &groups.map_resolve);
        for dispatch in &groups.map_levels {
            self.dispatch_styled_glow(encoder, MAP_LEVEL, dispatch);
        }
        for line in &groups.streak_lines[..streaks.lines] {
            self.dispatch_styled_glow(encoder, STREAK_ACROSS, &line.across);
            for dispatch in &line.along[..streaks.along_passes()] {
                self.dispatch_styled_glow(encoder, STREAK_ALONG, dispatch);
            }
            if let Some(add) = &line.add {
                self.dispatch_styled_glow(encoder, STREAK_ADD, add);
            }
        }
        if streaks.lines > 1 && streaks.lines.is_multiple_of(2) {
            self.dispatch_styled_glow(encoder, STREAK_ADD, &groups.streak_last_add);
        }
        if params.styled_glow_splits_spread() {
            self.dispatch_styled_glow(encoder, SPLIT, &groups.split);
        }
        if params.styled_glow_shapes() {
            let shape = groups.shape.for_tier(params.render_tier());
            self.dispatch_styled_glow(encoder, SHAPE, shape);
        }
    }

    fn dispatch_styled_glow(
        &self,
        encoder: &mut WorkEncoder<'_>,
        program: usize,
        dispatch: &StyledGlowDispatch,
    ) {
        let pass = &self.passes[self.indices.styled_glow_pass_index + program];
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
                    dispatch.texels[0].div_ceil(WORKGROUP_EDGE),
                    dispatch.texels[1].div_ceil(WORKGROUP_EDGE),
                    1,
                ],
                work: pass.pipeline.work,
                variant: 0,
                region: None,
            },
        );
    }

    /// Starts an export's Glow map prepass when `params`, any tile's, read the
    /// map: allocates it and clears its sums. Returns whether the tiles must
    /// add to it ([`Self::accumulate_export_styled_glow_tile`]).
    pub fn begin_export_styled_glow(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
    ) -> Result<bool> {
        self.forget_output();
        if !params.needs_styled_glow_map() {
            return Ok(false);
        }
        let grid = styled_glow_map_grid(Self::styled_glow_full_size(params));
        self.effect_inputs
            .allocate_styled_glow_map(grid, styled_glow_layers(params))
            .context("allocate the Glow's full-image map")?;
        let groups = self.effect_inputs.styled_glow_bind_groups();
        let mut encoder = self.work(device, queue, "calibraw export Glow map clear");
        encoder.clear_buffer(&groups.map_cells, 0, None);
        encoder.submit(None);
        Ok(true)
    }

    /// Adds the core of the export tile `params` describe to the Glow map:
    /// renders the tile up to the creative pass's input from the RAW stage
    /// it holds, whose tone statistics the tone prepass resolved. `params`
    /// must set the tile's core as its tone histogram bounds. Lens Blur
    /// renders only what the map reads of it, the core and the reach of the
    /// Blur stages around it, and the same around `kept`: the tile-local
    /// `[x, y, width, height]` of the creative pass's input, where
    /// [`Self::creative_input_image`] says, that is read back after this pass.
    pub fn accumulate_export_styled_glow_tile(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
        kept: Option<[u32; 4]>,
    ) {
        self.upload_params(queue, params);
        let read = DefocusRead::for_styled_glow_map(params, kept);
        self.prepare_tiered_effects_reading(queue, params, OutputPart::Scene, read);
        self.forget_output();
        let groups = self.effect_inputs.styled_glow_bind_groups();
        let mut encoder = self.work(device, queue, "calibraw export Glow map tile");
        let timing = stage_timing::begin(device, || self.timed_stage_name("Export Glow map"));
        let bounds = self.creative_input_bounds(params, read);
        self.encode_tone_guide(&mut encoder, bounds.scene.guide);
        self.ensure_output_inputs(&mut encoder, params, scene_part_lights(params));
        let image_in_tex2 = self.encode_creative_input(&mut encoder, params, bounds);
        debug_assert_eq!(image_in_tex2, self.creative_input_in_tex2(params));
        self.dispatch_styled_glow(
            &mut encoder,
            MAP_ACCUMULATE,
            &groups.map_accumulate[usize::from(image_in_tex2)],
        );
        encoder.submit(timing);
    }

    /// Resolves the Glow map every tile added to and builds its levels and
    /// the streaks of `params`, any tile's.
    pub fn finish_export_styled_glow(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &GpuParams,
    ) {
        let groups = self.effect_inputs.styled_glow_bind_groups();
        let mut encoder = self.work(device, queue, "calibraw export Glow map levels");
        self.encode_styled_glow_map_levels(&mut encoder, &groups, params);
        if let Some(map) = self.effect_inputs.styled_glow_map() {
            map.revision.bump();
        }
        encoder.submit(None);
    }
}
