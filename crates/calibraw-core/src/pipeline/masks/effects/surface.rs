//! Surface: makes a material look wetter or drier, smoother or rougher, by
//! the contrast of the photo's detail (surface.wgsl).
//!
//! The method is band-sifting (Boyadzhiev, Bala, Paris and Adelson,
//! "Band-Sifting Decomposition for Image Based Material Editing", ACM
//! Transactions on Graphics 34(5), 2015, doi:10.1145/2809796). The log
//! luminance is split into detail sizes, and each size into strong and weak
//! detail, brighter or darker than its surroundings. Four of those parts are
//! what viewers in that study read as a property of the surface:
//!
//! - Shine, small and strong bright detail: highlights;
//! - Glow, broad and bright areas: the sheen of a surface;
//! - Pores & Lines, small and strong dark detail: pores and wrinkles;
//! - Blotches, small and weak detail of either sign: stains and wear.
//!
//! Each control scales its part: 0 leaves it, -100 removes it and 100 changes
//! a typical photo about as much as the setting of the study that as many viewers
//! called natural as unnatural on objects; for Glow, the strongest setting shown.
//! On faces that was reached earlier, at about 50, 35 for Blotches or 60 for Glow.
//! The contrast of a part needs no surface colour, so the controls work on
//! grey, white and black materials as well. They only change the light of
//! detail the photo holds: a surface lit without any highlight has no shine to
//! raise, stains keep their colour, and a glint many stops above its
//! surroundings or a sheen across most of an object is only dimmed.
//!
//! The parts are measured before Texture and Clarity, whose changes add to
//! these (Glow's on the photo before its exposure), and once for all Surface
//! effects, whose amounts add up where they overlap.

use super::lanes::{effect_lanes, EffectLanes, LaneName, PackContext};
use super::params::surface::*;
use super::settings::{EffectControl, EffectControls, EffectSettings};

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct SurfaceEffectSettings {
    pub shine: f32,
    pub glow: f32,
    pub pores: f32,
    pub blotches: f32,
}

impl Default for SurfaceEffectSettings {
    fn default() -> Self {
        Self {
            shine: SHINE.default,
            glow: GLOW.default,
            pores: PORES.default,
            blotches: BLOTCHES.default,
        }
    }
}

effect_lanes! {
    // Each from -1 to 1.
    SHINE = 0,
    GLOW = 1,
    PORES = 2,
    BLOTCHES = 3,
}

impl EffectSettings for SurfaceEffectSettings {
    const LANES: &'static [LaneName] = lanes::ALL;

    fn is_active(&self) -> bool {
        [self.shine, self.glow, self.pores, self.blotches]
            .iter()
            .any(|value| value.abs() > 1e-6)
    }

    /// Glow comes from a map of the whole photo, the other parts from the pixels
    /// around.
    fn reads_around(&self) -> bool {
        [self.shine, self.pores, self.blotches]
            .iter()
            .any(|value| value.abs() > 1e-6)
    }

    fn controls(&mut self) -> EffectControls<'_> {
        EffectControls::new(vec![
            EffectControl::Slider(&mut self.shine, SHINE),
            EffectControl::Slider(&mut self.glow, GLOW),
            EffectControl::Slider(&mut self.pores, PORES),
            EffectControl::Slider(&mut self.blotches, BLOTCHES),
        ])
    }

    fn pack(&self, slot: &mut EffectLanes, _: &PackContext) {
        slot.set(lanes::SHINE, SHINE.clamp(self.shine) / 100.0);
        slot.set(lanes::GLOW, GLOW.clamp(self.glow) / 100.0);
        slot.set(lanes::PORES, PORES.clamp(self.pores) / 100.0);
        slot.set(lanes::BLOTCHES, BLOTCHES.clamp(self.blotches) / 100.0);
    }
}
