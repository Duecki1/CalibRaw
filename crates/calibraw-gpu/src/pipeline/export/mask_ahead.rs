//! The local masks of an export's tiles, rasterized ahead of the GPU and kept between passes.
//!
//! Every pass that renders tiles after the tone prepass (the Lens Blur and Glow map prepasses
//! and the final tiles) uploads each tile's mask layers to the atlas. Rasterizing them
//! (lens-corrected shapes, brush dabs, feathers and the guided filters of range masks) is CPU
//! work that can take longer than the GPU's on the same tile, and it gives the same layers in
//! every pass. A `calibraw-export-mask-raster` thread therefore starts on the tiles while the
//! export still compiles its programs and measures the photo's tones, and keeps each tile's
//! layers packed ([`PackedLayer`]) until the last pass that reads them. The pass itself has the
//! thread unpack the next tile's layers while the export thread renders the current one.
//!
//! The packed layers stay within a share of the export's RAM allowance ([`MaskBudget`]). Tiles
//! that do not fit are rasterized one tile ahead in every pass. The thread lives as long as the
//! export, so its coverage buffers are reused from tile to tile (`raster_buffers`).

use super::*;
use std::collections::{HashMap, VecDeque};
use std::thread::JoinHandle;

/// Share of the memory the system has available at export start, as a divisor, the packed layers
/// may take. With the RAW-stage scene's eighth and the export tile's sixteenth it stays within
/// a quarter of it (`raw_stage_store`).
const AVAILABLE_MEMORY_DIVISOR: u64 = 16;

/// Values of a [`PackedLayer`] stored as one where they are equal.
const RUN_VALUES: usize = 64;

/// The binary16 coverage of an atlas layer, with each run of [`RUN_VALUES`] equal values stored
/// once. Most of a mask is fully inside or outside it.
struct PackedLayer {
    len: usize,
    /// For each run, [`Self::UNIFORM`] and its value, or its place among the runs in `values`.
    runs: Vec<u32>,
    /// The values of the runs that hold different ones.
    values: Vec<u16>,
}

impl PackedLayer {
    const UNIFORM: u32 = 1 << 31;

    fn pack(bits: &[u16]) -> Self {
        let mut runs = Vec::with_capacity(bits.len().div_ceil(RUN_VALUES));
        let mut values = Vec::new();
        for run in bits.chunks(RUN_VALUES) {
            let first = run[0];
            // Without an early exit, so the comparison is vectorized.
            let difference = run.iter().fold(0, |all, value| all | (value ^ first));
            if difference == 0 {
                runs.push(Self::UNIFORM | u32::from(first));
            } else {
                // Only the layer's last run can be shorter, so every place is a whole number
                // of runs.
                runs.push((values.len() / RUN_VALUES) as u32);
                values.extend_from_slice(run);
            }
        }
        values.shrink_to_fit();
        Self {
            len: bits.len(),
            runs,
            values,
        }
    }

    /// Writes the layer to `bits`, whose allocation is reused.
    fn unpack_into(&self, bits: &mut Vec<u16>) {
        bits.resize(self.len, 0);
        for (run, &packed) in bits.chunks_mut(RUN_VALUES).zip(&self.runs) {
            if packed & Self::UNIFORM != 0 {
                run.fill(packed as u16);
            } else {
                let start = packed as usize * RUN_VALUES;
                run.copy_from_slice(&self.values[start..start + run.len()]);
            }
        }
    }

    fn bytes(&self) -> u64 {
        (std::mem::size_of_val(&self.runs[..]) + std::mem::size_of_val(&self.values[..])) as u64
    }
}

/// The mask region a tile reads and its extent in the atlas, `(region, extent)`.
pub(super) type TileMaskRegion = ([u32; 4], [u32; 2]);

/// The RAM an export's packed layers may take, reserved from its [`IntermediateMemory`].
pub(super) struct MaskBudget<'a> {
    reservation: Option<MemoryReservation<'a>>,
}

impl<'a> MaskBudget<'a> {
    /// The part of `memory` left once `others` bytes are set aside for a later intermediate, and
    /// at most a share of the memory the system has `available`
    /// ([`AVAILABLE_MEMORY_DIVISOR`]; unchecked where the platform does not report it).
    pub(super) fn new(
        memory: &'a IntermediateMemory,
        others: u64,
        available: Option<u64>,
        tiles: &TileMaskPlan,
    ) -> Self {
        let share = available.map_or(u64::MAX, |available| available / AVAILABLE_MEMORY_DIVISOR);
        let room = memory.available().saturating_sub(others);
        let wanted = tiles.unpacked_bytes().min(share).min(room);
        Self {
            reservation: memory.reserve(wanted),
        }
    }

    pub(super) fn bytes(&self) -> u64 {
        self.reservation
            .as_ref()
            .map_or(0, MemoryReservation::bytes)
    }
}

/// The mask regions of an export's tiles and how often its passes read them.
pub(super) struct TileMaskPlan {
    /// The atlas layers every tile reads ([`GpuParams::reads_mask_layer`]).
    pub(super) layers: Vec<usize>,
    /// Each tile's region.
    pub(super) regions: Vec<TileMaskRegion>,
    /// Passes that read each tile's layers.
    pub(super) reads: Vec<u32>,
}

impl TileMaskPlan {
    /// The bytes of every tile's layers, unpacked.
    fn unpacked_bytes(&self) -> u64 {
        self.regions
            .iter()
            .zip(&self.reads)
            .filter(|(_, reads)| **reads > 0)
            .map(|((_, [width, height]), _)| u64::from(*width) * u64::from(*height) * 2)
            .sum::<u64>()
            * self.layers.len() as u64
    }
}

/// The atlas layers of one tile, ready to upload.
struct ReadyTile {
    index: usize,
    /// Each layer's index and binary16 coverage.
    layers: Vec<(usize, Vec<u16>)>,
}

/// A tile to make ready, with buffers for its layers.
struct TileRequest {
    index: usize,
    buffers: Vec<Vec<u16>>,
}

/// What the raster thread works on.
struct MaskRasters {
    masks: Arc<MaskStack>,
    lens: Option<Arc<LensGeometryMap>>,
    /// The photo's size.
    full: [u32; 2],
    plan: TileMaskPlan,
    /// Bytes the packed layers may still take.
    room: u64,
    packed: HashMap<usize, Vec<PackedLayer>>,
    /// The tile rasterized ahead that did not fit, with its layers.
    unpacked: Option<(usize, Vec<Vec<u16>>)>,
}

impl MaskRasters {
    /// Rasterizes the layers of tile `index`, into buffers taken from `spare`.
    fn rasterize(&self, index: usize, spare: &mut Vec<Vec<u16>>) -> Vec<Vec<u16>> {
        let (region, extent) = self.plan.regions[index];
        rasterize_layers(
            &self.masks,
            &self.plan.layers,
            self.full,
            region,
            extent,
            self.lens.as_deref(),
            spare,
        )
    }

    /// Keeps `layers`, tile `index`'s, packed. Returns whether they fit.
    fn keep(&mut self, index: usize, layers: &[Vec<u16>]) -> bool {
        let packed: Vec<_> = layers
            .par_iter()
            .map(|bits| PackedLayer::pack(bits))
            .collect();
        let bytes = packed.iter().map(PackedLayer::bytes).sum();
        let Some(room) = self.room.checked_sub(bytes) else {
            return false;
        };
        self.room = room;
        self.packed.insert(index, packed);
        true
    }

    /// The layers of the requested tile for one pass, which are kept while later passes read
    /// them.
    fn ready(&mut self, request: TileRequest) -> ReadyTile {
        let TileRequest { index, mut buffers } = request;
        let reads = &mut self.plan.reads[index];
        *reads = reads.saturating_sub(1);
        let again = *reads > 0;
        let layers = if let Some(packed) = self.packed.get(&index) {
            buffers.resize_with(packed.len(), Vec::new);
            buffers
                .par_iter_mut()
                .zip(packed)
                .for_each(|(bits, layer)| layer.unpack_into(bits));
            buffers
        } else {
            let layers = match self.unpacked.take() {
                Some((ahead, layers)) if ahead == index => layers,
                _ => self.rasterize(index, &mut buffers),
            };
            if again {
                self.keep(index, &layers);
            }
            layers
        };
        if !again {
            if let Some(packed) = self.packed.remove(&index) {
                self.room += packed.iter().map(PackedLayer::bytes).sum::<u64>();
            }
        }
        ReadyTile {
            index,
            layers: self.plan.layers.iter().copied().zip(layers).collect(),
        }
    }

    /// Answers requests in order until their sender drops. Between them it rasterizes the tiles
    /// the export has not asked for yet, for as long as they fit.
    fn run(mut self, requests: &mpsc::Receiver<TileRequest>, ready: &mpsc::Sender<ReadyTile>) {
        let mut upcoming: VecDeque<usize> = (0..self.plan.reads.len())
            .filter(|&index| self.plan.reads[index] > 0)
            .collect();
        let mut spare = Vec::new();
        loop {
            let request = if upcoming.is_empty() {
                requests.recv().ok()
            } else {
                match requests.try_recv() {
                    Ok(request) => Some(request),
                    Err(mpsc::TryRecvError::Disconnected) => None,
                    Err(mpsc::TryRecvError::Empty) => {
                        if let Some(index) = upcoming.pop_front() {
                            if !self.packed.contains_key(&index) && self.plan.reads[index] > 0 {
                                let layers = self.rasterize(index, &mut spare);
                                if self.keep(index, &layers) {
                                    spare = layers;
                                } else {
                                    self.unpacked = Some((index, layers));
                                    upcoming.clear();
                                }
                            }
                        }
                        continue;
                    }
                }
            };
            let Some(request) = request else {
                return;
            };
            // A tile asked for before its turn needs no work ahead.
            upcoming.retain(|&index| index != request.index);
            if ready.send(self.ready(request)).is_err() {
                return;
            }
        }
    }
}

/// The raster thread. Dropping it waits for the tile it is working on.
struct MaskRasterizer {
    requests: Option<mpsc::Sender<TileRequest>>,
    ready: mpsc::Receiver<ReadyTile>,
    /// The tile asked for whose layers have not been received.
    pending: Option<usize>,
    thread: Option<JoinHandle<()>>,
}

impl MaskRasterizer {
    /// Starts rasterizing `rasters`; `None` when no thread can be started.
    fn start(rasters: MaskRasters) -> Option<Self> {
        let (requests, received) = mpsc::channel();
        let (finished, ready) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("calibraw-export-mask-raster".to_owned())
            .spawn(move || rasters.run(&received, &finished))
            .ok()?;
        Some(Self {
            requests: Some(requests),
            ready,
            pending: None,
            thread: Some(thread),
        })
    }

    fn request(&mut self, request: TileRequest) {
        let index = request.index;
        self.pending = self
            .requests
            .as_ref()
            .is_some_and(|requests| requests.send(request).is_ok())
            .then_some(index);
    }

    /// The layers of tile `index`: those asked for ahead, or asked for now. `None` once the
    /// thread has ended.
    fn take(&mut self, index: usize, spare: &mut Vec<Vec<u16>>) -> Option<ReadyTile> {
        loop {
            if self.pending.is_none() {
                self.request(TileRequest {
                    index,
                    buffers: std::mem::take(spare),
                });
            }
            self.pending.take()?;
            let ready = self.ready.recv().ok()?;
            if ready.index == index {
                return Some(ready);
            }
            // Another tile was expected next.
            spare.extend(ready.layers.into_iter().map(|(_, bits)| bits));
        }
    }
}

impl Drop for MaskRasterizer {
    fn drop(&mut self) {
        self.requests = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The mask uploads of an export.
#[derive(Default)]
pub(super) struct MaskAhead {
    /// `None` for an edit whose masks no tile reads, and where no thread could be started;
    /// layers are then rasterized when uploaded.
    rasterizer: Option<MaskRasterizer>,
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
    /// Starts rasterizing the tiles of `plan` in a `full`-sized photo, keeping as many as fit in
    /// `room` bytes, which a [`MaskBudget`] holds for as long.
    pub(super) fn start(
        masks: &MaskStack,
        lens: Option<&Arc<LensGeometryMap>>,
        full: [u32; 2],
        plan: TileMaskPlan,
        room: u64,
    ) -> Self {
        if plan.layers.is_empty() {
            return Self::default();
        }
        let rasterizer = MaskRasterizer::start(MaskRasters {
            // One copy for the export: the masks' images are shared, only their shapes and
            // dabs are copied.
            masks: Arc::new(masks.clone()),
            lens: lens.cloned(),
            full,
            plan,
            room,
            packed: HashMap::new(),
            unpacked: None,
        });
        Self {
            rasterizer,
            spare: Vec::new(),
        }
    }

    /// Uploads the atlas layers of tile `index`, at `region`, a render of `params` reads
    /// ([`GpuParams::reads_mask_layer`]), then has those of `next`, the tile uploaded after this
    /// one, made ready. Every layer holds what rasterizing it for this tile alone gives.
    pub(super) fn upload(
        &mut self,
        inputs: MaskUpload<'_>,
        params: &GpuParams,
        index: usize,
        (region, extent): TileMaskRegion,
        next: Option<usize>,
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
        if layers.is_empty() {
            return Ok(());
        }
        let values = extent[0] as usize * extent[1] as usize;
        let ahead = clock.time("mask rasterization wait", || {
            self.rasterizer
                .as_mut()
                .and_then(|rasterizer| rasterizer.take(index, &mut self.spare))
        });
        let mut ready = Vec::with_capacity(layers.len());
        for (layer, bits) in ahead.into_iter().flat_map(|tile| tile.layers) {
            if bits.len() == values && layers.contains(&layer) {
                ready.push((layer, bits));
            } else {
                self.spare.push(bits);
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
            ready.extend(missing.into_iter().zip(rasterized));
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
        if let (Some(rasterizer), Some(index)) = (self.rasterizer.as_mut(), next) {
            rasterizer.request(TileRequest {
                index,
                buffers: std::mem::take(&mut self.spare),
            });
        }
        Ok(())
    }
}

/// Rasterizes `layers` of `region` of `masks` at `extent`, in their order, into buffers taken
/// from `spare`.
fn rasterize_layers(
    masks: &MaskStack,
    layers: &[usize],
    full: [u32; 2],
    region: [u32; 4],
    extent: [u32; 2],
    lens: Option<&LensGeometryMap>,
    spare: &mut Vec<Vec<u16>>,
) -> Vec<Vec<u16>> {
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
            bits
        })
        .collect()
}
