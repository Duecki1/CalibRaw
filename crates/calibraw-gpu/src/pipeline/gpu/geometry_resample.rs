//! Export geometry on the GPU (`shaders/geometry_resample.wgsl`): resamples the developed,
//! display-linear photo through the edit's crop, quarter turns, flips, rotation, perspective
//! and lens correction into the output raster.
//!
//! It runs in two steps, so an export develops only the part of the photo its output reads.
//! [`GeometryFootprint::find`] runs a first pass that finds the source rectangle each
//! [`CELL_EDGE`]-pixel square of the output reads; their union is
//! [`GeometryFootprint::source_region`]. [`resample_geometry`] then resamples that region,
//! developed, in bands one cell high: a band's cells are grouped into tiles whose source
//! rectangle fits [`CHUNK_BYTES`], and a tile whose rectangle alone is larger (a strong
//! reduction) is uploaded in runs of rows. Taps are added in source-row order however a
//! rectangle is split, so the split never changes a pixel. Each dispatch is bounded and
//! awaited; two readbacks keep a pending mapping separate from the next band's output.
//!
//! The source stays in CPU memory and the GPU holds a bounded part of it. Neither step holds
//! the other's buffers: the footprints are read back before the photo is developed.

use super::*;
use crate::pipeline::geometry::{GeometryInverseMap, Homography};
use crate::pipeline::NativeRect;
use rayon::prelude::*;

/// Output pixels per footprint-cell edge, and rows per band. A multiple of the shader's
/// workgroup edge, so each footprint workgroup lies in one cell.
const CELL_EDGE: u32 = 64;
/// `@workgroup_size` of every geometry_resample.wgsl entry point.
pub(super) const GEOMETRY_WORKGROUP_EDGE: u32 = 8;
const _: () = assert!(CELL_EDGE.is_multiple_of(GEOMETRY_WORKGROUP_EDGE));
/// Largest source rectangle on the GPU at once.
const CHUNK_BYTES: u64 = 32 << 20;
/// Interleaved f32 RGB.
const RGB_BYTES: u64 = 12;
/// A band pixel's accumulator: two `vec4<f32>`.
const ACCUMULATOR_BYTES: u64 = 32;
/// `GEOMETRY_AFFINE` and `GEOMETRY_LENS` in geometry_resample.wgsl.
pub(super) const GEOMETRY_AFFINE: u32 = 1;
pub(super) const GEOMETRY_LENS: u32 = 2;
/// `FOOTPRINT_MIN_FLIP` in geometry_resample.wgsl: a cell's minimum source column or row `m`
/// is stored as `FOOTPRINT_MIN_FLIP - m`.
pub(super) const FOOTPRINT_MIN_FLIP: u32 = 0x7fff_ffff;

/// `GeometryResampleParams` in geometry_resample.wgsl, where each field is described.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct GeometryResampleParams {
    pub(super) source_from_output: [[f32; 4]; 3],
    pub(super) source_size: [u32; 2],
    pub(super) raster_size: [u32; 2],
    pub(super) window: [u32; 4],
    pub(super) lens_map_size: [u32; 2],
    pub(super) lens_grid_size: [u32; 2],
    pub(super) band: [u32; 2],
    pub(super) region: [u32; 2],
    pub(super) chunk: [u32; 4],
    pub(super) cell_edge: u32,
    pub(super) cells_per_row: u32,
    pub(super) flags: u32,
    pub(super) horizon_epsilon: f32,
}

/// What a window of the output raster reads of the source through a geometry map: the
/// source rectangle of each footprint cell, found on the GPU.
pub(crate) struct GeometryFootprint<'a> {
    /// From output-raster pixel to source pixel.
    map: GeometryInverseMap<'a>,
    /// The part of the output raster to render: left, top, width, height.
    window: [u32; 4],
    cells: CellFootprints,
}

impl<'a> GeometryFootprint<'a> {
    /// Finds what `window` (left, top, width, height) of `map`'s output raster reads.
    /// Readbacks wait as `wait` allows.
    pub(crate) fn find(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: GeometryInverseMap<'a>,
        window: [u32; 4],
        wait: GpuWait<'_>,
    ) -> Result<Self> {
        let [_, _, width, height] = window;
        let [raster_width, raster_height] = map.output_size();
        anyhow::ensure!(
            window[0]
                .checked_add(width)
                .is_some_and(|right| right <= raster_width)
                && window[1]
                    .checked_add(height)
                    .is_some_and(|bottom| bottom <= raster_height)
                && width > 0
                && height > 0,
            "export geometry window lies outside its raster"
        );
        let cells = FootprintPass::new(device, &map, window)?.run(device, queue, wait)?;
        Ok(Self { map, window, cells })
    }

    /// The source pixels the window reads, the union of its cells' rectangles; `None` when
    /// it lies wholly outside the source and renders black.
    pub(crate) fn source_region(&self) -> Option<NativeRect> {
        let rect = self
            .cells
            .cells
            .iter()
            .flatten()
            .copied()
            .reduce(SourceRect::union)?;
        Some(NativeRect {
            x: rect.min[0],
            y: rect.min[1],
            width: rect.width(),
            height: rect.max[1] - rect.min[1] + 1,
        })
    }
}

/// Display-linear interleaved RGB rows of a region of the source.
#[derive(Clone, Copy)]
pub(crate) struct GeometrySource<'a> {
    /// In source pixels; it covers [`GeometryFootprint::source_region`].
    pub(crate) region: NativeRect,
    pub(crate) pixels: &'a [f32],
}

impl GeometrySource<'_> {
    /// The source of a window that reads none.
    pub(crate) const EMPTY: Self = Self {
        region: NativeRect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        },
        pixels: &[],
    };

    fn bytes(&self) -> u64 {
        u64::from(self.region.width) * u64::from(self.region.height) * RGB_BYTES
    }

    fn covers(&self, rect: SourceRect) -> bool {
        let region = self.region;
        region.x <= rect.min[0]
            && region.y <= rect.min[1]
            && rect.max[0] < region.right()
            && rect.max[1] < region.bottom()
    }
}

/// Resamples the window `footprint` describes from `source` on the GPU and hands `row` each
/// row of the window, top to bottom, as interleaved display-linear RGB. Readbacks wait as
/// `wait` allows.
pub(crate) fn resample_geometry(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    footprint: &GeometryFootprint<'_>,
    source: GeometrySource<'_>,
    mut wait: GpuWait<'_>,
    mut row: impl FnMut(Vec<f32>) -> Result<()>,
) -> Result<()> {
    let resampler = Resampler::new(device, footprint, source)?;
    let mut pending: Option<PendingBand> = None;
    for band in 0..footprint.cells.rows {
        let submitted = resampler.render_band(device, queue, band, wait.reborrow())?;
        if let Some(previous) = pending.replace(submitted) {
            resampler.finish_band(device, previous, wait.reborrow(), &mut row)?;
        }
    }
    if let Some(last) = pending {
        resampler.finish_band(device, last, wait, &mut row)?;
    }
    Ok(())
}

/// An inclusive rectangle of source pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SourceRect {
    min: [u32; 2],
    max: [u32; 2],
}

impl SourceRect {
    fn union(self, other: Self) -> Self {
        Self {
            min: [self.min[0].min(other.min[0]), self.min[1].min(other.min[1])],
            max: [self.max[0].max(other.max[0]), self.max[1].max(other.max[1])],
        }
    }

    fn width(self) -> u32 {
        self.max[0] - self.min[0] + 1
    }

    fn bytes(self) -> u64 {
        u64::from(self.width()) * u64::from(self.max[1] - self.min[1] + 1) * RGB_BYTES
    }
}

/// The source rectangle each footprint cell reads, row by row; `None` for a cell whose
/// pixels all lie outside the source.
struct CellFootprints {
    columns: u32,
    rows: u32,
    cells: Vec<Option<SourceRect>>,
}

/// Window columns of a band accumulated from one source rectangle.
#[derive(Clone, Copy, Debug)]
struct Tile {
    first_column: u32,
    width: u32,
    source: SourceRect,
}

/// Groups a band's cells, left to right, into tiles whose source rectangle stays within
/// [`CHUNK_BYTES`]; a cell larger on its own is a tile of its own. Cells that read nothing
/// join no tile, and their pixels stay black.
fn band_tiles(cells: &[Option<SourceRect>], window_width: u32) -> Vec<Tile> {
    let mut tiles = Vec::new();
    let mut current: Option<(u32, u32, SourceRect)> = None;
    let mut close = |(first, last, source): (u32, u32, SourceRect)| {
        let first_column = first * CELL_EDGE;
        tiles.push(Tile {
            first_column,
            width: ((last + 1) * CELL_EDGE).min(window_width) - first_column,
            source,
        });
    };
    for (index, cell) in (0u32..).zip(cells) {
        let Some(cell) = *cell else {
            continue;
        };
        current = match current {
            Some((first, _, source)) if source.union(cell).bytes() <= CHUNK_BYTES => {
                Some((first, index, source.union(cell)))
            }
            Some(group) => {
                close(group);
                Some((index, index, cell))
            }
            None => Some((index, index, cell)),
        };
    }
    if let Some(group) = current {
        close(group);
    }
    tiles
}

/// A band whose rows are on their way to a readback buffer.
struct PendingBand {
    readback: usize,
    rows: u32,
    submission: wgpu::SubmissionIndex,
    receiver: std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
}

/// The lens grid of `map`, its size and the map's: one element without a lens map, as the
/// binding needs one.
fn lens_grid<'m>(map: &GeometryInverseMap<'m>) -> ([u32; 2], [u32; 2], &'m [[f32; 2]]) {
    match map.lens_geometry() {
        Some(lens) => {
            let (grid_size, grid) = lens.grid();
            ([lens.width(), lens.height()], grid_size, grid)
        }
        None => ([0; 2], [0; 2], &[[0.0; 2]][..]),
    }
}

/// What both steps' passes bind and how they dispatch: the parameters, their binding, the
/// lens grid and the shader. Each step adds the buffers of its own entry points.
struct Passes {
    /// The parameters every pass shares; band, region and chunk change per dispatch.
    base: GeometryResampleParams,
    params: wgpu::Buffer,
    lens: wgpu::Buffer,
    module: wgpu::ShaderModule,
    /// Bounds each dispatch independently of source upload and output band sizes.
    workgroup_limit: u32,
}

impl Passes {
    /// Bytes of `map`'s lens grid on the GPU, which [`Self::new`] uploads.
    fn lens_bytes(map: &GeometryInverseMap<'_>) -> u64 {
        std::mem::size_of_val(lens_grid(map).2) as u64
    }

    /// The passes over `window` of `map`'s output raster. Call inside the step's error
    /// scopes, after reserving [`Self::lens_bytes`].
    fn new(device: &wgpu::Device, map: &GeometryInverseMap<'_>, window: [u32; 4]) -> Self {
        let [source_width, source_height] = map.source_size();
        let [raster_width, raster_height] = map.output_size();
        let (lens_map_size, lens_grid_size, grid) = lens_grid(map);
        let params = create_gpu_buffer(
            device,
            "calibraw export geometry parameters",
            std::mem::size_of::<GeometryResampleParams>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let lens = create_initialized_buffer(
            device,
            "calibraw export geometry lens grid",
            bytemuck::cast_slice(grid),
            wgpu::BufferUsages::STORAGE,
        );
        let shader = shaders::GEOMETRY_RESAMPLE_ENTRY;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(shader.label),
            source: wgpu::ShaderSource::Wgsl(shader.source.text.into()),
        });
        let mut flags = 0;
        if map.is_affine() {
            flags |= GEOMETRY_AFFINE;
        }
        if map.lens_geometry().is_some() {
            flags |= GEOMETRY_LENS;
        }
        let base = GeometryResampleParams {
            source_from_output: map
                .source_from_output()
                .rows()
                .map(|[x, y, w]| [x, y, w, 0.0]),
            source_size: [source_width, source_height],
            raster_size: [raster_width, raster_height],
            window,
            lens_map_size,
            lens_grid_size,
            band: [0; 2],
            region: [0; 2],
            chunk: [0; 4],
            cell_edge: CELL_EDGE,
            cells_per_row: window[2].div_ceil(CELL_EDGE),
            flags,
            horizon_epsilon: Homography::HORIZON_EPSILON as f32,
        };
        Self {
            base,
            params,
            lens,
            module,
            // One megapixel at most on other adapters. The affected Samsung needs
            // the same smaller bound as RAW processing, including in this separate path.
            workgroup_limit: work::driver_workgroup_limit(&device.adapter_info())
                .map_or(16_384, |limit| limit as u32),
        }
    }

    /// The bind group of a step with `entries` besides the parameters (binding 0) and lens
    /// grid (binding 1), and its programs of `entry_points`. A step binds only what its
    /// entry points read.
    fn programs<const N: usize>(
        &self,
        device: &wgpu::Device,
        label: &str,
        entries: &[(wgpu::BindGroupLayoutEntry, &wgpu::Buffer)],
        entry_points: [&str; N],
    ) -> (wgpu::BindGroup, [wgpu::ComputePipeline; N]) {
        let layout_entries: Vec<_> = [buffer_entry(0), storage_buffer_entry(1, true)]
            .into_iter()
            .chain(entries.iter().map(|(entry, _)| *entry))
            .collect();
        let layout = create_bind_group_layout(device, label, &layout_entries);
        let bindings: Vec<_> = [
            buffer_binding(0, &self.params),
            buffer_binding(1, &self.lens),
        ]
        .into_iter()
        .chain(
            entries
                .iter()
                .map(|(entry, buffer)| buffer_binding(entry.binding, buffer)),
        )
        .collect();
        let bind_group = create_bind_group(device, label, &layout, &bindings);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipelines = entry_points.map(|entry_point| {
            create_compute_pipeline(
                device,
                entry_point,
                &pipeline_layout,
                &self.module,
                entry_point,
                None,
            )
        });
        (bind_group, pipelines)
    }

    /// Submits one bounded rectangle, records it for device-loss diagnostics and waits
    /// before reusing the parameters or uploading the next source chunk.
    #[allow(clippy::too_many_arguments)]
    fn dispatch_region(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &wgpu::ComputePipeline,
        bind_group: &wgpu::BindGroup,
        operation: &str,
        wait: GpuWait<'_>,
        params: GeometryResampleParams,
    ) -> Result<()> {
        anyhow::ensure!(
            !crate::gpu_errors::device_was_lost(),
            "GPU device lost before {operation}"
        );
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some(operation),
        });
        dispatch_compute(
            &mut encoder,
            operation,
            pipeline,
            &[bind_group],
            [
                params.region[1].div_ceil(GEOMETRY_WORKGROUP_EDGE),
                params.band[1].div_ceil(GEOMETRY_WORKGROUP_EDGE),
                1,
            ],
        );
        let submitted = std::time::Instant::now();
        let tracked = work::InFlight::begin(
            format!(
                "{operation} region={:?} band={:?} chunk={:?}",
                params.region, params.band, params.chunk
            ),
            submitted,
        );
        let submission = queue.submit(Some(encoder.finish()));
        queue.on_submitted_work_done(move || tracked.finish(submitted.elapsed()));
        wait_for_submission(device, &submission, operation, wait).map_err(|error| match error {
            GpuWaitError::Poll(error) => anyhow!("GPU poll failed during {operation}: {error}"),
            GpuWaitError::Stopped { waited } => {
                anyhow!("{operation} stopped after {} s", waited.as_secs())
            }
            GpuWaitError::LimitReached { waited } => {
                anyhow!("{operation} did not finish within {} s", waited.as_secs())
            }
        })
    }

    /// Largest workgroup-aligned column count for a dispatch with `rows` rows.
    fn region_width(&self, rows: u32) -> u32 {
        (self.workgroup_limit / rows.div_ceil(GEOMETRY_WORKGROUP_EDGE)).max(1)
            * GEOMETRY_WORKGROUP_EDGE
    }
}

/// The footprint pass over a window, with the cell bounds it writes.
struct FootprintPass {
    passes: Passes,
    cell_bounds: wgpu::Buffer,
    cell_readback: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    footprint: wgpu::ComputePipeline,
    _budget: GpuBudgetReservation,
}

impl FootprintPass {
    fn new(device: &wgpu::Device, map: &GeometryInverseMap<'_>, window: [u32; 4]) -> Result<Self> {
        let [_, _, width, height] = window;
        let cell_bytes =
            u64::from(width.div_ceil(CELL_EDGE)) * u64::from(height.div_ceil(CELL_EDGE)) * 16;
        let budget = GpuBudgetReservation::acquire_bytes(
            device,
            "export geometry footprints",
            cell_bytes * 2 + Passes::lens_bytes(map),
        )?;
        let scopes = GpuErrorScopes::push(device);
        let passes = Passes::new(device, map, window);
        let cell_bounds = create_gpu_buffer(
            device,
            "calibraw export geometry cell bounds",
            cell_bytes,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        );
        let cell_readback = create_gpu_buffer(
            device,
            "calibraw export geometry cell bounds readback",
            cell_bytes,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        let (bind_group, [footprint]) = passes.programs(
            device,
            "calibraw export geometry footprints",
            &[(storage_buffer_entry(3, false), &cell_bounds)],
            ["geometry_footprint"],
        );
        scopes.finish("create the export geometry footprint pass")?;
        Ok(Self {
            passes,
            cell_bounds,
            cell_readback,
            bind_group,
            footprint,
            _budget: budget,
        })
    }

    /// Runs the footprint pass over the window and reads back what each cell reads, widened
    /// by a pixel: the passes compile separately, and their positions may round apart.
    fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut wait: GpuWait<'_>,
    ) -> Result<CellFootprints> {
        let base = self.passes.base;
        let [_, _, width, height] = base.window;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("calibraw export geometry footprints"),
        });
        encoder.clear_buffer(&self.cell_bounds, 0, None);
        queue.submit(Some(encoder.finish()));
        let column_step = width.min(self.passes.region_width(GEOMETRY_WORKGROUP_EDGE));
        let row_step =
            (self.passes.workgroup_limit / column_step.div_ceil(GEOMETRY_WORKGROUP_EDGE)).max(1)
                * GEOMETRY_WORKGROUP_EDGE;
        // Origins stay workgroup-aligned, so a footprint workgroup still lies in one cell.
        for top in (0..height).step_by(row_step as usize) {
            for left in (0..width).step_by(column_step as usize) {
                self.passes.dispatch_region(
                    device,
                    queue,
                    &self.footprint,
                    &self.bind_group,
                    "geometry_footprint",
                    wait.reborrow(),
                    GeometryResampleParams {
                        band: [top, row_step.min(height - top)],
                        region: [left, column_step.min(width - left)],
                        ..base
                    },
                )?;
            }
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("calibraw export geometry footprint readback"),
        });
        encoder.copy_buffer_to_buffer(&self.cell_bounds, 0, &self.cell_readback, 0, None);
        let submission = queue.submit(Some(encoder.finish()));
        let receiver = map_read_async(&self.cell_readback);
        wait_for_mapping(
            device,
            submission,
            receiver,
            "export geometry footprint",
            "export geometry footprint",
            wait,
        )?;
        let [source_width, source_height] = base.source_size;
        let cells = {
            let mapped = self
                .cell_readback
                .get_mapped_range(..)
                .map_err(|error| anyhow!("read export geometry footprints: {error}"))?;
            let words: &[u32] = bytemuck::try_cast_slice(&mapped)
                .map_err(|error| anyhow!("read export geometry footprints: {error}"))?;
            words
                .chunks_exact(4)
                .map(|slot| {
                    if slot[2] == 0 {
                        return Ok(None);
                    }
                    let rect = SourceRect {
                        min: [
                            FOOTPRINT_MIN_FLIP.saturating_sub(slot[0]).saturating_sub(1),
                            FOOTPRINT_MIN_FLIP.saturating_sub(slot[1]).saturating_sub(1),
                        ],
                        max: [
                            slot[2].min(source_width - 1),
                            slot[3].min(source_height - 1),
                        ],
                    };
                    // An inverted rectangle would index past the source when uploaded.
                    anyhow::ensure!(
                        rect.min[0] <= rect.max[0] && rect.min[1] <= rect.max[1],
                        "the GPU returned an invalid export geometry footprint {slot:?}"
                    );
                    Ok(Some(rect))
                })
                .collect::<Result<Vec<_>>>()
        };
        self.cell_readback.unmap();
        let cells = cells?;
        Ok(CellFootprints {
            columns: base.cells_per_row,
            rows: height.div_ceil(CELL_EDGE),
            cells,
        })
    }
}

struct Resampler<'a> {
    footprint: &'a GeometryFootprint<'a>,
    source: GeometrySource<'a>,
    passes: Passes,
    chunk: wgpu::Buffer,
    chunk_bytes: u64,
    accumulator: wgpu::Buffer,
    output: wgpu::Buffer,
    /// Two, so one band can be read while the next renders.
    readbacks: [wgpu::Buffer; 2],
    bind_group: wgpu::BindGroup,
    accumulate: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    _budget: GpuBudgetReservation,
}

impl<'a> Resampler<'a> {
    fn new(
        device: &wgpu::Device,
        footprint: &'a GeometryFootprint<'a>,
        source: GeometrySource<'a>,
    ) -> Result<Self> {
        anyhow::ensure!(
            source.pixels.len() as u64 * 4 == source.bytes(),
            "export geometry source does not match its dimensions"
        );
        anyhow::ensure!(
            footprint
                .cells
                .cells
                .iter()
                .flatten()
                .all(|&cell| source.covers(cell)),
            "export geometry source does not cover what the window reads"
        );
        let [_, _, width, height] = footprint.window;
        let band_pixels = u64::from(width) * u64::from(CELL_EDGE.min(height));
        // A window that reads nothing uploads nothing, but binds a chunk.
        let chunk_bytes = CHUNK_BYTES.min(source.bytes()).max(RGB_BYTES);
        let budget = GpuBudgetReservation::acquire_bytes(
            device,
            "export geometry resampler",
            chunk_bytes
                + band_pixels * (ACCUMULATOR_BYTES + RGB_BYTES * 3)
                + Passes::lens_bytes(&footprint.map),
        )?;

        let scopes = GpuErrorScopes::push(device);
        let passes = Passes::new(device, &footprint.map, footprint.window);
        let storage = |label, size| {
            create_gpu_buffer(
                device,
                label,
                size,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
            )
        };
        let readback = |label, size| {
            create_gpu_buffer(
                device,
                label,
                size,
                wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            )
        };
        let chunk = storage("calibraw export geometry source chunk", chunk_bytes);
        let accumulator = storage(
            "calibraw export geometry accumulator",
            band_pixels * ACCUMULATOR_BYTES,
        );
        let output = storage("calibraw export geometry band", band_pixels * RGB_BYTES);
        let readbacks = [
            readback(
                "calibraw export geometry band readback",
                band_pixels * RGB_BYTES,
            ),
            readback(
                "calibraw export geometry band readback",
                band_pixels * RGB_BYTES,
            ),
        ];
        let (bind_group, [accumulate, resolve]) = passes.programs(
            device,
            "calibraw export geometry",
            &[
                (storage_buffer_entry(2, true), &chunk),
                (storage_buffer_entry(4, false), &accumulator),
                (storage_buffer_entry(5, false), &output),
            ],
            ["geometry_accumulate", "geometry_resolve"],
        );
        scopes.finish("create the export geometry resampler")?;
        Ok(Self {
            footprint,
            source,
            passes,
            chunk,
            chunk_bytes,
            accumulator,
            output,
            readbacks,
            bind_group,
            accumulate,
            resolve,
            _budget: budget,
        })
    }

    fn dispatch_region(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &wgpu::ComputePipeline,
        operation: &str,
        wait: GpuWait<'_>,
        params: GeometryResampleParams,
    ) -> Result<()> {
        self.passes.dispatch_region(
            device,
            queue,
            pipeline,
            &self.bind_group,
            operation,
            wait,
            params,
        )
    }

    /// Accumulates and resolves band `band` and starts reading it back.
    fn render_band(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        band: u32,
        mut wait: GpuWait<'_>,
    ) -> Result<PendingBand> {
        let base = self.passes.base;
        let cells = &self.footprint.cells;
        let [_, _, width, height] = self.footprint.window;
        let first_row = band * CELL_EDGE;
        let rows = CELL_EDGE.min(height - first_row);
        let band_rows = [first_row, rows];
        let band_bytes = u64::from(width) * u64::from(rows);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("calibraw export geometry band clear"),
        });
        encoder.clear_buffer(&self.accumulator, 0, Some(band_bytes * ACCUMULATOR_BYTES));
        queue.submit(Some(encoder.finish()));

        let first_cell = (band * cells.columns) as usize;
        let band_cells = &cells.cells[first_cell..first_cell + cells.columns as usize];
        for tile in band_tiles(band_cells, width) {
            let source = tile.source;
            let row_bytes = u64::from(source.width()) * RGB_BYTES;
            let chunk_rows = u32::try_from(self.chunk_bytes / row_bytes)
                .unwrap_or(u32::MAX)
                .max(1);
            let mut chunk_top = source.min[1];
            while chunk_top <= source.max[1] {
                let chunk_height = chunk_rows.min(source.max[1] - chunk_top + 1);
                let chunk = [source.min[0], chunk_top, source.width(), chunk_height];
                self.upload_chunk(queue, chunk)?;
                let column_step = self.passes.region_width(rows);
                for offset in (0..tile.width).step_by(column_step as usize) {
                    self.dispatch_region(
                        device,
                        queue,
                        &self.accumulate,
                        "geometry_accumulate",
                        wait.reborrow(),
                        GeometryResampleParams {
                            band: band_rows,
                            region: [
                                tile.first_column + offset,
                                column_step.min(tile.width - offset),
                            ],
                            chunk,
                            ..base
                        },
                    )?;
                }
                chunk_top += chunk_height;
            }
        }

        let column_step = self.passes.region_width(rows);
        for left in (0..width).step_by(column_step as usize) {
            self.dispatch_region(
                device,
                queue,
                &self.resolve,
                "geometry_resolve",
                wait.reborrow(),
                GeometryResampleParams {
                    band: band_rows,
                    region: [left, column_step.min(width - left)],
                    ..base
                },
            )?;
        }
        let readback = band as usize % self.readbacks.len();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("calibraw export geometry resolve"),
        });
        encoder.copy_buffer_to_buffer(
            &self.output,
            0,
            &self.readbacks[readback],
            0,
            band_bytes * RGB_BYTES,
        );
        let submission = queue.submit(Some(encoder.finish()));
        Ok(PendingBand {
            readback,
            rows,
            submission,
            receiver: map_read_async(&self.readbacks[readback]),
        })
    }

    /// Uploads the source pixels `[x, y, width, height]` to the chunk buffer, row by row.
    /// The rectangle lies in the source region ([`Self::new`] checks the cells').
    fn upload_chunk(&self, queue: &wgpu::Queue, [x, y, width, height]: [u32; 4]) -> Result<()> {
        let region = self.source.region;
        let row_values = width as usize * 3;
        let row_bytes = row_values * 4;
        let size = wgpu::BufferSize::new(row_bytes as u64 * u64::from(height))
            .context("export geometry chunk is empty")?;
        let mut view = queue
            .write_buffer_with(&self.chunk, 0, size)
            .context("stage the export geometry source chunk")?;
        for (index, source_y) in (y..y + height).enumerate() {
            let start = ((source_y - region.y) as usize * region.width as usize
                + (x - region.x) as usize)
                * 3;
            view.slice(index * row_bytes..(index + 1) * row_bytes)
                .copy_from_slice(bytemuck::cast_slice(
                    &self.source.pixels[start..start + row_values],
                ));
        }
        Ok(())
    }

    /// Waits for `band`'s readback and hands its rows to `row`.
    fn finish_band(
        &self,
        device: &wgpu::Device,
        band: PendingBand,
        wait: GpuWait<'_>,
        row: &mut impl FnMut(Vec<f32>) -> Result<()>,
    ) -> Result<()> {
        wait_for_mapping(
            device,
            band.submission,
            band.receiver,
            "export geometry band",
            "export geometry band",
            wait,
        )?;
        let readback = &self.readbacks[band.readback];
        let row_values = self.footprint.window[2] as usize * 3;
        let rows: Vec<Vec<f32>> = {
            let mapped = readback
                .get_mapped_range(..)
                .map_err(|error| anyhow!("read export geometry band: {error}"))?;
            let values: &[f32] = bytemuck::try_cast_slice(&mapped)
                .map_err(|error| anyhow!("read export geometry band: {error}"))?;
            // Read on every core: the mapped memory may be uncached
            // (`SceneRows`).
            values[..row_values * band.rows as usize]
                .par_chunks_exact(row_values)
                .map(<[f32]>::to_vec)
                .collect()
        };
        readback.unmap();
        rows.into_iter().try_for_each(row)
    }
}
