use super::instances::EffectInstances;
use super::lanes::{effect_lanes, EffectLanes, LaneName, PackContext};
use super::params::text::*;
use super::settings::{EffectControl, EffectControls, EffectSettings};
use crate::pipeline::graphics::{text_layout, BlendMode, FontId, GraphicContent, TextAlign};

/// Blocks of text drawn over the finished photo, after the view transform,
/// where the mask lets them show (graphics.wgsl). Each block is an instance.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct TextEffectSettings {
    #[serde(flatten)]
    pub blocks: EffectInstances<TextBlock>,
}

/// One block of text.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct TextBlock {
    /// The text, one line per line break.
    pub text: String,
    pub font: FontId,
    pub align: TextAlign,
    /// The font size in percent of the output frame's shorter side.
    pub size: f32,
    /// Where lines wrap, in font sizes, which is then the block's width; 0
    /// breaks lines only where the text does.
    #[serde(skip_serializing_if = "crate::pipeline::geometry::is_zero")]
    pub width: f32,
    /// The block's center in percent of the cropped and rotated frame.
    pub position: [f32; 2],
    /// Degrees, clockwise on screen.
    pub rotation: f32,
    /// sRGB, as a colour picker gives it.
    pub color: [f32; 3],
    pub opacity: f32,
    #[serde(skip_serializing_if = "BlendMode::is_normal")]
    pub blend: BlendMode,
}

impl Default for TextBlock {
    fn default() -> Self {
        Self {
            text: String::new(),
            font: FontId::default(),
            align: TextAlign::default(),
            size: SIZE.default,
            width: WIDTH.default,
            position: [POSITION_X.default, POSITION_Y.default],
            rotation: ROTATION.default,
            color: COLOR.default,
            opacity: OPACITY.default,
            blend: BlendMode::default(),
        }
    }
}

impl TextBlock {
    /// The block's laid-out text.
    pub fn content(&self) -> GraphicContent {
        let width = WIDTH.clamp(self.width);
        GraphicContent::Text(text_layout(&self.text, &self.font, self.align, width))
    }

    /// A copy of this block below it, where a next line of text usually goes,
    /// or above it where there is no room below.
    pub fn next(&self) -> Self {
        let step = 2.0 * self.size;
        let [x, y] = self.position;
        let y = if y + step <= POSITION_Y.max {
            y + step
        } else {
            y - step
        };
        Self {
            position: [x, POSITION_Y.clamp(y)],
            ..self.clone()
        }
    }
}

// Image shares these lanes, so one shader function draws both (graphics.wgsl).
effect_lanes! {
    /// The block's center, in percent of the output frame.
    CENTER_X = 0,
    CENTER_Y = 1,
    /// Degrees, clockwise on screen.
    ROTATION = 2,
    OPACITY = 3,
    /// The width and height of what is drawn, in percent of the output frame's
    /// shorter side; zero when it draws nothing.
    EXTENT_W = 4,
    EXTENT_H = 5,
    /// `GraphicContent::lane_key`, so a change of text or image changes the
    /// slot.
    CONTENT = 6,
    /// Text's colour, sRGB as picked; Image leaves it zero.
    COLOR = 7 (color),
    /// `BlendMode::shader_id`.
    BLEND = 10,
    /// How far right of the block's center, along its width, the center of
    /// what is drawn lies, in percent of the output frame's shorter side.
    SHIFT = 11,
    /// The block's place in calibraw-gpu's graphics atlas, in texels: the top
    /// left, and the size the extent maps to. Written by the GPU pipeline as it
    /// uploads the slot, never packed here.
    ATLAS_X = 12,
    ATLAS_Y = 13,
    ATLAS_W = 14,
    ATLAS_H = 15,
}

/// Fills the lanes Text and Image share, of a block of `content` drawn
/// `size` units large (`GraphicContent::unit_extent`).
pub(super) fn pack_placement(
    slot: &mut EffectLanes,
    content: &GraphicContent,
    size: f32,
    position: [f32; 2],
    rotation: f32,
    opacity: f32,
    blend: BlendMode,
) {
    let [width, height] = content.unit_extent();
    slot.set(lanes::CENTER_X, POSITION_X.clamp(position[0]));
    slot.set(lanes::CENTER_Y, POSITION_Y.clamp(position[1]));
    slot.set(lanes::ROTATION, ROTATION.clamp(rotation));
    slot.set(lanes::OPACITY, OPACITY.clamp(opacity));
    slot.set(lanes::EXTENT_W, width * size);
    slot.set(lanes::EXTENT_H, height * size);
    slot.set(lanes::SHIFT, content.unit_shift() * size);
    slot.set(lanes::CONTENT, content.lane_key());
    slot.set(lanes::BLEND, blend.shader_id() as f32);
}

impl EffectSettings for TextEffectSettings {
    const LANES: &'static [LaneName] = lanes::ALL;

    fn initial() -> Self {
        Self {
            blocks: EffectInstances::new(TextBlock {
                text: "Text".to_owned(),
                ..TextBlock::default()
            }),
        }
    }

    fn is_active(&self) -> bool {
        self.blocks
            .as_slice()
            .iter()
            .any(|block| block.opacity > 1e-6 && !block.text.trim().is_empty())
    }

    fn instance_count(&self) -> usize {
        self.blocks.count()
    }

    /// The text, its font, alignment and blend mode are edited on the card of
    /// its own and validated with the sidecar (`validation::effects`).
    fn controls(&mut self) -> EffectControls<'_> {
        let mut shown = Vec::new();
        for block in self.blocks.as_mut_slice() {
            shown.extend([
                EffectControl::Slider(&mut block.size, SIZE),
                EffectControl::Slider(&mut block.width, WIDTH),
                EffectControl::Angle(&mut block.rotation, ROTATION),
                EffectControl::Color(&mut block.color, COLOR),
                EffectControl::Slider(&mut block.opacity, OPACITY),
                EffectControl::Position(&mut block.position, [POSITION_X, POSITION_Y]),
            ]);
        }
        EffectControls::new(shown)
    }

    fn pack(&self, slot: &mut EffectLanes, context: &PackContext) {
        let Some(block) = self.blocks.get(context.instance) else {
            return;
        };
        pack_placement(
            slot,
            &block.content(),
            SIZE.clamp(block.size),
            block.position,
            block.rotation,
            block.opacity,
            block.blend,
        );
        slot.set_color(lanes::COLOR, COLOR.clamp(block.color));
    }

    fn graphic(&self, instance: usize) -> Option<GraphicContent> {
        self.blocks.get(instance).map(TextBlock::content)
    }
}
