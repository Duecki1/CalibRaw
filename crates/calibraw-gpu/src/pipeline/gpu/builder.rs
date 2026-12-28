use anyhow::{anyhow, Context, Result};
use naga_oil::compose::ShaderDefValue;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::*;

mod bind_groups;
mod layouts;
mod passes;
mod surfaces;
pub(super) use bind_groups::*;
pub(super) use layouts::*;
pub(super) use passes::*;
pub(super) use surfaces::*;

pub(super) fn tone_guide_axis_cell_count(origin: i32, extent: u32, cell_size: u32) -> u32 {
    let cell_size = cell_size.max(1);
    let phase = origin.rem_euclid(cell_size as i32) as u32;
    phase.saturating_add(extent).div_ceil(cell_size).max(1)
}

/// Shared WGSL composer for one `(device, work_format, cfa_kind)` pipeline
/// template, built lazily on first shader demand and shared between entry
/// shaders and effect-set specializations (`EffectModules`).
pub(super) struct ShaderLibrary {
    device: wgpu::Device,
    work_format: wgpu::TextureFormat,
    cfa_kind: CfaKind,
    manager: Mutex<Option<ShaderManager>>,
}

impl ShaderLibrary {
    pub(super) fn new(
        device: &wgpu::Device,
        work_format: wgpu::TextureFormat,
        cfa_kind: CfaKind,
    ) -> Arc<Self> {
        Arc::new(Self {
            device: device.clone(),
            work_format,
            cfa_kind,
            manager: Mutex::new(None),
        })
    }

    /// Composes and creates a `wgpu::ShaderModule` for `source` with `shader_defs`,
    /// reusing this library's single initialized `ShaderManager`.
    pub(super) fn create_module_with_defs(
        &self,
        label: &'static str,
        source: &str,
        file_name: &'static str,
        shader_defs: HashMap<String, ShaderDefValue>,
    ) -> Result<wgpu::ShaderModule> {
        let mut guard = self.manager.lock().unwrap_or_else(PoisonError::into_inner);
        let manager = match guard.as_mut() {
            Some(manager) => manager,
            None => guard.insert(
                ShaderManager::new(self.work_format, self.cfa_kind)
                    .context("initialize WGSL shader composer")?,
            ),
        };
        manager.create_shader_module_with_defs(&self.device, label, source, file_name, shader_defs)
    }

    fn create_entry_module(&self, shader: shaders::EntryShader) -> Result<wgpu::ShaderModule> {
        let module_text = shader.source.module_text();
        let text = if shader.work_format {
            work_shader_source(&module_text, self.work_format)
                .with_context(|| format!("specialize {} work format", shader.label))?
        } else {
            Cow::Borrowed(module_text.as_ref())
        };
        self.create_module_with_defs(
            shader.label,
            text.as_ref(),
            shader.source.file_name,
            effect_programs::EffectSet::all().shader_defs(),
        )
    }
}

/// An entry shader whose WGSL composition and Naga validation run only when
/// one of its compute programs is actually compiled.
pub(super) struct LazyShaderModule {
    library: Arc<ShaderLibrary>,
    shader: shaders::EntryShader,
    module: OnceLock<wgpu::ShaderModule>,
}

impl LazyShaderModule {
    fn new(library: &Arc<ShaderLibrary>, shader: shaders::EntryShader) -> Arc<Self> {
        Arc::new(Self {
            library: Arc::clone(library),
            shader,
            module: OnceLock::new(),
        })
    }

    /// Returns the compiled `wgpu::ShaderModule`, composing it once on first use.
    ///
    /// Every entry shader is static, embedded in the binary and validated by
    /// `shaders_validate`, so composition cannot fail on a valid build.
    pub(super) fn get(&self) -> &wgpu::ShaderModule {
        self.module.get_or_init(|| {
            self.library
                .create_entry_module(self.shader)
                .expect("embedded WGSL entry shader is validated by shaders_validate")
        })
    }
}

#[derive(Default)]
pub(super) struct ShaderSet {
    pub(super) library: Option<Arc<ShaderLibrary>>,
    pub(super) highlight_module: Option<Arc<LazyShaderModule>>,
    pub(super) bayer_rcd_p1_module: Option<Arc<LazyShaderModule>>,
    pub(super) bayer_rcd_p2_module: Option<Arc<LazyShaderModule>>,
    pub(super) bayer_rcd_p3_module: Option<Arc<LazyShaderModule>>,
    pub(super) bayer_rcd_p4_module: Option<Arc<LazyShaderModule>>,
    pub(super) dual_demosaic_detail_module: Option<Arc<LazyShaderModule>>,
    pub(super) xtrans_demosaic_module: Option<Arc<LazyShaderModule>>,
    pub(super) xtrans_finish_module: Option<Arc<LazyShaderModule>>,
    pub(super) raster_finish_module: Option<Arc<LazyShaderModule>>,
    pub(super) color_denoise_module: Option<Arc<LazyShaderModule>>,
    pub(super) chromatic_aberration_module: Option<Arc<LazyShaderModule>>,
    pub(super) capture_deconvolution_module: Option<Arc<LazyShaderModule>>,
    pub(super) tone_analysis_module: Option<Arc<LazyShaderModule>>,
    pub(super) haze_analysis_module: Option<Arc<LazyShaderModule>>,
    pub(super) scene_adjustments_module: Option<Arc<LazyShaderModule>>,
    pub(super) mask_denoise_module: Option<Arc<LazyShaderModule>>,
    pub(super) creative_effects_module: Option<Arc<LazyShaderModule>>,
    pub(super) view_transform_module: Option<Arc<LazyShaderModule>>,
    pub(super) scene_bake_accumulate_module: Option<Arc<LazyShaderModule>>,
}

pub(super) fn load_shader_set(
    device: &wgpu::Device,
    has_program_template: bool,
    cfa_kind: CfaKind,
    demosaic_format: wgpu::TextureFormat,
    work_format: wgpu::TextureFormat,
) -> Result<ShaderSet> {
    if has_program_template {
        return Ok(ShaderSet::default());
    }
    // The demosaic and work formats are the same texture format.
    debug_assert_eq!(demosaic_format, work_format);
    let library = ShaderLibrary::new(device, work_format, cfa_kind);
    let lazy = |shader: shaders::EntryShader| {
        shader
            .applies_to(cfa_kind)
            .then(|| LazyShaderModule::new(&library, shader))
    };
    Ok(ShaderSet {
        highlight_module: lazy(shaders::HIGHLIGHTS_ENTRY),
        bayer_rcd_p1_module: lazy(shaders::BAYER_RCD_P1_ENTRY),
        bayer_rcd_p2_module: lazy(shaders::BAYER_RCD_P2_ENTRY),
        bayer_rcd_p3_module: lazy(shaders::BAYER_RCD_P3_ENTRY),
        bayer_rcd_p4_module: lazy(shaders::BAYER_RCD_P4_ENTRY),
        dual_demosaic_detail_module: lazy(shaders::DUAL_DEMOSAIC_DETAIL_ENTRY),
        xtrans_demosaic_module: lazy(shaders::XTRANS_DEMOSAIC_ENTRY),
        xtrans_finish_module: lazy(shaders::XTRANS_FINISH_ENTRY),
        raster_finish_module: lazy(shaders::RASTER_FINISH_ENTRY),
        color_denoise_module: lazy(shaders::COLOR_DENOISE_ENTRY),
        chromatic_aberration_module: lazy(shaders::CHROMATIC_ABERRATION_ENTRY),
        capture_deconvolution_module: lazy(shaders::CAPTURE_DECONVOLUTION_ENTRY),
        tone_analysis_module: lazy(shaders::TONE_ANALYSIS_ENTRY),
        haze_analysis_module: lazy(shaders::HAZE_ANALYSIS_ENTRY),
        scene_adjustments_module: lazy(shaders::SCENE_ADJUSTMENTS_ENTRY),
        mask_denoise_module: lazy(shaders::MASK_DENOISE_ENTRY),
        creative_effects_module: lazy(shaders::CREATIVE_EFFECTS_ENTRY),
        view_transform_module: lazy(shaders::VIEW_TRANSFORM_ENTRY),
        scene_bake_accumulate_module: lazy(shaders::SCENE_BAKE_ACCUMULATE_ENTRY),
        library: Some(library),
    })
}
