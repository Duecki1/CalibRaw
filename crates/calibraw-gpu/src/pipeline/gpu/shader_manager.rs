use super::effect_programs::EffectSet;
use super::shaders::{ShaderSource, COMPOSABLE_MODULES};
use super::{work_shader_source, CfaKind};
use anyhow::{anyhow, Context, Result};
use naga_oil::compose::{
    ComposableModuleDescriptor, Composer, ComposerError, NagaModuleDescriptor, ShaderDefValue,
    ShaderLanguage, ShaderType,
};
use std::borrow::Cow;
use std::collections::HashMap;

const SHADER_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/shaders/");

pub(super) struct ShaderManager {
    composer: Composer,
    /// True when working textures use a hardware-filterable format (Rgba16Float
    /// for previews), allowing single-tap hardware bilinear sampling in place
    /// of 4-tap manual textureLoad bilinear filtering.
    work_filterable: bool,
}

impl ShaderManager {
    /// Registers every composable module the pipeline for `cfa_kind` imports,
    /// with work-format markers specialized to `work_format`.
    pub(super) fn new(work_format: wgpu::TextureFormat, cfa_kind: CfaKind) -> Result<Self> {
        let mut manager = Self {
            composer: Composer::default(),
            work_filterable: work_format == wgpu::TextureFormat::Rgba16Float,
        };
        for module in &COMPOSABLE_MODULES {
            if module.sensor.is_some_and(|sensor| sensor != cfa_kind) {
                continue;
            }
            let text = module.source.module_text();
            let text = if module.work_format {
                Cow::Owned(
                    work_shader_source(&text, work_format)
                        .with_context(|| {
                            format!("specialize composable module {}", module.source.file_name)
                        })?
                        .into_owned(),
                )
            } else {
                text
            };
            manager.register(&module.source.import_path(), module.source.file_name, &text)?;
        }
        Ok(manager)
    }

    /// Registers only `modules`, in dependency order, for programs outside the
    /// processing pipeline that import nothing else and declare no work-format
    /// storage.
    pub(super) fn with_modules(modules: &[ShaderSource]) -> Result<Self> {
        let mut manager = Self {
            composer: Composer::default(),
            work_filterable: false,
        };
        for module in modules {
            manager.register(
                &module.import_path(),
                module.file_name,
                &module.module_text(),
            )?;
        }
        Ok(manager)
    }

    /// Registers a module without shader defs: naga_oil adds a module's own
    /// defs to those of every shader that imports it, so defs given here
    /// would hold every effect in a program composed for an effect set
    /// (`effect_programs`). The importing shader's defs decide.
    fn register(&mut self, import_path: &str, file_name: &str, source: &str) -> Result<()> {
        let file_path = format!("{SHADER_ROOT}{file_name}");
        let result = self
            .composer
            .add_composable_module(ComposableModuleDescriptor {
                source,
                file_path: &file_path,
                language: ShaderLanguage::Wgsl,
                as_name: Some(import_path.to_owned()),
                ..Default::default()
            });
        match result {
            Ok(_) => Ok(()),
            Err(error) => Err(self.composer_error("register WGSL module", error)),
        }
    }

    /// Composes an entry shader with `shader_defs`, which decide the effects
    /// the creative effects module compiles: [`EffectSet::shader_defs`] of
    /// [`EffectSet::all`] for every effect.
    pub(super) fn compose_naga_module(
        &mut self,
        source: &str,
        file_name: &str,
        mut shader_defs: HashMap<String, ShaderDefValue>,
    ) -> Result<wgpu::naga::Module> {
        if self.work_filterable {
            shader_defs.insert("WORK_FILTERABLE".to_owned(), ShaderDefValue::Bool(true));
        }
        let file_path = format!("{SHADER_ROOT}{file_name}");
        let result = self.composer.make_naga_module(NagaModuleDescriptor {
            source,
            file_path: &file_path,
            shader_type: ShaderType::Wgsl,
            shader_defs,
            additional_imports: &[],
        });
        match result {
            Ok(module) => Ok(module),
            Err(error) => Err(self.composer_error("compose WGSL entrypoint", error)),
        }
    }

    /// Creates the module of an entry shader with every effect.
    pub(super) fn create_shader_module(
        &mut self,
        device: &wgpu::Device,
        label: &'static str,
        source: &str,
        file_name: &str,
    ) -> Result<wgpu::ShaderModule> {
        self.create_shader_module_with_defs(
            device,
            label,
            source,
            file_name,
            EffectSet::all().shader_defs(),
        )
    }

    /// Creates the module of an entry shader composed with `shader_defs`
    /// ([`Self::compose_naga_module`]).
    pub(super) fn create_shader_module_with_defs(
        &mut self,
        device: &wgpu::Device,
        label: &'static str,
        source: &str,
        file_name: &str,
        shader_defs: HashMap<String, ShaderDefValue>,
    ) -> Result<wgpu::ShaderModule> {
        let started = std::time::Instant::now();
        let module = self
            .compose_naga_module(source, file_name, shader_defs)
            .with_context(|| format!("compose {label}"))?;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Naga(Cow::Owned(module)),
        });
        log::debug!(
            "GPU shader {label} prepared in {:.3}s",
            started.elapsed().as_secs_f64()
        );
        Ok(module)
    }

    fn composer_error(&self, operation: &str, error: ComposerError) -> anyhow::Error {
        anyhow!(
            "{operation} failed:\n{}",
            error.emit_to_string(&self.composer)
        )
    }
}
