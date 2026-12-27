//! Export rows finished on the GPU (`shaders/output_finish.wgsl`): the final-size sharpening,
//! which leaves the Text and Image effects' pixels alone, the watermark and the sRGB encoding, packed into 8- or 16-bit samples. A band is read back
//! at 4 or 8 bytes a pixel instead of 12, and the CPU only repacks it for the file.
//!
//! It takes the bands export geometry resamples, in order ([`ResampledBands`]). Row `y` is
//! sharpened with rows `y - 1` and `y + 1`, so a band's last row is finished with the next
//! band, and the band's last two rows stay on the GPU for it (the history). Each dispatch is
//! bounded by the driver's workgroup limit and awaited, as geometry's are.
//!
//! The CPU finishes the rows of other output spaces and float masters
//! (`FinalSizeOutputSharpen` in export/resize.rs) with the arithmetic this pass mirrors.

use super::geometry_resample::{GeometryFootprint, ResampledBands};
use super::*;

/// `@workgroup_size` of output_finish.wgsl's entry point.
pub(super) const OUTPUT_FINISH_WORKGROUP_EDGE: u32 = 8;
/// Flags in output_finish.wgsl.
pub(super) const FINISH_OVERLAY: u32 = 1;
pub(super) const FINISH_SIXTEEN_BIT: u32 = 2;
pub(super) const FINISH_DEVELOPED: u32 = 4;
pub(super) const FINISH_PROTECT: u32 = 8;
/// Interleaved f32 RGB.
const RGB_BYTES: u64 = 12;
/// A watermark pixel: premultiplied RGB and alpha.
const OVERLAY_BYTES: u64 = 16;
/// How much of a pixel the sharpening leaves alone.
const PROTECT_BYTES: u64 = 4;
/// The rows above a band that its first row reads, kept from the band before.
const HISTORY_ROWS: u32 = 2;
/// The status word the pass sets when a pixel is not finite.
const STATUS_BYTES: u64 = 4;

/// `OutputFinishParams` in output_finish.wgsl, where each field is described.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct OutputFinishParams {
    pub(super) size: [u32; 2],
    pub(super) band: [u32; 2],
    pub(super) rows: [u32; 2],
    pub(super) region: [u32; 2],
    pub(super) strength: f32,
    pub(super) flags: u32,
    pub(super) padding: [u32; 2],
}

/// The samples finished rows are packed into, each pixel's alpha opaque: `[r, g, b, a]` bytes
/// of 8-bit samples, or little-endian 16-bit samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FinishedSamples {
    Eight,
    Sixteen,
}

impl FinishedSamples {
    pub(crate) const fn bytes_per_pixel(self) -> u64 {
        match self {
            Self::Eight => 4,
            Self::Sixteen => 8,
        }
    }
}

/// A watermark the pass blends over the sharpened rows.
pub(crate) trait FinishOverlay {
    /// Writes the watermark's premultiplied linear Rec.2020 colour and alpha over output row
    /// `y` into the pixels of `overlay` it covers, one per output pixel, and returns whether
    /// it covers any. Pixels it does not cover are left as they are. The pass blends a pixel
    /// as `colour + pixel * (1 - alpha)` where alpha is above 0.
    fn overlay_row(&self, y: u32, overlay: &mut [[f32; 4]]) -> bool;
}

/// Pixels the sharpening leaves alone: those the Text and Image effects draw.
pub(crate) trait FinishProtection {
    /// Writes, for each pixel of output row `y` in `protect`, how much of it the sharpening
    /// leaves alone (0 to 1) where that is above 0, and returns whether any is. The pass takes
    /// a sharpened pixel back toward the unsharpened one by that much.
    fn protect_row(&self, y: u32, protect: &mut [f32]) -> bool;
}

/// How [`OutputFinish`] finishes its rows.
pub(crate) struct OutputFinishSpec<'a> {
    /// The output's height; rows are the window's width.
    pub(crate) height: u32,
    /// `output_sharpen_strength` of the export.
    pub(crate) sharpen_strength: f32,
    pub(crate) samples: FinishedSamples,
    pub(crate) developed: bool,
    pub(crate) watermark: Option<&'a dyn FinishOverlay>,
    pub(crate) protection: Option<&'a dyn FinishProtection>,
}

/// The finishing pass over the bands of a geometry window, with its buffers.
pub(crate) struct OutputFinish<'a> {
    spec: OutputFinishSpec<'a>,
    width: u32,
    /// Rows the band buffer holds.
    band_rows: u32,
    params: wgpu::Buffer,
    band: wgpu::Buffer,
    history: wgpu::Buffer,
    overlay: wgpu::Buffer,
    protect: wgpu::Buffer,
    finished: wgpu::Buffer,
    status: wgpu::Buffer,
    /// Each holds a band's finished rows and, after the most a band has, its status word.
    readbacks: ReadbackPair,
    /// Bytes of the most finished rows one band yields.
    finished_bytes: u64,
    bind_group: wgpu::BindGroup,
    pipeline: wgpu::ComputePipeline,
    workgroup_limit: u32,
    /// The watermark over the rows being finished, reused from band to band.
    overlay_rows: Vec<[f32; 4]>,
    /// The protection of the rows being finished, reused from band to band.
    protect_rows: Vec<f32>,
    _budget: GpuBudgetReservation,
}

/// The error of a band in which the pass found a pixel that is NaN or infinite. The bands
/// before it were finished.
#[derive(Debug)]
pub(crate) struct NonFiniteOutput;

impl std::fmt::Display for NonFiniteOutput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("export contains NaN or infinity")
    }
}

impl std::error::Error for NonFiniteOutput {}

/// A band's finished rows on their way to the CPU.
pub(crate) struct PendingFinish {
    read: PendingRead,
    rows: u32,
}

impl<'a> OutputFinish<'a> {
    /// The pass over the bands of `footprint`'s window.
    pub(crate) fn new(
        device: &wgpu::Device,
        footprint: &GeometryFootprint<'_>,
        spec: OutputFinishSpec<'a>,
        pipeline_cache: Option<&PersistentGpuPipelineCache>,
    ) -> Result<Self> {
        let [width, band_rows] = footprint.band_size();
        anyhow::ensure!(
            band_rows >= HISTORY_ROWS || band_rows == spec.height,
            "export bands of {band_rows} rows are too short to finish on the GPU"
        );
        let row_pixels = u64::from(width);
        // A band finishes the row above it too.
        let finished_rows = u64::from(band_rows) + 1;
        let band_bytes = row_pixels * u64::from(band_rows) * RGB_BYTES;
        let history_bytes = row_pixels * u64::from(HISTORY_ROWS) * RGB_BYTES;
        let finished_bytes = row_pixels * finished_rows * spec.samples.bytes_per_pixel();
        // Without a watermark the pass binds a pixel it never reads.
        let overlay_bytes = if spec.watermark.is_some() {
            row_pixels * finished_rows * OVERLAY_BYTES
        } else {
            OVERLAY_BYTES
        };
        // Without protection the pass binds a value it never reads.
        let protect_bytes = if spec.protection.is_some() {
            row_pixels * finished_rows * PROTECT_BYTES
        } else {
            PROTECT_BYTES
        };
        let limits = device.limits();
        let binding_limit = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        let largest_binding = band_bytes
            .max(finished_bytes)
            .max(overlay_bytes)
            .max(protect_bytes);
        anyhow::ensure!(
            largest_binding <= binding_limit,
            "export output finishing needs a {largest_binding}-byte storage binding, device limit is {binding_limit} bytes"
        );
        let readback_bytes = finished_bytes + STATUS_BYTES;
        let budget = GpuBudgetReservation::acquire_bytes(
            device,
            "export output finishing",
            band_bytes
                + history_bytes
                + overlay_bytes
                + protect_bytes
                + finished_bytes
                + readback_bytes * 2,
        )?;
        let overlay_rows = match spec.watermark {
            Some(_) => {
                let mut rows = Vec::new();
                rows.try_reserve_exact((row_pixels * finished_rows) as usize)
                    .context("reserve the export watermark rows")?;
                rows
            }
            None => Vec::new(),
        };
        let protect_rows = match spec.protection {
            Some(_) => {
                let mut rows = Vec::new();
                rows.try_reserve_exact((row_pixels * finished_rows) as usize)
                    .context("reserve the export protection rows")?;
                rows
            }
            None => Vec::new(),
        };

        let scopes = GpuErrorScopes::push(device);
        let storage = |label, size, usage| {
            create_gpu_buffer(device, label, size, wgpu::BufferUsages::STORAGE | usage)
        };
        let params = create_gpu_buffer(
            device,
            "calibraw export output finishing parameters",
            std::mem::size_of::<OutputFinishParams>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let band = storage(
            "calibraw export output finishing band",
            band_bytes,
            wgpu::BufferUsages::COPY_SRC,
        );
        let history = storage(
            "calibraw export output finishing history",
            history_bytes,
            wgpu::BufferUsages::COPY_DST,
        );
        let overlay = storage(
            "calibraw export output finishing watermark",
            overlay_bytes,
            wgpu::BufferUsages::COPY_DST,
        );
        let protect = storage(
            "calibraw export output finishing protection",
            protect_bytes,
            wgpu::BufferUsages::COPY_DST,
        );
        let finished = storage(
            "calibraw export output finishing rows",
            finished_bytes,
            wgpu::BufferUsages::COPY_SRC,
        );
        let status = storage(
            "calibraw export output finishing status",
            STATUS_BYTES,
            wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        );
        let readbacks = ReadbackPair::new(
            device,
            "calibraw export output finishing readback",
            readback_bytes,
        );
        let shader = shaders::OUTPUT_FINISH_ENTRY;
        let module =
            ShaderManager::with_modules(&[shaders::COMMON, shaders::COLOR, shaders::PROFILE])
                .context("initialize the export output finishing WGSL composer")?
                .create_shader_module(
                    device,
                    shader.label,
                    &shader.source.module_text(),
                    shader.source.file_name,
                )?;
        let layout = create_bind_group_layout(
            device,
            "calibraw export output finishing",
            &[
                buffer_entry(0),
                storage_buffer_entry(1, true),
                storage_buffer_entry(2, true),
                storage_buffer_entry(3, true),
                storage_buffer_entry(4, false),
                storage_buffer_entry(5, false),
                storage_buffer_entry(6, true),
            ],
        );
        let bind_group = create_bind_group(
            device,
            "calibraw export output finishing",
            &layout,
            &[
                buffer_binding(0, &params),
                buffer_binding(1, &band),
                buffer_binding(2, &history),
                buffer_binding(3, &overlay),
                buffer_binding(4, &finished),
                buffer_binding(5, &status),
                buffer_binding(6, &protect),
            ],
        );
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("calibraw export output finishing"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = create_compute_pipeline(
            device,
            "finish_rows",
            &pipeline_layout,
            &module,
            "finish_rows",
            pipeline_cache.map(PersistentGpuPipelineCache::raw),
        );
        if let Some(cache) = pipeline_cache {
            cache.note_compiled();
        }
        scopes.finish("create the export output finishing pass")?;
        Ok(Self {
            spec,
            width,
            band_rows,
            params,
            band,
            history,
            overlay,
            protect,
            finished,
            status,
            readbacks,
            finished_bytes,
            bind_group,
            pipeline,
            workgroup_limit: work::separate_dispatch_workgroups(&device.adapter_info()),
            overlay_rows,
            protect_rows,
            _budget: budget,
        })
    }

    /// Writes the watermark over `rows` (first image row, count) to the overlay buffer;
    /// returns whether it covers any of them.
    /// Records the copies after a band's last finishing dispatch: the band's last two rows
    /// into the history unless it ends the image, and the `finished` rows with the status
    /// into the next readback buffer, status at `finished_bytes`.
    fn copy_finished(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        band_rows: u32,
        finished: u32,
        last: bool,
    ) {
        if !last {
            let row_bytes = u64::from(self.width) * RGB_BYTES;
            encoder.copy_buffer_to_buffer(
                &self.band,
                u64::from(band_rows - HISTORY_ROWS) * row_bytes,
                &self.history,
                0,
                u64::from(HISTORY_ROWS) * row_bytes,
            );
        }
        let row_bytes = u64::from(self.width) * self.spec.samples.bytes_per_pixel();
        let readback = self.readbacks.target();
        encoder.copy_buffer_to_buffer(
            &self.finished,
            0,
            readback,
            0,
            u64::from(finished) * row_bytes,
        );
        encoder.copy_buffer_to_buffer(&self.status, 0, readback, self.finished_bytes, STATUS_BYTES);
    }

    /// Writes the protection of `rows` (first image row, count) to its buffer; returns whether
    /// any of them is protected.
    fn upload_protection(&mut self, queue: &wgpu::Queue, [first_row, rows]: [u32; 2]) -> bool {
        let Some(protection) = self.spec.protection else {
            return false;
        };
        let width = self.width as usize;
        self.protect_rows.clear();
        self.protect_rows.resize(width * rows as usize, 0.0);
        let mut protected = false;
        for (y, row) in (first_row..).zip(self.protect_rows.chunks_exact_mut(width)) {
            protected |= protection.protect_row(y, row);
        }
        if protected {
            queue.write_buffer(&self.protect, 0, bytemuck::cast_slice(&self.protect_rows));
        }
        protected
    }

    fn upload_watermark(&mut self, queue: &wgpu::Queue, [first_row, rows]: [u32; 2]) -> bool {
        let Some(watermark) = self.spec.watermark else {
            return false;
        };
        let width = self.width as usize;
        self.overlay_rows.clear();
        self.overlay_rows.resize(width * rows as usize, [0.0; 4]);
        let mut covered = false;
        for (y, row) in (first_row..).zip(self.overlay_rows.chunks_exact_mut(width)) {
            covered |= watermark.overlay_row(y, row);
        }
        if covered {
            queue.write_buffer(&self.overlay, 0, bytemuck::cast_slice(&self.overlay_rows));
        }
        covered
    }
}

impl ResampledBands for OutputFinish<'_> {
    /// A row's packed [`FinishedSamples`].
    type Row = Vec<u8>;
    type Pending = PendingFinish;

    fn band_buffer(&self) -> &wgpu::Buffer {
        &self.band
    }

    fn submit(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        first_row: u32,
        rows: u32,
        mut wait: GpuWait<'_>,
    ) -> Result<PendingFinish> {
        let (width, height) = (self.width, self.spec.height);
        let last = first_row + rows == height;
        // The history holds the two rows above the band; one-row bands only end the image.
        anyhow::ensure!(
            rows > 0
                && rows <= self.band_rows
                && first_row + rows <= height
                && (last || rows >= HISTORY_ROWS)
                && (first_row == 0 || first_row >= HISTORY_ROWS),
            "export band of {rows} rows at row {first_row} cannot be finished in a {height}-row output"
        );
        // Every row but the band's last, which waits for the row below it, and the row above
        // the band, which waited for this one.
        let finished_first = first_row.saturating_sub(1);
        let finished_end = if last { height } else { first_row + rows - 1 };
        let finished = [finished_first, finished_end - finished_first];
        let mut flags = match self.spec.samples {
            FinishedSamples::Eight => 0,
            FinishedSamples::Sixteen => FINISH_SIXTEEN_BIT,
        };
        if self.spec.developed {
            flags |= FINISH_DEVELOPED;
        }
        if self.upload_watermark(queue, finished) {
            flags |= FINISH_OVERLAY;
        }
        if self.spec.sharpen_strength > 0.0 && self.upload_protection(queue, finished) {
            flags |= FINISH_PROTECT;
        }
        let base = OutputFinishParams {
            size: [width, height],
            band: [first_row, rows],
            rows: finished,
            region: [0, 0],
            strength: self.spec.sharpen_strength,
            flags,
            padding: [0; 2],
        };
        let column_step =
            (self.workgroup_limit / finished[1].div_ceil(OUTPUT_FINISH_WORKGROUP_EDGE)).max(1)
                * OUTPUT_FINISH_WORKGROUP_EDGE;
        let mut left = 0;
        loop {
            anyhow::ensure!(
                !crate::gpu_errors::device_was_lost(),
                "GPU device lost before export output finishing"
            );
            let params = OutputFinishParams {
                region: [left, column_step.min(width - left)],
                ..base
            };
            queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("calibraw export output finishing"),
            });
            if left == 0 {
                encoder.clear_buffer(&self.status, 0, None);
            }
            dispatch_compute(
                &mut encoder,
                "finish_rows",
                &self.pipeline,
                &[&self.bind_group],
                [
                    params.region[1].div_ceil(OUTPUT_FINISH_WORKGROUP_EDGE),
                    finished[1].div_ceil(OUTPUT_FINISH_WORKGROUP_EDGE),
                    1,
                ],
            );
            let description = format!(
                "finish_rows rows={finished:?} region={:?} band={:?}",
                params.region, params.band
            );
            left += params.region[1];
            if left < width {
                work::submit_and_wait(
                    device,
                    queue,
                    encoder,
                    "export output finishing",
                    description,
                    wait.reborrow(),
                )?;
                continue;
            }
            // The last region shares its submission with the copies that read it back, which
            // `receive` awaits before the next band is finished.
            self.copy_finished(&mut encoder, rows, finished[1], last);
            let submission = work::submit_tracked(queue, encoder, description);
            return Ok(PendingFinish {
                read: self.readbacks.start(submission),
                rows: finished[1],
            });
        }
    }

    fn receive(
        &mut self,
        device: &wgpu::Device,
        pending: PendingFinish,
        wait: GpuWait<'_>,
        row: &mut dyn FnMut(Vec<u8>) -> Result<()>,
    ) -> Result<()> {
        let row_bytes = self.width as usize * self.spec.samples.bytes_per_pixel() as usize;
        let status_at = self.finished_bytes as usize;
        let rows = self.readbacks.read(
            device,
            pending.read,
            "export output finishing",
            wait,
            |bytes| {
                let status = bytes
                    .get(status_at..status_at + STATUS_BYTES as usize)
                    .context("export output finishing readback has no status")?;
                if status.iter().any(|&byte| byte != 0) {
                    return Err(NonFiniteOutput.into());
                }
                // One thread: on the Pixel 7 Pro, reading on every core took three times as long.
                Ok(bytes[..row_bytes * pending.rows as usize]
                    .chunks_exact(row_bytes)
                    .map(<[u8]>::to_vec)
                    .collect::<Vec<_>>())
            },
        )?;
        rows.into_iter().try_for_each(row)
    }
}
