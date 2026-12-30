//! Ordering compute passes into stages and recording their indices.

use super::*;

/// Diffusion steps of mask Blur, one program each (`diffuse_mask_blur_*`).
pub(in crate::pipeline::gpu) const MASK_BLUR_STEPS: usize = 5;
/// Diffusion steps of Glow, one program each (`diffuse_glow_*`).
pub(in crate::pipeline::gpu) const GLOW_BLUR_STEPS: usize = 5;
/// Levels of the Texture and Clarity cascade, one program each
/// (`build_detail_level_*`); `DETAIL_PYRAMID_LEVEL_COUNT` in
/// detail_scale_space.wgsl.
pub(in crate::pipeline::gpu) const DETAIL_PYRAMID_LEVELS: usize = 7;
/// The cascade levels Texture alone needs (`DETAIL_PYRAMID_TEXTURE_LEVEL_COUNT`).
/// Both counts are odd, so the last level always lands in the texture the
/// scene effects pass reads.
pub(in crate::pipeline::gpu) const DETAIL_PYRAMID_TEXTURE_LEVELS: usize = 5;
/// The X-Trans demosaic passes (xtrans_demosaic.wgsl) in order. The bind
/// group at the same position of `BindGroups::bg_xtrans_markesteijn` chooses
/// the states each one reads and writes.
pub(in crate::pipeline::gpu) const XTRANS_MARKESTEIJN_ENTRIES: [&str; 11] = [
    "xtrans_markesteijn_green",
    "xtrans_markesteijn_other",
    "xtrans_markesteijn_recalculate",
    "xtrans_markesteijn_other",
    "xtrans_markesteijn_recalculate",
    "xtrans_markesteijn_other",
    "xtrans_markesteijn_complete",
    "xtrans_markesteijn_complete",
    "xtrans_markesteijn_homogeneity",
    "xtrans_markesteijn_accumulate",
    "xtrans_markesteijn_smooth",
];
/// The two passes that complete a state, lo then hi.
pub(in crate::pipeline::gpu) const XTRANS_COMPLETE_PASSES: [usize; 2] = [6, 7];
pub(in crate::pipeline::gpu) const XTRANS_HOMOGENEITY_PASS: usize = 8;
pub(in crate::pipeline::gpu) const XTRANS_ACCUMULATE_PASS: usize = 9;
pub(in crate::pipeline::gpu) const XTRANS_SMOOTHING_PASS: usize = 10;
/// The capture deconvolution passes (capture_deconvolution.wgsl) in plan
/// order; `encode_capture_deconvolution` repeats the divide and multiply
/// passes once per iteration.
pub(in crate::pipeline::gpu) const CAPTURE_DECONVOLUTION_ENTRIES: [&str; 9] = [
    "capture_prepare",
    "capture_mask_horizontal",
    "capture_mask_vertical",
    "capture_divide_h",
    "capture_divide_v",
    "capture_multiply_h",
    "capture_multiply_v",
    "capture_apply",
    "capture_store",
];
pub(in crate::pipeline::gpu) const CAPTURE_PREPARE_PASS: usize = 0;
pub(in crate::pipeline::gpu) const CAPTURE_DIVIDE_H_PASS: usize = 3;
pub(in crate::pipeline::gpu) const CAPTURE_DIVIDE_V_PASS: usize = 4;
pub(in crate::pipeline::gpu) const CAPTURE_MULTIPLY_H_PASS: usize = 5;
pub(in crate::pipeline::gpu) const CAPTURE_MULTIPLY_V_PASS: usize = 6;
pub(in crate::pipeline::gpu) const CAPTURE_APPLY_PASS: usize = 7;

/// The noise reduction levels of masks (mask_denoise.wgsl), one program each,
/// at the steps [`MASK_DENOISE_LEVEL_REACH`] reads twice: those of the Final
/// tier, then those of Draft. The levels a render
/// runs are even in number, so the last lands in the texture
/// `InputBoundPass::ScenePreparationDenoised` reads.
pub(in crate::pipeline::gpu) const MASK_DENOISE_ENTRIES: [&str; 2 * MASK_DENOISE_LEVELS] = [
    "mask_denoise_step_1",
    "mask_denoise_step_2",
    "mask_denoise_step_4",
    "mask_denoise_step_8",
    "mask_denoise_draft_step_1",
    "mask_denoise_draft_step_2",
    "mask_denoise_draft_step_4",
    "mask_denoise_draft_step_8",
];
pub(in crate::pipeline::gpu) const MASK_DENOISE_LEVELS: usize = MASK_DENOISE_LEVEL_REACH.len();
/// Octaves of the native resolution the levels cover (`MASK_DENOISE_OCTAVES`
/// in mask_denoise.wgsl).
pub(in crate::pipeline::gpu) const MASK_DENOISE_OCTAVES: f32 = MASK_DENOISE_LEVELS as f32;
/// Gaussian sigma of Surface's widest base (`SURFACE_WIDEST_SIGMA` in
/// surface.wgsl), in pixels per reference scale.
pub(in crate::pipeline::gpu) const SURFACE_WIDEST_SIGMA: f32 = 24.0;

/// Where every program sits in the pass list. Program templates share
/// compiled programs by position, so bind group layouts, pass assembly and
/// stage encoding all take positions from `StageIndices::plan`; assembly
/// fails if it builds the passes in any other order. `*_end_index` values are
/// exclusive.
#[derive(Clone, Copy, Debug)]
pub(in crate::pipeline::gpu) struct StageIndices {
    pub(in crate::pipeline::gpu) highlight_pass_index: usize,
    /// The CFA's own demosaic passes, in the order `assemble_passes` lists them.
    /// A monochrome sensor's is its one pass (`monochrome_passthrough`), which
    /// replaces highlight reconstruction and demosaicing; the raster finish
    /// program follows as `AssembledPasses::highlight_finish_pass`.
    pub(in crate::pipeline::gpu) demosaic_start_index: usize,
    /// Monochrome plans no dual or finish passes: the dual range is empty and
    /// `demosaic_finish_index` names the next stage's first pass, which
    /// monochrome pipelines never reach through it.
    pub(in crate::pipeline::gpu) demosaic_dual_start_index: usize,
    pub(in crate::pipeline::gpu) demosaic_dual_end_index: usize,
    pub(in crate::pipeline::gpu) demosaic_finish_index: usize,
    pub(in crate::pipeline::gpu) color_denoise_start_index: usize,
    pub(in crate::pipeline::gpu) tone_prepare_pass_index: usize,
    /// The horizontal tone-guide blur; the vertical one follows.
    pub(in crate::pipeline::gpu) tone_blur_pass_index: usize,
    pub(in crate::pipeline::gpu) tone_reduce_pass_index: usize,
    pub(in crate::pipeline::gpu) tone_stage_end: usize,
    pub(in crate::pipeline::gpu) adjustment_prepare_pass_index: usize,
    pub(in crate::pipeline::gpu) adjustment_tone_pass_index: usize,
    pub(in crate::pipeline::gpu) adjustment_local_tone_pass_index: usize,
    /// The first Texture and Clarity cascade level; the others follow.
    pub(in crate::pipeline::gpu) detail_pyramid_start_index: usize,
    pub(in crate::pipeline::gpu) adjustment_effects_pass_index: usize,
    /// Copies the scene unchanged when no scene effect applies.
    pub(in crate::pipeline::gpu) adjustment_effects_copy_pass_index: usize,
    pub(in crate::pipeline::gpu) mask_blur_start_index: usize,
    pub(in crate::pipeline::gpu) mask_blur_end_index: usize,
    pub(in crate::pipeline::gpu) glow_prepare_pass_index: usize,
    pub(in crate::pipeline::gpu) glow_blur_start_index: usize,
    pub(in crate::pipeline::gpu) glow_blur_end_index: usize,
    pub(in crate::pipeline::gpu) pixelate_blocks_pass_index: usize,
    pub(in crate::pipeline::gpu) adjustment_creative_pass_index: usize,
    pub(in crate::pipeline::gpu) adjustment_render_pass_index: usize,
    /// Accumulation into the image-light grid; resolve and the two blurs
    /// follow. They run with the tone stage but come after the output passes
    /// so that adding them kept earlier positions.
    pub(in crate::pipeline::gpu) image_light_accumulate_pass_index: usize,
    pub(in crate::pipeline::gpu) image_light_resolve_pass_index: usize,
    /// The horizontal image-light blur; the vertical one follows.
    pub(in crate::pipeline::gpu) image_light_blur_pass_index: usize,
    pub(in crate::pipeline::gpu) image_light_end_index: usize,
    /// Pre-demosaiced rasters' replacement for highlight reconstruction and
    /// demosaicing: copies the raster source into the scene with luminance
    /// denoise. It runs with the RAW stage but comes after the output passes
    /// so that adding it kept earlier positions.
    pub(in crate::pipeline::gpu) raster_finish_pass_index: usize,
    /// Accumulation into the haze grid; the airlight, transmission and
    /// guided-filter passes follow. Like the image lights they run with the
    /// tone stage and come last so that adding them kept earlier positions.
    pub(in crate::pipeline::gpu) haze_accumulate_pass_index: usize,
    pub(in crate::pipeline::gpu) haze_resolve_pass_index: usize,
    pub(in crate::pipeline::gpu) haze_end_index: usize,
    /// Chromatic aberration's lateral shift, then its fringe removal
    /// (chromatic_aberration.wgsl). They run with the RAW stage, between the
    /// demosaic or raster finish and colour denoise, but come last so that
    /// adding them kept earlier positions.
    pub(in crate::pipeline::gpu) chromatic_aberration_prepare_pass_index: usize,
    pub(in crate::pipeline::gpu) chromatic_aberration_fringe_pass_index: usize,
    /// A binned source's replacement for highlight reconstruction and
    /// demosaicing (`binned_highlight_reconstruct`); the raster finish program
    /// follows as `AssembledPasses::highlight_finish_pass`. It runs with the RAW
    /// stage but comes last so that adding it kept earlier positions.
    pub(in crate::pipeline::gpu) binned_highlight_pass_index: usize,
    /// Accumulation into the contour grid, which runs with the tone stage, and
    /// the scene emission passes, which run first in the output stage. They
    /// come last so that adding them kept earlier positions.
    pub(in crate::pipeline::gpu) contour_accumulate_pass_index: usize,
    pub(in crate::pipeline::gpu) scene_emission_pass_index: usize,
    /// Accumulation into the scene bake's working image (`scene`), which runs
    /// with the tone stage, or the export tone prepass. It comes last so that
    /// adding it kept earlier positions.
    pub(in crate::pipeline::gpu) scene_bake_accumulation_pass_index: usize,
    /// The Glow's programs (`styled_glow`), which run before the creative
    /// pass and are dispatched with bind groups of their own. They come last
    /// so that adding them kept earlier positions.
    pub(in crate::pipeline::gpu) styled_glow_pass_index: usize,
    /// Lens Blur's programs (`defocus`), which run before the Blur passes
    /// and are dispatched with bind groups of their own. They come last so
    /// that adding them kept earlier positions.
    pub(in crate::pipeline::gpu) defocus_pass_index: usize,
    /// Bayer only (X-Trans and monochrome plan no pass here): stores the RCD reference
    /// between the RCD passes and dual demosaicing where the graph stores it
    /// ([`stores_rcd_reference`]). It comes last so that
    /// adding it kept earlier positions.
    pub(in crate::pipeline::gpu) rcd_reference_pass_index: usize,
    /// A camera-linear raster's highlight reconstruction
    /// (`raster_highlight_reconstruct`), which takes the binned pass's
    /// bindings; the raster finish program follows as
    /// `AssembledPasses::highlight_finish_pass`. It runs with the RAW stage
    /// but comes last so that adding it kept earlier positions.
    pub(in crate::pipeline::gpu) raster_highlight_pass_index: usize,
    /// Capture sharpening by deconvolution (capture_deconvolution.wgsl), the
    /// last passes of the RAW stage, in [`CAPTURE_DECONVOLUTION_ENTRIES`]
    /// order from here. They come last so that adding them kept earlier
    /// positions.
    pub(in crate::pipeline::gpu) capture_deconvolution_start_index: usize,
    /// The noise reduction levels of masks, in [`MASK_DENOISE_ENTRIES`] order,
    /// which run before the scene preparation. They come last so that adding
    /// them kept earlier positions.
    pub(in crate::pipeline::gpu) mask_denoise_start_index: usize,
    /// Surface's cascade levels, then `apply_surface_node`. They run between
    /// the scene effects and the blurs but come last so that adding them kept
    /// earlier positions.
    pub(in crate::pipeline::gpu) surface_start_index: usize,
    /// Accumulation into the surroundings grid, which runs with the tone stage,
    /// then its resolve. They come last so that adding them kept earlier
    /// positions.
    pub(in crate::pipeline::gpu) surroundings_pass_index: usize,
    pub(in crate::pipeline::gpu) pass_count: usize,
}

/// Where a full-image map's passes sit: its accumulation, then the passes
/// that resolve it once every tile has been added.
pub(in crate::pipeline::gpu) struct FullImageMapPasses {
    pub(in crate::pipeline::gpu) accumulate: usize,
    pub(in crate::pipeline::gpu) resolve: std::ops::Range<usize>,
}

impl StageIndices {
    /// Positions of the passes for `cfa_kind`, in assembly order.
    pub(in crate::pipeline::gpu) fn plan(cfa_kind: CfaKind) -> Self {
        let mut next = 0;
        let mut take = |count: usize| {
            let start = next;
            next += count;
            start
        };
        let highlight_pass_index = take(1);
        let demosaic_start_index = take(match cfa_kind {
            CfaKind::Bayer => 3,
            CfaKind::XTrans => XTRANS_MARKESTEIJN_ENTRIES.len(),
            CfaKind::Monochrome => 1,
        });
        let demosaics = cfa_kind != CfaKind::Monochrome;
        let demosaic_dual_start_index = take(if demosaics { 2 } else { 0 });
        let demosaic_finish_index = take(usize::from(demosaics));
        let color_denoise_start_index = take(COLOR_DENOISE_ENTRY_POINTS.len());
        let tone_prepare_pass_index = take(1);
        let tone_blur_pass_index = take(2);
        let tone_reduce_pass_index = take(1);
        let adjustment_prepare_pass_index = take(1);
        let adjustment_tone_pass_index = take(1);
        let adjustment_local_tone_pass_index = take(1);
        let detail_pyramid_start_index = take(DETAIL_PYRAMID_LEVELS);
        let adjustment_effects_pass_index = take(1);
        let adjustment_effects_copy_pass_index = take(1);
        let mask_blur_start_index = take(MASK_BLUR_STEPS);
        let glow_prepare_pass_index = take(1);
        let glow_blur_start_index = take(GLOW_BLUR_STEPS);
        let pixelate_blocks_pass_index = take(1);
        let adjustment_creative_pass_index = take(1);
        let adjustment_render_pass_index = take(1);
        let image_light_accumulate_pass_index = take(1);
        let image_light_resolve_pass_index = take(1);
        let image_light_blur_pass_index = take(2);
        let raster_finish_pass_index = take(1);
        let haze_accumulate_pass_index = take(1);
        let haze_resolve_pass_index = take(HAZE_PASSES - 1);
        let haze_end_index = take(0);
        let chromatic_aberration_prepare_pass_index = take(1);
        let chromatic_aberration_fringe_pass_index = take(1);
        let binned_highlight_pass_index = take(1);
        let contour_accumulate_pass_index = take(1);
        let scene_emission_pass_index = take(SCENE_EMISSION_PASSES);
        let scene_bake_accumulation_pass_index = take(1);
        let styled_glow_pass_index = take(STYLED_GLOW_PASSES);
        let defocus_pass_index = take(DEFOCUS_PASSES);
        let rcd_reference_pass_index = take(usize::from(matches!(cfa_kind, CfaKind::Bayer)));
        let raster_highlight_pass_index = take(1);
        let capture_deconvolution_start_index = take(CAPTURE_DECONVOLUTION_ENTRIES.len());
        let mask_denoise_start_index = take(MASK_DENOISE_ENTRIES.len());
        let surface_start_index = take(DETAIL_PYRAMID_LEVELS + 1);
        let surroundings_pass_index = take(SURROUNDINGS_PASSES);
        let pass_count = next;
        Self {
            highlight_pass_index,
            demosaic_start_index,
            demosaic_dual_start_index,
            demosaic_dual_end_index: demosaic_finish_index,
            demosaic_finish_index,
            color_denoise_start_index,
            tone_prepare_pass_index,
            tone_blur_pass_index,
            tone_reduce_pass_index,
            tone_stage_end: adjustment_prepare_pass_index,
            adjustment_prepare_pass_index,
            adjustment_tone_pass_index,
            adjustment_local_tone_pass_index,
            detail_pyramid_start_index,
            adjustment_effects_pass_index,
            adjustment_effects_copy_pass_index,
            mask_blur_start_index,
            mask_blur_end_index: glow_prepare_pass_index,
            glow_prepare_pass_index,
            glow_blur_start_index,
            glow_blur_end_index: pixelate_blocks_pass_index,
            pixelate_blocks_pass_index,
            adjustment_creative_pass_index,
            adjustment_render_pass_index,
            image_light_accumulate_pass_index,
            image_light_resolve_pass_index,
            image_light_blur_pass_index,
            image_light_end_index: raster_finish_pass_index,
            raster_finish_pass_index,
            haze_accumulate_pass_index,
            haze_resolve_pass_index,
            haze_end_index,
            chromatic_aberration_prepare_pass_index,
            chromatic_aberration_fringe_pass_index,
            binned_highlight_pass_index,
            contour_accumulate_pass_index,
            scene_emission_pass_index,
            scene_bake_accumulation_pass_index,
            styled_glow_pass_index,
            defocus_pass_index,
            rcd_reference_pass_index,
            raster_highlight_pass_index,
            capture_deconvolution_start_index,
            mask_denoise_start_index,
            surface_start_index,
            surroundings_pass_index,
            pass_count,
        }
    }

    pub(in crate::pipeline::gpu) fn full_image_map_passes(
        &self,
        map: FullImageMap,
    ) -> FullImageMapPasses {
        match map {
            FullImageMap::ImageLights => FullImageMapPasses {
                accumulate: self.image_light_accumulate_pass_index,
                resolve: self.image_light_resolve_pass_index..self.image_light_end_index,
            },
            FullImageMap::Haze => FullImageMapPasses {
                accumulate: self.haze_accumulate_pass_index,
                resolve: self.haze_resolve_pass_index..self.haze_end_index,
            },
            FullImageMap::Contours => FullImageMapPasses {
                accumulate: self.contour_accumulate_pass_index,
                resolve: self.scene_emission_pass_index..self.scene_emission_pass_index,
            },
            FullImageMap::Surroundings => FullImageMapPasses {
                accumulate: self.surroundings_pass_index,
                resolve: self.surroundings_pass_index + 1
                    ..self.surroundings_pass_index + SURROUNDINGS_PASSES,
            },
        }
    }
}

/// Fails unless the next assembled pass is the one `plan` puts at `planned`.
fn ensure_planned(passes: &[Pass], planned: usize, what: &str) -> Result<()> {
    anyhow::ensure!(
        passes.len() == planned,
        "GPU pass plan places {what} at {planned}, but assembly reached it at {}",
        passes.len()
    );
    Ok(())
}

pub(in crate::pipeline::gpu) struct AssembledPasses {
    pub(in crate::pipeline::gpu) passes: Vec<Pass>,
    /// `color_denoise_scale_8` writing directly back to `scene` (instead of
    /// `tex2`), so `Balanced` colour denoise skips the disabled scales 16 and 32.
    pub(in crate::pipeline::gpu) color_denoise_scale_8_to_scene_pass: Pass,
    pub(in crate::pipeline::gpu) post_blur_glow_passes: Vec<Pass>,
    pub(in crate::pipeline::gpu) post_blur_pixelate_blocks_pass: Pass,
    pub(in crate::pipeline::gpu) post_blur_render_pass: Pass,
    /// The raster finish program reading the camera RGB that binned or
    /// camera-raster highlight reconstruction writes to highlight work A
    /// instead of a raster.
    pub(in crate::pipeline::gpu) highlight_finish_pass: Pass,
    pub(in crate::pipeline::gpu) indices: StageIndices,
}

struct PassAssembler<'a> {
    pub(super) device: &'a wgpu::Device,
    program_template: Option<&'a RawGpuProgramTemplate>,
    pipeline_cache: Option<&'a Arc<PersistentGpuPipelineCache>>,
    bgl_scene_tone: &'a wgpu::BindGroupLayout,
    bgl_effects: &'a wgpu::BindGroupLayout,
    /// The modules of the programs compiled per effect set
    /// (`effect_programs`), shared by the programs assembled here.
    effect_modules: Option<Arc<EffectModules>>,
    next_program_index: usize,
}

impl PassAssembler<'_> {
    fn make_pass(
        &mut self,
        shader: Option<&Arc<LazyShaderModule>>,
        entry: &str,
        bgl: &wgpu::BindGroupLayout,
        bindings: impl Into<PassBindings>,
        workgroups: [u32; 3],
    ) -> Pass {
        let program_index = self.next_program_index;
        self.next_program_index += 1;
        let pipeline = if let Some(template) = self.program_template {
            template.pipelines[program_index].clone()
        } else {
            let shader = shader.expect("shader module exists without a program template");
            let effect_modules = self
                .effect_modules
                .as_ref()
                .expect("effect modules exist without a program template");
            let layouts = [
                bgl.clone(),
                self.bgl_scene_tone.clone(),
                self.bgl_effects.clone(),
            ];
            Arc::new(ComputeProgram {
                device: self.device.clone(),
                shader: Arc::clone(shader),
                effects: EffectPrograms::for_entry(
                    self.device,
                    layouts.clone(),
                    entry,
                    self.pipeline_cache.cloned(),
                    effect_modules,
                ),
                layouts,
                work: match PassWork::for_entry(self.device, entry) {
                    // Pixels outside the masks return early.
                    work if MASK_DENOISE_ENTRIES.contains(&entry)
                        || entry == "apply_surface_node" =>
                    {
                        work.uneven()
                    }
                    work => work,
                },
                entry: entry.to_owned(),
                cache: self.pipeline_cache.cloned(),
                compiled: OnceLock::new(),
                demosaic_variants: std::array::from_fn(|_| OnceLock::new()),
            })
        };
        Pass {
            pipeline,
            bindings: bindings.into(),
            workgroups,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::pipeline::gpu) fn assemble_passes(
    device: &wgpu::Device,
    program_template: Option<&RawGpuProgramTemplate>,
    pipeline_cache: Option<&Arc<PersistentGpuPipelineCache>>,
    layouts: &BindGroupLayouts,
    groups: &BindGroups,
    shaders: &ShaderSet,
    cfa_kind: CfaKind,
    image_workgroups: [u32; 3],
    tone_workgroups: [u32; 3],
) -> Result<AssembledPasses> {
    let mut assembler = PassAssembler {
        device,
        program_template,
        pipeline_cache,
        bgl_scene_tone: &layouts.bgl_scene_tone,
        bgl_effects: &layouts.bgl_effects,
        effect_modules: shaders
            .library
            .as_ref()
            .map(|lib| EffectModules::new(Arc::clone(lib))),
        next_program_index: 0,
    };
    let single_workgroup = [1, 1, 1];
    let indices = StageIndices::plan(cfa_kind);
    let mut passes = Vec::with_capacity(indices.pass_count);

    ensure_planned(&passes, indices.highlight_pass_index, "highlights")?;
    passes.push(assembler.make_pass(
        shaders.highlight_module.as_ref(),
        "highlight_reconstruct",
        &layouts.bgl_highlights,
        groups.bg_highlights.clone(),
        image_workgroups,
    ));

    ensure_planned(&passes, indices.demosaic_start_index, "demosaicing")?;
    match cfa_kind {
        CfaKind::Bayer => passes.extend([
            assembler.make_pass(
                shaders.bayer_rcd_p1_module.as_ref(),
                "bayer_rcd_directional",
                &layouts.bgl1,
                groups.bg1.clone(),
                image_workgroups,
            ),
            assembler.make_pass(
                shaders.bayer_rcd_p2_module.as_ref(),
                "bayer_rcd_green",
                &layouts.bgl2,
                groups.bg2.clone(),
                image_workgroups,
            ),
            assembler.make_pass(
                shaders.bayer_rcd_p3_module.as_ref(),
                "bayer_rcd_chroma",
                &layouts.bgl3,
                groups.bg3.clone(),
                image_workgroups,
            ),
        ]),
        CfaKind::XTrans => {
            let bind_groups = groups
                .bg_xtrans_markesteijn
                .as_ref()
                .ok_or_else(|| anyhow!("X-Trans pipeline has no Markesteijn bind groups"))?;
            for (pass, (entry, bind_group)) in XTRANS_MARKESTEIJN_ENTRIES
                .iter()
                .zip(bind_groups)
                .enumerate()
            {
                let layout = match pass {
                    pass if XTRANS_COMPLETE_PASSES.contains(&pass) => &layouts.bgl_xtrans_complete,
                    XTRANS_HOMOGENEITY_PASS => &layouts.bgl_xtrans_homogeneity,
                    XTRANS_ACCUMULATE_PASS => &layouts.bgl_xtrans_accumulate,
                    XTRANS_SMOOTHING_PASS => &layouts.bgl_xtrans_smoothing,
                    _ => &layouts.bgl_xtrans_state,
                };
                passes.push(assembler.make_pass(
                    shaders.xtrans_demosaic_module.as_ref(),
                    entry,
                    layout,
                    bind_group.clone(),
                    image_workgroups,
                ));
            }
        }
        CfaKind::Monochrome => {
            let bind_group = groups
                .bg_monochrome
                .clone()
                .ok_or_else(|| anyhow!("monochrome pipeline has no sensor bind group"))?;
            passes.push(assembler.make_pass(
                shaders.highlight_module.as_ref(),
                "monochrome_passthrough",
                &layouts.bgl_monochrome,
                bind_group,
                image_workgroups,
            ));
        }
    }

    ensure_planned(
        &passes,
        indices.demosaic_dual_start_index,
        "dual demosaicing",
    )?;
    // The prepare pass reads the reference demosaic, so it lives in the
    // sensor's finish module. A monochrome sensor is not demosaiced.
    let dual_prepare = match cfa_kind {
        CfaKind::Bayer => Some((shaders.bayer_rcd_p4_module.as_ref(), "bayer_dual_prepare")),
        CfaKind::XTrans => Some((shaders.xtrans_finish_module.as_ref(), "xtrans_dual_prepare")),
        CfaKind::Monochrome => None,
    };
    if let Some((prepare_module, prepare_entry)) = dual_prepare {
        passes.extend([
            assembler.make_pass(
                prepare_module,
                prepare_entry,
                &layouts.bgl_dual_prepare,
                groups.bg_dual_prepare.clone(),
                image_workgroups,
            ),
            assembler.make_pass(
                shaders.dual_demosaic_detail_module.as_ref(),
                "dual_smooth_detail",
                &layouts.bgl_dual_detail,
                groups.bg_dual_detail.clone(),
                image_workgroups,
            ),
        ]);
    }
    ensure_planned(&passes, indices.demosaic_finish_index, "demosaic finish")?;
    match cfa_kind {
        CfaKind::Bayer => passes.push(assembler.make_pass(
            shaders.bayer_rcd_p4_module.as_ref(),
            "bayer_rcd_output",
            &layouts.bgl4,
            groups.bg4.clone(),
            image_workgroups,
        )),
        CfaKind::XTrans => passes.push(assembler.make_pass(
            shaders.xtrans_finish_module.as_ref(),
            "xtrans_demosaic_finish",
            &layouts.bgl_xtrans_finish,
            groups.bg_xtrans_finish.clone(),
            image_workgroups,
        )),
        // The raster finish program finishes it (`highlight_finish_pass`).
        CfaKind::Monochrome => {}
    }

    ensure_planned(&passes, indices.color_denoise_start_index, "colour denoise")?;
    for (entry, bind_group) in COLOR_DENOISE_ENTRY_POINTS
        .iter()
        .zip(groups.bg_color_denoise.iter())
    {
        passes.push(assembler.make_pass(
            shaders.color_denoise_module.as_ref(),
            entry,
            &layouts.bgl_color_denoise,
            bind_group.clone(),
            image_workgroups,
        ));
    }
    ensure_planned(&passes, indices.tone_prepare_pass_index, "tone analysis")?;
    passes.extend([
        assembler.make_pass(
            shaders.tone_analysis_module.as_ref(),
            "tone_guide_prepare",
            &layouts.bgl_tone_prepare,
            groups.bg_tone_prepare.clone(),
            tone_workgroups,
        ),
        assembler.make_pass(
            shaders.tone_analysis_module.as_ref(),
            "tone_guide_horizontal",
            &layouts.bgl_tone_blur,
            groups.bg_tone_horizontal.clone(),
            tone_workgroups,
        ),
        assembler.make_pass(
            shaders.tone_analysis_module.as_ref(),
            "tone_guide_vertical",
            &layouts.bgl_tone_blur,
            groups.bg_tone_vertical.clone(),
            tone_workgroups,
        ),
        assembler.make_pass(
            shaders.tone_analysis_module.as_ref(),
            "tone_reduce_histogram",
            &layouts.bgl_tone_reduce,
            groups.bg_tone_reduce.clone(),
            single_workgroup,
        ),
    ]);

    ensure_planned(
        &passes,
        indices.adjustment_prepare_pass_index,
        "adjustments",
    )?;
    passes.extend([
        assembler.make_pass(
            shaders.scene_adjustments_module.as_ref(),
            "prepare_scene_node",
            &layouts.bgl_adjust_prepare,
            InputBoundPass::ScenePreparation,
            image_workgroups,
        ),
        assembler.make_pass(
            shaders.scene_adjustments_module.as_ref(),
            "apply_scene_tone_node",
            &layouts.bgl_adjust_tone,
            groups.bg_adjust_tone.clone(),
            image_workgroups,
        ),
        assembler.make_pass(
            shaders.scene_adjustments_module.as_ref(),
            "apply_local_scene_tone_node",
            &layouts.bgl_adjust_tone,
            groups.bg_adjust_local_tone.clone(),
            image_workgroups,
        ),
    ]);
    ensure_planned(
        &passes,
        indices.detail_pyramid_start_index,
        "detail pyramid",
    )?;
    for (level, bind_group) in groups.bg_detail_pyramid.iter().enumerate() {
        passes.push(assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            &format!("build_detail_level_{level}"),
            &layouts.bgl_detail_pyramid,
            bind_group.clone(),
            image_workgroups,
        ));
    }
    ensure_planned(
        &passes,
        indices.adjustment_effects_pass_index,
        "scene effects",
    )?;
    passes.extend([
        assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            "apply_scene_effects_node",
            &layouts.bgl_adjust_effects,
            groups.bg_adjust_effects.clone(),
            image_workgroups,
        ),
        assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            "copy_scene_effects_node",
            &layouts.bgl_adjust_effects,
            groups.bg_adjust_effects_copy.clone(),
            image_workgroups,
        ),
    ]);
    ensure_planned(&passes, indices.mask_blur_start_index, "mask Blur")?;
    // The first step also runs the focus blurs, and Lens Blur reads the scene
    // bake there, so it binds the scene's inputs as the creative pass does.
    // It reads tex1 and writes tex2, as that pass's bind group from tex1.
    passes.push(assembler.make_pass(
        shaders.creative_effects_module.as_ref(),
        "diffuse_mask_blur_0",
        &layouts.bgl_adjust_creative,
        InputBoundPass::EffectsFromTex1,
        image_workgroups,
    ));
    for (index, bind_group) in groups.bg_mask_blur.iter().enumerate() {
        passes.push(assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            &format!("diffuse_mask_blur_{}", index + 1),
            &layouts.bgl_mask_blur,
            bind_group.clone(),
            image_workgroups,
        ));
    }
    ensure_planned(&passes, indices.glow_prepare_pass_index, "Glow")?;
    passes.push(assembler.make_pass(
        shaders.creative_effects_module.as_ref(),
        "prepare_glow_source",
        &layouts.bgl_glow_prepare,
        groups.bg_glow_prepare.clone(),
        image_workgroups,
    ));
    for (step, bind_group) in groups.bg_glow_blur.iter().enumerate() {
        passes.push(assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            &format!("diffuse_glow_{step}"),
            &layouts.bgl_glow_blur,
            bind_group.clone(),
            image_workgroups,
        ));
    }
    ensure_planned(
        &passes,
        indices.pixelate_blocks_pass_index,
        "Pixelate blocks",
    )?;
    passes.extend([
        assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            "prepare_pixelate_blocks",
            &layouts.bgl_pixelate_blocks,
            groups.bg_pixelate_blocks.clone(),
            image_workgroups,
        ),
        assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            "apply_creative_effects",
            &layouts.bgl_adjust_creative,
            InputBoundPass::EffectsFromTex1,
            image_workgroups,
        ),
        assembler.make_pass(
            shaders.view_transform_module.as_ref(),
            "apply_view_node",
            &layouts.bgl_adjust_render,
            InputBoundPass::View,
            image_workgroups,
        ),
    ]);

    let image_light_workgroups = [
        IMAGE_LIGHT_GRID_LONG.div_ceil(8),
        IMAGE_LIGHT_GRID_LONG.div_ceil(8),
        1,
    ];
    ensure_planned(
        &passes,
        indices.image_light_accumulate_pass_index,
        "image lights",
    )?;
    passes.extend([
        assembler.make_pass(
            shaders.tone_analysis_module.as_ref(),
            "accumulate_image_lights",
            &layouts.bgl_image_light_accumulate,
            InputBoundPass::ImageLights(0),
            image_light_workgroups,
        ),
        assembler.make_pass(
            shaders.tone_analysis_module.as_ref(),
            "resolve_image_lights",
            &layouts.bgl_image_light_resolve,
            InputBoundPass::ImageLights(1),
            image_light_workgroups,
        ),
        assembler.make_pass(
            shaders.tone_analysis_module.as_ref(),
            "blur_image_lights_horizontal",
            &layouts.bgl_image_light_blur_horizontal,
            InputBoundPass::ImageLights(2),
            image_light_workgroups,
        ),
        assembler.make_pass(
            shaders.tone_analysis_module.as_ref(),
            "blur_image_lights_vertical",
            &layouts.bgl_image_light_blur_vertical,
            InputBoundPass::ImageLights(3),
            image_light_workgroups,
        ),
    ]);
    ensure_planned(&passes, indices.raster_finish_pass_index, "raster finish")?;
    passes.push(assembler.make_pass(
        shaders.raster_finish_module.as_ref(),
        "raster_finish",
        &layouts.bgl_color_denoise,
        groups.bg_raster_finish.clone(),
        image_workgroups,
    ));

    let haze_workgroups = [
        HAZE_GRID_LONG.div_ceil(WORKGROUP_EDGE),
        HAZE_GRID_LONG.div_ceil(WORKGROUP_EDGE),
        1,
    ];
    ensure_planned(&passes, indices.haze_accumulate_pass_index, "haze")?;
    let haze_programs: [(&str, [u32; 3]); HAZE_PASSES] = [
        ("accumulate_haze", haze_workgroups),
        ("resolve_haze_airlight", single_workgroup),
        ("resolve_haze_transmission", haze_workgroups),
        ("haze_guide_coefficients", haze_workgroups),
        ("smooth_haze_coefficients", haze_workgroups),
    ];
    for (index, (entry, workgroups)) in haze_programs.into_iter().enumerate() {
        passes.push(assembler.make_pass(
            shaders.haze_analysis_module.as_ref(),
            entry,
            &layouts.bgl_haze[index],
            InputBoundPass::Haze(index),
            workgroups,
        ));
    }

    ensure_planned(
        &passes,
        indices.chromatic_aberration_prepare_pass_index,
        "chromatic aberration",
    )?;
    passes.extend([
        assembler.make_pass(
            shaders.chromatic_aberration_module.as_ref(),
            "chromatic_aberration_prepare",
            &layouts.bgl_color_denoise,
            groups.bg_chromatic_aberration_prepare.clone(),
            image_workgroups,
        ),
        assembler.make_pass(
            shaders.chromatic_aberration_module.as_ref(),
            "chromatic_aberration_fringes",
            &layouts.bgl_color_denoise,
            groups.bg_chromatic_aberration_fringes.clone(),
            image_workgroups,
        ),
    ]);

    ensure_planned(
        &passes,
        indices.binned_highlight_pass_index,
        "binned highlights",
    )?;
    passes.push(assembler.make_pass(
        shaders.highlight_module.as_ref(),
        "binned_highlight_reconstruct",
        &layouts.bgl_binned_highlights,
        groups.bg_binned_highlights.clone(),
        image_workgroups,
    ));
    let highlight_finish_pass = Pass {
        pipeline: passes[indices.raster_finish_pass_index].pipeline.clone(),
        bindings: groups.bg_highlight_finish.clone().into(),
        workgroups: image_workgroups,
    };

    ensure_planned(&passes, indices.contour_accumulate_pass_index, "contours")?;
    passes.push(assembler.make_pass(
        shaders.tone_analysis_module.as_ref(),
        "accumulate_contours",
        &layouts.bgl_contour_accumulate,
        InputBoundPass::Contours,
        [
            CONTOUR_GRID_LONG.div_ceil(WORKGROUP_EDGE),
            CONTOUR_GRID_LONG.div_ceil(WORKGROUP_EDGE),
            1,
        ],
    ));
    ensure_planned(&passes, indices.scene_emission_pass_index, "scene emission")?;
    let emission_workgroups = |edge: u32| {
        [
            edge.div_ceil(WORKGROUP_EDGE),
            edge.div_ceil(WORKGROUP_EDGE),
            1,
        ]
    };
    let scene_emission_programs: [(&str, [u32; 3]); SCENE_EMISSION_PASSES] = [
        (
            "build_scene_emission",
            emission_workgroups(SCENE_EMISSION_GRID_LONG),
        ),
        (
            "build_scene_emission_surfaces",
            emission_workgroups(SCENE_EMISSION_SURFACE_GRID_LONG),
        ),
        (
            "build_scene_emission_volume",
            emission_workgroups(SCENE_EMISSION_GRID_LONG),
        ),
    ];
    for (index, (entry, workgroups)) in scene_emission_programs.into_iter().enumerate() {
        passes.push(assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            entry,
            &layouts.bgl_scene_emission[index],
            InputBoundPass::SceneEmission(index),
            workgroups,
        ));
    }
    ensure_planned(
        &passes,
        indices.scene_bake_accumulation_pass_index,
        "scene bake accumulation",
    )?;
    // Every working size fits the largest square; texels past it return.
    let working_workgroups = SCENE_WORKING_LONG_EDGE_MAX.div_ceil(WORKGROUP_EDGE);
    passes.push(assembler.make_pass(
        shaders.scene_bake_accumulate_module.as_ref(),
        "accumulate_scene_working_image",
        &layouts.bgl_scene_bake_accumulation,
        InputBoundPass::SceneBakeAccumulation,
        [working_workgroups, working_workgroups, 1],
    ));
    ensure_planned(&passes, indices.styled_glow_pass_index, "Glow pyramids")?;
    for (program, entry) in STYLED_GLOW_ENTRIES.into_iter().enumerate() {
        // Dispatched by `styled_glow` with the bind groups and sizes of each
        // level; the workgroups here are never used.
        passes.push(assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            entry,
            &layouts.bgl_styled_glow[program],
            InputBoundPass::StyledGlow(program),
            single_workgroup,
        ));
    }

    ensure_planned(&passes, indices.defocus_pass_index, "Lens Blur")?;
    for (program, entry) in DEFOCUS_ENTRIES.into_iter().enumerate() {
        // Dispatched by `defocus` with the bind groups and sizes of each
        // bin and level; the workgroups here are never used.
        passes.push(assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            entry,
            &layouts.bgl_defocus[program],
            InputBoundPass::Defocus(program),
            single_workgroup,
        ));
    }

    ensure_planned(&passes, indices.rcd_reference_pass_index, "RCD reference")?;
    if matches!(cfa_kind, CfaKind::Bayer) {
        passes.push(assembler.make_pass(
            shaders.bayer_rcd_p4_module.as_ref(),
            "bayer_rcd_reference",
            &layouts.bgl_rcd_reference,
            groups.bg_rcd_reference.clone(),
            image_workgroups,
        ));
    }

    ensure_planned(
        &passes,
        indices.raster_highlight_pass_index,
        "camera raster highlights",
    )?;
    passes.push(assembler.make_pass(
        shaders.highlight_module.as_ref(),
        "raster_highlight_reconstruct",
        &layouts.bgl_binned_highlights,
        groups.bg_binned_highlights.clone(),
        image_workgroups,
    ));

    ensure_planned(
        &passes,
        indices.capture_deconvolution_start_index,
        "capture deconvolution",
    )?;
    for (index, entry) in CAPTURE_DECONVOLUTION_ENTRIES.into_iter().enumerate() {
        let layout = match index {
            CAPTURE_PREPARE_PASS => &layouts.bgl_capture_prepare,
            CAPTURE_DIVIDE_V_PASS | CAPTURE_MULTIPLY_V_PASS | CAPTURE_APPLY_PASS => {
                &layouts.bgl_capture_apply
            }
            // The others read one work texture into another, like a colour
            // denoise scale.
            _ => &layouts.bgl_color_denoise,
        };
        passes.push(assembler.make_pass(
            shaders.capture_deconvolution_module.as_ref(),
            entry,
            layout,
            groups.bg_capture_deconvolution[index].clone(),
            image_workgroups,
        ));
    }

    ensure_planned(&passes, indices.mask_denoise_start_index, "mask denoise")?;
    for (entry, bind_group) in MASK_DENOISE_ENTRIES
        .iter()
        .zip(groups.bg_mask_denoise.iter().cycle())
    {
        passes.push(assembler.make_pass(
            shaders.mask_denoise_module.as_ref(),
            entry,
            &layouts.bgl_mask_denoise,
            bind_group.clone(),
            image_workgroups,
        ));
    }

    ensure_planned(&passes, indices.surface_start_index, "Surface")?;
    for (level, bind_group) in groups.bg_detail_pyramid.iter().enumerate() {
        passes.push(assembler.make_pass(
            shaders.creative_effects_module.as_ref(),
            &format!("build_surface_level_{level}"),
            &layouts.bgl_detail_pyramid,
            bind_group.clone(),
            image_workgroups,
        ));
    }
    passes.push(assembler.make_pass(
        shaders.creative_effects_module.as_ref(),
        "apply_surface_node",
        &layouts.bgl_surface,
        InputBoundPass::Surface,
        image_workgroups,
    ));

    ensure_planned(&passes, indices.surroundings_pass_index, "surroundings")?;
    for (index, entry) in ["accumulate_surroundings", "resolve_surroundings"]
        .into_iter()
        .enumerate()
    {
        passes.push(assembler.make_pass(
            shaders.tone_analysis_module.as_ref(),
            entry,
            &layouts.bgl_surroundings[index],
            InputBoundPass::Surroundings(index),
            [
                SURROUNDINGS_GRID_LONG.div_ceil(WORKGROUP_EDGE),
                SURROUNDINGS_GRID_LONG.div_ceil(WORKGROUP_EDGE),
                1,
            ],
        ));
    }

    // Scale 8 reads `tex1` (not `scene`), so Balanced quality can write its
    // output straight back to `scene` using scale 32's bind group (`tex1 -> scene`)
    // and skip the disabled scales 16 and 32 completely.
    let color_denoise_scale_8_to_scene_pass = Pass {
        pipeline: passes[indices.color_denoise_start_index + 3]
            .pipeline
            .clone(),
        bindings: groups.bg_color_denoise[5].clone().into(),
        workgroups: image_workgroups,
    };

    // These variants reuse the programs above with bind groups that read tex2:
    // the mask-blurred scene, or whatever else last wrote there.
    let mut post_blur_glow_passes = vec![Pass {
        pipeline: passes[indices.glow_prepare_pass_index].pipeline.clone(),
        bindings: groups.bg_glow_prepare_after_blur.clone().into(),
        workgroups: image_workgroups,
    }];
    post_blur_glow_passes.extend(groups.bg_glow_blur_after_blur.iter().enumerate().map(
        |(step, bind_group)| {
            Pass {
                pipeline: passes[indices.glow_blur_start_index + step]
                    .pipeline
                    .clone(),
                bindings: bind_group.clone().into(),
                workgroups: image_workgroups,
            }
        },
    ));
    let post_blur_pixelate_blocks_pass = Pass {
        pipeline: passes[indices.pixelate_blocks_pass_index].pipeline.clone(),
        bindings: groups.bg_pixelate_blocks_after_blur.clone().into(),
        workgroups: image_workgroups,
    };
    let post_blur_render_pass = Pass {
        pipeline: passes[indices.adjustment_render_pass_index]
            .pipeline
            .clone(),
        bindings: InputBoundPass::ViewAfterBlur.into(),
        workgroups: image_workgroups,
    };

    if assembler.next_program_index != indices.pass_count || passes.len() != indices.pass_count {
        return Err(anyhow!(
            "GPU render-plan mismatch for {:?}: built {} passes and consumed {} programs; expected {}",
            cfa_kind,
            passes.len(),
            assembler.next_program_index,
            indices.pass_count,
        ));
    }

    Ok(AssembledPasses {
        passes,
        color_denoise_scale_8_to_scene_pass,
        post_blur_glow_passes,
        post_blur_pixelate_blocks_pass,
        post_blur_render_pass,
        highlight_finish_pass,
        indices,
    })
}
