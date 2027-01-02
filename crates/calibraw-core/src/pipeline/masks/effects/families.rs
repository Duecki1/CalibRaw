//! Effect families: effects of one kind, which the picker offers as one tile
//! and whose cards switch between them with a Style control.
//!
//! A family changes only how effects are offered. Each style is an effect of
//! the registry (`mask_effects!`), with the modes an effect keeps in its
//! settings (Radial Blur's Zoom and Spin, Glow's [`GlowStyle`]s, Light Rays'
//! Scene and 2D, Color Fringe's Lens and Shift) as styles of their own, so
//! sidecars, presets, shader IDs and rendering stay those of the effects.

use super::warmth::nearest_warmth;
use super::{
    ColorFringeStyle, EffectControl, EffectSettings, EffectSettingsVisitor, GlowStyle,
    LightShaftsMode, MaskEffect, MaskEffectCategory, MaskEffectSettings, RadialBlurMode,
};
use crate::pipeline::EffectComponent;

/// The families, named by each effect's `family` in the registry, which
/// lists their effects. An effect with no kin is a family of its own, named
/// after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffectFamily {
    Blur,
    Sharpen,
    Glow,
    GlowingArea,
    LightRays,
    Neon,
    Relight,
    Pixelate,
    ColorFringe,
    Surface,
    Atmosphere,
    Grain,
    Halation,
    Vignette,
    Text,
    Image,
    LegacyHighlightGlow,
    LegacyLightRays,
    LegacyLensBlur,
}

/// One way a family's effect can look: an effect, and the mode its settings
/// keep, if it has modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectStyle {
    effect: MaskEffect,
    mode: Option<StyleMode>,
}

/// A mode an effect keeps in its settings, which its family offers as a
/// style of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StyleMode {
    RadialBlur(RadialBlurMode),
    Glow(GlowStyle),
    LightShafts(LightShaftsMode),
    ColorFringe(ColorFringeStyle),
}

impl StyleMode {
    /// The modes of `effect`, in the order its family's Style control lists
    /// them; none for an effect without modes.
    fn of_effect(effect: MaskEffect) -> &'static [Self] {
        match effect {
            MaskEffect::RadialBlur => &[
                Self::RadialBlur(RadialBlurMode::ALL[0]),
                Self::RadialBlur(RadialBlurMode::ALL[1]),
            ],
            MaskEffect::StyledGlow => &[
                Self::Glow(GlowStyle::ALL[0]),
                Self::Glow(GlowStyle::ALL[1]),
                Self::Glow(GlowStyle::ALL[2]),
                Self::Glow(GlowStyle::ALL[3]),
                Self::Glow(GlowStyle::ALL[4]),
                Self::Glow(GlowStyle::ALL[5]),
                Self::Glow(GlowStyle::ALL[6]),
            ],
            MaskEffect::LightShafts => &[
                Self::LightShafts(LightShaftsMode::ALL[0]),
                Self::LightShafts(LightShaftsMode::ALL[1]),
            ],
            MaskEffect::ColorFringe => &[
                Self::ColorFringe(ColorFringeStyle::ALL[0]),
                Self::ColorFringe(ColorFringeStyle::ALL[1]),
            ],
            _ => &[],
        }
    }

    /// The mode `settings` keep for `effect`.
    fn of_settings(effect: MaskEffect, settings: &MaskEffectSettings) -> Option<Self> {
        match effect {
            MaskEffect::RadialBlur => Some(Self::RadialBlur(settings.radial_blur.mode)),
            MaskEffect::StyledGlow => Some(Self::Glow(settings.styled_glow.style)),
            MaskEffect::LightShafts => Some(Self::LightShafts(settings.light_shafts.mode)),
            MaskEffect::ColorFringe => Some(Self::ColorFringe(settings.color_fringe.style)),
            _ => None,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::RadialBlur(mode) => mode.label(),
            Self::Glow(style) => style.label(),
            Self::LightShafts(mode) => mode.label(),
            Self::ColorFringe(style) => style.label(),
        }
    }

    fn apply(self, settings: &mut MaskEffectSettings) {
        match self {
            Self::RadialBlur(mode) => settings.radial_blur.mode = mode,
            Self::Glow(style) => settings.styled_glow.style = style,
            Self::LightShafts(mode) => settings.light_shafts.mode = mode,
            Self::ColorFringe(style) => settings.color_fringe.style = style,
        }
    }
}

impl EffectStyle {
    /// The Glow in `style`.
    pub const fn glow(style: GlowStyle) -> Self {
        Self {
            effect: MaskEffect::StyledGlow,
            mode: Some(StyleMode::Glow(style)),
        }
    }

    /// `effect`, which has no modes.
    pub const fn plain(effect: MaskEffect) -> Self {
        Self { effect, mode: None }
    }

    /// Light Rays in `mode`.
    pub const fn light_shafts(mode: LightShaftsMode) -> Self {
        Self {
            effect: MaskEffect::LightShafts,
            mode: Some(StyleMode::LightShafts(mode)),
        }
    }

    pub const fn effect(self) -> MaskEffect {
        self.effect
    }

    /// The style's name on its family's Style control.
    pub const fn label(self) -> &'static str {
        match (self.effect, self.mode) {
            (MaskEffect::Blur, _) => "Soft",
            (_, Some(mode)) => mode.label(),
            (effect, None) => effect.label(),
        }
    }

    /// The style `component` shows.
    pub fn of(component: &EffectComponent) -> Self {
        Self {
            effect: component.effect,
            mode: StyleMode::of_settings(component.effect, &component.settings),
        }
    }
}

impl EffectFamily {
    /// The family's styles, in the order its Style control lists them: its
    /// effects in the picker's order ([`MaskEffect::ALL`]), an effect with
    /// modes once per mode (Radial Blur as Zoom and then Spin). A tile adds
    /// the first whose effect the list lacks, which shows that effect at its
    /// starting settings in that mode.
    pub fn styles(self) -> impl Iterator<Item = EffectStyle> {
        MaskEffect::ALL
            .into_iter()
            .filter(move |effect| effect.family() == Some(self))
            .flat_map(|effect| {
                let modes = StyleMode::of_effect(effect);
                let modeless = modes
                    .is_empty()
                    .then_some(EffectStyle { effect, mode: None });
                modes
                    .iter()
                    .map(move |&mode| EffectStyle {
                        effect,
                        mode: Some(mode),
                    })
                    .chain(modeless)
            })
    }

    /// The family's first effect, which leads its styles and places its tile.
    pub fn first_effect(self) -> MaskEffect {
        self.styles()
            .next()
            .map_or(MaskEffect::Adjustment, EffectStyle::effect)
    }

    /// Whether its cards offer more than one style.
    pub fn has_styles(self) -> bool {
        self.styles().nth(1).is_some()
    }

    /// The name of the family's tile and cards: its first effect's for a
    /// family of one.
    pub fn label(self) -> &'static str {
        match self {
            Self::Blur => "Blur",
            Self::Neon => "Neon",
            Self::Atmosphere => "Atmosphere",
            single => single.first_effect().label(),
        }
    }

    /// The picker category of the family's tile: its first effect's.
    pub fn category(self) -> Option<MaskEffectCategory> {
        self.first_effect().category()
    }

    /// The styles a list of `components` can still take: those whose effect
    /// it lacks, as it holds each effect at most once. Legacy effects
    /// ([`MaskEffect::is_offered`]) are never offered.
    pub fn styles_to_add(
        self,
        components: &[EffectComponent],
    ) -> impl Iterator<Item = EffectStyle> + '_ {
        self.styles().filter(move |style| {
            style.effect.is_offered()
                && !components
                    .iter()
                    .any(|component| component.effect == style.effect)
        })
    }

    /// The styles `component`'s card offers among `components`, the list it
    /// is in: its own effect's, and those [`Self::styles_to_add`] offers.
    pub fn styles_for<'a>(
        self,
        component: &'a EffectComponent,
        components: &'a [EffectComponent],
    ) -> impl Iterator<Item = EffectStyle> + 'a {
        self.styles().filter(move |style| {
            style.effect == component.effect
                || (style.effect.is_offered()
                    && !components.iter().any(|other| other.effect == style.effect))
        })
    }
}

impl EffectComponent {
    /// Shows `style` instead: the effect it names at its starting settings,
    /// with every value whose field the current effect's settings share,
    /// within the new effect's ranges, in the style's mode. The component
    /// stays enabled or not.
    pub fn set_style(&mut self, style: EffectStyle) {
        if style.effect != self.effect {
            let mut settings = MaskEffectSettings::initial(style.effect);
            if let (
                Some(serde_json::Value::Object(mut current)),
                Some(serde_json::Value::Object(mut fields)),
            ) = (
                self.settings.fields(self.effect),
                settings.fields(style.effect),
            ) {
                translate_replaced_fields(self.effect, style.effect, &mut current);
                // Further instances (Light Rays' sources) are left out of the
                // fields of settings that have none, so they are carried
                // whatever the new settings start with; an effect without
                // instances ignores them.
                if let Some(additional) = current.remove("additional") {
                    fields.insert("additional".to_owned(), additional);
                }
                for (name, value) in current {
                    if let Some(field) = fields.get_mut(&name) {
                        if same_shape(field, &value) {
                            *field = value;
                        }
                    }
                }
                let mut carried = settings.clone();
                if carried.set_fields(style.effect, serde_json::Value::Object(fields)) {
                    carried.visit_mut(style.effect, ClampToSpecs);
                    settings = carried;
                }
            }
            self.effect = style.effect;
            self.settings = settings;
        }
        if let Some(mode) = style.mode {
            mode.apply(&mut self.settings);
        }
    }
}

/// Renames or converts the values of a legacy effect (`current`) that its
/// replacement holds under another name or with another meaning, so Replace
/// with new keeps about the old look, not the same one.
fn translate_replaced_fields(
    from: MaskEffect,
    to: MaskEffect,
    current: &mut serde_json::Map<String, serde_json::Value>,
) {
    match (from, to) {
        (MaskEffect::LegacyHighlightGlow, MaskEffect::StyledGlow) => {
            // Source brightness brightened the source; the Glow's Core rolls
            // its brightest light off, so it starts off.
            current.remove("core");
            if let Some(radius) = current.remove("radius") {
                current.insert("spread".to_owned(), radius);
            }
            // The glow was tinted 72% of the way toward the picked colour
            // (legacy/highlight_glow.wgsl).
            if let Some(warmth) = current
                .remove("color")
                .and_then(|color| color_warmth(&color, 0.72))
            {
                current.insert("warmth".to_owned(), warmth);
            }
        }
        (MaskEffect::LightRays, MaskEffect::LightShafts) => {
            // Each source's colour becomes its warmth.
            source_color_to_warmth(current);
            if let Some(serde_json::Value::Array(additional)) = current.get_mut("additional") {
                for source in additional {
                    if let serde_json::Value::Object(source) = source {
                        source_color_to_warmth(source);
                    }
                }
            }
        }
        _ => {}
    }
}

fn source_color_to_warmth(source: &mut serde_json::Map<String, serde_json::Value>) {
    if let Some(warmth) = source
        .remove("color")
        .and_then(|color| color_warmth(&color, 1.0))
    {
        source.insert("warmth".to_owned(), warmth);
    }
}

/// The Warmth value (-100 to 100) nearest a saved display colour applied
/// `strength` of the way from white.
fn color_warmth(color: &serde_json::Value, strength: f32) -> Option<serde_json::Value> {
    let color: [f32; 3] = serde_json::from_value(color.clone()).ok()?;
    let tinted = color.map(|channel| 1.0 + strength * (channel - 1.0));
    let warmth = (nearest_warmth(tinted) * 100.0).round();
    serde_json::to_value(warmth).ok()
}

/// Whether `value` can stand for `field`: both numbers, both booleans, both
/// strings, or lists or objects of the same length.
fn same_shape(field: &serde_json::Value, value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match (field, value) {
        (Value::Number(_), Value::Number(_))
        | (Value::Bool(_), Value::Bool(_))
        | (Value::String(_), Value::String(_)) => true,
        (Value::Array(field), Value::Array(value)) => field.len() == value.len(),
        (Value::Object(field), Value::Object(value)) => {
            field.len() == value.len() && field.keys().all(|key| value.contains_key(key))
        }
        _ => false,
    }
}

/// Brings every value of an effect's settings into its control's range.
struct ClampToSpecs;

impl EffectSettingsVisitor for ClampToSpecs {
    type Output = ();

    fn visit<S: EffectSettings>(self, _: MaskEffect, settings: &mut S) {
        let controls = settings.controls();
        let details = controls
            .details
            .into_iter()
            .flat_map(|details| details.controls);
        for control in controls.shown.into_iter().chain(details) {
            match control {
                EffectControl::Slider(value, spec)
                | EffectControl::Angle(value, spec)
                | EffectControl::Seed(value, spec) => *value = spec.clamp(*value),
                EffectControl::Color(color, spec) => *color = spec.clamp(*color),
                EffectControl::Position(point, [x, y]) => {
                    *point = [x.clamp(point[0]), y.clamp(point[1])];
                }
                EffectControl::Toggle(..) => {}
            }
        }
    }
}
