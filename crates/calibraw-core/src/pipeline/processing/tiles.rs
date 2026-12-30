//! Export tiling: halos required by each stage, tile plans and padded tile extraction.

use super::*;
use crate::pipeline::ReachGroup;

pub(super) const DEMOSAIC_CHAIN_SUPPORT: u32 = 32;
/// Per-scale sampling reach of the six à-trous passes in `color_denoise.wgsl`:
/// scales 0..=3 sample `[-2..=2] * radius` (`extent = 2` at radii 1, 2, 4, 8)
/// and scales 4..=5 use the compact kernel `[-1..=1] * radius` (`extent = 1`
/// at radii 16, 32). `layout_contract_tests` verifies this against the shader.
pub const COLOR_DENOISE_SCALE_REACH: [u32; 6] = [2, 4, 8, 16, 16, 32];

/// Number of active scales `color_denoise_enabled` (`color_denoise.wgsl`) runs
/// for `quality`: 1 for Fast, 4 for Balanced, all 6 for High.
pub const fn color_denoise_active_scales(quality: DenoiseQuality) -> usize {
    match quality {
        DenoiseQuality::Fast => 1,
        DenoiseQuality::Balanced => 4,
        DenoiseQuality::High => COLOR_DENOISE_SCALE_REACH.len(),
    }
}

/// Cumulative pixel reach of the active colour-denoise scales for `quality`.
pub const fn color_denoise_support(quality: DenoiseQuality) -> u32 {
    let active = color_denoise_active_scales(quality);
    let mut sum = 0;
    let mut i = 0;
    while i < active {
        sum += COLOR_DENOISE_SCALE_REACH[i];
        i += 1;
    }
    sum
}

const COLOR_DENOISE_SUPPORT_HIGH: u32 = color_denoise_support(DenoiseQuality::High);
/// Native pixels around a pixel that Chromatic Aberration's fringe window
/// reads (`CA_WINDOW_RADIUS` in chromatic_aberration.wgsl).
pub const CA_WINDOW_RADIUS: u32 = 7;
/// Pixels Chromatic Aberration reads past a tile core: its fringe window
/// around the farthest red or blue sample a lateral shift and its cubic
/// interpolation take. The window's Laplacian of green reaches less far.
pub const CHROMATIC_ABERRATION_SUPPORT: u32 =
    CA_WINDOW_RADIUS + crate::pipeline::MAX_LATERAL_SHIFT as u32 + 2;

/// Native processing pixels represented by one adaptive tone-guide cell.
///
/// Cropped and tiled processing must use this same global grid so the guide
/// does not move when a crop origin changes. Every platform uses the same
/// grid and radius, so an edit renders alike on all of them.
pub const TONE_GUIDE_CELL_SIZE: u32 = 4;

/// Radius in cells of the tone-guide blur at a resolution scale of 1: a
/// 1080-pixel short edge (`resolution_scale` in common.wgsl). The shader
/// scales it with the photo, by at most `MAX_RESOLUTION_SCALE`.
pub const TONE_GUIDE_RADIUS_CELLS: u32 = 5;
/// Largest scale `resolution_scale` (common.wgsl) applies to reference radii;
/// every caller there passes it as `maximum`.
pub const MAX_RESOLUTION_SCALE: u32 = 3;
/// Pixels past a pixel that the tone guide sampled there averages.
pub const TONE_GUIDE_SUPPORT: u32 =
    (TONE_GUIDE_RADIUS_CELLS * MAX_RESOLUTION_SCALE + 1) * TONE_GUIDE_CELL_SIZE;
/// Sampling reach of each noise reduction level of masks (mask_denoise.wgsl):
/// 2 taps each side at steps 1, 2, 4 and 8. `layout_contract_tests` verifies
/// this against the shader.
pub const MASK_DENOISE_LEVEL_REACH: [u32; 4] = [2, 4, 8, 16];
/// Cumulative reach of the levels, which run before the scene preparation.
pub const MASK_DENOISE_SUPPORT: u32 = {
    let [first, second, third, fourth] = MASK_DENOISE_LEVEL_REACH;
    first + second + third + fourth
};
// Legacy capture sharpening, Sharpen effects and mask Sharpness
// (detail_capture.wgsl): a 5×5 blur at a step of at most 3, in the scene tone
// pass before the scene effects.
pub const CAPTURE_SHARPEN_SUPPORT: u32 = 6;
/// Pixels past a tile core that the haze grid's box means read in the export
/// tone prepass (`HAZE_BOX_MAX` - 1 in haze_analysis.wgsl).
pub const HAZE_BOX_SUPPORT: u32 = 1;
/// Pixels around each pixel that Dehaze blurs into its guide scene
/// (`HAZE_GUIDE_MAX_RADIUS` in haze.wgsl); it also reads the full-image haze
/// map.
pub const HAZE_GUIDE_SUPPORT: u32 = 2;
// The prepass reads the box beside the tone guide over the same scene, and
// Dehaze reads its guide scene from that scene in the stage that applies the
// tone guide, so the guide's halo covers both.
const _: () = assert!(HAZE_BOX_SUPPORT <= TONE_GUIDE_SUPPORT);
const _: () = assert!(HAZE_GUIDE_SUPPORT <= TONE_GUIDE_SUPPORT);
/// Footprint of the Texture and Clarity cascade (detail_scale_space.wgsl):
/// 2 taps each side at steps 1, 2, 4, …, 2^(levels - 1), so 2 × (2^levels - 1).
/// Texture alone builds 5 levels, Clarity all 7; `layout_contract_tests`
/// derives both from the shader constants.
pub const DETAIL_TEXTURE_SUPPORT: u32 = 62;
pub const DETAIL_CLARITY_SUPPORT: u32 = 254;
// Texture and Clarity run in one pass over the same input, so their
// footprints overlap rather than add up; sharpening's adds to them.
const _: () = assert!(DETAIL_TEXTURE_SUPPORT <= DETAIL_CLARITY_SUPPORT);
/// Surface's cascade has the levels of Clarity's (surface.wgsl), and its
/// result is read 2 taps each side at steps up to `SURFACE_GAIN_MAX_STEP`.
pub const SURFACE_SUPPORT: u32 = DETAIL_CLARITY_SUPPORT + 6;
// Neon and Surface read the input of Texture and Clarity too, so Surface's
// footprint, the widest, reserves all of theirs in the largest halo.
const _: () = assert!(DETAIL_CLARITY_SUPPORT <= SURFACE_SUPPORT && NEON_SUPPORT <= SURFACE_SUPPORT);
pub(super) const LOCAL_EFFECTS_SUPPORT: u32 = CAPTURE_SHARPEN_SUPPORT + SURFACE_SUPPORT;
// Effect reaches, which the effect registry assigns (`EffectReach`).
pub(crate) const NEON_SUPPORT: u32 = 48;
pub(crate) const MASK_BLUR_SUPPORT: u32 = 72;
pub(crate) const FOCUS_BLUR_SUPPORT: u32 = 144;
pub(crate) const EDGE_GLOW_SUPPORT: u32 = 48;
pub(crate) const PIXELATE_SUPPORT: u32 = 96;
/// Color Fringe's largest shift in native pixels (`COLOR_FRINGE_SUPPORT` in
/// color_fringe.wgsl, which caps the shift there): its 1.5% of the shorter
/// edge for shorter edges up to 9600 px.
pub(crate) const COLOR_FRINGE_SUPPORT: u32 = 144;
// The creative pass's per-slot effects read the same input, so the widest
// reserves the group's reach in the largest halo.
const CREATIVE_SUPPORT: u32 = COLOR_FRINGE_SUPPORT;
const _: () =
    assert!(EDGE_GLOW_SUPPORT <= CREATIVE_SUPPORT && PIXELATE_SUPPORT <= CREATIVE_SUPPORT);
// Maximum footprint of the Glowing Area's diffusion, the Glow's near pyramid and
// the legacy highlight Glow and Halation. These sample the same local_effects
// input, so their support is not cumulative.
pub const GLOW_SUPPORT: u32 = 96;
/// Native pixels reserved for neighbourhood reads in the view transform.
pub const COLOR_MIXER_SUPPORT: u32 = 4;
const EXPORT_CUMULATIVE_SUPPORT: u32 = HIGHLIGHT_RECONSTRUCTION_SUPPORT
    + DEMOSAIC_CHAIN_SUPPORT
    + CHROMATIC_ABERRATION_SUPPORT
    + COLOR_DENOISE_SUPPORT_HIGH
    + crate::pipeline::CAPTURE_DECONVOLUTION_MAX_SUPPORT
    + TONE_GUIDE_SUPPORT
    + MASK_DENOISE_SUPPORT
    + LOCAL_EFFECTS_SUPPORT
    + MASK_BLUR_SUPPORT
    + FOCUS_BLUR_SUPPORT
    + CREATIVE_SUPPORT
    + GLOW_SUPPORT
    + COLOR_MIXER_SUPPORT;

pub const EXPORT_TILE_HALO: u32 = EXPORT_CUMULATIVE_SUPPORT.div_ceil(8) * 8;

/// The smallest halo [`required_export_tile_halo`] gives: that of a render
/// that skips the tone guide and has no optional neighbourhood pass.
pub const MIN_EXPORT_TILE_HALO: u32 =
    (HIGHLIGHT_RECONSTRUCTION_SUPPORT + DEMOSAIC_CHAIN_SUPPORT + COLOR_MIXER_SUPPORT).div_ceil(8)
        * 8;

/// Whether a tiled render runs the adaptive tone guide, whose blur reads
/// `TONE_GUIDE_SUPPORT` pixels past a tile core. That support also covers the
/// haze analysis and Dehaze, which run only with the guide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToneGuide {
    Runs,
    /// No pass reads the guide, so it is not rendered (an export whose edit
    /// has no tone consumer) and its support is not reserved.
    Skipped,
}

/// The halo a tile needs around its core so that every pass `exposure` and
/// `masks` enable, and the tone guide where it `runs`, reads the same pixels
/// it would in a whole-image render.
pub fn required_export_tile_halo(
    exposure: &ExposureParams,
    masks: &MaskStack,
    tone_guide: ToneGuide,
) -> u32 {
    // Global components, mask components, and legacy mask effects all feed the
    // same spatial passes and must contribute identical sampling support.
    let effect_reads = |effect| {
        let active = |component: &crate::pipeline::EffectComponent| {
            component.effect == effect
                && component.is_active()
                && component.settings.reads_around(effect)
        };
        masks.global_effects.iter().any(active)
            || masks.masks.iter().any(|mask| {
                mask.enabled
                    && mask.opacity > 0.0
                    && (mask.effect_components.iter().any(active)
                        || active(&crate::pipeline::EffectComponent {
                            effect: mask.effect,
                            enabled: true,
                            settings: mask.effect_settings.clone(),
                        }))
            })
    };
    let mut support =
        HIGHLIGHT_RECONSTRUCTION_SUPPORT + DEMOSAIC_CHAIN_SUPPORT + COLOR_MIXER_SUPPORT;
    if tone_guide == ToneGuide::Runs {
        support += TONE_GUIDE_SUPPORT;
    }

    if exposure.chromatic_aberration > 0.0 {
        support += CHROMATIC_ABERRATION_SUPPORT;
    }

    if exposure.chroma_denoise > 1e-6 {
        support += color_denoise_support(exposure.denoise_quality);
    }

    // Capture sharpening by deconvolution ends the RAW stage.
    support += crate::pipeline::capture_deconvolution_support(exposure);

    // Each group of effect reaches reserves its widest active reach once.
    let mut reaches = [0; ReachGroup::ALL.len()];
    for effect in MaskEffect::ALL {
        if let Some((group, pixels)) = effect.reach().group() {
            if effect_reads(effect) {
                let reach = &mut reaches[group as usize];
                *reach = (*reach).max(pixels);
            }
        }
    }
    let reach = |group: ReachGroup| reaches[group as usize];

    // Sharpen components run in the capture-sharpening pass of the Detail
    // card, which sharpens there with the legacy method.
    let detail_sharpening = if exposure.sharpen_method == crate::pipeline::SharpenMethod::Legacy
        && exposure.sharpen_amount.abs() > 1e-6
    {
        CAPTURE_SHARPEN_SUPPORT
    } else {
        0
    };
    let local_adjustment_active = |value: fn(&crate::pipeline::LocalAdjustments) -> f32| {
        masks.masks.iter().any(|mask| {
            mask.enabled
                && mask.opacity > 0.0
                && mask.adjustments_enabled
                && mask.effect.uses_adjustments()
                && value(&mask.adjustments).abs() > 1e-6
        })
    };
    // Mask Sharpness runs in the same pass and reads the same pixels.
    let mask_sharpness = if local_adjustment_active(|a| a.sharpness) {
        CAPTURE_SHARPEN_SUPPORT
    } else {
        0
    };
    support += detail_sharpening
        .max(mask_sharpness)
        .max(reach(ReachGroup::CaptureSharpening));
    if local_adjustment_active(|a| a.luminance_denoise)
        || local_adjustment_active(|a| a.color_denoise)
    {
        support += MASK_DENOISE_SUPPORT;
    }
    let scene_effects_support = [
        (
            exposure.texture.abs() > 1e-6 || local_adjustment_active(|a| a.texture),
            DETAIL_TEXTURE_SUPPORT,
        ),
        (
            exposure.clarity.abs() > 1e-6 || local_adjustment_active(|a| a.clarity),
            DETAIL_CLARITY_SUPPORT,
        ),
    ]
    .into_iter()
    .filter(|(active, _)| *active)
    .map(|(_, support)| support)
    .max()
    .unwrap_or(0);
    support += scene_effects_support.max(reach(ReachGroup::SceneEffects));

    // The blur passes, the creative pass and the Glow read each other's
    // results, so their reaches add up. The Glowing Area shares the Glow
    // diffusion passes; the Glow's near pyramid and the legacy highlight Glow
    // and Halation sample the same local_effects input with their own reach,
    // so the group reserves the widest once, not the sum of their footprints.
    // The Glow's wider spread comes from its full-image map, which needs no
    // halo.
    support += [
        ReachGroup::MaskBlur,
        ReachGroup::FocusBlur,
        ReachGroup::Creative,
        ReachGroup::Glow,
    ]
    .into_iter()
    .map(reach)
    .sum::<u32>();

    support.div_ceil(8) * 8
}

#[derive(Clone, Copy, Debug)]
pub struct TileSpec {
    pub core_edge: u32,
    pub halo: u32,
}

impl Default for TileSpec {
    fn default() -> Self {
        Self {
            core_edge: if cfg!(target_os = "android") {
                768
            } else {
                1024
            },
            halo: EXPORT_TILE_HALO,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportTile {
    pub core_x: u32,
    pub core_y: u32,
    pub core_width: u32,
    pub core_height: u32,
    pub local_core_x: u32,
    pub local_core_y: u32,
    pub padded_width: u32,
    pub padded_height: u32,
    pub global_origin_x: i32,
    pub global_origin_y: i32,
}

#[derive(Clone, Debug)]
pub struct TilePlan {
    pub full_width: u32,
    pub full_height: u32,
    pub spec: TileSpec,
    pub tiles: Vec<ExportTile>,
}

impl TilePlan {
    pub fn new(full_width: u32, full_height: u32, spec: TileSpec) -> Self {
        let core_edge = spec.core_edge.max(64);
        let halo = spec.halo;
        let padded_width = core_edge.saturating_add(halo.saturating_mul(2));
        let padded_height = padded_width;
        let mut tiles = Vec::new();

        let mut y = 0;
        while y < full_height {
            let core_height = core_edge.min(full_height - y);
            let mut x = 0;
            while x < full_width {
                let core_width = core_edge.min(full_width - x);
                tiles.push(ExportTile {
                    core_x: x,
                    core_y: y,
                    core_width,
                    core_height,
                    local_core_x: halo,
                    local_core_y: halo,
                    padded_width,
                    padded_height,
                    global_origin_x: x as i32 - halo as i32,
                    global_origin_y: y as i32 - halo as i32,
                });
                x = x.saturating_add(core_edge);
            }
            y = y.saturating_add(core_edge);
        }

        Self {
            full_width,
            full_height,
            spec: TileSpec { core_edge, halo },
            tiles,
        }
    }

    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }
}

pub fn extract_padded_tile(raw: &LoadedRaw, tile: ExportTile) -> LoadedRaw {
    if let Some(binned) = &raw.binned_sensor {
        return extract_padded_binned_tile(raw, binned, tile);
    }
    if raw.is_pre_demosaiced_raster() {
        return extract_padded_raster_tile(raw, tile);
    }
    let mut tile_raw = raw.derive_with(
        tile.padded_width,
        tile.padded_height,
        Vec::new(),
        raw.color_indices.subregion_reflected(
            i64::from(tile.global_origin_x),
            i64::from(tile.global_origin_y),
            tile.padded_width,
            tile.padded_height,
        ),
        raw.black_levels_per_pixel.subregion_reflected(
            i64::from(tile.global_origin_x),
            i64::from(tile.global_origin_y),
            tile.padded_width,
            tile.padded_height,
        ),
    );
    fill_padded_tile(raw, tile, &mut tile_raw);
    tile_raw
}

pub fn extract_padded_tile_into(raw: &LoadedRaw, tile: ExportTile, tile_raw: &mut LoadedRaw) {
    move_padded_tile(raw, tile, tile_raw);
    if builds_tiles_afresh(raw) {
        return;
    }
    let raster = raw
        .scene_linear_raster()
        .filter(|_| raw.is_pre_demosaiced_raster());
    let Some(source) = raster else {
        fill_padded_tile(raw, tile, tile_raw);
        return;
    };
    let expected = (tile.padded_width as usize)
        .saturating_mul(tile.padded_height as usize)
        .saturating_mul(3);
    let mut rgb = tile_raw
        .scene_linear_raster
        .take()
        .filter(|rgb| rgb.len() == expected)
        .unwrap_or_else(|| vec![0.0f32; expected].into());
    fill_padded_rgb(
        source,
        [raw.width, raw.height],
        tile,
        std::sync::Arc::make_mut(&mut rgb),
    );
    tile_raw.scene_linear_raster = Some(rgb);
}

/// Whether tiles of `raw` are not built in the buffers of an earlier tile:
/// binned views are previews, and tiles of a reduced raster proxy carry its
/// clipping record as well.
fn builds_tiles_afresh(raw: &LoadedRaw) -> bool {
    raw.binned_sensor.is_some() || raw.raster_clipping.averaged().is_some()
}

/// Makes `tile_raw`, an earlier tile of `raw`, describe `tile`: its size, CFA
/// and black levels, from which the parameters of a render follow. Its pixels
/// may still be the earlier tile's, which a render without its RAW stage does
/// not read.
pub fn move_padded_tile(raw: &LoadedRaw, tile: ExportTile, tile_raw: &mut LoadedRaw) {
    if builds_tiles_afresh(raw) {
        *tile_raw = extract_padded_tile(raw, tile);
        return;
    }
    tile_raw.highlight_model_cache = std::sync::Arc::clone(&raw.highlight_model_cache);
    tile_raw.highlight_source_identity = std::sync::Arc::clone(&raw.highlight_source_identity);
    tile_raw.highlight_reference_source = false;
    if raw.is_pre_demosaiced_raster() {
        let dimensions_changed =
            tile_raw.width != tile.padded_width || tile_raw.height != tile.padded_height;
        tile_raw.width = tile.padded_width;
        tile_raw.height = tile.padded_height;
        if dimensions_changed {
            tile_raw.color_indices =
                CompactPixelMap::repeating(tile.padded_width, tile.padded_height, 1, 1, vec![1]);
            tile_raw.black_levels_per_pixel =
                CompactPixelMap::repeating(tile.padded_width, tile.padded_height, 1, 1, vec![0.0]);
        }
        tile_raw.raw_pixels = Default::default();
        tile_raw.lens_geometry = None;
        tile_raw.clear_ai_denoised_image();
        return;
    }
    tile_raw.width = tile.padded_width;
    tile_raw.height = tile.padded_height;
    tile_raw.color_indices = raw.color_indices.subregion_reflected(
        i64::from(tile.global_origin_x),
        i64::from(tile.global_origin_y),
        tile.padded_width,
        tile.padded_height,
    );
    tile_raw.black_levels_per_pixel = raw.black_levels_per_pixel.subregion_reflected(
        i64::from(tile.global_origin_x),
        i64::from(tile.global_origin_y),
        tile.padded_width,
        tile.padded_height,
    );
}

/// Fills the tile's samples. The halo past the photo mirrors it
/// ([`reflect_index`]), because repeating an edge sample would leave a halo
/// of only that edge's CFA colours: demosaiced, it has a false colour, which
/// the demosaic reads back into the edge pixels and colour denoise spreads
/// into the photo.
fn fill_padded_tile(raw: &LoadedRaw, tile: ExportTile, tile_raw: &mut LoadedRaw) {
    if let Ok(mut cached) = tile_raw.ai_denoised.write() {
        *cached = padded_tile_ai_denoised(raw, tile);
    }
    let width = tile.padded_width as usize;
    let height = tile.padded_height as usize;
    // The tile's own samples, reused from the previous tile.
    let samples = tile_raw.raw_pixels.make_mut();
    samples.resize(width.saturating_mul(height), 0);

    let source_width = raw.width as i64;

    for local_y in 0..tile.padded_height {
        let global_y = reflect_index(
            i64::from(tile.global_origin_y) + i64::from(local_y),
            raw.height as usize,
        );
        let destination_start = local_y as usize * width;
        let destination = &mut samples[destination_start..destination_start + width];
        let origin_x = i64::from(tile.global_origin_x);
        let end_x = origin_x + i64::from(tile.padded_width);
        let source_row = global_y * raw.width as usize;

        if origin_x >= 0 && end_x <= source_width {
            let source_start = source_row + origin_x as usize;
            destination.copy_from_slice(&raw.raw_pixels[source_start..source_start + width]);
            continue;
        }

        let left = (-origin_x).clamp(0, i64::from(tile.padded_width)) as usize;
        let right = (end_x - source_width).clamp(0, i64::from(tile.padded_width)) as usize;
        let middle_len = width.saturating_sub(left + right);
        if middle_len > 0 {
            let source_start = source_row + origin_x.max(0) as usize;
            destination[left..left + middle_len]
                .copy_from_slice(&raw.raw_pixels[source_start..source_start + middle_len]);
        }
        let halo = (0..left).chain(left + middle_len..width);
        for local_x in halo {
            let global_x = reflect_index(origin_x + local_x as i64, raw.width as usize);
            destination[local_x] = raw.raw_pixels[source_row + global_x];
        }
    }
}
