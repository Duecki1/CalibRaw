//! Mask export: each mask of an edit as a 16-bit greyscale PNG that lies
//! pixel for pixel over a full-size export without resize or frame.
//!
//! The coverage is computed on the CPU ([`MaskOutput`]); no GPU work is
//! needed. Files go through the export's staged targets, so nothing is moved
//! into place until every mask is written, and a cancelled or failed export
//! leaves no file behind.

use super::*;
use calibraw_core::pipeline::{MaskOutput, MaskOutputError};

/// The masks of one photo to write, from a snapshot of the open photo.
pub struct MaskPngJob {
    /// The photo the export renders, at its native size.
    pub raw: Arc<LoadedRaw>,
    pub geometry: GeometryTransform,
    /// The stack as the export renders it, with switched-off cards at rest.
    pub masks: MaskStack,
    /// The masks to write, one file each, in the order of the targets.
    pub layers: Vec<usize>,
}

/// Writes `job`'s masks, `job.layers[i]` to `targets[i]`, and returns the
/// first finished file. `progress` is told the output rows written so far
/// and the rows of every file together.
pub fn export_mask_pngs(
    job: &MaskPngJob,
    targets: &[ExportTarget],
    cancellation: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<PathBuf> {
    anyhow::ensure!(
        targets.len() == job.layers.len(),
        "{} mask files for {} masks",
        targets.len(),
        job.layers.len()
    );
    anyhow::ensure!(
        job.layers
            .iter()
            .all(|&layer| layer < job.masks.masks.len()),
        "a mask to export is not in the edit"
    );
    let output = MaskOutput::new(
        job.raw.width,
        job.raw.height,
        job.raw.lens_geometry.as_deref(),
        job.geometry,
    );
    let total = output.size()[1] as usize * job.layers.len();
    let mut done = 0;
    export_to_destinations(targets, cancellation, |outputs| {
        for (&destination, &layer) in outputs.iter().zip(&job.layers) {
            let file = open_export_destination(destination)
                .with_context(|| format!("create mask {}", destination.path.display()))?;
            let mut file = BufWriter::new(file);
            write_mask_png(
                &output,
                &job.masks,
                layer,
                &mut file,
                cancellation,
                |rows| {
                    done += rows;
                    progress(done, total);
                },
            )
            .with_context(|| format!("write mask {}", destination.path.display()))?;
            file.into_inner()
                .map_err(std::io::IntoInnerError::into_error)
                .context("flush mask PNG")?
                .sync_all()
                .context("sync mask PNG")?;
        }
        Ok(())
    })
}

/// One mask as a 16-bit greyscale PNG without colour chunks: its samples
/// are linear coverage, as an alpha channel's are.
fn write_mask_png(
    output: &MaskOutput<'_>,
    masks: &MaskStack,
    layer: usize,
    file: &mut BufWriter<fs::File>,
    cancellation: &AtomicBool,
    mut rows_written: impl FnMut(usize),
) -> Result<()> {
    let [width, height] = output.size();
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Sixteen);
    encoder.set_compression(png::Compression::Balanced);
    let mut writer = encoder.write_header().context("write PNG header")?;
    let mut stream = writer.stream_writer().context("start PNG data")?;
    let mut bytes = Vec::new();
    let result = output.write_layer(masks, layer, cancellation, |samples| {
        // PNG stores 16-bit samples most significant byte first (PNG
        // specification, 7.1 "Integers and byte order").
        bytes.clear();
        bytes.extend(samples.iter().flat_map(|sample| sample.to_be_bytes()));
        stream.write_all(&bytes)?;
        rows_written(samples.len() / width as usize);
        Ok(())
    });
    match result {
        Ok(()) => {}
        Err(MaskOutputError::Cancelled) => ensure_export_not_cancelled(cancellation)?,
        Err(MaskOutputError::Io(error)) => return Err(error).context("write PNG data"),
    }
    stream.finish().context("finish PNG data")?;
    writer.finish().context("finish PNG file")?;
    Ok(())
}
