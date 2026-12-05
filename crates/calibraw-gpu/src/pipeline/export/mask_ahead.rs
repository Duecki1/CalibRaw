//! The local masks of an export's tiles, rasterized one tile ahead.
//!
//! Every pass that renders tiles after the tone prepass (the Lens Blur and Glow map prepasses
//! and the final tiles) uploads each tile's mask layers to the atlas, and their rasterization
//! (lens-corrected shapes and brush dabs) is CPU work of tens of milliseconds a tile on a phone.
//! On the export thread it kept the GPU waiting: a Pixel 7 Pro spent about 5 s of a 28 s export
//! there. A `calibraw-export-mask-raster` thread now rasterizes the next tile's layers while
//! the export thread renders and reads back the current one. The thread lives as long as the
//! export, so its coverage buffers are reused from tile to tile (`raster_buffers`).

use super::*;
use std::thread::JoinHandle;

/// The atlas layers of one mask region.
struct MaskRasters {
    region: [u32; 4],
    extent: [u32; 2],
    /// Each layer's index and binary16 coverage.
    layers: Vec<(usize, Vec<u16>)>,
}

/// A region to rasterize, with buffers for its layers.
struct MaskJob {
    region: [u32; 4],
    extent: [u32; 2],
    layers: Vec<usize>,
    buffers: Vec<Vec<u16>>,
}

/// The thread that rasterizes the next tile's layers. Dropping it waits for the job it is
/// working on.
struct MaskRasterizer {
    jobs: Option<mpsc::Sender<MaskJob>>,
    done: mpsc::Receiver<MaskRasters>,
    /// Whether a job was sent whose rasters have not been received.
    pending: bool,
    thread: Option<JoinHandle<()>>,
}

impl MaskRasterizer {
    /// A rasterizer of `masks` in a `full`-sized photo; `None` when no thread can be started.
    fn start(
        masks: Arc<MaskStack>,
        lens: Option<Arc<LensGeometryMap>>,
        full: [u32; 2],
    ) -> Option<Self> {
        let (jobs, received) = mpsc::channel::<MaskJob>();
        let (finished, done) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("calibraw-export-mask-raster".to_owned())
            .spawn(move || {
                for job in received {
                    let mut buffers = job.buffers;
                    let layers = rasterize_layers(
                        &masks,
                        &job.layers,
                        full,
                        job.region,
                        job.extent,
                        lens.as_deref(),
                        &mut buffers,
                    );
                    let rasters = MaskRasters {
                        region: job.region,
                        extent: job.extent,
                        layers,
                    };
                    if finished.send(rasters).is_err() {
                        return;
                    }
                }
            })
            .ok()?;
        Some(Self {
            jobs: Some(jobs),
            done,
            pending: false,
            thread: Some(thread),
        })
    }

    /// The rasters of the job sent last, once finished; `None` without one, or when the
    /// thread has ended.
    fn take(&mut self) -> Option<MaskRasters> {
        std::mem::take(&mut self.pending)
            .then(|| self.done.recv().ok())
            .flatten()
    }

    /// Starts rasterizing `job`. Returns `false` when the thread has ended.
    fn send(&mut self, job: MaskJob) -> bool {
        self.pending = self
            .jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(job).is_ok());
        self.pending
    }
}

impl Drop for MaskRasterizer {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The mask region a tile reads and its extent in the atlas, `(region, extent)`.
pub(super) type TileMaskRegion = ([u32; 4], [u32; 2]);

/// What the mask uploads of an export keep from tile to tile.
#[derive(Default)]
pub(super) struct MaskAhead {
    /// Started with the first tile that has a next one.
    rasterizer: Option<MaskRasterizer>,
    /// Whether no rasterizer could be started; layers are then rasterized when uploaded.
    unavailable: bool,
    /// Coverage buffers of uploaded layers, for later ones: a new buffer of this size costs a
    /// phone its page faults, more than a radial shape takes to draw.
    spare: Vec<Vec<u16>>,
}

/// The inputs of a tile's mask upload.
pub(super) struct MaskUpload<'a> {
    pub(super) pipeline: &'a RawGpuPipeline,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) masks: &'a MaskStack,
    pub(super) lens: Option<&'a Arc<LensGeometryMap>>,
    /// The photo's size.
    pub(super) full: [u32; 2],
    pub(super) clock: &'a ExportClock,
}

impl MaskAhead {
    /// Uploads the atlas layers of `region` a render of `params` reads
    /// ([`GpuParams::reads_mask_layer`]): those rasterized ahead for this region, the others
    /// rasterized now. Then starts rasterizing the same layers of `next`, the region of the
    /// tile uploaded after this one. Every layer holds what [`upload_mask_atlas`] would upload.
    pub(super) fn upload(
        &mut self,
        inputs: MaskUpload<'_>,
        params: &GpuParams,
        (region, extent): TileMaskRegion,
        next: Option<TileMaskRegion>,
    ) -> Result<()> {
        let MaskUpload {
            pipeline,
            queue,
            masks,
            lens,
            full,
            clock,
        } = inputs;
        let layers: Vec<usize> = (0..masks.masks.len().min(MAX_LOCAL_MASKS))
            .filter(|layer| params.reads_mask_layer(*layer))
            .collect();
        let ahead = clock.time("mask rasterization wait", || {
            self.rasterizer.as_mut().and_then(MaskRasterizer::take)
        });
        let mut ready = Vec::with_capacity(layers.len());
        if let Some(ahead) = ahead {
            for (layer, bits) in ahead.layers {
                if ahead.region == region && ahead.extent == extent && layers.contains(&layer) {
                    ready.push((layer, bits));
                } else {
                    self.spare.push(bits);
                }
            }
        }
        let missing: Vec<usize> = layers
            .iter()
            .copied()
            .filter(|layer| !ready.iter().any(|(ready, _)| ready == layer))
            .collect();
        if !missing.is_empty() {
            let rasterized = clock.time("mask rasterization", || {
                rasterize_layers(
                    masks,
                    &missing,
                    full,
                    region,
                    extent,
                    lens.map(Arc::as_ref),
                    &mut self.spare,
                )
            });
            ready.extend(rasterized);
        }
        let uploaded = clock.time("mask upload", || {
            ready.iter().try_for_each(|(layer, bits)| {
                pipeline
                    .update_mask_layer_region(queue, *layer, extent[0], extent[1], bits)
                    .with_context(|| format!("upload local-mask layer {}", layer + 1))
            })
        });
        self.spare.extend(ready.into_iter().map(|(_, bits)| bits));
        uploaded?;
        if let Some((region, extent)) = next.filter(|_| !layers.is_empty()) {
            self.start_next(masks, lens, full, region, extent, layers);
        }
        Ok(())
    }

    fn start_next(
        &mut self,
        masks: &MaskStack,
        lens: Option<&Arc<LensGeometryMap>>,
        full: [u32; 2],
        region: [u32; 4],
        extent: [u32; 2],
        layers: Vec<usize>,
    ) {
        if self.rasterizer.is_none() && !self.unavailable {
            // One copy for the export: the masks' images are shared, only their shapes and
            // dabs are copied.
            self.rasterizer = MaskRasterizer::start(Arc::new(masks.clone()), lens.cloned(), full);
            self.unavailable = self.rasterizer.is_none();
        }
        let Some(rasterizer) = self.rasterizer.as_mut() else {
            return;
        };
        let keep = self.spare.len().saturating_sub(layers.len());
        let buffers = self.spare.split_off(keep);
        if !rasterizer.send(MaskJob {
            region,
            extent,
            layers,
            buffers,
        }) {
            self.rasterizer = None;
            self.unavailable = true;
        }
    }
}

/// Rasterizes `layers` of `region` of `masks` at `extent`, into buffers taken from `spare`.
fn rasterize_layers(
    masks: &MaskStack,
    layers: &[usize],
    full: [u32; 2],
    region: [u32; 4],
    extent: [u32; 2],
    lens: Option<&LensGeometryMap>,
    spare: &mut Vec<Vec<u16>>,
) -> Vec<(usize, Vec<u16>)> {
    if layers.is_empty() {
        return Vec::new();
    }
    // Cropped once for every layer, which share its lens-corrected coordinates.
    let cropped = masks.region(region, full);
    layers
        .iter()
        .map(|&layer| {
            let mut bits = spare.pop().unwrap_or_default();
            cropped.rasterize_layer_f16_into(layer, extent, lens, &mut bits);
            (layer, bits)
        })
        .collect()
}
