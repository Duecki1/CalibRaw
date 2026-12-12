//! Matching AI-denoised images to crops, proxies and padded tiles.

use super::*;

pub(super) fn crop_ai_denoised(
    raw: &LoadedRaw,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Option<crate::pipeline::AiDenoisedImage> {
    let source = raw.ai_denoised_image()?;
    if let Some(source_cfa) = source.bayer_cfa() {
        let elements = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|count| usize::try_from(count).ok())?;
        let mut raw_cfa16 = Vec::new();
        raw_cfa16.try_reserve_exact(elements).ok()?;
        for row in y..y + height {
            let start = (row * raw.width + x) as usize;
            let end = start + width as usize;
            raw_cfa16.extend_from_slice(&source_cfa[start..end]);
        }
        return crate::pipeline::AiDenoisedImage::new_bayer_cfa(width, height, raw_cfa16).ok();
    }
    let source_rgb = source.camera_rgb16f()?;
    let elements = u64::from(width)
        .checked_mul(u64::from(height))?
        .checked_mul(3)
        .and_then(|count| usize::try_from(count).ok())?;
    let mut rgb16f = Vec::new();
    rgb16f.try_reserve_exact(elements).ok()?;
    for row in y..y + height {
        let start = ((row * raw.width + x) * 3) as usize;
        let end = start + width as usize * 3;
        rgb16f.extend_from_slice(&source_rgb[start..end]);
    }
    crate::pipeline::AiDenoisedImage::new(width, height, rgb16f).ok()
}

/// The demosaiced AI-denoised scene (X-Trans) of `raw`'s region, box-averaged
/// to the proxy's size.
pub(super) fn proxy_ai_denoised(
    raw: &LoadedRaw,
    x: u32,
    y: u32,
    region_width: u32,
    region_height: u32,
    output_width: u32,
    output_height: u32,
) -> Option<crate::pipeline::AiDenoisedImage> {
    // A Bayer result is binned with its mosaic (`bin_mosaic`).
    let source = raw.ai_denoised_image()?;
    let source_rgb = source.camera_rgb16f()?;
    let elements = u64::from(output_width)
        .checked_mul(u64::from(output_height))?
        .checked_mul(3)
        .and_then(|count| usize::try_from(count).ok())?;
    let filter = AreaFilter::new([region_width, region_height], [output_width, output_height]);
    let mut rgb16f = vec![0u16; elements];
    use half::f16;
    rgb16f
        .par_chunks_mut(output_width as usize * 3)
        .enumerate()
        .for_each(|(output_y, row)| {
            for (output_x, pixel) in row.chunks_exact_mut(3).enumerate() {
                let mean: [f32; 3] = filter.average(output_x, output_y, |sx, sy| {
                    let index = ((y as usize + sy) * raw.width as usize + x as usize + sx) * 3;
                    std::array::from_fn(|i| f16::from_bits(source_rgb[index + i]).to_f32())
                });
                pixel.copy_from_slice(&mean.map(|v| f16::from_f32(v).to_bits()));
            }
        });
    crate::pipeline::AiDenoisedImage::new(output_width, output_height, rgb16f).ok()
}

pub(super) fn padded_tile_ai_denoised(
    raw: &LoadedRaw,
    tile: ExportTile,
) -> Option<crate::pipeline::AiDenoisedImage> {
    let source = raw.ai_denoised_image()?;
    if let Some(source_cfa) = source.bayer_cfa() {
        let elements = u64::from(tile.padded_width)
            .checked_mul(u64::from(tile.padded_height))
            .and_then(|count| usize::try_from(count).ok())?;
        let mut raw_cfa16 = vec![0u16; elements];
        // This mosaic shares the tile's CFA, so its halo mirrors as the
        // tile's samples do (`fill_padded_tile`).
        for local_y in 0..tile.padded_height {
            let source_y = reflect_index(
                i64::from(tile.global_origin_y) + i64::from(local_y),
                raw.height as usize,
            );
            for local_x in 0..tile.padded_width {
                let source_x = reflect_index(
                    i64::from(tile.global_origin_x) + i64::from(local_x),
                    raw.width as usize,
                );
                raw_cfa16[(local_y * tile.padded_width + local_x) as usize] =
                    source_cfa[source_y * raw.width as usize + source_x];
            }
        }
        return crate::pipeline::AiDenoisedImage::new_bayer_cfa(
            tile.padded_width,
            tile.padded_height,
            raw_cfa16,
        )
        .ok();
    }
    let source_rgb = source.camera_rgb16f()?;
    let elements = u64::from(tile.padded_width)
        .checked_mul(u64::from(tile.padded_height))?
        .checked_mul(3)
        .and_then(|count| usize::try_from(count).ok())?;
    let mut rgb16f = vec![0u16; elements];
    let max_x = i64::from(raw.width.saturating_sub(1));
    let max_y = i64::from(raw.height.saturating_sub(1));
    for local_y in 0..tile.padded_height {
        let source_y =
            (i64::from(tile.global_origin_y) + i64::from(local_y)).clamp(0, max_y) as u32;
        for local_x in 0..tile.padded_width {
            let source_x =
                (i64::from(tile.global_origin_x) + i64::from(local_x)).clamp(0, max_x) as u32;
            let source_index = ((source_y * raw.width + source_x) * 3) as usize;
            let destination_index = ((local_y * tile.padded_width + local_x) * 3) as usize;
            rgb16f[destination_index..destination_index + 3]
                .copy_from_slice(&source_rgb[source_index..source_index + 3]);
        }
    }
    crate::pipeline::AiDenoisedImage::new(tile.padded_width, tile.padded_height, rgb16f).ok()
}

pub(super) const HIGHLIGHT_RECONSTRUCTION_SUPPORT: u32 = 1;
