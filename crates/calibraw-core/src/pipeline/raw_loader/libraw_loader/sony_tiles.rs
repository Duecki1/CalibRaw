//! Sony's lossless compressed RAWs, decoded on every core.
//!
//! The ILCE-1 and later cameras store the sensor as 512 px tiles, each a lossless JPEG of its
//! own: a frame of half the tile's edge with four components, the photosites of a 2x2 CFA cell.
//! LibRaw decodes them one after another (`LibRaw::sony_ljpeg_load_raw` in
//! src/decoders/decoders_libraw_dcrdefs.cpp), which takes most of the time a 33 MP photo needs to
//! open. Here Rawler's lossless JPEG decompressor decodes them in parallel into the samples LibRaw
//! would have written; LibRaw still supplies everything else.
//!
//! LibRaw's `unpack` only does two more things after its decoder: it measures the black level of
//! masked photosites, which these cameras have none of, and moves the black level all channels
//! share from `cblack` to `black`, whose sum is what `black_levels` reads. A file that differs in
//! any way from the layout above is left to LibRaw.

use super::super::rawler_loader::{
    guarded, ljpeg_has_restart_interval, TIFF_COMPRESSION_LOSSLESS_JPEG,
};
use super::*;
use crate::pipeline::scratch_pool::ScratchPool;
use rawler::decompressors::ljpeg::LjpegDecompressor;
use rawler::formats::tiff::reader::TiffReader;
use rawler::formats::tiff::{Entry, GenericTiffReader, Value, IFD};
use rawler::rawsource::RawSource;
use rawler::tags::TiffCommonTag;

/// TIFF's old-style JPEG code, which LibRaw also accepts for Sony's lossless tiles
/// (`tiff_compress == 6` in src/metadata/tiff.cpp).
const TIFF_COMPRESSION_OLD_JPEG: usize = 6;

/// Components of a tile's JPEG frame: a 2x2 cell of the CFA, row by row.
const CELL_COMPONENTS: usize = 4;

/// The tiles of the sensor image in the file.
struct SensorTiles<'a> {
    /// Edges of a tile in photosites, both even.
    tile_width: usize,
    tile_height: usize,
    /// Each tile's JPEG stream, row by row of tiles.
    streams: Vec<&'a [u8]>,
}

/// Decodes the sensor of the RAW at `path`, open in `ctx`, when LibRaw would use its decoder of
/// Sony's lossless tiles: `raw_height` rows of `raw_width` samples. `None` for every other file,
/// and where the file is not laid out as expected, which LibRaw then decodes.
pub(super) fn decode(ctx: &LibRawContext, path: &Path) -> Option<Vec<u16>> {
    let sizes = &ctx.data().rawdata.sizes;
    let unmasked = sizes.mask.iter().flatten().all(|edge| *edge == 0);
    if decoder_name(ctx) != Some(c"sony_ljpeg_load_raw()") || !unmasked {
        return None;
    }
    let dimensions = [usize::from(sizes.raw_width), usize::from(sizes.raw_height)];
    guarded(|| {
        // Only this reads the file; the tiles are decoded outside the gate.
        let source = crate::serialized_reads::run(|| RawSource::new(path))?;
        decode_tiles(&sensor_tiles(&source, dimensions)?, dimensions)
    })
    .inspect_err(|error| {
        crate::diagnostics::record(format!(
            "Sony lossless tiles are left to LibRaw's decoder: {error:#}"
        ));
    })
    .ok()
}

/// Finds the tiles of the one sensor image of `dimensions` in `source`.
fn sensor_tiles(source: &RawSource, dimensions: [usize; 2]) -> Result<SensorTiles<'_>> {
    let tiff = GenericTiffReader::new(&mut source.reader(), 0, 0, None, &[])?;
    let images = tiff.find_ifds_with_filter(|ifd| {
        [
            number(ifd, TiffCommonTag::ImageWidth),
            number(ifd, TiffCommonTag::ImageLength),
        ] == dimensions.map(Some)
            && ifd.get_entry(TiffCommonTag::TileOffsets).is_some()
    });
    let [image] = images[..] else {
        anyhow::bail!("{} tiled images of the sensor's size", images.len());
    };
    anyhow::ensure!(
        matches!(
            number(image, TiffCommonTag::Compression),
            Some(TIFF_COMPRESSION_OLD_JPEG | TIFF_COMPRESSION_LOSSLESS_JPEG)
        ) && number(image, TiffCommonTag::SamplesPerPixel) == Some(1),
        "the sensor image is not lossless JPEG of one sample per photosite"
    );
    let [tile_width, tile_height] = [TiffCommonTag::TileWidth, TiffCommonTag::TileLength]
        .map(|tag| number(image, tag).unwrap_or(0));
    let even = |value: usize| value > 0 && value.is_multiple_of(2);
    let [width, height] = dimensions;
    anyhow::ensure!(
        [tile_width, tile_height, width, height]
            .into_iter()
            .all(even)
            // Bounds the memory a malformed file can ask for.
            && tile_width <= width
            && tile_height <= height,
        "tiles of {tile_width}x{tile_height} in a {width}x{height} sensor"
    );
    let (offsets, lengths) = (
        longs(image, TiffCommonTag::TileOffsets)?,
        longs(image, TiffCommonTag::TileByteCounts)?,
    );
    let tiles = width.div_ceil(tile_width) * height.div_ceil(tile_height);
    anyhow::ensure!(
        offsets.len() == tiles && lengths.len() == tiles,
        "{} offsets and {} lengths for {tiles} tiles",
        offsets.len(),
        lengths.len()
    );
    let streams = offsets
        .iter()
        .zip(lengths)
        .map(|(offset, length)| source.subview(u64::from(*offset), u64::from(*length)))
        .collect::<std::io::Result<Vec<_>>>()?;
    Ok(SensorTiles {
        tile_width,
        tile_height,
        streams,
    })
}

fn number(ifd: &IFD, tag: TiffCommonTag) -> Option<usize> {
    ifd.get_entry(tag)
        .filter(|entry| entry.value.count() == 1)
        .map(|entry| entry.force_usize(0))
}

fn longs(ifd: &IFD, tag: TiffCommonTag) -> Result<&[u32]> {
    match ifd.get_entry(tag) {
        Some(Entry {
            value: Value::Long(values),
            ..
        }) => Ok(values),
        _ => Err(anyhow!("{tag:?} is not a list of longs")),
    }
}

/// Decodes `tiles` into the samples of a sensor of `dimensions`.
fn decode_tiles(tiles: &SensorTiles<'_>, [width, height]: [usize; 2]) -> Result<Vec<u16>> {
    let mut samples = zeroed_samples(width * height).context("reserve the sensor's samples")?;

    // The parts of the sensor's rows each tile fills.
    let across = width.div_ceil(tiles.tile_width);
    let mut targets: Vec<Vec<&mut [u16]>> = Vec::new();
    targets.resize_with(tiles.streams.len(), || {
        Vec::with_capacity(tiles.tile_height)
    });
    for (y, row) in samples.chunks_exact_mut(width).enumerate() {
        let first = y / tiles.tile_height * across;
        for (tile, part) in targets[first..]
            .iter_mut()
            .zip(row.chunks_mut(tiles.tile_width))
        {
            tile.push(part);
        }
    }

    let cells = ScratchPool::new();
    targets
        .par_iter_mut()
        .zip(&tiles.streams)
        .try_for_each(|(rows, stream)| {
            cells.with(Vec::new, |cells| {
                decode_tile(stream, [tiles.tile_width, tiles.tile_height], cells, rows)
            })
        })?;
    Ok(samples)
}

/// Decodes the tile in `stream` into `rows`, its rows of the sensor, which end where the sensor
/// does. `cells` is scratch memory.
fn decode_tile(
    stream: &[u8],
    [tile_width, tile_height]: [usize; 2],
    cells: &mut Vec<u16>,
    rows: &mut [&mut [u16]],
) -> Result<()> {
    anyhow::ensure!(
        !ljpeg_has_restart_interval(stream),
        "a tile restarts its predictors"
    );
    let frame = LjpegDecompressor::new(stream).map_err(anyhow::Error::msg)?;
    // A row of the frame holds two rows of the tile.
    let (row_samples, frame_rows) = (tile_width * 2, tile_height / 2);
    anyhow::ensure!(
        frame.components() == CELL_COMPONENTS
            && [frame.super_h(), frame.super_v()] == [1, 1]
            && [frame.width(), frame.height()] == [row_samples, frame_rows],
        "a {}x{} frame of {} components in a {tile_width}x{tile_height} tile",
        frame.width(),
        frame.height(),
        frame.components()
    );
    cells.resize(row_samples * frame_rows, 0);
    frame
        .decode(cells, 0, row_samples, row_samples, frame_rows, false)
        .map_err(anyhow::Error::msg)?;
    for (cells, rows) in cells
        .chunks_exact(row_samples)
        .zip(rows.chunks_exact_mut(2))
    {
        let [upper, lower] = rows else { continue };
        for ((cell, upper), lower) in cells
            .chunks_exact(CELL_COMPONENTS)
            .zip(upper.chunks_exact_mut(2))
            .zip(lower.chunks_exact_mut(2))
        {
            upper.copy_from_slice(&cell[..2]);
            lower.copy_from_slice(&cell[2..]);
        }
    }
    Ok(())
}
