//! GPU inputs that only some effects read, allocated the first time one of
//! them renders: scene depth and the scene map that every depth-reading effect
//! shares, the scene shadow map, the image-light map that Fog and Smoke
//! scatter, the broad light that Surface's Glow changes, the contours and the
//! light that Glow and Neon emit into the scene, the haze map Dehaze applies,
//! the LUT the view pass applies, the scene bake (`scene`), whose working image
//! a pass of this pipeline accumulates, the Glow's pyramids (`styled_glow`) and
//! Lens Blur's textures (`defocus`).
//!
//! Until then the passes that read them are bound to placeholders of one
//! texel, so a pipeline whose edits never use these effects holds none of their
//! memory. The process budget reserves them with the pipeline
//! (`GpuResourceResidency::OnDemand`), so allocating them later cannot exceed
//! it. Once allocated they stay until the pipeline is dropped.
//!
//! The LUT texture is the exception: its size depends on the LUT, so it takes
//! its own reservation when a LUT is uploaded, and pipelines without one
//! reserve nothing for it. A LUT of another size replaces it.
//!
//! Passes bound to these inputs are tagged with an [`InputBoundPass`]; the
//! pipeline takes their bind groups from [`EffectInputs::bind_group`], which
//! follow the allocation.

use super::defocus::{
    DefocusBindGroups, DefocusInputs, DefocusMap, DefocusRead, DefocusSources, DefocusSpans,
    DEFOCUS_PASSES, LOCAL_BINS,
};
use super::graphics_atlas::{GraphicsAtlas, GraphicsAtlasTexture, SlotGraphic};
use super::scene::{
    air_light_layers, SceneAirLightKey, SceneAirLightRegion, SceneAirLightTarget,
    SceneAirLightUniform, SceneBakePrograms, SceneLightPrograms, SceneShadowLightsUniform,
    AIR_LIGHT_FORMAT,
};
use super::styled_glow::{
    StyledGlowBindGroups, StyledGlowInputs, StyledGlowMap, StyledGlowSources, STYLED_GLOW_PASSES,
};
use super::*;

/// The image-light passes: accumulate, resolve, horizontal and vertical blur.
pub(super) const IMAGE_LIGHT_PASSES: usize = 4;
/// The haze passes (haze_analysis.wgsl): accumulate, airlight, transmission
/// and the guided filter's two window passes.
pub(super) const HAZE_PASSES: usize = 5;
/// The broad light passes (tone_analysis.wgsl): accumulate and resolve.
pub(super) const BROAD_LIGHT_PASSES: usize = 2;
/// The scene emission passes (scene_emission.wgsl): the emitter grid, then the
/// light on surfaces and in the volume.
pub(super) const SCENE_EMISSION_PASSES: usize = 3;

/// Coarse maps over the full image that a cropped view or an export tile
/// cannot build from its own region. Each is built from the whole scene with
/// the tone statistics, accumulated by every export tile during the tone
/// prepass, and copied from the full frame by cropped and zoomed views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FullImageMap {
    /// The light sources Fog and Smoke scatter (tone_analysis.wgsl).
    ImageLights,
    /// The airlight and transmission Dehaze applies (haze_analysis.wgsl).
    Haze,
    /// How much of the photo lies on its contours, for Neon's scene light
    /// (tone_analysis.wgsl). Views copy the grid itself; it has no resolve.
    Contours,
    /// The mean light in and around each cell by brightness, for Surface's Glow
    /// (tone_analysis.wgsl).
    BroadLight,
}

impl FullImageMap {
    pub(super) const ALL: [Self; 4] = [
        Self::ImageLights,
        Self::Haze,
        Self::Contours,
        Self::BroadLight,
    ];
}

/// The resources of an allocated [`FullImageMap`].
pub(super) struct FullImageMapResources {
    /// The grid every accumulation pass adds to, cleared before a new image.
    pub(super) cells: wgpu::Buffer,
    /// What a cropped or zoomed view copies from the full frame, in an order
    /// that is the same for every pipeline.
    pub(super) textures: Vec<wgpu::Texture>,
    pub(super) buffers: Vec<wgpu::Buffer>,
}

/// A pass whose bind group follows the allocated effect inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InputBoundPass {
    /// The scene preparation, which applies Dehaze from the haze map.
    ScenePreparation,
    /// The same, reading the scene as mask denoise (mask_denoise.wgsl) left it.
    ScenePreparationDenoised,
    /// The creative effects, reading the first work texture and writing the
    /// second.
    EffectsFromTex1,
    /// The same, reading the second work texture and writing the first.
    EffectsFromTex2,
    /// The view transform and output (`apply_view_node`), which reads the LUT.
    View,
    ViewAfterBlur,
    /// One of the image-light passes, in pass order.
    ImageLights(usize),
    /// One of the haze passes, in pass order.
    Haze(usize),
    /// Accumulation into the contour grid.
    Contours,
    /// Accumulation into the broad light grid, then its resolve.
    BroadLight(usize),
    /// `apply_surface_node`, which reads the broad light.
    Surface,
    /// One of the scene emission passes, in pass order.
    SceneEmission(usize),
    /// Accumulation into the scene bake's working image.
    SceneBakeAccumulation,
    /// One of the Glow's programs, in pass order. The pass list records the
    /// bind group of its first dispatch; `styled_glow` dispatches every one.
    StyledGlow(usize),
    /// One of Lens Blur's programs, in pass order; `defocus` dispatches
    /// every one with its own bind groups.
    Defocus(usize),
}

/// Bind groups of every [`InputBoundPass`].
struct InputBindGroups {
    scene_preparation: wgpu::BindGroup,
    scene_preparation_denoised: wgpu::BindGroup,
    effects_from_tex1: wgpu::BindGroup,
    effects_from_tex2: wgpu::BindGroup,
    view: wgpu::BindGroup,
    view_after_blur: wgpu::BindGroup,
    image_lights: [wgpu::BindGroup; IMAGE_LIGHT_PASSES],
    haze: [wgpu::BindGroup; HAZE_PASSES],
    contours: wgpu::BindGroup,
    broad_light: [wgpu::BindGroup; BROAD_LIGHT_PASSES],
    surface: wgpu::BindGroup,
    scene_emission: [wgpu::BindGroup; SCENE_EMISSION_PASSES],
    scene_bake_accumulation: wgpu::BindGroup,
    styled_glow: StyledGlowBindGroups,
    defocus: DefocusBindGroups,
}

impl InputBindGroups {
    fn get(&self, pass: InputBoundPass) -> &wgpu::BindGroup {
        match pass {
            InputBoundPass::ScenePreparation => &self.scene_preparation,
            InputBoundPass::ScenePreparationDenoised => &self.scene_preparation_denoised,
            InputBoundPass::EffectsFromTex1 => &self.effects_from_tex1,
            InputBoundPass::EffectsFromTex2 => &self.effects_from_tex2,
            InputBoundPass::View => &self.view,
            InputBoundPass::ViewAfterBlur => &self.view_after_blur,
            InputBoundPass::ImageLights(index) => &self.image_lights[index],
            InputBoundPass::Haze(index) => &self.haze[index],
            InputBoundPass::Contours => &self.contours,
            InputBoundPass::BroadLight(index) => &self.broad_light[index],
            InputBoundPass::Surface => &self.surface,
            InputBoundPass::SceneEmission(index) => &self.scene_emission[index],
            InputBoundPass::SceneBakeAccumulation => &self.scene_bake_accumulation,
            InputBoundPass::StyledGlow(program) => self.styled_glow.first(program),
            InputBoundPass::Defocus(program) => self.defocus.first(program),
        }
    }
}

/// The pipeline's own layouts, buffers and views that the input-bound passes
/// also bind. Handles are reference-counted, so keeping them is cheap.
pub(super) struct InputBindingSources {
    pub(super) scene_preparation_layout: wgpu::BindGroupLayout,
    pub(super) creative_layout: wgpu::BindGroupLayout,
    pub(super) view_layout: wgpu::BindGroupLayout,
    pub(super) image_light_layouts: [wgpu::BindGroupLayout; IMAGE_LIGHT_PASSES],
    pub(super) haze_layouts: [wgpu::BindGroupLayout; HAZE_PASSES],
    pub(super) contour_layout: wgpu::BindGroupLayout,
    pub(super) broad_light_layouts: [wgpu::BindGroupLayout; BROAD_LIGHT_PASSES],
    pub(super) surface_layout: wgpu::BindGroupLayout,
    pub(super) scene_emission_layouts: [wgpu::BindGroupLayout; SCENE_EMISSION_PASSES],
    pub(super) scene_bake_accumulation_layout: wgpu::BindGroupLayout,
    pub(super) styled_glow_layouts: [wgpu::BindGroupLayout; STYLED_GLOW_PASSES],
    pub(super) defocus_layouts: [wgpu::BindGroupLayout; DEFOCUS_PASSES],
    pub(super) camera_uniforms: wgpu::Buffer,
    pub(super) mask_data: wgpu::Buffer,
    pub(super) tone_stats: wgpu::Buffer,
    pub(super) profile: wgpu::Buffer,
    pub(super) raw: wgpu::TextureView,
    pub(super) color: wgpu::TextureView,
    pub(super) black: wgpu::TextureView,
    pub(super) tone_guide: wgpu::TextureView,
    pub(super) scene: wgpu::TextureView,
    /// Where the last mask denoise level leaves the scene.
    pub(super) denoised_scene: wgpu::TextureView,
    pub(super) tex1: wgpu::TextureView,
    pub(super) tex2: wgpu::TextureView,
    pub(super) display_linear: wgpu::TextureView,
    /// The display output.
    pub(super) out: wgpu::TextureView,
    pub(super) mask: wgpu::TextureView,
    pub(super) mask_sampler: wgpu::Sampler,
    pub(super) full_image_mask: wgpu::TextureView,
    pub(super) pixelate_blocks: wgpu::TextureView,
    /// Where the last level of the detail pyramid and of Surface's cascade lies.
    pub(super) detail_pyramid: wgpu::TextureView,
}

/// The image-light grid and its maps (tone_analysis.wgsl).
struct ImageLightInputs {
    cells: wgpu::Buffer,
    /// The resolved and finally blurred map media sample; cropped and zoomed
    /// views copy it from the full frame.
    map: wgpu::Texture,
    map_view: wgpu::TextureView,
    _core: wgpu::Texture,
    core_view: wgpu::TextureView,
    _tail: wgpu::Texture,
    tail_view: wgpu::TextureView,
}

impl ImageLightInputs {
    /// Inputs for a grid of `edge` × `edge` cells.
    fn new(device: &wgpu::Device, edge: u32) -> Self {
        let size = texture_size(edge, edge);
        let usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
        let texture = |usage, label| {
            let texture = create_processing_texture(device, size, IMAGE_LIGHT_FORMAT, usage, label);
            let view = default_texture_view(&texture);
            (texture, view)
        };
        let (map, map_view) = texture(
            usage | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            "calibraw full-image image-light map",
        );
        let (core, core_view) = texture(usage, "calibraw image-light halo core");
        let (tail, tail_view) = texture(usage, "calibraw image-light halo tail");
        Self {
            cells: create_gpu_buffer(
                device,
                "calibraw image-light grid",
                image_light_cells_bytes(edge),
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            map,
            map_view,
            _core: core,
            core_view,
            _tail: tail,
            tail_view,
        }
    }
}

/// The contour grid (tone_analysis.wgsl), which the emitter pass reads as it is
/// and cropped and zoomed views copy from the full frame.
struct ContourInputs {
    cells: wgpu::Buffer,
}

impl ContourInputs {
    /// A grid of `edge` × `edge` cells.
    fn new(device: &wgpu::Device, edge: u32) -> Self {
        Self {
            cells: create_gpu_buffer(
                device,
                "calibraw contour grid",
                contour_cells_bytes(edge),
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
        }
    }
}

/// The broad light grid and its map (tone_analysis.wgsl).
struct BroadLightInputs {
    cells: wgpu::Buffer,
    /// The means Surface samples, a layer per brightness; cropped and zoomed
    /// views copy it from the full frame.
    map: wgpu::Texture,
    map_view: wgpu::TextureView,
}

impl BroadLightInputs {
    /// Inputs for a grid of `edge` × `edge` cells with `bins` brightnesses.
    fn new(device: &wgpu::Device, edge: u32, bins: u32) -> Self {
        let map = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("calibraw full-image broad light map"),
            size: wgpu::Extent3d {
                width: edge,
                height: edge,
                depth_or_array_layers: bins,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: BROAD_LIGHT_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[BROAD_LIGHT_FORMAT],
        });
        Self {
            cells: create_gpu_buffer(
                device,
                "calibraw broad light grid",
                broad_light_cells_bytes(edge, bins),
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            map_view: default_texture_view(&map),
            map,
        }
    }
}

/// The light Glow and Neon emit into the scene (scene_emission.wgsl): the
/// emitter grid, and the light on surfaces and in the volume media read, which
/// share one texture. Every pipeline builds them from its own parameters in its
/// output stage.
struct SceneEmissionInputs {
    _emitters: wgpu::Texture,
    emitters_view: wgpu::TextureView,
    _light: wgpu::Texture,
    light_view: wgpu::TextureView,
}

impl SceneEmissionInputs {
    /// Textures for grids of `edge` and `surface_edge` cells along the longer
    /// edge; a texel or two for the placeholders.
    fn new(device: &wgpu::Device, edge: u32, surface_edge: u32, medium_cells: u32) -> Self {
        let usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
        let texture = |width, height, label| {
            let texture = create_processing_texture(
                device,
                texture_size(width, height),
                SCENE_EMISSION_FORMAT,
                usage,
                label,
            );
            let view = default_texture_view(&texture);
            (texture, view)
        };
        let (emitters, emitters_view) = texture(edge, 2 * edge, "calibraw scene emission emitters");
        let (light, light_view) = texture(
            surface_edge.max(edge),
            scene_emission_light_rows(edge, surface_edge, medium_cells),
            "calibraw scene emission light",
        );
        Self {
            _emitters: emitters,
            emitters_view,
            _light: light,
            light_view,
        }
    }
}

/// The haze grid, its airlight and its maps (haze_analysis.wgsl).
struct HazeInputs {
    cells: wgpu::Buffer,
    /// The resolved airlight and added veil Dehaze reads; cropped and zoomed
    /// views copy them from the full frame.
    airlight: wgpu::Buffer,
    /// The transmission per cell, then the guided filter's averaged
    /// coefficients and the depth base Dehaze reads; cropped and zoomed views
    /// copy them.
    map: wgpu::Texture,
    map_view: wgpu::TextureView,
    _work: wgpu::Texture,
    /// The guided filter's coefficients of one window, before averaging, and
    /// the depth base.
    work_view: wgpu::TextureView,
}

impl HazeInputs {
    /// Inputs for a grid of `edge` × `edge` cells.
    fn new(device: &wgpu::Device, edge: u32) -> Self {
        let usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
        let texture = |usage, label| {
            let texture = create_processing_texture(
                device,
                texture_size(edge, edge),
                HAZE_MAP_FORMAT,
                usage,
                label,
            );
            let view = default_texture_view(&texture);
            (texture, view)
        };
        let (map, map_view) = texture(
            usage | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            "calibraw full-image haze map",
        );
        let (work, work_view) = texture(usage, "calibraw haze guided-filter coefficients");
        Self {
            cells: create_gpu_buffer(
                device,
                "calibraw haze grid",
                haze_cells_bytes(edge),
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            airlight: create_gpu_buffer(
                device,
                "calibraw haze airlight",
                HAZE_AIRLIGHT_BYTES,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
            map,
            map_view,
            _work: work,
            work_view,
        }
    }
}

/// The LUT the view pass applies (look_lut.wgsl): `size`³ texels, red along
/// x, green along y and blue along z.
struct LookLutInputs {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: u32,
    /// The LUT the texture holds; `None` until one is written.
    uploaded: Option<LutId>,
    _reservation: Option<GpuBudgetReservation>,
}

impl LookLutInputs {
    fn new(device: &wgpu::Device, size: u32, reservation: Option<GpuBudgetReservation>) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("calibraw look LUT"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: LOOK_LUT_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[LOOK_LUT_FORMAT],
        });
        Self {
            view: default_texture_view(&texture),
            texture,
            size,
            uploaded: None,
            _reservation: reservation,
        }
    }

    /// A texture for `size`³ texels with its budget reservation.
    fn reserved(device: &wgpu::Device, size: u32) -> Result<Self> {
        let reservation = GpuBudgetReservation::acquire_bytes(
            device,
            "LUT texture",
            look_lut_texture_bytes(size)?,
        )?;
        Ok(Self::new(device, size, Some(reservation)))
    }

    fn write(&mut self, queue: &wgpu::Queue, lut: &CubeLut) {
        let texels: Vec<[f32; 4]> = lut
            .table()
            .iter()
            .map(|&[red, green, blue]| [red, green, blue, 1.0])
            .collect();
        let row_bytes = self.size * std::mem::size_of::<[f32; 4]>() as u32;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&texels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes),
                rows_per_image: Some(self.size),
            },
            self.texture.size(),
        );
        self.uploaded = Some(lut.id());
    }
}

/// Views the input-bound passes bind, allocated or placeholder.
struct BoundInputs<'a> {
    image_lights: &'a ImageLightInputs,
    haze: &'a HazeInputs,
    contours: &'a ContourInputs,
    broad_light: &'a BroadLightInputs,
    scene_emission: &'a SceneEmissionInputs,
    look_lut: &'a LookLutInputs,
    graphics: &'a GraphicsAtlasTexture,
    /// What effects read: the placeholder without a depth result.
    scene_bake: SceneBakeBindings<'a>,
    /// What the working-image accumulation fills: the bake whenever there is
    /// one, as a view with a depth result may have a whole image without one
    /// fill it.
    scene_accumulation: SceneAccumulationBindings<'a>,
    air_light: &'a AirLightInputs,
    styled_glow: &'a StyledGlowInputs,
    defocus: &'a DefocusInputs,
}

/// This pipeline's air light (`scene::lights`, air_light.wgsl): a texture
/// array of `groups` light groups over its region, the uniform that says
/// where it lies, and what it was built from. A placeholder of one texel and
/// an all-zero uniform (no air light) is bound until one is built.
pub(super) struct AirLightInputs {
    pub(super) texture: wgpu::Texture,
    view: wgpu::TextureView,
    pub(super) uniforms: wgpu::Buffer,
    pub(super) size: [u32; 2],
    pub(super) groups: u32,
    pub(super) built: Option<SceneAirLightKey>,
    _reservation: Option<GpuBudgetReservation>,
}

impl AirLightInputs {
    fn new(
        device: &wgpu::Device,
        size: [u32; 2],
        groups: u32,
        reservation: Option<GpuBudgetReservation>,
    ) -> Self {
        let layers = air_light_layers(groups);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("calibraw scene air light"),
            size: wgpu::Extent3d {
                width: size[0].max(1),
                height: size[1].max(1),
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: AIR_LIGHT_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("calibraw scene air light"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let uniforms = create_gpu_buffer(
            device,
            "calibraw scene air light uniforms",
            std::mem::size_of::<SceneAirLightUniform>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        Self {
            texture,
            view,
            uniforms,
            size,
            groups,
            built: None,
            _reservation: reservation,
        }
    }

    /// The bytes a texture of `size` and `groups` takes.
    fn bytes(size: [u32; 2], groups: u32) -> u64 {
        u64::from(size[0].max(1))
            * u64::from(size[1].max(1))
            * 8
            * u64::from(air_light_layers(groups))
    }
}

/// What the working-image accumulation binds of the scene bake: the scratch
/// buffer it adds to and the uniforms.
#[derive(Clone, Copy)]
pub(super) struct SceneAccumulationBindings<'a> {
    pub(super) scratch: &'a wgpu::Buffer,
    pub(super) uniforms: &'a wgpu::Buffer,
}

/// What effects bind of the scene bake: its uniforms and layers, its working
/// image and the light bake (scene/geometry.wgsl).
#[derive(Clone, Copy)]
pub(super) struct SceneBakeBindings<'a> {
    pub(super) uniforms: &'a wgpu::Buffer,
    pub(super) layers: &'a wgpu::TextureView,
    /// The working image.
    pub(super) working: &'a wgpu::TextureView,
    pub(super) lights: &'a SceneLightBindings,
}

/// What effects read of the light bake: each surface's visibility and the
/// lights' uniform.
pub(super) struct SceneLightBindings {
    visibility: wgpu::TextureView,
    uniforms: wgpu::Buffer,
}

impl SceneLightBindings {
    /// The light bake's, or placeholders while it does not exist, which no
    /// light reads (the lights' uniform is zero).
    fn new(device: &wgpu::Device, bake: Option<&SceneBake>) -> Self {
        let view = |texture: wgpu::Texture, label: &str| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some(label),
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        Self {
            visibility: bake
                .and_then(SceneBake::visibility_texture)
                .map(|texture| view(texture, "calibraw scene visibility"))
                .unwrap_or_else(|| {
                    const LABEL: &str = "calibraw scene visibility placeholder";
                    let texture = create_processing_texture(
                        device,
                        wgpu::Extent3d {
                            width: 1,
                            height: 1,
                            depth_or_array_layers: 2,
                        },
                        wgpu::TextureFormat::Rgba8Unorm,
                        wgpu::TextureUsages::TEXTURE_BINDING,
                        LABEL,
                    );
                    view(texture, LABEL)
                }),
            uniforms: bake
                .and_then(SceneBake::lights_uniforms)
                .unwrap_or_else(|| {
                    create_gpu_buffer(
                        device,
                        "calibraw scene shadow lights placeholder",
                        std::mem::size_of::<SceneShadowLightsUniform>() as u64,
                        wgpu::BufferUsages::UNIFORM,
                    )
                }),
        }
    }
}

/// Bound for the scene bake until it exists, and for what effects read of it
/// while there is no depth result. Never read: the accumulation runs only for
/// an allocated bake, and effects read the bake only when its uniforms hold a
/// depth result's size, which these leave at zero.
struct PlaceholderSceneBake {
    scratch: wgpu::Buffer,
    uniforms: wgpu::Buffer,
    layers: wgpu::TextureView,
    working: wgpu::TextureView,
    lights: SceneLightBindings,
}

impl PlaceholderSceneBake {
    fn new(device: &wgpu::Device) -> Self {
        let layers = create_processing_texture(
            device,
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: SCENE_BAKE_LAYERS,
            },
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::TEXTURE_BINDING,
            "calibraw scene bake layers placeholder",
        )
        .create_view(&wgpu::TextureViewDescriptor {
            label: Some("calibraw scene bake layers placeholder"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        Self {
            scratch: create_gpu_buffer(
                device,
                "calibraw scene bake scratch placeholder",
                16,
                wgpu::BufferUsages::STORAGE,
            ),
            uniforms: create_gpu_buffer(
                device,
                "calibraw scene bake uniforms placeholder",
                std::mem::size_of::<SceneBakeUniforms>() as u64,
                wgpu::BufferUsages::UNIFORM,
            ),
            layers,
            working: create_processing_texture(
                device,
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                wgpu::TextureFormat::Rgba16Float,
                wgpu::TextureUsages::TEXTURE_BINDING,
                "calibraw scene working image placeholder",
            )
            .create_view(&wgpu::TextureViewDescriptor::default()),
            lights: SceneLightBindings::new(device, None),
        }
    }

    fn accumulation_bindings(&self) -> SceneAccumulationBindings<'_> {
        SceneAccumulationBindings {
            scratch: &self.scratch,
            uniforms: &self.uniforms,
        }
    }

    fn bindings(&self) -> SceneBakeBindings<'_> {
        SceneBakeBindings {
            uniforms: &self.uniforms,
            layers: &self.layers,
            working: &self.working,
            lights: &self.lights,
        }
    }
}

impl InputBindingSources {
    fn bind_groups(&self, device: &wgpu::Device, inputs: &BoundInputs<'_>) -> InputBindGroups {
        let haze = inputs.haze;
        let (styled_glow_near, styled_glow_map) = inputs.styled_glow.creative_views();
        let defocus = inputs.defocus.bind_groups(
            device,
            &DefocusSources {
                layouts: &self.defocus_layouts,
                camera_uniforms: &self.camera_uniforms,
                mask_data: &self.mask_data,
                profile: &self.profile,
                scene: &self.scene,
                tex1: &self.tex1,
                mask: &self.mask,
                mask_sampler: &self.mask_sampler,
                scene_bake_uniforms: inputs.scene_bake.uniforms,
                scene_bake_layers: inputs.scene_bake.layers,
                scene_working_image: inputs.scene_bake.working,
            },
        );
        let scene_preparation = |label: &str, scene: &wgpu::TextureView| {
            create_bind_group(
                device,
                label,
                &self.scene_preparation_layout,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    texture_binding(1, &self.raw),
                    texture_binding(2, &self.color),
                    texture_binding(19, &self.black),
                    texture_binding(11, scene),
                    texture_binding(21, &self.tex1),
                    buffer_binding(16, &self.tone_stats),
                    texture_binding(17, &self.tone_guide),
                    buffer_binding(20, &self.profile),
                    texture_binding(27, &self.mask),
                    sampler_binding(28, &self.mask_sampler),
                    buffer_binding(33, &self.mask_data),
                    buffer_binding(54, &haze.airlight),
                    texture_binding(60, &haze.map_view),
                ],
            )
        };
        // Every pass of effects binds the same scene, so an effect may read any
        // of it whichever pass it runs in.
        let effects = |label: &str, input: &wgpu::TextureView, output: &wgpu::TextureView| {
            create_bind_group(
                device,
                label,
                &self.creative_layout,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    texture_binding(11, &self.scene),
                    texture_binding(24, input),
                    texture_binding(25, output),
                    texture_binding(30, &self.display_linear),
                    texture_binding(27, &self.mask),
                    sampler_binding(28, &self.mask_sampler),
                    buffer_binding(33, &self.mask_data),
                    texture_binding(34, &self.full_image_mask),
                    buffer_binding(16, &self.tone_stats),
                    texture_binding(36, &self.pixelate_blocks),
                    texture_binding(45, &inputs.image_lights.map_view),
                    texture_binding(83, &inputs.scene_emission.light_view),
                    buffer_binding(85, inputs.scene_bake.uniforms),
                    buffer_binding(104, &inputs.scene_bake.lights.uniforms),
                    texture_binding(112, &inputs.scene_bake.lights.visibility),
                    texture_binding(113, inputs.scene_bake.layers),
                    texture_binding(117, inputs.scene_bake.working),
                    texture_binding(114, &inputs.air_light.view),
                    buffer_binding(115, &inputs.air_light.uniforms),
                    buffer_binding(20, &self.profile),
                    texture_binding(118, styled_glow_near),
                    texture_binding(119, styled_glow_map),
                    texture_binding(124, &defocus.result),
                ],
            )
        };
        let view = |label: &str, input: &wgpu::TextureView| {
            create_bind_group(
                device,
                label,
                &self.view_layout,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    texture_binding(12, &self.out),
                    texture_binding(26, input),
                    buffer_binding(16, &self.tone_stats),
                    buffer_binding(20, &self.profile),
                    texture_binding(27, &self.mask),
                    sampler_binding(28, &self.mask_sampler),
                    texture_binding(29, &self.display_linear),
                    buffer_binding(33, &self.mask_data),
                    texture_binding(61, &inputs.look_lut.view),
                    texture_binding(62, &inputs.graphics.view),
                ],
            )
        };
        let lights = inputs.image_lights;
        let [accumulate, resolve, horizontal, vertical] = &self.image_light_layouts;
        let image_lights = [
            create_bind_group(
                device,
                "bg image-light accumulation",
                accumulate,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    texture_binding(11, &self.scene),
                    buffer_binding(20, &self.profile),
                    buffer_binding(38, &lights.cells),
                ],
            ),
            create_bind_group(
                device,
                "bg image-light resolve",
                resolve,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    buffer_binding(16, &self.tone_stats),
                    buffer_binding(38, &lights.cells),
                    texture_binding(39, &lights.map_view),
                ],
            ),
            create_bind_group(
                device,
                "bg image-light horizontal blur",
                horizontal,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    texture_binding(40, &lights.map_view),
                    texture_binding(41, &lights.core_view),
                    texture_binding(42, &lights.tail_view),
                ],
            ),
            create_bind_group(
                device,
                "bg image-light vertical blur",
                vertical,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    texture_binding(43, &lights.core_view),
                    texture_binding(44, &lights.tail_view),
                    texture_binding(39, &lights.map_view),
                ],
            ),
        ];
        let [accumulate, airlight, transmission, coefficients, smooth] = &self.haze_layouts;
        let haze_groups = [
            create_bind_group(
                device,
                "bg haze accumulation",
                accumulate,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    texture_binding(11, &self.scene),
                    buffer_binding(20, &self.profile),
                    buffer_binding(52, &haze.cells),
                ],
            ),
            create_bind_group(
                device,
                "bg haze airlight",
                airlight,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    buffer_binding(16, &self.tone_stats),
                    buffer_binding(52, &haze.cells),
                    buffer_binding(53, &haze.airlight),
                ],
            ),
            create_bind_group(
                device,
                "bg haze transmission",
                transmission,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    buffer_binding(52, &haze.cells),
                    buffer_binding(54, &haze.airlight),
                    texture_binding(55, &haze.map_view),
                ],
            ),
            create_bind_group(
                device,
                "bg haze guided-filter coefficients",
                coefficients,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    buffer_binding(52, &haze.cells),
                    texture_binding(56, &haze.map_view),
                    texture_binding(57, &haze.work_view),
                ],
            ),
            create_bind_group(
                device,
                "bg haze coefficient smoothing",
                smooth,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    texture_binding(58, &haze.work_view),
                    texture_binding(59, &haze.map_view),
                ],
            ),
        ];
        let contours = create_bind_group(
            device,
            "bg contour accumulation",
            &self.contour_layout,
            &[
                buffer_binding(0, &self.camera_uniforms),
                texture_binding(11, &self.scene),
                buffer_binding(20, &self.profile),
                buffer_binding(78, &inputs.contours.cells),
            ],
        );
        let [accumulate, resolve] = &self.broad_light_layouts;
        let broad_light = [
            create_bind_group(
                device,
                "bg broad light accumulation",
                accumulate,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    texture_binding(11, &self.scene),
                    buffer_binding(20, &self.profile),
                    buffer_binding(141, &inputs.broad_light.cells),
                ],
            ),
            create_bind_group(
                device,
                "bg broad light resolve",
                resolve,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    buffer_binding(141, &inputs.broad_light.cells),
                    texture_binding(142, &inputs.broad_light.map_view),
                ],
            ),
        ];
        let surface = create_bind_group(
            device,
            "bg Surface",
            &self.surface_layout,
            &[
                buffer_binding(0, &self.camera_uniforms),
                texture_binding(17, &self.tone_guide),
                texture_binding(22, &self.tex2),
                texture_binding(23, &self.tex1),
                texture_binding(27, &self.mask),
                sampler_binding(28, &self.mask_sampler),
                buffer_binding(33, &self.mask_data),
                texture_binding(50, &self.detail_pyramid),
                texture_binding(143, &inputs.broad_light.map_view),
            ],
        );
        let emission = inputs.scene_emission;
        let [emitters, surfaces, volume] = &self.scene_emission_layouts;
        let scene_emission = [
            create_bind_group(
                device,
                "bg scene emission emitters",
                emitters,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    sampler_binding(28, &self.mask_sampler),
                    buffer_binding(33, &self.mask_data),
                    texture_binding(34, &self.full_image_mask),
                    buffer_binding(85, inputs.scene_bake.uniforms),
                    texture_binding(113, inputs.scene_bake.layers),
                    buffer_binding(78, &inputs.contours.cells),
                    texture_binding(79, &emission.emitters_view),
                ],
            ),
            create_bind_group(
                device,
                "bg scene emission on surfaces",
                surfaces,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    buffer_binding(16, &self.tone_stats),
                    buffer_binding(85, inputs.scene_bake.uniforms),
                    texture_binding(113, inputs.scene_bake.layers),
                    texture_binding(80, &emission.emitters_view),
                    texture_binding(81, &emission.light_view),
                ],
            ),
            create_bind_group(
                device,
                "bg scene emission volume",
                volume,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    buffer_binding(16, &self.tone_stats),
                    buffer_binding(85, inputs.scene_bake.uniforms),
                    texture_binding(80, &emission.emitters_view),
                    texture_binding(81, &emission.light_view),
                ],
            ),
        ];
        InputBindGroups {
            scene_preparation: scene_preparation("bg adjustment preparation", &self.scene),
            scene_preparation_denoised: scene_preparation(
                "bg adjustment preparation after mask denoise",
                &self.denoised_scene,
            ),
            effects_from_tex1: effects("bg scene effects from tex1", &self.tex1, &self.tex2),
            effects_from_tex2: effects("bg scene effects from tex2", &self.tex2, &self.tex1),
            view: view("bg scene look view and output", &self.tex2),
            view_after_blur: view("bg scene look view and output after mask Blur", &self.tex1),
            image_lights,
            haze: haze_groups,
            contours,
            broad_light,
            surface,
            scene_emission,
            scene_bake_accumulation: create_bind_group(
                device,
                "bg scene bake accumulation",
                &self.scene_bake_accumulation_layout,
                &[
                    buffer_binding(0, &self.camera_uniforms),
                    texture_binding(11, &self.scene),
                    buffer_binding(20, &self.profile),
                    buffer_binding(84, inputs.scene_accumulation.scratch),
                    buffer_binding(85, inputs.scene_accumulation.uniforms),
                ],
            ),
            styled_glow: inputs.styled_glow.bind_groups(
                device,
                &StyledGlowSources {
                    layouts: &self.styled_glow_layouts,
                    camera_uniforms: &self.camera_uniforms,
                    mask_data: &self.mask_data,
                    tex1: &self.tex1,
                    tex2: &self.tex2,
                    mask: &self.mask,
                    mask_sampler: &self.mask_sampler,
                },
            ),
            defocus,
        }
    }
}

struct Allocated {
    image_lights: Option<ImageLightInputs>,
    haze: Option<HazeInputs>,
    contours: Option<ContourInputs>,
    broad_light: Option<BroadLightInputs>,
    scene_emission: Option<SceneEmissionInputs>,
    look_lut: Option<LookLutInputs>,
    /// The LUT that last failed to upload and why, so it is not retried for
    /// every render.
    look_lut_failure: Option<(LutId, String)>,
    /// The text and images Text and Image draw.
    graphics: GraphicsAtlas,
    /// This pipeline's scene bake, or the whole image's that a view of part
    /// of it shares.
    scene_bake: Option<Arc<SceneBake>>,
    /// Whether the parameters uploaded last hold a depth result. Without one
    /// effects must not see the geometry of an earlier one, which the bake
    /// keeps for the views that share it and for an undo that brings it back.
    has_scene_depth: bool,
    /// The bake's light revision the bind groups hold (`SceneBake::lights_revision`).
    bound_lights_revision: u64,
    /// This pipeline's air light, when an effect reads it.
    air_light: Option<AirLightInputs>,
    styled_glow: StyledGlowInputs,
    defocus: DefocusInputs,
    bind_groups: InputBindGroups,
}

pub(super) struct EffectInputs {
    device: wgpu::Device,
    sources: InputBindingSources,
    placeholder_image_lights: ImageLightInputs,
    placeholder_haze: HazeInputs,
    placeholder_contours: ContourInputs,
    placeholder_broad_light: BroadLightInputs,
    placeholder_scene_emission: SceneEmissionInputs,
    placeholder_look_lut: LookLutInputs,
    placeholder_graphics: GraphicsAtlasTexture,
    placeholder_scene_bake: PlaceholderSceneBake,
    placeholder_air_light: AirLightInputs,
    /// The scene bake's and light bake's programs, compiled on this
    /// pipeline's first bake. Held here because `SceneBakePrograms::shared`
    /// keeps only weak references: without an owner every render compiled
    /// them again (about 45 ms each on a desktop GPU).
    scene_programs: Mutex<Option<Arc<SceneBakePrograms>>>,
    pipeline_cache: Option<Arc<PersistentGpuPipelineCache>>,
    allocated: Mutex<Allocated>,
}

impl EffectInputs {
    /// Inputs with nothing allocated yet: passes bind the placeholders.
    pub(super) fn new(
        device: &wgpu::Device,
        sources: InputBindingSources,
        pipeline_cache: Option<Arc<PersistentGpuPipelineCache>>,
    ) -> Self {
        let placeholder_image_lights = ImageLightInputs::new(device, 1);
        let placeholder_haze = HazeInputs::new(device, 1);
        let placeholder_contours = ContourInputs::new(device, 1);
        // Never read: Surface skips it unless its Glow is set.
        let placeholder_broad_light = BroadLightInputs::new(device, 1, 1);
        // Never read: receivers skip the light unless an effect emits it.
        let placeholder_scene_emission = SceneEmissionInputs::new(device, 1, 1, 1);
        // Never read: the view pass skips the LUT unless one was uploaded.
        let placeholder_look_lut = LookLutInputs::new(device, 1, None);
        // Never read: the view pass draws no block without an atlas place.
        let placeholder_graphics = GraphicsAtlasTexture::new(device, [1, 1], None);
        let placeholder_scene_bake = PlaceholderSceneBake::new(device);
        let placeholder_air_light = AirLightInputs::new(device, [1, 1], 1, None);
        let styled_glow = StyledGlowInputs::new(device);
        let defocus = DefocusInputs::new(device);
        let bind_groups = sources.bind_groups(
            device,
            &BoundInputs {
                image_lights: &placeholder_image_lights,
                haze: &placeholder_haze,
                contours: &placeholder_contours,
                broad_light: &placeholder_broad_light,
                scene_emission: &placeholder_scene_emission,
                look_lut: &placeholder_look_lut,
                graphics: &placeholder_graphics,
                scene_bake: placeholder_scene_bake.bindings(),
                scene_accumulation: placeholder_scene_bake.accumulation_bindings(),
                air_light: &placeholder_air_light,
                styled_glow: &styled_glow,
                defocus: &defocus,
            },
        );
        Self {
            device: device.clone(),
            sources,
            placeholder_image_lights,
            placeholder_haze,
            placeholder_contours,
            placeholder_broad_light,
            placeholder_scene_emission,
            placeholder_look_lut,
            placeholder_graphics,
            placeholder_scene_bake,
            placeholder_air_light,
            scene_programs: Mutex::new(None),
            pipeline_cache,
            allocated: Mutex::new(Allocated {
                image_lights: None,
                haze: None,
                contours: None,
                broad_light: None,
                scene_emission: None,
                look_lut: None,
                look_lut_failure: None,
                graphics: GraphicsAtlas::default(),
                scene_bake: None,
                has_scene_depth: false,
                bound_lights_revision: 0,
                air_light: None,
                styled_glow,
                defocus,
                bind_groups,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Allocated> {
        self.allocated
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The current bind group of `pass`.
    /// `pass`'s bind group. The light bake allocates its visibility within the
    /// scene bake, which views of part of the image share, so the bind groups
    /// follow it here.
    pub(super) fn bind_group(&self, pass: InputBoundPass) -> wgpu::BindGroup {
        let mut allocated = self.lock();
        let revision = allocated
            .scene_bake
            .as_ref()
            .map_or(0, |bake| bake.lights_revision());
        if revision != allocated.bound_lights_revision {
            self.rebind(&mut allocated);
        }
        allocated.bind_groups.get(pass).clone()
    }

    /// Allocates the scene emission textures unless they exist.
    pub(super) fn allocate_scene_emission(&self) {
        let mut allocated = self.lock();
        if allocated.scene_emission.is_some() {
            return;
        }
        allocated.scene_emission = Some(SceneEmissionInputs::new(
            &self.device,
            SCENE_EMISSION_GRID_LONG,
            SCENE_EMISSION_SURFACE_GRID_LONG,
            MEDIUM_CELLS,
        ));
        self.rebind(&mut allocated);
    }

    /// Allocates `map`'s grid and outputs unless they exist.
    pub(super) fn allocate_full_image_map(&self, map: FullImageMap) {
        let mut allocated = self.lock();
        match map {
            FullImageMap::ImageLights => {
                if allocated.image_lights.is_some() {
                    return;
                }
                allocated.image_lights =
                    Some(ImageLightInputs::new(&self.device, IMAGE_LIGHT_GRID_LONG));
            }
            FullImageMap::Haze => {
                if allocated.haze.is_some() {
                    return;
                }
                allocated.haze = Some(HazeInputs::new(&self.device, HAZE_GRID_LONG));
            }
            FullImageMap::Contours => {
                if allocated.contours.is_some() {
                    return;
                }
                allocated.contours = Some(ContourInputs::new(&self.device, CONTOUR_GRID_LONG));
            }
            FullImageMap::BroadLight => {
                if allocated.broad_light.is_some() {
                    return;
                }
                allocated.broad_light = Some(BroadLightInputs::new(
                    &self.device,
                    BROAD_LIGHT_GRID_LONG,
                    BROAD_LIGHT_BINS,
                ));
            }
        }
        self.rebind(&mut allocated);
    }

    /// Writes `lut` to the LUT texture unless it already holds it, first
    /// allocating a texture of the LUT's size when the current one differs.
    pub(super) fn upload_look_lut(&self, queue: &wgpu::Queue, lut: &CubeLut) -> Result<()> {
        let mut allocated = self.lock();
        if allocated
            .look_lut
            .as_ref()
            .is_some_and(|inputs| inputs.uploaded == Some(lut.id()))
        {
            return Ok(());
        }
        if let Some((id, message)) = &allocated.look_lut_failure {
            if *id == lut.id() {
                return Err(anyhow!("{message}"));
            }
        }
        if allocated
            .look_lut
            .as_ref()
            .is_none_or(|inputs| inputs.size != lut.size())
        {
            // Release the previous texture's reservation before taking one
            // for the new size.
            allocated.look_lut = None;
            let replacement = LookLutInputs::reserved(&self.device, lut.size());
            let failure = replacement.as_ref().err().map(|error| format!("{error:#}"));
            allocated.look_lut = replacement.ok();
            self.rebind(&mut allocated);
            if let Some(message) = failure {
                allocated.look_lut_failure = Some((lut.id(), message.clone()));
                return Err(anyhow!(message));
            }
        }
        if let Some(inputs) = allocated.look_lut.as_mut() {
            inputs.write(queue, lut);
        }
        allocated.look_lut_failure = None;
        Ok(())
    }

    /// Uploads what `graphics` draw to the graphics atlas and writes their
    /// places into `slots` (`GraphicsAtlas::prepare`), for an output frame of
    /// `frame` pixels.
    pub(super) fn prepare_graphics(
        &self,
        queue: &wgpu::Queue,
        slots: &mut [MaskData],
        graphics: &[SlotGraphic],
        frame: [f32; 2],
    ) -> Result<()> {
        let mut allocated = self.lock();
        let prepared = allocated
            .graphics
            .prepare(&self.device, queue, slots, graphics, frame);
        // A failure may have released the texture.
        if !matches!(prepared, Ok(false)) {
            self.rebind(&mut allocated);
        }
        prepared.map(|_| ())
    }

    pub(super) fn clear_graphics(&self) {
        let mut allocated = self.lock();
        if allocated.graphics.texture().is_some() {
            allocated.graphics = GraphicsAtlas::default();
            self.rebind(&mut allocated);
        }
    }

    fn rebind(&self, allocated: &mut Allocated) {
        let revision = allocated
            .scene_bake
            .as_ref()
            .map_or(0, |bake| bake.lights_revision());
        let scene_bake = allocated.scene_bake.clone();
        // Taking the lights can wait for a worker that encodes them, so not
        // for effects that do not read the bake.
        let read_bake = scene_bake
            .as_deref()
            .filter(|_| allocated.has_scene_depth)
            .map(|bake| (bake, SceneLightBindings::new(&self.device, Some(bake))));
        allocated.bind_groups = self.sources.bind_groups(
            &self.device,
            &BoundInputs {
                image_lights: allocated
                    .image_lights
                    .as_ref()
                    .unwrap_or(&self.placeholder_image_lights),
                haze: allocated.haze.as_ref().unwrap_or(&self.placeholder_haze),
                contours: allocated
                    .contours
                    .as_ref()
                    .unwrap_or(&self.placeholder_contours),
                broad_light: allocated
                    .broad_light
                    .as_ref()
                    .unwrap_or(&self.placeholder_broad_light),
                scene_emission: allocated
                    .scene_emission
                    .as_ref()
                    .unwrap_or(&self.placeholder_scene_emission),
                look_lut: allocated
                    .look_lut
                    .as_ref()
                    .unwrap_or(&self.placeholder_look_lut),
                graphics: allocated
                    .graphics
                    .texture()
                    .unwrap_or(&self.placeholder_graphics),
                scene_bake: match &read_bake {
                    Some((bake, lights)) => bake.bindings(lights),
                    None => self.placeholder_scene_bake.bindings(),
                },
                scene_accumulation: match &scene_bake {
                    Some(bake) => bake.accumulation_bindings(),
                    None => self.placeholder_scene_bake.accumulation_bindings(),
                },
                air_light: allocated
                    .air_light
                    .as_ref()
                    .unwrap_or(&self.placeholder_air_light),
                styled_glow: &allocated.styled_glow,
                defocus: &allocated.defocus,
            },
        );
        allocated.bound_lights_revision = revision;
    }

    /// Notes whether the parameters hold a depth result, without which effects
    /// see no geometry, whatever the bake holds.
    pub(super) fn set_scene_depth_present(&self, present: bool) {
        let mut allocated = self.lock();
        if allocated.has_scene_depth == present {
            return;
        }
        allocated.has_scene_depth = present;
        if allocated.scene_bake.is_some() {
            self.rebind(&mut allocated);
        }
    }

    /// The scene bake of `size`, allocated unless one of that size exists.
    /// `None` when it does not fit the GPU budget.
    pub(super) fn allocate_scene_bake(&self, size: [u32; 2]) -> Result<Arc<SceneBake>> {
        let mut allocated = self.lock();
        if let Some(bake) = allocated
            .scene_bake
            .as_ref()
            .filter(|bake| bake.size() == size)
        {
            return Ok(Arc::clone(bake));
        }
        // Release the previous bake's reservation before taking one for the
        // new size.
        allocated.scene_bake = None;
        let bake = SceneBake::new(&self.device, size).map(Arc::new);
        allocated.scene_bake = bake.as_ref().ok().cloned();
        self.rebind(&mut allocated);
        bake
    }

    /// Encodes the air light of `region` for `groups` light groups into this
    /// pipeline's texture, allocating or growing it first (the process budget
    /// may refuse, which leaves the placeholder bound and no air light).
    pub(super) fn encode_air_light(
        &self,
        encoder: &mut super::WorkEncoder<'_>,
        bake: &SceneBake,
        programs: &SceneLightPrograms,
        region: SceneAirLightRegion,
    ) -> Result<()> {
        let groups = bake.air_light_groups();
        if groups == 0 {
            return Ok(());
        }
        let mut allocated = self.lock();
        let fits = allocated
            .air_light
            .as_ref()
            .is_some_and(|air| air.size == region.size && air.groups == groups);
        if !fits {
            allocated.air_light = None;
            let reservation = GpuBudgetReservation::acquire_bytes(
                &self.device,
                "scene air light",
                AirLightInputs::bytes(region.size, groups),
            );
            let reservation = reservation.map(|reservation| {
                allocated.air_light = Some(AirLightInputs::new(
                    &self.device,
                    region.size,
                    groups,
                    Some(reservation),
                ));
            });
            self.rebind(&mut allocated);
            reservation?;
        }
        let Some(air) = allocated.air_light.as_mut() else {
            return Ok(());
        };
        let target = SceneAirLightTarget {
            texture: &air.texture,
            uniforms: &air.uniforms,
        };
        let built =
            bake.encode_air_light(&self.device, encoder, programs, &target, region, air.built);
        air.built = built;
        Ok(())
    }

    /// Allocates the Glow's near pyramid for `layers` slots of an image of
    /// `image` pixels unless one that holds them exists.
    pub(super) fn allocate_styled_glow_near(&self, image: [u32; 2], layers: u32) -> Result<()> {
        let mut allocated = self.lock();
        if allocated.styled_glow.near_fits(image, layers) {
            return Ok(());
        }
        let result = allocated
            .styled_glow
            .allocate_near(&self.device, image, layers);
        self.rebind(&mut allocated);
        result
    }

    /// Allocates a Glow map of this pipeline's own, of `grid` cells for
    /// `layers` slots, with sums for tiles to add to if `summed`, unless one
    /// that holds them exists.
    pub(super) fn allocate_styled_glow_map(
        &self,
        grid: [u32; 2],
        summed: bool,
        layers: u32,
    ) -> Result<()> {
        let mut allocated = self.lock();
        if allocated.styled_glow.owned_map_fits(grid, summed, layers) {
            return Ok(());
        }
        let result = allocated
            .styled_glow
            .allocate_map(&self.device, grid, summed, layers);
        self.rebind(&mut allocated);
        result
    }

    /// Shares `map`, the whole image's, with this view of part of it.
    pub(super) fn share_styled_glow_map(&self, map: &Arc<StyledGlowMap>) {
        let mut allocated = self.lock();
        if allocated.styled_glow.share_map(map) {
            self.rebind(&mut allocated);
        }
    }

    /// The Glow map this pipeline builds or shares.
    pub(super) fn styled_glow_map(&self) -> Option<Arc<StyledGlowMap>> {
        self.lock().styled_glow.shared_map()
    }

    /// The build of the Glow map this pipeline reads, if it binds one.
    pub(super) fn styled_glow_map_build(&self) -> Option<u64> {
        self.lock().styled_glow.map_revision()
    }

    /// Whether the bound Glow map holds `layers` slots.
    pub(super) fn styled_glow_map_holds(&self, layers: u32) -> bool {
        self.lock().styled_glow.map_holds(layers)
    }

    /// Whether this pipeline builds the Glow map it binds.
    pub(super) fn owns_styled_glow_map(&self) -> bool {
        self.lock().styled_glow.owns_map()
    }

    /// The bind groups of the Glow's passes.
    pub(super) fn styled_glow_bind_groups(&self) -> StyledGlowBindGroups {
        self.lock().bind_groups.styled_glow.clone()
    }

    /// Allocates Lens Blur's local textures for `layers` slots of an image of
    /// `image` pixels whose full image's shorter edge is `short` pixels,
    /// unless ones that hold them exist.
    pub(super) fn allocate_defocus_local(
        &self,
        image: [u32; 2],
        short: u32,
        levels: [u32; LOCAL_BINS],
        layers: u32,
    ) -> Result<()> {
        let mut allocated = self.lock();
        if allocated.defocus.local_fits(image, short, levels, layers) {
            return Ok(());
        }
        let result = allocated
            .defocus
            .allocate_local(&self.device, image, short, levels, layers);
        self.rebind(&mut allocated);
        result
    }

    /// Allocates a Lens Blur map of this pipeline's own, of `grid` cells for
    /// `layers` slots, unless one that holds them exists.
    pub(super) fn allocate_defocus_map(&self, grid: [u32; 2], layers: u32) -> Result<()> {
        let mut allocated = self.lock();
        if allocated.defocus.owned_map_fits(grid, layers) {
            return Ok(());
        }
        let result = allocated.defocus.allocate_map(&self.device, grid, layers);
        self.rebind(&mut allocated);
        result
    }

    /// Shares `map`, the whole image's, with this view of part of it.
    pub(super) fn share_defocus_map(&self, map: &Arc<DefocusMap>) {
        let mut allocated = self.lock();
        if allocated.defocus.share_map(map) {
            self.rebind(&mut allocated);
        }
    }

    /// The Lens Blur map this pipeline builds or shares.
    pub(super) fn defocus_map(&self) -> Option<Arc<DefocusMap>> {
        self.lock().defocus.shared_map()
    }

    /// The build of the Lens Blur map this pipeline reads, if it binds one.
    pub(super) fn defocus_map_build(&self) -> Option<u64> {
        self.lock().defocus.map_revision()
    }

    /// Whether the bound Lens Blur map holds `layers` slots.
    pub(super) fn defocus_map_holds(&self, layers: u32) -> bool {
        self.lock().defocus.map_holds(layers)
    }

    /// Whether this pipeline builds the Lens Blur map it binds.
    pub(super) fn owns_defocus_map(&self) -> bool {
        self.lock().defocus.owns_map()
    }

    /// Writes Lens Blur's pass uniforms for a render that reads `read` of
    /// the result in a tile at `tile_origin`; `map_long` is the map grid's
    /// longer edge while no map is bound.
    pub(super) fn write_defocus_uniforms(
        &self,
        queue: &wgpu::Queue,
        map_ready: bool,
        map_long: u32,
        read: DefocusRead,
        tile_origin: [i32; 2],
    ) {
        self.lock()
            .defocus
            .write_uniforms(queue, map_ready, map_long, read, tile_origin);
    }

    /// What Lens Blur's gathers and composite cover in the render whose
    /// uniforms were written last; `None` for all of their textures.
    pub(super) fn defocus_spans(&self) -> Option<DefocusSpans> {
        self.lock().defocus.spans()
    }

    /// The bind groups of Lens Blur's passes.
    pub(super) fn defocus_bind_groups(&self) -> DefocusBindGroups {
        self.lock().bind_groups.defocus.clone()
    }

    /// Shares `bake`, the whole image's, with this view of part of it.
    /// Returns whether it replaced another one or none.
    pub(super) fn share_scene_bake(&self, bake: &Arc<SceneBake>) -> bool {
        let mut allocated = self.lock();
        if allocated
            .scene_bake
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, bake))
        {
            return false;
        }
        allocated.scene_bake = Some(Arc::clone(bake));
        self.rebind(&mut allocated);
        true
    }

    pub(super) fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The scene programs of this pipeline's device, compiled on first use
    /// and kept for the pipeline's lifetime.
    pub(super) fn scene_programs(&self) -> Result<Arc<SceneBakePrograms>> {
        let mut programs = self
            .scene_programs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(programs) = programs.as_ref() {
            return Ok(Arc::clone(programs));
        }
        let shared = SceneBakePrograms::shared(&self.device, self.pipeline_cache.as_deref())?;
        *programs = Some(Arc::clone(&shared));
        Ok(shared)
    }

    /// The scene bake, once allocated or shared.
    pub(super) fn scene_bake(&self) -> Option<Arc<SceneBake>> {
        self.lock().scene_bake.clone()
    }

    /// `map`'s grid and outputs, once allocated.
    pub(super) fn full_image_map(&self, map: FullImageMap) -> Option<FullImageMapResources> {
        let allocated = self.lock();
        match map {
            FullImageMap::ImageLights => {
                allocated
                    .image_lights
                    .as_ref()
                    .map(|lights| FullImageMapResources {
                        cells: lights.cells.clone(),
                        textures: vec![lights.map.clone()],
                        buffers: Vec::new(),
                    })
            }
            FullImageMap::Haze => allocated.haze.as_ref().map(|haze| FullImageMapResources {
                cells: haze.cells.clone(),
                textures: vec![haze.map.clone()],
                buffers: vec![haze.airlight.clone()],
            }),
            FullImageMap::Contours => {
                allocated
                    .contours
                    .as_ref()
                    .map(|contours| FullImageMapResources {
                        cells: contours.cells.clone(),
                        textures: Vec::new(),
                        buffers: vec![contours.cells.clone()],
                    })
            }
            FullImageMap::BroadLight => {
                allocated
                    .broad_light
                    .as_ref()
                    .map(|broad_light| FullImageMapResources {
                        cells: broad_light.cells.clone(),
                        textures: vec![broad_light.map.clone()],
                        buffers: Vec::new(),
                    })
            }
        }
    }
}
