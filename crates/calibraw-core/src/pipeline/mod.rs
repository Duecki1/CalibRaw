mod adjustment_blend;
pub mod adjustment_groups;
pub use adjustment_groups::{AdjustmentGroup, AdjustmentGroupSet};
pub mod alignment;
pub mod basicadj;
mod calibration;
pub mod camera_look;
mod capture_sharpening;
mod card_switches;
pub use card_switches::{CardSwitch, CardSwitches};
mod chromatic_aberration;
pub mod color_profile;
mod display_raster;
mod exif_metadata;
pub use exif_metadata::{load_focal_length_35mm, ExifIfd, PreservedExifField};
pub mod film_negative;
pub mod focus;
pub mod focus_stack;
pub mod geometry;
pub mod graphics;
pub mod hdr;
mod lens_correction;
mod lens_shading;
pub mod lensfun;
pub mod local_white_balance;
mod mask_region;
pub mod masks;
mod mosaic_resample;
pub mod noise;
mod output_color;
pub mod panorama;
mod parametric_curve;
pub use parametric_curve::ParametricCurve;
pub mod point_color;
pub mod processing;
mod pyramid;
pub mod raw_loader;
pub mod remove;
mod rendered_loader;
mod scene_depth;
pub use scene_depth::{DepthSelectionMap, DisparityMap, SceneCamera, SceneDepth};
mod scene_normals;
mod scratch_pool;
mod sensor_defects;
pub use sensor_defects::{remove_hot_pixels, HotPixelSurvey, RecurringHotPixels};
pub mod sigmoid;
mod source_corrections;
pub use source_corrections::SourceCorrections;
pub mod source_format;
pub mod stack;
mod tiff_loader;
pub(crate) use tiff_loader::is_tiff_path;
pub use tiff_loader::EXPORT_SOFTWARE;
pub(crate) use tiff_loader::{dng_decodes_as_in_1_6, tiff_stored_upright};
pub mod white_balance_presets;

pub use basicadj::{
    temperature_kelvin_from_offset, temperature_offset_from_kelvin, white_balance_tint_from_offset,
    white_balance_tint_offset, AddedHazeResponse, ColorGradeWheel, ColorGrading, DemosaicMode,
    ExposureParams, HighlightReconstructionMethod, HighlightsResponse, MixerHueResponse,
    PointCurve, ProfileToneCurve, SharpenMethod, ToneResponse, Treatment, WhiteBalance,
    GLOBAL_TEMPERATURE_LIMIT, GLOBAL_TINT_OFFSET_LIMIT, HSL_HUE_LIMIT, HUE_ROTATION_LIMIT_DEGREES,
    MAX_POINT_CURVE_POINTS, MAX_TEMPERATURE_KELVIN, MAX_WHITE_BALANCE_TINT, MIN_TEMPERATURE_KELVIN,
    MIN_WHITE_BALANCE_TINT,
};
pub use calibration::{Calibration, PrimaryCalibration, CALIBRATION_LIMIT};
pub use capture_sharpening::{
    auto_contrast_threshold, capture_deconvolution_support, capture_kernel_radius,
    measure_capture_radius, CaptureDeconvolution, CAPTURE_DECONVOLUTION_MAX_SUPPORT,
    CAPTURE_EDGE_MASK_REACH, CAPTURE_MASK_BLUR_REACH, CAPTURE_PREPARE_REACH,
    CAPTURE_SMALL_KERNEL_SIGMA, FALLBACK_CAPTURE_RADIUS, MAX_CAPTURE_ITERATIONS,
    MAX_CAPTURE_RADIUS, MIN_CAPTURE_RADIUS,
};
pub use chromatic_aberration::{LateralChannel, LateralChromaticAberration, MAX_LATERAL_SHIFT};
pub use color_profile::{
    CameraProfile, DcpMatrixSet, DcpProfile, HsvMap, ProfileEncoding, ToneCurve,
};
pub use film_negative::{FilmNegative, FilmSettlement, FilmSource, FilmStock};
pub use geometry::{
    estimate_perspective, estimate_straighten_rotation, solve_guided_perspective,
    transform_thumbnail_geometry, transform_thumbnail_geometry_with_lens, CropAspectRatio,
    GeometryMapping, GeometryTransform, Homography, LensGeometryMap, LineAnalysisImage,
    PerspectiveCorrection, PerspectiveEstimate, PerspectiveGuide, StraightenEstimate,
};
pub use lens_correction::{
    apply_lens_correction, EmbeddedLensWarp, FramePlacement, LensCorrection, ManualLensCorrection,
    ManualLensModel, WarpPlane,
};
pub use lens_shading::{LensShadingMap, LensVignetting};
pub use lensfun::{
    apply_lensfun_correction, lensfun_catalog, LensfunCatalog, LensfunCorrections, LensfunLens,
};
pub use local_white_balance::{
    LocalWhiteBalanceMap, LOCAL_WHITE_BALANCE_MAX_EDGE, LOCAL_WHITE_BALANCE_MAX_LOG_CHROMA,
    LOCAL_WHITE_BALANCE_MAX_WORDS,
};
pub use mask_region::{mask_region_texture_extent, mask_source_region_uv};
pub use masks::{
    effect_lanes, effect_params, effect_places, export_mask_atlas_edge,
    export_mask_atlas_edge_limit, lightness_to_luminance, luminance_range_weight,
    luminance_to_lightness, mask_atlas_edge, object_prompt_coverage, path_outline_points,
    rasterize_brush_dabs, Area, BlurEffectSettings, BokehShape, BrushDab, BrushMode,
    ColorFringeEffectSettings, ColorFringeStyle, ColorLane, ContentDependencies,
    DefocusEffectSettings, DepthRangeScale, DepthRangeSettings, EdgeGlowEffectSettings,
    EffectComponent, EffectControl, EffectControls, EffectDetails, EffectFamily, EffectInstances,
    EffectLanes, EffectOption, EffectPass, EffectReach, EffectSettings, EffectSettingsVisitor,
    EffectStyle, FogEffectSettings, GlowEffectSettings, GlowShape, GlowSplitMode, GlowStyle,
    GrainEffectSettings, HalationEffectSettings, ImageEffectSettings, ImageItem, Lane, LaneName,
    LegacyHighlightGlowEffectSettings, LensBlurEffectSettings, LightColorMode,
    LightRaysEffectSettings, LightShaftSource, LightShaftsEffectSettings, LightShaftsMode,
    LocalAdjustments, LocalMask, MaskCombineMode, MaskCommon, MaskComponent, MaskEffect,
    MaskEffectCategory, MaskEffectSettings, MaskGeometry, MaskImage, MaskKind, MaskNames,
    MaskOutput, MaskOutputError, MaskRegion, MaskRgbImage, MaskStack, MotionBlurEffectSettings,
    NeonEffectSettings, ObjectSource, ObjectStroke, PackContext, PathPoint, PersonPart,
    PixelateEffectSettings, RadialBlurEffectSettings, RadialBlurMode, ReachGroup, RefineArea,
    RefineItem, RelightEffectSettings, RelightLight, SceneNeed, SceneNeeds, SceneNormalEncoding,
    SceneNormals, SharpenEffectSettings, SmokeEffectSettings, StarPoints, StyledGlowEffectSettings,
    SubjectRefinement, SurfaceEffectSettings, TextBlock, TextEffectSettings,
    TiltShiftEffectSettings, VignetteEffectSettings, DEFAULT_COLOR_TOLERANCE,
    LUMINANCE_FEATHER_MAX, LUMINANCE_FEATHER_WIDTH, MAX_EFFECT_COMPONENTS, MAX_EFFECT_INSTANCES,
    MAX_LOCAL_MASKS, MAX_MASK_COMPONENTS, MAX_MASK_PEOPLE, MAX_PATH_POINTS, OPTION_COUNT,
};
pub use noise::{AdaptiveDetailDefaults, DenoiseQuality, NoiseProfile};
pub use output_color::{
    linear_rec2020_icc_colorants, OutputColorSpace, OutputTransfer, OutputTransform,
    ICC_PCS_D50_XYZ,
};
pub use point_color::{PointColor, PointColorRange, PointColors, MAX_POINT_COLORS};
pub use processing::{
    affected_look_stage, affected_stage, build_proxy, build_region_proxy, build_region_proxy_until,
    color_denoise_active_scales, color_denoise_support, crop_raw, downscale_display_rgba8,
    extract_padded_tile, extract_padded_tile_into, keeps_tone_statistics, move_padded_tile,
    proxy_detail_edge, reads_full_image_maps, required_export_tile_halo, ExportTile,
    ProcessingStage, ProxySpec, TilePlan, TileSpec, ToneGuide, CAPTURE_SHARPEN_SUPPORT,
    CA_WINDOW_RADIUS, CHROMATIC_ABERRATION_SUPPORT, COLOR_DENOISE_SCALE_REACH, COLOR_MIXER_SUPPORT,
    DETAIL_CLARITY_SUPPORT, DETAIL_TEXTURE_SUPPORT, EXPORT_TILE_HALO, GLOW_SUPPORT,
    HAZE_BOX_SUPPORT, HAZE_GUIDE_SUPPORT, MASK_DENOISE_LEVEL_REACH, MASK_DENOISE_SUPPORT,
    MAX_RESOLUTION_SCALE, MIN_EXPORT_TILE_HALO, SURFACE_SUPPORT, TONE_GUIDE_CELL_SIZE,
    TONE_GUIDE_RADIUS_CELLS, TONE_GUIDE_SUPPORT,
};
pub use raw_loader::{
    decodes_as_raster, is_supported_raw_path, is_unsupported_raw_error,
    load_raw_display_dimensions, load_raw_display_metadata, load_raw_embedded_thumbnail,
    load_raw_file, load_raw_file_with_dcp, load_raw_file_with_profile_config,
    load_raw_file_with_profile_selection, load_raw_small_preview, load_raw_thumbnail,
    load_raw_thumbnail_with_display_metadata, reflect_index, refused_format, AiDenoisedImage,
    BinnedClipping, BinnedSensor, CameraColorModel, CameraProfileCandidate, CameraProfileChoice,
    CameraProfileMode, CameraWhiteBalanceModel, CaptureMetadata, CfaKind, CompactPixelMap,
    DngColorEndpoint, HighlightModel, LinearSampleFormat, LoadedRaw, PixelLayout, ProfileColor,
    ProfileColorSource, RasterClipping, RawDisplayMetadata, RawThumbnail, RefusedFormat,
    SensorSamples, SensorSaturation, WhiteBalanceRanges, SUPPORTED_RAW_EXTENSIONS,
};
pub use raw_loader::{
    invalidate_dcp_profile_index, prewarm_dcp_profile_index, profiles_share_style,
    take_dcp_profile_limit_notice,
};
pub use remove::{
    adaptive_remove_dilation, canonical_remove_scene_to_pipeline_scene, is_ai_edited,
    pipeline_scene_to_canonical_remove_scene, pipeline_scene_to_working_rec2020,
    plan_remove_passes, rasterize_remove_brush, remove_model_srgb_to_canonical_scene,
    remove_model_view_gain, remove_scene_to_model_srgb, remove_scene_white_balance,
    working_rec2020_to_canonical_remove_scene, NativeRect, RemoveArea, RemoveBrushPoint,
    RemoveBrushStroke, RemoveEditState, RemoveMask, RemovePass, RemovePatch, RemoveSelection,
    RemoveStroke, RemoveTarget, RetouchAlignment, RetouchStroke, RetouchTool, BIG_LAMA_INPUT_EDGE,
    REMOVE_AREA_KINDS, REMOVE_MAX_PATCHES_PER_STROKE, REMOVE_MAX_POINTS_PER_STROKE,
    REMOVE_MAX_STROKES, REMOVE_SEAM_BAND,
};
pub use sigmoid::{SceneRendering, SigmoidColorProcessing, SigmoidParams};
pub use source_format::{
    is_camera_raw_path, is_supported_image_path, supported_image_extensions, RenderedImageFormat,
    SUPPORTED_RENDERED_EXTENSIONS,
};
pub use white_balance_presets::WhiteBalancePreset;

/// The logical RGB channel (0 red, 1 green, 2 blue) recorded by CFA index
/// `cfa_index`: both Bayer greens map to green.
#[inline]
pub(crate) const fn cfa_rgb_channel(cfa_index: u8) -> usize {
    match cfa_index {
        0 => 0,
        2 => 2,
        _ => 1,
    }
}

/// Least common multiple of two positive pattern lengths, clamping zero to 1
/// and saturating to `usize::MAX` on overflow.
pub(crate) fn lcm_usize(a: usize, b: usize) -> usize {
    let (a, b) = (a.max(1), b.max(1));
    let (mut x, mut y) = (a, b);
    while y != 0 {
        let remainder = x % y;
        x = y;
        y = remainder;
    }
    (a / x).saturating_mul(b)
}
