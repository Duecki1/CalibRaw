use super::instances::EffectInstances;
use super::lanes::{EffectLanes, LaneName, PackContext};
use super::params::image::*;
use super::settings::{EffectControl, EffectControls, EffectSettings};
use super::text::pack_placement;
use crate::pipeline::graphics::{BlendMode, GraphicContent, GraphicImage, ImageView};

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
    /// The part of the image that is drawn: its left, top, right and bottom
    /// edges in the image's pixels. None draws all of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop: Option<[u32; 4]>,
    /// The drawn part's longer side in percent of the output frame's shorter side.
    pub size: f32,
    /// The image's center in percent of the cropped and rotated frame.
    pub position: [f32; 2],
    /// Degrees, clockwise on screen.
    pub rotation: f32,
    pub opacity: f32,
    #[serde(skip_serializing_if = "BlendMode::is_normal")]
    pub blend: BlendMode,
}

impl Default for ImageItem {
    fn default() -> Self {
        Self {
            image: None,
            crop: None,
            size: SIZE.default,
            position: [POSITION_X.default, POSITION_Y.default],
            rotation: ROTATION.default,
            opacity: OPACITY.default,
            blend: BlendMode::default(),
        }
    }
}

impl ImageItem {
    /// The part of the image that is drawn, once an image is chosen.
    pub fn view(&self) -> Option<ImageView> {
        let image = self.image.clone()?;
        Some(ImageView::new(image, self.crop))
    }

    /// Crops the image to `crop`, what stays drawn keeping its place and scale
    /// in an output frame `aspect` times as wide as high, as far as the size
    /// and position reach.
    pub fn crop_in_place(&mut self, crop: Option<[u32; 4]>, aspect: f32) {
        // The center and longer side of the drawn part, in the image's pixels.
        let drawn = |item: &Self| {
            let [left, top, right, bottom] = item.view()?.rect().map(|edge| edge as f32);
            let center = [(left + right) * 0.5, (top + bottom) * 0.5];
            Some((center, (right - left).max(bottom - top)))
        };
        let before = drawn(self);
        self.crop = crop;
        let (Some((from, longer)), Some((to, kept))) = (before, drawn(self)) else {
            return;
        };
        // Percent of the frame's shorter side. An image brought back whole can
        // reach the largest size, and then the part drawn before keeps its place
        // at the scale that is left.
        let pixel = self.size / longer;
        self.size = SIZE.clamp(kept * pixel);
        let pixel = pixel.min(self.size / kept);
        let [x, y] = [(to[0] - from[0]) * pixel, (to[1] - from[1]) * pixel];
        let (sine, cosine) = self.rotation.to_radians().sin_cos();
        let moved = [
            (x * cosine - y * sine) * aspect.recip().min(1.0),
            (x * sine + y * cosine) * aspect.min(1.0),
        ];
        self.position = [
            POSITION_X.clamp(self.position[0] + moved[0]),
            POSITION_Y.clamp(self.position[1] + moved[1]),
        ];
    }

    /// A copy of this item beside it, holding no image yet: an added
    /// instance starts empty, so choosing its image is the next step.
    pub fn next(&self) -> Self {
        Self {
            image: None,
            crop: None,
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
                EffectControl::Angle(&mut item.rotation, ROTATION),
                EffectControl::Slider(&mut item.opacity, OPACITY),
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
            item.blend,
        );
    }

    fn graphic(&self, instance: usize) -> Option<GraphicContent> {
        let view = self.items.get(instance)?.view()?;
        Some(GraphicContent::Image(view))
    }
}
