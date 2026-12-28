//! Every WGSL source the processing pipeline compiles, declared once.
//!
//! Composable modules are registered with naga_oil, in dependency order,
//! under an import path derived from the file name (`xtrans/seed.wgsl` is
//! imported as `calibraw::xtrans::seed`). Entry shaders become
//! `wgpu::ShaderModule`s. Sources marked `work_format` declare their storage
//! textures with the `CALIBRAW_WORK_FORMAT` marker and are specialized to the
//! processing quality's work format before use.

use super::effect_wgsl;
use crate::pipeline::CfaKind;
use std::borrow::Cow;

/// A WGSL file compiled into the binary.
#[derive(Clone, Copy, Debug)]
pub(super) struct ShaderSource {
    /// Path below `src/shaders/`.
    pub(super) file_name: &'static str,
    /// The file's own text.
    pub(super) text: &'static str,
    /// Files appended to this one to form a single module.
    appended: &'static [ShaderSource],
    /// WGSL generated from Rust declarations, appended last.
    generated: Option<fn() -> String>,
}

impl ShaderSource {
    /// The complete module: this file followed by its appended files and its
    /// generated WGSL.
    pub(super) fn module_text(&self) -> Cow<'static, str> {
        if self.appended.is_empty() && self.generated.is_none() {
            return Cow::Borrowed(self.text);
        }
        let mut text = String::from(self.text);
        for part in self.appended {
            text.push('\n');
            text.push_str(part.text);
        }
        if let Some(generate) = self.generated {
            text.push('\n');
            text.push_str(&generate());
        }
        Cow::Owned(text)
    }

    /// The naga_oil import path other modules use, e.g. `calibraw::tonemap`.
    pub(super) fn import_path(&self) -> String {
        format!(
            "calibraw::{}",
            self.file_name.trim_end_matches(".wgsl").replace('/', "::")
        )
    }
}

macro_rules! wgsl {
    ($file:literal) => {
        wgsl!($file, &[])
    };
    ($file:literal, $appended:expr) => {
        wgsl!($file, $appended, None)
    };
    ($file:literal, $appended:expr, $generated:expr) => {
        ShaderSource {
            file_name: $file,
            text: include_str!(concat!("../../shaders/", $file)),
            appended: $appended,
            generated: $generated,
        }
    };
}

pub(super) const COMMON: ShaderSource = wgsl!("common.wgsl");
pub(super) const COLOR: ShaderSource = wgsl!("color.wgsl");
pub(super) const NOISE: ShaderSource = wgsl!("noise.wgsl");
pub(super) const RAW_SAMPLING: ShaderSource = wgsl!("raw_sampling.wgsl");
pub(super) const PROFILE: ShaderSource = wgsl!("profile.wgsl");
pub(super) const LOOK_LUT: ShaderSource = wgsl!("look_lut.wgsl");
pub(super) const BASIC_ADJUSTMENTS: ShaderSource = wgsl!("basic_adjustments.wgsl");
pub(super) const SCENE_SOURCE: ShaderSource = wgsl!("scene_source.wgsl");
pub(super) const HAZE: ShaderSource = wgsl!("haze.wgsl");
pub(super) const TONE_COMMON: ShaderSource = wgsl!("tone_common.wgsl");
pub(super) const TONEMAP: ShaderSource = wgsl!("tonemap.wgsl");
pub(super) const NOISE_CA_FINISH: ShaderSource = wgsl!("noise_ca_finish.wgsl");
pub(super) const DUAL_DEMOSAIC: ShaderSource = wgsl!("dual_demosaic.wgsl");
pub(super) const DETAIL_UTILS: ShaderSource = wgsl!("detail_utils.wgsl");
pub(super) const DETAIL_CAPTURE: ShaderSource = wgsl!("detail_capture.wgsl");
pub(super) const DETAIL_SCALE_SPACE: ShaderSource = wgsl!("detail_scale_space.wgsl");
pub(super) const CFA_LINEAR: ShaderSource = wgsl!("cfa_linear.wgsl");
pub(super) const XTRANS_MARKESTEIJN: ShaderSource = wgsl!("xtrans/markesteijn.wgsl");
pub(super) const SCENE_CAMERA: ShaderSource = wgsl!("scene/camera.wgsl");
pub(super) const SCENE_BAKE_COMMON: ShaderSource = wgsl!("scene/bake_common.wgsl");
pub(super) const SCENE_LIGHTS_COMMON: ShaderSource = wgsl!("scene/lights_common.wgsl");
/// The scene's geometry per pixel, which depth effects read (scene/geometry.wgsl).
pub(super) const SCENE_GEOMETRY: ShaderSource = wgsl!("scene/geometry.wgsl");

pub(super) const MASK_EFFECT_API: ShaderSource = wgsl!("mask_effects/effect_api.wgsl");
pub(super) const MASK_DEFOCUS: ShaderSource = wgsl!("mask_effects/defocus.wgsl");
pub(super) const MASK_LEGACY_LENS_BLUR: ShaderSource = wgsl!("mask_effects/legacy/lens_blur.wgsl");
pub(super) const MASK_MOTION_BLUR: ShaderSource = wgsl!("mask_effects/motion_blur.wgsl");
pub(super) const MASK_RADIAL_BLUR: ShaderSource = wgsl!("mask_effects/radial_blur.wgsl");
pub(super) const MASK_TILT_SHIFT: ShaderSource = wgsl!("mask_effects/tilt_shift.wgsl");
pub(super) const MASK_BLUR: ShaderSource = wgsl!("mask_effects/blur.wgsl");
pub(super) const MASK_EDGE_GLOW: ShaderSource = wgsl!("mask_effects/edge_glow.wgsl");
pub(super) const MASK_GLOW: ShaderSource = wgsl!("mask_effects/glow.wgsl");
pub(super) const MASK_STYLED_GLOW: ShaderSource = wgsl!("mask_effects/styled_glow.wgsl");
pub(super) const MASK_LEGACY_HIGHLIGHT_GLOW: ShaderSource =
    wgsl!("mask_effects/legacy/highlight_glow.wgsl");
pub(super) const MASK_LEGACY_HALATION: ShaderSource = wgsl!("mask_effects/legacy/halation.wgsl");
pub(super) const MASK_NEON: ShaderSource = wgsl!("mask_effects/neon.wgsl");
pub(super) const MASK_PIXELATE: ShaderSource = wgsl!("mask_effects/pixelate.wgsl");
pub(super) const MASK_COLOR_FRINGE: ShaderSource = wgsl!("mask_effects/color_fringe.wgsl");
pub(super) const MASK_LEGACY_LIGHT_RAYS: ShaderSource =
    wgsl!("mask_effects/legacy/light_rays.wgsl");
pub(super) const MASK_LIGHT_SHAFTS: ShaderSource = wgsl!("mask_effects/light_shafts.wgsl");
pub(super) const MASK_LIGHT_SHAFTS_FLAT: ShaderSource =
    wgsl!("mask_effects/light_shafts_flat.wgsl");
pub(super) const MASK_SCENE_ENVIRONMENT: ShaderSource =
    wgsl!("mask_effects/scene_environment.wgsl");
pub(super) const MASK_SCENE_LIGHTS: ShaderSource = wgsl!("mask_effects/scene_lights.wgsl");
pub(super) const MASK_SCENE_EMISSION: ShaderSource = wgsl!("mask_effects/scene_emission.wgsl");
pub(super) const MASK_MEDIUM: ShaderSource = wgsl!("mask_effects/medium.wgsl");
pub(super) const MASK_FOG: ShaderSource = wgsl!("mask_effects/fog.wgsl");
pub(super) const MASK_SMOKE: ShaderSource = wgsl!("mask_effects/smoke.wgsl");
pub(super) const MASK_RELIGHT: ShaderSource = wgsl!("mask_effects/relight.wgsl");
pub(super) const MASK_GRAPHICS: ShaderSource = wgsl!("mask_effects/graphics.wgsl");
pub(super) const MASK_FILM_FINISH: ShaderSource = wgsl!("mask_effects/film_finish.wgsl");

/// Every mask effect and the scene they read (`MASK_SCENE_*`), compiled as one
/// module because the effects share its helpers and the effect passes dispatch
/// to them. The effect registry adds its IDs, lanes and the creative pass's
/// dispatch (effect_wgsl.rs).
pub(super) const CREATIVE_EFFECTS: ShaderSource = wgsl!(
    "creative_effects.wgsl",
    &[
        MASK_EFFECT_API,
        MASK_DEFOCUS,
        MASK_MOTION_BLUR,
        MASK_RADIAL_BLUR,
        MASK_TILT_SHIFT,
        MASK_BLUR,
        MASK_EDGE_GLOW,
        MASK_GLOW,
        MASK_STYLED_GLOW,
        MASK_NEON,
        MASK_PIXELATE,
        MASK_COLOR_FRINGE,
        MASK_LEGACY_LIGHT_RAYS,
        MASK_LIGHT_SHAFTS,
        MASK_LIGHT_SHAFTS_FLAT,
        MASK_SCENE_ENVIRONMENT,
        MASK_SCENE_LIGHTS,
        MASK_SCENE_EMISSION,
        MASK_MEDIUM,
        MASK_FOG,
        MASK_SMOKE,
        MASK_RELIGHT,
        MASK_GRAPHICS,
        MASK_FILM_FINISH,
        // Legacy effects (mask_effects/legacy/), replaced by rebuilt ones.
        MASK_LEGACY_HIGHLIGHT_GLOW,
        MASK_LEGACY_HALATION,
        MASK_LEGACY_LENS_BLUR,
    ],
    Some(effect_wgsl::registry_wgsl)
);

pub(super) const HIGHLIGHTS: ShaderSource = wgsl!("highlights.wgsl");
pub(super) const BAYER_RCD_P1: ShaderSource = wgsl!("pass1.wgsl");
pub(super) const BAYER_RCD_P2: ShaderSource = wgsl!("pass2.wgsl");
pub(super) const BAYER_RCD_P3: ShaderSource = wgsl!("pass3.wgsl");
pub(super) const BAYER_RCD_P4: ShaderSource = wgsl!("pass4.wgsl");
pub(super) const DUAL_DEMOSAIC_DETAIL: ShaderSource = wgsl!("dual_demosaic_detail.wgsl");
pub(super) const XTRANS_DEMOSAIC: ShaderSource = wgsl!("xtrans_demosaic.wgsl");
pub(super) const XTRANS_FINISH: ShaderSource = wgsl!("xtrans_finish.wgsl");
pub(super) const RASTER_FINISH: ShaderSource = wgsl!("raster_finish.wgsl");
pub(super) const COLOR_DENOISE: ShaderSource = wgsl!("color_denoise.wgsl");
pub(super) const MASK_DENOISE: ShaderSource = wgsl!("mask_denoise.wgsl");
pub(super) const CHROMATIC_ABERRATION: ShaderSource = wgsl!("chromatic_aberration.wgsl");
pub(super) const CAPTURE_DECONVOLUTION: ShaderSource = wgsl!("capture_deconvolution.wgsl");
pub(super) const TONE_ANALYSIS: ShaderSource = wgsl!("tone_analysis.wgsl");
pub(super) const HAZE_ANALYSIS: ShaderSource = wgsl!("haze_analysis.wgsl");
pub(super) const SCENE_ADJUSTMENTS: ShaderSource = wgsl!("scene_adjustments.wgsl");
pub(super) const VIEW_TRANSFORM: ShaderSource = wgsl!("view_transform.wgsl");
pub(super) const REMOVE_COMPOSITE: ShaderSource = wgsl!("remove_composite.wgsl");
/// Export geometry, compiled outside the processing pipeline (geometry_resample.rs).
pub(super) const GEOMETRY_RESAMPLE: ShaderSource = wgsl!("geometry_resample.wgsl");
/// Export output finishing, compiled outside the processing pipeline (output_finish.rs).
pub(super) const OUTPUT_FINISH: ShaderSource = wgsl!("output_finish.wgsl");
pub(super) const PREVIEW_HISTOGRAM: ShaderSource = wgsl!("preview_histogram.wgsl");
pub(super) const PREVIEW_CLIPPING: ShaderSource = wgsl!("preview_clipping.wgsl");
/// The scene bake's accumulation, a pass of the processing pipeline, and its
/// own passes (pipeline/gpu/scene/).
pub(super) const SCENE_BAKE_ACCUMULATE: ShaderSource = wgsl!("scene/bake_accumulate.wgsl");
pub(super) const SCENE_BAKE_DEPTH: ShaderSource = wgsl!("scene/bake_depth.wgsl");
pub(super) const SCENE_BAKE_FOCUS: ShaderSource = wgsl!("scene/bake_focus.wgsl");
pub(super) const SCENE_BAKE_COVERAGE: ShaderSource = wgsl!("scene/bake_coverage.wgsl");
pub(super) const SCENE_BAKE_LAYERS: ShaderSource = wgsl!("scene/bake_layers.wgsl");
pub(super) const SCENE_BAKE_MIPS: ShaderSource = wgsl!("scene/bake_mips.wgsl");
/// The light bake's passes (pipeline/gpu/scene/lights.rs).
pub(super) const SCENE_SHADOW_RASTER: ShaderSource = wgsl!("scene/shadow_raster.wgsl");
pub(super) const SCENE_VISIBILITY: ShaderSource = wgsl!("scene/visibility.wgsl");
pub(super) const SCENE_AIR_LIGHT: ShaderSource = wgsl!("scene/air_light.wgsl");

/// A module other shaders import.
pub(super) struct ComposableModule {
    pub(super) source: ShaderSource,
    /// Registered only for this sensor layout.
    pub(super) sensor: Option<CfaKind>,
    /// Specialize `CALIBRAW_WORK_FORMAT` markers before registering.
    pub(super) work_format: bool,
}

const fn module(source: ShaderSource) -> ComposableModule {
    ComposableModule {
        source,
        sensor: None,
        work_format: false,
    }
}

const fn xtrans_module(source: ShaderSource) -> ComposableModule {
    ComposableModule {
        source,
        sensor: Some(CfaKind::XTrans),
        work_format: false,
    }
}

/// Composable modules in registration order: a module may only import
/// modules listed before it.
pub(super) const COMPOSABLE_MODULES: [ComposableModule; 24] = [
    module(COMMON),
    module(COLOR),
    module(NOISE),
    module(RAW_SAMPLING),
    module(CFA_LINEAR),
    xtrans_module(XTRANS_MARKESTEIJN),
    module(PROFILE),
    module(SCENE_CAMERA),
    module(SCENE_BAKE_COMMON),
    module(SCENE_LIGHTS_COMMON),
    module(LOOK_LUT),
    module(BASIC_ADJUSTMENTS),
    module(SCENE_SOURCE),
    module(HAZE),
    module(TONE_COMMON),
    module(TONEMAP),
    module(NOISE_CA_FINISH),
    ComposableModule {
        source: DUAL_DEMOSAIC,
        sensor: None,
        work_format: true,
    },
    module(DETAIL_UTILS),
    module(DETAIL_CAPTURE),
    ComposableModule {
        source: SCENE_ADJUSTMENTS,
        sensor: None,
        work_format: true,
    },
    ComposableModule {
        source: DETAIL_SCALE_SPACE,
        sensor: None,
        work_format: true,
    },
    module(SCENE_GEOMETRY),
    module(CREATIVE_EFFECTS),
];

/// A shader compiled into its own `wgpu::ShaderModule`.
#[derive(Clone, Copy, Debug)]
pub(super) struct EntryShader {
    pub(super) label: &'static str,
    pub(super) source: ShaderSource,
    /// Specialize `CALIBRAW_WORK_FORMAT` markers before compiling.
    pub(super) work_format: bool,
    /// Compiled only for this sensor layout.
    pub(super) sensor: Option<CfaKind>,
}

impl EntryShader {
    /// Whether a pipeline for `cfa_kind` compiles this shader.
    pub(super) fn applies_to(&self, cfa_kind: CfaKind) -> bool {
        self.sensor.is_none_or(|sensor| sensor == cfa_kind)
    }
}

const fn entry(
    label: &'static str,
    source: ShaderSource,
    work_format: bool,
    sensor: Option<CfaKind>,
) -> EntryShader {
    EntryShader {
        label,
        source,
        work_format,
        sensor,
    }
}

pub(super) const HIGHLIGHTS_ENTRY: EntryShader =
    entry("calibraw highlight module", HIGHLIGHTS, true, None);
pub(super) const BAYER_RCD_P1_ENTRY: EntryShader = entry(
    "calibraw Bayer RCD pass 1",
    BAYER_RCD_P1,
    true,
    Some(CfaKind::Bayer),
);
pub(super) const BAYER_RCD_P2_ENTRY: EntryShader = entry(
    "calibraw Bayer RCD pass 2",
    BAYER_RCD_P2,
    true,
    Some(CfaKind::Bayer),
);
pub(super) const BAYER_RCD_P3_ENTRY: EntryShader = entry(
    "calibraw Bayer RCD pass 3",
    BAYER_RCD_P3,
    true,
    Some(CfaKind::Bayer),
);
pub(super) const BAYER_RCD_P4_ENTRY: EntryShader = entry(
    "calibraw Bayer RCD pass 4",
    BAYER_RCD_P4,
    true,
    Some(CfaKind::Bayer),
);
pub(super) const DUAL_DEMOSAIC_DETAIL_ENTRY: EntryShader = entry(
    "calibraw dual demosaic detail",
    DUAL_DEMOSAIC_DETAIL,
    true,
    None,
);
pub(super) const XTRANS_DEMOSAIC_ENTRY: EntryShader = entry(
    "calibraw grouped X-Trans demosaic",
    XTRANS_DEMOSAIC,
    true,
    Some(CfaKind::XTrans),
);
pub(super) const XTRANS_FINISH_ENTRY: EntryShader = entry(
    "calibraw X-Trans finish",
    XTRANS_FINISH,
    true,
    Some(CfaKind::XTrans),
);
pub(super) const RASTER_FINISH_ENTRY: EntryShader =
    entry("calibraw raster finish", RASTER_FINISH, true, None);
pub(super) const COLOR_DENOISE_ENTRY: EntryShader = entry(
    "calibraw multiscale color denoise",
    COLOR_DENOISE,
    true,
    None,
);
pub(super) const CHROMATIC_ABERRATION_ENTRY: EntryShader = entry(
    "calibraw chromatic aberration",
    CHROMATIC_ABERRATION,
    true,
    None,
);
pub(super) const CAPTURE_DECONVOLUTION_ENTRY: EntryShader = entry(
    "calibraw capture deconvolution",
    CAPTURE_DECONVOLUTION,
    true,
    None,
);
pub(super) const TONE_ANALYSIS_ENTRY: EntryShader =
    entry("calibraw tone analysis", TONE_ANALYSIS, false, None);
pub(super) const HAZE_ANALYSIS_ENTRY: EntryShader =
    entry("calibraw haze analysis", HAZE_ANALYSIS, false, None);
pub(super) const SCENE_ADJUSTMENTS_ENTRY: EntryShader =
    entry("calibraw scene adjustments", SCENE_ADJUSTMENTS, true, None);
pub(super) const MASK_DENOISE_ENTRY: EntryShader =
    entry("calibraw mask denoise", MASK_DENOISE, true, None);
pub(super) const CREATIVE_EFFECTS_ENTRY: EntryShader =
    entry("calibraw creative effects", CREATIVE_EFFECTS, false, None);
pub(super) const VIEW_TRANSFORM_ENTRY: EntryShader =
    entry("calibraw view transform", VIEW_TRANSFORM, false, None);
/// Compiled directly with wgpu (it imports nothing), outside the composer.
pub(super) const REMOVE_COMPOSITE_ENTRY: EntryShader = entry(
    "calibraw Remove composite shader",
    REMOVE_COMPOSITE,
    true,
    None,
);

/// Compiled directly with wgpu (it imports nothing), outside the composer.
pub(super) const GEOMETRY_RESAMPLE_ENTRY: EntryShader = entry(
    "calibraw export geometry shader",
    GEOMETRY_RESAMPLE,
    false,
    None,
);

/// Composed from `COMMON`, `COLOR` and `PROFILE` alone (output_finish.rs).
pub(super) const OUTPUT_FINISH_ENTRY: EntryShader = entry(
    "calibraw export output finishing shader",
    OUTPUT_FINISH,
    false,
    None,
);

pub(super) const SCENE_BAKE_ACCUMULATE_ENTRY: EntryShader = entry(
    "calibraw scene bake accumulation",
    SCENE_BAKE_ACCUMULATE,
    false,
    None,
);

/// Every entry shader, for validation and layout tests. The scene bake's own
/// passes, export geometry and output finishing compile outside the processing
/// pipeline (scene/bake.rs, geometry_resample.rs, output_finish.rs) but are
/// validated with the rest.
#[cfg(test)]
pub(super) const ALL_ENTRY_SHADERS: [EntryShader; 32] = [
    HIGHLIGHTS_ENTRY,
    BAYER_RCD_P1_ENTRY,
    BAYER_RCD_P2_ENTRY,
    BAYER_RCD_P3_ENTRY,
    BAYER_RCD_P4_ENTRY,
    DUAL_DEMOSAIC_DETAIL_ENTRY,
    XTRANS_DEMOSAIC_ENTRY,
    XTRANS_FINISH_ENTRY,
    RASTER_FINISH_ENTRY,
    COLOR_DENOISE_ENTRY,
    CHROMATIC_ABERRATION_ENTRY,
    CAPTURE_DECONVOLUTION_ENTRY,
    TONE_ANALYSIS_ENTRY,
    HAZE_ANALYSIS_ENTRY,
    SCENE_ADJUSTMENTS_ENTRY,
    MASK_DENOISE_ENTRY,
    CREATIVE_EFFECTS_ENTRY,
    VIEW_TRANSFORM_ENTRY,
    REMOVE_COMPOSITE_ENTRY,
    GEOMETRY_RESAMPLE_ENTRY,
    OUTPUT_FINISH_ENTRY,
    SCENE_BAKE_ACCUMULATE_ENTRY,
    entry("preview histogram", PREVIEW_HISTOGRAM, false, None),
    entry("preview clipping", PREVIEW_CLIPPING, false, None),
    entry("scene bake depth", SCENE_BAKE_DEPTH, false, None),
    entry("scene bake lens blur", SCENE_BAKE_FOCUS, false, None),
    entry("scene bake coverage", SCENE_BAKE_COVERAGE, false, None),
    entry("scene bake layers", SCENE_BAKE_LAYERS, false, None),
    entry("scene bake mips", SCENE_BAKE_MIPS, false, None),
    entry("scene shadow raster", SCENE_SHADOW_RASTER, false, None),
    entry("scene visibility", SCENE_VISIBILITY, false, None),
    entry("scene air light", SCENE_AIR_LIGHT, false, None),
];

/// The shaders whose entry points the processing pipeline and the scene bake
/// (scene/program.rs) dispatch through `WorkEncoder` (work.rs).
const WORK_SHADERS: [ShaderSource; 27] = [
    HIGHLIGHTS,
    BAYER_RCD_P1,
    BAYER_RCD_P2,
    BAYER_RCD_P3,
    BAYER_RCD_P4,
    DUAL_DEMOSAIC_DETAIL,
    XTRANS_DEMOSAIC,
    XTRANS_FINISH,
    RASTER_FINISH,
    COLOR_DENOISE,
    CHROMATIC_ABERRATION,
    CAPTURE_DECONVOLUTION,
    TONE_ANALYSIS,
    HAZE_ANALYSIS,
    SCENE_ADJUSTMENTS,
    MASK_DENOISE,
    CREATIVE_EFFECTS,
    VIEW_TRANSFORM,
    SCENE_BAKE_ACCUMULATE,
    SCENE_BAKE_DEPTH,
    SCENE_BAKE_FOCUS,
    SCENE_BAKE_COVERAGE,
    SCENE_BAKE_LAYERS,
    SCENE_BAKE_MIPS,
    SCENE_SHADOW_RASTER,
    SCENE_VISIBILITY,
    SCENE_AIR_LIGHT,
];

/// The parameter an entry point names its invocation when it adds the
/// dispatch band's first row to it (`dispatch_id` in common.wgsl), in
/// workgroups 8 invocations high.
const BANDED_INVOCATION: &str = "@builtin(global_invocation_id) dispatch_gid: vec3<u32>";
const BANDED_WORKGROUPS: [&str; 2] = ["@workgroup_size(8, 8, 1)", "@workgroup_size(8, 8)"];

/// Whether `entry` may be dispatched in bands of workgroup rows: its shader
/// declares it with [`BANDED_INVOCATION`] and 8x8 workgroups.
pub(super) fn entry_reads_dispatch_band(entry: &str) -> bool {
    static BANDED: std::sync::OnceLock<std::collections::HashSet<String>> =
        std::sync::OnceLock::new();
    BANDED
        .get_or_init(|| {
            let mut banded = std::collections::HashSet::new();
            for source in WORK_SHADERS {
                let text = source.module_text();
                let mut lines = text.lines().peekable();
                while let Some(line) = lines.next() {
                    if !BANDED_WORKGROUPS.iter().any(|size| line.contains(size)) {
                        continue;
                    }
                    let Some(name) = lines
                        .peek()
                        .and_then(|declaration| declaration.strip_prefix("fn "))
                        .and_then(|rest| rest.split('(').next())
                    else {
                        continue;
                    };
                    // The parameters are on the declaration's line or the
                    // ones after it, up to the body.
                    let declared: String = text
                        .split_once(&format!("fn {name}("))
                        .and_then(|(_, rest)| rest.split_once('{'))
                        .map(|(parameters, _)| parameters.to_owned())
                        .unwrap_or_default();
                    if declared.contains(BANDED_INVOCATION) {
                        banded.insert(name.to_owned());
                    }
                }
            }
            banded
        })
        .contains(entry)
}
