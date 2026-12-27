//! Images the tiles of an export leave in one pass, kept so that later passes start from them
//! ([`StoredImage`]):
//!
//! - the scene the RAW stage (highlight reconstruction, demosaic, chromatic aberration, colour
//!   denoise, capture sharpening and Remove) leaves, kept from the tone prepass so no later pass
//!   runs that stage again;
//! - the creative pass's input (tone, detail, scene effects and the blurs, Lens Blur among them),
//!   kept from the Glow map prepass, which renders every tile's, so the final tiles start there.
//!
//! Each tile stores its core, and on the photo's edges the halo past them, into one canvas of
//! the photo and a halo around it. A final tile then reads its padded region from the canvas.
//! Where a tile reads its halo, the canvas holds what the tile owning that pixel computed rather
//! than what the tile itself would have computed. The two agree wherever a core pixel's result
//! depends on them: a halo pixel is computed exactly once the tile holds the pixels within the
//! supports of the stages before the stored image around it, and `required_export_tile_halo`
//! reserves those supports on top of the later stages'. Past the canvas (the overhang of the last
//! row and column of tiles) the texture keeps the previous tile's texels, which lie farther than
//! the halo from the core.
//!
//! The canvas is held in memory while the export's share of RAM has room for it, and otherwise,
//! where the export allows one, in a staging file beside the output: running the RAW stage again for every tile of every
//! later pass costs a phone or tablet far more (about 0.9 s for a 1344 px tile on a Lenovo Tab
//! M11's Mali-G52 MC2) than reading the tile's texels back from storage. A
//! `calibraw-export-scene-read` thread reads the next tile's texels from the file while the GPU
//! renders the current tile, so the export waits for storage only where it is slower than the GPU.
//! Likewise a `calibraw-export-scene-write` thread writes a tile's texels while the tone prepass
//! renders the next: on the export thread, the writes took about 2.4 s of a Pixel 7 Pro's 10.5 s
//! prepass, during which the paced prepass submitted no GPU work.

use super::*;
use crate::pipeline::{ExportTile, SceneRows, TileImage};
use std::cell::RefCell;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What a [`TileStore`] keeps of every tile.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StoredImage {
    RawStage,
    CreativeInput,
}

impl StoredImage {
    /// Its name in the diagnostics file.
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::RawStage => "RAW-stage scene",
            Self::CreativeInput => "creative input",
        }
    }

    /// What the export does without the store, in the same place.
    pub(super) const fn without(self) -> &'static str {
        match self {
            Self::RawStage => "later tiles compute the RAW stage again",
            Self::CreativeInput => "the final tiles render from the RAW-stage scene",
        }
    }

    /// The export clock's names for reading a tile back, waiting for the writes and uploading.
    pub(super) const fn clock_names(self) -> [&'static str; 3] {
        match self {
            Self::RawStage => [
                "kept scene readback",
                "kept scene write wait",
                "kept scene upload",
            ],
            Self::CreativeInput => [
                "kept creative input readback",
                "kept creative input write wait",
                "kept creative input upload",
            ],
        }
    }
}

/// One image of an export's tiles, in its texture's format.
pub(super) struct TileStore<'a> {
    stored: StoredImage,
    /// Where the pipeline holds that image of a tile.
    image: TileImage,
    texels: Canvas<'a>,
    /// Canvas pixel `(x, y)` is photo pixel `(x - halo, y - halo)`.
    width: u32,
    height: u32,
    halo: u32,
    photo: [u32; 2],
    texel_bytes: u32,
}

/// Where the canvas's texels are, row after row without padding.
enum Canvas<'a> {
    Memory {
        texels: Vec<u8>,
        _reservation: MemoryReservation<'a>,
    },
    // Fields drop in order: the write and the read end and the file is closed before the
    // staged file is removed.
    File {
        /// Writes the tiles the filling pass stores; `None` once their writes are finished
        /// ([`TileStore::finish_writes`]) or where no thread could be started, which then
        /// writes on the caller's.
        writer: Option<SceneWriter>,
        /// The read of the tile expected next, started when the previous tile was uploaded.
        next: RefCell<Option<RegionRead>>,
        file: Arc<fs::File>,
        _staged: StagedFile,
    },
}

/// Rows of the canvas file that hold a region of a tile.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileRegion {
    /// Offset of the region's first texel.
    offset: u64,
    /// Bytes from one row of the canvas to the next.
    stride: u64,
    row_bytes: usize,
    rows: u32,
}

impl FileRegion {
    /// Reads the region into `texels`, its rows without padding.
    fn read(self, file: &fs::File, texels: &mut Vec<u8>) -> std::io::Result<()> {
        texels.resize(self.row_bytes * self.rows as usize, 0);
        for (row, texels) in texels.chunks_exact_mut(self.row_bytes).enumerate() {
            read_exact_at(file, texels, self.offset + row as u64 * self.stride)?;
        }
        Ok(())
    }
}

/// A [`FileRegion`] being read on its own thread, into the buffer the previous tile's upload
/// released. Dropping it waits for the read, so the thread never outlives the staged file.
struct RegionRead {
    region: FileRegion,
    thread: Option<JoinHandle<std::io::Result<Vec<u8>>>>,
}

impl RegionRead {
    /// Starts reading `region` into `texels`; `None` when no thread can be started.
    fn start(file: &Arc<fs::File>, region: FileRegion, mut texels: Vec<u8>) -> Option<Self> {
        let file = Arc::clone(file);
        let thread = std::thread::Builder::new()
            .name("calibraw-export-scene-read".to_owned())
            .spawn(move || region.read(&file, &mut texels).map(|()| texels))
            .ok()?;
        Some(Self {
            region,
            thread: Some(thread),
        })
    }

    /// The region's texels, once read.
    fn finish(mut self) -> std::io::Result<Vec<u8>> {
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) | None => Err(std::io::Error::other("the staged scene read panicked")),
        }
    }
}

impl Drop for RegionRead {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The rows of one tile's owned region, copied for [`SceneWriter`].
#[derive(Default)]
struct TileWrite {
    /// The rows, one after another.
    texels: Vec<u8>,
    row_bytes: usize,
    /// The canvas offset of the first row.
    offset: u64,
    /// Bytes from one row of the canvas to the next.
    stride: u64,
}

/// Writes the canvas file's tiles on its own thread: a tile's rows are copied from its readback
/// and handed over whole, waiting while the previous tile is still written, so at most two
/// tiles' rows are held. Their buffers come back for later tiles: a new buffer of a tile's size
/// costs a phone its page faults. Dropping it waits for the write, so the thread never outlives
/// the staged file.
struct SceneWriter {
    tiles: Option<mpsc::SyncSender<TileWrite>>,
    spare: mpsc::Receiver<TileWrite>,
    /// The time the thread spent writing, or its first failure.
    thread: Option<JoinHandle<std::io::Result<Duration>>>,
}

impl SceneWriter {
    /// A writer to `file`; `None` when no thread can be started.
    fn start(file: &Arc<fs::File>) -> Option<Self> {
        let file = Arc::clone(file);
        let (tiles, received) = mpsc::sync_channel::<TileWrite>(0);
        let (returned, spare) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("calibraw-export-scene-write".to_owned())
            .spawn(move || {
                let mut writing = Duration::ZERO;
                for tile in received {
                    let started = Instant::now();
                    if tile.row_bytes > 0 {
                        for (row, texels) in (0u64..).zip(tile.texels.chunks_exact(tile.row_bytes))
                        {
                            write_all_at(&file, texels, tile.offset + row * tile.stride)?;
                        }
                    }
                    writing += started.elapsed();
                    // The store may already have finished with its spare buffers.
                    let _ = returned.send(tile);
                }
                Ok(writing)
            })
            .ok()?;
        Some(Self {
            tiles: Some(tiles),
            spare,
            thread: Some(thread),
        })
    }

    /// Copies `rows`, whose first goes to canvas offset `offset` and each next `stride` bytes
    /// later, and hands them to the thread. Fails with the thread's error once it has failed to
    /// write.
    fn send_tile(&mut self, offset: u64, stride: u64, rows: &SceneRows<'_>) -> Result<()> {
        let mut tile = self.spare.try_recv().unwrap_or_default();
        // A recycled buffer keeps its length, so a tile of the same size is not zeroed again.
        tile.texels.resize(rows.row_bytes() * rows.height(), 0);
        rows.copy_into(&mut tile.texels, rows.row_bytes())?;
        tile.row_bytes = rows.row_bytes();
        tile.offset = offset;
        tile.stride = stride;
        match self.tiles.as_ref().map(|tiles| tiles.send(tile)) {
            Some(Ok(())) => Ok(()),
            // The thread ended, which it does only on a failed write.
            _ => Err(self
                .finish()
                .err()
                .unwrap_or_else(|| std::io::Error::other("the staged scene writer ended"))
                .into()),
        }
    }

    /// Waits for every tile handed over to be written and returns the time spent writing.
    fn finish(&mut self) -> std::io::Result<Duration> {
        self.tiles = None;
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err(std::io::Error::other("the staged scene write panicked")),
            None => Err(std::io::Error::other(
                "the staged scene writes were finished",
            )),
        }
    }
}

impl Drop for SceneWriter {
    fn drop(&mut self) {
        self.tiles = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Share of the memory the system has available, as a divisor, a store may take: of what is
/// available at export start for the RAW-stage scene, and once the prepasses before it hold
/// theirs for the creative input. The first, with the export tile's sixteenth
/// (`MOBILE_EXPORT_AVAILABLE_MEMORY_DIVISOR`) and the packed masks' (`mask_ahead`), stays within a
/// quarter of it, which leaves the output raster and the previews room. A store's pages are
/// touched one tile at a time, so one admitted from total RAM alone grows towards its full size
/// near the end of the pass that fills it: a Redmi 24094RAD4G (PowerVR BXM-8-256) export with
/// such a store ended without an error 21 tiles into a 24-tile tone prepass.
const AVAILABLE_MEMORY_DIVISOR: u64 = 8;

/// A region of a tile: its origin in the tile's padded pixels and its extent.
#[derive(Clone, Copy)]
pub(super) struct TileRegion {
    pub(super) origin: [u32; 2],
    pub(super) extent: [u32; 2],
}

impl TileRegion {
    /// All of `tile`'s padded pixels.
    pub(super) fn whole(tile: ExportTile) -> Self {
        Self {
            origin: [0, 0],
            extent: [tile.padded_width, tile.padded_height],
        }
    }

    /// The pixels of `tile` within `reach` of `part`, a part of its core in photo pixels.
    pub(super) fn around(tile: ExportTile, part: NativeRect, reach: u32) -> Self {
        let axis = |local: u32, extent: u32, padded: u32| {
            let start = local.saturating_sub(reach);
            let end = local
                .saturating_add(extent)
                .saturating_add(reach)
                .min(padded);
            (start, end - start)
        };
        let (x, width) = axis(
            tile.local_core_x + (part.x - tile.core_x),
            part.width,
            tile.padded_width,
        );
        let (y, height) = axis(
            tile.local_core_y + (part.y - tile.core_y),
            part.height,
            tile.padded_height,
        );
        Self {
            origin: [x, y],
            extent: [width, height],
        }
    }

    /// Its `[x, y, width, height]` in the tile's padded pixels.
    pub(super) fn rect(self) -> [u32; 4] {
        let ([x, y], [width, height]) = (self.origin, self.extent);
        [x, y, width, height]
    }
}

impl<'a> TileStore<'a> {
    /// A store of `stored` for the tiles of `plan`, which `pipeline` holds in `image`: in memory
    /// if `memory` has room for it, it takes at most its share of the memory the system has
    /// `available` now ([`AVAILABLE_MEMORY_DIVISOR`]; unchecked where the platform does not
    /// report it) and the allocation succeeds, and otherwise in a staging file of `staging`, if
    /// given. `None` when neither can be had.
    pub(super) fn new(
        plan: &TilePlan,
        pipeline: &RawGpuPipeline,
        (stored, image): (StoredImage, TileImage),
        memory: &'a IntermediateMemory,
        available: Option<u64>,
        staging: Option<ExportOutput<'_>>,
    ) -> Option<Self> {
        const MIB: f64 = 1024.0 * 1024.0;
        let label = stored.label();
        let texel_bytes = pipeline.tile_image_texel_bytes(image);
        let halo = plan.spec.halo;
        let [width, height] = Self::canvas_size(plan)?;
        let bytes = Self::bytes(plan, texel_bytes)?;
        let megabytes = bytes as f64 / MIB;
        let fits_available = match available {
            Some(available) if bytes > Self::available_share(Some(available)) => {
                calibraw_core::diagnostics::record(format!(
                    "Export {label} ({megabytes:.1} MiB) exceeds 1/{AVAILABLE_MEMORY_DIVISOR} of the {:.0} MiB of system memory available",
                    available as f64 / MIB,
                ));
                false
            }
            _ => true,
        };
        let held = fits_available
            .then(|| memory.reserve(bytes))
            .flatten()
            .and_then(|reservation| {
                let texels = zeroed_bytes(usize::try_from(bytes).ok()?)?;
                Some(Canvas::Memory {
                    texels,
                    _reservation: reservation,
                })
            });
        let texels = match held {
            Some(held) => {
                calibraw_core::diagnostics::record(format!(
                    "Export {label} ({megabytes:.1} MiB) held in memory"
                ));
                held
            }
            None => match staged_canvas(staging?, bytes) {
                Ok(staged) => {
                    calibraw_core::diagnostics::record(format!(
                        "Export {label} ({megabytes:.1} MiB) staged beside the output"
                    ));
                    staged
                }
                Err(error) => {
                    calibraw_core::diagnostics::record(format!(
                        "Export {label} ({megabytes:.1} MiB) could not be staged: {error:#}"
                    ));
                    return None;
                }
            },
        };
        Some(Self {
            stored,
            image,
            texels,
            width,
            height,
            halo,
            photo: [plan.full_width, plan.full_height],
            texel_bytes,
        })
    }

    /// The most a store may take of the memory the system has `available`.
    fn available_share(available: Option<u64>) -> u64 {
        available.map_or(u64::MAX, |available| available / AVAILABLE_MEMORY_DIVISOR)
    }

    /// Whether a store of `bytes` would be held in memory now, if the allocation succeeds.
    pub(super) fn fits_memory(
        bytes: u64,
        memory: &IntermediateMemory,
        available: Option<u64>,
    ) -> bool {
        bytes <= Self::available_share(available) && bytes <= memory.available()
    }

    /// The pixels of the canvas for the tiles of `plan`.
    fn canvas_size(plan: &TilePlan) -> Option<[u32; 2]> {
        let margins = plan.spec.halo.checked_mul(2)?;
        Some([
            plan.full_width.checked_add(margins)?,
            plan.full_height.checked_add(margins)?,
        ])
    }

    /// The bytes a store for the tiles of `plan` holds with `texel_bytes` per texel.
    pub(super) fn bytes(plan: &TilePlan, texel_bytes: u32) -> Option<u64> {
        let [width, height] = Self::canvas_size(plan)?;
        u64::from(width)
            .checked_mul(u64::from(height))?
            .checked_mul(u64::from(texel_bytes))
    }

    pub(super) fn stored(&self) -> StoredImage {
        self.stored
    }

    pub(super) fn image(&self) -> TileImage {
        self.image
    }

    /// Bytes of one stored texel, in its texture's format.
    pub(super) fn texel_bytes(&self) -> u32 {
        self.texel_bytes
    }

    /// The part of `tile` the store keeps from it: its core, extended by the halo on the sides
    /// where the core meets the photo's edge.
    pub(super) fn owned_region(&self, tile: ExportTile) -> TileRegion {
        let axis = |core: u32, core_extent: u32, local_core: u32, photo: u32| {
            let start = if core == 0 {
                local_core - self.halo
            } else {
                local_core
            };
            let end = if core + core_extent >= photo {
                local_core + core_extent + self.halo
            } else {
                local_core + core_extent
            };
            (start, end - start)
        };
        let (x, width) = axis(
            tile.core_x,
            tile.core_width,
            tile.local_core_x,
            self.photo[0],
        );
        let (y, height) = axis(
            tile.core_y,
            tile.core_height,
            tile.local_core_y,
            self.photo[1],
        );
        TileRegion {
            origin: [x, y],
            extent: [width, height],
        }
    }

    /// Stores `rows`, `tile`'s owned region ([`Self::owned_region`]). A staged canvas writes
    /// them beside the next tile's work. Fails when the staging file cannot be written, which
    /// may surface only with a later tile or [`Self::finish_writes`].
    pub(super) fn store_tile(&mut self, tile: ExportTile, rows: &SceneRows<'_>) -> Result<()> {
        let region = self.owned_region(tile);
        let [x, y] = self.canvas_position(tile, region.origin);
        let start = self.texel_offset(x, y);
        let stride = self.width as usize * self.texel_bytes as usize;
        match &mut self.texels {
            Canvas::Memory { texels: canvas, .. } => rows.copy_into(&mut canvas[start..], stride),
            Canvas::File {
                writer: Some(writer),
                ..
            } => writer.send_tile(start as u64, stride as u64, rows),
            Canvas::File { file, .. } => {
                for row in 0..rows.height() {
                    write_all_at(file, rows.row(row), (start + row * stride) as u64)?;
                }
                Ok(())
            }
        }
    }

    /// Waits until every stored tile is written, before the first is read. Returns the time a
    /// staged canvas's thread spent writing them.
    pub(super) fn finish_writes(&mut self) -> std::io::Result<Option<Duration>> {
        match &mut self.texels {
            Canvas::File { writer, .. } => {
                writer.take().map(|mut writer| writer.finish()).transpose()
            }
            Canvas::Memory { .. } => Ok(None),
        }
    }

    /// Writes a tile's region, as far as the canvas reaches, into the image's texture of
    /// `pipeline`. `next` is what is expected to be written after it: a staged canvas starts
    /// reading its texels now, beside this tile's GPU work.
    pub(super) fn write_tile(
        &self,
        pipeline: &RawGpuPipeline,
        queue: &wgpu::Queue,
        (tile, region): (ExportTile, TileRegion),
        next: Option<(ExportTile, TileRegion)>,
    ) -> Result<()> {
        let ([x, y], extent) = self.canvas_region(tile, region);
        match &self.texels {
            Canvas::Memory { texels, .. } => pipeline.write_tile_image(
                queue,
                self.image,
                &texels[self.texel_offset(x, y)..],
                self.width * self.texel_bytes,
                region.origin,
                extent,
            ),
            Canvas::File {
                next: pending,
                file,
                ..
            } => {
                let rows = self.file_region(tile, region);
                let texels = match pending.borrow_mut().take() {
                    Some(read) if read.region == rows => read.finish(),
                    // A read of another tile ends here, as it is dropped.
                    _ => {
                        let mut texels = Vec::new();
                        rows.read(file, &mut texels).map(|()| texels)
                    }
                }
                .with_context(|| format!("read the staged export {}", self.stored.label()))?;
                pipeline.write_tile_image(
                    queue,
                    self.image,
                    &texels,
                    extent[0] * self.texel_bytes,
                    region.origin,
                    extent,
                )?;
                // `write_tile_image` copied the texels, so their buffer takes the next read.
                *pending.borrow_mut() = next.and_then(|(tile, region)| {
                    RegionRead::start(file, self.file_region(tile, region), texels)
                });
                Ok(())
            }
        }
    }

    /// The canvas position and extent of `region` of `tile`, as far as the canvas reaches.
    fn canvas_region(&self, tile: ExportTile, region: TileRegion) -> ([u32; 2], [u32; 2]) {
        let [x, y] = self.canvas_position(tile, region.origin);
        let extent = [
            region.extent[0].min(self.width - x),
            region.extent[1].min(self.height - y),
        ];
        ([x, y], extent)
    }

    /// Where a staged canvas holds `region` of `tile`.
    fn file_region(&self, tile: ExportTile, region: TileRegion) -> FileRegion {
        let ([x, y], [width, height]) = self.canvas_region(tile, region);
        FileRegion {
            offset: self.texel_offset(x, y) as u64,
            stride: u64::from(self.width) * u64::from(self.texel_bytes),
            row_bytes: width as usize * self.texel_bytes as usize,
            rows: height,
        }
    }

    /// The canvas position of the pixel at `local` in `tile`'s padded pixels. Tiles start at
    /// most a halo before the photo, which is where the canvas starts.
    fn canvas_position(&self, tile: ExportTile, local: [u32; 2]) -> [u32; 2] {
        let halo = i64::from(self.halo);
        let axis = |origin: i32, local: u32| (i64::from(origin) + halo + i64::from(local)) as u32;
        [
            axis(tile.global_origin_x, local[0]),
            axis(tile.global_origin_y, local[1]),
        ]
    }

    fn texel_offset(&self, x: u32, y: u32) -> usize {
        (y as usize * self.width as usize + x as usize) * self.texel_bytes as usize
    }
}

/// A canvas of `bytes` in a new staging file of `output`. The file is sized up front, so a
/// read past what a tile stored finds zeros, as in memory; on most file systems it takes
/// storage only as tiles store their texels.
fn staged_canvas<'a>(output: ExportOutput<'_>, bytes: u64) -> Result<Canvas<'a>> {
    let staged = StagedFile::for_output(output)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(staged.path())
        .with_context(|| format!("create {}", staged.path().display()))?;
    file.set_len(bytes)
        .with_context(|| format!("size {}", staged.path().display()))?;
    let file = Arc::new(file);
    Ok(Canvas::File {
        writer: SceneWriter::start(&file),
        next: RefCell::new(None),
        file,
        _staged: staged,
    })
}

#[cfg(unix)]
fn write_all_at(file: &fs::File, data: &[u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, data, offset)
}

#[cfg(unix)]
fn read_exact_at(file: &fs::File, data: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, data, offset)
}

#[cfg(windows)]
fn write_all_at(file: &fs::File, mut data: &[u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !data.is_empty() {
        match file.seek_write(data, offset)? {
            0 => return Err(std::io::ErrorKind::WriteZero.into()),
            written => {
                data = &data[written..];
                offset += written as u64;
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn read_exact_at(file: &fs::File, mut data: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !data.is_empty() {
        match file.seek_read(data, offset)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            read => {
                data = &mut std::mem::take(&mut data)[read..];
                offset += read as u64;
            }
        }
    }
    Ok(())
}

/// `len` zeroed bytes, or `None` when the allocation fails. A large zeroed allocation comes from
/// the system as untouched pages, so unlike zeroing a reserved `Vec` it costs nothing until a
/// tile stores its texels there. Every texel a tile reads is stored by its owner first.
fn zeroed_bytes(len: usize) -> Option<Vec<u8>> {
    if len == 0 {
        return Some(Vec::new());
    }
    let layout = std::alloc::Layout::array::<u8>(len).ok()?;
    // SAFETY: `layout` has a non-zero size. A non-null result points to `len` zeroed, so
    // initialised, bytes from the global allocator with the alignment of `u8`, which is the
    // allocation a `Vec<u8>` of capacity `len` owns and frees.
    unsafe {
        let pointer = std::alloc::alloc_zeroed(layout);
        if pointer.is_null() {
            return None;
        }
        Some(Vec::from_raw_parts(pointer, len, len))
    }
}
