//! The mask effects, registered once in [`mask_effects!`].
//!
//! Each effect is a row of that table and a settings type in its own module,
//! which implements [`EffectSettings`]: its starting point, when it is active,
//! its controls (sidecar validation and the generated card), its lanes and
//! how it packs them. Everything else follows from the row: the shader ID and
//! lane constants calibraw-gpu writes into the shaders, the creative pass's
//! dispatch, which passes and maps the GPU prepares, export-tile halos and
//! whether scene depth is generated.

mod blur;
mod color_fringe;
mod defocus;
mod edge_glow;
mod families;
mod fog;
mod glow;
mod grain;
mod image;
mod instances;
mod lanes;
mod legacy;
mod light_shafts;
mod motion_blur;
mod neon;
pub mod params;
mod passes;
mod pixelate;
mod radial_blur;
mod relight;
mod settings;
mod sharpen;
mod smoke;
mod styled_glow;
mod surface;
mod text;
mod tilt_shift;
mod vignette;
mod warmth;

pub use blur::BlurEffectSettings;
pub use color_fringe::{ColorFringeEffectSettings, ColorFringeStyle};
pub use defocus::{BokehShape, DefocusEffectSettings};
pub use edge_glow::EdgeGlowEffectSettings;
pub use families::{EffectFamily, EffectStyle};
pub use fog::FogEffectSettings;
pub use glow::GlowEffectSettings;
pub use grain::GrainEffectSettings;
pub use image::{ImageEffectSettings, ImageItem};
pub use instances::{EffectInstances, MAX_EFFECT_INSTANCES};
pub use lanes::{ColorLane, EffectLanes, EffectOption, Lane, LaneName, PackContext, OPTION_COUNT};
pub use legacy::halation::HalationEffectSettings;
pub use legacy::highlight_glow::LegacyHighlightGlowEffectSettings;
pub use legacy::lens_blur::LensBlurEffectSettings;
pub use legacy::light_rays::LightRaysEffectSettings;
pub use light_shafts::{LightShaftSource, LightShaftsEffectSettings, LightShaftsMode};
pub use motion_blur::MotionBlurEffectSettings;
pub use neon::NeonEffectSettings;
pub use passes::{EffectPass, EffectReach, ReachGroup, SceneNeed, SceneNeeds};
pub use pixelate::PixelateEffectSettings;
pub use radial_blur::{RadialBlurEffectSettings, RadialBlurMode};
pub use relight::{RelightEffectSettings, RelightLight};
pub use settings::{EffectControl, EffectControls, EffectDetails, EffectSettings};
pub use sharpen::SharpenEffectSettings;
pub use smoke::SmokeEffectSettings;
pub use styled_glow::{GlowShape, GlowSplitMode, GlowStyle, StarPoints, StyledGlowEffectSettings};
pub use surface::SurfaceEffectSettings;
pub use text::{TextBlock, TextEffectSettings};
pub use tilt_shift::TiltShiftEffectSettings;
pub use vignette::VignetteEffectSettings;
pub use warmth::LightColorMode;

// The legacy effects' settings modules, by their settings fields, as the
// registry names them.
use legacy::{halation, highlight_glow as legacy_highlight_glow, lens_blur, light_rays};

use crate::pipeline::graphics::GraphicContent;
use crate::pipeline::processing::{
    CAPTURE_SHARPEN_SUPPORT, COLOR_FRINGE_SUPPORT, EDGE_GLOW_SUPPORT, FOCUS_BLUR_SUPPORT,
    GLOW_SUPPORT, MASK_BLUR_SUPPORT, NEON_SUPPORT, PIXELATE_SUPPORT, SURFACE_SUPPORT,
};

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// Something done with the settings of one effect, whichever it is
/// ([`MaskEffectSettings::visit_mut`]).
pub trait EffectSettingsVisitor {
    type Output;

    fn visit<S: EffectSettings>(self, effect: MaskEffect, settings: &mut S) -> Self::Output;
}

/// Registers the effects. Each row names an effect's serialized variant and:
///
/// - `label`, and `description` for the tooltip of its card's title;
/// - `shader_id`, its ID in the shaders (`MASK_EFFECT_<VARIANT>_ID`);
/// - `category`, its place in the picker;
/// - `family`, the picker tile and card it shares with effects of the same
///   kind ([`EffectFamily`]), whose Style control switches between them;
/// - `settings`, the field of [`MaskEffectSettings`] and its type;
/// - `passes`, where it runs ([`EffectPass`]); a `Creative` effect defines
///   `apply_<field>` in its shader, which the creative pass calls;
/// - `reach`, how far around a pixel it reads ([`EffectReach`]);
/// - optionally `scene`, what it reads of the scene bake ([`SceneNeed`]s);
/// - optionally `draft: true`, for an effect that renders more coarsely in
///   the Draft tier while a control is dragged ([`MaskEffect::has_draft_tier`]).
///
/// Rows are in the order the settings serialize, which sidecars and presets
/// keep.
macro_rules! mask_effects {
    ($(
        $variant:ident {
            label: $label:literal,
            description: $description:literal,
            shader_id: $id:literal,
            category: $category:ident,
            family: $family:ident,
            settings: $field:ident: $settings:ty,
            passes: [$($pass:ident),+],
            reach: $reach:ident $(($pixels:expr))?
            $(, scene: [$($need:ident),* $(,)?])?
            $(, draft: $draft:literal)? $(,)?
        }
    )+) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
        pub enum MaskEffect {
            #[default]
            Adjustment,
            $($variant,)+
        }

        impl MaskEffect {
            const COUNT: usize = 1 + [$(Self::$variant),+].len();

            pub const fn label(self) -> &'static str {
                match self {
                    Self::Adjustment => "Adjustment",
                    $(Self::$variant => $label,)+
                }
            }

            /// What the effect does, for the tooltip of its card's title.
            pub const fn description(self) -> Option<&'static str> {
                match self {
                    Self::Adjustment => None,
                    $(Self::$variant => Some($description),)+
                }
            }

            pub const fn category(self) -> Option<MaskEffectCategory> {
                match self {
                    Self::Adjustment => None,
                    $(Self::$variant => Some(MaskEffectCategory::$category),)+
                }
            }

            /// The family whose tile and Style control offer the effect;
            /// none for an adjustment.
            pub const fn family(self) -> Option<EffectFamily> {
                match self {
                    Self::Adjustment => None,
                    $(Self::$variant => Some(EffectFamily::$family),)+
                }
            }

            pub const fn shader_id(self) -> u32 {
                match self {
                    Self::Adjustment => 0,
                    $(Self::$variant => $id,)+
                }
            }

            /// The name the shaders know the effect by: its settings field,
            /// as in `apply_<name>` and, in upper case,
            /// `MASK_EFFECT_<NAME>_ID` and `<NAME>_<LANE>_LANE`.
            pub const fn shader_name(self) -> &'static str {
                match self {
                    Self::Adjustment => "adjustment",
                    $(Self::$variant => stringify!($field),)+
                }
            }

            /// The effect with [`Self::shader_id`] `id`.
            pub const fn from_shader_id(id: u32) -> Option<Self> {
                match id {
                    0 => Some(Self::Adjustment),
                    $($id => Some(Self::$variant),)+
                    _ => None,
                }
            }

            /// The passes the effect runs in; none for an adjustment.
            pub const fn passes(self) -> &'static [EffectPass] {
                match self {
                    Self::Adjustment => &[],
                    $(Self::$variant => &[$(EffectPass::$pass),+],)+
                }
            }

            pub fn runs_in(self, pass: EffectPass) -> bool {
                self.passes().contains(&pass)
            }

            pub const fn reach(self) -> EffectReach {
                match self {
                    Self::Adjustment => EffectReach::Pixel,
                    $(Self::$variant => EffectReach::$reach $(($pixels))?,)+
                }
            }

            pub const fn scene_needs(self) -> SceneNeeds {
                match self {
                    Self::Adjustment => SceneNeeds::NONE,
                    $(Self::$variant => SceneNeeds::NONE $($(.with(SceneNeed::$need))*)?,)+
                }
            }

            /// Whether the effect renders more coarsely in the Draft tier,
            /// which previews use while a control is dragged, and in full
            /// in the Final tier afterwards and in exports. Effects that read
            /// the light bake follow its tier as well. A slot's settings
            /// may narrow it, as they narrow `scene_needs`: of the Glow's
            /// styles only Shape has a Draft tier.
            pub const fn has_draft_tier(self) -> bool {
                match self {
                    Self::Adjustment => false,
                    $(Self::$variant => false $(|| $draft)?,)+
                }
            }

            /// The lanes the effect's settings pack; none for an adjustment.
            pub const fn lanes(self) -> &'static [LaneName] {
                match self {
                    Self::Adjustment => &[],
                    $(Self::$variant => <$settings as EffectSettings>::LANES,)+
                }
            }
        }

        #[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
        pub struct MaskEffectSettings {
            $(
                #[serde(default, skip_serializing_if = "is_default")]
                pub $field: $settings,
            )+
        }

        impl MaskEffectSettings {
            /// The settings a newly added `effect` starts with.
            pub fn initial(effect: MaskEffect) -> Self {
                let mut settings = Self::default();
                match effect {
                    MaskEffect::Adjustment => {}
                    $(MaskEffect::$variant => settings.$field = <$settings as EffectSettings>::initial(),)+
                }
                settings
            }

            /// Whether these settings make `effect` change the image.
            pub fn effect_is_active(&self, effect: MaskEffect) -> bool {
                match effect {
                    MaskEffect::Adjustment => false,
                    $(MaskEffect::$variant => self.$field.is_active(),)+
                }
            }

            /// Whether `effect`, when active, asks for scene depth.
            pub fn wants_scene_depth(&self, effect: MaskEffect) -> bool {
                match effect {
                    MaskEffect::Adjustment => false,
                    $(MaskEffect::$variant => self.$field.wants_scene_depth(),)+
                }
            }

            /// Whether `effect` reads as far around a pixel as
            /// [`MaskEffect::reach`] says.
            pub fn reads_around(&self, effect: MaskEffect) -> bool {
                match effect {
                    MaskEffect::Adjustment => false,
                    $(MaskEffect::$variant => self.$field.reads_around(),)+
                }
            }

            /// How many slots `effect` fills: one per instance
            /// ([`EffectSettings::instance_count`]); none for an adjustment.
            pub fn instance_count(&self, effect: MaskEffect) -> usize {
                match effect {
                    MaskEffect::Adjustment => 0,
                    $(MaskEffect::$variant => self.$field.instance_count(),)+
                }
            }

            /// What `effect`'s shader reads in the slot of instance
            /// `context.instance`; `None` for an adjustment.
            pub fn pack(&self, effect: MaskEffect, context: &PackContext) -> Option<EffectLanes> {
                let mut slot = EffectLanes::default();
                match effect {
                    MaskEffect::Adjustment => return None,
                    $(MaskEffect::$variant => self.$field.pack(&mut slot, context),)+
                }
                Some(slot)
            }

            /// What instance `instance` of `effect` draws, for the effects
            /// that draw text or images over the photo
            /// ([`EffectSettings::graphic`]).
            pub fn graphic(&self, effect: MaskEffect, instance: usize) -> Option<GraphicContent> {
                match effect {
                    MaskEffect::Adjustment => None,
                    $(MaskEffect::$variant => self.$field.graphic(instance),)+
                }
            }

            /// Runs `visitor` on the settings of `effect`; `None` for an
            /// adjustment.
            pub fn visit_mut<V: EffectSettingsVisitor>(
                &mut self,
                effect: MaskEffect,
                visitor: V,
            ) -> Option<V::Output> {
                match effect {
                    MaskEffect::Adjustment => None,
                    $(MaskEffect::$variant => Some(visitor.visit(effect, &mut self.$field)),)+
                }
            }

            /// `effect`'s settings as their serialized fields; `None` for an
            /// adjustment.
            fn fields(&self, effect: MaskEffect) -> Option<serde_json::Value> {
                match effect {
                    MaskEffect::Adjustment => None,
                    $(MaskEffect::$variant => serde_json::to_value(&self.$field).ok(),)+
                }
            }

            /// Sets `effect`'s settings from serialized `fields`; false, and
            /// nothing set, when they do not decode.
            fn set_fields(&mut self, effect: MaskEffect, fields: serde_json::Value) -> bool {
                match effect {
                    MaskEffect::Adjustment => false,
                    $(MaskEffect::$variant => match serde_json::from_value(fields) {
                        Ok(settings) => {
                            self.$field = settings;
                            true
                        }
                        Err(_) => false,
                    },)+
                }
            }

            /// Every effect's controls, in serialized order.
            pub fn all_controls(&mut self) -> impl Iterator<Item = (MaskEffect, EffectControls<'_>)> {
                [$((MaskEffect::$variant, self.$field.controls()),)+].into_iter()
            }
        }

        /// Each effect's lanes, by its settings field.
        pub mod effect_lanes {
            pub use super::lanes::options;
            $(pub use super::$field::lanes as $field;)+
        }
    };
}

mask_effects! {
    Blur {
        label: "Blur",
        description: "Soften distracting detail. The mask controls where the blurred image is blended in.",
        shader_id: 4,
        category: BlurAndFocus,
        family: Blur,
        settings: blur: BlurEffectSettings,
        passes: [Blur],
        reach: MaskBlur(MASK_BLUR_SUPPORT),
    }
    LensBlur {
        label: "Lens Blur (legacy)",
        description: "The earlier Lens Blur, which blurred the mask evenly with a polygon aperture. Replace it with the new Lens Blur.",
        shader_id: 7,
        category: BlurAndFocus,
        family: LegacyLensBlur,
        settings: lens_blur: LensBlurEffectSettings,
        passes: [Blur],
        reach: FocusBlur(FOCUS_BLUR_SUPPORT),
    }
    MotionBlur {
        label: "Motion Blur",
        description: "Add directional movement. Distance sets the trail length; the mask controls where the blur appears.",
        shader_id: 8,
        category: BlurAndFocus,
        family: Blur,
        settings: motion_blur: MotionBlurEffectSettings,
        passes: [Blur],
        reach: FocusBlur(FOCUS_BLUR_SUPPORT),
    }
    RadialBlur {
        label: "Radial Blur",
        description: "Zoom toward a center or spin around it. Position is relative to the full image; the mask controls the blend.",
        shader_id: 9,
        category: BlurAndFocus,
        family: Blur,
        settings: radial_blur: RadialBlurEffectSettings,
        passes: [Blur],
        reach: FocusBlur(FOCUS_BLUR_SUPPORT),
    }
    TiltShift {
        label: "Tilt-Shift",
        description: "Keep a band in focus and soften its surroundings. Position is relative to the full image. Use a Fullscreen mask for an uninterrupted focus transition.",
        shader_id: 10,
        category: BlurAndFocus,
        family: Blur,
        settings: tilt_shift: TiltShiftEffectSettings,
        passes: [Blur],
        reach: FocusBlur(FOCUS_BLUR_SUPPORT),
    }
    Sharpen {
        label: "Sharpen",
        description: "Sharpen fine detail inside the mask with its own radius, detail and masking. It adds to the Detail card's sharpening.",
        shader_id: 17,
        category: BlurAndFocus,
        family: Sharpen,
        settings: sharpen: SharpenEffectSettings,
        passes: [CaptureSharpening],
        reach: CaptureSharpening(CAPTURE_SHARPEN_SUPPORT),
    }
    EdgeGlow {
        label: "Edge Glow",
        description: "Light up image contours with a soft halo. Both the outlines and their glow stay inside the mask.",
        shader_id: 5,
        category: Stylize,
        family: Neon,
        settings: edge_glow: EdgeGlowEffectSettings,
        passes: [Creative],
        reach: Creative(EDGE_GLOW_SUPPORT),
    }
    Glow {
        label: "Glowing Area",
        description: "Make the mask emit colored light, so it glows even over dark surfaces. The glow extends beyond the selection and lights the scene around it; Scene light sets how much.",
        shader_id: 2,
        category: GlowAndLight,
        family: GlowingArea,
        settings: glow: GlowEffectSettings,
        passes: [CreativeLight],
        reach: Glow(GLOW_SUPPORT),
    }
    LightRays {
        label: "Light Rays (legacy)",
        description: "The earlier Light Rays, which drew shafts through openings painted with the mask. Replace it with the new Light Rays.",
        shader_id: 3,
        category: GlowAndLight,
        family: LegacyLightRays,
        settings: light_rays: LightRaysEffectSettings,
        passes: [CreativeLight],
        reach: Pixel,
    }
    Relight {
        label: "Relight",
        description: "Add a light that shapes the scene in depth. Position it like Light Rays; scene depth is generated automatically. Turn on Shadows to let nearer objects block the light. The sky and anything the depth map places at its far limit stay unlit. The mask controls where the light falls.",
        shader_id: 16,
        category: GlowAndLight,
        family: Relight,
        settings: relight: RelightEffectSettings,
        passes: [Creative],
        reach: Pixel,
        scene: [LightBake],
    }
    Neon {
        label: "Neon",
        description: "Trace image edges with colored light inside the mask. Original image keeps the photo visible behind the lines; the glow also stays inside the mask. Scene light lets the lines light their surroundings.",
        shader_id: 1,
        category: GlowAndLight,
        family: Neon,
        settings: neon: NeonEffectSettings,
        passes: [SceneEffects],
        reach: SceneEffects(NEON_SUPPORT),
    }
    Pixelate {
        label: "Pixelate",
        description: "Create a graphic mosaic. Block size sets the tile scale; the mask controls where the result appears.",
        shader_id: 6,
        category: Stylize,
        family: Pixelate,
        settings: pixelate: PixelateEffectSettings,
        passes: [Creative],
        reach: Creative(PIXELATE_SUPPORT),
    }
    Fog {
        label: "Fog",
        description: "Add atmospheric haze through the mask. Scene depth builds fog with distance; turn it off for an even-distance veil.",
        shader_id: 11,
        category: Texture,
        family: Atmosphere,
        settings: fog: FogEffectSettings,
        passes: [Creative],
        reach: Pixel,
        scene: [AirLight],
    }
    Smoke {
        label: "Smoke",
        description: "Layer drifting plumes through the mask. The pattern stays anchored to the full image as you edit the selection.",
        shader_id: 12,
        category: Texture,
        family: Atmosphere,
        settings: smoke: SmokeEffectSettings,
        passes: [Creative],
        reach: Pixel,
        scene: [LightBake],
    }
    Grain {
        label: "Grain",
        description: "Add photographic texture. Grain stays anchored to the image; the mask controls its local strength.",
        shader_id: 13,
        category: FilmAndFinish,
        family: Grain,
        settings: grain: GrainEffectSettings,
        passes: [DisplayFinish],
        reach: Pixel,
    }
    Halation {
        label: "Halation (legacy)",
        description: "The earlier Halation, a warm film halo inside the mask. Replace it with the new Glow's Halation style.",
        shader_id: 14,
        category: FilmAndFinish,
        family: Halation,
        settings: halation: HalationEffectSettings,
        passes: [Creative],
        reach: Glow(GLOW_SUPPORT),
    }
    Vignette {
        label: "Vignette",
        description: "Darken edges with negative amounts or brighten them with positive amounts. The center follows the cropped, rotated frame; the mask controls the blend.",
        shader_id: 15,
        category: FilmAndFinish,
        family: Vignette,
        settings: vignette: VignetteEffectSettings,
        passes: [DisplayFinish],
        reach: Pixel,
    }
    StyledGlow {
        label: "Glow",
        description: "Let light spread from the bright parts of the mask: Bloom glows around highlights, Diffusion softens across tones, Halation adds a film's red halo around bright edges. Range sets which tones glow, Spread how far. The glow can extend beyond the selection.",
        shader_id: 20,
        category: GlowAndLight,
        family: Glow,
        settings: styled_glow: StyledGlowEffectSettings,
        passes: [CreativeLight],
        reach: Glow(GLOW_SUPPORT),
        draft: true,
    }
    LegacyHighlightGlow {
        label: "Glow (legacy)",
        description: "The earlier Glow, which bloomed bright pixels inside the mask. Replace it with the new Glow.",
        shader_id: 21,
        category: GlowAndLight,
        family: LegacyHighlightGlow,
        settings: legacy_highlight_glow: LegacyHighlightGlowEffectSettings,
        passes: [CreativeLight],
        reach: Glow(GLOW_SUPPORT),
    }
    LightShafts {
        label: "Light Rays",
        description: "Add shafts of light from each source, placed relative to the full image, also beyond the frame. Scene lets the light shine through the air so trees, window frames and other objects cut its rays; scene depth is generated automatically. 2D draws rays through openings painted with the mask, without depth. Penetration lets light pass what blocks it. The rays show only inside the mask.",
        shader_id: 22,
        category: GlowAndLight,
        family: LightRays,
        settings: light_shafts: LightShaftsEffectSettings,
        passes: [CreativeLight],
        reach: Pixel,
        scene: [AirLight],
    }
    Defocus {
        label: "Lens Blur",
        description: "Defocus the photo as a fast lens would: surfaces in the focus range stay sharp, the rest falls out of focus with its distance from it, and lights become discs of the bokeh shape. Scene depth is generated automatically; with Focus by depth off the mask blurs evenly. The mask controls where it blurs.",
        shader_id: 23,
        category: BlurAndFocus,
        family: Blur,
        settings: defocus: DefocusEffectSettings,
        passes: [Blur],
        reach: FocusBlur(FOCUS_BLUR_SUPPORT),
        scene: [Geometry],
        draft: true,
    }
    ColorFringe {
        label: "Color Fringe",
        description: "Split the colors along edges into red, green and blue fringes. Lens moves them outward from the image center as a lens does; Shift moves them along Direction. Prism spreads them into a rainbow. The mask controls where it appears.",
        shader_id: 24,
        category: Stylize,
        family: ColorFringe,
        settings: color_fringe: ColorFringeEffectSettings,
        passes: [Creative],
        reach: Creative(COLOR_FRINGE_SUPPORT),
    }
    Text {
        label: "Text",
        description: "Write text over the photo, such as a title or a credit. Each block has its own font, size, color and place in the frame; the mask controls where it shows.",
        shader_id: 25,
        category: TextAndImage,
        family: Text,
        settings: text: TextEffectSettings,
        passes: [DisplayFinish],
        reach: Pixel,
    }
    Image {
        label: "Image",
        description: "Place an image over the photo, such as a logo or a signature. Transparent parts of the image let the photo show through; the mask controls where it shows.",
        shader_id: 26,
        category: TextAndImage,
        family: Image,
        settings: image: ImageEffectSettings,
        passes: [DisplayFinish],
        reach: Pixel,
    }
    Surface {
        label: "Surface",
        description: "Change how a material looks, such as skin, leather, metal or a road: from matte to wet, smooth to rough or clean to weathered. The mask controls where it applies.",
        shader_id: 27,
        category: Stylize,
        family: Surface,
        settings: surface: SurfaceEffectSettings,
        passes: [Surface],
        reach: SceneEffects(SURFACE_SUPPORT),
    }
}

impl MaskEffect {
    /// Every effect, in the order the picker lists them.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Adjustment,
        Self::Blur,
        Self::Defocus,
        Self::MotionBlur,
        Self::RadialBlur,
        Self::Sharpen,
        Self::TiltShift,
        Self::StyledGlow,
        Self::Glow,
        Self::LightShafts,
        Self::Neon,
        Self::Relight,
        Self::EdgeGlow,
        Self::Pixelate,
        Self::ColorFringe,
        Self::Surface,
        Self::Fog,
        Self::Smoke,
        Self::Grain,
        Self::Vignette,
        Self::Text,
        Self::Image,
        Self::Halation,
        Self::LegacyHighlightGlow,
        Self::LightRays,
        Self::LensBlur,
    ];

    /// Replaced by a rebuilt effect (`legacy/`): edits that hold it render it
    /// as before, but it is never offered, and its card offers only to switch
    /// it, remove it or replace it with [`Self::replacement`].
    pub const fn is_legacy(self) -> bool {
        matches!(
            self,
            Self::Halation | Self::LegacyHighlightGlow | Self::LightRays | Self::LensBlur
        )
    }

    /// Whether pickers, quick-add buttons and Style controls offer it: not
    /// legacy.
    pub const fn is_offered(self) -> bool {
        !self.is_legacy()
    }

    /// The style of the rebuilt effect that replaces a legacy effect, which
    /// its card's Replace with new switches it to.
    pub const fn replacement(self) -> Option<EffectStyle> {
        match self {
            Self::Halation => Some(EffectStyle::glow(GlowStyle::Halation)),
            Self::LegacyHighlightGlow => Some(EffectStyle::glow(GlowStyle::Bloom)),
            Self::LightRays => Some(EffectStyle::light_shafts(LightShaftsMode::Flat)),
            Self::LensBlur => Some(EffectStyle::plain(Self::Defocus)),
            _ => None,
        }
    }

    /// Available, but not yet ready to present as finished: Relight's results
    /// are not reliable enough, and Lens Blur (`Defocus`) renders too slowly.
    pub const fn is_experimental(self) -> bool {
        matches!(self, Self::Relight | Self::Defocus)
    }

    pub const fn uses_adjustments(self) -> bool {
        matches!(self, Self::Adjustment)
    }

    /// Whether the effect reads its mask beyond an export tile or zoomed
    /// view, from the full-image mask atlas: Light Rays' 2D style and the
    /// legacy Light Rays shape rays from openings anywhere in the frame, and Glow and Neon light the scene from
    /// wherever they emit (scene_emission.wgsl). Their masks
    /// are kept there whatever their settings, so changing one needs no new
    /// mask upload.
    pub const fn reads_full_image_mask(self) -> bool {
        matches!(
            self,
            Self::LightShafts | Self::LightRays | Self::Glow | Self::Neon
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskEffectCategory {
    BlurAndFocus,
    GlowAndLight,
    Stylize,
    Texture,
    FilmAndFinish,
    TextAndImage,
}

impl MaskEffectCategory {
    pub const ALL: [Self; 6] = [
        Self::BlurAndFocus,
        Self::GlowAndLight,
        Self::Stylize,
        Self::Texture,
        Self::FilmAndFinish,
        Self::TextAndImage,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::BlurAndFocus => "Blur & Focus",
            Self::GlowAndLight => "Glow & Light",
            Self::Stylize => "Stylize",
            Self::Texture => "Atmosphere",
            Self::FilmAndFinish => "Film & Finish",
            Self::TextAndImage => "Text & Image",
        }
    }
}

impl MaskEffectSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}
