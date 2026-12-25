//! A compiled pass of the scene bake (`bake.rs`) or the light bake
//! (`lights.rs`): its program, what it binds and how it is dispatched.
//!
//! Each pass binds its own resources in group 0 and, like the passes of the
//! processing pipeline, the dispatch band in group 1 (`dispatch_band` in
//! common.wgsl), so [`WorkEncoder`] may cut it into bands.

use super::super::work::{dispatch_band_entry, DispatchBands, PassDispatch, PassWork, WorkEncoder};
use super::super::{
    create_bind_group, create_bind_group_layout, create_compute_pipeline, WORKGROUP_EDGE,
};
use anyhow::Result;
use std::sync::Arc;

/// `dispatch_band`'s binding in group 1 (common.wgsl).
const BAND_BINDING: u32 = 1;

/// The dispatch bands every scene pass of a device shares. The processing
/// pipelines have tables of their own, which live only as long as they do.
pub(super) struct SceneBands {
    bands: DispatchBands,
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
}

impl SceneBands {
    pub(super) fn new(device: &wgpu::Device) -> Result<Self> {
        const LABEL: &str = "scene bake dispatch bands";
        // Every pass covers its whole grid, so no band starts beside its left
        // edge.
        let bands = DispatchBands::new(device, 0)?;
        let layout = create_bind_group_layout(device, LABEL, &[dispatch_band_entry(BAND_BINDING)]);
        let bind_group = create_bind_group(device, LABEL, &layout, &[bands.binding(BAND_BINDING)]);
        Ok(Self {
            bands,
            layout,
            bind_group,
        })
    }
}

/// A compiled pass.
pub(super) struct SceneProgram {
    /// Its entry point.
    label: &'static str,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    work: PassWork,
    bands: Arc<SceneBands>,
}

impl SceneProgram {
    /// Compiles entry point `entry` of `module`, which binds `entries` in
    /// group 0.
    pub(super) fn compile(
        device: &wgpu::Device,
        bands: &Arc<SceneBands>,
        module: &wgpu::ShaderModule,
        entry: &'static str,
        entries: &[wgpu::BindGroupLayoutEntry],
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layout = create_bind_group_layout(device, entry, entries);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(entry),
            bind_group_layouts: &[Some(&layout), Some(&bands.layout)],
            immediate_size: 0,
        });
        Self {
            label: entry,
            pipeline: create_compute_pipeline(
                device,
                entry,
                &pipeline_layout,
                module,
                entry,
                cache,
            ),
            layout,
            work: PassWork::for_entry(device, entry),
            bands: Arc::clone(bands),
        }
    }

    /// For a pass that is cheap for some texels and costly for others
    /// ([`PassWork::uneven`]).
    pub(super) fn uneven(self) -> Self {
        Self {
            work: self.work.uneven(),
            ..self
        }
    }

    /// Encodes the pass over `texels` with `entries` bound in group 0.
    pub(super) fn dispatch(
        &self,
        device: &wgpu::Device,
        encoder: &mut WorkEncoder<'_>,
        entries: &[wgpu::BindGroupEntry<'_>],
        texels: [u32; 2],
    ) {
        let bind_group = create_bind_group(device, self.label, &self.layout, entries);
        let [columns, rows] = texels.map(|edge| edge.div_ceil(WORKGROUP_EDGE));
        encoder.dispatch(PassDispatch {
            label: self.label,
            pipeline: &self.pipeline,
            bind_groups: &[&bind_group, &self.bands.bind_group],
            workgroups: [columns, rows, 1],
            bands: &self.bands.bands,
            region: None,
            work: self.work,
            variant: 0,
        });
    }
}
