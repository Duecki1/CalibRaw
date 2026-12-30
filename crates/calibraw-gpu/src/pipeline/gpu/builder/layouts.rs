//! Bind group layouts of every pipeline stage.

use super::*;

pub(in crate::pipeline::gpu) struct BindGroupLayouts {
    pub(in crate::pipeline::gpu) bgl_scene_tone: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_effects: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_highlights: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_binned_highlights: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_monochrome: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl1: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl2: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl3: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_rcd_reference: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_dual_prepare: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_dual_detail: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl4: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_xtrans_state: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_xtrans_complete: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_xtrans_homogeneity: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_xtrans_accumulate: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_xtrans_smoothing: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_xtrans_finish: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_color_denoise: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_capture_prepare: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_capture_apply: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_tone_prepare: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_tone_blur: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_tone_reduce: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_adjust_prepare: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_mask_denoise: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_adjust_tone: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_detail_pyramid: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_adjust_effects: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_mask_blur: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_glow_prepare: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_glow_blur: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_styled_glow: [wgpu::BindGroupLayout; STYLED_GLOW_PASSES],
    pub(in crate::pipeline::gpu) bgl_defocus: [wgpu::BindGroupLayout; DEFOCUS_PASSES],
    pub(in crate::pipeline::gpu) bgl_pixelate_blocks: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_adjust_creative: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_adjust_render: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_image_light_accumulate: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_image_light_resolve: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_image_light_blur_horizontal: wgpu::BindGroupLayout,
    pub(in crate::pipeline::gpu) bgl_image_light_blur_vertical: wgpu::BindGroupLayout,
    /// The haze passes, in pass order (`HAZE_PASSES`).
    pub(in crate::pipeline::gpu) bgl_haze: [wgpu::BindGroupLayout; HAZE_PASSES],
    pub(in crate::pipeline::gpu) bgl_contour_accumulate: wgpu::BindGroupLayout,
    /// The surroundings passes, in pass order (`SURROUNDINGS_PASSES`).
    pub(in crate::pipeline::gpu) bgl_surroundings: [wgpu::BindGroupLayout; SURROUNDINGS_PASSES],
    pub(in crate::pipeline::gpu) bgl_surface: wgpu::BindGroupLayout,
    /// The scene emission passes, in pass order (`SCENE_EMISSION_PASSES`).
    pub(in crate::pipeline::gpu) bgl_scene_emission: [wgpu::BindGroupLayout; SCENE_EMISSION_PASSES],
    pub(in crate::pipeline::gpu) bgl_scene_bake_accumulation: wgpu::BindGroupLayout,
}

pub(in crate::pipeline::gpu) fn create_bind_group_layouts(
    device: &wgpu::Device,
    program_template: Option<&RawGpuProgramTemplate>,
    cfa_kind: CfaKind,
    demosaic_format: wgpu::TextureFormat,
    work_format: wgpu::TextureFormat,
    tone_format: wgpu::TextureFormat,
) -> BindGroupLayouts {
    let common_entries = [
        buffer_entry(0),
        texture_entry(1, wgpu::TextureSampleType::Uint),
        texture_entry(2, wgpu::TextureSampleType::Uint),
        texture_entry(19, wgpu::TextureSampleType::Float { filterable: false }),
    ];

    let bgl_scene_tone = program_template
        .map(|template| template.pipelines[0].get_bind_group_layout(1))
        .unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl scene-tone uniforms",
                &[buffer_entry(0), dispatch_band_entry(1)],
            )
        });
    let bgl_effects = program_template
        .map(|template| template.pipelines[0].get_bind_group_layout(2))
        .unwrap_or_else(|| {
            create_bind_group_layout(device, "bgl effects uniforms", &[buffer_entry(0)])
        });

    // A template's programs are in pass order; take each pass's layout from
    // its planned position. Offsets from `demosaic_start_index` follow the
    // CFA's own demosaic list in `assemble_passes`.
    let plan = StageIndices::plan(cfa_kind);
    let reused_layout = |pass_index: usize| {
        program_template.map(|template| template.pipelines[pass_index].get_bind_group_layout(0))
    };

    let bgl_highlights = reused_layout(plan.highlight_pass_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl highlights",
            &[
                common_entries[0],
                common_entries[1],
                common_entries[2],
                common_entries[3],
                storage_texture_entry(
                    3,
                    wgpu::TextureFormat::R32Float,
                    wgpu::StorageTextureAccess::WriteOnly,
                ),
                texture_entry(13, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(14, wgpu::TextureSampleType::Float { filterable: false }),
            ],
        )
    });

    // Highlight reconstruction of a binned source: its RGB source,
    // AI-denoised RGB and clipping in, camera RGB out (highlights.wgsl).
    let bgl_binned_highlights =
        reused_layout(plan.binned_highlight_pass_index).unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl binned highlights",
                &[
                    common_entries[0],
                    storage_texture_entry(10, work_format, wgpu::StorageTextureAccess::WriteOnly),
                    texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
                    texture_entry(12, wgpu::TextureSampleType::Float { filterable: false }),
                    texture_entry(13, wgpu::TextureSampleType::Float { filterable: false }),
                    texture_entry(14, wgpu::TextureSampleType::Float { filterable: false }),
                    texture_entry(15, wgpu::TextureSampleType::Float { filterable: false }),
                ],
            )
        });

    // A monochrome sensor's RAW stage (highlights.wgsl
    // `monochrome_passthrough`): its photosites in, camera RGB out to
    // highlight work A.
    let bgl_monochrome = (matches!(cfa_kind, CfaKind::Monochrome)
        .then(|| reused_layout(plan.demosaic_start_index))
        .flatten())
    .unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl monochrome sensor",
            &[
                common_entries[0],
                common_entries[1],
                common_entries[2],
                common_entries[3],
                storage_texture_entry(10, work_format, wgpu::StorageTextureAccess::WriteOnly),
                texture_entry(13, wgpu::TextureSampleType::Float { filterable: false }),
            ],
        )
    });

    let bgl1 = (matches!(cfa_kind, CfaKind::Bayer)
        .then(|| reused_layout(plan.demosaic_start_index))
        .flatten())
    .unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl1",
            &[
                common_entries[0],
                common_entries[1],
                common_entries[2],
                common_entries[3],
                texture_entry(3, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(4, demosaic_format, wgpu::StorageTextureAccess::WriteOnly),
            ],
        )
    });

    let bgl2 = (matches!(cfa_kind, CfaKind::Bayer)
        .then(|| reused_layout(plan.demosaic_start_index + 1))
        .flatten())
    .unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl2",
            &[
                common_entries[0],
                common_entries[1],
                common_entries[2],
                common_entries[3],
                texture_entry(3, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(5, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(6, demosaic_format, wgpu::StorageTextureAccess::WriteOnly),
            ],
        )
    });

    let bgl3 = (matches!(cfa_kind, CfaKind::Bayer)
        .then(|| reused_layout(plan.demosaic_start_index + 2))
        .flatten())
    .unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl3",
            &[
                common_entries[0],
                common_entries[1],
                common_entries[2],
                common_entries[3],
                texture_entry(3, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(7, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(8, demosaic_format, wgpu::StorageTextureAccess::WriteOnly),
            ],
        )
    });

    // Reads RCD's planes and writes the reference (pass4.wgsl
    // `bayer_rcd_reference`). X-Trans pipelines never dispatch it.
    let bgl_rcd_reference = (matches!(cfa_kind, CfaKind::Bayer)
        .then(|| reused_layout(plan.rcd_reference_pass_index))
        .flatten())
    .unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl RCD reference",
            &[
                common_entries[0],
                common_entries[1],
                common_entries[2],
                common_entries[3],
                texture_entry(3, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(7, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(9, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(
                    47,
                    RCD_REFERENCE_FORMAT,
                    wgpu::StorageTextureAccess::WriteOnly,
                ),
            ],
        )
    });

    // The prepare pass reads the CFA and the sensor's reference demosaic:
    // RCD's planes or its stored reference for Bayer, the Markesteijn result
    // for X-Trans. Monochrome pipelines plan no dual passes and take Bayer's
    // layouts, which they never dispatch.
    let demosaics = cfa_kind != CfaKind::Monochrome;
    let bgl_dual_prepare = (demosaics
        .then(|| reused_layout(plan.demosaic_dual_start_index))
        .flatten())
    .unwrap_or_else(|| {
        let reference_entries = match cfa_kind {
            CfaKind::Bayer | CfaKind::Monochrome => vec![
                texture_entry(7, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(9, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(46, wgpu::TextureSampleType::Float { filterable: false }),
            ],
            CfaKind::XTrans => vec![texture_entry(
                26,
                wgpu::TextureSampleType::Float { filterable: false },
            )],
        };
        let entries: Vec<_> = common_entries
            .into_iter()
            .chain([texture_entry(
                3,
                wgpu::TextureSampleType::Float { filterable: false },
            )])
            .chain(reference_entries)
            .chain([storage_texture_entry(
                20,
                demosaic_format,
                wgpu::StorageTextureAccess::WriteOnly,
            )])
            .collect();
        create_bind_group_layout(device, "bgl dual demosaic prepare", &entries)
    });

    let bgl_dual_detail = (demosaics
        .then(|| reused_layout(plan.demosaic_dual_start_index + 1))
        .flatten())
    .unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl dual demosaic detail",
            &[
                common_entries[0],
                common_entries[1],
                common_entries[2],
                common_entries[3],
                texture_entry(21, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(22, demosaic_format, wgpu::StorageTextureAccess::WriteOnly),
            ],
        )
    });

    let bgl4 = (matches!(cfa_kind, CfaKind::Bayer)
        .then(|| reused_layout(plan.demosaic_finish_index))
        .flatten())
    .unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl4",
            &[
                common_entries[0],
                common_entries[1],
                common_entries[2],
                common_entries[3],
                texture_entry(3, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(7, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(9, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(23, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(46, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(10, demosaic_format, wgpu::StorageTextureAccess::WriteOnly),
            ],
        )
    });

    // Markesteijn (xtrans_demosaic.wgsl): every pass sees both states, lo
    // and hi, and writes a state, the homogeneity map or the result. The
    // smoothing pass reads the accumulated result instead.
    let xtrans_layout = |index: usize, label: &str, outputs: &[wgpu::BindGroupLayoutEntry]| {
        (matches!(cfa_kind, CfaKind::XTrans)
            .then(|| reused_layout(index))
            .flatten())
        .unwrap_or_else(|| {
            let states = [27, 28, 29, 30].map(|binding| {
                texture_entry(
                    binding,
                    wgpu::TextureSampleType::Float { filterable: false },
                )
            });
            let entries: Vec<_> = common_entries
                .into_iter()
                .chain([texture_entry(
                    3,
                    wgpu::TextureSampleType::Float { filterable: false },
                )])
                .chain(states)
                .chain(outputs.iter().copied())
                .collect();
            create_bind_group_layout(device, label, &entries)
        })
    };
    let state_output =
        storage_texture_entry(24, demosaic_format, wgpu::StorageTextureAccess::WriteOnly);
    let bgl_xtrans_state = xtrans_layout(
        plan.demosaic_start_index,
        "bgl X-Trans Markesteijn state",
        &[state_output],
    );
    let bgl_xtrans_complete = xtrans_layout(
        plan.demosaic_start_index + XTRANS_COMPLETE_PASSES[0],
        "bgl X-Trans Markesteijn completed state",
        &[
            state_output,
            storage_texture_entry(32, demosaic_format, wgpu::StorageTextureAccess::WriteOnly),
        ],
    );
    let bgl_xtrans_homogeneity = xtrans_layout(
        plan.demosaic_start_index + XTRANS_HOMOGENEITY_PASS,
        "bgl X-Trans Markesteijn homogeneity",
        &[storage_texture_entry(
            25,
            wgpu::TextureFormat::R32Uint,
            wgpu::StorageTextureAccess::WriteOnly,
        )],
    );
    let bgl_xtrans_accumulate = xtrans_layout(
        plan.demosaic_start_index + XTRANS_ACCUMULATE_PASS,
        "bgl X-Trans Markesteijn accumulate",
        &[
            texture_entry(31, wgpu::TextureSampleType::Uint),
            state_output,
        ],
    );
    let bgl_xtrans_smoothing = xtrans_layout(
        plan.demosaic_start_index + XTRANS_SMOOTHING_PASS,
        "bgl X-Trans Markesteijn smoothing",
        &[
            texture_entry(26, wgpu::TextureSampleType::Float { filterable: false }),
            state_output,
        ],
    );

    let bgl_xtrans_finish = (matches!(cfa_kind, CfaKind::XTrans)
        .then(|| reused_layout(plan.demosaic_finish_index))
        .flatten())
    .unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl X-Trans finish",
            &[
                common_entries[0],
                common_entries[1],
                common_entries[2],
                common_entries[3],
                texture_entry(3, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(26, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(23, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(10, demosaic_format, wgpu::StorageTextureAccess::WriteOnly),
            ],
        )
    });

    // Also the raster finish's: both read one texture and write another.
    let bgl_color_denoise = reused_layout(plan.color_denoise_start_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl multiscale color denoise",
            &[
                buffer_entry(0),
                storage_texture_entry(10, demosaic_format, wgpu::StorageTextureAccess::WriteOnly),
                texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
            ],
        )
    });

    // Capture deconvolution's first pass reads the scene, the CFA for its
    // clipped photosites, a binned view's clipping and a raster's source
    // pixels, and writes tex1
    // (capture_deconvolution.wgsl `capture_prepare`).
    let bgl_capture_prepare =
        reused_layout(plan.capture_deconvolution_start_index + CAPTURE_PREPARE_PASS)
            .unwrap_or_else(|| {
                create_bind_group_layout(
                    device,
                    "bgl capture deconvolution prepare",
                    &[
                        common_entries[0],
                        common_entries[1],
                        common_entries[2],
                        common_entries[3],
                        storage_texture_entry(
                            10,
                            work_format,
                            wgpu::StorageTextureAccess::WriteOnly,
                        ),
                        texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
                        texture_entry(15, wgpu::TextureSampleType::Float { filterable: false }),
                        texture_entry(16, wgpu::TextureSampleType::Float { filterable: false }),
                    ],
                )
            });
    // Its apply pass reads the deconvolved luminance and the scene into tex2.
    let bgl_capture_apply = reused_layout(
        plan.capture_deconvolution_start_index + CAPTURE_APPLY_PASS,
    )
    .unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl capture deconvolution apply",
            &[
                buffer_entry(0),
                storage_texture_entry(10, work_format, wgpu::StorageTextureAccess::WriteOnly),
                texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(12, wgpu::TextureSampleType::Float { filterable: false }),
            ],
        )
    });

    let bgl_tone_prepare = reused_layout(plan.tone_prepare_pass_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl tone prepare",
            &[
                buffer_entry(0),
                texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
                storage_buffer_entry(15, false),
                storage_buffer_entry(20, true),
                storage_texture_entry(18, tone_format, wgpu::StorageTextureAccess::WriteOnly),
            ],
        )
    });

    let bgl_tone_blur = reused_layout(plan.tone_blur_pass_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl tone guide blur",
            &[
                buffer_entry(0),
                texture_entry(17, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(18, tone_format, wgpu::StorageTextureAccess::WriteOnly),
            ],
        )
    });

    let bgl_tone_reduce = reused_layout(plan.tone_reduce_pass_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl tone histogram reduction",
            &[
                storage_buffer_entry(15, false),
                storage_buffer_entry(16, false),
            ],
        )
    });

    let bgl_adjust_prepare =
        reused_layout(plan.adjustment_prepare_pass_index).unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl scene preparation",
                &[
                    common_entries[0],
                    common_entries[1],
                    common_entries[2],
                    common_entries[3],
                    texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
                    storage_texture_entry(21, work_format, wgpu::StorageTextureAccess::WriteOnly),
                    storage_buffer_entry(16, true),
                    texture_entry(17, wgpu::TextureSampleType::Float { filterable: false }),
                    storage_buffer_entry(20, true),
                    texture_array_entry(27, wgpu::TextureSampleType::Float { filterable: true }),
                    sampler_entry(28),
                    storage_buffer_entry(33, true),
                    storage_buffer_entry(54, true),
                    texture_entry(60, wgpu::TextureSampleType::Float { filterable: false }),
                ],
            )
        });

    let bgl_mask_denoise = reused_layout(plan.mask_denoise_start_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl mask denoise",
            &[
                buffer_entry(0),
                storage_texture_entry(10, work_format, wgpu::StorageTextureAccess::WriteOnly),
                texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
                texture_array_entry(27, wgpu::TextureSampleType::Float { filterable: true }),
                sampler_entry(28),
                storage_buffer_entry(33, true),
            ],
        )
    });

    let bgl_adjust_tone = reused_layout(plan.adjustment_tone_pass_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl scene tone edits",
            &[
                buffer_entry(0),
                texture_entry(22, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(23, work_format, wgpu::StorageTextureAccess::WriteOnly),
                storage_buffer_entry(16, true),
                texture_entry(17, wgpu::TextureSampleType::Float { filterable: false }),
                storage_buffer_entry(20, true),
                texture_array_entry(27, wgpu::TextureSampleType::Float { filterable: true }),
                sampler_entry(28),
                storage_buffer_entry(33, true),
            ],
        )
    });

    let bgl_detail_pyramid = reused_layout(plan.detail_pyramid_start_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl detail pyramid",
            &[
                buffer_entry(0),
                texture_entry(22, wgpu::TextureSampleType::Float { filterable: false }),
                texture_entry(50, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(51, work_format, wgpu::StorageTextureAccess::WriteOnly),
            ],
        )
    });

    let work_filterable = work_format == wgpu::TextureFormat::Rgba16Float;
    let bgl_adjust_effects =
        reused_layout(plan.adjustment_effects_pass_index).unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl scene presence and color",
                &[
                    buffer_entry(0),
                    texture_entry(
                        22,
                        wgpu::TextureSampleType::Float {
                            filterable: work_filterable,
                        },
                    ),
                    storage_texture_entry(23, work_format, wgpu::StorageTextureAccess::WriteOnly),
                    texture_entry(50, wgpu::TextureSampleType::Float { filterable: false }),
                    texture_array_entry(27, wgpu::TextureSampleType::Float { filterable: true }),
                    sampler_entry(28),
                    storage_buffer_entry(33, true),
                ],
            )
        });

    // The steps after the first; the first binds the creative layout.
    let bgl_mask_blur = reused_layout(plan.mask_blur_start_index + 1).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl mask Blur diffusion",
            &[
                buffer_entry(0),
                texture_entry(24, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(25, work_format, wgpu::StorageTextureAccess::WriteOnly),
                texture_array_entry(27, wgpu::TextureSampleType::Float { filterable: true }),
                sampler_entry(28),
                storage_buffer_entry(33, true),
            ],
        )
    });

    let bgl_glow_prepare = reused_layout(plan.glow_prepare_pass_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl Glow source extraction",
            &[
                buffer_entry(0),
                texture_entry(24, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(31, work_format, wgpu::StorageTextureAccess::WriteOnly),
                texture_array_entry(27, wgpu::TextureSampleType::Float { filterable: true }),
                sampler_entry(28),
                storage_buffer_entry(33, true),
            ],
        )
    });

    let bgl_glow_blur = reused_layout(plan.glow_blur_start_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl Glow diffusion",
            &[
                buffer_entry(0),
                texture_entry(30, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(31, work_format, wgpu::StorageTextureAccess::WriteOnly),
            ],
        )
    });

    let bgl_pixelate_blocks = reused_layout(plan.pixelate_blocks_pass_index).unwrap_or_else(|| {
        create_bind_group_layout(
            device,
            "bgl Pixelate block averages",
            &[
                buffer_entry(0),
                texture_entry(24, wgpu::TextureSampleType::Float { filterable: false }),
                storage_texture_entry(37, work_format, wgpu::StorageTextureAccess::WriteOnly),
                storage_buffer_entry(33, true),
            ],
        )
    });

    let bgl_adjust_creative =
        reused_layout(plan.adjustment_creative_pass_index).unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl scene effects",
                &[
                    buffer_entry(0),
                    texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
                    texture_entry(
                        24,
                        wgpu::TextureSampleType::Float {
                            filterable: work_filterable,
                        },
                    ),
                    storage_texture_entry(25, work_format, wgpu::StorageTextureAccess::WriteOnly),
                    texture_entry(30, wgpu::TextureSampleType::Float { filterable: false }),
                    texture_array_entry(27, wgpu::TextureSampleType::Float { filterable: true }),
                    sampler_entry(28),
                    storage_buffer_entry(33, true),
                    texture_array_entry(34, wgpu::TextureSampleType::Float { filterable: true }),
                    storage_buffer_entry(16, true),
                    texture_entry(36, wgpu::TextureSampleType::Float { filterable: false }),
                    texture_entry(45, wgpu::TextureSampleType::Float { filterable: true }),
                    texture_entry(83, wgpu::TextureSampleType::Float { filterable: true }),
                    // The scene bake and the light bake (scene/geometry.wgsl),
                    // and the camera profile its coverage guide is read with.
                    buffer_entry(85),
                    // The light bake: its lights and each surface's visibility.
                    buffer_entry(104),
                    texture_array_entry(112, wgpu::TextureSampleType::Float { filterable: true }),
                    texture_array_entry(113, wgpu::TextureSampleType::Float { filterable: true }),
                    // The working image.
                    texture_entry(117, wgpu::TextureSampleType::Float { filterable: true }),
                    // The pipeline's air light (scene/air_light.wgsl).
                    texture_array_entry(114, wgpu::TextureSampleType::Float { filterable: false }),
                    buffer_entry(115),
                    storage_buffer_entry(20, true),
                    // The Glow's near pyramid and full-image map (styled_glow.wgsl).
                    texture_array_entry(118, wgpu::TextureSampleType::Float { filterable: true }),
                    texture_array_entry(119, wgpu::TextureSampleType::Float { filterable: true }),
                    // Lens Blur's result, which the first Blur stage blends
                    // (defocus.wgsl).
                    texture_array_entry(124, wgpu::TextureSampleType::Float { filterable: false }),
                ],
            )
        });

    let bgl_adjust_render = create_bind_group_layout(
        device,
        "bgl scene look view and output",
        &[
            buffer_entry(0),
            storage_texture_entry(
                12,
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::StorageTextureAccess::WriteOnly,
            ),
            texture_entry(26, wgpu::TextureSampleType::Float { filterable: false }),
            storage_buffer_entry(16, true),
            storage_buffer_entry(20, true),
            texture_array_entry(27, wgpu::TextureSampleType::Float { filterable: true }),
            sampler_entry(28),
            storage_texture_entry(29, work_format, wgpu::StorageTextureAccess::WriteOnly),
            storage_buffer_entry(33, true),
            texture_3d_entry(61),
            // The graphics atlas, read with textureLoad (graphics.wgsl).
            texture_entry(62, wgpu::TextureSampleType::Float { filterable: false }),
        ],
    );
    let bgl_adjust_render =
        reused_layout(plan.adjustment_render_pass_index).unwrap_or(bgl_adjust_render);

    let image_light_write = |binding| {
        storage_texture_entry(
            binding,
            IMAGE_LIGHT_FORMAT,
            wgpu::StorageTextureAccess::WriteOnly,
        )
    };
    let image_light_read = |binding| {
        texture_entry(
            binding,
            wgpu::TextureSampleType::Float { filterable: false },
        )
    };
    let bgl_image_light_accumulate = reused_layout(plan.image_light_accumulate_pass_index)
        .unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl image-light accumulation",
                &[
                    buffer_entry(0),
                    texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
                    storage_buffer_entry(20, true),
                    storage_buffer_entry(38, false),
                ],
            )
        });
    let bgl_image_light_resolve = reused_layout(plan.image_light_resolve_pass_index)
        .unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl image-light resolve",
                &[
                    buffer_entry(0),
                    storage_buffer_entry(16, false),
                    storage_buffer_entry(38, false),
                    image_light_write(39),
                ],
            )
        });
    let bgl_image_light_blur_horizontal = reused_layout(plan.image_light_blur_pass_index)
        .unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl image-light horizontal blur",
                &[
                    buffer_entry(0),
                    image_light_read(40),
                    image_light_write(41),
                    image_light_write(42),
                ],
            )
        });
    let bgl_image_light_blur_vertical = reused_layout(plan.image_light_blur_pass_index + 1)
        .unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl image-light vertical blur",
                &[
                    buffer_entry(0),
                    image_light_read(43),
                    image_light_read(44),
                    image_light_write(39),
                ],
            )
        });

    let haze_write = |binding| {
        storage_texture_entry(
            binding,
            HAZE_MAP_FORMAT,
            wgpu::StorageTextureAccess::WriteOnly,
        )
    };
    let haze_read = |binding| {
        texture_entry(
            binding,
            wgpu::TextureSampleType::Float { filterable: false },
        )
    };
    let haze_entries: [&[wgpu::BindGroupLayoutEntry]; HAZE_PASSES] = [
        &[
            buffer_entry(0),
            texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
            storage_buffer_entry(20, true),
            storage_buffer_entry(52, false),
        ],
        &[
            buffer_entry(0),
            storage_buffer_entry(16, true),
            storage_buffer_entry(52, false),
            storage_buffer_entry(53, false),
        ],
        &[
            buffer_entry(0),
            storage_buffer_entry(52, false),
            storage_buffer_entry(54, true),
            haze_write(55),
        ],
        // The coefficient pass also reads the grid for the depth base.
        &[
            buffer_entry(0),
            storage_buffer_entry(52, false),
            haze_read(56),
            haze_write(57),
        ],
        &[buffer_entry(0), haze_read(58), haze_write(59)],
    ];
    let haze_labels: [&str; HAZE_PASSES] = [
        "bgl haze accumulation",
        "bgl haze airlight",
        "bgl haze transmission",
        "bgl haze guided-filter coefficients",
        "bgl haze coefficient smoothing",
    ];
    let bgl_haze = std::array::from_fn(|index| {
        reused_layout(plan.haze_accumulate_pass_index + index).unwrap_or_else(|| {
            create_bind_group_layout(device, haze_labels[index], haze_entries[index])
        })
    });

    let bgl_contour_accumulate =
        reused_layout(plan.contour_accumulate_pass_index).unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl contour accumulation",
                &[
                    buffer_entry(0),
                    texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
                    storage_buffer_entry(20, true),
                    storage_buffer_entry(78, false),
                ],
            )
        });

    let surroundings_entries: [&[wgpu::BindGroupLayoutEntry]; SURROUNDINGS_PASSES] = [
        &[
            buffer_entry(0),
            texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
            storage_buffer_entry(20, true),
            storage_buffer_entry(141, false),
        ],
        &[
            buffer_entry(0),
            storage_buffer_entry(141, false),
            storage_texture_entry(
                142,
                SURROUNDINGS_FORMAT,
                wgpu::StorageTextureAccess::WriteOnly,
            ),
        ],
    ];
    let surroundings_labels: [&str; SURROUNDINGS_PASSES] =
        ["bgl surroundings accumulation", "bgl surroundings resolve"];
    let bgl_surroundings = std::array::from_fn(|index| {
        reused_layout(plan.surroundings_pass_index + index).unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                surroundings_labels[index],
                surroundings_entries[index],
            )
        })
    });
    let bgl_surface = reused_layout(plan.surface_start_index + DETAIL_PYRAMID_LEVELS)
        .unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl Surface",
                &[
                    buffer_entry(0),
                    texture_entry(17, wgpu::TextureSampleType::Float { filterable: false }),
                    texture_entry(22, wgpu::TextureSampleType::Float { filterable: false }),
                    storage_texture_entry(23, work_format, wgpu::StorageTextureAccess::WriteOnly),
                    texture_array_entry(27, wgpu::TextureSampleType::Float { filterable: true }),
                    sampler_entry(28),
                    storage_buffer_entry(33, true),
                    texture_entry(50, wgpu::TextureSampleType::Float { filterable: false }),
                    texture_entry(143, wgpu::TextureSampleType::Float { filterable: true }),
                ],
            )
        });

    let emission_write = |binding| {
        storage_texture_entry(
            binding,
            SCENE_EMISSION_FORMAT,
            wgpu::StorageTextureAccess::WriteOnly,
        )
    };
    let emission_read = |binding| {
        texture_entry(
            binding,
            wgpu::TextureSampleType::Float { filterable: false },
        )
    };
    let scene_emission_entries: [&[wgpu::BindGroupLayoutEntry]; SCENE_EMISSION_PASSES] = [
        &[
            buffer_entry(0),
            sampler_entry(28),
            storage_buffer_entry(33, true),
            texture_array_entry(34, wgpu::TextureSampleType::Float { filterable: true }),
            // The scene bake's depth (scene/geometry.wgsl).
            buffer_entry(85),
            texture_array_entry(113, wgpu::TextureSampleType::Float { filterable: true }),
            storage_buffer_entry(78, true),
            emission_write(79),
        ],
        &[
            buffer_entry(0),
            storage_buffer_entry(16, true),
            buffer_entry(85),
            texture_array_entry(113, wgpu::TextureSampleType::Float { filterable: true }),
            emission_read(80),
            emission_write(81),
        ],
        &[
            buffer_entry(0),
            storage_buffer_entry(16, true),
            buffer_entry(85),
            emission_read(80),
            emission_write(81),
        ],
    ];
    let scene_emission_labels: [&str; SCENE_EMISSION_PASSES] = [
        "bgl scene emission emitters",
        "bgl scene emission on surfaces",
        "bgl scene emission volume",
    ];
    let bgl_scene_emission = std::array::from_fn(|index| {
        reused_layout(plan.scene_emission_pass_index + index).unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                scene_emission_labels[index],
                scene_emission_entries[index],
            )
        })
    });
    let bgl_scene_bake_accumulation = reused_layout(plan.scene_bake_accumulation_pass_index)
        .unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                "bgl scene bake accumulation",
                &[
                    buffer_entry(0),
                    texture_entry(11, wgpu::TextureSampleType::Float { filterable: false }),
                    storage_buffer_entry(20, true),
                    storage_buffer_entry(84, false),
                    buffer_entry(85),
                ],
            )
        });
    let styled_glow_entries = styled_glow_layout_entries();
    let bgl_styled_glow = std::array::from_fn(|program| {
        reused_layout(plan.styled_glow_pass_index + program).unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                STYLED_GLOW_LAYOUT_LABELS[program],
                &styled_glow_entries[program],
            )
        })
    });
    let defocus_entries = defocus_layout_entries();
    let bgl_defocus = std::array::from_fn(|program| {
        reused_layout(plan.defocus_pass_index + program).unwrap_or_else(|| {
            create_bind_group_layout(
                device,
                DEFOCUS_LAYOUT_LABELS[program],
                &defocus_entries[program],
            )
        })
    });
    BindGroupLayouts {
        bgl_scene_tone,
        bgl_effects,
        bgl_highlights,
        bgl_binned_highlights,
        bgl_monochrome,
        bgl1,
        bgl2,
        bgl3,
        bgl_dual_prepare,
        bgl_dual_detail,
        bgl4,
        bgl_rcd_reference,
        bgl_xtrans_state,
        bgl_xtrans_complete,
        bgl_xtrans_homogeneity,
        bgl_xtrans_accumulate,
        bgl_xtrans_smoothing,
        bgl_xtrans_finish,
        bgl_color_denoise,
        bgl_capture_prepare,
        bgl_capture_apply,
        bgl_tone_prepare,
        bgl_tone_blur,
        bgl_tone_reduce,
        bgl_adjust_prepare,
        bgl_mask_denoise,
        bgl_adjust_tone,
        bgl_detail_pyramid,
        bgl_adjust_effects,
        bgl_mask_blur,
        bgl_glow_prepare,
        bgl_glow_blur,
        bgl_styled_glow,
        bgl_defocus,
        bgl_pixelate_blocks,
        bgl_adjust_creative,
        bgl_adjust_render,
        bgl_image_light_accumulate,
        bgl_image_light_resolve,
        bgl_image_light_blur_horizontal,
        bgl_image_light_blur_vertical,
        bgl_haze,
        bgl_contour_accumulate,
        bgl_surroundings,
        bgl_surface,
        bgl_scene_emission,
        bgl_scene_bake_accumulation,
    }
}
