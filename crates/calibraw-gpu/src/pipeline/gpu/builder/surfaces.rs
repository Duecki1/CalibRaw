//! Texture and buffer allocation for a pipeline: derived geometry, surfaces and buffers.

use super::*;

pub(in crate::pipeline::gpu) struct DerivedGeometry {
    pub(in crate::pipeline::gpu) size: wgpu::Extent3d,
    pub(in crate::pipeline::gpu) tone_size: wgpu::Extent3d,
    pub(in crate::pipeline::gpu) work_format: wgpu::TextureFormat,
    pub(in crate::pipeline::gpu) demosaic_format: wgpu::TextureFormat,
    pub(in crate::pipeline::gpu) highlight_work_format: wgpu::TextureFormat,
    pub(in crate::pipeline::gpu) tone_format: wgpu::TextureFormat,
    pub(in crate::pipeline::gpu) image_workgroups: [u32; 3],
    pub(in crate::pipeline::gpu) tone_workgroups: [u32; 3],
    pub(in crate::pipeline::gpu) mask_atlas_edge: u32,
    pub(in crate::pipeline::gpu) mask_layer_capacity: usize,
}

pub(in crate::pipeline::gpu) fn compute_derived_geometry(
    raw: &LoadedRaw,
    params: &GpuParams,
    quality: ProcessingQuality,
    config: RawGpuPipelineConfig,
) -> DerivedGeometry {
    let size = texture_size(raw.width, raw.height);
    let work_format = processing_work_format(quality);
    let demosaic_format = work_format;
    let highlight_work_format = work_format;
    let tone_scale = tone_analysis_scale();
    let tone_size = texture_size(
        tone_guide_axis_cell_count(params.camera.tile_origin_x, raw.width, tone_scale),
        tone_guide_axis_cell_count(params.camera.tile_origin_y, raw.height, tone_scale),
    );
    let tone_format = tone_guide_format();
    let image_workgroups = dispatch_for_extent(raw.width, raw.height);
    let tone_workgroups = dispatch_for_extent(tone_size.width, tone_size.height);

    let mask_atlas_edge = config
        .mask_atlas_edge_override
        .unwrap_or_else(|| interactive_mask_atlas_edge(raw.width, raw.height))
        .clamp(64, export_mask_atlas_edge_limit());
    let mask_layer_capacity = if let Some(layers) = config.mask_layer_capacity_override {
        layers.clamp(1, MAX_LOCAL_MASKS)
    } else if config.mask_atlas_edge_override.is_some() {
        (params.scene_tone.mask_counts[0] as usize).clamp(1, MAX_LOCAL_MASKS)
    } else {
        MAX_LOCAL_MASKS
    };

    DerivedGeometry {
        size,
        tone_size,
        work_format,
        demosaic_format,
        highlight_work_format,
        tone_format,
        image_workgroups,
        tone_workgroups,
        mask_atlas_edge,
        mask_layer_capacity,
    }
}

pub(in crate::pipeline::gpu) struct PipelineSurfaces {
    pub(in crate::pipeline::gpu) raw_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) color_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) black_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) lens_shading_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) highlight_model_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) reconstructed_raw_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) highlight_work_a: wgpu::Texture,
    pub(in crate::pipeline::gpu) highlight_work_b: wgpu::Texture,
    /// The stored RCD reference of a 16-bit graph (`rcd_reference_extent`);
    /// `None` where highlight work A holds it.
    pub(in crate::pipeline::gpu) rcd_reference: Option<wgpu::Texture>,
    pub(in crate::pipeline::gpu) rgb_source_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) binned_ai_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) binned_clipping_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) scene_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) display_linear_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) out_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) tex1: wgpu::Texture,
    pub(in crate::pipeline::gpu) tex2: wgpu::Texture,
    pub(in crate::pipeline::gpu) tone_guide_a: wgpu::Texture,
    pub(in crate::pipeline::gpu) tone_guide_b: wgpu::Texture,
    pub(in crate::pipeline::gpu) mask_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) full_image_mask_texture: wgpu::Texture,
    pub(in crate::pipeline::gpu) out_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) display_linear_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) reconstructed_raw_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) highlight_work_a_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) highlight_work_b_view: wgpu::TextureView,
    /// Where the RCD reference pass writes and the Bayer finish passes read
    /// a stored reference: `rcd_reference`, or highlight work A.
    pub(in crate::pipeline::gpu) rcd_reference_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) rgb_source_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) binned_ai_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) binned_clipping_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) scene_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) tex1_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) tex2_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) tone_guide_a_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) tone_guide_b_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) raw_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) color_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) black_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) lens_shading_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) highlight_model_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) mask_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) full_image_mask_view: wgpu::TextureView,
    pub(in crate::pipeline::gpu) mask_sampler: wgpu::Sampler,
    /// Markesteijn's homogeneity map, allocated for X-Trans only.
    pub(in crate::pipeline::gpu) xtrans_homogeneity: Option<wgpu::Texture>,
    pub(in crate::pipeline::gpu) xtrans_homogeneity_view: Option<wgpu::TextureView>,
    /// The other texture of Markesteijn's completed buffers 0-3, allocated
    /// for X-Trans only.
    pub(in crate::pipeline::gpu) xtrans_complete: Option<wgpu::Texture>,
    pub(in crate::pipeline::gpu) xtrans_complete_view: Option<wgpu::TextureView>,
}

pub(in crate::pipeline::gpu) fn create_pipeline_surfaces(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    raw: &LoadedRaw,
    ai_cfa: Option<&[u16]>,
    ai_binned: Option<&[f32]>,
    geometry: &DerivedGeometry,
) -> Result<(PipelineSurfaces, bool)> {
    let DerivedGeometry {
        size,
        tone_size,
        work_format,
        demosaic_format,
        highlight_work_format,
        tone_format,
        mask_atlas_edge,
        mask_layer_capacity,
        ..
    } = *geometry;

    let raw_texture = create_raw_texture(device, queue, raw, ai_cfa)?;
    let color_texture = create_color_texture(device, queue, raw);
    let black_texture = create_black_texture(device, queue, raw);
    let lens_shading_texture = create_lens_shading_texture(device, queue, raw);
    let highlight_model_texture = create_highlight_model_texture(device, raw);

    // Only a colour mosaic is reconstructed photosite by photosite; a
    // monochrome one goes to highlight work A directly.
    let reconstructed_raw_texture = create_processing_texture(
        device,
        if raw.pixel_layout() == PixelLayout::Mosaic && raw.cfa_kind != CfaKind::Monochrome {
            size
        } else {
            texture_size(1, 1)
        },
        wgpu::TextureFormat::R32Float,
        wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        "calibraw reconstructed raw CFA",
    );

    // Also holds an AI-denoised scene, which skips highlight reconstruction
    // and demosaicing, for every RAW stage to start from.
    let highlight_work_a = create_processing_texture(
        device,
        size,
        highlight_work_format,
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        "calibraw highlight work A",
    );
    let highlight_work_b = create_float_work_texture(
        device,
        size,
        highlight_work_format,
        "calibraw highlight work B",
    );

    let rcd_reference = rcd_reference_extent(
        work_format,
        raw.cfa_kind,
        raw.pixel_layout(),
        size.width,
        size.height,
    )
    .map(|[width, height]| {
        create_float_work_texture(
            device,
            texture_size(width, height),
            RCD_REFERENCE_FORMAT,
            "calibraw RCD reference",
        )
    });

    let rgb_source_texture = create_rgb_source_texture(device, queue, raw, demosaic_format)?;
    let binned_ai_texture =
        create_binned_ai_texture(device, queue, raw, ai_binned, demosaic_format)?;
    let binned_clipping_texture = create_binned_clipping_texture(device, queue, raw)?;
    let scene_texture = create_demosaic_texture(
        device,
        size,
        demosaic_format,
        "calibraw scene-linear camera RGB",
    );
    let has_ai_scene =
        upload_ai_scene_texture(queue, &highlight_work_a, highlight_work_format, raw)?;

    let display_linear_texture = create_demosaic_texture(
        device,
        size,
        work_format,
        "calibraw display-linear Rec.2020",
    );

    let out_texture = create_processing_texture(
        device,
        size,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        "calibraw output texture",
    );

    let tex1 = create_demosaic_texture(device, size, demosaic_format, "calibraw tex1");
    let tex2 = create_demosaic_texture(device, size, demosaic_format, "calibraw tex2");
    let tone_guide_a = create_tone_guide_texture(
        device,
        tone_size,
        tone_format,
        "calibraw adaptive tone guide A",
    );
    let tone_guide_b = create_tone_guide_texture(
        device,
        tone_size,
        tone_format,
        "calibraw adaptive tone guide B",
    );
    let mask_texture = create_processing_texture_array(
        device,
        mask_atlas_edge,
        mask_atlas_edge,
        mask_layer_capacity as u32,
        wgpu::TextureFormat::R16Float,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        "calibraw normalized local-mask atlas",
    );
    let full_image_mask_texture = create_processing_texture_array(
        device,
        FULL_IMAGE_MASK_ATLAS_EDGE,
        FULL_IMAGE_MASK_ATLAS_EDGE,
        mask_layer_capacity as u32,
        wgpu::TextureFormat::R16Float,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        "calibraw full-image mask atlas",
    );

    let xtrans_homogeneity = matches!(raw.cfa_kind, CfaKind::XTrans).then(|| {
        create_processing_texture(
            device,
            size,
            XTRANS_HOMOGENEITY_FORMAT,
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            "calibraw X-Trans Markesteijn homogeneity",
        )
    });
    let xtrans_homogeneity_view = xtrans_homogeneity.as_ref().map(default_texture_view);
    let xtrans_complete = matches!(raw.cfa_kind, CfaKind::XTrans).then(|| {
        create_float_work_texture(
            device,
            size,
            highlight_work_format,
            "calibraw X-Trans Markesteijn completed state",
        )
    });
    let xtrans_complete_view = xtrans_complete.as_ref().map(default_texture_view);

    let out_view = default_texture_view(&out_texture);
    let display_linear_view = default_texture_view(&display_linear_texture);
    let reconstructed_raw_view = default_texture_view(&reconstructed_raw_texture);
    let highlight_work_a_view = default_texture_view(&highlight_work_a);
    let highlight_work_b_view = default_texture_view(&highlight_work_b);
    let rcd_reference_view =
        default_texture_view(rcd_reference.as_ref().unwrap_or(&highlight_work_a));
    let rgb_source_view = default_texture_view(&rgb_source_texture);
    let binned_ai_view = default_texture_view(&binned_ai_texture);
    let binned_clipping_view = default_texture_view(&binned_clipping_texture);
    let scene_view = default_texture_view(&scene_texture);
    let tex1_view = default_texture_view(&tex1);
    let tex2_view = default_texture_view(&tex2);
    let tone_guide_a_view = default_texture_view(&tone_guide_a);
    let tone_guide_b_view = default_texture_view(&tone_guide_b);
    let raw_view = default_texture_view(&raw_texture);
    let color_view = default_texture_view(&color_texture);
    let black_view = default_texture_view(&black_texture);
    let lens_shading_view = default_texture_view(&lens_shading_texture);
    let highlight_model_view = default_texture_view(&highlight_model_texture);
    let mask_view = mask_texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("calibraw local-mask array view"),
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let full_image_mask_view = full_image_mask_texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("calibraw full-image mask array view"),
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let mask_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("calibraw local-mask linear sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        // Single-level mask atlases are unaffected; the scene-depth surface
        // blends its mip levels for broad light sizes.
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });

    Ok((
        PipelineSurfaces {
            raw_texture,
            color_texture,
            black_texture,
            lens_shading_texture,
            highlight_model_texture,
            reconstructed_raw_texture,
            highlight_work_a,
            highlight_work_b,
            rcd_reference,
            rgb_source_texture,
            binned_ai_texture,
            binned_clipping_texture,
            scene_texture,
            display_linear_texture,
            out_texture,
            tex1,
            tex2,
            tone_guide_a,
            tone_guide_b,
            mask_texture,
            full_image_mask_texture,
            out_view,
            display_linear_view,
            reconstructed_raw_view,
            highlight_work_a_view,
            highlight_work_b_view,
            rcd_reference_view,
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
            full_image_mask_view,
            mask_sampler,
            xtrans_homogeneity,
            xtrans_homogeneity_view,
            xtrans_complete,
            xtrans_complete_view,
        },
        has_ai_scene,
    ))
}

pub(in crate::pipeline::gpu) struct PipelineBuffers {
    pub(in crate::pipeline::gpu) profile_buffer: wgpu::Buffer,
    pub(in crate::pipeline::gpu) camera_uniforms_buffer: wgpu::Buffer,
    pub(in crate::pipeline::gpu) scene_tone_uniforms_buffer: wgpu::Buffer,
    pub(in crate::pipeline::gpu) effects_uniforms_buffer: wgpu::Buffer,
    pub(in crate::pipeline::gpu) mask_data_buffer: wgpu::Buffer,
    pub(in crate::pipeline::gpu) tone_histogram_buffer: wgpu::Buffer,
    pub(in crate::pipeline::gpu) tone_stats_buffer: wgpu::Buffer,
}

pub(in crate::pipeline::gpu) fn create_pipeline_buffers(
    device: &wgpu::Device,
    params: &GpuParams,
    camera: &CameraUniforms,
    profile_words: &[[f32; 4]],
) -> PipelineBuffers {
    let profile_buffer = create_initialized_buffer(
        device,
        "calibraw DCP and sRGB output LUTs",
        bytemuck::cast_slice(profile_words),
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    );

    let camera_uniforms_buffer = create_initialized_buffer(
        device,
        "calibraw camera uniforms",
        bytemuck::bytes_of(camera),
        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    );
    let scene_tone_uniforms_buffer = create_initialized_buffer(
        device,
        "calibraw scene-tone uniforms",
        params.scene_tone_bytes(),
        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    );
    let effects_uniforms_buffer = create_initialized_buffer(
        device,
        "calibraw effects uniforms",
        params.effects_bytes(),
        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    );
    let mask_data_buffer = create_initialized_buffer(
        device,
        "calibraw local-mask data",
        params.mask_data_bytes(),
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    );

    let tone_histogram_buffer = create_gpu_buffer(
        device,
        "calibraw tone histogram",
        u64::from(TONE_HISTOGRAM_BIN_COUNT) * std::mem::size_of::<u32>() as u64,
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    );
    let tone_stats_buffer = create_gpu_buffer(
        device,
        "calibraw tone statistics",
        TONE_STATS_SIZE_BYTES,
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
    );

    PipelineBuffers {
        profile_buffer,
        camera_uniforms_buffer,
        scene_tone_uniforms_buffer,
        effects_uniforms_buffer,
        mask_data_buffer,
        tone_histogram_buffer,
        tone_stats_buffer,
    }
}
