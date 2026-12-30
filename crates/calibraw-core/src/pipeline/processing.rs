use super::{
    reflect_index, CompactPixelMap, DemosaicMode, DenoiseQuality, ExposureParams, FilmSource,
    HighlightReconstructionMethod, LoadedRaw, MaskEffect, MaskStack, SharpenMethod, WhiteBalance,
};
use crate::luts::ResolvedLook;
use rayon::prelude::*;

mod ai_denoised_regions;
mod area_filter;
mod binning;
mod display_downscale;
mod proxy;
mod tiles;
use ai_denoised_regions::*;
pub(crate) use area_filter::AreaFilter;
pub use display_downscale::downscale_display_rgba8;
pub use proxy::*;
pub use tiles::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProcessingStage {
    Raw,
    Tone,
    Output,
}

impl ProcessingStage {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Raw => "RAW reconstruction",
            Self::Tone => "tone analysis",
            Self::Output => "display rendering",
        }
    }
}

pub fn affected_stage(before: &ExposureParams, after: &ExposureParams) -> Option<ProcessingStage> {
    if before == after {
        return None;
    }

    if RawStageControls::of(before) != RawStageControls::of(after) {
        Some(ProcessingStage::Raw)
    } else if before.calibration != after.calibration {
        // Calibration changes only the camera transform, which the scene
        // stages apply to the demosaiced image, starting with tone analysis.
        Some(ProcessingStage::Tone)
    } else {
        Some(ProcessingStage::Output)
    }
}

/// Whether an edit from `before` to `after` leaves the tone statistics of the
/// whole photo as they are: it changes nothing but noise reduction, chromatic
/// aberration and capture sharpening, which move single pixels and not the
/// distribution of brightness the statistics measure.
///
/// Measured with the tone sliders at strong settings, a crop rendered with the
/// statistics from before each of these controls went through its range is
/// identical to one with those from after it on photos at ISO 100 and 25600;
/// at ISO 51200, 0.1% of its samples change by more than 1 of 255 levels.
///
/// Noise moves the haze map of Dehaze further. A preview that keeps the map
/// until a drag of these controls ends still shows the released picture more
/// closely than one that takes it from a smaller frame meanwhile: over nine
/// photos at Dehaze +80 and -60, the mean difference was smaller in 85 of 90
/// cases. The maps of the effects are not covered.
pub fn keeps_tone_statistics(before: &ExposureParams, after: &ExposureParams) -> bool {
    let detail_applied = ExposureParams {
        luminance_denoise: after.luminance_denoise,
        chroma_denoise: after.chroma_denoise,
        denoise_detail: after.denoise_detail,
        denoise_quality: after.denoise_quality,
        chromatic_aberration: after.chromatic_aberration,
        sharpen_amount: after.sharpen_amount,
        sharpen_radius: after.sharpen_radius,
        sharpen_detail: after.sharpen_detail,
        sharpen_masking: after.sharpen_masking,
        sharpen_method: after.sharpen_method,
        ..*before
    };
    affected_stage(&detail_applied, after).is_none_or(|stage| stage == ProcessingStage::Output)
}

/// Whether rendering `exposure` with `masks` may read a map made from the whole
/// photo: the haze map of Dehaze, or what an effect takes from the lights,
/// contours, broad light or depth of the scene. These depend on the size of the
/// frame they are made from, and on its noise.
pub fn reads_full_image_maps(exposure: &ExposureParams, masks: &MaskStack) -> bool {
    exposure.dehaze != 0.0 || masks.reads_full_image_maps()
}

/// The first stage a look changed from `before` to `after` reaches: tone
/// analysis measures the scene with a camera look's exposure and balance, and
/// the table is applied to the output. `None` when both render alike.
pub fn affected_look_stage(
    before: Option<&ResolvedLook>,
    after: Option<&ResolvedLook>,
) -> Option<ProcessingStage> {
    if before == after {
        return None;
    }
    let scene = |look: Option<&ResolvedLook>| look.map(ResolvedLook::scene).unwrap_or_default();
    Some(if scene(before) == scene(after) {
        ProcessingStage::Output
    } else {
        ProcessingStage::Tone
    })
}

/// The settings that make the RAW reconstruction stage run again when they change.
#[derive(PartialEq)]
struct RawStageControls {
    black_point: f32,
    white_balance: WhiteBalance,
    chroma_denoise: f32,
    luminance_denoise: f32,
    denoise_detail: f32,
    denoise_quality: DenoiseQuality,
    ai_denoise_enabled: bool,
    ai_denoise_amount: f32,
    demosaic_mode: DemosaicMode,
    dual_threshold: f32,
    frequency_chroma: f32,
    highlight_method: HighlightReconstructionMethod,
    highlight_clip: f32,
    highlight_reconstruction: f32,
    chromatic_aberration: f32,
    /// Tone analysis measures the positive, so the stages it starts must run again.
    film: FilmSource,
    /// The capture sharpening the RAW stage deconvolves with: its four
    /// controls with [`SharpenMethod::Deconvolution`] and an Amount above 0,
    /// otherwise none.
    capture_deconvolution: Option<[f32; 4]>,
}

impl RawStageControls {
    /// `ExposureParams` is destructured without `..`, so adding a field to it fails to
    /// compile here until it is classified: a RAW-stage control goes into the struct, a
    /// later-stage setting is bound to `_`.
    fn of(params: &ExposureParams) -> Self {
        let ExposureParams {
            black_point,
            exposure: _,
            contrast: _,
            sigmoid: _,
            // Read past the RAW stage, by the scene source and the tone mapper.
            scene_rendering: _,
            profile_tone_curve: _,
            white_balance,
            raster_temperature: _,
            hue: _,
            saturation: _,
            vibrance: _,
            treatment: _,
            brightness: _,
            parametric_curve: _,
            tone_curve: _,
            tone_curve_response: _,
            tone_curve_red: _,
            tone_curve_green: _,
            tone_curve_blue: _,
            chroma_denoise,
            luminance_denoise,
            denoise_detail,
            denoise_quality,
            ai_denoise_enabled,
            ai_denoise_amount,
            // Changes the source the stages read, which renderers prepare
            // again (`SourceCorrections`), rather than a stage.
            hot_pixel_removal: _,
            demosaic_mode,
            dual_threshold,
            frequency_chroma,
            highlight_method,
            highlight_clip,
            highlight_reconstruction,
            chromatic_aberration,
            film,
            highlights: _,
            shadows: _,
            highlights_response: _,
            legacy_whites: _,
            legacy_shadows: _,
            whites: _,
            blacks: _,
            blacks_response: _,
            texture: _,
            clarity: _,
            dehaze: _,
            added_haze_response: _,
            // Deconvolution runs in the RAW stage, the legacy sharpening in
            // the output stage (`capture_deconvolution`).
            sharpen_amount: _,
            sharpen_radius: _,
            sharpen_detail: _,
            sharpen_masking: _,
            sharpen_method: _,
            hsl_hue: _,
            mixer_hue_response: _,
            hsl_saturation: _,
            legacy_hsl_saturation: _,
            hsl_luminance: _,
            monochrome_mix: _,
            point_colors: _,
            point_color_visualize: _,
            color_grading: _,
            calibration: _,
            // Renderers receive the settings with every card on
            // (`ExposureParams::applied`).
            cards_off: _,
            // Settled before anything renders (`LoadedRaw::settle_detail`).
            detail_pending: _,
        } = *params;
        Self {
            black_point,
            white_balance,
            chroma_denoise,
            luminance_denoise,
            denoise_detail,
            denoise_quality,
            ai_denoise_enabled,
            ai_denoise_amount,
            demosaic_mode,
            dual_threshold,
            frequency_chroma,
            highlight_method,
            highlight_clip,
            highlight_reconstruction,
            chromatic_aberration,
            film,
            capture_deconvolution: (params.sharpen_method == SharpenMethod::Deconvolution
                && params.sharpen_amount > 0.0)
                .then_some([
                    params.sharpen_amount,
                    params.sharpen_radius,
                    params.sharpen_detail,
                    params.sharpen_masking,
                ]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{build_region_proxy, build_region_proxy_until, ProxySpec};
    use crate::pipeline::{
        CameraProfile, CfaKind, CompactPixelMap, LoadedRaw, RasterClipping, SensorSaturation,
    };

    fn test_raster(width: u32, height: u32) -> LoadedRaw {
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                rgb.extend_from_slice(&[x as f32, y as f32, (x + y) as f32]);
            }
        }
        LoadedRaw::from_scene_linear_rec2020(width, height, rgb).unwrap()
    }

    fn test_raw(width: u32, height: u32) -> LoadedRaw {
        let pixels = (0..width * height)
            .map(|value| value as u16)
            .collect::<Vec<_>>();
        LoadedRaw {
            width,
            height,
            source_extent: [width, height],
            camera_make: "Test".to_owned(),
            camera_model: String::new(),
            lens_make: String::new(),
            lens_model: String::new(),
            makernote_lens_model: String::new(),
            focal_length: 0.0,
            aperture: 0.0,
            focus_distance: 0.0,
            capture_metadata: Default::default(),
            cfa_kind: CfaKind::Bayer,
            raw_pixels: pixels.into(),
            binned_sensor: None,
            scene_linear_raster: None,
            raster_clipping: RasterClipping::None,
            scene_referred_raster: false,
            color_indices: CompactPixelMap::dense(
                width,
                height,
                vec![0; (width * height) as usize],
            ),
            wb_coeffs: [1.0; 4],
            profile_color: std::sync::Arc::new(crate::pipeline::ProfileColor {
                cam_to_srgb: [[0.0; 4]; 3],
                camera_profile: CameraProfile::default(),
                profile_choice: crate::pipeline::CameraProfileChoice::EmbeddedMatrix,
                white_balance_model: None,
            }),
            color_source: None,
            black_levels: [0.0; 4],
            black_levels_per_pixel: CompactPixelMap::dense(
                width,
                height,
                vec![0.0; (width * height) as usize],
            ),
            white_levels: [1023.0; 4],
            sensor_saturation: SensorSaturation::AT_WHITE,
            noise_profile: crate::pipeline::NoiseProfile::default(),
            available_camera_profiles: Vec::new(),
            lens_geometry: None,
            embedded_lens_warp: None,
            lens_shading: None,
            lateral_chromatic_aberration: crate::pipeline::LateralChromaticAberration::NONE,
            capture_radius: crate::pipeline::FALLBACK_CAPTURE_RADIUS,
            ai_denoised: std::sync::Arc::new(std::sync::RwLock::new(None)),
            highlight_model_cache: Default::default(),
            highlight_source_identity: Default::default(),
            highlight_reference_source: true,
        }
    }

    #[test]
    fn a_cancelled_proxy_build_gives_up_and_a_live_one_matches_the_plain_build() {
        use std::sync::atomic::AtomicBool;
        let spec = ProxySpec { max_edge: 32 };
        for raw in [test_raster(96, 64), test_raw(96, 64)] {
            let raster = raw.is_pre_demosaiced_raster();
            assert!(
                build_region_proxy_until(&raw, 8, 4, 80, 56, spec, &AtomicBool::new(true))
                    .is_none(),
                "raster={raster}"
            );
            let built = build_region_proxy_until(&raw, 8, 4, 80, 56, spec, &AtomicBool::new(false))
                .expect("a flag that is not set does not cancel the build");
            let plain = build_region_proxy(&raw, 8, 4, 80, 56, spec);
            assert_eq!(
                (built.width, built.height),
                (plain.width, plain.height),
                "raster={raster}"
            );
            if raster {
                assert_eq!(built.scene_linear_raster(), plain.scene_linear_raster());
            } else {
                let binned = |raw: &LoadedRaw| raw.binned_sensor.as_ref().unwrap().rgb().to_vec();
                assert_eq!(binned(&built), binned(&plain));
            }
        }
    }
}
