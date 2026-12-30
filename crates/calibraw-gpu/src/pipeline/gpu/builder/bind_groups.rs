//! Bind groups connecting the allocated surfaces and buffers to each stage.

use super::*;

pub(in crate::pipeline::gpu) struct BindGroups {
    pub(in crate::pipeline::gpu) scene_tone_bind_group: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) effects_bind_group: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_highlights: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_binned_highlights: wgpu::BindGroup,
    /// Monochrome pipelines only: their RAW stage's one pass.
    pub(in crate::pipeline::gpu) bg_monochrome: Option<wgpu::BindGroup>,
    pub(in crate::pipeline::gpu) bg1: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg2: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg3: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_rcd_reference: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_dual_prepare: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_dual_detail: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg4: wgpu::BindGroup,
    /// X-Trans pipelines only, in `XTRANS_MARKESTEIJN_ENTRIES` order.
    pub(in crate::pipeline::gpu) bg_xtrans_markesteijn:
        Option<[wgpu::BindGroup; XTRANS_MARKESTEIJN_ENTRIES.len()]>,
    pub(in crate::pipeline::gpu) bg_xtrans_finish: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_raster_finish: wgpu::BindGroup,
    /// The raster finish program reading the camera RGB that binned or
    /// camera-linear raster highlight reconstruction writes to highlight
    /// work A.
    pub(in crate::pipeline::gpu) bg_highlight_finish: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_color_denoise: [wgpu::BindGroup; 6],
    pub(in crate::pipeline::gpu) bg_chromatic_aberration_prepare: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_chromatic_aberration_fringes: wgpu::BindGroup,
    /// The capture deconvolution passes, in `CAPTURE_DECONVOLUTION_ENTRIES`
    /// order.
    pub(in crate::pipeline::gpu) bg_capture_deconvolution: [wgpu::BindGroup; 9],
    pub(in crate::pipeline::gpu) bg_tone_prepare: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_tone_horizontal: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_tone_vertical: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_tone_reduce: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_mask_denoise: [wgpu::BindGroup; MASK_DENOISE_LEVELS],
    pub(in crate::pipeline::gpu) bg_adjust_tone: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_adjust_local_tone: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_detail_pyramid: [wgpu::BindGroup; DETAIL_PYRAMID_LEVELS],
    pub(in crate::pipeline::gpu) bg_adjust_effects: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_adjust_effects_copy: wgpu::BindGroup,
    /// The mask Blur steps after the first, which binds the scene's inputs
    /// (`InputBoundPass::EffectsFromTex1`).
    pub(in crate::pipeline::gpu) bg_mask_blur: [wgpu::BindGroup; MASK_BLUR_STEPS - 1],
    pub(in crate::pipeline::gpu) bg_glow_prepare: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_glow_blur: [wgpu::BindGroup; GLOW_BLUR_STEPS],
    pub(in crate::pipeline::gpu) bg_glow_prepare_after_blur: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_glow_blur_after_blur: [wgpu::BindGroup; GLOW_BLUR_STEPS],
    pub(in crate::pipeline::gpu) bg_pixelate_blocks: wgpu::BindGroup,
    pub(in crate::pipeline::gpu) bg_pixelate_blocks_after_blur: wgpu::BindGroup,
}

/// Mask denoise, the detail pyramid, Surface and Pixelate share scratch after
/// demosaicing, each done with it before the next starts. On
/// X-Trans, highlight work A can hold the cached AI source for the next
/// RAW dispatch. Markesteijn's completed state has the same extent and
/// format and is dead by the time the output stage starts.
fn output_scratch(surfaces: &PipelineSurfaces) -> &wgpu::TextureView {
    surfaces
        .xtrans_complete_view
        .as_ref()
        .unwrap_or(&surfaces.highlight_work_a_view)
}

pub(in crate::pipeline::gpu) fn create_bind_groups(
    device: &wgpu::Device,
    layouts: &BindGroupLayouts,
    buffers: &PipelineBuffers,
    surfaces: &PipelineSurfaces,
    dispatch_bands: &DispatchBands,
    cfa_kind: CfaKind,
    stores_rcd_reference: bool,
) -> BindGroups {
    let PipelineBuffers {
        camera_uniforms_buffer,
        scene_tone_uniforms_buffer,
        effects_uniforms_buffer,
        mask_data_buffer,
        tone_histogram_buffer,
        tone_stats_buffer,
        profile_buffer,
        ..
    } = buffers;
    let PipelineSurfaces {
        display_linear_view,
        reconstructed_raw_view,
        highlight_work_a_view,
        highlight_work_b_view,
        rcd_reference_view: stored_reference_view,
        rgb_source_view,
        binned_ai_view,
        binned_clipping_view,
        scene_view,
        tex1_view,
        tex2_view,
        tone_guide_a_view,
        tone_guide_b_view,
        raw_view,
        color_view,
        black_view,
        lens_shading_view,
        highlight_model_view,
        mask_view,
        mask_sampler,
        xtrans_homogeneity_view,
        xtrans_complete_view,
        ..
    } = surfaces;

    let scene_tone_bind_group = create_bind_group(
        device,
        "bg scene-tone uniforms",
        &layouts.bgl_scene_tone,
        &[
            buffer_binding(0, scene_tone_uniforms_buffer),
            dispatch_bands.binding(1),
        ],
    );
    let effects_bind_group = create_bind_group(
        device,
        "bg effects uniforms",
        &layouts.bgl_effects,
        &[buffer_binding(0, effects_uniforms_buffer)],
    );

    let bg_highlights = create_bind_group(
        device,
        "bg highlight reconstruction",
        &layouts.bgl_highlights,
        &[
            buffer_binding(0, camera_uniforms_buffer),
            texture_binding(1, raw_view),
            texture_binding(2, color_view),
            texture_binding(19, black_view),
            texture_binding(3, reconstructed_raw_view),
            texture_binding(13, lens_shading_view),
            texture_binding(14, highlight_model_view),
        ],
    );

    let bg_binned_highlights = create_bind_group(
        device,
        "bg binned highlight reconstruction",
        &layouts.bgl_binned_highlights,
        &[
            buffer_binding(0, camera_uniforms_buffer),
            texture_binding(10, highlight_work_a_view),
            texture_binding(11, rgb_source_view),
            texture_binding(12, binned_ai_view),
            texture_binding(15, binned_clipping_view),
            texture_binding(13, lens_shading_view),
            texture_binding(14, highlight_model_view),
        ],
    );

    // Writes highlight work A, which the binned finish reads the same way.
    let bg_monochrome = matches!(cfa_kind, CfaKind::Monochrome).then(|| {
        create_bind_group(
            device,
            "bg monochrome sensor",
            &layouts.bgl_monochrome,
            &[
                buffer_binding(0, camera_uniforms_buffer),
                texture_binding(1, raw_view),
                texture_binding(2, color_view),
                texture_binding(19, black_view),
                texture_binding(10, highlight_work_a_view),
                texture_binding(13, lens_shading_view),
            ],
        )
    });

    let bg1 = create_bind_group(
        device,
        "bg1",
        &layouts.bgl1,
        &[
            buffer_binding(0, camera_uniforms_buffer),
            texture_binding(1, raw_view),
            texture_binding(2, color_view),
            texture_binding(19, black_view),
            texture_binding(3, reconstructed_raw_view),
            texture_binding(4, tex1_view),
        ],
    );

    let bg2 = create_bind_group(
        device,
        "bg2",
        &layouts.bgl2,
        &[
            buffer_binding(0, camera_uniforms_buffer),
            texture_binding(1, raw_view),
            texture_binding(2, color_view),
            texture_binding(19, black_view),
            texture_binding(3, reconstructed_raw_view),
            texture_binding(5, tex1_view),
            texture_binding(6, tex2_view),
        ],
    );

    let bg3 = create_bind_group(
        device,
        "bg3",
        &layouts.bgl3,
        &[
            buffer_binding(0, camera_uniforms_buffer),
            texture_binding(1, raw_view),
            texture_binding(2, color_view),
            texture_binding(19, black_view),
            texture_binding(3, reconstructed_raw_view),
            texture_binding(7, tex2_view),
            texture_binding(8, tex1_view),
        ],
    );

    // A stored RCD reference (`stores_rcd_reference`) goes to a 16-bit
    // graph's own texture or to highlight work A, which only binned sources
    // and AI scenes use, and those skip demosaicing. Its pass reads RCD's
    // planes in tex2 and tex1, which nothing reads after it.
    let bg_rcd_reference = create_bind_group(
        device,
        "bg RCD reference",
        &layouts.bgl_rcd_reference,
        &[
            buffer_binding(0, camera_uniforms_buffer),
            texture_binding(1, raw_view),
            texture_binding(2, color_view),
            texture_binding(19, black_view),
            texture_binding(3, reconstructed_raw_view),
            texture_binding(7, tex2_view),
            texture_binding(9, tex1_view),
            texture_binding(47, stored_reference_view),
        ],
    );

    // Scratch textures the reference demosaic no longer needs by the dual
    // passes: the prepared interpolation, then the smoothed one with its mask.
    // With a stored reference RCD's planes are free, so the interpolation
    // takes tex1 and leaves the reference where it is stored.
    let (dual_prepared_view, dual_low_view) = match cfa_kind {
        // Monochrome pipelines never dispatch the dual passes; they take
        // Bayer's bindings, as their layouts do.
        CfaKind::Bayer | CfaKind::Monochrome if stores_rcd_reference => {
            (tex1_view, highlight_work_b_view)
        }
        CfaKind::Bayer | CfaKind::Monochrome => (highlight_work_a_view, highlight_work_b_view),
        CfaKind::XTrans => (tex1_view, tex2_view),
    };
    // What the Bayer finish passes bind as the stored reference. Programs
    // that recompute it never read the binding, so they get tex2, which they
    // only read.
    let rcd_reference_view = if stores_rcd_reference {
        stored_reference_view
    } else {
        tex2_view
    };

    let mut dual_prepare_entries = vec![
        buffer_binding(0, camera_uniforms_buffer),
        texture_binding(1, raw_view),
        texture_binding(2, color_view),
        texture_binding(19, black_view),
        texture_binding(3, reconstructed_raw_view),
        texture_binding(20, dual_prepared_view),
    ];
    // The interpolation is written to tex1 with a stored reference, and that
    // program does not read RCD's planes, so tex2 stands in for tex1.
    let rcd_chroma_view = if stores_rcd_reference {
        tex2_view
    } else {
        tex1_view
    };
    match cfa_kind {
        CfaKind::Bayer | CfaKind::Monochrome => dual_prepare_entries.extend([
            texture_binding(7, tex2_view),
            texture_binding(9, rcd_chroma_view),
            texture_binding(46, rcd_reference_view),
        ]),
        CfaKind::XTrans => dual_prepare_entries.push(texture_binding(26, highlight_work_b_view)),
    }
    let bg_dual_prepare = create_bind_group(
        device,
        "bg dual demosaic prepare",
        &layouts.bgl_dual_prepare,
        &dual_prepare_entries,
    );

    let bg_dual_detail = create_bind_group(
        device,
        "bg dual demosaic detail",
        &layouts.bgl_dual_detail,
        &[
            buffer_binding(0, camera_uniforms_buffer),
            texture_binding(1, raw_view),
            texture_binding(2, color_view),
            texture_binding(19, black_view),
            texture_binding(21, dual_prepared_view),
            texture_binding(22, dual_low_view),
        ],
    );

    let bg4 = create_bind_group(
        device,
        "bg4",
        &layouts.bgl4,
        &[
            buffer_binding(0, camera_uniforms_buffer),
            texture_binding(1, raw_view),
            texture_binding(2, color_view),
            texture_binding(19, black_view),
            texture_binding(3, reconstructed_raw_view),
            texture_binding(7, tex2_view),
            texture_binding(9, tex1_view),
            texture_binding(23, dual_low_view),
            texture_binding(46, rcd_reference_view),
            texture_binding(10, scene_view),
        ],
    );

    // Markesteijn passes in `XTRANS_MARKESTEIJN_ENTRIES` order. The states
    // move through the free scratch textures: buffers 0-3 stay in tex1 and
    // tex2, buffers 4-7 end in scene and highlight work B, the accumulated
    // result goes to highlight work A and the smoothed one lands in highlight
    // work B. Passes that read one state bind it as lo and hi; the green and
    // smoothing passes read none and bind tex2 and tex1 throughout.
    let xtrans_views = xtrans_homogeneity_view
        .as_ref()
        .zip(xtrans_complete_view.as_ref());
    let bg_xtrans_markesteijn = xtrans_views.map(|(homogeneity_view, complete_view)| {
        let pass = |label: &str,
                    layout: &wgpu::BindGroupLayout,
                    states: [&wgpu::TextureView; 4],
                    outputs: &[wgpu::BindGroupEntry]| {
            let mut entries = vec![
                buffer_binding(0, camera_uniforms_buffer),
                texture_binding(1, raw_view),
                texture_binding(2, color_view),
                texture_binding(19, black_view),
                texture_binding(3, reconstructed_raw_view),
            ];
            entries.extend(
                [27, 28, 29, 30]
                    .into_iter()
                    .zip(states)
                    .map(|(binding, view)| texture_binding(binding, view)),
            );
            entries.extend_from_slice(outputs);
            create_bind_group(device, label, layout, &entries)
        };
        let state = &layouts.bgl_xtrans_state;
        [
            pass(
                "bg X-Trans greens 0-3",
                state,
                [tex2_view; 4],
                &[texture_binding(24, tex1_view)],
            ),
            pass(
                "bg X-Trans other colours 0-3",
                state,
                [tex1_view; 4],
                &[texture_binding(24, tex2_view)],
            ),
            pass(
                "bg X-Trans greens 4-7, pass 2",
                state,
                [tex1_view, tex2_view, tex1_view, tex2_view],
                &[texture_binding(24, highlight_work_a_view)],
            ),
            pass(
                "bg X-Trans other colours 4-7, pass 2",
                state,
                [highlight_work_a_view; 4],
                &[texture_binding(24, highlight_work_b_view)],
            ),
            pass(
                "bg X-Trans greens 4-7, pass 3",
                state,
                [
                    highlight_work_a_view,
                    highlight_work_b_view,
                    highlight_work_a_view,
                    highlight_work_b_view,
                ],
                &[texture_binding(24, scene_view)],
            ),
            pass(
                "bg X-Trans other colours 4-7, pass 3",
                state,
                [scene_view; 4],
                &[texture_binding(24, highlight_work_b_view)],
            ),
            // Buffers 0-3 complete into highlight work A and the completed
            // state's own texture, which frees tex1 and tex2 for buffers 4-7.
            pass(
                "bg X-Trans completed buffers 0-3",
                &layouts.bgl_xtrans_complete,
                [tex1_view, tex2_view, tex1_view, tex2_view],
                &[
                    texture_binding(24, highlight_work_a_view),
                    texture_binding(32, complete_view),
                ],
            ),
            pass(
                "bg X-Trans completed buffers 4-7",
                &layouts.bgl_xtrans_complete,
                [
                    scene_view,
                    highlight_work_b_view,
                    scene_view,
                    highlight_work_b_view,
                ],
                &[
                    texture_binding(24, tex1_view),
                    texture_binding(32, tex2_view),
                ],
            ),
            pass(
                "bg X-Trans homogeneity",
                &layouts.bgl_xtrans_homogeneity,
                [highlight_work_a_view, complete_view, tex1_view, tex2_view],
                &[texture_binding(25, homogeneity_view)],
            ),
            // The result goes to the scene, which buffers 4-7 no longer use.
            pass(
                "bg X-Trans accumulate",
                &layouts.bgl_xtrans_accumulate,
                [highlight_work_a_view, complete_view, tex1_view, tex2_view],
                &[
                    texture_binding(31, homogeneity_view),
                    texture_binding(24, scene_view),
                ],
            ),
            pass(
                "bg X-Trans smoothing",
                &layouts.bgl_xtrans_smoothing,
                [tex1_view; 4],
                &[
                    texture_binding(26, scene_view),
                    texture_binding(24, highlight_work_b_view),
                ],
            ),
        ]
    });

    let bg_xtrans_finish = create_bind_group(
        device,
        "bg X-Trans finish",
        &layouts.bgl_xtrans_finish,
        &[
            buffer_binding(0, camera_uniforms_buffer),
            texture_binding(1, raw_view),
            texture_binding(2, color_view),
            texture_binding(19, black_view),
            texture_binding(3, reconstructed_raw_view),
            texture_binding(26, highlight_work_b_view),
            texture_binding(23, dual_low_view),
            texture_binding(10, scene_view),
        ],
    );

    // The raster finish reads one texture into another like a colour-denoise
    // scale, so the two share a layout.
    let make_color_denoise_bind_group =
        |label: &str, read_view: &wgpu::TextureView, write_view: &wgpu::TextureView| {
            create_bind_group(
                device,
                label,
                &layouts.bgl_color_denoise,
                &[
                    buffer_binding(0, camera_uniforms_buffer),
                    texture_binding(10, write_view),
                    texture_binding(11, read_view),
                ],
            )
        };
    let bg_raster_finish =
        make_color_denoise_bind_group("bg raster finish", rgb_source_view, scene_view);
    let bg_highlight_finish =
        make_color_denoise_bind_group("bg highlight finish", highlight_work_a_view, scene_view);
    let bg_color_denoise = [
        make_color_denoise_bind_group("bg color denoise scale 1", scene_view, tex1_view),
        make_color_denoise_bind_group("bg color denoise scale 2", tex1_view, tex2_view),
        make_color_denoise_bind_group("bg color denoise scale 4", tex2_view, tex1_view),
        make_color_denoise_bind_group("bg color denoise scale 8", tex1_view, tex2_view),
        make_color_denoise_bind_group("bg color denoise scale 16", tex2_view, tex1_view),
        make_color_denoise_bind_group("bg color denoise scale 32", tex1_view, scene_view),
    ];
    // Chromatic aberration also reads one texture into another: the scene
    // into tex1, and back.
    let bg_chromatic_aberration_prepare =
        make_color_denoise_bind_group("bg chromatic aberration prepare", scene_view, tex1_view);
    let bg_chromatic_aberration_fringes =
        make_color_denoise_bind_group("bg chromatic aberration fringes", tex1_view, scene_view);

    // Capture deconvolution keeps its state in tex1 and tex2, which no
    // later pass of the RAW stage reads (capture_deconvolution.wgsl).
    let bg_capture_deconvolution = [
        create_bind_group(
            device,
            "bg capture deconvolution prepare",
            &layouts.bgl_capture_prepare,
            &[
                buffer_binding(0, camera_uniforms_buffer),
                texture_binding(1, raw_view),
                texture_binding(2, color_view),
                texture_binding(19, black_view),
                texture_binding(10, tex1_view),
                texture_binding(11, scene_view),
                texture_binding(15, binned_clipping_view),
                texture_binding(16, rgb_source_view),
            ],
        ),
        make_color_denoise_bind_group("bg capture mask horizontal", tex1_view, tex2_view),
        make_color_denoise_bind_group("bg capture mask vertical", tex2_view, tex1_view),
        make_color_denoise_bind_group(
            "bg capture divide horizontal",
            tex1_view,
            display_linear_view,
        ),
        create_bind_group(
            device,
            "bg capture divide vertical",
            &layouts.bgl_capture_apply,
            &[
                buffer_binding(0, camera_uniforms_buffer),
                texture_binding(10, tex2_view),
                texture_binding(11, tex1_view),
                texture_binding(12, display_linear_view),
            ],
        ),
        make_color_denoise_bind_group(
            "bg capture multiply horizontal",
            tex2_view,
            display_linear_view,
        ),
        create_bind_group(
            device,
            "bg capture multiply vertical",
            &layouts.bgl_capture_apply,
            &[
                buffer_binding(0, camera_uniforms_buffer),
                texture_binding(10, tex1_view),
                texture_binding(11, tex2_view),
                texture_binding(12, display_linear_view),
            ],
        ),
        create_bind_group(
            device,
            "bg capture deconvolution apply",
            &layouts.bgl_capture_apply,
            &[
                buffer_binding(0, camera_uniforms_buffer),
                texture_binding(10, tex2_view),
                texture_binding(11, tex1_view),
                texture_binding(12, scene_view),
            ],
        ),
        make_color_denoise_bind_group("bg capture store", tex2_view, scene_view),
    ];

    let bg_tone_prepare = create_bind_group(
        device,
        "bg tone prepare",
        &layouts.bgl_tone_prepare,
        &[
            buffer_binding(0, camera_uniforms_buffer),
            texture_binding(11, scene_view),
            buffer_binding(15, tone_histogram_buffer),
            buffer_binding(20, profile_buffer),
            texture_binding(18, tone_guide_a_view),
        ],
    );

    let make_tone_blur_bind_group =
        |label: &str, read_view: &wgpu::TextureView, write_view: &wgpu::TextureView| {
            create_bind_group(
                device,
                label,
                &layouts.bgl_tone_blur,
                &[
                    buffer_binding(0, camera_uniforms_buffer),
                    texture_binding(17, read_view),
                    texture_binding(18, write_view),
                ],
            )
        };
    let bg_tone_horizontal = make_tone_blur_bind_group(
        "bg tone guide horizontal",
        tone_guide_a_view,
        tone_guide_b_view,
    );
    let bg_tone_vertical = make_tone_blur_bind_group(
        "bg tone guide vertical",
        tone_guide_b_view,
        tone_guide_a_view,
    );

    let bg_tone_reduce = create_bind_group(
        device,
        "bg tone histogram reduction",
        &layouts.bgl_tone_reduce,
        &[
            buffer_binding(15, tone_histogram_buffer),
            buffer_binding(16, tone_stats_buffer),
        ],
    );

    let make_adjust_tone_bind_group =
        |label: &str, input: &wgpu::TextureView, output: &wgpu::TextureView| {
            create_bind_group(
                device,
                label,
                &layouts.bgl_adjust_tone,
                &[
                    buffer_binding(0, camera_uniforms_buffer),
                    texture_binding(22, input),
                    texture_binding(23, output),
                    buffer_binding(16, tone_stats_buffer),
                    texture_binding(17, tone_guide_a_view),
                    buffer_binding(20, profile_buffer),
                    texture_binding(27, mask_view),
                    sampler_binding(28, mask_sampler),
                    buffer_binding(33, mask_data_buffer),
                ],
            )
        };
    let bg_adjust_tone = make_adjust_tone_bind_group("bg scene tone edits", tex1_view, tex2_view);
    let bg_adjust_local_tone =
        make_adjust_tone_bind_group("bg local scene tone edits", tex2_view, tex1_view);

    // Level 0 reads the scene; the levels a render runs are even in number, so
    // the last lands in the output scratch.
    let bg_mask_denoise = std::array::from_fn(|level| {
        let (write_view, read_view) =
            ping_pong(level, highlight_work_b_view, output_scratch(surfaces));
        create_bind_group(
            device,
            &format!("bg mask denoise level {level}"),
            &layouts.bgl_mask_denoise,
            &[
                buffer_binding(0, camera_uniforms_buffer),
                texture_binding(10, write_view),
                texture_binding(11, if level == 0 { scene_view } else { read_view }),
                texture_binding(27, mask_view),
                sampler_binding(28, mask_sampler),
                buffer_binding(33, mask_data_buffer),
            ],
        )
    });

    // Level 0 reads the adjustment base and writes the output scratch.
    // Every level count, Surface's included, is odd, so the last level also lands there.
    let detail_pyramid_view = output_scratch(surfaces);
    let bg_detail_pyramid = std::array::from_fn(|level| {
        let (read_view, write_view) = ping_pong(level, highlight_work_b_view, detail_pyramid_view);
        create_bind_group(
            device,
            &format!("bg detail pyramid level {level}"),
            &layouts.bgl_detail_pyramid,
            &[
                buffer_binding(0, camera_uniforms_buffer),
                texture_binding(22, tex1_view),
                texture_binding(50, read_view),
                texture_binding(51, write_view),
            ],
        )
    });

    let make_adjust_effects_bind_group =
        |label: &str, input: &wgpu::TextureView, output: &wgpu::TextureView| {
            create_bind_group(
                device,
                label,
                &layouts.bgl_adjust_effects,
                &[
                    buffer_binding(0, camera_uniforms_buffer),
                    texture_binding(22, input),
                    texture_binding(23, output),
                    texture_binding(50, detail_pyramid_view),
                    texture_binding(27, mask_view),
                    sampler_binding(28, mask_sampler),
                    buffer_binding(33, mask_data_buffer),
                ],
            )
        };
    let bg_adjust_effects =
        make_adjust_effects_bind_group("bg scene presence and color", tex1_view, tex2_view);
    let bg_adjust_effects_copy =
        make_adjust_effects_bind_group("bg scene effects copy", tex2_view, tex1_view);

    let make_mask_blur_bind_group =
        |label: &str, read_view: &wgpu::TextureView, write_view: &wgpu::TextureView| {
            create_bind_group(
                device,
                label,
                &layouts.bgl_mask_blur,
                &[
                    buffer_binding(0, camera_uniforms_buffer),
                    texture_binding(24, read_view),
                    texture_binding(25, write_view),
                    texture_binding(27, mask_view),
                    sampler_binding(28, mask_sampler),
                    buffer_binding(33, mask_data_buffer),
                ],
            )
        };
    // Step 0 reads the effects output in tex1 and writes tex2 with the
    // scene's inputs (`InputBoundPass::EffectsFromTex1`); later steps
    // alternate between tex2 and display_linear.
    let bg_mask_blur = std::array::from_fn(|index| {
        let step = index + 1;
        let (read_view, write_view) = ping_pong(index, tex2_view, display_linear_view);
        make_mask_blur_bind_group(
            &format!("bg mask Blur diffusion {step}"),
            read_view,
            write_view,
        )
    });

    let make_glow_prepare_bind_group =
        |label: &str, source: &wgpu::TextureView, extracted: &wgpu::TextureView| {
            create_bind_group(
                device,
                label,
                &layouts.bgl_glow_prepare,
                &[
                    buffer_binding(0, camera_uniforms_buffer),
                    texture_binding(24, source),
                    texture_binding(31, extracted),
                    texture_binding(27, mask_view),
                    sampler_binding(28, mask_sampler),
                    buffer_binding(33, mask_data_buffer),
                ],
            )
        };
    let bg_glow_prepare =
        make_glow_prepare_bind_group("bg Glow source extraction", tex1_view, tex2_view);

    let make_glow_blur_bind_group =
        |label: &str, read_view: &wgpu::TextureView, write_view: &wgpu::TextureView| {
            create_bind_group(
                device,
                label,
                &layouts.bgl_glow_blur,
                &[
                    buffer_binding(0, camera_uniforms_buffer),
                    texture_binding(30, read_view),
                    texture_binding(31, write_view),
                ],
            )
        };
    let bg_glow_blur = std::array::from_fn(|step| {
        let (read_view, write_view) = ping_pong(step, tex2_view, display_linear_view);
        make_glow_blur_bind_group(&format!("bg Glow diffusion {step}"), read_view, write_view)
    });

    let bg_glow_prepare_after_blur = make_glow_prepare_bind_group(
        "bg Glow source extraction after mask Blur",
        tex2_view,
        tex1_view,
    );
    let bg_glow_blur_after_blur = std::array::from_fn(|step| {
        let (read_view, write_view) = ping_pong(step, tex1_view, display_linear_view);
        make_glow_blur_bind_group(
            &format!("bg Glow diffusion after mask Blur {step}"),
            read_view,
            write_view,
        )
    });

    // The scene effects pass has already consumed the detail pyramid.
    let pixelate_blocks_view = output_scratch(surfaces);
    let make_pixelate_blocks_bind_group = |label: &str, source: &wgpu::TextureView| {
        create_bind_group(
            device,
            label,
            &layouts.bgl_pixelate_blocks,
            &[
                buffer_binding(0, camera_uniforms_buffer),
                texture_binding(24, source),
                texture_binding(37, pixelate_blocks_view),
                buffer_binding(33, mask_data_buffer),
            ],
        )
    };
    let bg_pixelate_blocks =
        make_pixelate_blocks_bind_group("bg Pixelate block averages", tex1_view);
    let bg_pixelate_blocks_after_blur =
        make_pixelate_blocks_bind_group("bg Pixelate block averages after mask Blur", tex2_view);

    BindGroups {
        scene_tone_bind_group,
        effects_bind_group,
        bg_highlights,
        bg_binned_highlights,
        bg_monochrome,
        bg1,
        bg2,
        bg3,
        bg_rcd_reference,
        bg_dual_prepare,
        bg_dual_detail,
        bg4,
        bg_xtrans_markesteijn,
        bg_xtrans_finish,
        bg_raster_finish,
        bg_highlight_finish,
        bg_color_denoise,
        bg_chromatic_aberration_prepare,
        bg_chromatic_aberration_fringes,
        bg_capture_deconvolution,
        bg_tone_prepare,
        bg_tone_horizontal,
        bg_tone_vertical,
        bg_tone_reduce,
        bg_mask_denoise,
        bg_adjust_tone,
        bg_adjust_local_tone,
        bg_detail_pyramid,
        bg_adjust_effects,
        bg_adjust_effects_copy,
        bg_mask_blur,
        bg_glow_prepare,
        bg_glow_blur,
        bg_glow_prepare_after_blur,
        bg_glow_blur_after_blur,
        bg_pixelate_blocks,
        bg_pixelate_blocks_after_blur,
    }
}

/// Returns the `(read, write)` views of diffusion `step` for a blur that
/// alternates between two textures, starting by reading `first`.
fn ping_pong<'a>(
    step: usize,
    first: &'a wgpu::TextureView,
    second: &'a wgpu::TextureView,
) -> (&'a wgpu::TextureView, &'a wgpu::TextureView) {
    if step.is_multiple_of(2) {
        (first, second)
    } else {
        (second, first)
    }
}

/// What the passes bound to effect inputs (`effect_inputs`) bind besides
/// those inputs.
pub(in crate::pipeline::gpu) fn input_binding_sources(
    layouts: &BindGroupLayouts,
    buffers: &PipelineBuffers,
    surfaces: &PipelineSurfaces,
) -> InputBindingSources {
    InputBindingSources {
        scene_preparation_layout: layouts.bgl_adjust_prepare.clone(),
        creative_layout: layouts.bgl_adjust_creative.clone(),
        view_layout: layouts.bgl_adjust_render.clone(),
        image_light_layouts: [
            layouts.bgl_image_light_accumulate.clone(),
            layouts.bgl_image_light_resolve.clone(),
            layouts.bgl_image_light_blur_horizontal.clone(),
            layouts.bgl_image_light_blur_vertical.clone(),
        ],
        haze_layouts: layouts.bgl_haze.clone(),
        contour_layout: layouts.bgl_contour_accumulate.clone(),
        broad_light_layouts: layouts.bgl_broad_light.clone(),
        surface_layout: layouts.bgl_surface.clone(),
        scene_emission_layouts: layouts.bgl_scene_emission.clone(),
        scene_bake_accumulation_layout: layouts.bgl_scene_bake_accumulation.clone(),
        styled_glow_layouts: layouts.bgl_styled_glow.clone(),
        defocus_layouts: layouts.bgl_defocus.clone(),
        camera_uniforms: buffers.camera_uniforms_buffer.clone(),
        mask_data: buffers.mask_data_buffer.clone(),
        tone_stats: buffers.tone_stats_buffer.clone(),
        profile: buffers.profile_buffer.clone(),
        raw: surfaces.raw_view.clone(),
        color: surfaces.color_view.clone(),
        black: surfaces.black_view.clone(),
        tone_guide: surfaces.tone_guide_a_view.clone(),
        scene: surfaces.scene_view.clone(),
        denoised_scene: output_scratch(surfaces).clone(),
        tex1: surfaces.tex1_view.clone(),
        tex2: surfaces.tex2_view.clone(),
        display_linear: surfaces.display_linear_view.clone(),
        out: surfaces.out_view.clone(),
        mask: surfaces.mask_view.clone(),
        mask_sampler: surfaces.mask_sampler.clone(),
        full_image_mask: surfaces.full_image_mask_view.clone(),
        pixelate_blocks: output_scratch(surfaces).clone(),
        detail_pyramid: output_scratch(surfaces).clone(),
    }
}
