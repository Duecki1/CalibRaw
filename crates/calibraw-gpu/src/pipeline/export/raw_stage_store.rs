//! The scene the RAW stage (highlight reconstruction, demosaic, chromatic aberration, colour
//! denoise, capture sharpening and Remove) leaves for every tile of an export, kept from the
//! tone prepass so the final pass does not run that stage again.
//!
//! Each tile stores its core, and on the photo's edges the halo past them, into one canvas of
//! the photo and a halo around it. A final tile then reads its padded region from the canvas.
//! Where a tile reads its halo, the canvas holds what the tile owning that pixel computed rather
//! than what the tile itself would have computed. The two agree wherever a core pixel's result
//! depends on them: a halo pixel is computed exactly once the tile holds the raw samples within
//! the RAW stage's supports around it, and `required_export_tile_halo` reserves those supports
//! on top of the later stages'. Past the canvas (the overhang of the last row and column of
//! tiles) the scene texture keeps the previous tile's texels, which lie farther than the halo
//! from the core.
//!
//! The canvas is held in memory while the export's share of RAM has room for it, and otherwise
//! in a staging file beside the output: running the RAW stage again for every tile of every
//! later pass costs a phone or tablet far more (about 0.9 s for a 1344 px tile on a Lenovo Tab
//! M11's Mali-G52 MC2) than reading the tile's texels back from storage. A
//! `calibraw-export-scene-read` thread reads the next tile's texels from the file while the GPU
//! renders the current tile, so the export waits for storage only where it is slower than the GPU.

use super::*;
use crate::pipeline::ExportTile;
use std::cell::RefCell;
use std::thread::JoinHandle;

/// The RAW stage's scene of an export's tiles, in the scene texture's format.
pub(super) struct RawStageStore<'a> {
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
    // Fields drop in order: the read ends and the file is closed before the staged file is
    // removed.
    File {
        /// The read of the tile expected next, started when the previous tile was uploaded.
        next: RefCell<Option<RegionRead>>,
        file: Arc<fs::File>,
        _staged: StagedFile,
    },
}

/// Rows of the canvas file that hold a tile's padded region.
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

/// Share of the memory the system has available at export start, as a divisor, the store may
/// take. With the export tile's sixteenth (`MOBILE_EXPORT_AVAILABLE_MEMORY_DIVISOR`) it leaves
/// the output raster and the previews room within about a quarter of it. The store's pages are
/// touched one tile at a time during the tone prepass, so a store admitted from total RAM alone
/// grows towards its full size near the prepass's end: a Redmi 24094RAD4G (PowerVR BXM-8-256)
/// export with such a store ended without an error 21 tiles into a 24-tile tone prepass.
const AVAILABLE_MEMORY_DIVISOR: u64 = 8;

/// A region of a tile: its origin in the tile's padded pixels and its extent.
#[derive(Clone, Copy)]
pub(super) struct TileRegion {
    pub(super) origin: [u32; 2],
    pub(super) extent: [u32; 2],
}

impl<'a> RawStageStore<'a> {
    /// A store for the tiles of `plan` with `texel_bytes` per texel: in memory if `memory` has
    /// room for it, it takes at most its share of the memory the system has available now
    /// ([`AVAILABLE_MEMORY_DIVISOR`]; unchecked where the platform does not report it) and the
    /// allocation succeeds, and otherwise in a staging file of `output`. `None` when neither
    /// can be had.
    pub(super) fn new(
        plan: &TilePlan,
        texel_bytes: u32,
        memory: &'a IntermediateMemory,
        available: Option<u64>,
        output: ExportOutput<'_>,
    ) -> Option<Self> {
        const MIB: f64 = 1024.0 * 1024.0;
        let halo = plan.spec.halo;
        let width = plan.full_width.checked_add(halo.checked_mul(2)?)?;
        let height = plan.full_height.checked_add(halo.checked_mul(2)?)?;
        let bytes = u64::from(width)
            .checked_mul(u64::from(height))?
            .checked_mul(u64::from(texel_bytes))?;
        let megabytes = bytes as f64 / MIB;
        let fits_available = match available {
            Some(available) if bytes > available / AVAILABLE_MEMORY_DIVISOR => {
                calibraw_core::diagnostics::record(format!(
                    "Export RAW-stage scene ({megabytes:.1} MiB) exceeds 1/{AVAILABLE_MEMORY_DIVISOR} of the {:.0} MiB of system memory available",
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
                    "Export RAW-stage scene ({megabytes:.1} MiB) held in memory"
                ));
                held
            }
            None => match staged_canvas(output, bytes) {
                Ok(staged) => {
                    calibraw_core::diagnostics::record(format!(
                        "Export RAW-stage scene ({megabytes:.1} MiB) staged beside the output"
                    ));
                    staged
                }
                Err(error) => {
                    calibraw_core::diagnostics::record(format!(
                        "Export RAW-stage scene ({megabytes:.1} MiB) could not be staged: {error:#}"
                    ));
                    return None;
                }
            },
        };
        Some(Self {
            texels,
            width,
            height,
            halo,
            photo: [plan.full_width, plan.full_height],
            texel_bytes,
        })
    }

    /// Bytes of one stored texel, in the scene texture's format.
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

    /// Stores row `row` of `tile`'s owned region ([`Self::owned_region`]). Fails only when the
    /// staging file cannot be written.
    pub(super) fn store_row(
        &mut self,
        tile: ExportTile,
        row: u32,
        texels: &[u8],
    ) -> std::io::Result<()> {
        let region = self.owned_region(tile);
        let [x, y] = self.canvas_position(tile, region.origin);
        let start = self.texel_offset(x, y + row);
        match &mut self.texels {
            Canvas::Memory { texels: canvas, .. } => {
                canvas[start..start + texels.len()].copy_from_slice(texels);
                Ok(())
            }
            Canvas::File { file, .. } => write_all_at(file, texels, start as u64),
        }
    }

    /// Writes `tile`'s padded region, as far as the canvas reaches, into the scene texture of
    /// `pipeline`. `next` is the tile expected to be written after it: a staged canvas starts
    /// reading its texels now, beside this tile's GPU work.
    pub(super) fn write_tile(
        &self,
        pipeline: &RawGpuPipeline,
        queue: &wgpu::Queue,
        tile: ExportTile,
        next: Option<ExportTile>,
    ) -> Result<()> {
        let ([x, y], extent) = self.padded_region(tile);
        match &self.texels {
            Canvas::Memory { texels, .. } => pipeline.write_scene_region(
                queue,
                &texels[self.texel_offset(x, y)..],
                self.width * self.texel_bytes,
                [0, 0],
                extent,
            ),
            Canvas::File {
                next: pending,
                file,
                ..
            } => {
                let region = self.file_region(tile);
                let texels = match pending.borrow_mut().take() {
                    Some(read) if read.region == region => read.finish(),
                    // A read of another tile ends here, as it is dropped.
                    _ => {
                        let mut texels = Vec::new();
                        region.read(file, &mut texels).map(|()| texels)
                    }
                }
                .context("read the staged export RAW-stage scene")?;
                pipeline.write_scene_region(
                    queue,
                    &texels,
                    extent[0] * self.texel_bytes,
                    [0, 0],
                    extent,
                )?;
                // `write_scene_region` copied the texels, so their buffer takes the next read.
                *pending.borrow_mut() =
                    next.and_then(|next| RegionRead::start(file, self.file_region(next), texels));
                Ok(())
            }
        }
    }

    /// The canvas position and extent of `tile`'s padded region, as far as the canvas reaches.
    fn padded_region(&self, tile: ExportTile) -> ([u32; 2], [u32; 2]) {
        let [x, y] = self.canvas_position(tile, [0, 0]);
        let extent = [
            tile.padded_width.min(self.width - x),
            tile.padded_height.min(self.height - y),
        ];
        ([x, y], extent)
    }

    /// Where a staged canvas holds `tile`'s padded region.
    fn file_region(&self, tile: ExportTile) -> FileRegion {
        let ([x, y], [width, height]) = self.padded_region(tile);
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
    Ok(Canvas::File {
        next: RefCell::new(None),
        file: Arc::new(file),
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
