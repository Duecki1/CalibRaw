use super::instances::EffectInstances;
use super::lanes::{EffectLanes, LaneName, PackContext};
use super::params::image::*;
use super::settings::{EffectControl, EffectControls, EffectSettings};
use super::text::pack_placement;
use crate::pipeline::graphics::{GraphicContent, GraphicImage};

/// Image shares Text's lanes, so one shader function draws both
/// (graphics.wgsl); it leaves the colour zero.
pub use super::text::lanes;

/// Images drawn over the finished photo, after the view transform, where the
/// mask lets them show (graphics.wgsl). Each image is an instance.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ImageEffectSettings {
    #[serde(flatten)]
    pub items: EffectInstances<ImageItem>,
}

/// One image.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ImageItem {
    /// None until an image is chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<GraphicImage>,
    /// The image's longer side in percent of the output frame's shorter side.
    pub size: f32,
    /// The image's center in percent of the cropped and rotated frame.
    pub position: [f32; 2],
    /// Degrees, clockwise on screen.
    pub rotation: f32,
    pub opacity: f32,
}

impl Default for ImageItem {
    fn default() -> Self {
        Self {
            image: None,
            size: SIZE.default,
            position: [POSITION_X.default, POSITION_Y.default],
            rotation: ROTATION.default,
            opacity: OPACITY.default,
        }
    }
}

impl ImageItem {
    /// A copy of this item beside it, holding no image yet: an added
    /// instance starts empty, so choosing its image is the next step.
    pub fn next(&self) -> Self {
        Self {
            image: None,
            position: super::instances::mirrored_position(self.position, [POSITION_X, POSITION_Y]),
            ..self.clone()
        }
    }
}

impl EffectSettings for ImageEffectSettings {
    const LANES: &'static [LaneName] = lanes::ALL;

    fn is_active(&self) -> bool {
        self.items
            .as_slice()
            .iter()
            .any(|item| item.opacity > 1e-6 && item.image.is_some())
    }

    fn instance_count(&self) -> usize {
        self.items.count()
    }

    /// The image itself is chosen on the card of its own and validated with
    /// the sidecar (`validation::effects`).
    fn controls(&mut self) -> EffectControls<'_> {
        let mut shown = Vec::new();
        for item in self.items.as_mut_slice() {
            shown.extend([
                EffectControl::Slider(&mut item.size, SIZE),
                EffectControl::Slider(&mut item.opacity, OPACITY),
                EffectControl::Angle(&mut item.rotation, ROTATION),
                EffectControl::Position(&mut item.position, [POSITION_X, POSITION_Y]),
            ]);
        }
        EffectControls::new(shown)
    }

    fn pack(&self, slot: &mut EffectLanes, context: &PackContext) {
        let Some(item) = self.items.get(context.instance) else {
            return;
        };
        let Some(content) = self.graphic(context.instance) else {
            return;
        };
        pack_placement(
            slot,
            &content,
            SIZE.clamp(item.size),
            item.position,
            item.rotation,
            item.opacity,
        );
    }

    fn graphic(&self, instance: usize) -> Option<GraphicContent> {
        let image = self.items.get(instance)?.image.as_ref()?;
        Some(GraphicContent::Image(image.clone()))
    }
}
