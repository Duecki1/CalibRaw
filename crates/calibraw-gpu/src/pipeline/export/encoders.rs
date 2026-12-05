//! PNG, JPEG and JPEG XL writers.

use super::*;
use std::cell::{Cell, RefCell};

/// The keyword of the iTXt chunk that holds a PNG's XMP packet.
const PNG_XMP_KEYWORD: &str = "XML:com.adobe.xmp";
/// What precedes the XMP packet in a JPEG APP1 segment.
const JPEG_XMP_SIGNATURE: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

pub(super) fn export_tiled_png(
    context: ExportContext<'_>,
    request: ExportRequest<'_>,
) -> Result<()> {
    validate_export_dimensions(request.window.width, request.window.height)?;
    anyhow::ensure!(
        !request.bit_depth.is_float(),
        "PNG export supports 8-bit or 16-bit integer output; use TIFF for a float/linear master"
    );
    let row_format = match request.bit_depth {
        ExportBitDepth::Eight => ExportRowFormat::Rgba8,
        ExportBitDepth::Sixteen => ExportRowFormat::Rgba16Be,
        ExportBitDepth::Float32Linear => unreachable!("float PNG rejected above"),
    };
    let mut writers = request
        .outputs
        .iter()
        .map(|&output| write_png_header(request, output))
        .collect::<Result<Vec<_>>>()?;
    let mut streams = writers
        .iter_mut()
        .map(|writer| {
            writer
                .stream_writer_with_size(64 * 1024)
                .context("create streaming PNG writer")
        })
        .collect::<Result<Vec<_>>>()?;
    let mut rows = SlideWriter::new(&mut streams, request.slide_width(), row_format);
    render_export_output(context, request, &mut rows, row_format)?;
    for stream in streams {
        stream.finish().context("finish streaming PNG data")?;
    }
    for writer in writers {
        writer.finish().context("finish PNG file")?;
    }
    Ok(())
}

/// Starts the PNG file of one slide, up to its pixel data.
fn write_png_header(
    request: ExportRequest<'_>,
    output: ExportOutput<'_>,
) -> Result<png::Writer<BufWriter<fs::File>>> {
    let (width, height) = (request.slide_width(), request.window.height);
    let file = open_export_destination(output)
        .with_context(|| format!("create export {}", output.path.display()))?;
    let mut info = png::Info::with_size(width, height);
    info.color_type = png::ColorType::Rgba;
    info.bit_depth = match request.bit_depth {
        ExportBitDepth::Eight => png::BitDepth::Eight,
        ExportBitDepth::Sixteen => png::BitDepth::Sixteen,
        ExportBitDepth::Float32Linear => unreachable!("float PNG rejected by the caller"),
    };
    if let Some(profile) = request.color.embedded_icc.as_ref() {
        info.icc_profile = Some(Cow::Owned(profile.clone()));
    }
    if request.keep_metadata {
        info.exif_metadata = Some(Cow::Owned(build_exif_payload(
            request.metadata,
            width,
            height,
            request.color.is_srgb(),
        )));
    }
    let mut encoder =
        png::Encoder::with_info(BufWriter::new(file), info).context("configure PNG encoder")?;
    // Lossless pixel values are identical; avoid spending most of an export
    // searching for a slightly smaller DEFLATE stream.
    encoder.set_compression(png::Compression::Fast);
    if request.color.is_srgb() {
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    }
    if request.keep_metadata {
        add_png_text_metadata(&mut encoder, request.metadata, width, height)?;
    }
    if let Some(packet) = request.xmp_packet {
        encoder
            .add_itxt_chunk(PNG_XMP_KEYWORD.to_owned(), packet.to_owned())
            .context("write PNG XMP metadata")?;
    }
    encoder
        .write_header()
        .with_context(|| format!("write PNG header for {}", output.path.display()))
}

/// Renders `request` into one raster per slide (see [`IntermediateWriter`]), then hands
/// `encode` each slide's output and pixels.
fn render_slide_rasters(
    context: ExportContext<'_>,
    request: ExportRequest<'_>,
    row_format: ExportRowFormat,
    mut encode: impl FnMut(ExportOutput<'_>, &[u8]) -> Result<()>,
) -> Result<()> {
    let slide_bytes = u64::from(request.slide_width())
        * u64::from(request.window.height)
        * row_format.bytes_per_pixel() as u64;
    let mut writers = request
        .outputs
        .iter()
        .map(|&output| IntermediateWriter::new(output, slide_bytes, context.memory, "raster"))
        .collect::<Result<Vec<_>>>()?;
    {
        let mut rows = SlideWriter::new(&mut writers, request.slide_width(), row_format);
        render_export_output(context, request, &mut rows, row_format)?;
        rows.flush().context("flush slide rasters")?;
    }
    let rasters = writers
        .into_iter()
        .map(IntermediateWriter::finish)
        .collect::<Result<Vec<_>>>()?;
    for (raster, &output) in rasters.into_iter().zip(request.outputs) {
        ensure_export_not_cancelled(context.cancellation)?;
        encode(output, &raster)?;
    }
    Ok(())
}

/// Rows of the output picture queued for the JPEG compressor, about 0.9 MB for a 4,688 px wide
/// picture.
const JPEG_QUEUE_ROWS: usize = 64;

pub(super) fn export_tiled_jpeg(
    context: ExportContext<'_>,
    request: ExportRequest<'_>,
    quality: u8,
) -> Result<()> {
    let jpeg = JpegEncodeRequest {
        width: request.slide_width(),
        height: request.window.height,
        quality: quality.clamp(1, 100),
        keep_metadata: request.keep_metadata,
        metadata: request.metadata,
        xmp_packet: request.xmp_packet,
        color: request.color,
    };
    // Each slide of a carousel would need its own compressor fed at the same time, so the
    // slides are compressed from whole rasters.
    let &[output] = request.outputs else {
        return render_slide_rasters(context, request, ExportRowFormat::Rgb8, |output, rgb| {
            encode_jpeg(&jpeg, output, JpegPixels::Raster(rgb))
        });
    };
    // The picture is compressed on its own thread as its rows arrive, so it is never held
    // whole.
    let row_bytes = request.window.width as usize * ExportRowFormat::Rgb8.bytes_per_pixel();
    hand_off(
        "jpeg",
        JPEG_QUEUE_ROWS,
        |rows| {
            let mut writer = RowSender::new(rows, row_bytes);
            render_export_output(context, request, &mut writer, ExportRowFormat::Rgb8)?;
            writer.finish()
        },
        |rows| encode_jpeg(&jpeg, output, JpegPixels::Streamed(rows)),
    )
}

pub(super) fn export_tiled_jxl(
    context: ExportContext<'_>,
    request: ExportRequest<'_>,
) -> Result<()> {
    anyhow::ensure!(
        !request.bit_depth.is_float(),
        "JPEG XL export supports 8-bit or 16-bit integer output"
    );
    // The encoder writes JPEG XL's default colour encoding, sRGB.
    anyhow::ensure!(
        request.color.is_srgb(),
        "JPEG XL export supports sRGB output only"
    );
    let (width, height) = (request.slide_width(), request.window.height);
    anyhow::ensure!(
        width > 1 && height > 1,
        "JPEG XL encoder requires width and height greater than one pixel"
    );
    let row_format = match request.bit_depth {
        ExportBitDepth::Eight => ExportRowFormat::Rgb8,
        ExportBitDepth::Sixteen => ExportRowFormat::Rgb16Le,
        ExportBitDepth::Float32Linear => unreachable!(),
    };
    render_slide_rasters(context, request, row_format, |output, raster| {
        let bytes_per_sample = if request.bit_depth == ExportBitDepth::Eight {
            1
        } else {
            2
        };
        let expected = checked_rgb_len(width, height)?
            .checked_mul(bytes_per_sample)
            .context("JPEG XL raster length overflow")?;
        anyhow::ensure!(
            raster.len() == expected,
            "JPEG XL RGB raster has unexpected size"
        );
        let depth = if bytes_per_sample == 1 {
            zune_core::bit_depth::BitDepth::Eight
        } else {
            zune_core::bit_depth::BitDepth::Sixteen
        };
        let options = zune_core::options::EncoderOptions::new(
            width as usize,
            height as usize,
            zune_core::colorspace::ColorSpace::RGB,
            depth,
        );
        let encoder = zune_jpegxl::JxlSimpleEncoder::new(raster, options);
        // A bare codestream has no room for metadata; the AI-edit mark needs the
        // container even without Keep metadata.
        if request.keep_metadata || request.xmp_packet.is_some() {
            // The container's boxes precede the codestream, whose length is known only
            // once it is encoded.
            let mut codestream = IntermediateWriter::new(
                output,
                raster.len() as u64,
                context.memory,
                "JPEG XL codestream",
            )?;
            encoder
                .encode(&mut codestream)
                .map_err(|error| anyhow::anyhow!("encode JPEG XL: {error}"))?;
            let codestream = codestream.finish()?;
            let output_file = open_export_destination(output)
                .with_context(|| format!("create JPEG XL {}", output.path.display()))?;
            let mut writer = BufWriter::new(output_file);
            write_jxl_container(
                &mut writer,
                &mut &codestream[..],
                codestream.len() as u64,
                request
                    .keep_metadata
                    .then(|| {
                        build_exif_payload(request.metadata, width, height, request.color.is_srgb())
                    })
                    .as_deref(),
                request.xmp_packet,
            )?;
            writer.flush().context("flush JPEG XL container")?;
        } else {
            let output_file = open_export_destination(output)
                .with_context(|| format!("create JPEG XL {}", output.path.display()))?;
            let mut writer = BufWriter::new(output_file);
            encoder
                .encode(&mut writer)
                .map_err(|error| anyhow::anyhow!("encode JPEG XL: {error}"))?;
            writer.flush().context("flush JPEG XL export")?;
        }
        Ok(())
    })
}

pub(super) fn write_jxl_container<W: Write>(
    output: &mut W,
    codestream: &mut impl std::io::Read,
    codestream_len: u64,
    exif: Option<&[u8]>,
    xmp_packet: Option<&str>,
) -> Result<()> {
    // JPEG XL container signature and file type boxes.
    output.write_all(&[0, 0, 0, 12, b'J', b'X', b'L', b' ', 13, 10, 0x87, 10])?;
    output.write_all(&[
        0, 0, 0, 20, b'f', b't', b'y', b'p', b'j', b'x', b'l', b' ', 0, 0, 0, 0, b'j', b'x', b'l',
        b' ',
    ])?;
    if let Some(exif) = exif {
        let exif_box_size = u32::try_from(
            exif.len()
                .checked_add(12)
                .context("JPEG XL EXIF size overflow")?,
        )
        .context("JPEG XL EXIF box too large")?;
        output.write_all(&exif_box_size.to_be_bytes())?;
        output.write_all(b"Exif")?;
        output.write_all(&0u32.to_be_bytes())?; // TIFF header starts at byte zero.
        output.write_all(exif)?;
    }
    if let Some(packet) = xmp_packet {
        let xml_box_size = u32::try_from(
            packet
                .len()
                .checked_add(8)
                .context("JPEG XL XMP size overflow")?,
        )
        .context("JPEG XL XMP box too large")?;
        output.write_all(&xml_box_size.to_be_bytes())?;
        output.write_all(b"xml ")?;
        output.write_all(packet.as_bytes())?;
    }
    let box_size = codestream_len
        .checked_add(8)
        .context("JPEG XL codestream size overflow")?;
    if box_size <= u32::MAX as u64 {
        output.write_all(&(box_size as u32).to_be_bytes())?;
        output.write_all(b"jxlc")?;
    } else {
        output.write_all(&1u32.to_be_bytes())?;
        output.write_all(b"jxlc")?;
        output.write_all(
            &codestream_len
                .checked_add(16)
                .context("JPEG XL box size overflow")?
                .to_be_bytes(),
        )?;
    }
    std::io::copy(codestream, output).context("write JPEG XL codestream")?;
    Ok(())
}

/// What every file of a JPEG export is encoded with.
pub(super) struct JpegEncodeRequest<'a> {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) quality: u8,
    pub(super) keep_metadata: bool,
    pub(super) metadata: &'a ExportMetadata,
    pub(super) xmp_packet: Option<&'a str>,
    pub(super) color: &'a ResolvedExportColor,
}

/// The RGB8 pixels of a JPEG: a whole raster, or the rows of a [`RowSender`], which arrive
/// while the picture is compressed.
pub(super) enum JpegPixels<'a> {
    Raster(&'a [u8]),
    Streamed(mpsc::IntoIter<Vec<u8>>),
}

pub(super) fn encode_jpeg(
    request: &JpegEncodeRequest<'_>,
    output: ExportOutput<'_>,
    pixels: JpegPixels<'_>,
) -> Result<()> {
    let &JpegEncodeRequest {
        width: output_width,
        height: output_height,
        quality,
        keep_metadata,
        metadata,
        xmp_packet,
        color,
    } = request;
    let width = u16::try_from(output_width).context("JPEG width exceeds baseline limit")?;
    let height = u16::try_from(output_height).context("JPEG height exceeds baseline limit")?;
    if let JpegPixels::Raster(rgb) = pixels {
        validate_rgb_raster_len(rgb, output_width, output_height)?;
    }
    let file = open_export_destination(output)
        .with_context(|| format!("create JPEG {}", output.path.display()))?;
    let rows_ended = Cell::new(false);
    let mut writer = BufWriter::with_capacity(
        256 * 1024,
        UntilRowsEnd {
            file,
            rows_ended: &rows_ended,
        },
    );
    let encode_started = Instant::now();
    let mut encoder = jpeg_encoder::Encoder::new(&mut writer, quality.clamp(1, 100));
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
    if let Some(profile) = color.embedded_icc.as_deref() {
        encoder
            .add_icc_profile(profile)
            .context("embed JPEG ICC profile")?;
    }
    if keep_metadata {
        encoder
            .add_exif_metadata(&build_exif_payload(
                metadata,
                output_width,
                output_height,
                color.is_srgb(),
            ))
            .context("embed JPEG EXIF metadata")?;
    }
    if let Some(packet) = xmp_packet {
        encoder
            .add_app_segment(1, [JPEG_XMP_SIGNATURE, packet.as_bytes()].concat())
            .context("embed JPEG XMP metadata")?;
    }
    let (encoded, waited) = match pixels {
        JpegPixels::Raster(rgb) => (
            encoder.encode(rgb, width, height, jpeg_encoder::ColorType::Rgb),
            None,
        ),
        JpegPixels::Streamed(rows) => {
            let image = StreamedRgb::new(rows, width, height, &rows_ended);
            let encoded = encoder.encode_image(&image);
            (encoded, Some(image.waited()))
        }
    };
    anyhow::ensure!(
        !rows_ended.get(),
        "the output rows ended before the JPEG was complete"
    );
    encoded.with_context(|| format!("encode JPEG {}", output.path.display()))?;
    writer.flush().context("flush JPEG export")?;
    let elapsed = encode_started.elapsed().as_secs_f64();
    calibraw_core::diagnostics::record(match waited {
        None => format!(
            "JPEG compression finished in {elapsed:.3}s: {output_width}x{output_height} quality={quality}"
        ),
        Some(waited) => format!(
            "JPEG compression finished in {:.3}s beside the rows ({elapsed:.3}s with waiting for them): {output_width}x{output_height} quality={quality}",
            elapsed - waited.as_secs_f64(),
        ),
    });
    Ok(())
}

/// Writes encoded output rows into a [`Handoff`], one row per item.
pub(super) struct RowSender<'a> {
    rows: &'a Handoff<Vec<u8>>,
    row: Vec<u8>,
    row_bytes: usize,
}

impl<'a> RowSender<'a> {
    pub(super) fn new(rows: &'a Handoff<Vec<u8>>, row_bytes: usize) -> Self {
        Self {
            rows,
            row: Vec::with_capacity(row_bytes),
            row_bytes,
        }
    }

    /// Checks that every row was sent whole.
    pub(super) fn finish(self) -> Result<()> {
        anyhow::ensure!(self.row.is_empty(), "the last output row is incomplete");
        Ok(())
    }
}

impl Write for RowSender<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let taken = bytes.len().min(self.row_bytes - self.row.len());
        self.row.extend_from_slice(&bytes[..taken]);
        if self.row.len() == self.row_bytes {
            let row = std::mem::replace(&mut self.row, Vec::with_capacity(self.row_bytes));
            self.rows.send(row).map_err(std::io::Error::other)?;
        }
        Ok(taken)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// An RGB8 picture whose rows the JPEG encoder takes as they arrive. The encoder asks for the
/// rows in order, and for the last one again to fill its last row of blocks. Rows that never
/// arrive are black and set `rows_ended`.
struct StreamedRgb<'a, I> {
    width: u16,
    height: u16,
    source: RefCell<RowSource<I>>,
    rows_ended: &'a Cell<bool>,
}

struct RowSource<I> {
    rows: I,
    /// The row last received and the number of the next.
    row: Vec<u8>,
    next_y: u16,
    waited: Duration,
}

impl<'a, I: Iterator<Item = Vec<u8>>> StreamedRgb<'a, I> {
    fn new(rows: I, width: u16, height: u16, rows_ended: &'a Cell<bool>) -> Self {
        Self {
            width,
            height,
            source: RefCell::new(RowSource {
                rows,
                row: Vec::new(),
                next_y: 0,
                waited: Duration::ZERO,
            }),
            rows_ended,
        }
    }

    /// How long the encoder waited for rows.
    fn waited(&self) -> Duration {
        self.source.borrow().waited
    }
}

impl<I: Iterator<Item = Vec<u8>>> jpeg_encoder::ImageBuffer for &StreamedRgb<'_, I> {
    fn get_jpeg_color_type(&self) -> jpeg_encoder::JpegColorType {
        jpeg_encoder::JpegColorType::Ycbcr
    }

    fn width(&self) -> u16 {
        self.width
    }

    fn height(&self) -> u16 {
        self.height
    }

    fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
        let row_bytes = usize::from(self.width) * 3;
        let mut source = self.source.borrow_mut();
        while source.next_y <= y {
            let started = Instant::now();
            let row = source.rows.next().filter(|row| row.len() == row_bytes);
            source.waited += started.elapsed();
            source.row = row.unwrap_or_else(|| {
                self.rows_ended.set(true);
                vec![0; row_bytes]
            });
            source.next_y += 1;
        }
        // The arithmetic `Encoder::encode` converts RGB with, on every architecture.
        let [luma, blue, red, _] = buffers;
        for rgb in source.row.chunks_exact(3) {
            let (y, cb, cr) = jpeg_encoder::rgb_to_ycbcr(rgb[0], rgb[1], rgb[2]);
            luma.push(y);
            blue.push(cb);
            red.push(cr);
        }
    }
}

/// The JPEG file, which refuses further bytes once the rows ended early, so the encoder stops
/// soon after.
struct UntilRowsEnd<'a> {
    file: fs::File,
    rows_ended: &'a Cell<bool>,
}

impl Write for UntilRowsEnd<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.rows_ended.get() {
            return Err(std::io::Error::other("the output rows ended early"));
        }
        self.file.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}
