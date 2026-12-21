//! Applying distortion, TCA and vignetting corrections to mosaic and raster data.

use super::*;
use crate::pipeline::mosaic_resample::{
    for_each_coordinate_batch, resample_mosaic, RowBatch, ROW_BATCH,
};
use crate::pipeline::scratch_pool::ScratchPool;
use crate::pipeline::LateralChromaticAberration;

#[derive(Clone, Copy)]
pub(super) struct ModifierConfig {
    pub(super) crop: f32,
    pub(super) dimensions: [c_int; 2],
    pub(super) focal: f32,
    pub(super) aperture: f32,
    pub(super) distance: f32,
    pub(super) requested_flags: c_int,
}

/// A modifier for `lens` with the corrections in `config.requested_flags`
/// enabled, and the flags Lensfun could enable from the profile.
pub(super) fn initialize_modifier(
    lens: *const lfLens,
    config: ModifierConfig,
) -> Result<(Modifier, c_int)> {
    let ModifierConfig {
        crop,
        dimensions: [width, height],
        focal,
        aperture,
        distance,
        requested_flags,
    } = config;
    let pointer = unsafe {
        lf_modifier_create(
            lens,
            focal,
            crop.max(0.1),
            width,
            height,
            ffi::LF_PF_F32,
            false,
        )
    };
    if pointer.is_null() {
        return Err(anyhow!("Lensfun could not create a modifier"));
    }
    let modifier = Modifier(pointer);
    // Each call returns every correction enabled so far.
    let mut flags = 0;
    if requested_flags & LF_MODIFY_TCA != 0 {
        flags = unsafe { lf_modifier_enable_tca_correction(modifier.0) };
    }
    if requested_flags & LF_MODIFY_VIGNETTING != 0 {
        flags = unsafe { lf_modifier_enable_vignetting_correction(modifier.0, aperture, distance) };
    }
    if requested_flags & LF_MODIFY_DISTORTION != 0 {
        flags = unsafe { lf_modifier_enable_distortion_correction(modifier.0) };
    }
    Ok((modifier, flags))
}

pub(super) fn build_lens_geometry_map(
    raw: &LoadedRaw,
    modifier: &Modifier,
    flags: c_int,
) -> Result<Option<Arc<LensGeometryMap>>> {
    if flags & (LF_MODIFY_DISTORTION | LF_MODIFY_GEOMETRY | LF_MODIFY_SCALE) == 0 {
        return Ok(None);
    }

    const MAX_GRID_STEP: u32 = 32;
    let grid_width = raw.width.saturating_sub(1).div_ceil(MAX_GRID_STEP) + 1;
    let grid_height = raw.height.saturating_sub(1).div_ceil(MAX_GRID_STEP) + 1;
    let grid_width = grid_width.max(2);
    let grid_height = grid_height.max(2);
    let mut coordinates = Vec::with_capacity(grid_width as usize * grid_height as usize);
    let mut mapped = [0.0f32; 6];

    for grid_y in 0..grid_height {
        let y = if grid_height <= 1 {
            0.0
        } else {
            grid_y as f32 * raw.height.saturating_sub(1) as f32 / (grid_height - 1) as f32
        };
        for grid_x in 0..grid_width {
            let x = if grid_width <= 1 {
                0.0
            } else {
                grid_x as f32 * raw.width.saturating_sub(1) as f32 / (grid_width - 1) as f32
            };
            mapped.fill(0.0);
            let filled = unsafe {
                lf_modifier_apply_subpixel_geometry_distortion(
                    modifier.0,
                    x,
                    y,
                    1,
                    1,
                    mapped.as_mut_ptr(),
                )
            };
            coordinates.push(if filled == 0 {
                [x, y]
            } else {
                [mapped[2], mapped[3]]
            });
        }
    }

    let map = LensGeometryMap::new(raw.width, raw.height, grid_width, grid_height, coordinates)
        .ok_or_else(|| anyhow!("Lensfun produced an invalid distortion map"))?;
    Ok(Some(Arc::new(map)))
}

/// Applies the coordinate corrections (`coordinates`) and the vignetting
/// correction (`vignetting`) of a lens selection, which may come from
/// different profiles of the same lens. Each tuple holds the modifier and the
/// flags it enabled.
pub(super) fn correct_mosaic(
    raw: &LoadedRaw,
    coordinates: Option<(&Modifier, c_int)>,
    vignetting: Option<(&Modifier, c_int)>,
    lens_geometry: Option<Arc<LensGeometryMap>>,
) -> Result<LoadedRaw> {
    if raw.is_pre_demosaiced_raster() {
        return correct_raster(raw, coordinates, vignetting, lens_geometry);
    }
    let mut corrected = if let Some((modifier, _)) = coordinates.filter(|(_, flags)| {
        flags & (LF_MODIFY_DISTORTION | LF_MODIFY_GEOMETRY | LF_MODIFY_TCA | LF_MODIFY_SCALE) != 0
    }) {
        let width = raw.width;
        let mut resampled = resample_mosaic(
            raw,
            |batch, coordinates| {
                fill_source_coordinates(modifier, width, batch.y, batch.rows, coordinates)
            },
            "Lensfun",
        );
        // The profile moved red and blue toward green; measure what is left.
        resampled.lateral_chromatic_aberration = LateralChromaticAberration::estimate(&resampled);
        // Resampling blurs the mosaic, so its radius is measured again.
        resampled.capture_radius = crate::pipeline::measure_capture_radius(&resampled);
        resampled
    } else {
        raw.clone()
    };
    if let Some((modifier, flags)) = vignetting {
        if flags & LF_MODIFY_VIGNETTING != 0 {
            let vignette_started = std::time::Instant::now();
            corrected.lens_shading =
                Some(build_lens_shading_map(raw, modifier)?.after(raw.lens_shading.as_ref()));
            crate::diagnostics::record(format!(
                "Lensfun vignette gain map prepared in {:.3}s",
                vignette_started.elapsed().as_secs_f64()
            ));
        }
    }
    corrected.lens_geometry = lens_geometry;
    Ok(corrected)
}

fn correct_raster(
    raw: &LoadedRaw,
    coordinates: Option<(&Modifier, c_int)>,
    vignetting: Option<(&Modifier, c_int)>,
    lens_geometry: Option<Arc<LensGeometryMap>>,
) -> Result<LoadedRaw> {
    let width = raw.width as usize;
    let height = raw.height as usize;
    let source = raw
        .scene_linear_raster()
        .ok_or_else(|| anyhow!("rendered TIFF is missing its scene-linear RGB raster"))?;
    let expected = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| anyhow!("rendered TIFF dimensions overflow"))?;
    if source.len() != expected {
        return Err(anyhow!(
            "rendered TIFF RGB buffer has {} values, expected {expected}",
            source.len()
        ));
    }

    let vignette_enabled = vignetting.is_some_and(|(_, flags)| flags & LF_MODIFY_VIGNETTING != 0);
    let coordinate_modifier = coordinates
        .filter(|(_, flags)| flags & LF_MODIFY_TCA != 0)
        .map(|(modifier, _)| modifier);
    let coordinate_enabled = coordinate_modifier.is_some();
    // A camera-linear raster takes its vignetting as a shading map after
    // highlight reconstruction, as a mosaic does, so brightened corners are
    // not taken for clipped samples. Rendered photos take it in their pixels.
    let shading_map = vignette_enabled && raw.is_camera_linear_raster();
    let mut shaded = source.to_vec();
    if vignette_enabled && !shading_map {
        // `vignette_enabled` implies a vignetting modifier is present.
        if let Some((modifier, _)) = vignetting {
            apply_raster_vignette(raw, modifier, &mut shaded)?;
        }
    }

    let output = if let Some(coordinate_modifier) = coordinate_modifier {
        let mut output = vec![0.0f32; expected];
        let image_width = raw.width;
        for_each_coordinate_batch(
            output.par_chunks_mut(ROW_BATCH * width.max(1) * 3),
            |batch, coordinates| {
                fill_source_coordinates(
                    coordinate_modifier,
                    image_width,
                    batch.y,
                    batch.rows,
                    coordinates,
                )
            },
            [width, height],
            |pixels, batch, coordinates| {
                for (local_index, pixel) in pixels.chunks_exact_mut(3).enumerate() {
                    let local_y = local_index / width;
                    let x = local_index % width;
                    let coordinate_base = local_y * width * 6 + x * 6;
                    for (channel, value) in pixel.iter_mut().enumerate() {
                        let coordinate_index = coordinate_base + channel * 2;
                        *value = sample_raster_channel_bilinear(
                            &shaded,
                            [width, height],
                            RasterChannelSample {
                                position: [
                                    coordinates[coordinate_index],
                                    coordinates[coordinate_index + 1],
                                ],
                                fallback: [x, batch.y + local_y],
                                channel,
                            },
                        );
                    }
                }
            },
        );
        output
    } else {
        shaded
    };

    let mut corrected = raw.clone();
    corrected.scene_linear_raster = Some(Arc::from(output));
    if shading_map {
        // `shading_map` implies a vignetting modifier is present.
        if let Some((modifier, _)) = vignetting {
            corrected.lens_shading =
                Some(build_lens_shading_map(raw, modifier)?.after(raw.lens_shading.as_ref()));
        }
    }
    corrected.lens_geometry = lens_geometry;
    corrected.ai_denoised = Arc::new(std::sync::RwLock::new(None));
    corrected.highlight_model_cache = Default::default();
    if coordinate_enabled {
        corrected.lateral_chromatic_aberration = LateralChromaticAberration::estimate(&corrected);
    }
    Ok(corrected)
}

fn apply_raster_vignette(raw: &LoadedRaw, modifier: &Modifier, raster: &mut [f32]) -> Result<()> {
    let batch_len = ROW_BATCH * (raw.width as usize).max(1) * 3;
    for_each_vignette_batch(
        raster.par_chunks_mut(batch_len),
        raw,
        modifier,
        "Lensfun TIFF vignette row stride overflow",
        |pixels, _, gains| {
            for (pixel, gain) in pixels.chunks_exact_mut(3).zip(gains) {
                pixel[0] *= gain.0[0];
                pixel[1] *= gain.0[1];
                pixel[2] *= gain.0[2];
            }
        },
    )
}

#[derive(Clone, Copy)]
struct RasterChannelSample {
    pub(super) position: [f32; 2],
    fallback: [usize; 2],
    pub(super) channel: usize,
}

fn sample_raster_channel_bilinear(
    source: &[f32],
    dimensions: [usize; 2],
    sample: RasterChannelSample,
) -> f32 {
    let [width, height] = dimensions;
    let RasterChannelSample {
        position: [x, y],
        fallback: [fallback_x, fallback_y],
        channel,
    } = sample;
    if !x.is_finite() || !y.is_finite() || width == 0 || height == 0 {
        return source[(fallback_y * width + fallback_x) * 3 + channel];
    }
    let x = x.clamp(0.0, width.saturating_sub(1) as f32);
    let y = y.clamp(0.0, height.saturating_sub(1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;
    let sample = |sx: usize, sy: usize| source[(sy * width + sx) * 3 + channel];
    let top = sample(x0, y0) * (1.0 - tx) + sample(x1, y0) * tx;
    let bottom = sample(x0, y1) * (1.0 - tx) + sample(x1, y1) * tx;
    top * (1.0 - ty) + bottom * ty
}

/// Lensfun's vignetting gains at the nodes of a [`LensShadingMap`] over `raw`.
fn build_lens_shading_map(raw: &LoadedRaw, modifier: &Modifier) -> Result<LensShadingMap> {
    let extent = [
        raw.width.saturating_sub(1) as f32,
        raw.height.saturating_sub(1) as f32,
    ];
    let row_stride = c_int::try_from(std::mem::size_of::<AlignedRgba>())
        .context("Lensfun vignette node stride overflow")?;
    LensShadingMap::from_fn(|[u, v]| {
        let mut gain = AlignedRgba([1.0; 4]);
        // SAFETY: `modifier` holds a live, initialized Lensfun modifier, which is safe to
        // apply from several threads (see `Modifier`). `gain` is one RGBA f32 pixel and the
        // call covers a 1x1 region, so Lensfun writes only inside it.
        let _applied = unsafe {
            lf_modifier_apply_color_modification(
                modifier.0,
                std::ptr::from_mut(&mut gain).cast(),
                u * extent[0],
                v * extent[1],
                1,
                1,
                LF_CR_RGBA,
                row_stride,
            )
        };
        [gain.0[0], gain.0[1], gain.0[2], gain.0[1]]
    })
    .ok_or_else(|| anyhow!("Lensfun produced invalid vignetting gains"))
}

/// Runs `process(output, batch, gains)` in parallel for every `ROW_BATCH`-row
/// batch of `raw`. `outputs` yields one item per batch, in row order. `gains`
/// holds Lensfun's row-major RGBA vignetting gains for the batch's pixels,
/// unity where its model does not apply.
fn for_each_vignette_batch<T: Send>(
    outputs: impl IndexedParallelIterator<Item = T>,
    raw: &LoadedRaw,
    modifier: &Modifier,
    stride_overflow_context: &'static str,
    process: impl Fn(T, RowBatch, &[AlignedRgba]) + Sync + Send,
) -> Result<()> {
    let width = raw.width as usize;
    let height = raw.height as usize;
    let row_stride = c_int::try_from(width.saturating_mul(std::mem::size_of::<AlignedRgba>()))
        .context(stride_overflow_context)?;
    let scratch = ScratchPool::new();
    outputs.enumerate().for_each(|(index, output)| {
        scratch.with(
            || vec![AlignedRgba([1.0; 4]); width.saturating_mul(ROW_BATCH)],
            |scratch| {
                let batch = RowBatch::nth(index, height);
                let gains = &mut scratch[..batch.rows * width];
                gains.fill(AlignedRgba([1.0; 4]));
                // SAFETY: `modifier` holds a live, initialized Lensfun modifier, which is safe to
                // apply from several threads (see `Modifier`). `gains` is `batch.rows` rows of
                // `width` contiguous RGBA f32 pixels and `row_stride` is exactly one such row in
                // bytes, so Lensfun stays inside this batch.
                let _applied = unsafe {
                    lf_modifier_apply_color_modification(
                        modifier.0,
                        gains.as_mut_ptr().cast(),
                        0.0,
                        batch.y as f32,
                        raw.width as c_int,
                        batch.rows as c_int,
                        LF_CR_RGBA,
                        row_stride,
                    )
                };
                process(output, batch, gains);
            },
        );
    });
    Ok(())
}

/// Fills `coordinate_batch` with Lensfun's per-channel source positions for `batch_rows` image
/// rows starting at `batch_y`: per pixel, `[x, y]` pairs for R, G and B (6 floats), in source
/// pixel coordinates. Falls back to identity coordinates when Lensfun reports no mapping.
fn fill_source_coordinates(
    modifier: &Modifier,
    image_width: u32,
    batch_y: usize,
    batch_rows: usize,
    coordinate_batch: &mut [f32],
) {
    debug_assert_eq!(
        coordinate_batch.len(),
        batch_rows * image_width as usize * 6
    );
    // SAFETY: `modifier` holds a live, initialized Lensfun modifier. Callers pass a batch of
    // exactly `batch_rows * image_width * 6` floats, which is what Lensfun writes for
    // `batch_rows` rows of `image_width` pixels of subpixel (3 channel x/y) coordinates.
    let filled = unsafe {
        lf_modifier_apply_subpixel_geometry_distortion(
            modifier.0,
            0.0,
            batch_y as f32,
            image_width as c_int,
            batch_rows as c_int,
            coordinate_batch.as_mut_ptr(),
        )
    };
    if filled == 0 {
        fill_identity_rows(coordinate_batch, batch_y, batch_rows, image_width as usize);
    }
}

/// Fills `batch_rows` rows of per-channel coordinates, starting at image row `batch_y`, with
/// each pixel's own position.
fn fill_identity_rows(
    coordinate_batch: &mut [f32],
    batch_y: usize,
    batch_rows: usize,
    width: usize,
) {
    let coordinate_row_len = width.saturating_mul(6);
    for local_y in 0..batch_rows {
        let y = batch_y + local_y;
        let row_coordinates =
            &mut coordinate_batch[local_y * coordinate_row_len..(local_y + 1) * coordinate_row_len];
        fill_identity_coordinates(row_coordinates, y, width);
    }
}

fn fill_identity_coordinates(coordinates: &mut [f32], y: usize, width: usize) {
    for x in 0..width {
        let base = x * 6;
        for channel in 0..3 {
            coordinates[base + channel * 2] = x as f32;
            coordinates[base + channel * 2 + 1] = y as f32;
        }
    }
}
